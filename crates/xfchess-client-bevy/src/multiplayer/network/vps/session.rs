use serde::{Deserialize, Serialize};

use super::client::{client, client_fast, vps_base};

#[derive(Serialize)]
struct CreateSessionReq<'a> {
    game_id: u64,
    wallet_pubkey: &'a str,
    setup: GameSetup,
}

/// What the player wants the server to prepare.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum GameSetup {
    Create {
        /// Per player, in USDC units; 0 for a free game.
        stake_units: u64,
        rated: bool,
        base_time_seconds: u64,
        increment_seconds: u16,
    },
    Join,
}

/// A game setup the server built and pays for, waiting for the player's signature.
#[derive(Deserialize)]
pub struct PreparedSetup {
    pub session_pubkey: String,
    /// Base64.
    pub transaction: String,
}

/// The server's own sentence for the refusals it explains, or the raw reply.
pub(super) fn refusal(what: &str, status: reqwest::StatusCode, body: &str) -> String {
    if let Some(units) = body
        .strip_prefix("usdc_short:")
        .and_then(|units| units.trim().parse::<u64>().ok())
    {
        return format!(
            "You need {} more to play for this stake.",
            xfchess_platform_api::money::usdc(units)
        );
    }
    if let Some(reason) = ["new_wallet_limit:", "linked_wallets:"]
        .iter()
        .find_map(|prefix| body.strip_prefix(prefix))
    {
        return format!("{}.", reason.trim().trim_end_matches('.'));
    }
    let explained = matches!(
        status.as_u16(),
        400 | 402 | 403 | 404 | 409 | 429 | 502 | 503
    );
    if explained && !body.is_empty() && body.len() < 300 && !body.starts_with(['<', '{']) {
        return body.to_string();
    }
    format!("vps {what}: HTTP {status} — {body}")
}

#[derive(Serialize)]
struct ActivateSessionReq<'a> {
    game_id: u64,
    signed_tx_b64: &'a str,
}

#[derive(Deserialize)]
pub(super) struct SigResp {
    pub sig: String,
    #[serde(default)]
    pub er_endpoint: String,
}

#[derive(Deserialize)]
pub struct SessionStatus {
    pub active: bool,
    pub session_pubkey: String,
}

pub fn create_session(
    game_id: u64,
    wallet_pubkey: &str,
    setup: GameSetup,
) -> Result<PreparedSetup, String> {
    // Session readiness includes a confirmed rent transfer, not just a DB insert.
    let response = client()?
        .post(format!("{}/session/create", vps_base()))
        .json(&CreateSessionReq {
            game_id,
            wallet_pubkey,
            setup,
        })
        .send()
        .map_err(|e| format!("vps create_session: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(refusal("create_session", status, &body));
    }
    response
        .json::<PreparedSetup>()
        .map_err(|e| format!("vps create_session parse: {e}"))
}

/// What a wallet holds, in USDC units.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct WalletBalance {
    pub usdc_units: u64,
    /// The part a stake or entry fee can be paid from.
    pub spendable_units: u64,
}

pub fn fetch_wallet_balance(wallet_pubkey: &str) -> Result<WalletBalance, String> {
    let response = client_fast()?
        .get(format!("{}/api/wallet/balance/{wallet_pubkey}", vps_base()))
        .send()
        .map_err(|e| format!("wallet balance: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("wallet balance: HTTP {}", response.status()));
    }
    response
        .json::<WalletBalance>()
        .map_err(|e| format!("wallet balance parse: {e}"))
}

/// The stakes the contract accepts and its fee, in USDC units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct WagerPrices {
    pub min_wager_units: u64,
    pub max_wager_units: u64,
    pub platform_fee_units: u64,
}

impl WagerPrices {
    /// What the winner receives from a pot of two stakes.
    pub fn winner_receives(&self, stake_units: u64) -> u64 {
        stake_units
            .saturating_mul(2)
            .saturating_sub(self.platform_fee_units)
    }

    /// What each player receives back from a draw.
    pub fn draw_returns(&self, stake_units: u64) -> u64 {
        self.winner_receives(stake_units) / 2
    }
}

pub fn fetch_wager_prices() -> Result<WagerPrices, String> {
    let response = client_fast()?
        .get(format!("{}/api/rates/platform-fee", vps_base()))
        .send()
        .map_err(|e| format!("vps wager_prices: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(format!("vps wager_prices: HTTP {status} — {body}"));
    }
    response
        .json::<WagerPrices>()
        .map_err(|e| format!("vps wager_prices parse: {e}"))
}

pub fn activate_session(game_id: u64, signed_tx_bytes: &[u8]) -> Result<String, String> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(signed_tx_bytes);
    let response = client()?
        .post(format!("{}/session/activate", vps_base()))
        .json(&ActivateSessionReq {
            game_id,
            signed_tx_b64: &b64,
        })
        .send()
        .map_err(|e| format!("vps activate_session: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(refusal("activate_session", status, &body));
    }
    let resp = response
        .json::<SigResp>()
        .map_err(|e| format!("vps activate_session parse: {e}"))?;
    Ok(resp.sig)
}

pub fn session_status(game_id: u64) -> Result<SessionStatus, String> {
    let resp = client_fast()?
        .get(format!("{}/session/status/{game_id}", vps_base()))
        .send()
        .map_err(|e| format!("vps session_status: {e}"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(format!(
            "vps session_status: session not found for game {game_id}"
        ));
    }
    if !resp.status().is_success() {
        return Err(format!(
            "vps session_status: server error {}",
            resp.status()
        ));
    }
    resp.json::<SessionStatus>()
        .map_err(|e| format!("vps session_status parse: {e}"))
}

pub fn abandon_session(game_id: u64) -> Result<(), String> {
    let response = client_fast()?
        .post(format!("{}/session/abandon/{game_id}", vps_base()))
        .send()
        .map_err(|e| format!("vps abandon_session: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(format!("vps abandon_session: HTTP {status} — {body}"));
    }
    Ok(())
}

pub fn verify_global_session(wallet_pubkey: &str) -> Result<Option<String>, String> {
    let resp = client_fast()?
        .get(format!(
            "{}/api/global-session/{}/verify",
            vps_base(),
            wallet_pubkey
        ))
        .send()
        .map_err(|e| format!("verify_global_session: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("verify_global_session: HTTP {}", resp.status()));
    }
    let data = resp
        .json::<serde_json::Value>()
        .map_err(|e| format!("verify_global_session parse: {e}"))?;
    let active = data
        .get("active")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if active {
        let session_pubkey = data
            .get("session_pubkey")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        Ok(session_pubkey)
    } else {
        Ok(None)
    }
}

#[derive(Serialize)]
struct TrackGameReq<'a> {
    game_id: u64,
    wallet_pubkey: &'a str,
}

pub fn track_global_session_game(game_id: u64, wallet_pubkey: &str) -> Result<(), String> {
    let resp = client_fast()?
        .post(format!("{}/api/global-session/track-game", vps_base()))
        .json(&TrackGameReq {
            game_id,
            wallet_pubkey,
        })
        .send()
        .map_err(|e| format!("track_global_session_game: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("track_global_session_game: HTTP {}", resp.status()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_read_as_sentences() {
        let status = reqwest::StatusCode::PAYMENT_REQUIRED;
        assert_eq!(
            refusal("x", status, "usdc_short:3750000"),
            "You need 3.75 USDC more to play for this stake."
        );
        assert_eq!(
            refusal("x", status, "new_wallet_limit: Too much"),
            "Too much."
        );
        assert_eq!(refusal("x", status, "Try again."), "Try again.");
        assert!(refusal("x", status, "<html>").starts_with("vps x: HTTP 402"));
    }

    #[test]
    fn the_winner_gets_both_stakes_less_the_fee() {
        let prices = WagerPrices {
            min_wager_units: 2_000_000,
            max_wager_units: 100_000_000,
            platform_fee_units: 250_000,
        };
        assert_eq!(prices.winner_receives(5_000_000), 9_750_000);
        assert_eq!(prices.draw_returns(5_000_000), 4_875_000);
    }
}
