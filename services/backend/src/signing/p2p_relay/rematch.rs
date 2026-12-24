//! Rematches of free lobby games. Both players ask here, because their direct link is gone
//! once a game ends. The second one to ask creates the new game, with the sides swapped:
//! the host plays White, so the new host is the last game's joiner.

use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use super::types::{ActiveGame, GameStatus, P2PGameAnnouncement};
use crate::signing::node_auth::RequireNode;
use crate::signing::AppState;

/// How long after its start a game can still be rematched.
const MAX_AGE_SECS: i64 = 6 * 3600;
const KEEP_SECS: i64 = 24 * 3600;

/// Mounted behind `attach_node_identity`: the caller's node is the seat it acts for.
pub fn rematch_routes() -> Router<AppState> {
    Router::new()
        .route("/p2p/rematch", post(ask))
        .route("/p2p/rematch/status", post(status))
        .route("/p2p/rematch/cancel", post(cancel))
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Pair {
    game_id: String,
    host_node_id: String,
    joiner_node_id: String,
    host_name: String,
    joiner_name: String,
    base_time_seconds: i64,
    increment_seconds: i64,
    created_at: i64,
    host_wants: bool,
    joiner_wants: bool,
    host_left: bool,
    joiner_left: bool,
    new_game_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RematchReq {
    pub game_id: String,
}

#[derive(Debug, Deserialize)]
pub struct CancelReq {
    pub game_id: String,
    /// The player left the end screen, so they will not come back to this rematch.
    #[serde(default)]
    pub leaving: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RematchStatus {
    None,
    /// The caller asked; the opponent has not.
    Waiting,
    /// The opponent asked; the caller has not.
    Offered,
    OpponentLeft,
    Ready {
        new_game_id: String,
        you_are_host: bool,
        opponent_node_id: String,
        base_time_seconds: u32,
        increment_seconds: u16,
    },
}

impl Pair {
    fn status_for(&self, caller_is_host: bool) -> RematchStatus {
        if let Some(new_game_id) = &self.new_game_id {
            return RematchStatus::Ready {
                new_game_id: new_game_id.clone(),
                you_are_host: !caller_is_host,
                opponent_node_id: if caller_is_host {
                    self.joiner_node_id.clone()
                } else {
                    self.host_node_id.clone()
                },
                base_time_seconds: u32::try_from(self.base_time_seconds).unwrap_or(0),
                increment_seconds: u16::try_from(self.increment_seconds).unwrap_or(0),
            };
        }
        let (mine, theirs, they_left) = if caller_is_host {
            (self.host_wants, self.joiner_wants, self.joiner_left)
        } else {
            (self.joiner_wants, self.host_wants, self.host_left)
        };
        match (mine, theirs) {
            _ if they_left => RematchStatus::OpponentLeft,
            (true, _) => RematchStatus::Waiting,
            (false, true) => RematchStatus::Offered,
            (false, false) => RematchStatus::None,
        }
    }
}

/// Remembers the two players of a free lobby game that just started.
pub async fn remember(pool: &SqlitePool, game: &ActiveGame) -> Result<(), sqlx::Error> {
    let room = &game.announcement;
    let Some(joiner) = &game.joiner_node_id else {
        return Ok(());
    };
    if room.stake_amount > 0.0 || room.game_type != "P2P" {
        return Ok(());
    }
    // The joiner introduced itself with "JOIN_ACK:node|name|rating".
    let joiner_name = game
        .joiner_messages
        .iter()
        .find_map(|m| m.strip_prefix("JOIN_ACK:")?.split('|').nth(1))
        .filter(|name| !name.is_empty())
        .unwrap_or("Guest");
    sqlx::query(
        "INSERT OR IGNORE INTO casual_pairs (game_id, host_node_id, joiner_node_id, host_name,
         joiner_name, base_time_seconds, increment_seconds, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&room.game_id)
    .bind(&room.host_node_id)
    .bind(joiner)
    .bind(&room.display_name)
    .bind(joiner_name)
    .bind(room.base_time_seconds)
    .bind(room.increment_seconds)
    .bind(Utc::now().timestamp())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn sweep(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    sqlx::query("DELETE FROM casual_pairs WHERE created_at < ?")
        .bind(Utc::now().timestamp() - KEEP_SECS)
        .execute(pool)
        .await
        .map(|done| done.rows_affected())
}

fn db_error(e: sqlx::Error) -> StatusCode {
    tracing::error!("[rematch] database: {e}");
    StatusCode::SERVICE_UNAVAILABLE
}

/// The game's pair and whether `node` hosted it. 404: unknown or too old. 403: not a player.
async fn seat(
    conn: &mut sqlx::SqliteConnection,
    game_id: &str,
    node: &str,
) -> Result<(Pair, bool), StatusCode> {
    let pair: Pair = sqlx::query_as("SELECT * FROM casual_pairs WHERE game_id = ?")
        .bind(game_id)
        .fetch_optional(conn)
        .await
        .map_err(db_error)?
        .filter(|p: &Pair| Utc::now().timestamp() - p.created_at <= MAX_AGE_SECS)
        .ok_or(StatusCode::NOT_FOUND)?;
    if pair.host_node_id == node {
        Ok((pair, true))
    } else if pair.joiner_node_id == node {
        Ok((pair, false))
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

async fn ask(
    State(state): State<AppState>,
    node: RequireNode,
    Json(req): Json<RematchReq>,
) -> Result<Json<RematchStatus>, StatusCode> {
    let pool = state.store.pool();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let (_, is_host) = seat(&mut conn, &req.game_id, &node.0).await?;
    drop(conn);

    let mut tx = pool.begin().await.map_err(db_error)?;
    // Writing first takes the database's write lock, so of two players asking at the same
    // moment one goes second and sees the other's wish.
    let wish = if is_host {
        "UPDATE casual_pairs SET host_wants = 1, host_left = 0 WHERE game_id = ?"
    } else {
        "UPDATE casual_pairs SET joiner_wants = 1, joiner_left = 0 WHERE game_id = ?"
    };
    sqlx::query(wish)
        .bind(&req.game_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    let new_id = format!("RM-{}", uuid::Uuid::new_v4().simple());
    let created = sqlx::query(
        "UPDATE casual_pairs SET new_game_id = ? WHERE game_id = ? AND new_game_id IS NULL
         AND host_wants = 1 AND joiner_wants = 1 AND host_left = 0 AND joiner_left = 0",
    )
    .bind(&new_id)
    .bind(&req.game_id)
    .execute(&mut *tx)
    .await
    .map_err(db_error)?
    .rows_affected()
        > 0;
    let (pair, is_host) = seat(&mut tx, &req.game_id, &node.0).await?;
    if created {
        // The new game's pair, so a rematch can be rematched. Sides are swapped.
        sqlx::query(
            "INSERT INTO casual_pairs (game_id, host_node_id, joiner_node_id, host_name,
             joiner_name, base_time_seconds, increment_seconds, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&new_id)
        .bind(&pair.joiner_node_id)
        .bind(&pair.host_node_id)
        .bind(&pair.joiner_name)
        .bind(&pair.host_name)
        .bind(pair.base_time_seconds)
        .bind(pair.increment_seconds)
        .bind(Utc::now().timestamp())
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
        // Only these two may write the new game's moves, from the moment it exists.
        sqlx::query(
            "INSERT INTO casual_game_participants (game_id, host_node_id, joiner_node_id)
             VALUES (?, ?, ?)",
        )
        .bind(&new_id)
        .bind(&pair.joiner_node_id)
        .bind(&pair.host_node_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    }
    tx.commit().await.map_err(db_error)?;

    if created {
        let room = room_for(&pair, new_id);
        state
            .p2p_relay
            .write()
            .insert(room.announcement.game_id.clone(), room.clone());
        state.p2p_relay_store.save(&room).await;
        tracing::info!(
            "[rematch] game {} continues as {}",
            pair.game_id,
            room.announcement.game_id
        );
    }
    Ok(Json(pair.status_for(is_host)))
}

/// Both seats are taken from the start, so nobody else can join it.
fn room_for(pair: &Pair, game_id: String) -> ActiveGame {
    let now = Utc::now();
    ActiveGame {
        announcement: P2PGameAnnouncement {
            game_id,
            host_node_id: pair.joiner_node_id.clone(),
            display_name: pair.joiner_name.clone(),
            stake_amount: 0.0,
            game_type: "P2P".to_string(),
            base_time_seconds: u32::try_from(pair.base_time_seconds).unwrap_or(0),
            increment_seconds: u16::try_from(pair.increment_seconds).unwrap_or(0),
            created_at: now,
            status: GameStatus::InProgress,
            username: None,
            elo: None,
            region: None,
            password_hash: None,
        },
        joiner_node_id: Some(pair.host_node_id.clone()),
        host_messages: Vec::new(),
        joiner_messages: Vec::new(),
        last_activity: now,
        pending_invites: Vec::new(),
    }
}

async fn status(
    State(state): State<AppState>,
    node: RequireNode,
    Json(req): Json<RematchReq>,
) -> Result<Json<RematchStatus>, StatusCode> {
    let pool = state.store.pool();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let (pair, is_host) = seat(&mut conn, &req.game_id, &node.0).await?;
    Ok(Json(pair.status_for(is_host)))
}

/// Takes the caller's wish back. A rematch that already started is not affected.
async fn cancel(
    State(state): State<AppState>,
    node: RequireNode,
    Json(req): Json<CancelReq>,
) -> Result<Json<RematchStatus>, StatusCode> {
    let pool = state.store.pool();
    let mut conn = pool.acquire().await.map_err(db_error)?;
    let (_, is_host) = seat(&mut conn, &req.game_id, &node.0).await?;
    let change = if is_host {
        "UPDATE casual_pairs SET host_wants = 0, host_left = ? WHERE game_id = ? AND new_game_id IS NULL"
    } else {
        "UPDATE casual_pairs SET joiner_wants = 0, joiner_left = ? WHERE game_id = ? AND new_game_id IS NULL"
    };
    sqlx::query(change)
        .bind(req.leaving)
        .bind(&req.game_id)
        .execute(&mut *conn)
        .await
        .map_err(db_error)?;
    let (pair, is_host) = seat(&mut conn, &req.game_id, &node.0).await?;
    Ok(Json(pair.status_for(is_host)))
}
