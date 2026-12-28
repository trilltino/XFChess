//! `GET /api/skr/{wallet}`: the wallet's primary `.skr` name, for display.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde::Serialize;
use solana_sdk::pubkey::Pubkey;
use std::str::FromStr;

use crate::signing::AppState;

#[derive(Serialize)]
struct SkrNameResponse {
    /// `alice.skr`, or null when there is none or it could not be read.
    name: Option<String>,
}

async fn primary_name(
    State(state): State<AppState>,
    Path(wallet): Path<String>,
) -> Result<Json<SkrNameResponse>, StatusCode> {
    let wallet = Pubkey::from_str(&wallet).map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(Json(SkrNameResponse {
        name: state.skr_names.primary_name(&wallet).await,
    }))
}

pub fn skr_routes() -> Router<AppState> {
    Router::new().route("/{wallet}", get(primary_name))
}
