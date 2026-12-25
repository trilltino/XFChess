use super::{belongs_to_stream, AppState, GameLogState, HEARTBEAT_SECS};
use axum::{
    body::Body,
    http::{header::VARY, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use braid_chess::braid_http::{
    client::BraidHeaders,
    server::{subscribe_mode, SubscriptionResponse},
    Version,
};
use bytes::Bytes;
use std::{sync::Arc, time::Duration};
use tokio::sync::broadcast;
use xfchess_braid_server::resource::protocol::{format_chunk, format_heartbeat, BraidUpdate};

#[derive(Debug, thiserror::Error)]
enum ResumeError {
    #[error("requested game-log history is no longer available")]
    Gone,
    #[error("game-log storage failed: {0}")]
    Database(#[source] sqlx::Error),
}

impl From<sqlx::Error> for ResumeError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl GameLogState {
    async fn resume_cursor(
        &self,
        game_id: &str,
        stream: &str,
        parents: &[Version],
    ) -> Result<i64, ResumeError> {
        let mut cursor = 0;
        for parent in parents {
            let seq = parent
                .as_integer()
                .or_else(|| parent.as_str().and_then(|value| value.parse::<i64>().ok()))
                .filter(|seq| *seq >= 0)
                .ok_or(ResumeError::Gone)?;
            if seq != 0 {
                let kind: Option<String> = sqlx::query_scalar(
                    "SELECT kind FROM game_event_log WHERE game_id = ? AND seq = ?",
                )
                .bind(game_id)
                .bind(seq)
                .fetch_optional(&self.pool)
                .await?;
                if !kind.is_some_and(|kind| belongs_to_stream(&kind, stream)) {
                    return Err(ResumeError::Gone);
                }
            }
            cursor = cursor.max(seq);
        }
        Ok(cursor)
    }

    async fn updates_after(
        &self,
        game_id: &str,
        stream: &str,
        after: i64,
    ) -> Result<Vec<BraidUpdate>, sqlx::Error> {
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT seq, payload_json FROM game_event_log WHERE game_id = ? AND seq > ? AND ((? = 'chat' AND kind = 'chat') OR (? != 'chat' AND kind != 'chat')) ORDER BY seq ASC"
        ).bind(game_id).bind(after).bind(stream).bind(stream).fetch_all(&self.pool).await?;
        let mut parent = after as u64;
        rows.into_iter()
            .map(|(seq, payload)| {
                let body =
                    serde_json::from_str(&payload).map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
                let mut update = BraidUpdate::snapshot(seq as u64, body);
                update.parents = vec![parent];
                parent = seq as u64;
                Ok(update)
            })
            .collect()
    }

    async fn subscribe_from(
        &self,
        game_id: &str,
        stream: &str,
        parents: &[Version],
    ) -> Result<(Vec<BraidUpdate>, broadcast::Receiver<BraidUpdate>, i64), ResumeError> {
        let rx = self.channel(game_id, stream).await.subscribe();
        let cursor = self.resume_cursor(game_id, stream, parents).await?;
        let history = self.updates_after(game_id, stream, cursor).await?;
        Ok((history, rx, cursor))
    }
}

pub(super) async fn get_stream(
    state: &AppState,
    game_id: &str,
    stream: &str,
    headers: HeaderMap,
) -> Response {
    stream_response(state.game_log.clone(), game_id, stream, headers).await
}

async fn stream_response(
    log: Arc<GameLogState>,
    game_id: &str,
    stream: &str,
    headers: HeaderMap,
) -> Response {
    let Some(mode) = subscribe_mode(|name| headers.get(name).and_then(|v| v.to_str().ok())) else {
        let snapshot = log.snapshot(game_id, stream).await;
        return (StatusCode::OK, [(VARY, "Subscribe")], Json(snapshot)).into_response();
    };
    let parsed = match BraidHeaders::from_header_map(&headers) {
        Ok(parsed) if parsed.version.is_none() => parsed,
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let (history, mut rx, mut cursor) = match log
        .subscribe_from(
            game_id,
            stream,
            parsed.parents.as_deref().unwrap_or_default(),
        )
        .await
    {
        Ok(subscription) => subscription,
        Err(ResumeError::Gone) => return StatusCode::GONE.into_response(),
        Err(ResumeError::Database(error)) => {
            tracing::warn!("[game-log] could not open stream: {error}");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    let game_id = game_id.to_owned();
    let stream = stream.to_owned();
    let body = async_stream::stream! {
        // Flush an empty subscription before a client waits to send its first move.
        if history.is_empty() {
            yield Ok::<Bytes, std::io::Error>(format_heartbeat());
        }
        for update in history {
            cursor = update.version as i64;
            yield Ok::<Bytes, std::io::Error>(format_chunk(&update));
        }
        let mut ticker = tokio::time::interval(Duration::from_secs(HEARTBEAT_SECS));
        ticker.tick().await;
        loop {
            let notified = tokio::select! {
                event = rx.recv() => {
                    if matches!(event, Err(broadcast::error::RecvError::Closed)) { break; }
                    true
                }
                _ = ticker.tick() => false,
            };
            // Recover overlapping, reordered, lost and lagged notifications from the log.
            match log.updates_after(&game_id, &stream, cursor).await {
                Ok(updates) => for update in updates {
                    cursor = update.version as i64;
                    yield Ok(format_chunk(&update));
                },
                Err(error) => {
                    yield Err(std::io::Error::other(error));
                    break;
                }
            }
            if !notified { yield Ok(format_heartbeat()); }
        }
    };
    let head = SubscriptionResponse::with_heartbeat_secs(mode, HEARTBEAT_SECS);
    let mut response = Response::builder().status(head.status);
    for (name, value) in head.headers() {
        response = response.header(name, value);
    }
    response
        .body(Body::from_stream(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{migrated_pool, move_message};
    use super::*;
    use anyhow::Context as _;
    use braid_chess::braid_http::{BraidClient, BraidRequest};

    #[tokio::test]
    async fn empty_stream_flushes_without_waiting_for_a_move() -> anyhow::Result<()> {
        use futures::StreamExt as _;

        let log = Arc::new(GameLogState::new(migrated_pool().await?, None));
        let mut headers = HeaderMap::new();
        headers.insert("Subscribe", "true".parse()?);
        let response = stream_response(log, "empty", "moves", headers).await;
        assert_eq!(response.status().as_u16(), 209);
        let mut body = response.into_body().into_data_stream();
        let first = tokio::time::timeout(Duration::from_secs(1), body.next())
            .await?
            .context("subscription ended before its heartbeat")??;
        assert_eq!(first, format_heartbeat());
        Ok(())
    }

    #[tokio::test]
    async fn every_subscribe_spelling_opens_a_stream_and_is_echoed() -> anyhow::Result<()> {
        let log = Arc::new(GameLogState::new(migrated_pool().await?, None));
        for spelling in ["true", "?1", "stream", "keep-alive"] {
            let mut headers = HeaderMap::new();
            headers.insert("Subscribe", spelling.parse()?);
            let response = stream_response(log.clone(), "g1", "moves", headers).await;
            assert_eq!(response.status().as_u16(), 209, "{spelling}");
            assert_eq!(response.headers()["subscribe"], spelling);
        }
        let plain = stream_response(log, "g1", "moves", HeaderMap::new()).await;
        assert_eq!(plain.status(), StatusCode::OK);
        assert!(!plain.headers().contains_key("subscribe"));
        Ok(())
    }

    /// The reference client subscribes, gets history and a live move, then resumes.
    #[tokio::test]
    #[ignore = "Requires Node.js and BRAID_JS_SOURCE pointing to an upstream braid-http checkout"]
    async fn the_reference_javascript_client_follows_a_game() -> anyhow::Result<()> {
        const SCRIPT: &str = r#"
const braid = require(require('path').join(process.argv[1], 'index.js'));
const read = async (options, count) => {
  const abort = new AbortController(), seen = [];
  const res = await braid.fetch(process.argv[2], {subscribe: true, signal: abort.signal, ...options});
  await new Promise((done, fail) => res.subscribe(update => {
    seen.push([update.version, update.parents, JSON.parse(update.body_text).fen_after]);
    if (seen.length === 1) console.log('ready');
    if (seen.length === count) done();
  }, fail));
  abort.abort();
  return seen;
};
(async () => {
  const all = await read({}, 2);
  const resumed = await read({parents: ['1']}, 1);
  console.log(JSON.stringify({all, resumed}));
  process.exit(0);
})().catch(error => { console.error(error); process.exit(1); });
"#;
        use tokio::io::AsyncBufReadExt as _;

        let source = std::env::var("BRAID_JS_SOURCE").context("set BRAID_JS_SOURCE")?;
        let state = Arc::new(GameLogState::new(migrated_pool().await?, None));
        state
            .put_event("g1", "moves", "alice", &move_message("fen1", 1), "v1", "0")
            .await?;
        let log = state.clone();
        let router = axum::Router::new().route(
            "/",
            axum::routing::get(move |headers: HeaderMap| {
                let log = log.clone();
                async move { stream_response(log, "g1", "moves", headers).await }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move { axum::serve(listener, router).await });

        let mut node = tokio::process::Command::new("node")
            .args(["-e", SCRIPT, &source, &url])
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut lines = tokio::io::BufReader::new(node.stdout.take().context("no stdout")?).lines();
        let limit = Duration::from_secs(20);
        let ready = tokio::time::timeout(limit, lines.next_line()).await??;
        assert_eq!(ready.as_deref(), Some("ready"));
        state
            .put_event("g1", "moves", "alice", &move_message("fen2", 2), "v2", "v1")
            .await?;
        let mut last = String::new();
        while let Some(line) = tokio::time::timeout(limit, lines.next_line()).await?? {
            last = line;
        }
        let seen: serde_json::Value = serde_json::from_str(&last)?;
        let second = serde_json::json!([["2"], ["1"], "fen2"]);
        assert_eq!(
            seen["all"],
            serde_json::json!([[["1"], ["0"], "fen1"], second])
        );
        assert_eq!(seen["resumed"], serde_json::json!([second]));
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn stable_versions_resume_with_stream_specific_parents() -> anyhow::Result<()> {
        let state = GameLogState::new(migrated_pool().await?, None);
        state
            .put_event("g1", "moves", "alice", &move_message("fen1", 1), "v1", "0")
            .await
            .context("test setup failed")?;
        let chat = braid_chess::ChessMessage::Chat(braid_chess::message::ChatPayload {
            player: "alice".into(),
            text: "hi".into(),
            timestamp_ms: 1,
        });
        state
            .put_event("g1", "chat", "alice", &chat, "chat1", "0")
            .await
            .context("test setup failed")?;
        state
            .put_event("g1", "moves", "alice", &move_message("fen2", 2), "v2", "v1")
            .await
            .context("test setup failed")?;
        let (all, _, _) = state
            .subscribe_from("g1", "moves", &[])
            .await
            .context("test setup failed")?;
        assert_eq!(all.iter().map(|u| u.version).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(all[1].parents, [1]);
        let (remaining, _, _) = state
            .subscribe_from("g1", "moves", &[Version::new("1")])
            .await
            .context("test setup failed")?;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].version, 3);
        assert!(matches!(
            state
                .subscribe_from("g1", "moves", &[Version::new("2")])
                .await,
            Err(ResumeError::Gone)
        ));
        assert!(matches!(
            state
                .subscribe_from("g2", "moves", &[Version::new("1")])
                .await,
            Err(ResumeError::Gone)
        ));
        assert!(matches!(
            state
                .subscribe_from("g1", "moves", &[Version::new("99")])
                .await,
            Err(ResumeError::Gone)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn http_resume_recovers_lag_and_avoids_overlap_duplicates() -> anyhow::Result<()> {
        let state = Arc::new(GameLogState::new(migrated_pool().await?, None));
        state
            .put_event("g1", "moves", "alice", &move_message("fen1", 1), "v1", "0")
            .await
            .context("test setup failed")?;
        let log = state.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .context("test setup failed")?;
        let url = format!(
            "http://{}",
            listener.local_addr().context("test setup failed")?
        );
        let handler = axum::routing::get(move |headers: HeaderMap| {
            let log = log.clone();
            async move { stream_response(log, "g1", "moves", headers).await }
        });
        let router = axum::Router::new()
            .route("/", handler.clone())
            .route("/game/g1/moves", handler);
        let server = tokio::spawn(async move { axum::serve(listener, router).await });
        let client = BraidClient::new().context("test setup failed")?;
        let mut subscription = client
            .subscribe(&url, BraidRequest::new())
            .await
            .context("test setup failed")?;
        assert_eq!(
            subscription
                .next()
                .await
                .context("test setup failed")?
                .context("test setup failed")?
                .version,
            [Version::new("1")]
        );
        drop(subscription);
        state
            .put_event("g1", "moves", "alice", &move_message("fen2", 2), "v2", "v1")
            .await
            .context("test setup failed")?;
        let mut resumed = client
            .subscribe(&url, BraidRequest::new().with_parent(Version::new("1")))
            .await
            .context("test setup failed")?;
        assert_eq!(
            resumed
                .next()
                .await
                .context("test setup failed")?
                .context("test setup failed")?
                .version,
            [Version::new("2")]
        );
        state
            .put_event("g1", "moves", "alice", &move_message("fen3", 3), "v3", "v2")
            .await
            .context("test setup failed")?;
        for _ in 0..100 {
            let _ = state
                .channel("g1", "moves")
                .await
                .send(BraidUpdate::snapshot(99, serde_json::Value::Null));
        }
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), resumed.next())
                .await
                .context("test setup failed")?
                .context("test setup failed")?
                .context("test setup failed")?
                .version,
            [Version::new("3")]
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), resumed.next())
                .await
                .is_err()
        );
        let directory = tempfile::tempdir().context("test setup failed")?;
        let journal = braid_chess::journal::Journal::open(directory.path(), "backend/g1/device")
            .context("test setup failed")?;
        let subscriber =
            braid_chess::ChessSubscriber::new(&url, "g1").context("test setup failed")?;
        let (deliveries, _) = subscriber
            .subscribe_acknowledged(
                braid_chess::ChessResource::moves("g1"),
                vec![Version::new("2")],
            )
            .await
            .context("test setup failed")?;
        let third = deliveries.recv().await.context("test setup failed")?;
        assert_eq!(third.receipt.versions(), [Version::new("3")]);
        let fourth = move_message("fen4", 4);
        journal
            .enqueue(braid_chess::journal::PendingWrite {
                stream: "moves".into(),
                sender: "alice".into(),
                message: fourth.clone(),
                version: "v4".into(),
                parent: "v3".into(),
            })
            .context("test setup failed")?;
        assert_eq!(
            state
                .put_event("g1", "moves", "alice", &fourth, "v4", "v3")
                .await
                .context("test setup failed")?,
            4
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), deliveries.recv())
                .await
                .is_err()
        );
        journal
            .applied(
                "moves",
                third.receipt.versions().to_vec(),
                Some("fen3".into()),
            )
            .context("test setup failed")?;
        third.receipt.acknowledge().context("test setup failed")?;
        let unapplied = deliveries.recv().await.context("test setup failed")?;
        assert_eq!(unapplied.receipt.versions(), [Version::new("4")]);
        drop(unapplied);
        drop(deliveries);
        drop(journal);
        let journal = braid_chess::journal::Journal::open(directory.path(), "backend/g1/device")
            .context("test setup failed")?;
        let pending = journal.pending().context("test setup failed")?;
        assert_eq!(pending.len(), 1);
        // A response lost after commit must not create a second event on restart.
        assert_eq!(
            state
                .put_event(
                    "g1",
                    "moves",
                    "alice",
                    &pending[0].message,
                    &pending[0].version,
                    &pending[0].parent
                )
                .await
                .context("test setup failed")?,
            4
        );
        journal.confirm_write("v4").context("test setup failed")?;
        assert!(journal.pending().context("test setup failed")?.is_empty());
        let (restarted, _) = subscriber
            .subscribe_acknowledged(
                braid_chess::ChessResource::moves("g1"),
                journal
                    .checkpoint("moves")
                    .context("test setup failed")?
                    .versions,
            )
            .await
            .context("test setup failed")?;
        assert_eq!(
            restarted
                .recv()
                .await
                .context("test setup failed")?
                .receipt
                .versions(),
            [Version::new("4")]
        );
        drop(restarted);
        let response = reqwest::Client::new()
            .get(&url)
            .header("Subscribe", "true")
            .header("Parents", "\"999\"")
            .send()
            .await
            .context("test setup failed")?;
        assert_eq!(response.status(), StatusCode::GONE);
        server.abort();
        Ok(())
    }
}
