//! Rematch requests for free lobby games (`/p2p/rematch*`).

use serde::Deserialize;

use super::client::{client_fast, vps_base};

/// What the end screen can tell the server about a rematch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RematchRequest {
    Status,
    Ask,
    Cancel,
    /// The player left the end screen.
    Leave,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RematchStatus {
    None,
    Waiting,
    Offered,
    OpponentLeft,
    Ready {
        new_game_id: String,
        you_are_host: bool,
        opponent_node_id: String,
        base_time_seconds: u32,
        increment_seconds: u16,
    },
    /// The server does not know this game, or it is too old.
    #[serde(skip)]
    Unavailable,
}

pub fn rematch_request(request: RematchRequest, game_id: &str) -> Result<RematchStatus, String> {
    let path = match request {
        RematchRequest::Status => "/p2p/rematch/status",
        RematchRequest::Ask => "/p2p/rematch",
        RematchRequest::Cancel | RematchRequest::Leave => "/p2p/rematch/cancel",
    };
    let resp = client_fast()?
        .post(format!("{}{path}", vps_base()))
        .json(&serde_json::json!({
            "game_id": game_id,
            "leaving": request == RematchRequest::Leave,
        }))
        .send()
        .map_err(|e| format!("rematch: {e}"))?;
    match resp.status().as_u16() {
        // Also what a server without rematches answers.
        403..=405 => Ok(RematchStatus::Unavailable),
        200 => resp.json().map_err(|e| format!("rematch answer: {e}")),
        status => Err(format!("rematch: HTTP {status}")),
    }
}
