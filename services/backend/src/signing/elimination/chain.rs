//! Mirrors a bracket onto the chain, signed by the tournament authority.
//!
//! Results are decided off-chain first ([`super::service`]) and marked
//! `chain_synced` only once both `record_result` and the winner's
//! `advance_winner` have landed. Each step checks the on-chain match first, so a
//! retry after a lost confirmation or a restart never re-sends a landed
//! transaction. Unsynced matches are retried by the orchestrator's reconcile pass.

use std::str::FromStr;

use solana_client::rpc_client::RpcClient;
use solana_sdk::instruction::Instruction;
use solana_sdk::message::Message;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::{Keypair, Signer};
use tracing::{error, info, warn};

use crate::signing::orchestrator::ChainConfig;
use crate::signing::solana::tournament_account::{
    fetch_bracket_match, match_pda, MATCH_STATUS_COMPLETED,
};
use crate::signing::solana::{
    advance_winner_ix, initialize_match_ix, make_rpc, record_result_ix, sign_and_submit,
};
use crate::signing::storage::tournament::{FormatState, TournamentRecord};

use super::bracket::{EliminationState, TournamentMatch};
use super::service::EliminationService;

/// Largest serialized transaction the network accepts.
const PACKET_DATA_SIZE: usize = 1232;

/// `initialize_match` for every match of a freshly drawn bracket, round one through
/// the final. Indices, rounds and pointers come from `bracket`, the same draw the
/// store keeps, so the two cannot disagree.
fn initialize_match_ixs(
    program_id: &Pubkey,
    authority: &Pubkey,
    tournament_id: u64,
    bracket: &EliminationState,
) -> Vec<Instruction> {
    let seat = |player: &Option<String>| player.as_deref().and_then(|p| Pubkey::from_str(p).ok());
    bracket
        .matches
        .iter()
        .map(|m| {
            initialize_match_ix(
                program_id,
                crate::signing::solana::MatchInit {
                    tournament_id,
                    match_index: m.match_index,
                    round: m.round,
                    player_white: seat(&m.player_white).as_ref(),
                    player_black: seat(&m.player_black).as_ref(),
                    next_match_for_winner: m.next_match_for_winner,
                    next_match_slot: m.next_match_slot,
                    authority,
                },
            )
        })
        .collect()
}

/// Groups `ixs`, in order, into as few transactions paid and signed by `authority`
/// as fit the packet limit. A seated match takes about 130 bytes, an empty one half that.
fn pack(authority: &Pubkey, ixs: Vec<Instruction>) -> Vec<Vec<Instruction>> {
    // One signature and its count precede the message.
    const MAX_MESSAGE: usize = PACKET_DATA_SIZE - 65;
    let mut batches: Vec<Vec<Instruction>> = Vec::new();
    for ix in ixs {
        if let Some(batch) = batches.last_mut() {
            batch.push(ix.clone());
            if Message::new(batch, Some(authority)).serialize().len() <= MAX_MESSAGE {
                continue;
            }
            batch.pop();
        }
        batches.push(vec![ix]);
    }
    batches
}

/// Every match account of a freshly drawn bracket, in transaction-sized batches.
pub fn initialize_match_batches(
    program_id: &Pubkey,
    authority: &Pubkey,
    tournament_id: u64,
    bracket: &EliminationState,
) -> Vec<Vec<Instruction>> {
    pack(
        authority,
        initialize_match_ixs(program_id, authority, tournament_id, bracket),
    )
}

/// Creates the match accounts of a freshly drawn bracket that are not on-chain yet,
/// so a start that stopped half-way can be repeated.
pub fn initialize_matches(
    rpc: &RpcClient,
    program_id: &Pubkey,
    authority: &Keypair,
    tournament_id: u64,
    bracket: &EliminationState,
) -> Result<(), String> {
    const ACCOUNTS_PER_READ: usize = 100;
    let ixs = initialize_match_ixs(program_id, &authority.pubkey(), tournament_id, bracket);
    let pdas: Vec<Pubkey> = bracket
        .matches
        .iter()
        .map(|m| match_pda(program_id, tournament_id, m.match_index))
        .collect();
    let mut exists = Vec::with_capacity(pdas.len());
    for chunk in pdas.chunks(ACCOUNTS_PER_READ) {
        let accounts = rpc
            .get_multiple_accounts(chunk)
            .map_err(|e| format!("read match accounts: {e}"))?;
        exists.extend(accounts.iter().map(Option::is_some));
    }
    let missing = ixs
        .into_iter()
        .zip(exists)
        .filter_map(|(ix, exists)| (!exists).then_some(ix))
        .collect();
    for (batch, ixs) in pack(&authority.pubkey(), missing).iter().enumerate() {
        sign_and_submit(rpc, authority, ixs)
            .map_err(|e| format!("initialize_match batch {batch}: {e}"))?;
    }
    Ok(())
}

/// Brings the on-chain bracket up to the store and records what landed. The final's
/// result, which finishes the event on chain and opens its prizes, waits for `release`
/// from the fair play checks ([`crate::signing::fair_play`]).
pub async fn reconcile(
    service: &EliminationService,
    cfg: &ChainConfig,
    t: &TournamentRecord,
    release: bool,
) {
    let FormatState::Elimination(bracket) = &t.state else {
        return;
    };
    if bracket.unsynced().next().is_none() {
        return;
    }
    let Ok(program_id) = Pubkey::from_str(&cfg.program_id) else {
        error!("[elimination] invalid program ID {}", cfg.program_id);
        return;
    };
    let tournament_id = t.tournament_id;
    let (cfg, bracket) = (cfg.clone(), bracket.clone());
    let progress = match tokio::task::spawn_blocking(move || {
        mirror_to_chain(&cfg, &program_id, tournament_id, &bracket, release)
    })
    .await
    {
        Ok(progress) => progress,
        Err(e) => {
            error!("[elimination] tournament {tournament_id} chain mirror panicked: {e}");
            return;
        }
    };
    if let Some(e) = &progress.error {
        warn!("[elimination] tournament {tournament_id} chain reconcile stopped: {e}");
    }
    if !progress.synced.is_empty() {
        service.mark_synced(tournament_id, &progress.synced).await;
        info!(
            "[elimination] tournament {tournament_id}: matches {:?} confirmed on-chain",
            progress.synced
        );
    }
}

#[derive(Debug, Default)]
struct ChainProgress {
    synced: Vec<u16>,
    error: Option<String>,
}

/// Blocking body of [`reconcile`]. Stops at the first failure: a later match's seat
/// is filled by an earlier match's advance, so bracket order matters.
fn mirror_to_chain(
    cfg: &ChainConfig,
    program_id: &Pubkey,
    tournament_id: u64,
    bracket: &EliminationState,
    release: bool,
) -> ChainProgress {
    let rpc = match make_rpc(&cfg.rpc_url) {
        Ok(rpc) => rpc,
        Err(error) => {
            return ChainProgress {
                error: Some(error.to_string()),
                ..Default::default()
            }
        }
    };
    let mut progress = ChainProgress::default();
    for m in bracket.unsynced() {
        if m.next_match_for_winner.is_none() && !release {
            // The final: held until every game of the event has a result.
            break;
        }
        match sync_match(&rpc, program_id, &cfg.authority, tournament_id, m) {
            Ok(()) => progress.synced.push(m.match_index),
            Err(e) => {
                progress.error = Some(format!("match {}: {e}", m.match_index));
                break;
            }
        }
    }
    progress
}

fn sync_match(
    rpc: &RpcClient,
    program_id: &Pubkey,
    authority: &Keypair,
    tournament_id: u64,
    m: &TournamentMatch,
) -> Result<(), String> {
    let pubkey = |player: Option<&str>| {
        player
            .and_then(|p| Pubkey::from_str(p).ok())
            .ok_or_else(|| format!("{player:?} is not a wallet"))
    };
    let winner = pubkey(m.winner.as_deref())?;
    let loser = pubkey(m.loser())?;

    let on_chain = fetch_bracket_match(rpc, program_id, tournament_id, m.match_index)?;
    if on_chain.status == MATCH_STATUS_COMPLETED {
        if on_chain.winner != Some(winner) {
            return Err(format!(
                "on-chain winner {:?} differs from {winner}",
                on_chain.winner
            ));
        }
    } else {
        let ix = record_result_ix(
            program_id,
            tournament_id,
            m.match_index,
            &winner,
            &loser,
            &authority.pubkey(),
        );
        sign_and_submit(rpc, authority, &[ix]).map_err(|e| format!("record_result: {e}"))?;
    }

    let Some(next) = m.next_match_for_winner else {
        return Ok(());
    };
    let next_on_chain = fetch_bracket_match(rpc, program_id, tournament_id, next)?;
    let seated = if m.next_match_slot == 0 {
        next_on_chain.player_white
    } else {
        next_on_chain.player_black
    };
    if seated != Some(winner) {
        let ix = advance_winner_ix(
            program_id,
            tournament_id,
            m.match_index,
            next,
            &authority.pubkey(),
        );
        sign_and_submit(rpc, authority, &[ix]).map_err(|e| format!("advance_winner: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_sdk::transaction::Transaction;

    #[test]
    fn every_bracket_size_is_created_in_transactions_that_fit_a_packet() -> anyhow::Result<()> {
        let authority = Keypair::new();
        for size in [2usize, 4, 8, 16, 32, 64, 128, 256] {
            let seeds: Vec<String> = (0..size)
                .map(|_| Pubkey::new_unique().to_string())
                .collect();
            let bracket = EliminationState::draw(7, &seeds);
            let batches =
                initialize_match_batches(&Pubkey::new_unique(), &authority.pubkey(), 7, &bracket);
            assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), size - 1);
            for ixs in batches {
                let tx = Transaction::new_signed_with_payer(
                    &ixs,
                    Some(&authority.pubkey()),
                    &[&authority],
                    solana_sdk::hash::Hash::new_unique(),
                );
                let bytes = bincode::serialize(&tx)?.len();
                assert!(bytes <= 1232, "{size} players: a {bytes}-byte transaction");
            }
        }
        Ok(())
    }
}
