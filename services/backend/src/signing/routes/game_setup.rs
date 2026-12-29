//! Creating and joining a game: the server builds the whole transaction, pays its network
//! cost from the game's session key, and signs only after the player signed that exact
//! transaction.

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use solana_client::rpc_client::RpcClient;
use solana_sdk::{pubkey::Pubkey, transaction::Transaction};
use std::str::FromStr;
use tracing::{error, info, warn};
use xfchess_client_solana::instructions as ix;

use super::main::{
    er_game_lock, mark_session_funded, session_fund_lamports, session_funding_guard,
    ActivateSessionReq, CreateSessionReq, CreateSessionResp, SigResp,
};
use crate::signing::solana::{self, game_account, usdc_accounts};
use crate::signing::{fair_play, linkage, sponsor, wager_prices, AppState};

/// How long the session key may sign moves for the player.
const SESSION_SECS: i64 = 86_400;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SetupReq {
    Create {
        /// Per player, in USDC units; 0 for a free game.
        stake_units: u64,
        rated: bool,
        base_time_seconds: u64,
        increment_seconds: u16,
    },
    Join,
}

/// What the setup stakes per player, and who made the game when joining one.
struct Terms {
    stake_units: u64,
    opponent: Option<Pubkey>,
}

type Refusal = (StatusCode, String);

fn unavailable(what: &str, e: impl std::fmt::Display) -> Refusal {
    warn!("[setup] {what}: {}", solana::redact_urls_in(&e.to_string()));
    (
        StatusCode::SERVICE_UNAVAILABLE,
        format!("{what}; try again"),
    )
}

async fn read<T: Send + 'static>(
    state: &AppState,
    what: &'static str,
    read: impl FnOnce(&RpcClient) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, Refusal> {
    let rpc = state.solana_rpc.clone();
    tokio::task::spawn_blocking(move || read(&rpc))
        .await
        .map_err(|e| unavailable(what, e))?
        .map_err(|e| unavailable(what, format!("{e:#}")))
}

fn joinable(game: &game_account::GameAccount, wallet: Pubkey) -> Result<Terms, Refusal> {
    let refuse = |why: &str| Err((StatusCode::CONFLICT, why.to_string()));
    if game.status != game_account::STATUS_WAITING_FOR_OPPONENT {
        return refuse("This game is no longer open to join.");
    }
    if game.white == wallet {
        return refuse("You cannot join your own game.");
    }
    if game.wager_amount > 0 && !game.staked_in_usdc {
        return refuse("This game was made before stakes were in USDC and cannot be joined.");
    }
    Ok(Terms {
        stake_units: game.wager_amount,
        opponent: Some(game.white),
    })
}

async fn terms(state: &AppState, req: &CreateSessionReq, wallet: Pubkey) -> Result<Terms, Refusal> {
    match req.setup {
        SetupReq::Join => {
            let game_pda = Pubkey::find_program_address(
                &[solana::GAME_SEED, &req.game_id.to_le_bytes()],
                &state.program_id,
            )
            .0;
            let account = read(state, "Could not read the game", move |rpc| {
                Ok(rpc
                    .get_account_with_commitment(&game_pda, rpc.commitment())?
                    .value)
            })
            .await?
            .ok_or((
                StatusCode::NOT_FOUND,
                "This game does not exist.".to_string(),
            ))?;
            let game = game_account::parse(&account.data)
                .ok_or_else(|| unavailable("Could not read the game", "undecodable account"))?;
            joinable(&game, wallet)
        }
        SetupReq::Create { stake_units: 0, .. } => Ok(Terms {
            stake_units: 0,
            opponent: None,
        }),
        SetupReq::Create { stake_units, .. } => {
            let prices = wager_prices::current(&state.config.solana_rpc_url, &state.program_id)
                .await
                .ok_or_else(|| unavailable("Could not read the stake limits", "no settings"))?;
            check_stake(stake_units, &prices)?;
            Ok(Terms {
                stake_units,
                opponent: None,
            })
        }
    }
}

fn check_stake(units: u64, prices: &wager_prices::WagerPrices) -> Result<(), Refusal> {
    use xfchess_platform_api::money::{usdc, UNITS_PER_CENT};
    let (min, max) = (prices.min_wager_units, prices.max_wager_units);
    if !(min..=max).contains(&units) || !units.is_multiple_of(UNITS_PER_CENT) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "A stake is between {} and {}, in whole cents.",
                usdc(min),
                usdc(max)
            ),
        ));
    }
    Ok(())
}

/// The rules on who may play whom for money.
async fn check_players(state: &AppState, wallet: &str, terms: &Terms) -> Result<(), Refusal> {
    if terms.stake_units == 0 {
        return Ok(());
    }
    let pool = state.store.pool();
    match fair_play::may_wager(&pool, wallet, terms.stake_units).await {
        Ok(true) => {}
        Ok(false) => {
            return Err((
                StatusCode::FORBIDDEN,
                format!(
                    "new_wallet_limit: a wallet may play for up to {} per game until it has {} checked games",
                    xfchess_platform_api::money::usdc(fair_play::NEW_WALLET_MAX_WAGER_UNITS),
                    fair_play::KNOWN_WALLET_CHECKED_GAMES
                ),
            ))
        }
        Err(e) => return Err(unavailable("Could not read this wallet's game history", e)),
    }
    // Wallets that share a device, or where one funded the other, may still play free games.
    if let Some(opponent) = terms.opponent {
        match linkage::strongly_linked(&pool, wallet, &opponent.to_string()).await {
            Ok(false) => {}
            Ok(true) => {
                return Err((
                    StatusCode::FORBIDDEN,
                    "linked_wallets: these two wallets are linked, so they cannot play each other for money"
                        .to_string(),
                ))
            }
            Err(e) => return Err(unavailable("Could not check this game", e)),
        }
    }
    Ok(())
}

fn instructions(
    program_id: Pubkey,
    req: &CreateSessionReq,
    wallet: Pubkey,
    session: Pubkey,
    terms: &Terms,
) -> anyhow::Result<Vec<solana_sdk::instruction::Instruction>> {
    let game_id = req.game_id;
    let staked = terms.stake_units > 0;
    let mut all = Vec::with_capacity(3);
    match (&req.setup, terms.opponent) {
        (
            SetupReq::Create {
                rated,
                base_time_seconds,
                increment_seconds,
                ..
            },
            _,
        ) => {
            if staked {
                all.push(ix::create_usdc_account_ix(
                    session,
                    ix::game_escrow(&program_id, game_id),
                ));
            }
            all.push(ix::create_game_ix(
                program_id,
                wallet,
                session,
                game_id,
                terms.stake_units,
                u8::from(*rated),
                0, // the contract sets the platform fee itself
                *base_time_seconds,
                *increment_seconds,
            )?);
        }
        (SetupReq::Join, Some(white)) => all.push(ix::join_game_ix(
            program_id, wallet, white, session, game_id, staked,
        )?),
        (SetupReq::Join, None) => anyhow::bail!("no opponent to join"),
    }
    all.push(ix::authorize_session_key_ix(
        program_id,
        wallet,
        game_id,
        session,
        SESSION_SECS,
        session,
    )?);
    Ok(all)
}

pub async fn create_session(
    State(state): State<AppState>,
    caller: crate::signing::auth::RequireWallet,
    ip: super::rpc_proxy::ClientIp,
    Json(req): Json<CreateSessionReq>,
) -> Result<Json<CreateSessionResp>, Refusal> {
    // Opening a session requires a wallet JWT for the named wallet.
    caller.require_is(&req.wallet_pubkey)?;
    let _funding_lock = er_game_lock(&state, req.game_id).await;
    session_funding_guard(&state, &req.wallet_pubkey).await?;
    let wallet = Pubkey::from_str(&req.wallet_pubkey)
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid wallet_pubkey".to_string()))?;

    let terms = terms(&state, &req, wallet).await?;
    linkage::record_network(&state.store.pool(), &req.wallet_pubkey, &ip.0).await;
    check_players(&state, &req.wallet_pubkey, &terms).await?;
    if terms.stake_units > 0 {
        let held = read(&state, "Could not read your USDC balance", move |rpc| {
            usdc_accounts::spendable(rpc, &wallet)
        })
        .await?;
        if held < terms.stake_units {
            // The game shows how much is missing.
            return Err((
                StatusCode::PAYMENT_REQUIRED,
                format!("usdc_short:{}", terms.stake_units - held),
            ));
        }
    }
    sponsor::allow(
        &state,
        &req.wallet_pubkey,
        "game_setup",
        sponsor::Purpose::New,
    )
    .await?;

    let session_pubkey = state.store.create(req.game_id, wallet).await.map_err(|e| {
        error!("[setup] game {}: no session: {e}", req.game_id);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not create session".to_string(),
        )
    })?;
    mark_session_funded(&state, req.game_id).await?;

    let task_state = state.clone();
    let game_id = req.game_id;
    let built = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<Transaction>> {
        let rpc = solana::make_rpc(&task_state.config.solana_rpc_url)?;
        let creating = matches!(req.setup, SetupReq::Create { .. });
        let needed = session_fund_lamports(&rpc, creating, terms.stake_units > 0)?;
        let Some(payer) = sponsor::funded_payer(&task_state, &rpc)? else {
            return Ok(None);
        };
        solana::fund_account(&rpc, payer, &session_pubkey, needed)?;
        anyhow::ensure!(
            rpc.get_balance(&session_pubkey)? >= needed,
            "session funding is not yet confirmed"
        );
        let ixs = instructions(task_state.program_id, &req, wallet, session_pubkey, &terms)?;
        Ok(Some(sponsor::unsigned(&rpc, session_pubkey, &ixs)?))
    })
    .await
    .map_err(|e| unavailable("Could not prepare the game", e))?
    .map_err(|e| unavailable("Could not prepare the game", format!("{e:#}")))?
    .ok_or_else(sponsor::dry)?;

    // The session key signs last, in `activate_session`, so what leaves the server here
    // cannot be sent without coming back.
    state.prepared_setups.remember(game_id, wallet, &built);
    Ok(Json(CreateSessionResp {
        session_pubkey: session_pubkey.to_string(),
        transaction: sponsor::encode(&built)
            .map_err(|e| unavailable("Could not prepare the game", e))?,
    }))
}

pub async fn activate_session(
    State(state): State<AppState>,
    caller: crate::signing::auth::RequireWallet,
    Json(req): Json<ActivateSessionReq>,
) -> Result<Json<SigResp>, Refusal> {
    let tx_bytes = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        &req.signed_tx_b64,
    )
    .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad base64: {e}")))?;
    let tx: Transaction = bincode::deserialize(&tx_bytes)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad tx bytes: {e}")))?;
    let wallet = Pubkey::from_str(&caller.0)
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid wallet".to_string()))?;
    // Serialize activation retries for this game with creation.
    let _setup_lock = er_game_lock(&state, req.game_id).await;

    // Host and joiner send separate setup transactions for the same game.
    if state.store.wallet_activated(req.game_id, &wallet).await {
        info!("[setup] {wallet} already activated game {}", req.game_id);
        return Ok(Json(SigResp {
            sig: "already-active".to_string(),
            ..Default::default()
        }));
    }
    // The session key holds our money: it signs what this server built and nothing else.
    if !state.prepared_setups.matches(req.game_id, wallet, &tx) {
        warn!(
            "[setup] refused to co-sign for game {} from {wallet}: not the prepared transaction",
            req.game_id
        );
        return Err((
            StatusCode::BAD_REQUEST,
            "This game's setup has expired or was changed. Try again.".to_string(),
        ));
    }

    let entry = state
        .store
        .get(req.game_id)
        .await
        .map_err(|e| unavailable("Could not read the session", e))?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!(
                    "No session found for game {} — call /session/create first",
                    req.game_id
                ),
            )
        })?;
    let session_keypair = entry.keypair();
    let game_id = req.game_id;
    let rpc_url = state.config.solana_rpc_url.clone();
    let sig = tokio::task::spawn_blocking(move || {
        let rpc = solana::make_rpc(&rpc_url).map_err(|e| e.to_string())?;
        solana::cosign_and_submit_tx(&rpc, &session_keypair, &tx_bytes).map_err(|e| {
            solana::redact_urls_in(&format!(
                "Failed to submit setup TX for game {game_id}: {e}"
            ))
        })
    })
    .await
    .map_err(|e| unavailable("Could not send the game's setup", e))?
    .map_err(|msg| {
        error!("[setup] {msg}");
        (StatusCode::BAD_GATEWAY, msg)
    })?;
    info!("[setup] confirmed for game {game_id}: {sig}");

    // Track activation per wallet so retries are idempotent without blocking the other player.
    state.store.activate(game_id).await;
    state
        .store
        .record_wallet_activation(game_id, &wallet, &sig.to_string())
        .await;
    Ok(Json(SigResp {
        sig: sig.to_string(),
        ..Default::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stakes_stay_inside_the_contract_limits() {
        let prices = wager_prices::WagerPrices {
            min_wager_units: 2_000_000,
            max_wager_units: 100_000_000,
            platform_fee_units: 250_000,
        };
        for (units, allowed) in [
            (2_000_000, true),
            (100_000_000, true),
            (5_010_000, true),
            (1_990_000, false),
            (100_010_000, false),
            (5_005_000, false),
        ] {
            assert_eq!(check_stake(units, &prices).is_ok(), allowed, "{units}");
        }
    }

    #[test]
    fn the_player_signs_but_never_pays_the_network() -> anyhow::Result<()> {
        let program = xfchess_client_solana::instructions::PROGRAM_ID.parse()?;
        let (wallet, session, white) = (
            Pubkey::new_unique(),
            Pubkey::new_unique(),
            Pubkey::new_unique(),
        );
        let create = SetupReq::Create {
            stake_units: 5_000_000,
            rated: true,
            base_time_seconds: 600,
            increment_seconds: 5,
        };
        for (setup, opponent, expected) in [(create, None, 3), (SetupReq::Join, Some(white), 2)] {
            let req = CreateSessionReq {
                game_id: 9,
                wallet_pubkey: wallet.to_string(),
                setup,
            };
            let terms = Terms {
                stake_units: 5_000_000,
                opponent,
            };
            let ixs = instructions(program, &req, wallet, session, &terms)?;
            assert_eq!(ixs.len(), expected);
            let message = solana_sdk::message::Message::new(&ixs, Some(&session));
            assert_eq!(message.account_keys.first(), Some(&session));
            assert_eq!(message.header.num_required_signatures, 2);
            assert_eq!(message.account_keys.get(1), Some(&wallet));
        }
        Ok(())
    }
}
