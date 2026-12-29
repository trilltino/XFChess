//! The public Solana Actions ("Blinks") for tournaments: join, claim a prize, fund a
//! sponsored prize. Blink clients on other sites call these, so `actions_cors`
//! (infrastructure) opens them to every origin; errors are `ActionError` JSON.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::{Signature, Signer as _};
use std::collections::HashMap;
use std::str::FromStr;
use std::time::Duration;
use tracing::{info, warn};

use crate::signing::routes::tournament::{
    admit_registered_player, instruction_discriminator, landed_transaction,
    transaction_has_instruction, AdmissionRefusal, JoinPassword,
};
use crate::signing::solana::tournament_account::{
    fetch_prize_ledger, fetch_registered_players, RegisteredPlayer,
};
use crate::signing::storage::tournament::TournamentStatus;
use crate::signing::{
    blinks::core::{
        build_start_tournament_transactions, check_wallet_balance, claim_instructions,
        fund_prize_instructions, join_card, register_instructions, validate_registration,
        ActionMetadata, BalanceResult, RegisterTransactionRequest, TransactionResponse,
        ValidationResult,
    },
    routes::rpc_proxy::ClientIp,
    sponsor::{self, Purpose},
    AppState, TournamentTrigger,
};
use serde::Deserialize;
use xfchess_platform_api::money;

pub fn blinks_routes() -> Router<AppState> {
    Router::new()
        .route("/tournament/{id}", get(get_tournament_action))
        .route("/tournament/{id}/register", post(register_transaction))
        .route(
            "/tournament/{id}/register/confirm",
            post(confirm_registration),
        )
        .route("/tournament/{id}/check-balance", get(check_balance))
        .route(
            "/tournament/{id}/validate",
            post(validate_registration_endpoint),
        )
        .route("/tournament/{id}/claim-prize", get(get_claim_prize_action))
        .route(
            "/tournament/{id}/claim-prize",
            post(claim_prize_transaction),
        )
        .route("/tournament/{id}/fund-prize", get(get_fund_prize_action))
        .route("/tournament/{id}/fund-prize", post(fund_prize_transaction))
}

/// Returns authority-signed transactions, so the caller must mount it behind the admin
/// middleware (`build_app_router` does). It must not join `blinks_routes`, which is public.
pub fn blinks_admin_routes() -> Router<AppState> {
    Router::new().route("/admin/tournament/{id}/start", post(start_tournament))
}

/// An `ActionError`: a status, and a message the Blink client shows the player.
#[derive(Debug)]
pub struct ActionFailure {
    status: StatusCode,
    message: String,
}

impl IntoResponse for ActionFailure {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "message": self.message })),
        )
            .into_response()
    }
}

fn fail(status: StatusCode, message: impl Into<String>) -> ActionFailure {
    ActionFailure {
        status,
        message: message.into(),
    }
}

impl From<AdmissionRefusal> for ActionFailure {
    fn from(refusal: AdmissionRefusal) -> Self {
        fail(refusal.status(), refusal.message())
    }
}

impl From<sponsor::Refusal> for ActionFailure {
    fn from((status, message): sponsor::Refusal) -> Self {
        fail(status, message)
    }
}

/// Nobody signs in to use a Blink, so its free transactions count against the caller's
/// address: otherwise anyone could use up another wallet's.
fn counted(ip: &ClientIp) -> String {
    format!("ip:{}", ip.0)
}

fn wallet(account: &str) -> Result<Pubkey, ActionFailure> {
    Pubkey::from_str(account).map_err(|_| fail(StatusCode::BAD_REQUEST, "Invalid wallet address"))
}

async fn stored_tournament(
    state: &AppState,
    id: u64,
) -> Result<crate::signing::storage::tournament::TournamentRecord, ActionFailure> {
    state
        .tournament_store
        .get(id)
        .await
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "Tournament not found"))
}

/// Whether a USDC prize sits in escrow; `None` when the chain cannot be read.
async fn usdc_prize_funded(state: &AppState, id: u64) -> Option<bool> {
    let rpc_url = state.config.solana_rpc_url.clone();
    let program_id = state.program_id;
    tokio::task::spawn_blocking(move || {
        let rpc = crate::signing::solana::make_rpc(&rpc_url).ok()?;
        fetch_prize_ledger(&rpc, &program_id, id)
            .ok()
            .map(|ledger| ledger.usdc_prize_funded)
    })
    .await
    .ok()
    .flatten()
}

#[derive(Deserialize)]
struct ConfirmRegistrationRequest {
    account: String,
    signature: String,
}

async fn get_tournament_action(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<ActionMetadata>, ActionFailure> {
    let tournament = stored_tournament(&state, id).await?;
    let funded = if tournament.usdc_mint.is_some() {
        usdc_prize_funded(&state, id).await
    } else {
        None
    };
    Ok(Json(join_card(&tournament, funded)))
}

async fn register_transaction(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<RegisterTransactionRequest>,
) -> Result<Json<TransactionResponse>, ActionFailure> {
    let player = wallet(&req.account)?;
    let tournament = stored_tournament(&state, id).await?;

    // The roster applies these again when it records the sign-up. They run first too,
    // so nobody is asked to pay into a tournament whose roster would refuse them.
    let refusal = if tournament.status != TournamentStatus::Registration {
        Some(AdmissionRefusal::NotInRegistration)
    } else if tournament.players.contains(&req.account) {
        Some(AdmissionRefusal::AlreadyRegistered)
    } else if tournament.is_full() {
        Some(AdmissionRefusal::Full)
    } else if tournament.password_hash.is_some() {
        Some(AdmissionRefusal::PasswordRequired)
    } else {
        None
    };
    if let Some(refusal) = refusal {
        return Err(refusal.into());
    }
    crate::signing::routes::tournament::entry_checks(
        &state.store.pool(),
        &tournament,
        &req.account,
    )
    .await?;
    let validation = validate_registration(
        id,
        &player,
        &state.tournament_store,
        &state.elo_cache,
        &state.identity_vault,
        None,
    )
    .await
    .map_err(|e| fail(StatusCode::NOT_FOUND, e.to_string()))?;
    if !validation.valid {
        return Err(fail(
            StatusCode::FORBIDDEN,
            validation
                .error
                .unwrap_or_else(|| "You cannot register for this tournament".into()),
        ));
    }

    let entry = match tournament.entry_fee_units() {
        Some(fee) if fee > 0 => format!("{} entry fee", money::usdc(fee)),
        _ => "free entry".to_string(),
    };
    let (message, fee) = (
        format!("Register for {} ({entry})", tournament.name),
        tournament.entry_fee_units().unwrap_or(0),
    );
    let (program_id, host) = (state.program_id, state.vps_authority.pubkey());
    let transaction = sponsor::prepare(
        &state,
        &counted(&ip),
        "blink_register",
        Purpose::New,
        move |rpc, _| register_instructions(rpc, &program_id, &tournament, &player, &host),
    )
    .await?;
    let tx_response = TransactionResponse::new(transaction, fee)
        .with_message(message)
        .then_post(format!("/api/actions/tournament/{id}/register/confirm"));

    info!("[blinks] Built registration transaction for tournament {id} wallet {player}");
    Ok(Json(tx_response))
}

/// How long the callback waits for its RPC node to see a transaction the wallet's
/// node already confirmed.
const CONFIRM_ATTEMPTS: u32 = 10;
const CONFIRM_RETRY: Duration = Duration::from_secs(2);

/// Reads `player`'s registration back from the chain: the transaction must be that
/// wallet's `register_player` for this tournament, and the wallet must be on the
/// tournament's on-chain roster, which also gives the rating the program recorded.
fn verify_on_chain_registration(
    rpc_url: &str,
    program_id: Pubkey,
    id: u64,
    max_players: u16,
    player: Pubkey,
    signature: Signature,
) -> Result<RegisteredPlayer, ActionFailure> {
    let rpc = crate::signing::solana::make_rpc(rpc_url).map_err(|_| {
        fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Solana is unreachable; try again shortly",
        )
    })?;
    let mut landed = None;
    for _ in 0..CONFIRM_ATTEMPTS {
        match landed_transaction(&rpc, &signature) {
            Ok(transaction) => {
                landed = Some(transaction);
                break;
            }
            Err(StatusCode::ACCEPTED) => std::thread::sleep(CONFIRM_RETRY),
            Err(StatusCode::UNPROCESSABLE_ENTITY) => {
                return Err(fail(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "That registration transaction failed",
                ))
            }
            Err(_) => {
                return Err(fail(
                    StatusCode::BAD_GATEWAY,
                    "Could not read the transaction; try again shortly",
                ))
            }
        }
    }
    let transaction = landed.ok_or_else(|| {
        fail(
            StatusCode::GATEWAY_TIMEOUT,
            "Your registration is still confirming. Once it lands you are added within a minute.",
        )
    })?;
    let tournament_pda = Pubkey::find_program_address(
        &[crate::signing::solana::TOURNAMENT_SEED, &id.to_le_bytes()],
        &program_id,
    )
    .0;
    if !transaction_has_instruction(
        &transaction,
        program_id,
        &instruction_discriminator("register_player"),
        id,
        player,
        &[player, tournament_pda],
    ) {
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "That transaction is not this wallet's registration for this tournament",
        ));
    }
    fetch_registered_players(&rpc, &program_id, id, max_players)
        .map_err(|e| {
            warn!("[blinks] could not read the roster of tournament {id}: {e}");
            fail(
                StatusCode::BAD_GATEWAY,
                "Could not read the tournament; try again shortly",
            )
        })?
        .into_iter()
        .find(|registered| registered.wallet == player)
        .ok_or_else(|| {
            fail(
                StatusCode::CONFLICT,
                "This wallet is not on the tournament's on-chain roster",
            )
        })
}

/// The Join Blink's callback (`links.next`): once the wallet's registration has
/// confirmed, the client posts `{account, signature}` here and shows the card returned.
/// The roster is written only from what the chain shows, never from the request.
async fn confirm_registration(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<ConfirmRegistrationRequest>,
) -> Result<Json<ActionMetadata>, ActionFailure> {
    let player = wallet(&req.account)?;
    let signature = Signature::from_str(&req.signature)
        .map_err(|_| fail(StatusCode::BAD_REQUEST, "Invalid transaction signature"))?;
    let tournament = stored_tournament(&state, id).await?;

    let rpc_url = state.config.solana_rpc_url.clone();
    let program_id = state.program_id;
    let max_players = tournament.max_players;
    let registered = tokio::task::spawn_blocking(move || {
        verify_on_chain_registration(&rpc_url, program_id, id, max_players, player, signature)
    })
    .await
    .map_err(|_| {
        fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Registration check failed",
        )
    })??;

    match admit_registered_player(
        &state.tournament_store,
        id,
        &player,
        registered.elo,
        JoinPassword::Unavailable,
        Some(&req.signature),
    )
    .await
    {
        Ok(player_count) => {
            if let Some(trigger) = &state.tournament_trigger {
                let _ = trigger
                    .send(TournamentTrigger::PlayerJoined {
                        tournament_id: id,
                        player_count,
                    })
                    .await;
            }
            info!("[blinks] Registration confirmed for tournament {id} player {player} ({player_count} total)");
        }
        // A repeated callback, or the chain sync got there first.
        Err(AdmissionRefusal::AlreadyRegistered) => {}
        Err(refusal) => {
            warn!("[blinks] on-chain registration of {player} for {id} kept off the roster: {refusal:?}");
            return Err(refusal.into());
        }
    }
    Ok(Json(ActionMetadata::completed(
        tournament.name,
        "You're registered. Open XFChess with this wallet when the tournament starts to play \
         your games."
            .to_string(),
        "Registered",
    )))
}

async fn check_balance(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<BalanceResult>, StatusCode> {
    let wallet_str = params.get("wallet").ok_or(StatusCode::BAD_REQUEST)?;
    let wallet_pubkey = Pubkey::from_str(wallet_str).map_err(|_| StatusCode::BAD_REQUEST)?;

    let balance = check_wallet_balance(&wallet_pubkey, id, &state.tournament_store)
        .await
        .map_err(|e| {
            tracing::error!("Failed to check balance: {:?}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    Ok(Json(balance))
}

async fn validate_registration_endpoint(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<ValidationResult>, StatusCode> {
    let wallet_str = body
        .get("account")
        .and_then(|v| v.as_str())
        .ok_or(StatusCode::BAD_REQUEST)?;

    let wallet_pubkey = Pubkey::from_str(wallet_str).map_err(|_| StatusCode::BAD_REQUEST)?;

    let ip_address = body
        .get("ip_address")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let validation = validate_registration(
        id,
        &wallet_pubkey,
        &state.tournament_store,
        &state.elo_cache,
        &state.identity_vault,
        ip_address,
    )
    .await
    .map_err(|e| {
        tracing::error!("Validation failed: {:?}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    info!(
        "[blinks] Validation for tournament {} wallet {}: valid={}",
        id, wallet_str, validation.valid
    );

    Ok(Json(validation))
}

async fn get_claim_prize_action(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<ActionMetadata>, ActionFailure> {
    let tournament = stored_tournament(&state, id).await?;
    let title = format!("Claim your prize: {}", tournament.name);
    let description = format!(
        "Prize pool {}. Winners are paid automatically when the tournament ends; if your \
         share has not arrived, claim it here with the wallet you played with.",
        money::usdc(tournament.usdc_prize_units)
    );
    if tournament.status != TournamentStatus::Completed {
        return Ok(Json(ActionMetadata::unavailable(
            title,
            description,
            "Prizes are paid when the tournament ends",
        )));
    }
    Ok(Json(ActionMetadata::offering(
        title,
        description,
        "Claim prize".to_string(),
        format!("/api/actions/tournament/{id}/claim-prize"),
    )))
}

async fn claim_prize_transaction(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<RegisterTransactionRequest>,
) -> Result<Json<TransactionResponse>, ActionFailure> {
    let claimant = wallet(&req.account)?;
    let program_id = state.program_id;
    let transaction = sponsor::prepare(
        &state,
        &counted(&ip),
        "blink_claim",
        Purpose::UnderWay,
        move |rpc, payer| claim_instructions(rpc, &program_id, id, &claimant, payer),
    )
    .await?;
    let tx_response = TransactionResponse::new(transaction, 0)
        .with_message(format!("Claim your prize from tournament {id}"));

    info!("[blinks] Built claim_prize transaction for tournament {id} wallet {claimant}");
    Ok(Json(tx_response))
}

/// The sponsor's "Fund prize" action: one transfer of the planned USDC prize
/// into the tournament's escrow, signed by the sponsor's own wallet.
async fn get_fund_prize_action(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<ActionMetadata>, ActionFailure> {
    let tournament = stored_tournament(&state, id).await?;
    if tournament.usdc_mint.is_none() || tournament.usdc_prize_units == 0 {
        return Err(fail(
            StatusCode::NOT_FOUND,
            "This tournament has no sponsored prize",
        ));
    }
    let amount = money::usdc(tournament.usdc_prize_units);
    let title = format!("Fund the prize: {}", tournament.name);
    let description = format!(
        "Put up the {amount} prize for this tournament. It is held by the tournament \
         until the winners are paid; if the tournament is cancelled it comes back to you."
    );
    if usdc_prize_funded(&state, id).await == Some(true) {
        return Ok(Json(ActionMetadata::unavailable(
            title,
            description,
            "Prize funded",
        )));
    }
    Ok(Json(ActionMetadata::offering(
        title,
        description,
        format!("Fund {amount}"),
        format!("/api/actions/tournament/{id}/fund-prize"),
    )))
}

async fn fund_prize_transaction(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<RegisterTransactionRequest>,
) -> Result<Json<TransactionResponse>, ActionFailure> {
    let sponsor = wallet(&req.account)?;
    let tournament = stored_tournament(&state, id).await?;

    let (program_id, planned) = (state.program_id, tournament.usdc_prize_units);
    let transaction = sponsor::prepare(
        &state,
        &counted(&ip),
        "blink_fund_prize",
        Purpose::New,
        move |rpc, _| fund_prize_instructions(rpc, &program_id, id, &sponsor, planned),
    )
    .await?;
    let tx_response = TransactionResponse::new(transaction, 0).with_message(format!(
        "Fund the {} prize of tournament {id}",
        money::usdc(planned)
    ));

    info!("[blinks] Built fund_usdc_prize transaction for tournament {id} wallet {sponsor}");
    Ok(Json(tx_response))
}

async fn start_tournament(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let tournament = state
        .tournament_store
        .get(id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    if tournament.status != TournamentStatus::Registration {
        return Err(StatusCode::CONFLICT);
    }

    let txs = build_start_tournament_transactions(
        id,
        &state.tournament_store,
        &state.program_id,
        &state.vps_authority,
        &state.vps_authority.pubkey(),
    )
    .await
    .map_err(|e| {
        tracing::error!(
            "[blinks] build_start_tournament_transactions failed for {}: {:?}",
            id,
            e
        );
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    info!(
        "[blinks] start_tournament broadcast {} txs for tournament {}",
        txs.len(),
        id
    );
    Ok(Json(
        serde_json::json!({ "ok": true, "tx_count": txs.len(), "transactions": txs }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_router_creation() {
        let _router = blinks_routes();
    }

    #[tokio::test]
    async fn action_errors_carry_a_message_body() -> anyhow::Result<()> {
        let response = fail(StatusCode::CONFLICT, "Tournament full").into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = axum::body::to_bytes(response.into_body(), 1024).await?;
        let json: serde_json::Value = serde_json::from_slice(&body)?;
        assert_eq!(json, serde_json::json!({ "message": "Tournament full" }));
        Ok(())
    }
}
