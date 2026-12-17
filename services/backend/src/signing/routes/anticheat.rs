use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Json,
};
use tracing::error;

use crate::signing::AppState;

/// A player's running analysis statistics. Admin only: anyone who can read scores can
/// tune their play to stay under the limits.
pub async fn get_player_stats(
    State(state): State<AppState>,
    Path(pubkey): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let pool = state.store.pool();

    let row: Option<(i64, f64, String, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT games_analysed, lifetime_cpl, last_30_cpls, last_30_t1s,
                    flags_received, reviews_received, last_updated
             FROM player_anticheat_stats WHERE pubkey = ?",
    )
    .bind(&pubkey)
    .fetch_optional(&pool)
    .await
    .map_err(|e| {
        error!("[anticheat] stats query failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    match row {
        None => Err(StatusCode::NOT_FOUND),
        Some((games, cpl, cpls_json, t1s_json, flags, reviews, updated)) => {
            Ok(Json(serde_json::json!({
                "pubkey": pubkey,
                "games_analysed": games,
                "lifetime_cpl": cpl,
                "last_30_cpls": serde_json::from_str::<serde_json::Value>(&cpls_json).unwrap_or_default(),
                "last_30_t1s": serde_json::from_str::<serde_json::Value>(&t1s_json).unwrap_or_default(),
                "flags_received": flags,
                "reviews_received": reviews,
                "last_updated": updated,
            })))
        }
    }
}
