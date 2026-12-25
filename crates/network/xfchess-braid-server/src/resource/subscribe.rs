use crate::resource::protocol::{format_chunk, format_heartbeat};
use crate::ResourceHub;
use axum::{
    body::Body,
    extract::{Path, State},
    http::{header::VARY, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use braid_http::server::SubscriptionResponse;
use bytes::Bytes;
use futures::StreamExt;
use std::sync::Arc;
use tokio::time::interval;
use tokio_stream::wrappers::BroadcastStream;
use tracing::{debug, warn};

const HEARTBEAT_SECS: u64 = 20;

pub async fn get_resource(
    State(hub): State<Arc<ResourceHub>>,
    Path(res): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(mode) =
        braid_http::server::subscribe_mode(|name| headers.get(name).and_then(|v| v.to_str().ok()))
    else {
        return match hub.current_json(&res).await {
            Some(val) => (StatusCode::OK, [(VARY, "Subscribe")], Json(val)).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        };
    };
    subscribe_stream(hub, res, mode).await
}

async fn subscribe_stream(hub: Arc<ResourceHub>, path: String, mode: &'static str) -> Response {
    let Some((snapshot, rx)) = hub.subscribe(&path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let braid = SubscriptionResponse::with_heartbeat_secs(mode, HEARTBEAT_SECS);
    let snapshot_chunk = format_chunk(&snapshot);
    let heartbeat = format_heartbeat();
    let interval_duration = braid.heartbeat_interval;

    let stream = async_stream::stream! {
        debug!("[braid] subscriber connected to {}", path);

        yield Ok::<Bytes, String>(snapshot_chunk);

        let mut ticker = interval(interval_duration);
        ticker.tick().await; // consume the immediate first tick

        let mut rx_stream = BroadcastStream::new(rx);
        loop {
            tokio::select! {
                maybe_update = rx_stream.next() => {
                    match maybe_update {
                        Some(Ok(update)) => yield Ok(format_chunk(&update)),
                        Some(Err(e)) => {
                            warn!("[braid] broadcast lag on {}: {}; sending a fresh snapshot", path, e);
                            let Some((snapshot, rx)) = hub.subscribe(&path).await else { break };
                            rx_stream = BroadcastStream::new(rx);
                            yield Ok(format_chunk(&snapshot));
                        }
                        None => {
                            debug!("[braid] channel closed for {}", path);
                            break;
                        }
                    }
                }
                _ = ticker.tick() => yield Ok(heartbeat.clone()),
            }
        }
        debug!("[braid] subscriber disconnected from {}", path);
    };

    let mut builder = Response::builder().status(braid.status);
    for (name, value) in braid.headers() {
        builder = builder.header(name, value);
    }
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
