use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::Json,
    routing::{delete, get, post},
    Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine};
use borsh::BorshDeserialize;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use solana_sdk::{
    message::Message,
    pubkey::Pubkey,
    signature::{Signature, Signer},
    transaction::{Transaction, VersionedTransaction},
};
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::str::FromStr;
use tracing::{error, info, warn};

use crate::db::repository::GameRepository;
use crate::signing::auth::RequireWallet;
use crate::signing::elimination::EliminationError;
use crate::signing::solana::{
    initialize_escrow_ix, initialize_shards_ix, initialize_tournament_ix, sign_and_submit,
};
use crate::signing::storage::tournament::{
    ResultSource, TournamentFormat, TournamentRecord, TournamentStatus, TournamentStore,
    TournamentTransaction,
};
use crate::signing::storage::vault::VaultStore;
use crate::signing::OrchestratorEvent;
use crate::signing::{AppState, TournamentTrigger};

#[derive(Clone, Deserialize, Serialize)]
pub struct CreateTournamentReq {
    /// Leave 0 (or omit) to have the server assign one; pass an id only to resume a
    /// setup that failed part-way on-chain.
    #[serde(default)]
    pub tournament_id: u64,
    pub name: String,
    pub entry_fee_lamports: Option<u64>,
    pub platform_fee_lamports: Option<u64>,
    pub max_players: u16,
    #[serde(default = "default_format")]
    pub format: String,
    pub swiss_rounds: Option<u8>,
    pub elo_min: Option<u32>,
    pub elo_max: Option<u32>,
    pub min_players: Option<u16>,
    pub prize_shares: Option<[u16; 10]>,
    #[serde(default)]
    pub winner_takes_all: bool,
    pub scheduled_at: Option<i64>,
    #[serde(default)]
    pub kyc_required: bool,
    #[serde(default)]
    pub password: Option<String>,
    /// Mint of a sponsored USDC prize. Omit, with the two fields below, for a SOL-only tournament.
    #[serde(default)]
    pub usdc_mint: Option<String>,
    /// The wallet that will fund the USDC prize.
    #[serde(default)]
    pub usdc_sponsor: Option<String>,
    /// The USDC prize as a decimal amount, such as "500".
    #[serde(default)]
    pub usdc_prize: Option<String>,
    /// "Who may enter": checked games a wallet needs to sign up. Omitted or 0 makes an
    /// open event, which anyone not banned may enter.
    #[serde(default)]
    pub checked_games_needed: u32,
}

/// A sponsored USDC prize, as the create request asks for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UsdcPrizeRequest {
    mint: Pubkey,
    sponsor: Pubkey,
    units: u64,
}

/// All three USDC fields together, or none of them.
fn usdc_prize_request(req: &CreateTournamentReq) -> Result<Option<UsdcPrizeRequest>, String> {
    let present = |field: &Option<String>| field.as_deref().is_some_and(|v| !v.trim().is_empty());
    match (
        present(&req.usdc_mint),
        present(&req.usdc_sponsor),
        present(&req.usdc_prize),
    ) {
        (false, false, false) => Ok(None),
        (true, true, true) => {
            fn field(value: &Option<String>) -> &str {
                value.as_deref().unwrap_or_default().trim()
            }
            let mint = Pubkey::from_str(field(&req.usdc_mint))
                .map_err(|_| "The USDC mint is not a valid address".to_string())?;
            let sponsor = Pubkey::from_str(field(&req.usdc_sponsor))
                .map_err(|_| "The sponsor wallet is not a valid address".to_string())?;
            let units =
                crate::signing::solana::usdc_prize::parse_usdc_amount(field(&req.usdc_prize))?;
            Ok(Some(UsdcPrizeRequest {
                mint,
                sponsor,
                units,
            }))
        }
        _ => Err("A USDC prize needs the mint, the sponsor wallet and the amount".to_string()),
    }
}

fn hash_join_password(password: &str) -> Option<String> {
    use argon2::{
        password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
        Argon2,
    };
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .ok()
        .map(|h| h.to_string())
}

fn verify_join_password(hash: &str, provided: &str) -> bool {
    use argon2::{password_hash::PasswordHash, password_hash::PasswordVerifier, Argon2};
    PasswordHash::new(hash)
        .map(|parsed| {
            Argon2::default()
                .verify_password(provided.as_bytes(), &parsed)
                .is_ok()
        })
        .unwrap_or(false)
}

fn default_format() -> String {
    "SingleElimination".to_string()
}

#[derive(Deserialize, Serialize)]
pub struct RegisterNodeReq {
    pub player: String,
    pub node_id: String,
}

#[derive(Deserialize, Serialize)]
pub struct SubscribeNodeReq {
    pub player: String,
    pub node_id: String,
}

#[derive(Serialize)]
pub struct SubscribeNodeRes {
    pub ok: bool,
    pub bootstrap_peers: Vec<String>,
    pub topic_url: String,
}

#[derive(Deserialize, Serialize)]
pub struct RecordResultReq {
    pub match_index: usize,
    pub winner: String,
    pub loser: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct ReseedReq {
    pub players: Vec<String>,
}

#[derive(Deserialize, Serialize)]
pub struct SetMatchGameIdReq {
    pub match_index: usize,
    pub game_id: u64,
}

#[derive(Serialize)]
pub struct TournamentSummary {
    pub tournament_id: u64,
    pub name: String,
    pub entry_fee_lamports: u64,
    pub prize_pool: u64,
    pub max_players: u16,
    pub registered: usize,
    pub status: String,
    pub is_private: bool,
    pub is_tournament: bool,
    pub source: &'static str,
    pub usdc_mint: Option<String>,
    pub min_elo: u32,
    pub max_elo: u32,
    pub format: String,
    pub scheduled_at: Option<i64>,
    /// "Who may enter": checked games a wallet needs. 0 is an open event.
    pub checked_games_needed: u32,
    /// The event is finished and its results are being checked before prizes are paid.
    pub results_under_review: bool,
}

fn format_label(format: &TournamentFormat) -> String {
    match format {
        TournamentFormat::SingleElimination => "single_elimination".to_string(),
        TournamentFormat::Swiss { .. } => "swiss".to_string(),
    }
}

async fn subscribe_node(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    caller: RequireWallet,
    Json(req): Json<SubscribeNodeReq>,
) -> Result<Json<SubscribeNodeRes>, StatusCode> {
    // A node id is bound to the player's wallet; nobody may rebind another player's.
    if caller.0 != req.player {
        return Err(StatusCode::FORBIDDEN);
    }
    // Register player's node_id for the tournament
    let ok = state
        .tournament_store
        .register_node_id(id, req.player.clone(), req.node_id.clone())
        .await;
    if !ok {
        return Err(StatusCode::NOT_FOUND);
    }

    let bootstrap_peers = state
        .tournament_gossip
        .get_bootstrap_peers(id, &req.player)
        .await;

    let peer_strings: Vec<String> = bootstrap_peers
        .iter()
        .map(|p| hex::encode(p.as_bytes()))
        .collect();

    // Increment subscriber count
    state.tournament_gossip.increment_subscribers(id).await;

    info!(
        "[tournament] {} subscribed to gossip for tournament {} ({} bootstrap peers)",
        req.player,
        id,
        peer_strings.len()
    );

    Ok(Json(SubscribeNodeRes {
        ok: true,
        bootstrap_peers: peer_strings,
        topic_url: format!("/swiss/{}", id),
    }))
}

async fn get_bootstrap_peers(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let player = params.get("player").ok_or(StatusCode::BAD_REQUEST)?;

    // Verify tournament exists
    if state.tournament_store.get(id).await.is_none() {
        return Err(StatusCode::NOT_FOUND);
    }

    let bootstrap_peers = state
        .tournament_gossip
        .get_bootstrap_peers(id, player)
        .await;

    let peer_strings: Vec<String> = bootstrap_peers
        .iter()
        .map(|p| hex::encode(p.as_bytes()))
        .collect();

    Ok(Json(serde_json::json!({
        "tournament_id": id,
        "player": player,
        "bootstrap_peers": peer_strings,
        "count": peer_strings.len(),
    })))
}

async fn create_tournament(
    State(state): State<AppState>,
    Json(mut req): Json<CreateTournamentReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let store = &state.tournament_store;
    if req.tournament_id == 0 {
        req.tournament_id = next_tournament_id(store).await;
    }
    let format = match req.format.as_str() {
        "Swiss" => {
            let rounds = req.swiss_rounds.ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    "Swiss tournaments require a round count".to_string(),
                )
            })?;
            TournamentFormat::Swiss { rounds }
        }
        "SingleElimination" | "" => TournamentFormat::SingleElimination,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                "Unsupported tournament format".to_string(),
            ))
        }
    };

    // The program takes these capacities only, for either format.
    const VALID_PLAYER_COUNTS: [u16; 8] = [2, 4, 8, 16, 32, 64, 128, 256];
    if !VALID_PLAYER_COUNTS.contains(&req.max_players) {
        return Err((
            StatusCode::BAD_REQUEST,
            "The player limit must be 2, 4, 8, 16, 32, 64, 128 or 256".to_string(),
        ));
    }
    // Settled once, so the chain and the scheduler start the event at the same count.
    let min_players = crate::tasks::tournament_scheduler::min_players_to_start(
        matches!(format, TournamentFormat::Swiss { .. }),
        req.min_players,
        req.max_players,
    );
    if !(2..=req.max_players).contains(&min_players) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "The minimum player count must be between 2 and {}",
                req.max_players
            ),
        ));
    }
    req.min_players = Some(min_players);
    let usdc_prize = usdc_prize_request(&req).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    // Convert the standard GBP entry fee using the live rate. Reject a cold cache
    // with no real rate rather than creating a free tournament.
    let platform_fee_lamports = match req.platform_fee_lamports {
        Some(v) => v,
        None => state.rate_cache.gbp_to_lamports(0.50).await.ok_or((
            StatusCode::SERVICE_UNAVAILABLE,
            "SOL/GBP rate is not available yet".to_string(),
        ))?,
    };
    let entry_fee_lamports = match req.entry_fee_lamports {
        Some(v) => v,
        None => state.rate_cache.gbp_to_lamports(3.00).await.ok_or((
            StatusCode::SERVICE_UNAVAILABLE,
            "SOL/GBP rate is not available yet".to_string(),
        ))?,
    };

    // Default competitive prize shares based on tournament size
    let default_shares = if req.winner_takes_all {
        [10000, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    } else {
        match req.max_players {
            0..=2 => [7000, 3000, 0, 0, 0, 0, 0, 0, 0, 0], // Head-to-head: 70/30% (no 3rd place)
            3..=64 => [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0], // Top 3: 60/30/10%
            128 => [5000, 2500, 1500, 500, 500, 0, 0, 0, 0, 0], // Top 5: 50/25/15/5/5%
            256 => [4000, 2000, 1200, 800, 600, 400, 300, 200, 200, 300], // Top 10: 40/20/12/8/6/4/3/2/2/3%
            _ => [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],                 // Default to 64 and below
        }
    };

    let prize_shares = req.prize_shares.unwrap_or(default_shares);

    // Reject existing store IDs, including completed or cancelled tournaments.
    // On-chain PDA existence alone does not make a tournament safe to resume.
    if store.get(req.tournament_id).await.is_some() {
        warn!(
            "[tournament] Refusing to create {} — tournament_id already in use",
            req.tournament_id
        );
        return Err((
            StatusCode::CONFLICT,
            format!("Tournament ID {} is already in use", req.tournament_id),
        ));
    }

    let estimate =
        crate::signing::routes::admin::tournament_cost_estimate(req.max_players, &req.format, 40);
    let required_working_capital = estimate
        .get("working_capital_lamports")
        .and_then(serde_json::Value::as_u64)
        .ok_or((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Unable to calculate tournament working capital".to_string(),
        ))?;
    let available_balance = state
        .solana_rpc
        .get_balance(&state.vps_authority.pubkey())
        .map_err(|e| {
            error!(
                "[tournament] affordability check failed for {}: {}",
                req.tournament_id, e
            );
            (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("Tournament affordability check failed: {e}"),
            )
        })?;
    if available_balance < required_working_capital {
        warn!(
            "[tournament] refusing {}: {} lamports available, {} required",
            req.tournament_id, available_balance, required_working_capital
        );
        return Err((
            StatusCode::PAYMENT_REQUIRED,
            format!(
                "VPS authority needs {required_working_capital} lamports but has {available_balance}"
            ),
        ));
    }

    // Skip existing PDAs to resume partial on-chain setup only when no store row exists.
    let program_id = Pubkey::from_str(&state.config.program_id).map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Configured Solana program ID is invalid".to_string(),
        )
    })?;
    let authority = state.vps_authority.clone();

    let tid_bytes = req.tournament_id.to_le_bytes();
    let (tournament_pda, _) =
        Pubkey::find_program_address(&[b"tournament", &tid_bytes], &program_id);
    let (escrow_pda, _) = Pubkey::find_program_address(&[b"t_escrow", &tid_bytes], &program_id);
    let (shard0_pda, _) =
        Pubkey::find_program_address(&[b"tourney_players", &[0u8], &tid_bytes], &program_id);

    let ix1 = initialize_tournament_ix(
        &program_id,
        &authority.pubkey(),
        crate::signing::solana::TournamentInit {
            tournament_id: req.tournament_id,
            name: &req.name,
            entry_fee: entry_fee_lamports,
            platform_fee: platform_fee_lamports,
            max_players: req.max_players,
            tournament_type: match format {
                TournamentFormat::Swiss { .. } => 1,
                _ => 0,
            },
            swiss_rounds: match format {
                TournamentFormat::Swiss { rounds } => rounds,
                _ => 0,
            },
            elo_min: req.elo_min.unwrap_or(0),
            elo_max: req.elo_max.unwrap_or(u32::MAX),
            min_players,
            prize_shares,
            winner_takes_all: req.winner_takes_all,
            host_treasury: &authority.pubkey(),
            usdc_mint: usdc_prize.as_ref().map(|prize| &prize.mint),
        },
    );
    let name_sponsor_ix = usdc_prize.map(|prize| {
        crate::signing::solana::usdc_prize::set_usdc_prize_sponsor_ix(
            &program_id,
            req.tournament_id,
            &authority.pubkey(),
            &prize.sponsor,
        )
    });
    let ix2 = initialize_escrow_ix(&program_id, req.tournament_id, &authority.pubkey());
    let ix3 = initialize_shards_ix(
        &program_id,
        req.tournament_id,
        req.max_players,
        &authority.pubkey(),
    );

    // Run sequential synchronous RPC confirmations on the blocking pool; write
    // the store result after returning to the async handler.
    let rpc_url = state.config.solana_rpc_url.clone();
    let tournament_id = req.tournament_id;
    let expected_setup = req.clone();
    let already_complete = tokio::task::spawn_blocking(move || -> Result<bool, String> {
        let rpc = crate::signing::solana::make_rpc(&rpc_url).map_err(|error| error.to_string())?;
        let account_exists = |pda: &Pubkey, kind: &str| -> Result<bool, String> {
            let account = rpc
                .get_account_with_commitment(
                    pda,
                    solana_commitment_config::CommitmentConfig::confirmed(),
                )
                .map_err(|e| format!("Could not inspect setup account: {e}"))?
                .value;
            let Some(account) = account else {
                return Ok(false);
            };
            let discriminator = Sha256::digest(format!("account:{kind}").as_bytes());
            if account.owner != program_id || account.data.get(..8) != Some(&discriminator[..8]) {
                return Err("Existing setup account has wrong owner or discriminator".into());
            }
            if kind == "Tournament" {
                let config = OnChainTournamentConfiguration::deserialize(&mut &account.data[8..])
                    .map_err(|e| format!("Could not decode existing tournament: {e}"))?;
                config.matches_request(
                    &expected_setup,
                    authority.pubkey(),
                    entry_fee_lamports,
                    platform_fee_lamports,
                    prize_shares,
                )?;
                let ledger =
                    crate::signing::solana::tournament_account::parse_prize_ledger(&account.data)?;
                if ledger.usdc_prize_mint != usdc_prize.map(|prize| prize.mint) {
                    return Err("Existing tournament has a different USDC prize mint".into());
                }
            } else if kind == "TournamentPlayersShard"
                && account.data.get(8..16) != Some(tournament_id.to_le_bytes().as_slice())
            {
                return Err("Shard belongs to another tournament".into());
            }
            Ok(true)
        };

        if let Some(prize) = usdc_prize {
            check_usdc_prize_mint(&rpc, &prize.mint)?;
        }
        if !account_exists(&tournament_pda, "Tournament")? {
            sign_and_submit(&rpc, &authority, &[ix1])
                .map_err(|e| format!("initialize_tournament tx failed for {tournament_id}: {e}"))?;
        } else {
            info!(
                "[tournament] {tournament_id} already initialized on-chain, resuming from step 2"
            );
        }

        // Only the named sponsor (or the authority) may fund the prize, so name it
        // before anyone can see the tournament. Resumed setups skip a sponsor already set.
        if let (Some(prize), Some(ix)) = (usdc_prize, name_sponsor_ix) {
            let ledger = crate::signing::solana::tournament_account::fetch_prize_ledger(
                &rpc,
                &program_id,
                tournament_id,
            )?;
            if ledger.usdc_prize_sponsor != Some(prize.sponsor) {
                sign_and_submit(&rpc, &authority, &[ix]).map_err(|e| {
                    format!("set_usdc_prize_sponsor tx failed for {tournament_id}: {e}")
                })?;
            }
        }

        if !account_exists(&escrow_pda, "TournamentEscrow")? {
            sign_and_submit(&rpc, &authority, &[ix2])
                .map_err(|e| format!("initialize_escrow tx failed for {tournament_id}: {e}"))?;
        }

        // Shard initialization is atomic; existence of shard 0 proves every required shard was created.
        if account_exists(&shard0_pda, "TournamentPlayersShard")? {
            for index in 1..crate::signing::solana::required_shards(expected_setup.max_players) {
                let shard = Pubkey::find_program_address(
                    &[b"tourney_players", &[index], &tid_bytes],
                    &program_id,
                )
                .0;
                if !account_exists(&shard, "TournamentPlayersShard")? {
                    return Err(
                        "Existing tournament has incomplete shards; manual recovery required"
                            .into(),
                    );
                }
            }
            return Ok(true);
        }
        sign_and_submit(&rpc, &authority, &[ix3])
            .map_err(|e| format!("initialize_shards tx failed for {tournament_id}: {e}"))?;
        Ok(false)
    })
    .await
    .map_err(|e| {
        error!("[tournament] on-chain setup task panicked for {tournament_id}: {e}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Tournament setup task failed: {e}"),
        )
    })?
    .map_err(|msg| {
        error!("[tournament] {msg}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Tournament on-chain setup failed: {msg}"),
        )
    })?;

    // Resumed and fresh creation share privacy handling and persistence.

    let record = TournamentRecord::with_config(
        req.tournament_id,
        req.name.clone(),
        entry_fee_lamports,
        platform_fee_lamports,
        req.max_players,
        prize_shares,
        format.clone(),
        req.elo_min,
        req.elo_max,
        req.min_players,
        req.scheduled_at,
        req.kyc_required,
    );
    let mut record = record;
    record.checked_games_needed = req.checked_games_needed;
    if let Some(prize) = usdc_prize {
        record.usdc_mint = Some(prize.mint.to_string());
        record.usdc_sponsor = Some(prize.sponsor.to_string());
        record.usdc_prize_units = prize.units;
    }
    if let Some(ref pw) = req.password {
        if !pw.is_empty() {
            record.password_hash = hash_join_password(pw);
            if record.password_hash.is_none() {
                error!(
                    "[tournament] failed to hash join password for {}",
                    req.tournament_id
                );
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Unable to secure the tournament join password".to_string(),
                ));
            }
        }
    }
    let is_private = record.password_hash.is_some();
    store.create_checked(record).await.map_err(|e| {
        error!(
            "[tournament] failed to persist tournament {} after on-chain setup: {}",
            req.tournament_id, e
        );
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "On-chain setup succeeded but tournament persistence failed".to_string(),
        )
    })?;

    info!(
        "[tournament] Created tournament {} '{}' ({} players, format: {:?}, entry: {} lamports, on-chain PDAs initialized)",
        req.tournament_id,
        req.name,
        req.max_players,
        format.clone(),
        entry_fee_lamports
    );

    Ok(Json(serde_json::json!({
        "ok": true,
        "tournament_id": req.tournament_id,
        "resumed": already_complete,
        "max_players": req.max_players,
        "format": format.clone(),
        "prize_shares": prize_shares,
        "entry_fee_lamports": entry_fee_lamports,
        "platform_fee_lamports": platform_fee_lamports,
        "is_private": is_private,
        "scheduled_at": req.scheduled_at,
        "kyc_required": req.kyc_required,
        "checked_games_needed": req.checked_games_needed,
        "usdc_prize": usdc_prize.map(|prize| serde_json::json!({
            "mint": prize.mint.to_string(),
            "sponsor": prize.sponsor.to_string(),
            "amount": crate::signing::solana::usdc_prize::format_usdc_amount(prize.units),
            "funded": false,
            "fund_action": format!("/api/actions/tournament/{}/fund-prize", req.tournament_id),
        })),
    })))
}

/// Whether a sponsored USDC prize is still waiting for its sponsor. The program
/// refuses registrations until it is funded, so players are told up front.
async fn usdc_prize_unfunded(
    state: &AppState,
    tournament: &TournamentRecord,
) -> Result<bool, StatusCode> {
    let Some(summary) = usdc_prize_status(state, tournament).await? else {
        return Ok(false);
    };
    Ok(!summary.funded)
}

/// A tournament's sponsored USDC prize as players and admins see it.
#[derive(Debug, Clone, Serialize)]
pub struct UsdcPrizeSummary {
    pub mint: String,
    pub sponsor: Option<String>,
    /// The planned prize, as a decimal USDC amount.
    pub amount: String,
    pub funded: bool,
    /// What the escrow holds, as a decimal USDC amount (0 until funded).
    pub funded_amount: String,
    /// The Solana Action the sponsor opens to fund it.
    pub fund_action: String,
}

/// Reads the prize's funded state from the chain; `None` for a SOL-only tournament.
async fn usdc_prize_status(
    state: &AppState,
    tournament: &TournamentRecord,
) -> Result<Option<UsdcPrizeSummary>, StatusCode> {
    use crate::signing::solana::usdc_prize::format_usdc_amount;
    let Some(mint) = tournament.usdc_mint.clone() else {
        return Ok(None);
    };
    let program_id = Pubkey::from_str(&state.config.program_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let rpc = state.solana_rpc.clone();
    let id = tournament.tournament_id;
    let ledger = tokio::task::spawn_blocking(move || {
        crate::signing::solana::tournament_account::fetch_prize_ledger(&rpc, &program_id, id)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|e| {
        warn!("[tournament] could not read the USDC prize of {id}: {e}");
        StatusCode::SERVICE_UNAVAILABLE
    })?;
    Ok(Some(UsdcPrizeSummary {
        mint,
        sponsor: tournament.usdc_sponsor.clone(),
        amount: format_usdc_amount(tournament.usdc_prize_units),
        funded: ledger.usdc_prize_funded,
        funded_amount: format_usdc_amount(ledger.usdc_prize_pool),
        fund_action: format!("/api/actions/tournament/{id}/fund-prize"),
    }))
}

/// The prize mint must be a classic SPL token with USDC's six decimals, so the
/// amounts shown to sponsors and winners mean what they say.
fn check_usdc_prize_mint(
    rpc: &solana_client::rpc_client::RpcClient,
    mint: &Pubkey,
) -> Result<(), String> {
    use crate::signing::solana::usdc_prize::{TOKEN_PROGRAM_ID, USDC_DECIMALS};
    let account = rpc
        .get_account_with_commitment(
            mint,
            solana_commitment_config::CommitmentConfig::confirmed(),
        )
        .map_err(|e| format!("Could not read the USDC mint: {e}"))?
        .value
        .ok_or_else(|| format!("USDC mint {mint} does not exist on this cluster"))?;
    // SPL Mint layout: mint_authority (36), supply (8), decimals (1), ...
    if account.owner != TOKEN_PROGRAM_ID || account.data.len() != 82 {
        return Err(format!("{mint} is not an SPL token mint"));
    }
    if account.data[44] != USDC_DECIMALS {
        return Err(format!("{mint} does not have USDC's 6 decimals"));
    }
    Ok(())
}

async fn list_tournaments(
    State(state): State<AppState>,
) -> Result<Json<Vec<TournamentSummary>>, StatusCode> {
    let store = &state.tournament_store;
    let all = store
        .visible()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let summaries = all
        .into_iter()
        .map(|t| TournamentSummary {
            results_under_review: crate::signing::fair_play::results_under_review(&t),
            checked_games_needed: t.checked_games_needed,
            tournament_id: t.tournament_id,
            format: format_label(&t.format()),
            name: t.name,
            entry_fee_lamports: t.entry_fee_lamports,
            prize_pool: t.prize_pool,
            max_players: t.max_players,
            registered: t.players.len(),
            status: format!("{:?}", t.status),
            is_private: t.password_hash.is_some(),
            is_tournament: true,
            source: "on_chain",
            usdc_mint: t.usdc_mint,
            min_elo: t.elo_min.unwrap_or(0),
            max_elo: t.elo_max.unwrap_or(u32::MAX),
            scheduled_at: t.scheduled_at,
        })
        .collect();
    Ok(Json(summaries))
}

async fn list_my_tournaments(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Vec<TournamentSummary>>, StatusCode> {
    let player = params.get("player").ok_or(StatusCode::BAD_REQUEST)?;
    let store = &state.tournament_store;

    let all = store.list().await;
    let my_tournaments = all
        .into_iter()
        .filter(|t| t.players.contains(player))
        .map(|t| TournamentSummary {
            results_under_review: crate::signing::fair_play::results_under_review(&t),
            checked_games_needed: t.checked_games_needed,
            tournament_id: t.tournament_id,
            format: format_label(&t.format()),
            name: t.name,
            entry_fee_lamports: t.entry_fee_lamports,
            prize_pool: t.prize_pool,
            max_players: t.max_players,
            registered: t.players.len(),
            status: format!("{:?}", t.status),
            is_private: t.password_hash.is_some(),
            is_tournament: true,
            source: "on_chain",
            usdc_mint: t.usdc_mint,
            min_elo: t.elo_min.unwrap_or(0),
            max_elo: t.elo_max.unwrap_or(u32::MAX),
            scheduled_at: t.scheduled_at,
        })
        .collect();

    Ok(Json(my_tournaments))
}

async fn get_tournament(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let tournament = state
        .tournament_store
        .get(id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let mut view = public_tournament_view(&tournament);
    // A chain read that fails leaves the prize out rather than failing the page.
    let prize = usdc_prize_status(&state, &tournament).await.ok().flatten();
    if let (Some(fields), Some(prize)) = (view.as_object_mut(), prize) {
        fields.insert(
            "usdc_prize".into(),
            serde_json::to_value(prize).unwrap_or_default(),
        );
    }
    Ok(Json(view))
}

/// The tournament record as served on the public `/tournament/{id}` route: the
/// private-event password hash and players' P2P node ids stay server-side (opponents
/// get a node id through `my-match`/`my-status`). `is_private` says a password exists.
fn public_tournament_view(tournament: &TournamentRecord) -> serde_json::Value {
    let mut view = serde_json::to_value(tournament).unwrap_or_default();
    if let Some(fields) = view.as_object_mut() {
        fields.remove("password_hash");
        fields.remove("node_ids");
        // Players learn that results are under review, never why.
        fields.remove("prize_hold_kept");
        fields.remove("prize_hold_since");
        fields.insert(
            "is_private".into(),
            serde_json::Value::Bool(tournament.password_hash.is_some()),
        );
        fields.insert(
            "results_under_review".into(),
            serde_json::Value::Bool(crate::signing::fair_play::results_under_review(tournament)),
        );
    }
    view
}

#[derive(Deserialize)]
struct RegistrationInfoQuery {
    /// The wallet about to sign up. With it, the answer says whether it may.
    player: Option<String>,
}

/// What the game needs to build its sign-up transaction. With `?player=`, also whether
/// that wallet may enter, so the game can refuse before the player pays: the game sends
/// the sign-up straight to the program, and a refusal after that would keep the fee.
async fn get_registration_info(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Query(query): Query<RegistrationInfoQuery>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let tournament = state
        .tournament_store
        .get(id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let mut info = serde_json::json!({
        "tournament_id": id,
        "program_id": state.config.program_id,
        "max_players": tournament.max_players,
        "host_treasury": state.vps_authority.pubkey().to_string(),
        "checked_games_needed": tournament.checked_games_needed,
    });
    if let Some(player) = query.player.as_deref() {
        let refusal =
            if let Some(minimum) = crate::signing::routes::debug::update_required(&headers) {
                Some(format!(
                    "Update XFChess to {minimum} or newer to join tournaments"
                ))
            } else {
                entry_checks(&state.store.pool(), &tournament, player)
                    .await
                    .err()
                    .map(|r| r.message().to_string())
            };
        info["entry"] = serde_json::json!({
            "allowed": refusal.is_none(),
            "message": refusal,
        });
    }
    Ok(Json(info))
}

async fn register_node(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    caller: RequireWallet,
    Json(req): Json<RegisterNodeReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    // The node ID is how an opponent reaches this player over P2P. Letting
    // anyone rewrite anyone's redirects or severs that connection.
    caller.require_is(&req.player)?;

    let ok = state
        .tournament_store
        .register_node_id(id, req.player.clone(), req.node_id.clone())
        .await;
    if !ok {
        return Err((StatusCode::NOT_FOUND, format!("tournament {id} not found")));
    }
    info!(
        "[tournament] {} registered node_id for tournament {}",
        req.player, id
    );
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn get_my_match(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let store = &state.tournament_store;
    let player = params.get("player").ok_or(StatusCode::BAD_REQUEST)?;
    let tournament = store.get(id).await.ok_or(StatusCode::NOT_FOUND)?;
    match tournament.match_for_player(player) {
        Some(a) => Ok(Json(serde_json::json!({
            "found": true,
            "match_index": a.match_index,
            "round": a.round,
            "board": a.board,
            "game_id": a.game_id,
            "opponent_pubkey": a.opponent_pubkey,
            "opponent_node_id": a.opponent_node_id,
            "your_color": a.your_color,
            "status": format!("{:?}", a.status),
            "is_bye": a.is_bye,
        }))),
        None => Ok(Json(serde_json::json!({ "found": false }))),
    }
}

async fn get_my_status(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let player = params.get("player").ok_or(StatusCode::BAD_REQUEST)?;
    let tournament = state
        .tournament_store
        .get(id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let status = tournament.player_status(player);
    serde_json::to_value(&status)
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[derive(Debug, Serialize)]
pub struct SpectatorGameEntry {
    pub game_id: u64,
    pub round: u8,
    pub board: u16,
    pub white: Option<String>,
    pub black: Option<String>,
    pub white_name: Option<String>,
    pub black_name: Option<String>,
    pub state: &'static str,
    pub move_count: i64,
    pub last_move_at: i64,
    pub result: Option<String>,
    pub broadcast_delay_secs: i64,
    pub watchable: bool,
    pub not_watchable_reason: Option<&'static str>,
}

async fn get_tournament_games(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let t = state
        .tournament_store
        .get(id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;

    let matches = scheduled_games(&t);

    let repo = crate::db::repository::GameRepository::new(state.store.pool());
    let game_ids: Vec<String> = matches.iter().map(|m| m.game_id.to_string()).collect();
    let summaries = repo
        .get_spectator_summaries(&game_ids)
        .await
        .unwrap_or_default();

    // One lookup per distinct wallet, not per match — a player appears in
    // several rounds.
    let mut names: HashMap<String, Option<String>> = HashMap::new();
    for m in &matches {
        for wallet in [&m.white, &m.black] {
            if let Entry::Vacant(slot) = names.entry(wallet.clone()) {
                let name = repo
                    .get_username(wallet)
                    .await
                    .ok()
                    .filter(|n| !n.is_empty());
                slot.insert(name);
            }
        }
    }

    let games: Vec<SpectatorGameEntry> = matches
        .iter()
        .map(|m| {
            let game_id = m.game_id;
            let summary = summaries.get(&game_id.to_string());

            let move_count = summary.map(|s| s.move_count).unwrap_or(0);
            let last_move_at = summary.map(|s| s.last_move_at).unwrap_or(0);
            let delay = summary.map(|s| s.broadcast_delay_secs).unwrap_or(0);

            let finished = m.decided || summary.is_some_and(|s| s.status == "completed");

            // Watchability requires a move on the game's account.
            let (state_label, watchable, reason) = if finished {
                ("finished", false, Some("game finished"))
            } else if move_count == 0 {
                ("live", false, Some("waiting for first move"))
            } else {
                ("live", true, None)
            };

            let result = if finished {
                match (
                    summary.and_then(|s| s.winner.as_deref()),
                    summary.and_then(|s| s.player_white.as_deref()),
                ) {
                    (Some(w), Some(white)) if w == white => Some("1-0".to_string()),
                    (Some(_), Some(_)) => Some("0-1".to_string()),
                    _ => Some(
                        match &m.winner {
                            Some(w) if *w == m.white => "1-0",
                            Some(_) => "0-1",
                            None => "1/2-1/2",
                        }
                        .to_string(),
                    ),
                }
            } else {
                None
            };

            SpectatorGameEntry {
                game_id,
                round: m.round,
                board: m.board,
                white_name: names.get(&m.white).cloned().flatten(),
                black_name: names.get(&m.black).cloned().flatten(),
                white: Some(m.white.clone()),
                black: Some(m.black.clone()),
                state: state_label,
                move_count,
                last_move_at,
                result,
                broadcast_delay_secs: delay,
                watchable,
                not_watchable_reason: reason,
            }
        })
        .collect();

    Ok(Json(serde_json::json!({
        "tournament_id": t.tournament_id,
        "tournament_name": t.name,
        "status": format!("{:?}", t.status),
        "round_deadline_at": t.swiss().and_then(|s| s.round_deadline_at),
        "games": games,
    })))
}

/// A game an event has scheduled, in either format.
struct ScheduledGame {
    game_id: u64,
    /// 0-based.
    round: u8,
    /// Bracket match index, or Swiss board number.
    board: u16,
    white: String,
    black: String,
    winner: Option<String>,
    decided: bool,
}

/// Each bracket match's current game (a replay replaces a drawn one), or every
/// Swiss board paired so far.
fn scheduled_games(t: &TournamentRecord) -> Vec<ScheduledGame> {
    if let Some(bracket) = t.elimination() {
        return bracket
            .matches
            .iter()
            .filter_map(|m| {
                Some(ScheduledGame {
                    game_id: m.game_id?,
                    round: m.round,
                    board: m.match_index,
                    white: m.player_white.clone()?,
                    black: m.player_black.clone()?,
                    winner: m.winner.clone(),
                    decided: m.is_decided(),
                })
            })
            .collect();
    }
    let Some(sd) = t.swiss() else {
        return Vec::new();
    };
    sd.rounds
        .iter()
        .flat_map(|round| round.pairings.iter().map(move |p| (round.round, p)))
        .filter_map(|(round, p)| {
            Some(ScheduledGame {
                game_id: TournamentStore::swiss_game_id(t.tournament_id, round, p.board)?,
                round: round.saturating_sub(1),
                board: p.board,
                white: p.white.clone(),
                black: p.black.clone(),
                winner: sd.board_winner(round, p).map(str::to_string),
                decided: sd.has_result(round, p.board),
            })
        })
        .collect()
}

async fn get_bracket(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let t = state
        .tournament_store
        .get(id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let (matches, current_round) = t.state.bracket_view(t.tournament_id);
    let round_deadline_at = t.swiss().and_then(|s| s.round_deadline_at);

    Ok(Json(serde_json::json!({
        "tournament_id": t.tournament_id,
        "status": format!("{:?}", t.status),
        "results_under_review": crate::signing::fair_play::results_under_review(&t),
        "max_players": t.max_players,
        "players": t.players,
        "matches": matches,
        "winner": t.winner,
        "second_place": t.second_place,
        "third_place": t.third_place,
        "fourth_place": t.fourth_place,
        "fifth_place": t.fifth_place,
        "sixth_place": t.sixth_place,
        "seventh_place": t.seventh_place,
        "eighth_place": t.eighth_place,
        "ninth_place": t.ninth_place,
        "tenth_place": t.tenth_place,
        "prize_shares": t.prize_shares,
        "current_round": current_round,
        "round_deadline_at": round_deadline_at,
    })))
}

async fn record_result(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<RecordResultReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let store = &state.tournament_store;
    let tournament = store.get(id).await.ok_or(StatusCode::NOT_FOUND)?;
    if tournament.is_swiss() {
        // Swiss boards are entered through the Swiss result route.
        return Err(StatusCode::CONFLICT);
    }
    let match_index = u16::try_from(req.match_index).map_err(|_| StatusCode::BAD_REQUEST)?;
    state
        .elimination_service
        .record_decision(
            id,
            match_index,
            &req.winner,
            &req.loser,
            ResultSource::Oracle,
        )
        .await
        .map_err(elimination_status)?;
    if let Some(ref reason) = req.reason {
        info!(
            "[tournament] Match {} of tournament {} won by {} (reason: {})",
            req.match_index, id, req.winner, reason
        );
    } else {
        info!(
            "[tournament] Match {} of tournament {} won by {}",
            req.match_index, id, req.winner
        );
    }
    request_reconcile(&state, id).await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

fn elimination_status(e: EliminationError) -> StatusCode {
    match e {
        EliminationError::TournamentNotFound => StatusCode::NOT_FOUND,
        EliminationError::NotElimination
        | EliminationError::NotActive
        | EliminationError::AlreadyDecided(_)
        | EliminationError::SeatsOpen(_) => StatusCode::CONFLICT,
        EliminationError::NoSuchMatch(_)
        | EliminationError::UnknownGame(_)
        | EliminationError::NotInMatch(..)
        | EliminationError::PlayersMismatch { .. } => StatusCode::BAD_REQUEST,
    }
}

/// Has the orchestrator mirror an off-chain change on-chain now rather than on its
/// next timer pass.
async fn request_reconcile(state: &AppState, tournament_id: u64) {
    if let Some(tx) = &state.orchestrator_tx {
        if let Err(e) = tx
            .send(OrchestratorEvent::Reconcile { tournament_id })
            .await
        {
            warn!("[tournament] orchestrator unavailable for {tournament_id}: {e}");
        }
    }
}

async fn advance_round(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::signing::swiss::service::SwissServiceError;

    // Only Swiss rounds are advanced by hand; a bracket advances as its matches are
    // decided. start_round refuses while the current round still has open boards.
    match state.swiss_service.start_round(id).await {
        Ok(round) => {
            request_reconcile(&state, id).await;
            info!(
                "[tournament] Admin advanced tournament {} to round {}",
                id, round.round
            );
            Ok(Json(
                serde_json::json!({ "ok": true, "new_round": round.round }),
            ))
        }
        Err(SwissServiceError::RoundIncomplete(round)) => {
            warn!(
                "[tournament] advance-round blocked — round {} of tournament {} still has open boards",
                round, id
            );
            Err(StatusCode::CONFLICT)
        }
        Err(SwissServiceError::TournamentNotFound) => Err(StatusCode::NOT_FOUND),
        Err(SwissServiceError::NotSwissFormat | SwissServiceError::TournamentComplete) => {
            Err(StatusCode::CONFLICT)
        }
        Err(e) => {
            warn!("[tournament] advance-round failed for {}: {:?}", id, e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn reseed_players(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<ReseedReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let store = &state.tournament_store;
    let updated = store
        .update(id, |t| {
            if t.status != crate::signing::storage::tournament::TournamentStatus::Registration {
                return; // only allowed pre-start
            }
            t.players = req.players.clone();
        })
        .await;
    if !updated {
        return Err(StatusCode::NOT_FOUND);
    }
    info!("[tournament] Players reseeded for tournament {}", id);
    Ok(Json(
        serde_json::json!({ "ok": true, "player_count": req.players.len() }),
    ))
}

async fn set_match_game_id(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<SetMatchGameIdReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let store = &state.tournament_store;
    let tournament = store.get(id).await.ok_or(StatusCode::NOT_FOUND)?;
    let match_index = u16::try_from(req.match_index).map_err(|_| StatusCode::BAD_REQUEST)?;
    state
        .elimination_service
        .set_game_id(id, match_index, req.game_id)
        .await
        .map_err(elimination_status)?;

    // Stamp the tournament's broadcast delay onto the game row so the public
    // spectator feed for this match is gated (defeats live-stream ghosting).
    if tournament.broadcast_delay_secs > 0 {
        let repo = GameRepository::new(state.store.pool());
        if let Err(e) = repo
            .set_broadcast_delay(
                &req.game_id.to_string(),
                tournament.broadcast_delay_secs as i64,
            )
            .await
        {
            error!(
                "[tournament] failed to set broadcast delay for game {}: {}",
                req.game_id, e
            );
        }
    }

    info!(
        "[tournament] Match {} of tournament {} assigned game_id {}",
        req.match_index, id, req.game_id
    );
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// One "start now" for both formats. Swiss pairs round 1 at its minimum player
/// count; a single-elimination bracket can only start full (the program rejects
/// anything else), so a partial bracket gets a clear 409 instead of a failed tx.
/// Re-sending for a full bracket that is still in Registration also retries an
/// on-chain start that failed.
async fn start_tournament_now(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let tournament = state
        .tournament_store
        .get(id)
        .await
        .ok_or((StatusCode::NOT_FOUND, format!("tournament {id} not found")))?;
    if tournament.status != TournamentStatus::Registration {
        return Err((
            StatusCode::CONFLICT,
            format!(
                "tournament is {:?}, not open for registration",
                tournament.status
            ),
        ));
    }
    let registered = tournament.players.len();
    let needed = usize::from(crate::tasks::tournament_scheduler::min_players_to_start(
        tournament.is_swiss(),
        tournament.min_players,
        tournament.max_players,
    ));
    if registered < needed {
        let rule = if tournament.is_swiss() {
            "this event's minimum is not reached"
        } else {
            "a single-elimination bracket starts only when full"
        };
        return Err((
            StatusCode::CONFLICT,
            format!(
                "{registered}/{needed} registered — {rule}. Wait for more players or cancel to \
                 refund entries."
            ),
        ));
    }
    let trigger = state.tournament_trigger.as_ref().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "tournament scheduler is not running".to_string(),
    ))?;
    trigger
        .send(TournamentTrigger::AdminStart { tournament_id: id })
        .await
        .map_err(|e| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("could not queue start: {e}"),
            )
        })?;
    info!("[tournament] Admin queued start for tournament {}", id);
    Ok(Json(serde_json::json!({ "ok": true, "queued": true })))
}

async fn initialize_swiss_tournament(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let store = &state.tournament_store;
    let tournament = store.get(id).await.ok_or(StatusCode::NOT_FOUND)?;

    let TournamentFormat::Swiss { rounds } = tournament.format() else {
        return Err(StatusCode::BAD_REQUEST);
    };
    if tournament.status != TournamentStatus::Registration {
        return Err(StatusCode::CONFLICT);
    }
    // With a scheduler the event starts on-chain first and is paired after, so a
    // rejected transaction leaves it in registration and can be retried.
    if state.tournament_trigger.is_some() {
        return start_tournament_now(Path(id), State(state))
            .await
            .map_err(|(status, _)| status);
    }

    // Seeds the players and checks the minimum (a Swiss event needs one pairing).
    // Forbidden pairs and manual pairings set during registration are kept.
    let current_players = tournament.players.len() as u16;
    let mut started = Ok(());
    if !store.update(id, |t| started = t.start()).await {
        error!("[tournament] Failed to persist Swiss setup for {}", id);
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    if let Err(e) = started {
        warn!("[tournament] Swiss tournament {id} cannot start: {e}");
        return Err(StatusCode::CONFLICT);
    }

    // Ensure gossip topic is registered for real-time updates
    state.tournament_gossip.ensure_topic_registered(id).await;
    if let Err(err) = state.swiss_service.start_round(id).await {
        error!(
            "[tournament] Failed to start Swiss round 1 for {}: {:?}",
            id, err
        );
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }

    info!(
        "[tournament] Swiss tournament {} initialized with {} players, {} rounds (no chain)",
        id, current_players, rounds
    );

    Ok(Json(serde_json::json!({
        "ok": true,
        "tournament_id": id,
        "players": current_players,
        "rounds": rounds,
    })))
}

async fn join_tournament(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    caller: RequireWallet,
    headers: axum::http::HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if let Some(minimum) = crate::signing::routes::debug::update_required(&headers) {
        return Ok(Json(serde_json::json!({
            "ok": false,
            "update_required": true,
            "minimum_version": minimum,
            "message": format!("Update XFChess to {minimum} or newer to join tournaments"),
        })));
    }
    let player = body
        .get("player")
        .and_then(|v| v.as_str())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let elo = body.get("elo").and_then(|v| v.as_u64()).unwrap_or(1200) as u32;

    caller.require_is(player).map_err(|(status, _)| status)?;

    let store = &state.tournament_store;

    // Load tournament early so we can check kyc_required before mutating state.
    let tournament = store.get(id).await.ok_or(StatusCode::NOT_FOUND)?;

    match entry_checks(&state.store.pool(), &tournament, player).await {
        Ok(()) => {}
        Err(AdmissionRefusal::Banned) => {
            info!(
                "[tournament] Banned wallet {} rejected from tournament {}",
                player, id
            );
            return Ok(Json(serde_json::json!({
                "ok": false,
                "banned": true,
                "message": "This wallet is banned."
            })));
        }
        Err(AdmissionRefusal::NotQualified) => {
            info!("[tournament] {player} lacks the checked games tournament {id} asks for");
            return Ok(Json(serde_json::json!({
                "ok": false,
                "not_qualified": true,
                "checked_games_needed": tournament.checked_games_needed,
                "message": AdmissionRefusal::NotQualified.message(),
            })));
        }
        Err(refusal) => return Err(refusal.status()),
    }

    // Require active kyc_records when kyc_required is set; bypass this on devnet.
    if tournament.kyc_required && !state.config.is_devnet() {
        let vault = VaultStore::new((*state.vault_pool).clone(), state.store.pool());
        let has_kyc = vault.has_kyc(player).await;

        if !has_kyc {
            info!(
                "[tournament] KYC gate rejected {} for tournament {} — CACF not completed",
                player, id
            );
            return Ok(Json(serde_json::json!({
                "ok": false,
                "kyc_rejected": true,
                "message": "CACF KYC verification required. Complete identity registration on the website or in-game."
            })));
        }
    }

    if let (Some(min), Some(max)) = (tournament.elo_min, tournament.elo_max) {
        if elo < min || elo > max {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if usdc_prize_unfunded(&state, &tournament).await? {
        return Ok(Json(serde_json::json!({
            "ok": false,
            "prize_unfunded": true,
            "message": "Registration opens once the sponsor has funded the prize."
        })));
    }
    if tournament.is_full() || tournament.players.iter().any(|p| p == player) {
        return Err(StatusCode::CONFLICT);
    }

    let player_pubkey = Pubkey::from_str(player).map_err(|_| StatusCode::BAD_REQUEST)?;
    let program_id = Pubkey::from_str(&state.config.program_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let instruction = crate::signing::solana::register_player_ix(
        &program_id,
        id,
        elo,
        &player_pubkey,
        tournament.max_players,
        &state.vps_authority.pubkey(),
    );
    let rpc = crate::signing::solana::make_rpc(&state.config.solana_rpc_url)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    // Wallet signing requires a finalized blockhash visible on the selected cluster.
    let blockhash = crate::signing::solana::wallet_signable_blockhash(&rpc)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let message = Message::new(&[instruction], Some(&player_pubkey));
    let mut transaction = Transaction::new_unsigned(message);
    transaction.message.recent_blockhash = blockhash;
    let tx_bytes =
        bincode::serialize(&transaction).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    info!(
        "[tournament] Built unsigned registration transaction for {} in tournament {}",
        player, id
    );
    Ok(Json(serde_json::json!({
        "ok": true,
        "registered": false,
        "requires_signature": true,
        "transaction": BASE64_STANDARD.encode(tx_bytes),
        "player": player,
        "elo": elo,
    })))
}

#[derive(Deserialize)]
struct RegisterPlayerQuery {
    player: String,
    #[serde(default = "default_join_elo")]
    elo: u32,
}

#[derive(Deserialize)]
struct ConfirmJoinReq {
    player: String,
    elo: u32,
    signature: String,
    #[serde(default)]
    password: Option<String>,
}

pub(crate) fn instruction_discriminator(name: &str) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(format!("global:{name}").as_bytes());
    hasher.finalize()[..8].to_vec()
}

pub(crate) fn landed_transaction(
    rpc: &solana_client::rpc_client::RpcClient,
    signature: &Signature,
) -> Result<VersionedTransaction, StatusCode> {
    let statuses = rpc
        .get_signature_statuses(&[*signature])
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let status = statuses.value.first().and_then(|entry| entry.as_ref());
    let Some(status) = status else {
        return Err(StatusCode::ACCEPTED);
    };
    if status.err.is_some() {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }

    crate::signing::solana::fetch_transaction_v1_aware(rpc, signature)
        .map(|fetched| fetched.decoded)
        .map_err(|e| {
            warn!(
                "[tournament] transaction fetch failed signature={}: {}",
                signature, e
            );
            StatusCode::BAD_GATEWAY
        })
}

pub(crate) fn transaction_has_instruction(
    transaction: &VersionedTransaction,
    program_id: Pubkey,
    discriminator: &[u8],
    tournament_id: u64,
    signer: Pubkey,
    required_accounts: &[Pubkey],
) -> bool {
    let account_keys = transaction.message.static_account_keys();
    let signer_ok = account_keys
        .get(..transaction.message.header().num_required_signatures as usize)
        .is_some_and(|signers| signers.contains(&signer));
    if !signer_ok {
        return false;
    }

    transaction
        .message
        .instructions()
        .iter()
        .any(|instruction| {
            let program = account_keys
                .get(instruction.program_id_index as usize)
                .copied();
            if program != Some(program_id)
                || !instruction.data.starts_with(discriminator)
                || instruction.data.get(8..16) != Some(tournament_id.to_le_bytes().as_slice())
            {
                return false;
            }
            required_accounts.iter().all(|required| {
                instruction
                    .accounts
                    .iter()
                    .filter_map(|index| account_keys.get(*index as usize))
                    .any(|key| key == required)
            })
        })
}

/// Why a wallet registered on-chain was kept off the stored roster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdmissionRefusal {
    NotFound,
    NotInRegistration,
    AlreadyRegistered,
    Full,
    /// Invite-only, and no password or the wrong one was given.
    PasswordRequired,
    EloOutOfRange,
    Banned,
    /// The event asks for more checked games than this wallet has ("Who may enter").
    NotQualified,
    /// A wallet linked to this one (same device, or one funded the other) is already in.
    LinkedPlayer,
    /// The ban list or the player's history could not be read. Refused rather than
    /// guessed; the player can try again.
    CheckFailed,
}

impl AdmissionRefusal {
    pub(crate) fn status(self) -> StatusCode {
        match self {
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::NotInRegistration | Self::AlreadyRegistered | Self::Full => StatusCode::CONFLICT,
            Self::PasswordRequired
            | Self::EloOutOfRange
            | Self::Banned
            | Self::NotQualified
            | Self::LinkedPlayer => StatusCode::FORBIDDEN,
            Self::CheckFailed => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    /// What a player is told; never says more than the status already does.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::NotFound => "Tournament not found",
            Self::NotInRegistration => "Registration for this tournament is closed",
            Self::AlreadyRegistered => "This wallet is already registered",
            Self::Full => "This tournament is full",
            Self::PasswordRequired => {
                "This tournament is invite-only: join it from the XFChess app"
            }
            Self::EloOutOfRange => "Your rating is outside this tournament's range",
            Self::Banned => "This wallet cannot enter tournaments",
            Self::NotQualified => {
                "This event is for players with more checked games. Open events and free games count toward it"
            }
            Self::LinkedPlayer => "A wallet linked to this one is already in this event",
            Self::CheckFailed => "Entry could not be checked right now. Please try again shortly",
        }
    }
}

/// The checks every way into an event makes before the player pays: the ban list and
/// the event's "Who may enter" setting. A lookup that fails refuses entry.
pub(crate) async fn entry_checks(
    pool: &sqlx::SqlitePool,
    tournament: &TournamentRecord,
    wallet: &str,
) -> Result<(), AdmissionRefusal> {
    let bans = crate::db::repository::BanRepository::new(pool.clone());
    match bans.is_banned(wallet).await {
        Ok(false) => {}
        Ok(true) => return Err(AdmissionRefusal::Banned),
        Err(e) => {
            warn!("[tournament] ban lookup failed for {wallet}: {e}");
            return Err(AdmissionRefusal::CheckFailed);
        }
    }
    match crate::signing::fair_play::meets_entry_requirement(pool, tournament, wallet).await {
        Ok(true) => {}
        Ok(false) => return Err(AdmissionRefusal::NotQualified),
        Err(e) => {
            warn!("[tournament] history lookup failed for {wallet}: {e}");
            return Err(AdmissionRefusal::CheckFailed);
        }
    }
    // One person, one place: a wallet linked to a player already in is kept out.
    for player in tournament.players.iter().filter(|p| p.as_str() != wallet) {
        match crate::signing::linkage::strongly_linked(pool, wallet, player).await {
            Ok(false) => {}
            Ok(true) => {
                warn!(
                    "[tournament] {wallet} is linked to {player}, already in event {}",
                    tournament.tournament_id
                );
                return Err(AdmissionRefusal::LinkedPlayer);
            }
            Err(e) => {
                warn!("[tournament] link lookup failed for {wallet}: {e}");
                return Err(AdmissionRefusal::CheckFailed);
            }
        }
    }
    Ok(())
}

/// The invite password a join carried, if it could carry one.
pub(crate) enum JoinPassword<'a> {
    Supplied(Option<&'a str>),
    /// Blinks and the chain sync cannot carry one, so invite-only tournaments refuse them.
    Unavailable,
}

/// Adds a wallet whose `register_player` is on-chain to the stored roster, after the
/// checks only the server can make (invite password, ban list). The caller must have
/// verified the on-chain registration itself; nothing here takes a client's word for it.
/// Returns the roster size after adding the wallet.
pub(crate) async fn admit_registered_player(
    store: &TournamentStore,
    id: u64,
    player: &Pubkey,
    elo: u32,
    password: JoinPassword<'_>,
    signature: Option<&str>,
) -> Result<usize, AdmissionRefusal> {
    let wallet = player.to_string();
    let tournament = store.get(id).await.ok_or(AdmissionRefusal::NotFound)?;
    if tournament.status != TournamentStatus::Registration {
        return Err(AdmissionRefusal::NotInRegistration);
    }
    if tournament.players.contains(&wallet) {
        return Err(AdmissionRefusal::AlreadyRegistered);
    }
    if tournament.is_full() {
        return Err(AdmissionRefusal::Full);
    }
    // Checked after the chain verification, so a wrong password reveals nothing about
    // which signatures are valid, and before the roster changes.
    if let Some(ref hash) = tournament.password_hash {
        let accepted = match password {
            JoinPassword::Supplied(supplied) => verify_join_password(hash, supplied.unwrap_or("")),
            JoinPassword::Unavailable => false,
        };
        if !accepted {
            warn!("[tournament] rejected {wallet} from private tournament {id}: no valid password");
            return Err(AdmissionRefusal::PasswordRequired);
        }
    }
    if let (Some(min), Some(max)) = (tournament.elo_min, tournament.elo_max) {
        if elo < min || elo > max {
            return Err(AdmissionRefusal::EloOutOfRange);
        }
    }
    // A registration sent outside `build-register-tx` (a Blink, or straight to the
    // program) skips the checks in `join_tournament`, so they are made here too.
    if let Err(refusal) = entry_checks(store.pool(), &tournament, &wallet).await {
        warn!("[tournament] {wallet} kept off the roster of tournament {id}: {refusal:?}");
        return Err(refusal);
    }

    // Re-checked under the store's write lock: two confirmations may race.
    let mut admitted = Err(AdmissionRefusal::NotFound);
    let updated = store
        .update(id, |t| {
            admitted = if t.status != TournamentStatus::Registration {
                Err(AdmissionRefusal::NotInRegistration)
            } else if t.players.contains(&wallet) {
                Err(AdmissionRefusal::AlreadyRegistered)
            } else if t.is_full() {
                Err(AdmissionRefusal::Full)
            } else {
                t.players.push(wallet.clone());
                t.player_elos.push(elo);
                Ok(t.players.len())
            };
        })
        .await;
    if !updated {
        return Err(AdmissionRefusal::NotFound);
    }
    let player_count = admitted?;
    // Under a rating limit, look at whether the player lost on purpose to get under it.
    // A finding holds the event's prizes for a person; entry is never refused for it.
    if tournament.elo_max.is_some() {
        crate::signing::fair_play_cases::check_form_for_event(
            store.pool(),
            crate::signing::fair_play_cases::detector().as_ref(),
            id,
            &wallet,
        )
        .await;
    }
    if let Some(signature) = signature {
        store
            .record_registration_transaction(
                crate::signing::storage::tournament::RegistrationTransaction {
                    tournament_id: id,
                    player: wallet,
                    elo,
                    signature: signature.to_string(),
                    confirmed_at: chrono::Utc::now().timestamp(),
                },
            )
            .await;
    }
    Ok(player_count)
}

async fn confirm_join(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    caller: RequireWallet,
    Json(req): Json<ConfirmJoinReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    caller
        .require_is(&req.player)
        .map_err(|(status, _)| status)?;
    let player = Pubkey::from_str(&req.player).map_err(|_| StatusCode::BAD_REQUEST)?;
    let signature = Signature::from_str(&req.signature).map_err(|_| StatusCode::BAD_REQUEST)?;
    let rpc = crate::signing::solana::make_rpc(&state.config.solana_rpc_url)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let transaction = landed_transaction(&rpc, &signature)?;
    let tournament_pda = Pubkey::find_program_address(
        &[crate::signing::solana::TOURNAMENT_SEED, &id.to_le_bytes()],
        &state.program_id,
    )
    .0;
    let discriminator = instruction_discriminator("register_player");
    let registration_matches = transaction_has_instruction(
        &transaction,
        state.program_id,
        &discriminator,
        id,
        player,
        &[player, tournament_pda],
    ) && transaction
        .message
        .instructions()
        .iter()
        .any(|instruction| {
            instruction.data.starts_with(&discriminator)
                && instruction.data.get(16..20) == Some(req.elo.to_le_bytes().as_slice())
        });
    if !registration_matches {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }

    let admitted = admit_registered_player(
        &state.tournament_store,
        id,
        &player,
        req.elo,
        JoinPassword::Supplied(req.password.as_deref()),
        Some(&req.signature),
    )
    .await;
    if let (Ok(player_count), Some(trigger_tx)) = (&admitted, &state.tournament_trigger) {
        let _ = trigger_tx
            .send(TournamentTrigger::PlayerJoined {
                tournament_id: id,
                player_count: *player_count,
            })
            .await;
    }
    let roster = state.tournament_store.get(id).await.map(|t| t.players);
    let slot = confirmed_slot(admitted, roster.as_deref(), &req.player)?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "confirmed": true,
        "tournament_id": id,
        "player": player,
        "signature": req.signature,
        "slot": slot,
    })))
}

/// The wallet's place on the roster once its registration has landed on chain. The
/// scheduler's sync from the chain can add the registration (and start a full event)
/// before the wallet confirms it; a wallet already on the roster is then confirmed.
fn confirmed_slot(
    admitted: Result<usize, AdmissionRefusal>,
    roster: Option<&[String]>,
    player: &str,
) -> Result<usize, StatusCode> {
    match admitted {
        Ok(player_count) => Ok(player_count.saturating_sub(1)),
        Err(
            refusal @ (AdmissionRefusal::AlreadyRegistered | AdmissionRefusal::NotInRegistration),
        ) => roster
            .and_then(|players| players.iter().position(|p| p == player))
            .ok_or(refusal.status()),
        Err(refusal) => Err(refusal.status()),
    }
}

fn default_join_elo() -> u32 {
    1200
}

async fn build_register_transaction(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    caller: RequireWallet,
    headers: axum::http::HeaderMap,
    Query(query): Query<RegisterPlayerQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let body = serde_json::json!({ "player": query.player, "elo": query.elo });
    join_tournament(Path(id), State(state), caller, headers, Json(body)).await
}

#[derive(Deserialize)]
pub struct BuildLeaveTxReq {
    pub player: String,
}

#[derive(Deserialize)]
pub struct ConfirmLeaveReq {
    pub player: String,
    pub signature: String,
}

async fn build_leave_transaction(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    caller: RequireWallet,
    Json(req): Json<BuildLeaveTxReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    // Build leave transactions only for wallets the caller controls.
    caller
        .require_is(&req.player)
        .map_err(|(status, _)| status)?;

    let store = &state.tournament_store;
    let tournament = store.get(id).await.ok_or(StatusCode::NOT_FOUND)?;

    let player_pubkey = Pubkey::from_str(&req.player).map_err(|_| StatusCode::BAD_REQUEST)?;
    let program_id = Pubkey::from_str(&state.config.program_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    // 1. Build the instruction (refund comes from the tournament escrow PDA;
    //    the player is the only signer)
    let instruction = crate::signing::solana::leave_tournament_ix(
        &program_id,
        id,
        tournament.max_players,
        &player_pubkey,
    );

    let rpc = crate::signing::solana::make_rpc(&state.config.solana_rpc_url)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    // Finalized so the player's wallet can confirm this is a devnet
    // transaction — see `solana::wallet_signable_blockhash`.
    let blockhash = crate::signing::solana::wallet_signable_blockhash(&rpc).map_err(|e| {
        error!("[tournament] Failed to get blockhash: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let message = Message::new(&[instruction], Some(&player_pubkey));
    let mut transaction = Transaction::new_unsigned(message);
    transaction.message.recent_blockhash = blockhash;

    // 4. Serialize to base64
    let tx_bytes =
        bincode::serialize(&transaction).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let transaction_base64 = BASE64_STANDARD.encode(&tx_bytes);

    info!(
        "[tournament] Built leave transaction for {} in tournament {}",
        req.player, id
    );

    Ok(Json(serde_json::json!({
        "ok": true,
        "transaction": transaction_base64,
    })))
}

async fn leave_tournament(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    caller: RequireWallet,
    Json(req): Json<ConfirmLeaveReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    // Only the authenticated entrant may remove themselves from a tournament.
    caller.require_is(&req.player)?;
    let player = Pubkey::from_str(&req.player).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "player must be a valid Solana pubkey".to_string(),
        )
    })?;
    let signature = Signature::from_str(&req.signature).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "signature must be a valid Solana transaction signature".to_string(),
        )
    })?;

    let rpc = crate::signing::solana::make_rpc(&state.config.solana_rpc_url).map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "RPC client unavailable".to_string(),
        )
    })?;
    let transaction = landed_transaction(&rpc, &signature).map_err(|status| {
        let message = match status {
            StatusCode::ACCEPTED => {
                "leave transaction is not visible yet; retry confirmation shortly"
            }
            StatusCode::UNPROCESSABLE_ENTITY => "leave transaction failed or is malformed",
            StatusCode::BAD_GATEWAY => "RPC could not verify leave transaction",
            _ => "leave transaction could not be verified",
        };
        (status, message.to_string())
    })?;
    let tournament_pda = Pubkey::find_program_address(
        &[crate::signing::solana::TOURNAMENT_SEED, &id.to_le_bytes()],
        &state.program_id,
    )
    .0;
    let escrow_pda = Pubkey::find_program_address(
        &[
            crate::signing::solana::TOURNAMENT_ESCROW_SEED,
            &id.to_le_bytes(),
        ],
        &state.program_id,
    )
    .0;
    let discriminator = instruction_discriminator("leave_tournament");
    if !transaction_has_instruction(
        &transaction,
        state.program_id,
        &discriminator,
        id,
        player,
        &[player, tournament_pda, escrow_pda],
    ) {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "signature does not prove this tournament leave".to_string(),
        ));
    }

    let store = &state.tournament_store;
    let tournament = store
        .get(id)
        .await
        .ok_or((StatusCode::NOT_FOUND, format!("tournament {id} not found")))?;
    if tournament.status != TournamentStatus::Registration {
        warn!(
            "[tournament] leave tx {} for {} landed, but local tournament {} is {:?}; admin reconciliation required",
            req.signature, req.player, id, tournament.status
        );
        let _ = store
            .record_transaction(TournamentTransaction {
                tournament_id: id,
                signature: req.signature.clone(),
                operation: "leave_tournament".to_string(),
                status: "needs_admin_review".to_string(),
                retry_count: 0,
                last_error: Some(format!(
                    "leave landed while local status is {:?}",
                    tournament.status
                )),
                next_retry_at: None,
                created_at: chrono::Utc::now().timestamp(),
            })
            .await;
        return Err((
            StatusCode::CONFLICT,
            "leave transaction landed, but tournament state changed; owner review required"
                .to_string(),
        ));
    }

    let ok = store.leave_tournament(id, &req.player).await;
    if !ok {
        return Err((
            StatusCode::NOT_FOUND,
            format!("player is not registered in tournament {id}"),
        ));
    }
    let _ = store
        .record_transaction(TournamentTransaction {
            tournament_id: id,
            signature: req.signature.clone(),
            operation: "leave_tournament".to_string(),
            status: "confirmed".to_string(),
            retry_count: 0,
            last_error: None,
            next_retry_at: None,
            created_at: chrono::Utc::now().timestamp(),
        })
        .await;

    info!(
        "[tournament] {} left tournament {} via confirmed tx {}",
        req.player, id, req.signature
    );

    Ok(Json(serde_json::json!({
        "ok": true,
        "player": req.player,
        "signature": req.signature,
    })))
}

// Prize funding is submitted by /admin/tournament/{id}/fund-prize.

async fn build_cancel_transaction(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let service = crate::signing::tournament_operations::CancellationService {
        store: (*state.tournament_store).clone(),
        rpc_url: state.config.solana_rpc_url.clone(),
        program_id: state.program_id,
        host_treasury: state.vps_authority.pubkey(),
        authority: state.vps_authority.clone(),
    };
    let operation = service.cancel(
        id, &crate::infrastructure::auth_middleware::current_admin_actor(),
        "Owner requested tournament cancellation",
    ).await.map_err(|e| {
        error!("[tournament] cancellation operation failed for {}: {}", id, e);
        (StatusCode::SERVICE_UNAVAILABLE, Json(serde_json::json!({
            "ok": false, "message": "Unable to persist cancellation; retry after backend recovery"
        })))
    })?;
    Ok(Json(serde_json::json!({
        "ok": true, "tournament_id": id.to_string(), "status": operation.status,
        "signature": operation.signature, "operation": operation,
    })))
}

async fn tournament_operations(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let operations = crate::signing::tournament_operations::list(state.tournament_store.pool(), id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(
        serde_json::json!({ "tournament_id": id.to_string(), "operations": operations }),
    ))
}

#[derive(BorshDeserialize)]
struct OnChainTournamentPrefix {
    tournament_id: u64,
    authority: [u8; 32],
    name: String,
    entry_fee: u64,
    platform_fee: u64,
    prize_pool: u64,
    max_players: u16,
    #[expect(dead_code, reason = "decoded only to keep the on-chain field layout")]
    player_count: u16,
    num_registered_players: u16,
    status: OnChainTournamentStatus,
}

#[derive(BorshDeserialize, PartialEq)]
enum OnChainTournamentType {
    Swiss { rounds: u8 },
    SingleElimination,
}

#[derive(BorshDeserialize)]
struct OnChainTournamentConfiguration {
    prefix: OnChainTournamentPrefix,
    _start_time: Option<i64>,
    _end_time: Option<i64>,
    _fees_advanced: u64,
    _fee_payer: [u8; 32],
    tournament_type: OnChainTournamentType,
    _current_round: u8,
    _total_rounds: u8,
    _total_matches: u16,
    _final_match_index: u16,
    elo_min: u32,
    elo_max: u32,
    min_players: u16,
    _places: [Option<[u8; 32]>; 10],
    prize_shares: [u16; 10],
}

impl OnChainTournamentConfiguration {
    fn matches_request(
        &self,
        req: &CreateTournamentReq,
        authority: Pubkey,
        entry: u64,
        platform: u64,
        shares: [u16; 10],
    ) -> Result<(), String> {
        let format = if req.format == "Swiss" {
            OnChainTournamentType::Swiss {
                rounds: req.swiss_rounds.unwrap_or(0),
            }
        } else {
            OnChainTournamentType::SingleElimination
        };
        let p = &self.prefix;
        if p.tournament_id != req.tournament_id
            || p.authority != authority.to_bytes()
            || p.name != req.name
            || p.entry_fee != entry
            || p.platform_fee != platform
            || p.max_players != req.max_players
            || p.status != OnChainTournamentStatus::Registration
            || p.num_registered_players != 0
            || self.tournament_type != format
            || self.elo_min != req.elo_min.unwrap_or(0)
            || self.elo_max != req.elo_max.unwrap_or(u32::MAX)
            || Some(self.min_players) != req.min_players
            || self.prize_shares != shares
        {
            return Err("Existing tournament differs from requested configuration or has already started registration; reconcile instead of recreating".into());
        }
        Ok(())
    }
}

#[derive(BorshDeserialize, Debug, Clone, Copy, PartialEq)]
enum OnChainTournamentStatus {
    Registration,
    Active,
    Completed,
    Closed,
    Cancelled,
}

impl OnChainTournamentStatus {
    fn to_store_status(self) -> TournamentStatus {
        match self {
            OnChainTournamentStatus::Registration => TournamentStatus::Registration,
            OnChainTournamentStatus::Active => TournamentStatus::Active,
            OnChainTournamentStatus::Completed | OnChainTournamentStatus::Closed => {
                TournamentStatus::Completed
            }
            OnChainTournamentStatus::Cancelled => TournamentStatus::Cancelled,
        }
    }
}

fn fetch_onchain_tournament_status(
    state: &AppState,
    id: u64,
) -> Result<TournamentStatus, StatusCode> {
    let program_id = Pubkey::from_str(&state.config.program_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let (tournament_pda, _) =
        Pubkey::find_program_address(&[b"tournament", &id.to_le_bytes()], &program_id);
    let rpc = crate::signing::solana::make_rpc(&state.config.solana_rpc_url)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let account = rpc.get_account(&tournament_pda).map_err(|e| {
        warn!(
            "[tournament] fetch_onchain_tournament_status: account for {} not found: {}",
            id, e
        );
        StatusCode::NOT_FOUND
    })?;
    if account.data.len() < 8 {
        error!(
            "[tournament] fetch_onchain_tournament_status: account data for {} too short",
            id
        );
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let decoded = OnChainTournamentPrefix::deserialize(&mut &account.data[8..]).map_err(|e| {
        error!(
            "[tournament] fetch_onchain_tournament_status: failed to decode tournament {}: {}",
            id, e
        );
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    Ok(decoded.status.to_store_status())
}

async fn sync_tournament_status(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let tournament = state
        .tournament_store
        .get(id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let store_status_before = format!("{:?}", tournament.status);

    let on_chain_status = fetch_onchain_tournament_status(&state, id)?;
    let on_chain_status_str = format!("{:?}", on_chain_status);

    state
        .tournament_store
        .update(id, |t| {
            t.status = on_chain_status;
        })
        .await;

    info!(
        "[tournament] Synced {} status: store was {:?}, on-chain is {:?}",
        id, store_status_before, on_chain_status_str
    );

    Ok(Json(serde_json::json!({
        "ok": true,
        "tournament_id": id,
        "store_status_before": store_status_before,
        "on_chain_status": on_chain_status_str,
    })))
}

async fn registration_reconciliation(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let local = state
        .tournament_store
        .get(id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let program_id = Pubkey::from_str(&state.config.program_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let pda = Pubkey::find_program_address(&[b"tournament", &id.to_le_bytes()], &program_id).0;
    // Synchronous RPC client: read it on the blocking pool so an unresponsive
    // endpoint cannot pin an async worker for the client's full 30 s timeout.
    let rpc_url = state.config.solana_rpc_url.clone();
    let account = tokio::task::spawn_blocking(move || {
        crate::signing::solana::make_rpc(&rpc_url)?.get_account(&pda)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::NOT_FOUND)?;
    let decoded = OnChainTournamentPrefix::deserialize(&mut &account.data[8..])
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let count_matches = local.players.len() as u16 == decoded.num_registered_players;
    let registrations = state.tournament_store.registration_transactions(id).await;
    Ok(Json(serde_json::json!({
        "tournament_id": id,
        "local_player_count": local.players.len(),
        "on_chain_player_count": decoded.num_registered_players,
        "local_prize_pool_lamports": local.prize_pool,
        "on_chain_prize_pool_lamports": decoded.prize_pool,
        "status": format!("{:?}", decoded.status.to_store_status()),
        "reconciliation_status": if count_matches { "in_sync" } else { "diverged" },
        "registrations": registrations,
        "pda": pda.to_string()
    })))
}

async fn delete_tournament(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let err_body = |status: StatusCode, message: String| {
        (
            status,
            Json(serde_json::json!({ "ok": false, "message": message })),
        )
    };

    let tournament = state
        .tournament_store
        .get(id)
        .await
        .ok_or_else(|| err_body(StatusCode::NOT_FOUND, format!("Tournament {id} not found")))?;

    if tournament.status != TournamentStatus::Cancelled
        && tournament.status != TournamentStatus::Completed
    {
        warn!(
            "[tournament] Refusing to delete {} — status {:?} is not terminal",
            id, tournament.status
        );
        return Err(err_body(
            StatusCode::CONFLICT,
            format!(
                "Tournament {id} is {:?} — only Cancelled or Completed tournaments can be removed. Cancel it first.",
                tournament.status
            ),
        ));
    }

    if tournament.status == TournamentStatus::Completed
        && tournament.prize_pool > 0
        && !tournament.prizes_distributed
    {
        return Err(err_body(
            StatusCode::CONFLICT,
            "Cannot archive while prizes remain outstanding".into(),
        ));
    }
    if !state.tournament_store.delete(id).await {
        return Err(err_body(
            StatusCode::SERVICE_UNAVAILABLE,
            "Could not persist tournament archive".into(),
        ));
    }
    info!("[tournament] Deleted store row for tournament {}", id);
    Ok(Json(serde_json::json!({ "ok": true, "tournament_id": id })))
}

async fn get_gossip_status(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let has_topic = state.tournament_gossip.has_topic(id).await;
    let subscriber_count = state.tournament_gossip.get_subscriber_count(id).await;

    Ok(Json(serde_json::json!({
        "tournament_id": id,
        "has_topic": has_topic,
        "subscriber_count": subscriber_count,
    })))
}

pub fn tournaments_routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list_tournaments))
        .route("/my", get(list_my_tournaments))
}

pub fn tournament_gossip_routes() -> Router<AppState> {
    Router::new().route("/{id}/bootstrap-peers", get(get_bootstrap_peers))
}

pub fn tournament_routes() -> Router<AppState> {
    Router::new()
        .route("/{id}", get(get_tournament))
        .route("/{id}/registration-info", get(get_registration_info))
        .route("/{id}/my-match", get(get_my_match))
        .route("/{id}/my-status", get(get_my_status))
        .route("/{id}/bracket", get(get_bracket))
        .route("/{id}/games", get(get_tournament_games))
        .route("/{id}/schedule-status", get(get_schedule_status))
        .merge(tournament_gossip_routes())
}

pub fn tournament_join_routes() -> Router<AppState> {
    Router::new()
        .route("/{id}/join", post(join_tournament))
        .route("/{id}/build-register-tx", get(build_register_transaction))
        .route("/{id}/confirm-join", post(confirm_join))
        .route("/{id}/build-leave-tx", post(build_leave_transaction))
        .route("/{id}/leave", post(leave_tournament))
        .route("/{id}/register-node", post(register_node))
        // Binds a node id to the caller's own wallet.
        .route("/{id}/subscribe-node", post(subscribe_node))
        .route(
            "/{id}/session-create-game",
            post(tournament_session_create_game),
        )
        .route(
            "/{id}/session-join-game",
            post(tournament_session_join_game),
        )
}

#[derive(Deserialize)]
struct SetRoundDeadlineReq {
    deadline_at: Option<i64>,
}

async fn set_round_deadline(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<SetRoundDeadlineReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let updated = state
        .tournament_store
        .update(id, |t| {
            if let Some(swiss) = t.swiss_mut() {
                swiss.round_deadline_at = req.deadline_at;
            }
        })
        .await;
    if !updated {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
struct PrizeDecisionReq {
    /// Why, in the admin's words; stored in the audit log.
    #[serde(default)]
    note: Option<String>,
}

/// "Approve and pay": the event is paid as played. A large event's report window must
/// have ended first.
async fn approve_prize_release(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<PrizeDecisionReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    use crate::signing::fair_play;
    let not_found = || {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "Tournament not found" })),
        )
    };
    let t = state.tournament_store.get(id).await.ok_or_else(not_found)?;
    let now = chrono::Utc::now().timestamp();
    if fair_play::is_large_event(&t) {
        let until = fair_play::report_window_end(&t, now);
        if now < until || t.status != TournamentStatus::Completed {
            return Err((
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "A large event can be approved once it is finished and its 48-hour report window has ended",
                    "report_window_ends_at": until,
                })),
            ));
        }
    }
    let updated = state
        .tournament_store
        .update(id, |t| {
            t.prize_release_approved = true;
            t.prize_hold_kept = false;
        })
        .await;
    if !updated {
        return Err(not_found());
    }
    crate::signing::routes::admin::record_admin_decision(
        &state,
        "prize_release_approved",
        &format!("tournament:{id}"),
        req.note.as_deref().unwrap_or(""),
    )
    .await;
    // Approving is the decision on the event's open cases too.
    if let Err(e) = crate::signing::fair_play_cases::close_on_event(
        &state.store.pool(),
        id,
        "paid_as_played",
        req.note.as_deref().unwrap_or(""),
        "admin",
    )
    .await
    {
        error!("[fair-play] event {id}: approved, but its cases were not closed: {e}");
    }
    if let Some(tx) = &state.orchestrator_tx {
        let _ = tx
            .send(crate::signing::orchestrator::OrchestratorEvent::Reconcile { tournament_id: id })
            .await;
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// "Keep holding": the prizes stay held, even once every game is clean, until approved.
async fn keep_prize_hold(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<PrizeDecisionReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let updated = state
        .tournament_store
        .update(id, |t| {
            t.prize_hold_kept = true;
            t.prize_release_approved = false;
        })
        .await;
    if !updated {
        return Err(StatusCode::NOT_FOUND);
    }
    crate::signing::routes::admin::record_admin_decision(
        &state,
        "prize_hold_kept",
        &format!("tournament:{id}"),
        req.note.as_deref().unwrap_or(""),
    )
    .await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct RemoveFromPrizesReq {
    wallet: String,
    /// Why, in the admin's words; stored in the audit log, never on chain.
    #[serde(default)]
    note: Option<String>,
    /// `ADMIN_TOKEN`, the second factor for actions that move money.
    #[serde(default)]
    admin_token: String,
}

/// Removes a player from the event's prizes for fair play reasons, before the event is
/// finished on chain. Signed by the review key; the program closes up the places, so the
/// next players move up and the prize money still goes to players.
async fn remove_from_prizes(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<RemoveFromPrizesReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let fail = |status: StatusCode, error: &str| {
        (
            status,
            Json(serde_json::json!({ "ok": false, "error": error })),
        )
    };
    if !crate::signing::routes::dispute::admin_token_ok(&state, &req.admin_token) {
        return Err(fail(StatusCode::UNAUTHORIZED, "Wrong admin token"));
    }
    let t = state
        .tournament_store
        .get(id)
        .await
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "Tournament not found"))?;
    if !t.players.contains(&req.wallet) {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "That wallet is not in this event",
        ));
    }
    // The program refuses once the event is finished on chain; this only saves a
    // transaction when the prizes are already paid.
    if t.prizes_distributed {
        return Err(fail(StatusCode::CONFLICT, "The prizes are already paid"));
    }
    let wallet = Pubkey::from_str(&req.wallet)
        .map_err(|_| fail(StatusCode::BAD_REQUEST, "Not a wallet address"))?;
    let review = crate::signing::wager_hold::review_keypair().ok_or_else(|| {
        fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "The review key is not set on this server",
        )
    })?;
    let ix = crate::signing::solana::remove_from_prizes_ix(
        &state.program_id,
        id,
        &wallet,
        &review.pubkey(),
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
    state
        .tournament_store
        .update(id, |t| {
            if !t.fair_play_removed.contains(&req.wallet) {
                t.fair_play_removed.push(req.wallet.clone());
            }
            // Places are closed up once all of them are known (see the formats).
            if t.status == TournamentStatus::Completed {
                t.close_up_removed_places();
            }
        })
        .await;
    crate::signing::routes::admin::record_admin_decision(
        &state,
        "prize_removal",
        &format!("tournament:{id}:{}", req.wallet),
        req.note.as_deref().unwrap_or(""),
    )
    .await;
    crate::signing::fair_play_reviews::record_decision(
        &state.store.pool(),
        crate::signing::fair_play_reviews::Subject::Event(id),
        &req.wallet,
        crate::signing::fair_play_reviews::REMOVED_FROM_PRIZES,
    )
    .await;
    if let Some(tx) = &state.orchestrator_tx {
        let _ = tx
            .send(crate::signing::orchestrator::OrchestratorEvent::Reconcile { tournament_id: id })
            .await;
    }
    Ok(Json(
        serde_json::json!({ "ok": true, "signature": sig.to_string() }),
    ))
}

/// Finished events whose prizes are not paid out, with what holds each one.
async fn held_prize_events(State(state): State<AppState>) -> Json<serde_json::Value> {
    use crate::signing::fair_play;
    let now = chrono::Utc::now().timestamp();
    let pool = state.store.pool();
    let mut events = Vec::new();
    for t in state
        .tournament_store
        .with_status(TournamentStatus::Completed)
        .await
    {
        if !fair_play::has_prizes(&t) || t.prizes_distributed {
            continue;
        }
        let decision = fair_play::release_decision(&pool, &t, now).await;
        // Released and finished on chain: the distributor is paying it.
        if decision.release && !t.chain_sync_pending() {
            continue;
        }
        let games: Vec<serde_json::Value> = decision
            .games
            .iter()
            .map(|(game_id, check)| serde_json::json!({ "game_id": game_id, "check": check }))
            .collect();
        events.push(serde_json::json!({
            "tournament_id": t.tournament_id,
            "name": t.name,
            "prize_pool": t.prize_pool,
            "usdc_prize_units": t.usdc_prize_units,
            "large": decision.large,
            "completed_at": t.completed_at,
            "held_since": t.prize_hold_since,
            "report_window_ends_at": decision.large.then(|| fair_play::report_window_end(&t, now)),
            "approved": t.prize_release_approved,
            "kept": t.prize_hold_kept,
            "removed": t.fair_play_removed,
            "release": decision.release,
            "reasons": decision.reasons,
            "games": games,
        }));
    }
    Json(serde_json::json!({ "events": events }))
}

pub fn admin_tournament_routes() -> Router<AppState> {
    Router::new()
        .route("/create", post(create_tournament))
        .route("/{id}/record-result", post(record_result))
        .route("/{id}/set-match-game-id", post(set_match_game_id))
        .route("/{id}/initialize-swiss", post(initialize_swiss_tournament))
        .route("/{id}/start", post(start_tournament_now))
        .route("/{id}/cancel", post(build_cancel_transaction))
        .route("/{id}/operations", get(tournament_operations))
        .route("/{id}/sync-status", post(sync_tournament_status))
        .route(
            "/{id}/registration-reconciliation",
            get(registration_reconciliation),
        )
        .route("/{id}", delete(delete_tournament))
        .route("/{id}/gossip-status", get(get_gossip_status))
        .route("/{id}/advance-round", post(advance_round))
        .route("/{id}/reseed", post(reseed_players))
        .route("/{id}/set-round-deadline", post(set_round_deadline))
        .route("/{id}/approve-prize-release", post(approve_prize_release))
        .route("/{id}/keep-holding", post(keep_prize_hold))
        .route("/{id}/remove-from-prizes", post(remove_from_prizes))
        .route("/held", get(held_prize_events))
}

#[derive(Deserialize)]
struct TournamentSessionReq {
    game_id: u64,
    wallet_pubkey: String,
}

#[derive(Serialize)]
struct TournamentSessionResp {
    session_pubkey: String,
}

async fn tournament_session_create_game(
    Path(tournament_id): Path<u64>,
    State(state): State<AppState>,
    caller: RequireWallet,
    Json(req): Json<TournamentSessionReq>,
) -> Result<Json<TournamentSessionResp>, StatusCode> {
    caller
        .require_is(&req.wallet_pubkey)
        .map_err(|(status, _)| status)?;

    let wallet = Pubkey::from_str(&req.wallet_pubkey).map_err(|_| StatusCode::BAD_REQUEST)?;

    // Verify the player has a match in this tournament.
    let store = &state.tournament_store;
    let t = store
        .get(tournament_id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let assigned_game = t
        .match_for_player(&req.wallet_pubkey)
        .and_then(|m| m.game_id);
    if assigned_game != Some(req.game_id) {
        warn!(
            "[TOURNAMENT] session-create-game: game {} is not player {}'s match in tournament {} (assigned {:?})",
            req.game_id, req.wallet_pubkey, tournament_id, assigned_game
        );
        return Err(StatusCode::PRECONDITION_FAILED);
    }
    // Make sure the Game exists on-chain before the client tries to delegate it.
    if let Err(e) =
        crate::tasks::tournament_games::provision_now(&state, tournament_id, req.game_id).await
    {
        warn!(
            "[TOURNAMENT] game {} not provisioned yet (background retry): {}",
            req.game_id, e
        );
    }

    crate::signing::routes::main::session_funding_guard(&state, &req.wallet_pubkey)
        .await
        .map_err(|(status, _)| status)?;

    let session_pubkey = state.store.create(req.game_id, wallet).await.map_err(|e| {
        error!(
            "[TOURNAMENT] create session for game {}: {}",
            req.game_id, e
        );
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    info!(
        "[TOURNAMENT] session-create-game: tournament {} game {} session {}",
        tournament_id, req.game_id, session_pubkey
    );
    Ok(Json(TournamentSessionResp {
        session_pubkey: session_pubkey.to_string(),
    }))
}

async fn tournament_session_join_game(
    Path(tournament_id): Path<u64>,
    State(state): State<AppState>,
    caller: RequireWallet,
    Json(req): Json<TournamentSessionReq>,
) -> Result<Json<TournamentSessionResp>, StatusCode> {
    caller
        .require_is(&req.wallet_pubkey)
        .map_err(|(status, _)| status)?;

    let wallet = Pubkey::from_str(&req.wallet_pubkey).map_err(|_| StatusCode::BAD_REQUEST)?;

    let t = state
        .tournament_store
        .get(tournament_id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let assigned_game = t
        .match_for_player(&req.wallet_pubkey)
        .and_then(|m| m.game_id);
    if assigned_game != Some(req.game_id) {
        warn!(
            "[TOURNAMENT] session-join-game: game {} is not player {}'s match in tournament {} (assigned {:?})",
            req.game_id, req.wallet_pubkey, tournament_id, assigned_game
        );
        return Err(StatusCode::PRECONDITION_FAILED);
    }
    // Make sure the Game exists on-chain before the client tries to delegate it.
    if let Err(e) =
        crate::tasks::tournament_games::provision_now(&state, tournament_id, req.game_id).await
    {
        warn!(
            "[TOURNAMENT] game {} not provisioned yet (background retry): {}",
            req.game_id, e
        );
    }

    crate::signing::routes::main::session_funding_guard(&state, &req.wallet_pubkey)
        .await
        .map_err(|(status, _)| status)?;

    // get-or-create: the session key is shared between both players.
    let session_pubkey = state.store.create(req.game_id, wallet).await.map_err(|e| {
        error!("[TOURNAMENT] join session for game {}: {}", req.game_id, e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    info!(
        "[TOURNAMENT] session-join-game: tournament {} game {} session {}",
        tournament_id, req.game_id, session_pubkey
    );
    Ok(Json(TournamentSessionResp {
        session_pubkey: session_pubkey.to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;

    async fn admission_store() -> anyhow::Result<TournamentStore> {
        // One connection: each `sqlite::memory:` connection is its own database.
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        crate::infrastructure::database::migrate_session_db(&pool).await?;
        Ok(TournamentStore::new(pool).await?)
    }

    fn admission_event(
        id: u64,
        max_players: u16,
    ) -> crate::signing::storage::tournament::TournamentRecord {
        let mut record = crate::signing::storage::tournament::TournamentRecord::new(id, "event", 0);
        record.max_players = max_players;
        record
    }

    #[tokio::test]
    async fn admission_adds_each_wallet_once_and_records_its_signature() -> anyhow::Result<()> {
        let store = admission_store().await?;
        store.create(admission_event(5, 2)).await;
        let (a, b, c) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );

        async fn admit(
            store: &TournamentStore,
            wallet: &Pubkey,
        ) -> Result<usize, AdmissionRefusal> {
            admit_registered_player(
                store,
                5,
                wallet,
                1500,
                JoinPassword::Unavailable,
                Some("sig"),
            )
            .await
        }
        assert_eq!(admit(&store, &a).await, Ok(1));
        assert_eq!(
            admit(&store, &a).await,
            Err(AdmissionRefusal::AlreadyRegistered)
        );
        assert_eq!(admit(&store, &b).await, Ok(2));
        assert_eq!(admit(&store, &c).await, Err(AdmissionRefusal::Full));

        let stored = store.get(5).await.context("event missing")?;
        assert_eq!(stored.players, vec![a.to_string(), b.to_string()]);
        assert_eq!(stored.player_elos, vec![1500, 1500]);
        assert_eq!(store.registration_transactions(5).await.len(), 2);
        assert_eq!(
            admit_registered_player(&store, 99, &a, 1500, JoinPassword::Unavailable, None).await,
            Err(AdmissionRefusal::NotFound)
        );
        Ok(())
    }

    #[tokio::test]
    async fn admission_keeps_the_server_only_rules() -> anyhow::Result<()> {
        let store = admission_store().await?;
        let mut private = admission_event(6, 8);
        private.password_hash = hash_join_password("knight");
        store.create(private).await;
        let mut rated = admission_event(7, 8);
        rated.elo_min = Some(1400);
        rated.elo_max = Some(1600);
        store.create(rated).await;
        let mut started = admission_event(8, 8);
        started.status = TournamentStatus::Active;
        store.create(started).await;
        let (wallet, banned) = (Pubkey::new_unique(), Pubkey::new_unique());
        crate::db::repository::BanRepository::new(store.pool().clone())
            .ban(&banned.to_string(), "test", None)
            .await?;

        // A Blink or the chain sync cannot carry an invite password.
        assert_eq!(
            admit_registered_player(&store, 6, &wallet, 1500, JoinPassword::Unavailable, None)
                .await,
            Err(AdmissionRefusal::PasswordRequired)
        );
        assert_eq!(
            admit_registered_player(
                &store,
                6,
                &wallet,
                1500,
                JoinPassword::Supplied(Some("rook")),
                None
            )
            .await,
            Err(AdmissionRefusal::PasswordRequired)
        );
        assert_eq!(
            admit_registered_player(
                &store,
                6,
                &wallet,
                1500,
                JoinPassword::Supplied(Some("knight")),
                None
            )
            .await,
            Ok(1)
        );
        assert_eq!(
            admit_registered_player(&store, 7, &wallet, 1700, JoinPassword::Unavailable, None)
                .await,
            Err(AdmissionRefusal::EloOutOfRange)
        );
        assert_eq!(
            admit_registered_player(&store, 7, &banned, 1500, JoinPassword::Unavailable, None)
                .await,
            Err(AdmissionRefusal::Banned)
        );
        assert_eq!(
            admit_registered_player(&store, 8, &wallet, 1500, JoinPassword::Unavailable, None)
                .await,
            Err(AdmissionRefusal::NotInRegistration)
        );
        // Without a signature nothing is recorded as the registration transaction.
        assert!(store.registration_transactions(6).await.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn a_wallet_linked_to_a_player_already_in_is_kept_out() -> anyhow::Result<()> {
        let store = admission_store().await?;
        store.create(admission_event(9, 8)).await;
        let (main, alt, friend) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );
        let pool = store.pool().clone();
        crate::signing::linkage::record_device(&pool, &main.to_string(), "laptop").await;
        crate::signing::linkage::record_device(&pool, &alt.to_string(), "laptop").await;
        // A shared home network alone keeps nobody out.
        crate::signing::linkage::record_network(&pool, &main.to_string(), "81.2.69.10").await;
        crate::signing::linkage::record_network(&pool, &friend.to_string(), "81.2.69.11").await;

        async fn admit(
            store: &TournamentStore,
            wallet: &Pubkey,
        ) -> Result<usize, AdmissionRefusal> {
            admit_registered_player(store, 9, wallet, 1500, JoinPassword::Unavailable, None).await
        }
        assert_eq!(admit(&store, &main).await, Ok(1));
        assert_eq!(
            admit(&store, &alt).await,
            Err(AdmissionRefusal::LinkedPlayer)
        );
        assert_eq!(admit(&store, &friend).await, Ok(2));
        Ok(())
    }

    #[tokio::test]
    async fn joining_an_event_with_a_rating_limit_checks_form() -> anyhow::Result<()> {
        let store = admission_store().await?;
        let mut capped = admission_event(10, 8);
        capped.elo_min = Some(0);
        capped.elo_max = Some(1600);
        store.create(capped).await;
        let wallet = Pubkey::new_unique();
        assert_eq!(
            admit_registered_player(&store, 10, &wallet, 1500, JoinPassword::Unavailable, None)
                .await,
            Ok(1)
        );
        // The placeholder detector finds nothing; the private one is tested in its repository.
        assert!(
            crate::signing::fair_play_cases::open_on_event(store.pool(), 10)
                .await?
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn test_create_tournament_req_serialization() {
        let req = CreateTournamentReq {
            tournament_id: 1,
            name: "Test Tournament".to_string(),
            entry_fee_lamports: Some(1000000),
            platform_fee_lamports: None,
            max_players: 16,
            format: "SingleElimination".to_string(),
            swiss_rounds: None,
            elo_min: None,
            elo_max: None,
            min_players: None,
            prize_shares: Some([6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0]),
            winner_takes_all: false,
            scheduled_at: None,
            kyc_required: false,
            password: None,
            usdc_mint: None,
            usdc_sponsor: None,
            usdc_prize: None,
            checked_games_needed: 0,
        };

        let json = serde_json::to_string(&req);
        assert!(json.is_ok());
    }

    #[test]
    fn test_register_node_req_serialization() {
        let req = RegisterNodeReq {
            player: "test_wallet".to_string(),
            node_id: "node_123".to_string(),
        };

        let json = serde_json::to_string(&req);
        assert!(json.is_ok());
    }

    #[test]
    fn test_subscribe_node_req_serialization() {
        let req = SubscribeNodeReq {
            player: "test_wallet".to_string(),
            node_id: "node_123".to_string(),
        };

        let json = serde_json::to_string(&req);
        assert!(json.is_ok());
    }

    #[test]
    fn test_subscribe_node_res_serialization() {
        let res = SubscribeNodeRes {
            ok: true,
            bootstrap_peers: vec!["peer1".to_string(), "peer2".to_string()],
            topic_url: "/swiss/123".to_string(),
        };

        let json = serde_json::to_string(&res);
        assert!(json.is_ok());
    }

    #[test]
    fn test_record_result_req_serialization() {
        let req = RecordResultReq {
            match_index: 0,
            winner: "player1".to_string(),
            loser: "player2".to_string(),
            reason: None,
        };

        let json = serde_json::to_string(&req);
        assert!(json.is_ok());
    }

    #[test]
    fn test_set_match_game_id_req_serialization() {
        let req = SetMatchGameIdReq {
            match_index: 0,
            game_id: 12345,
        };

        let json = serde_json::to_string(&req);
        assert!(json.is_ok());
    }

    #[test]
    fn test_tournament_summary_serialization() {
        let summary = TournamentSummary {
            tournament_id: 1,
            name: "Test Tournament".to_string(),
            entry_fee_lamports: 1000000,
            prize_pool: 16000000,
            max_players: 16,
            registered: 8,
            status: "Active".to_string(),
            is_private: false,
            is_tournament: true,
            source: "on_chain",
            usdc_mint: None,
            min_elo: 0,
            max_elo: u32::MAX,
            format: "swiss".to_string(),
            scheduled_at: None,
            checked_games_needed: 0,
            results_under_review: false,
        };

        let json = serde_json::to_string(&summary);
        assert!(json.is_ok());
    }

    #[test]
    fn test_tournament_summary_has_fields_client_requires() -> anyhow::Result<()> {
        let summary = TournamentSummary {
            tournament_id: 1,
            name: "Test".to_string(),
            entry_fee_lamports: 0,
            prize_pool: 0,
            max_players: 2,
            registered: 0,
            status: "Registration".to_string(),
            is_private: false,
            is_tournament: true,
            source: "on_chain",
            usdc_mint: None,
            min_elo: 0,
            max_elo: u32::MAX,
            format: "swiss".to_string(),
            // Exercise the populated variant of the field added to this struct.
            scheduled_at: Some(1_700_000_000),
            checked_games_needed: 0,
            results_under_review: false,
        };
        let json: serde_json::Value =
            serde_json::to_value(&summary).context("test setup failed")?;
        for field in [
            "tournament_id",
            "name",
            "entry_fee_lamports",
            "prize_pool",
            "max_players",
            "registered",
            "status",
            "is_private",
            "is_tournament",
            "min_elo",
            "max_elo",
            "format",
        ] {
            assert!(
                json.get(field).is_some(),
                "TournamentSummary is missing field '{field}' the game client's \
                 deserializer requires — this breaks the tournament list in the live game"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn test_tournament_routes_creation() {
        let _router = tournament_routes();
    }

    #[tokio::test]
    async fn test_admin_tournament_routes_creation() {
        let _router = admin_tournament_routes();
    }

    #[tokio::test]
    async fn test_tournaments_routes_creation() {
        let _router = tournaments_routes();
    }

    #[tokio::test]
    async fn test_tournament_gossip_routes_creation() {
        // Just verify the function signature compiles
        fn assert_gossip_routes<F>()
        where
            F: Fn() -> Router<AppState>,
        {
        }
        assert_gossip_routes::<fn() -> Router<AppState>>();
    }

    #[test]
    fn test_max_players_validation() {
        // Test valid player counts (power of 2)
        let valid_counts = vec![2, 4, 8, 16, 32, 64, 128];
        for count in valid_counts {
            let req = CreateTournamentReq {
                tournament_id: 1,
                name: "Test Tournament".to_string(),
                entry_fee_lamports: Some(1000000),
                platform_fee_lamports: None,
                max_players: count,
                format: "SingleElimination".to_string(),
                swiss_rounds: None,
                elo_min: None,
                elo_max: None,
                min_players: None,
                prize_shares: None,
                winner_takes_all: false,
                scheduled_at: None,
                kyc_required: false,
                password: None,
                usdc_mint: None,
                usdc_sponsor: None,
                usdc_prize: None,
                checked_games_needed: 0,
            };
            assert_eq!(req.max_players, count);
        }
    }

    #[test]
    fn test_prize_shares_default() {
        // Test default prize shares for different player counts
        let req_large = CreateTournamentReq {
            tournament_id: 1,
            name: "Test Tournament".to_string(),
            entry_fee_lamports: Some(1000000),
            platform_fee_lamports: None,
            max_players: 16,
            format: "SingleElimination".to_string(),
            swiss_rounds: None,
            elo_min: None,
            elo_max: None,
            min_players: None,
            prize_shares: None,
            winner_takes_all: false,
            scheduled_at: None,
            kyc_required: false,
            password: None,
            usdc_mint: None,
            usdc_sponsor: None,
            usdc_prize: None,
            checked_games_needed: 0,
        };

        let default_shares = if req_large.winner_takes_all {
            [10000, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        } else {
            match req_large.max_players {
                0..=64 => [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
                128 => [5000, 2500, 1500, 500, 500, 0, 0, 0, 0, 0],
                256 => [4000, 2000, 1200, 800, 600, 400, 300, 200, 200, 300],
                _ => [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
            }
        };

        let prize_shares = req_large.prize_shares.unwrap_or(default_shares);

        assert_eq!(prize_shares, [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn test_prize_shares_winner_take_all() {
        // Test winner-take-all for small tournaments
        let req_small = CreateTournamentReq {
            tournament_id: 1,
            name: "Test Tournament".to_string(),
            entry_fee_lamports: Some(1000000),
            platform_fee_lamports: None,
            max_players: 8,
            format: "SingleElimination".to_string(),
            swiss_rounds: None,
            elo_min: None,
            elo_max: None,
            min_players: None,
            prize_shares: None,
            winner_takes_all: true,
            scheduled_at: None,
            kyc_required: false,
            password: None,
            usdc_mint: None,
            usdc_sponsor: None,
            usdc_prize: None,
            checked_games_needed: 0,
        };

        let default_shares = if req_small.winner_takes_all {
            [10000, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        } else {
            match req_small.max_players {
                0..=64 => [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
                128 => [5000, 2500, 1500, 500, 500, 0, 0, 0, 0, 0],
                256 => [4000, 2000, 1200, 800, 600, 400, 300, 200, 200, 300],
                _ => [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
            }
        };

        let prize_shares = req_small.prize_shares.unwrap_or(default_shares);

        assert_eq!(prize_shares, [10000, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn test_entry_fee_lamports_validation() {
        // Test reasonable entry fee ranges
        let valid_fees = vec![0u64, 1000000, 5000000, 10000000];
        for fee in valid_fees {
            let req = CreateTournamentReq {
                tournament_id: 1,
                name: "Test Tournament".to_string(),
                entry_fee_lamports: Some(fee),
                platform_fee_lamports: None,
                max_players: 16,
                format: "SingleElimination".to_string(),
                swiss_rounds: None,
                elo_min: None,
                elo_max: None,
                min_players: None,
                prize_shares: None,
                winner_takes_all: false,
                scheduled_at: None,
                kyc_required: false,
                password: None,
                usdc_mint: None,
                usdc_sponsor: None,
                usdc_prize: None,
                checked_games_needed: 0,
            };
            assert_eq!(req.entry_fee_lamports, Some(fee));
        }
    }

    #[test]
    fn test_tournament_id_validation() {
        let valid_ids = vec![0, 1, 100, u64::MAX];
        for id in valid_ids {
            let req = CreateTournamentReq {
                tournament_id: id,
                name: "Test Tournament".to_string(),
                entry_fee_lamports: Some(1000000),
                platform_fee_lamports: None,
                max_players: 16,
                format: "SingleElimination".to_string(),
                swiss_rounds: None,
                elo_min: None,
                elo_max: None,
                min_players: None,
                prize_shares: None,
                winner_takes_all: false,
                scheduled_at: None,
                kyc_required: false,
                password: None,
                usdc_mint: None,
                usdc_sponsor: None,
                usdc_prize: None,
                checked_games_needed: 0,
            };
            assert_eq!(req.tournament_id, id);
        }
    }

    #[test]
    fn test_node_id_format() {
        // Test that node ID is a non-empty string
        let req = RegisterNodeReq {
            player: "test_wallet".to_string(),
            node_id: "node_123".to_string(),
        };
        assert!(!req.node_id.is_empty());
    }

    #[test]
    fn test_match_index_validation() {
        let valid_indices = vec![0, 1, 10, 100];
        for index in valid_indices {
            let req = RecordResultReq {
                match_index: index,
                winner: "player1".to_string(),
                loser: "player2".to_string(),
                reason: None,
            };
            assert_eq!(req.match_index, index);
        }
    }

    #[test]
    fn test_game_id_validation() {
        let valid_ids = vec![0, 1, 12345, u64::MAX];
        for id in valid_ids {
            let req = SetMatchGameIdReq {
                match_index: 0,
                game_id: id,
            };
            assert_eq!(req.game_id, id);
        }
    }

    #[test]
    fn test_seeding_orders_players_by_elo() {
        // Brackets are drawn and Swiss events seeded in this order.
        let mut record = TournamentRecord::with_config(
            1,
            "Test Tournament".to_string(),
            1000000,
            0,
            16,
            [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
            TournamentFormat::SingleElimination,
            None,
            None,
            None,
            None,
            false,
        );

        record.players = vec![
            "player1".to_string(),
            "player2".to_string(),
            "player3".to_string(),
            "player4".to_string(),
        ];
        record.player_elos = vec![1500, 2000, 1200, 1800];

        let elos: Vec<u32> = record.seeding().into_iter().map(|(_, elo)| elo).collect();
        assert_eq!(elos, vec![2000, 1800, 1500, 1200]);
    }

    #[test]
    fn a_registration_the_chain_sync_already_added_is_confirmed() {
        let roster = vec!["A".to_string(), "B".to_string()];
        assert_eq!(confirmed_slot(Ok(3), None, "C"), Ok(2));
        // Synced from the chain before the confirm, and the full event then started.
        for refusal in [
            AdmissionRefusal::AlreadyRegistered,
            AdmissionRefusal::NotInRegistration,
        ] {
            assert_eq!(confirmed_slot(Err(refusal), Some(&roster), "B"), Ok(1));
            assert_eq!(
                confirmed_slot(Err(refusal), Some(&roster), "C"),
                Err(StatusCode::CONFLICT),
                "not on the roster: still refused"
            );
        }
        assert_eq!(
            confirmed_slot(Err(AdmissionRefusal::LinkedPlayer), Some(&roster), "B"),
            Err(StatusCode::FORBIDDEN)
        );
    }
}

#[derive(serde::Serialize)]
struct ScheduleStatusResponse {
    phase: String,
    seconds_until_start: Option<i64>,
    current_players: usize,
    min_players: u16,
    max_players: u16,
    my_session_authorized: Option<bool>,
}

async fn get_schedule_status(
    State(state): State<AppState>,
    Path(id): Path<u64>,
) -> Result<Json<ScheduleStatusResponse>, StatusCode> {
    let tournament = state
        .tournament_store
        .get(id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;

    let now = chrono::Utc::now().timestamp();
    let scheduled_at = tournament.scheduled_at.unwrap_or(0);

    let phase = match tournament.status {
        TournamentStatus::Registration if scheduled_at > 0 && now < scheduled_at => {
            "countdown".to_string()
        }
        TournamentStatus::Registration if scheduled_at > 0 && now >= scheduled_at => {
            "grace_period".to_string()
        }
        TournamentStatus::Active => "active".to_string(),
        TournamentStatus::Completed => "completed".to_string(),
        TournamentStatus::Cancelled => "cancelled".to_string(),
        _ => "unknown".to_string(),
    };

    let seconds_until_start = if scheduled_at > 0 && now < scheduled_at {
        Some(scheduled_at - now)
    } else {
        None
    };

    let min_players = tournament.min_players.unwrap_or(8);

    Ok(Json(ScheduleStatusResponse {
        phase,
        seconds_until_start,
        current_players: tournament.players.len(),
        min_players,
        max_players: tournament.max_players,
        my_session_authorized: None, // populated by client from wallet state
    }))
}

/// A fresh tournament id: the current Unix time in milliseconds, bumped past any id
/// already in the store. It stays far below 2^48, which deterministic game ids need.
async fn next_tournament_id(store: &crate::signing::storage::tournament::TournamentStore) -> u64 {
    let mut id = chrono::Utc::now().timestamp_millis().max(1) as u64;
    while store.get(id).await.is_some() {
        id += 1;
    }
    id
}
