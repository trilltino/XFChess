use std::time::{Duration, Instant};

use anyhow::Context as _;
use sha2::{Digest, Sha256};
use solana_client::rpc_client::RpcClient;
use solana_sdk::{
    instruction::Instruction,
    pubkey::Pubkey,
    signature::{Keypair, Signer},
    transaction::Transaction,
};
use solana_system_interface::instruction as system_instruction;
use xfchess_client_compat::prelude::*;
use xfchess_rules::Game;

use crate::chain::{
    apply_compute_budget, get_blockhash_for_accounts, instructions as ix, moves::ValidMove,
    with_retry,
};
use crate::cost::measurements::{ExecutionLayer, MeasurementLog};

/// Synthetic results retain the fast orchestration benchmark. Full games exercise
/// every real pairing through checkmate, ER return and L1 finalization.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TournamentWorkload {
    #[default]
    SyntheticResults,
    FullGames,
}

impl TournamentWorkload {
    pub fn base_time_seconds(self) -> u64 {
        match self {
            Self::SyntheticResults => 60,
            Self::FullGames => 600,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TournamentGame {
    pub tournament_id: u64,
    pub size: u16,
    pub game_id: u64,
    pub white: Pubkey,
    pub black: Pubkey,
}

impl TournamentGame {
    fn address(self, program_id: Pubkey) -> Pubkey {
        Pubkey::find_program_address(&[b"game", &self.game_id.to_le_bytes()], &program_id).0
    }
}

pub(super) async fn create_tournament_game(
    rpc: &RpcClient,
    program_id: Pubkey,
    master: &Keypair,
    game: TournamentGame,
    session_key: Pubkey,
    logger: &mut MeasurementLog,
) -> anyhow::Result<()> {
    let mut instructions = vec![ix::create_tournament_game_ix(
        program_id,
        master.pubkey(),
        game.tournament_id,
        game.size,
        game.game_id,
        game.white,
        game.black,
        session_key,
    )?];
    apply_compute_budget(&mut instructions, 400_000, 10_000, 262_144);
    submit(
        rpc,
        ExecutionLayer::Solana,
        master,
        &[master],
        &instructions,
        None,
        logger,
        "tournament_game",
        "create_tournament_game",
    )
    .await?;
    let account = rpc.get_account(&game.address(program_id))?;
    anyhow::ensure!(
        account.owner == program_id,
        "game {} has the wrong owner",
        game.game_id
    );
    let snapshot = GameSnapshot::parse(&account.data)?;
    snapshot.verify_identity(game, session_key)?;
    anyhow::ensure!(
        snapshot.status == 2
            && snapshot.result_tag == 0
            && snapshot.move_count == 0
            && snapshot.nonce == 0
            && !snapshot.delegated,
        "game {} was not created Active",
        game.game_id
    );
    Ok(())
}

/// Returns only the winner observed on both chains after the complete game.
/// A missing checkmate, unexpected result or failed relay never becomes a
/// synthetic tournament result.
pub(super) async fn play_tournament_game(
    base_rpc: &RpcClient,
    er_rpc: &RpcClient,
    program_id: Pubkey,
    master: &Keypair,
    game: TournamentGame,
    logger: &mut MeasurementLog,
) -> anyhow::Result<Pubkey> {
    let moves = fools_mate_sequence()?;
    let final_board = moves
        .last()
        .context("empty tournament move script")?
        .next_board;
    let session = Keypair::new();
    let game_pda = game.address(program_id);

    // The Game fee payer must sign delegation, and the same key signs both
    // automatically created per-player move sessions, just as in the backend.
    submit(
        base_rpc,
        ExecutionLayer::Solana,
        master,
        &[master],
        &[system_instruction::transfer(
            &master.pubkey(),
            &session.pubkey(),
            20_000_000,
        )],
        None,
        logger,
        "funding",
        "fund_tournament_session",
    )
    .await?;
    create_tournament_game(base_rpc, program_id, master, game, session.pubkey(), logger).await?;

    let mut delegate = vec![ix::delegate_game_ix(
        program_id,
        game_pda,
        master.pubkey(),
        session.pubkey(),
        game.game_id,
        7200,
    )?];
    apply_compute_budget(&mut delegate, 300_000, 10_000, 262_144);
    submit(
        base_rpc,
        ExecutionLayer::Solana,
        master,
        &[master, &session],
        &delegate,
        None,
        logger,
        "delegation",
        "delegate_game",
    )
    .await?;

    wait_for_game(er_rpc, program_id, game, session.pubkey(), true, None).await?;
    for (index, mv) in moves.iter().enumerate() {
        let player = if index % 2 == 0 {
            game.white
        } else {
            game.black
        };
        let mut instructions = vec![ix::record_move_ix(
            program_id,
            session.pubkey(),
            player,
            game.game_id,
            mv.uci,
            mv.next_board,
            (index + 1) as u64,
            None,
        )?];
        apply_compute_budget(&mut instructions, 200_000, 10_000, 262_144);
        submit(
            er_rpc,
            ExecutionLayer::Er,
            &session,
            &[&session],
            &instructions,
            Some(game_pda),
            logger,
            "tournament_gameplay",
            "record_move",
        )
        .await?;
    }
    let finished = wait_for_game(
        er_rpc,
        program_id,
        game,
        session.pubkey(),
        true,
        Some(&final_board),
    )
    .await?;
    let winner = finished
        .winner
        .context("finished tournament game has no winner")?;

    let mut undelegate = vec![ix::undelegate_game_ix(
        program_id,
        game_pda,
        session.pubkey(),
        game.game_id,
    )?];
    apply_compute_budget(&mut undelegate, 300_000, 10_000, 262_144);
    submit(
        er_rpc,
        ExecutionLayer::Er,
        &session,
        &[&session],
        &undelegate,
        Some(game_pda),
        logger,
        "delegation",
        "undelegate_game",
    )
    .await?;
    wait_for_game(
        base_rpc,
        program_id,
        game,
        session.pubkey(),
        false,
        Some(&final_board),
    )
    .await?;

    // Tournament games have zero wager and are Free. Finalization updates the
    // players' game records and refunds Game rent to its session; tournament
    // prize money is distributed separately after all results are recorded.
    let mut finalize = vec![ix::finalize_game_ix(
        program_id,
        game.game_id,
        game.white,
        game.black,
        session.pubkey(),
    )?];
    apply_compute_budget(&mut finalize, 250_000, 10_000, 262_144);
    submit(
        base_rpc,
        ExecutionLayer::Solana,
        master,
        &[master],
        &finalize,
        None,
        logger,
        "tournament_game",
        "finalize_game",
    )
    .await?;

    // Return the temporary funding and refunded Game rent. The master pays this
    // transfer's fee, so the session can return its entire remaining balance.
    let remaining = base_rpc.get_balance(&session.pubkey())?;
    if remaining > 0 {
        submit(
            base_rpc,
            ExecutionLayer::Solana,
            master,
            &[master, &session],
            &[system_instruction::transfer(
                &session.pubkey(),
                &master.pubkey(),
                remaining,
            )],
            None,
            logger,
            "funding",
            "reclaim_tournament_session",
        )
        .await?;
    }
    println!(
        "       Game {}: four plies, black checkmates; finalized on L1",
        game.game_id
    );
    Ok(winner)
}

#[allow(clippy::too_many_arguments)]
async fn submit(
    rpc: &RpcClient,
    layer: ExecutionLayer,
    payer: &Keypair,
    signers: &[&Keypair],
    instructions: &[Instruction],
    routed_game: Option<Pubkey>,
    logger: &mut MeasurementLog,
    group: &str,
    name: &str,
) -> anyhow::Result<()> {
    let blockhash = match routed_game {
        Some(game) => get_blockhash_for_accounts(rpc, &[game])?,
        None => rpc.get_latest_blockhash()?,
    };
    // Retry the same signed transaction, never a second move with a fresh nonce.
    let tx =
        Transaction::new_signed_with_payer(instructions, Some(&payer.pubkey()), signers, blockhash);
    let signature = tx
        .signatures
        .first()
        .context("unsigned benchmark transaction")?
        .to_string();
    let sent = with_retry(|| rpc.send_sdk_and_confirm_transaction(&tx)).await;
    // Retain the signed attempt even if confirmation fails; metadata collection
    // can distinguish a landed failure from an unavailable transaction.
    logger.log(layer, group, name, sent.is_ok(), Some(signature));
    sent.with_context(|| format!("tournament game instruction {name} failed"))?;
    Ok(())
}

fn fools_mate_sequence() -> anyhow::Result<Vec<ValidMove>> {
    let mut board = Game::default();
    let mut moves = Vec::with_capacity(4);
    for uci in [*b"f2f3\0", *b"e7e5\0", *b"g2g4\0", *b"d8h4\0"] {
        let text = std::str::from_utf8(&uci[..4])?;
        board
            .play_uci(text)
            .map_err(|error| anyhow::anyhow!("illegal tournament move {text}: {error}"))?;
        moves.push(ValidMove {
            uci,
            next_board: board.compact_board().to_bytes(),
        });
    }
    anyhow::ensure!(
        board.is_checkmate() && board.white_to_move(),
        "tournament script must end in black checkmate"
    );
    Ok(moves)
}

async fn wait_for_game(
    rpc: &RpcClient,
    program_id: Pubkey,
    game: TournamentGame,
    session_key: Pubkey,
    delegated: bool,
    final_board: Option<&[u8; 68]>,
) -> anyhow::Result<GameSnapshot> {
    let started = Instant::now();
    loop {
        let checked = (|| -> anyhow::Result<GameSnapshot> {
            let account = rpc.get_account(&game.address(program_id))?;
            anyhow::ensure!(
                account.owner == program_id,
                "Game owner has not returned to program"
            );
            let snapshot = GameSnapshot::parse(&account.data)?;
            snapshot.verify_identity(game, session_key)?;
            anyhow::ensure!(
                snapshot.delegated == delegated,
                "Game delegation state has not propagated"
            );
            match final_board {
                Some(board) => snapshot.verify_checkmate(game.black, board)?,
                None => anyhow::ensure!(snapshot.status == 2 && snapshot.result_tag == 0
                    && snapshot.move_count == 0 && snapshot.nonce == 0
                    && snapshot.board == Game::default().compact_board().to_bytes(),
                    "Game is not at its active starting position (requires move-validation deployment)"),
            }
            Ok(snapshot)
        })();
        match checked {
            Ok(snapshot) => return Ok(snapshot),
            Err(error) if started.elapsed() >= Duration::from_secs(60) => {
                return Err(error).with_context(|| {
                    format!(
                        "timed out waiting for game {} (delegated={delegated}, finished={})",
                        game.game_id,
                        final_board.is_some()
                    )
                });
            }
            Err(_) => tokio::time::sleep(Duration::from_secs(2)).await,
        }
    }
}

/// Decode the Game prefix directly, avoiding an on-chain program dependency.
/// Borsh enum/Option payloads are variable length, including GameResult::Winner.
#[derive(Debug)]
struct GameSnapshot {
    game_id: u64,
    white: Pubkey,
    black: Pubkey,
    status: u8,
    fee_payer: Pubkey,
    result_tag: u8,
    winner: Option<Pubkey>,
    board: [u8; 68],
    move_count: u16,
    delegated: bool,
    tournament_id: Option<u64>,
    nonce: u64,
}

impl GameSnapshot {
    fn parse(mut data: &[u8]) -> anyhow::Result<Self> {
        anyhow::ensure!(
            take::<8>(&mut data)? == Sha256::digest(b"account:Game")[..8],
            "wrong Game discriminator"
        );
        let game_id = u64::from_le_bytes(take(&mut data)?);
        let white = Pubkey::new_from_array(take(&mut data)?);
        let black = Pubkey::new_from_array(take(&mut data)?);
        let [status] = take(&mut data)?;
        let _timestamps_and_fees = take::<16>(&mut data)?;
        let fee_payer = Pubkey::new_from_array(take(&mut data)?);
        let [result_tag] = take(&mut data)?;
        let winner = match result_tag {
            0 | 2 => None,
            1 => Some(Pubkey::new_from_array(take(&mut data)?)),
            _ => anyhow::bail!("invalid GameResult tag {result_tag}"),
        };
        let board = take(&mut data)?;
        let move_count = u16::from_le_bytes(take(&mut data)?);
        let _clocks_and_wager = take::<28>(&mut data)?;
        match take::<1>(&mut data)? {
            [0] => {}
            [1] => {
                let _token = take::<32>(&mut data)?;
            }
            _ => anyhow::bail!("invalid wager_token tag"),
        }
        let _kind_and_time_control = take::<21>(&mut data)?;
        let delegated = match take::<1>(&mut data)? {
            [0] => false,
            [1] => true,
            _ => anyhow::bail!("invalid delegation flag"),
        };
        let tournament_id = match take::<1>(&mut data)? {
            [0] => None,
            [1] => Some(u64::from_le_bytes(take(&mut data)?)),
            _ => anyhow::bail!("invalid tournament_id tag"),
        };
        let nonce = u64::from_le_bytes(take(&mut data)?);
        Ok(Self {
            game_id,
            white,
            black,
            status,
            fee_payer,
            result_tag,
            winner,
            board,
            move_count,
            delegated,
            tournament_id,
            nonce,
        })
    }

    fn verify_identity(&self, game: TournamentGame, session_key: Pubkey) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.game_id == game.game_id
                && self.white == game.white
                && self.black == game.black
                && self.tournament_id == Some(game.tournament_id)
                && self.fee_payer == session_key,
            "game {} identity/players/session mismatch",
            game.game_id
        );
        Ok(())
    }

    fn verify_checkmate(&self, black: Pubkey, final_board: &[u8; 68]) -> anyhow::Result<()> {
        anyhow::ensure!(self.status == 5 && self.result_tag == 1 && self.winner == Some(black)
            && self.move_count == 4 && self.nonce == 4 && &self.board == final_board,
            "game {} did not finish with the four-ply black checkmate (status={}, moves={}, nonce={}, winner={:?})",
            self.game_id, self.status, self.move_count, self.nonce, self.winner);
        Ok(())
    }
}

fn take<const N: usize>(data: &mut &[u8]) -> anyhow::Result<[u8; N]> {
    anyhow::ensure!(data.len() >= N, "truncated Game account");
    let (field, remaining) = data.split_at(N);
    *data = remaining;
    Ok(field.try_into()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tournament_script_is_legal_and_checkmates_only_on_last_ply() -> anyhow::Result<()> {
        let mut game = Game::default();
        let moves = fools_mate_sequence()?;
        assert_eq!(moves.len(), 4);
        for (index, mv) in moves.iter().enumerate() {
            game.play_uci(std::str::from_utf8(&mv.uci[..4])?)
                .map_err(anyhow::Error::msg)?;
            assert_eq!(mv.next_board, game.compact_board().to_bytes());
            assert_eq!(game.is_checkmate(), index == 3);
        }
        assert!(game.white_to_move());
        assert!(game.legal_moves().is_empty());
        Ok(())
    }

    fn serialized_game(winner: Option<Pubkey>, wager_token: Option<Pubkey>) -> Vec<u8> {
        let mut bytes = Sha256::digest(b"account:Game")[..8].to_vec();
        bytes.extend(17u64.to_le_bytes());
        bytes.extend([1u8; 32]); // white
        bytes.extend([2u8; 32]); // black
        bytes.push(if winner.is_some() { 5 } else { 2 });
        bytes.extend(100i64.to_le_bytes());
        bytes.extend(10_000u64.to_le_bytes());
        bytes.extend([3u8; 32]); // session
        bytes.push(u8::from(winner.is_some()));
        if let Some(winner) = winner {
            bytes.extend(winner.to_bytes());
        }
        bytes.extend([4u8; 68]);
        bytes.extend(4u16.to_le_bytes());
        bytes.extend(0u16.to_le_bytes()); // halfmove clock
        bytes.extend(5u16.to_le_bytes()); // turn
        bytes.extend(90i64.to_le_bytes()); // created
        bytes.extend(100i64.to_le_bytes()); // updated
        bytes.extend(0u64.to_le_bytes()); // wager
        bytes.push(u8::from(wager_token.is_some()));
        if let Some(token) = wager_token {
            bytes.extend(token.to_bytes());
        }
        bytes.push(0); // game type
        bytes.push(0); // Free match
        bytes.extend(0u64.to_le_bytes()); // country fee
        bytes.extend(600u64.to_le_bytes());
        bytes.extend(0u16.to_le_bytes()); // increment
        bytes.push(255); // bump
        bytes.push(0); // undelegated
        bytes.push(1); // tournament present
        bytes.extend(123u64.to_le_bytes());
        bytes.extend(4u64.to_le_bytes());
        bytes.push(0); // no draw offer
        bytes
    }

    #[test]
    fn game_decode_handles_variable_result_and_token_payloads() -> anyhow::Result<()> {
        let black = Pubkey::new_from_array([2; 32]);
        for winner in [None, Some(black)] {
            for token in [None, Some(Pubkey::new_unique())] {
                let snapshot = GameSnapshot::parse(&serialized_game(winner, token))?;
                assert_eq!(snapshot.winner, winner);
                assert_eq!(snapshot.move_count, 4);
                assert_eq!(snapshot.nonce, 4);
                assert_eq!(snapshot.tournament_id, Some(123));
                assert!(!snapshot.delegated);
                snapshot.verify_identity(
                    TournamentGame {
                        tournament_id: 123,
                        size: 2,
                        game_id: 17,
                        white: Pubkey::new_from_array([1; 32]),
                        black,
                    },
                    Pubkey::new_from_array([3; 32]),
                )?;
            }
        }
        Ok(())
    }

    #[test]
    fn finished_result_verification_rejects_missing_or_wrong_winner_and_board() -> anyhow::Result<()>
    {
        let black = Pubkey::new_from_array([2; 32]);
        let mut snapshot = GameSnapshot::parse(&serialized_game(Some(black), None))?;
        snapshot.verify_checkmate(black, &[4; 68])?;
        assert!(snapshot.verify_checkmate(black, &[5; 68]).is_err());
        snapshot.winner = Some(Pubkey::new_unique());
        assert!(snapshot.verify_checkmate(black, &[4; 68]).is_err());
        let unfinished = GameSnapshot::parse(&serialized_game(None, None))?;
        assert!(unfinished.verify_checkmate(black, &[4; 68]).is_err());
        assert!(GameSnapshot::parse(&[0; 40]).is_err());
        let bytes = serialized_game(Some(black), None);
        assert!(GameSnapshot::parse(&bytes[..bytes.len() - 4]).is_err());
        Ok(())
    }

    #[test]
    fn tournament_session_signs_delegation_and_each_players_move_account() -> anyhow::Result<()> {
        let program = Pubkey::new_unique();
        let master = Keypair::new();
        let session = Keypair::new();
        let white = Pubkey::new_unique();
        let black = Pubkey::new_unique();
        let game_id: u64 = 17;
        let game_pda = Pubkey::find_program_address(&[b"game", &game_id.to_le_bytes()], &program).0;
        let delegate = ix::delegate_game_ix(
            program,
            game_pda,
            master.pubkey(),
            session.pubkey(),
            game_id,
            7200,
        )?;
        let tx = Transaction::new_signed_with_payer(
            &[delegate],
            Some(&master.pubkey()),
            &[&master, &session],
            solana_sdk::hash::Hash::new_unique(),
        );
        tx.verify()?;
        let mut session_accounts = Vec::new();
        for player in [white, black] {
            let mv = &fools_mate_sequence()?[0];
            let instruction = ix::record_move_ix(
                program,
                session.pubkey(),
                player,
                game_id,
                mv.uci,
                mv.next_board,
                1,
                None,
            )?;
            assert_eq!(instruction.accounts[1].pubkey, session.pubkey());
            assert!(instruction.accounts[1].is_signer);
            session_accounts.push(instruction.accounts[2].pubkey);
        }
        assert_ne!(session_accounts[0], session_accounts[1]);
        let finalize = ix::finalize_game_ix(program, game_id, white, black, session.pubkey())?;
        assert_eq!(finalize.accounts[7].pubkey, session.pubkey());
        assert!(!finalize.accounts[7].is_signer);
        Ok(())
    }
}
