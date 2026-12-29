use axum::{extract::State, http::StatusCode, routing::get, Json, Router};

/// The contract's stake limits and platform fee, in USDC units.
async fn get_wager_prices(
    State(app_state): State<crate::signing::AppState>,
) -> Result<Json<crate::signing::wager_prices::WagerPrices>, StatusCode> {
    crate::signing::wager_prices::current(&app_state.config.solana_rpc_url, &app_state.program_id)
        .await
        .map(Json)
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)
}

pub fn rates_routes() -> Router<crate::signing::AppState> {
    Router::new().route("/platform-fee", get(get_wager_prices))
}
