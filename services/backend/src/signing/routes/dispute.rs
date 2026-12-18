use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Json,
    routing::{get, post},
    Router,
};
use serde::{Deserialize, Serialize};
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::Signer;
use std::env;
use std::str::FromStr;
use tracing::{error, info, warn};
use xfchess_client_compat::prelude::*;

use crate::db::repository::DisputeRepository;
use crate::infrastructure::auth_middleware::constant_time_eq;
use crate::signing::AppState;

const DISPUTE_NOTIFY_EMAIL: &str = "isicheivalentine@gmail.com";
const FROM_EMAIL: &str = "noreply@xfchess.com";

// Use paths relative to the /dispute and /admin/dispute router prefixes.
pub fn dispute_routes() -> Router<AppState> {
    Router::new().route("/{game_id}", get(get_dispute_status))
}

/// Filing a dispute names the challenger, so the caller must mount this behind
/// `require_relay_or_jwt`; the handler also checks the token's wallet.
pub fn dispute_notify_routes() -> Router<AppState> {
    Router::new().route("/notify", post(notify_dispute))
}

pub fn admin_dispute_routes() -> Router<AppState> {
    Router::new()
        .route("/wagers/held", get(held_wagers))
        .route("/wagers/{game_id}/decide", post(decide_wager))
        .route("/resolve", post(resolve_dispute))
        .route("/recover_stuck_delegation", post(recover_stuck_delegation))
}

/// Wagers held for a fair play decision that nobody has decided yet.
async fn held_wagers(State(state): State<AppState>) -> Result<Json<serde_json::Value>, StatusCode> {
    let wagers = crate::signing::wager_hold::undecided(&state.store.pool())
        .await
        .map_err(|e| {
            error!("[wager-hold] list failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    Ok(Json(serde_json::json!({ "wagers": wagers })))
}

#[derive(Deserialize)]
pub struct DecideWagerReq {
    /// "as_played", "white", "black" or "draw".
    pub decision: String,
    /// Why, in the admin's words; stored with the decision, never on chain.
    #[serde(default)]
    pub note: String,
    /// `ADMIN_TOKEN`, the second factor for actions that move money.
    #[serde(default)]
    pub admin_token: String,
}

/// Whether `given` is this server's `ADMIN_TOKEN`. An unset token refuses everything.
pub(crate) fn admin_token_ok(state: &AppState, given: &str) -> bool {
    let expected = state.config.admin_token.as_deref().unwrap_or_default();
    !expected.is_empty() && constant_time_eq(given, expected)
}

/// An admin's decision on a held wager: pay it as played, to one player, or as a draw.
/// The review key records it on chain; the settlement worker then pays it.
async fn decide_wager(
    State(state): State<AppState>,
    Path(game_id): Path<u64>,
    Json(req): Json<DecideWagerReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    use crate::signing::wager_hold;
    let fail = |status: StatusCode, error: &str| {
        (
            status,
            Json(serde_json::json!({ "ok": false, "error": error })),
        )
    };
    if !admin_token_ok(&state, &req.admin_token) {
        return Err(fail(StatusCode::UNAUTHORIZED, "Wrong admin token"));
    }
    let pool = state.store.pool();
    let hold = wager_hold::get(&pool, game_id)
        .await
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "No hold on this game"))?;
    if hold.decided_at.is_some() {
        return Err(fail(StatusCode::CONFLICT, "This hold is already decided"));
    }
    let key = |s: &str| {
        Pubkey::from_str(s)
            .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "bad stored wallet"))
    };
    let (white, black) = (key(&hold.white)?, key(&hold.black)?);
    let winner = match req.decision.as_str() {
        "as_played" => hold.winner.as_deref().map(key).transpose()?,
        "white" => Some(white),
        "black" => Some(black),
        "draw" => None,
        _ => {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "decision must be as_played, white, black or draw",
            ))
        }
    };
    let review = wager_hold::review_keypair().ok_or_else(|| {
        fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "The review key is not set on this server",
        )
    })?;
    // The on-chain text is public, so it never says why.
    let ix = crate::signing::solana::resolve_dispute_ix(
        &state.program_id,
        game_id,
        &white,
        &black,
        &review.pubkey(),
        "fair play review decided",
        winner.as_ref(),
    );
    let rpc_url = state.config.solana_rpc_url.clone();
    let sig = tokio::task::spawn_blocking(move || {
        let rpc = crate::signing::solana::make_rpc(&rpc_url).map_err(|e| e.to_string())?;
        crate::signing::solana::sign_and_submit(&rpc, &review, &[ix]).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?
    .map_err(|e| {
        fail(
            StatusCode::BAD_GATEWAY,
            &crate::signing::solana::redact_urls_in(&e),
        )
    })?;
    if let Err(e) =
        wager_hold::record_decision(&pool, game_id, &req.decision, &req.note, &sig.to_string())
            .await
    {
        error!("[wager-hold] game {game_id}: decision landed ({sig}) but was not recorded: {e}");
    }
    for wallet in [&hold.white, &hold.black] {
        crate::signing::fair_play_reviews::record_decision(
            &pool,
            crate::signing::fair_play_reviews::Subject::Game(game_id),
            wallet,
            crate::signing::fair_play_reviews::wager_outcome(&req.decision),
        )
        .await;
    }
    if let Err(e) = crate::signing::fair_play_cases::close_on_game(
        &pool,
        game_id,
        &format!("wager_{}", req.decision),
        &req.note,
        "admin",
    )
    .await
    {
        error!("[wager-hold] game {game_id}: decided, but its cases were not closed: {e}");
    }
    crate::signing::routes::admin::record_admin_decision(
        &state,
        "wager_hold_decided",
        &format!("game:{game_id}"),
        &format!("{}: {}", req.decision, req.note),
    )
    .await;
    Ok(Json(
        serde_json::json!({ "ok": true, "signature": sig.to_string() }),
    ))
}

#[derive(Deserialize)]
pub struct NotifyDisputeReq {
    pub game_id: i64,
    pub challenger_wallet: String,
    pub reason: String,
    pub tx_signature: String,
}

#[derive(Serialize)]
pub struct NotifyDisputeResp {
    pub ok: bool,
    pub case_id: String,
}

#[derive(Deserialize)]
pub struct ResolveDisputeReq {
    pub game_id: i64,
    pub decision: String,
    pub resolution_text: String,
    pub admin_token: String,
    pub white_wallet: String,
    pub black_wallet: String,
}

#[derive(Serialize)]
pub struct ResolveDisputeResp {
    pub ok: bool,
    pub tx_sig: String,
}

pub async fn notify_dispute(
    State(state): State<AppState>,
    caller: crate::signing::auth::RequireWallet,
    Json(req): Json<NotifyDisputeReq>,
) -> Result<Json<NotifyDisputeResp>, StatusCode> {
    // The row and the operator email name the challenger, so only that wallet may file it.
    if caller.0 != req.challenger_wallet {
        return Err(StatusCode::FORBIDDEN);
    }
    let pool = state.store.pool();
    let disputes = DisputeRepository::new(pool.clone());

    disputes
        .insert(req.game_id, &req.challenger_wallet, &req.reason)
        .await
        .map_err(|e| {
            error!("[dispute] DB insert failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    info!(
        "[dispute] Game {} disputed by {} — tx {}",
        req.game_id, req.challenger_wallet, req.tx_signature
    );

    send_dispute_notification_email(req.game_id, &req.challenger_wallet, &req.reason).await;

    Ok(Json(NotifyDisputeResp {
        ok: true,
        case_id: format!("DISP-{}", req.game_id),
    }))
}

pub async fn get_dispute_status(
    State(state): State<AppState>,
    Path(game_id): Path<i64>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let pool = state.store.pool();
    let disputes = DisputeRepository::new(pool);

    match disputes.get(game_id).await.map_err(|e| {
        error!("[dispute] DB get failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })? {
        Some(rec) => Ok(Json(serde_json::json!({
            "game_id": rec.game_id,
            "status": rec.status,
            "decision": rec.decision,
            "resolution_text": rec.resolution_text,
            "tx_sig": rec.tx_sig,
            "notified_at": rec.notified_at,
            "resolved_at": rec.resolved_at,
        }))),
        None => Err(StatusCode::NOT_FOUND),
    }
}

pub async fn resolve_dispute(
    State(state): State<AppState>,
    Json(req): Json<ResolveDisputeReq>,
) -> Result<Json<ResolveDisputeResp>, StatusCode> {
    let expected = env::var("ADMIN_TOKEN").unwrap_or_default();
    if expected.is_empty() || !constant_time_eq(&req.admin_token, &expected) {
        warn!("[dispute] resolve rejected — bad admin token");
        return Err(StatusCode::UNAUTHORIZED);
    }

    // Load dispute_authority keypair — accepts either a JSON file path or a
    // base58 string, same as every other authority key (see AppState::new).
    let authority_key = env::var("DISPUTE_AUTHORITY_KEYPAIR").map_err(|_| {
        error!("[dispute] DISPUTE_AUTHORITY_KEYPAIR not set");
        StatusCode::SERVICE_UNAVAILABLE
    })?;
    let authority = crate::signing::load_keypair_from_env_value(&authority_key).map_err(|e| {
        error!("[dispute] DISPUTE_AUTHORITY_KEYPAIR is set but invalid: {e}");
        StatusCode::SERVICE_UNAVAILABLE
    })?;

    let winner: Option<Pubkey> = match req.decision.as_str() {
        "WHITE_WINS" => {
            Some(Pubkey::from_str(&req.white_wallet).map_err(|_| StatusCode::BAD_REQUEST)?)
        }
        "BLACK_WINS" => {
            Some(Pubkey::from_str(&req.black_wallet).map_err(|_| StatusCode::BAD_REQUEST)?)
        }
        "DRAW" | "DISMISS" => None,
        _ => return Err(StatusCode::BAD_REQUEST),
    };

    let tx_sig = submit_resolve_dispute_tx(
        &state,
        &authority,
        req.game_id as u64,
        &req.resolution_text,
        winner,
        &req.white_wallet,
        &req.black_wallet,
    )
    .await
    .map_err(|e| {
        error!("[dispute] on-chain resolve failed: {e}");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let pool = state.store.pool();
    let disputes = DisputeRepository::new(pool);
    disputes
        .set_resolved(req.game_id, &req.decision, &req.resolution_text, &tx_sig)
        .await
        .map_err(|e| {
            error!("[dispute] DB update failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    // Email both players
    send_resolution_email(
        req.game_id,
        &req.decision,
        &req.resolution_text,
        &tx_sig,
        &req.white_wallet,
        &req.black_wallet,
    )
    .await;

    info!(
        "[dispute] Game {} resolved — {} — tx {}",
        req.game_id, req.decision, tx_sig
    );

    Ok(Json(ResolveDisputeResp { ok: true, tx_sig }))
}

#[derive(Deserialize)]
pub struct RecoverStuckDelegationReq {
    pub game_id: u64,
    pub admin_token: String,
    pub white_wallet: String,
    pub black_wallet: String,
}

#[derive(Serialize)]
pub struct RecoverStuckDelegationResp {
    pub ok: bool,
    pub tx_sig: String,
}

pub async fn recover_stuck_delegation(
    State(state): State<AppState>,
    Json(req): Json<RecoverStuckDelegationReq>,
) -> Result<Json<RecoverStuckDelegationResp>, StatusCode> {
    let expected = env::var("ADMIN_TOKEN").unwrap_or_default();
    if expected.is_empty() || !constant_time_eq(&req.admin_token, &expected) {
        warn!("[dispute] recover_stuck_delegation rejected — bad admin token");
        return Err(StatusCode::UNAUTHORIZED);
    }

    let authority_key = env::var("DISPUTE_AUTHORITY_KEYPAIR").map_err(|_| {
        error!("[dispute] DISPUTE_AUTHORITY_KEYPAIR not set");
        StatusCode::SERVICE_UNAVAILABLE
    })?;
    let authority = crate::signing::load_keypair_from_env_value(&authority_key).map_err(|e| {
        error!("[dispute] DISPUTE_AUTHORITY_KEYPAIR is set but invalid: {e}");
        StatusCode::SERVICE_UNAVAILABLE
    })?;

    let white = Pubkey::from_str(&req.white_wallet).map_err(|_| StatusCode::BAD_REQUEST)?;
    let black = Pubkey::from_str(&req.black_wallet).map_err(|_| StatusCode::BAD_REQUEST)?;
    let program_id = Pubkey::from_str(&state.config.program_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let ix = crate::signing::solana::recover_stuck_delegation_ix(
        &program_id,
        req.game_id,
        &white,
        &black,
        &authority.pubkey(),
    );

    let rpc = crate::signing::solana::rpc::make_async_rpc(&state.config.solana_rpc_url)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let blockhash = rpc.get_latest_blockhash().await.map_err(|e| {
        error!("[dispute] recover_stuck_delegation blockhash fetch failed: {e}");
        StatusCode::BAD_GATEWAY
    })?;
    let tx = solana_sdk::transaction::Transaction::new_signed_with_payer(
        &[ix],
        Some(&authority.pubkey()),
        &[&authority],
        blockhash,
    );
    let sig = rpc
        .send_sdk_and_confirm_transaction(&tx)
        .await
        .map_err(|e| {
            error!("[dispute] recover_stuck_delegation on-chain call failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    info!(
        "[dispute] game {} stuck-delegation escrow recovered — tx {}",
        req.game_id, sig
    );

    Ok(Json(RecoverStuckDelegationResp {
        ok: true,
        tx_sig: sig.to_string(),
    }))
}

async fn submit_resolve_dispute_tx(
    state: &AppState,
    authority: &solana_sdk::signature::Keypair,
    game_id: u64,
    resolution: &str,
    winner: Option<Pubkey>,
    white_wallet: &str,
    black_wallet: &str,
) -> anyhow::Result<String> {
    use solana_sdk::transaction::Transaction;

    let rpc = crate::signing::solana::rpc::make_async_rpc(&state.config.solana_rpc_url)?;
    let program_id = Pubkey::from_str(&state.config.program_id)?;
    let white = Pubkey::from_str(white_wallet)?;
    let black = Pubkey::from_str(black_wallet)?;
    let ix = crate::signing::solana::resolve_dispute_ix(
        &program_id,
        game_id,
        &white,
        &black,
        &authority.pubkey(),
        resolution,
        winner.as_ref(),
    );

    let blockhash = rpc.get_latest_blockhash().await?;
    let tx = Transaction::new_signed_with_payer(
        &[ix],
        Some(&authority.pubkey()),
        &[authority],
        blockhash,
    );

    let sig = rpc.send_sdk_and_confirm_transaction(&tx).await?;
    Ok(sig.to_string())
}

async fn send_dispute_notification_email(game_id: i64, challenger: &str, reason: &str) {
    let key = match env::var("SENDGRID_API_KEY") {
        Ok(k) if !k.is_empty() => k,
        _ => {
            warn!("[dispute] SENDGRID_API_KEY not set — skipping email");
            return;
        }
    };

    let body = serde_json::json!({
        "personalizations": [{ "to": [{ "email": DISPUTE_NOTIFY_EMAIL }] }],
        "from": { "email": FROM_EMAIL, "name": "XFChess Fair Play" },
        "subject": format!("[DISPUTE] Game #{game_id} — dispute raised"),
        "content": [{
            "type": "text/plain",
            "value": format!(
                "A dispute has been raised.\n\nGame ID: {game_id}\nChallenger wallet: {challenger}\nReason: {reason}\n\nResolve via:\nPOST /admin/dispute/resolve\n{{ \"game_id\": {game_id}, \"decision\": \"WHITE_WINS|BLACK_WINS|DRAW|DISMISS\", \"resolution_text\": \"...\", \"admin_token\": \"<token>\", \"white_wallet\": \"...\", \"black_wallet\": \"...\" }}"
            )
        }]
    });

    send_sendgrid(&key, body).await;
}

async fn send_resolution_email(
    game_id: i64,
    decision: &str,
    resolution_text: &str,
    tx_sig: &str,
    white_wallet: &str,
    black_wallet: &str,
) {
    let key = match env::var("SENDGRID_API_KEY") {
        Ok(k) if !k.is_empty() => k,
        _ => {
            warn!("[dispute] SENDGRID_API_KEY not set — skipping resolution email");
            return;
        }
    };

    let solscan = format!("https://solscan.io/tx/{tx_sig}");
    let body_text = format!(
        "Your dispute for game #{game_id} has been resolved.\n\nDecision: {decision}\nReason: {resolution_text}\n\nTransaction: {solscan}\n\nTo appeal within 14 days, email fairplay@xfchess.com with your wallet address and game ID."
    );

    for wallet in [white_wallet, black_wallet] {
        let body = serde_json::json!({
            "personalizations": [{ "to": [{ "email": DISPUTE_NOTIFY_EMAIL }] }],
            "from": { "email": FROM_EMAIL, "name": "XFChess Fair Play" },
            "subject": format!("[RESOLVED] Dispute for game #{game_id} — {decision}"),
            "content": [{ "type": "text/plain", "value": format!("Wallet: {wallet}\n\n{body_text}") }]
        });
        send_sendgrid(&key, body).await;
    }
}

async fn send_sendgrid(api_key: &str, body: serde_json::Value) {
    let client = reqwest::Client::new();
    let url = env::var("SENDGRID_API_URL")
        .unwrap_or_else(|_| "https://api.sendgrid.com/v3/mail/send".to_string());
    if let Err(e) = client
        .post(&url)
        .header("Authorization", format!("Bearer {api_key}"))
        .timeout(std::time::Duration::from_secs(10))
        .json(&body)
        .send()
        .await
    {
        error!("[dispute] SendGrid request failed: {e}");
    }
}
