use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde::Serialize;
use solana_client::rpc_request::TokenAccountsFilter;
use solana_sdk::pubkey::Pubkey;
use std::str::FromStr;
use tracing::warn;

use crate::signing::solana::{redact_urls_in, usdc_prize::DEVNET_USDC_MINT};

#[derive(Serialize)]
pub struct WalletBalanceResponse {
    pub pubkey: String,
    /// All the wallet's USDC, in millionths.
    pub usdc_units: u64,
    /// What a stake can be paid from: the wallet's standard USDC account.
    pub spendable_units: u64,
}

async fn get_wallet_balance(
    Path(pubkey): Path<String>,
    State(state): State<crate::signing::AppState>,
) -> Result<Json<WalletBalanceResponse>, StatusCode> {
    let owner = Pubkey::from_str(&pubkey).map_err(|_| StatusCode::BAD_REQUEST)?;
    let rpc = std::sync::Arc::clone(&state.solana_rpc);
    let accounts = tokio::task::spawn_blocking(move || {
        rpc.get_token_accounts_by_owner(&owner, TokenAccountsFilter::Mint(DEVNET_USDC_MINT))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|e| {
        warn!(
            "[WALLET] USDC balance of {pubkey}: {}",
            redact_urls_in(&e.to_string())
        );
        StatusCode::BAD_GATEWAY
    })?;

    let standard = xfchess_client_solana::instructions::usdc_account(&owner).to_string();
    let (mut usdc_units, mut spendable_units) = (0u64, 0);
    for entry in &accounts {
        let units = token_units(&serde_json::json!(entry.account.data)).unwrap_or(0);
        usdc_units = usdc_units.saturating_add(units);
        if entry.pubkey == standard {
            spendable_units = units;
        }
    }
    Ok(Json(WalletBalanceResponse {
        pubkey,
        usdc_units,
        spendable_units,
    }))
}

/// The amount in a token account the RPC server sent already parsed.
fn token_units(data: &serde_json::Value) -> Option<u64> {
    data.pointer("/parsed/info/tokenAmount/amount")?
        .as_str()?
        .parse()
        .ok()
}

pub fn wallet_routes() -> Router<crate::signing::AppState> {
    Router::new().route("/balance/{pubkey}", get(get_wallet_balance))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_amount_the_rpc_server_sends() {
        let data = serde_json::json!({"program": "spl-token", "space": 165, "parsed": {"info":
            {"tokenAmount": {"amount": "5250000", "decimals": 6, "uiAmount": 5.25}}}});
        assert_eq!(super::token_units(&data), Some(5_250_000));
        assert_eq!(super::token_units(&serde_json::json!(["", "base64"])), None);
    }
}
