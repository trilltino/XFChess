//! Sends what finished per-game session keys still hold back to the server's fee payer.
//!
//! `/session/create` and `/session/activate` fund each per-game session key from
//! `FEE_PAYER_KEYS`. The key pays the Game and RecoveryIdentity rent at create_game and the
//! finalize fee, and finalize closes the Game account back into it. Nothing spends what is
//! left, so once its game can no longer use the key this task empties it. Global session
//! keys belong to the player and are never touched.

use crate::signing::routes::main::er_game_lock;
use crate::signing::solana::{self, game_account, GAME_SEED};
use crate::signing::AppState;
use solana_sdk::account::Account;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signer::Signer;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use xfchess_client_compat::prelude::*;

const FIRST_PASS_DELAY: Duration = Duration::from_secs(120);
const PASS_INTERVAL: Duration = Duration::from_secs(600);
/// An unactivated session may still have a wallet prompt open for this long.
const UNACTIVATED_GRACE_SECS: i64 = 60 * 60;
/// Sessions looked at per pass.
const CANDIDATES_PER_PASS: i64 = 1_000;
/// Transfers per pass, so a backlog does not flood the RPC provider.
const MAX_TRANSFERS_PER_PASS: usize = 50;
const RPC_BATCH: usize = 100;

/// Whether a game can still make its session key pay, or pay into it.
#[derive(Debug, PartialEq, Eq)]
enum KeyUse {
    Finished,
    InUse,
}

/// `game` is the Game account, `None` when it does not exist.
fn key_use(game: Option<&Account>, program_id: &Pubkey) -> KeyUse {
    let Some(account) = game else {
        // Closed by finalize (its rent went to the key first), or never created.
        return KeyUse::Finished;
    };
    if account.owner != *program_id {
        // Delegated to the rollup.
        return KeyUse::InUse;
    }
    match game_account::parse(&account.data) {
        // The states the settlement worker stops acting on.
        Some(game) if game.is_terminal() => KeyUse::Finished,
        // Cancelled before anyone joined: the creator was refunded and finalize cannot run.
        Some(game)
            if game.status == game_account::STATUS_CANCELLED
                && !game.is_delegated
                && game.black == Pubkey::default() =>
        {
            KeyUse::Finished
        }
        _ => KeyUse::InUse,
    }
}

pub fn spawn_session_reclaim(state: Arc<AppState>) {
    let shutdown = state.shutdown.clone();
    shutdown.spawn(async move {
        info!(
            "[session_reclaim] started ({}s interval)",
            PASS_INTERVAL.as_secs()
        );
        if !state.shutdown.sleep(FIRST_PASS_DELAY).await {
            return;
        }
        let mut ticker = tokio::time::interval(PASS_INTERVAL);
        while state.shutdown.tick(&mut ticker).await {
            if let Err(e) = reclaim_pass(&state).await {
                warn!(
                    "[session_reclaim] pass failed: {}",
                    solana::redact_urls_in(&e.to_string())
                );
            }
        }
    });
}

#[derive(Default)]
struct PassSummary {
    transfers: usize,
    lamports: u64,
    already_empty: usize,
    in_use: usize,
}

async fn reclaim_pass(state: &AppState) -> anyhow::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    let candidates = state
        .store
        .reclaim_candidates(now, UNACTIVATED_GRACE_SECS, CANDIDATES_PER_PASS)
        .await?;
    if candidates.is_empty() {
        return Ok(());
    }

    let program_id = state.program_id;
    let pdas: Vec<Pubkey> = candidates
        .iter()
        .map(|id| Pubkey::find_program_address(&[GAME_SEED, &id.to_le_bytes()], &program_id).0)
        .collect();
    let rpc = state.solana_rpc.clone();
    // `None`: the batch could not be read this pass.
    let games: Vec<Option<Option<Account>>> = tokio::task::spawn_blocking(move || {
        let mut out = Vec::with_capacity(pdas.len());
        for chunk in pdas.chunks(RPC_BATCH) {
            match rpc.get_multiple_sdk_accounts(chunk) {
                Ok(accounts) => out.extend(accounts.into_iter().map(Some)),
                Err(e) => {
                    warn!(
                        "[session_reclaim] game account lookup failed: {}",
                        solana::redact_urls_in(&e.to_string())
                    );
                    out.extend(std::iter::repeat_n(None, chunk.len()));
                }
            }
        }
        out
    })
    .await?;

    let mut summary = PassSummary::default();
    for (game_id, game) in candidates.into_iter().zip(games) {
        if state.shutdown.requested() {
            break;
        }
        if summary.transfers >= MAX_TRANSFERS_PER_PASS {
            break;
        }
        let Some(game) = game else { continue };
        if key_use(game.as_ref(), &program_id) == KeyUse::InUse {
            summary.in_use += 1;
            continue;
        }
        match reclaim_one(state, game_id).await {
            Ok(Some(lamports)) => {
                summary.transfers += 1;
                summary.lamports = summary.lamports.saturating_add(lamports);
            }
            Ok(None) => summary.already_empty += 1,
            Err(e) => warn!(
                "[session_reclaim] game {game_id}: {}",
                solana::redact_urls_in(&e.to_string())
            ),
        }
    }
    if summary.transfers > 0 || summary.already_empty > 0 {
        info!(
            "[session_reclaim] returned {} lamports from {} session keys; {} were already empty, {} still in use",
            summary.lamports, summary.transfers, summary.already_empty, summary.in_use
        );
    }
    Ok(())
}

/// Empties one finished session key into the fee payer. `None` when there was nothing to send.
async fn reclaim_one(state: &AppState, game_id: u64) -> anyhow::Result<Option<u64>> {
    // Create and activate fund the key while holding this lock.
    let _lock = er_game_lock(state, game_id).await;
    let Some(entry) = state.store.get(game_id).await? else {
        return Ok(None);
    };
    if entry.active || entry.is_global {
        return Ok(None);
    }
    let key = entry.keypair();
    let to = state.feepayer.next().pubkey();
    let rpc = state.solana_rpc.clone();
    let sent =
        tokio::task::spawn_blocking(move || solana::empty_account(&rpc, &key, &to)).await??;
    state.store.mark_reclaimed(game_id).await?;
    Ok(sent.map(|(sig, lamports)| {
        info!(
            "[session_reclaim] game {game_id}: returned {lamports} lamports from session key {} to fee payer {to} ({sig})",
            entry.session_pubkey()
        );
        lamports
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(owner: Pubkey, data: Vec<u8>) -> Account {
        Account {
            lamports: 1,
            data,
            owner,
            executable: false,
            rent_epoch: 0,
        }
    }

    #[test]
    fn a_closed_or_never_created_game_has_finished_with_its_key() {
        assert_eq!(key_use(None, &Pubkey::new_unique()), KeyUse::Finished);
    }

    fn game(status: u8, black: Pubkey, is_delegated: bool) -> Vec<u8> {
        game_account::test_data::game_data(
            Pubkey::new_unique(),
            black,
            status,
            None,
            game_account::RESULT_NONE,
            None,
            is_delegated,
            None,
            0,
        )
    }

    #[test]
    fn a_delegated_or_unreadable_game_may_still_use_its_key() {
        let program_id = Pubkey::new_unique();
        let delegated = account(Pubkey::new_unique(), vec![0; 64]);
        assert_eq!(key_use(Some(&delegated), &program_id), KeyUse::InUse);
        let unreadable = account(program_id, vec![0; 3]);
        assert_eq!(key_use(Some(&unreadable), &program_id), KeyUse::InUse);
    }

    #[test]
    fn only_games_nothing_will_settle_release_their_key() {
        use game_account::*;
        let program_id = Pubkey::new_unique();
        let opponent = Pubkey::new_unique();
        let state = |status, black, delegated| {
            key_use(
                Some(&account(program_id, game(status, black, delegated))),
                &program_id,
            )
        };
        assert_eq!(state(STATUS_SETTLED, opponent, false), KeyUse::Finished);
        assert_eq!(state(STATUS_EXPIRED, opponent, false), KeyUse::Finished);
        assert_eq!(
            state(STATUS_CANCELLED, Pubkey::default(), false),
            KeyUse::Finished
        );
        // A joined game that was cancelled still has to be finalized, paid by the key.
        assert_eq!(state(STATUS_CANCELLED, opponent, false), KeyUse::InUse);
        assert_eq!(
            state(STATUS_WAITING_FOR_OPPONENT, Pubkey::default(), false),
            KeyUse::InUse
        );
        assert_eq!(state(STATUS_ACTIVE, opponent, false), KeyUse::InUse);
        assert_eq!(state(STATUS_FINISHED, opponent, false), KeyUse::InUse);
    }
}
