//! Pays the network cost of players' transactions, so a player needs USDC and no SOL.
//!
//! The server signs only transactions it built itself: a request names an action and never
//! carries a transaction to sign. Each wallet has a daily limit, and all wallets together
//! have one for starting new things. An action in a game or event already under way
//! (resign, draw, cancel, leave) is never refused because other players used up the shared
//! limit: money may depend on it.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use sha2::{Digest as _, Sha256};
use solana_client::rpc_client::RpcClient;
use solana_compute_budget_interface::ComputeBudgetInstruction;
use solana_sdk::{
    instruction::Instruction,
    message::Message,
    pubkey::Pubkey,
    signature::{Keypair, Signer as _},
    transaction::Transaction,
};
use sqlx::SqlitePool;
use tracing::{error, warn};

use crate::signing::{solana, AppState};
use crate::telemetry::worker_metrics;

/// Sponsored transactions one wallet gets in 24 hours. `SPONSOR_WALLET_DAILY` overrides it.
const WALLET_DAILY: i64 = 200;
/// The same for all wallets together. `SPONSOR_DAILY` overrides it.
const TOTAL_DAILY: i64 = 5_000;
const DAY_SECS: i64 = 24 * 60 * 60;
/// A paying wallet with less than this is skipped: it must keep its own reserve, and pay
/// for new accounts.
const MIN_PAYER_LAMPORTS: u64 = 10_000_000;
/// A wallet app may add its own price to a transaction without one, which would undo our
/// signature, so ours always sets it.
const COMPUTE_UNIT_PRICE_MICRO_LAMPORTS: u64 = 10_000;

pub type Refusal = (StatusCode, String);

/// What a player is told when the server cannot pay right now.
pub fn dry() -> Refusal {
    worker_metrics::SPONSORSHIP_BUDGET_EXHAUSTED_TOTAL.fetch_add(1, Ordering::Relaxed);
    (
        StatusCode::SERVICE_UNAVAILABLE,
        "The server cannot cover network costs right now. Try again later.".to_string(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Starts something: a game or an event entry.
    New,
    /// Belongs to a game or event under way.
    UnderWay,
}

#[derive(Debug, PartialEq, Eq)]
enum Budget {
    Allowed,
    WalletSpent,
    AllSpent,
}

fn limit(name: &str, default: i64) -> i64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

async fn spend(
    pool: &SqlitePool,
    wallet: &str,
    action: &str,
    purpose: Purpose,
    now: i64,
    (wallet_daily, total_daily): (i64, i64),
) -> Result<Budget, sqlx::Error> {
    sqlx::query("DELETE FROM sponsored_transactions WHERE created_at < ?")
        .bind(now - 2 * DAY_SECS)
        .execute(pool)
        .await?;
    let (all, own): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(wallet = ?), 0) FROM sponsored_transactions
         WHERE created_at > ?",
    )
    .bind(wallet)
    .bind(now - DAY_SECS)
    .fetch_one(pool)
    .await?;
    if own >= wallet_daily {
        return Ok(Budget::WalletSpent);
    }
    if purpose == Purpose::New && all >= total_daily {
        return Ok(Budget::AllSpent);
    }
    sqlx::query("INSERT INTO sponsored_transactions (wallet, action, created_at) VALUES (?, ?, ?)")
        .bind(wallet)
        .bind(action)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(Budget::Allowed)
}

/// Counts one transaction against the daily limits, or says why it is refused.
pub async fn allow(
    state: &AppState,
    wallet: &str,
    action: &str,
    purpose: Purpose,
) -> Result<(), Refusal> {
    let limits = (
        limit("SPONSOR_WALLET_DAILY", WALLET_DAILY),
        limit("SPONSOR_DAILY", TOTAL_DAILY),
    );
    let now = chrono::Utc::now().timestamp();
    match spend(&state.store.pool(), wallet, action, purpose, now, limits).await {
        Ok(Budget::Allowed) => Ok(()),
        Ok(Budget::WalletSpent) => {
            warn!("[sponsor] {wallet} reached its daily limit ({action})");
            Err((
                StatusCode::TOO_MANY_REQUESTS,
                "This wallet has used up today's free transactions. Try again tomorrow."
                    .to_string(),
            ))
        }
        Ok(Budget::AllSpent) => {
            warn!("[sponsor] the shared daily limit is used up ({action} for {wallet})");
            Err(dry())
        }
        Err(e) => {
            error!("[sponsor] could not read the daily limits: {e}");
            Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "The server is busy; try again".to_string(),
            ))
        }
    }
}

/// Builds a transaction whose network cost `payer` pays, not signed by anyone yet. Blocking.
pub fn unsigned(
    rpc: &RpcClient,
    payer: Pubkey,
    instructions: &[Instruction],
) -> anyhow::Result<Transaction> {
    let mut all = Vec::with_capacity(instructions.len() + 1);
    all.push(ComputeBudgetInstruction::set_compute_unit_price(
        COMPUTE_UNIT_PRICE_MICRO_LAMPORTS,
    ));
    all.extend_from_slice(instructions);
    // Wallets only sign when they recognise the blockhash.
    let blockhash = solana::wallet_signable_blockhash(rpc)?;
    let mut tx = Transaction::new_unsigned(Message::new(&all, Some(&payer)));
    tx.message.recent_blockhash = blockhash;
    Ok(tx)
}

/// The same with our signature on it, for the player's wallet to sign and send. Blocking.
pub fn paid_by(
    rpc: &RpcClient,
    payer: &Keypair,
    instructions: &[Instruction],
) -> anyhow::Result<Transaction> {
    let mut tx = unsigned(rpc, payer.pubkey(), instructions)?;
    let blockhash = tx.message.recent_blockhash;
    tx.try_partial_sign(&[payer], blockhash)?;
    Ok(tx)
}

pub fn encode(tx: &Transaction) -> anyhow::Result<String> {
    Ok(STANDARD.encode(bincode::serialize(tx)?))
}

/// A paying wallet that can afford a transaction, trying each in turn. Blocking.
pub fn funded_payer<'a>(
    state: &'a AppState,
    base: &RpcClient,
) -> anyhow::Result<Option<&'a Keypair>> {
    for _ in state.feepayer.all() {
        let payer = state.feepayer.next();
        let balance = base.get_balance(&payer.pubkey())?;
        if let Some(index) = state
            .feepayer
            .all()
            .iter()
            .position(|key| key.pubkey() == payer.pubkey())
        {
            state.metrics.update_feepayer_balance(index, balance);
        }
        if balance >= MIN_PAYER_LAMPORTS {
            return Ok(Some(payer));
        }
        error!(
            "[sponsor] {} holds {balance} lamports, too few to pay for players: top it up",
            payer.pubkey()
        );
    }
    Ok(None)
}

/// Counts, builds and signs a base-layer transaction for `wallet` to sign and send, as
/// base64. `build` gets the paying wallet's key; its errors are shown to the player.
/// `counted` is who the daily limit is charged to: the wallet, or the caller's address
/// where nobody signed in.
pub async fn prepare(
    state: &AppState,
    counted: &str,
    action: &'static str,
    purpose: Purpose,
    build: impl FnOnce(&RpcClient, Pubkey) -> anyhow::Result<Vec<Instruction>> + Send + 'static,
) -> Result<String, Refusal> {
    allow(state, counted, action, purpose).await?;
    let state = state.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<Option<String>> {
        let rpc = solana::make_rpc(&state.config.solana_rpc_url)?;
        let Some(payer) = funded_payer(&state, &rpc)? else {
            return Ok(None);
        };
        let instructions = build(&rpc, payer.pubkey())?;
        Ok(Some(encode(&paid_by(&rpc, payer, &instructions)?)?))
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| {
        let message = solana::redact_urls_in(&e.to_string());
        warn!("[sponsor] {action} for {counted}: {message}");
        (StatusCode::CONFLICT, message)
    })?
    .ok_or_else(dry)
}

/// Game set-up transactions handed out for signing, each good for a few minutes: the
/// session key signs exactly these messages and no other.
#[derive(Default)]
pub struct PreparedSetups(parking_lot::Mutex<HashMap<(u64, Pubkey), Prepared>>);

/// The fingerprint of a transaction, and when it was handed out.
type Prepared = ([u8; 32], Instant);

const PREPARED_FOR: Duration = Duration::from_secs(300);

fn fingerprint(tx: &Transaction) -> [u8; 32] {
    Sha256::digest(tx.message_data()).into()
}

impl PreparedSetups {
    pub fn remember(&self, game_id: u64, wallet: Pubkey, tx: &Transaction) {
        let mut setups = self.0.lock();
        setups.retain(|_, (_, at)| at.elapsed() < PREPARED_FOR);
        setups.insert((game_id, wallet), (fingerprint(tx), Instant::now()));
    }

    /// Whether `tx` is the very transaction the server built for this wallet and game.
    pub fn matches(&self, game_id: u64, wallet: Pubkey, tx: &Transaction) -> bool {
        self.0
            .lock()
            .get(&(game_id, wallet))
            .is_some_and(|(expected, at)| {
                at.elapsed() < PREPARED_FOR && *expected == fingerprint(tx)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn limits_stop_new_things_first_and_reset_after_a_day() -> anyhow::Result<()> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        crate::infrastructure::database::migrate_session_db(&pool).await?;
        let limits = (2, 3);
        let now = 1_000_000;
        let (new, under_way) = (Purpose::New, Purpose::UnderWay);
        for (wallet, purpose, expected) in [
            ("A", new, Budget::Allowed),
            ("A", new, Budget::Allowed),
            ("A", under_way, Budget::WalletSpent),
            ("B", new, Budget::Allowed),
            ("B", new, Budget::AllSpent),
            // The shared limit never blocks a player in the middle of a game.
            ("B", under_way, Budget::Allowed),
        ] {
            let budget = spend(&pool, wallet, "t", purpose, now, limits).await?;
            assert_eq!(budget, expected, "{wallet} {purpose:?}");
        }
        let tomorrow = now + DAY_SECS + 1;
        assert_eq!(
            spend(&pool, "A", "t", new, tomorrow, limits).await?,
            Budget::Allowed
        );
        Ok(())
    }

    #[test]
    fn only_the_exact_prepared_transaction_is_accepted() {
        let (wallet, other) = (Pubkey::new_unique(), Pubkey::new_unique());
        let tx = |lamports| {
            let transfer =
                solana_system_interface::instruction::transfer(&wallet, &other, lamports);
            Transaction::new_unsigned(Message::new(&[transfer], Some(&wallet)))
        };
        let setups = PreparedSetups::default();
        setups.remember(7, wallet, &tx(1));
        assert!(setups.matches(7, wallet, &tx(1)));
        assert!(!setups.matches(7, wallet, &tx(2)), "changed by the client");
        assert!(!setups.matches(8, wallet, &tx(1)), "another game");
        assert!(!setups.matches(7, other, &tx(1)), "another wallet");
    }
}
