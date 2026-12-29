//! The fair play rules for wagers (anti-cheat plan, section 4.6 step B, and group E):
//! a finished wager waits before anyone can settle it, the review key can pay a checked
//! game at once or hold it, a held or disputed game that nobody decides pays its original
//! result, and the review key never moves money to itself or to us.
#[path = "common/agave.rs"]
pub mod agave;
use anyhow::Context as _;
pub mod common;

use anchor_lang::{AccountDeserialize, InstructionData, Space, ToAccountMetas};
use common::*;
use solana_sdk::{
    account::Account, clock::Clock, instruction::Instruction, pubkey::Pubkey,
    signature::Keypair, signer::Signer,
};
use xfchess_game::errors::GameErrorCode;
use xfchess_game::state::{
    DisputeRecord, DisputeStatus, Game, GameResult, GameStatus, GameType, MatchType,
    PlayerProfile,
};

const WAGER: u64 = 100_000_000;
const DAY: i64 = 86_400;
const BOND: u64 = xfchess_game::constants::DISPUTE_BOND_LAMPORTS;

fn treasury() -> Pubkey {
    Pubkey::find_program_address(&[b"treasury_vault"], &xfchess_game::ID).0
}

fn profile(player: Pubkey) -> anyhow::Result<(Pubkey, Account)> {
    let key = Pubkey::find_program_address(&[b"profile", player.as_ref()], &xfchess_game::ID).0;
    let value = PlayerProfile {
        authority: player,
        ..Default::default()
    };
    Ok((key, program_account(&value, 8 + PlayerProfile::INIT_SPACE)?))
}

fn dispute_pda(game_id: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"dispute", &game_id.to_le_bytes()], &xfchess_game::ID).0
}

struct Table {
    id: u64,
    white: Keypair,
    black: Keypair,
    fee_payer: Pubkey,
    review: Keypair,
}

impl Table {
    fn new(id: u64) -> Self {
        Self {
            id,
            white: Keypair::new(),
            black: Keypair::new(),
            fee_payer: Pubkey::new_unique(),
            review: Keypair::new(),
        }
    }

    fn game(&self, status: GameStatus, result: GameResult, finished_at: i64) -> Game {
        Game {
            game_id: self.id,
            white: self.white.pubkey(),
            black: self.black.pubkey(),
            status,
            last_move_timestamp: finished_at,
            fees_advanced: 0,
            fee_payer: self.fee_payer,
            result,
            board_state: start_board(),
            move_count: 40,
            halfmove_clock: 0,
            turn: 41,
            created_at: finished_at - 600,
            updated_at: finished_at,
            wager_amount: WAGER,
            wager_token: None,
            game_type: GameType::PvP,
            match_type: MatchType::Rated,
            country_fee: 0,
            base_time_seconds: 300,
            increment_seconds: 0,
            bump: game_pda(self.id).1,
            is_delegated: false,
            tournament_id: None,
            nonce: 0,
            draw_offered_by: None,
        }
    }

    fn dispute(&self, challenger: Pubkey, bond: u64, expires_at: i64) -> DisputeRecord {
        DisputeRecord {
            game_id: self.id,
            challenger,
            reason: "engine use".to_string(),
            evidence_hash: [7; 32],
            status: DisputeStatus::Pending,
            resolved_by: None,
            resolution: String::new(),
            created_at: expires_at - xfchess_game::constants::DISPUTE_TTL_SECS,
            expires_at,
            resolved_at: None,
            bond_amount: bond,
            bump: 0,
        }
    }

    /// A finished wager won by white at `finished_at`, with a 24-hour wait, plus any
    /// dispute record already open on it.
    async fn start(
        &self,
        game: Game,
        dispute: Option<DisputeRecord>,
        dispute_lamports: u64,
    ) -> anyhow::Result<agave::ProgramTestContext> {
        let mut accounts = vec![
            (game_pda(self.id).0, program_account(&game, 8 + Game::INIT_SPACE)?),
            profile(self.white.pubkey())?,
            profile(self.black.pubkey())?,
            (escrow_pda(self.id), system_account(WAGER * 2)),
            (treasury(), system_account(1_000_000)),
            (self.fee_payer, system_account(1_000_000)),
            (self.white.pubkey(), system_account(1_000_000_000)),
            (self.black.pubkey(), system_account(1_000_000_000)),
            (self.review.pubkey(), system_account(1_000_000_000)),
            config_fixture(self.review.pubkey(), DAY, 0)?,
        ];
        if let Some(record) = dispute {
            let mut account = program_account(&record, 8 + DisputeRecord::INIT_SPACE)?;
            account.lamports = dispute_lamports;
            accounts.push((dispute_pda(self.id), account));
        }
        Ok(start(accounts).await)
    }

    fn finalize(&self, review: Option<Pubkey>) -> Instruction {
        let accounts = xfchess_game::__client_accounts_end_game::EndGame {
            game: game_pda(self.id).0,
            white_profile: profile_key(self.white.pubkey()),
            black_profile: profile_key(self.black.pubkey()),
            white_authority: self.white.pubkey(),
            black_authority: self.black.pubkey(),
            escrow_pda: escrow_pda(self.id),
            treasury_vault: treasury(),
            fee_payer: self.fee_payer,
            system_program: solana_system_interface::program::ID,
            config: config_pda(),
            review_authority: review,
        }
        .to_account_metas(None);
        Instruction {
            program_id: xfchess_game::ID,
            accounts,
            data: xfchess_game::instruction::FinalizeGame { game_id: self.id }.data(),
        }
    }

    fn hold(&self, signer: Pubkey) -> Instruction {
        Instruction {
            program_id: xfchess_game::ID,
            accounts: xfchess_game::__client_accounts_hold_game::HoldGame {
                game: game_pda(self.id).0,
                dispute_record: dispute_pda(self.id),
                config: config_pda(),
                review_authority: signer,
                system_program: solana_system_interface::program::ID,
            }
            .to_account_metas(None),
            data: xfchess_game::instruction::HoldGame {
                game_id: self.id,
                evidence_hash: [9; 32],
            }
            .data(),
        }
    }

    fn dispute_ix(&self, player: Pubkey) -> Instruction {
        Instruction {
            program_id: xfchess_game::ID,
            accounts: xfchess_game::__client_accounts_dispute_game::DisputeGame {
                game: game_pda(self.id).0,
                dispute_record: dispute_pda(self.id),
                player,
                fee_payer: player,
                system_program: solana_system_interface::program::ID,
                config: config_pda(),
            }
            .to_account_metas(None),
            data: xfchess_game::instruction::DisputeGame {
                game_id: self.id,
                reason: "engine use".to_string(),
                evidence_hash: [1; 32],
            }
            .data(),
        }
    }

    fn resolve(&self, signer: Pubkey, winner: Option<Pubkey>) -> Instruction {
        Instruction {
            program_id: xfchess_game::ID,
            accounts: xfchess_game::__client_accounts_resolve_dispute::ResolveDispute {
                game: game_pda(self.id).0,
                dispute: dispute_pda(self.id),
                escrow_pda: escrow_pda(self.id),
                dispute_authority: signer,
                white_account: self.white.pubkey(),
                black_account: self.black.pubkey(),
                platform_treasury: treasury(),
                system_program: solana_system_interface::program::ID,
                config: config_pda(),
            }
            .to_account_metas(None),
            data: xfchess_game::instruction::ResolveDispute {
                game_id: self.id,
                resolution: "decided".to_string(),
                winner,
            }
            .data(),
        }
    }

    fn claim_stale(&self, caller: Pubkey) -> Instruction {
        Instruction {
            program_id: xfchess_game::ID,
            accounts: xfchess_game::__client_accounts_claim_stale_dispute::ClaimStaleDispute {
                game: game_pda(self.id).0,
                dispute_record: dispute_pda(self.id),
                escrow_pda: escrow_pda(self.id),
                caller,
                white_authority: self.white.pubkey(),
                black_authority: self.black.pubkey(),
                system_program: solana_system_interface::program::ID,
            }
            .to_account_metas(None),
            data: xfchess_game::instruction::ClaimStaleDispute { game_id: self.id }.data(),
        }
    }
}

fn profile_key(player: Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"profile", player.as_ref()], &xfchess_game::ID).0
}

async fn now(ctx: &mut agave::ProgramTestContext) -> anyhow::Result<i64> {
    let clock: Clock = ctx
        .banks_client
        .get_sysvar()
        .await
        .context("clock sysvar")?;
    Ok(clock.unix_timestamp)
}

async fn balance(ctx: &mut agave::ProgramTestContext, key: Pubkey) -> anyhow::Result<u64> {
    ctx.banks_client
        .get_balance(key)
        .await
        .context("balance lookup")
}

async fn dispute_record(
    ctx: &mut agave::ProgramTestContext,
    game_id: u64,
) -> anyhow::Result<DisputeRecord> {
    let account = ctx
        .banks_client
        .get_account(dispute_pda(game_id))
        .await?
        .context("dispute record exists")?;
    DisputeRecord::try_deserialize(&mut &account.data[..]).context("dispute record")
}

fn code(result: Result<(), solana_sdk::transaction::TransactionError>) -> Option<u32> {
    result.err().as_ref().and_then(custom_code)
}

/// The clock of a fresh test bank, read once so fixtures can be placed relative to it.
async fn bank_time() -> anyhow::Result<i64> {
    let mut ctx = start(vec![]).await;
    now(&mut ctx).await
}

// E4: a wager cannot be settled during its wait.
#[tokio::test]
async fn a_wager_cannot_be_settled_during_its_wait() -> anyhow::Result<()> {
    let t = Table::new(9101);
    let finished = bank_time().await? - 60;
    let game = t.game(GameStatus::Finished, GameResult::Winner(t.white.pubkey()), finished);
    let mut ctx = t.start(game, None, 0).await?;
    assert_eq!(
        code(send(&mut ctx, t.finalize(None), &[]).await),
        Some(ec(GameErrorCode::WagerWaitNotOver))
    );
    // Another key signing in the review key's place changes nothing.
    let stranger = Keypair::new();
    assert_eq!(
        code(send(&mut ctx, t.finalize(Some(stranger.pubkey())), &[&stranger]).await),
        Some(ec(GameErrorCode::WagerWaitNotOver))
    );
    Ok(())
}

// E5 and E13: after the wait anyone can settle, so the winner is paid even if our server
// never comes back.
#[tokio::test]
async fn after_the_wait_anyone_pays_the_winner() -> anyhow::Result<()> {
    let t = Table::new(9102);
    let finished = bank_time().await? - DAY - 60;
    let game = t.game(GameStatus::Finished, GameResult::Winner(t.white.pubkey()), finished);
    let mut ctx = t.start(game, None, 0).await?;
    let before = balance(&mut ctx, t.white.pubkey()).await?;
    send(&mut ctx, t.finalize(None), &[])
        .await
        .context("settles after the wait")?;
    assert!(balance(&mut ctx, t.white.pubkey()).await? > before + WAGER);
    Ok(())
}

// A checked game is paid at once with the review key.
#[tokio::test]
async fn the_review_key_pays_a_checked_wager_at_once() -> anyhow::Result<()> {
    let t = Table::new(9103);
    let finished = bank_time().await? - 60;
    let game = t.game(GameStatus::Finished, GameResult::Winner(t.white.pubkey()), finished);
    let mut ctx = t.start(game, None, 0).await?;
    let review_before = balance(&mut ctx, t.review.pubkey()).await?;
    let before = balance(&mut ctx, t.white.pubkey()).await?;
    send(&mut ctx, t.finalize(Some(t.review.pubkey())), &[&t.review])
        .await
        .context("review key settles during the wait")?;
    assert!(balance(&mut ctx, t.white.pubkey()).await? > before + WAGER);
    // Rule 2: the review key gains nothing by signing.
    assert!(balance(&mut ctx, t.review.pubkey()).await? <= review_before);
    Ok(())
}

// Stakes below the threshold never wait.
#[tokio::test]
async fn small_stakes_do_not_wait() -> anyhow::Result<()> {
    let t = Table::new(9104);
    let finished = bank_time().await? - 60;
    let game = t.game(GameStatus::Finished, GameResult::Winner(t.white.pubkey()), finished);
    let mut accounts = vec![
        (game_pda(t.id).0, program_account(&game, 8 + Game::INIT_SPACE)?),
        profile(t.white.pubkey())?,
        profile(t.black.pubkey())?,
        (escrow_pda(t.id), system_account(WAGER * 2)),
        (treasury(), system_account(1_000_000)),
        (t.fee_payer, system_account(1_000_000)),
        (t.white.pubkey(), system_account(1_000_000)),
        (t.black.pubkey(), system_account(1_000_000)),
    ];
    accounts.push(config_fixture(t.review.pubkey(), DAY, WAGER + 1)?);
    let mut ctx = start(accounts).await;
    send(&mut ctx, t.finalize(None), &[])
        .await
        .context("a stake under the threshold settles at once")?;
    Ok(())
}

// E7: only the review key can hold. E6: not after the wait.
#[tokio::test]
async fn a_hold_needs_the_review_key_and_the_wait() -> anyhow::Result<()> {
    let base = bank_time().await?;
    let t = Table::new(9105);
    let game = t.game(GameStatus::Finished, GameResult::Winner(t.white.pubkey()), base - 60);
    let mut ctx = t.start(game, None, 0).await?;
    let stranger = Keypair::new();
    let fund = solana_system_interface::instruction::transfer(
        &ctx.payer.pubkey(),
        &stranger.pubkey(),
        100_000_000,
    );
    send(&mut ctx, fund, &[]).await.context("fund the stranger")?;
    assert_eq!(
        code(send(&mut ctx, t.hold(stranger.pubkey()), &[&stranger]).await),
        Some(ec(GameErrorCode::NotReviewAuthority))
    );
    assert_eq!(
        code(send(&mut ctx, t.hold(t.white.pubkey()), &[&t.white]).await),
        Some(ec(GameErrorCode::NotReviewAuthority))
    );

    let late = Table::new(9106);
    let game = late.game(
        GameStatus::Finished,
        GameResult::Winner(late.white.pubkey()),
        base - DAY - 60,
    );
    let mut ctx = late.start(game, None, 0).await?;
    assert_eq!(
        code(send(&mut ctx, late.hold(late.review.pubkey()), &[&late.review]).await),
        Some(ec(GameErrorCode::WagerWaitOver))
    );
    Ok(())
}

// A held game cannot be settled, even after the wait, until it is decided.
#[tokio::test]
async fn a_held_wager_is_not_paid_until_decided() -> anyhow::Result<()> {
    let t = Table::new(9107);
    let finished = bank_time().await? - 60;
    let game = t.game(GameStatus::Finished, GameResult::Winner(t.white.pubkey()), finished);
    let mut ctx = t.start(game, None, 0).await?;
    let escrow_before = balance(&mut ctx, escrow_pda(t.id)).await?;
    send(&mut ctx, t.hold(t.review.pubkey()), &[&t.review])
        .await
        .context("review key holds during the wait")?;
    let held = fetch_game(&mut ctx, t.id).await?;
    assert_eq!(held.status, GameStatus::Disputed);
    assert_eq!(held.result, GameResult::Winner(t.white.pubkey()));
    assert_eq!(held.updated_at, finished, "the finish time is kept");
    assert_eq!(balance(&mut ctx, escrow_pda(t.id)).await?, escrow_before);
    assert!(code(send(&mut ctx, t.finalize(Some(t.review.pubkey())), &[&t.review]).await).is_some());
    Ok(())
}

// The review key decides a held game for the other player, who is then paid; it can only
// name a player, never itself (E8).
#[tokio::test]
async fn a_decided_hold_pays_the_decision_and_never_the_review_key() -> anyhow::Result<()> {
    let base = bank_time().await?;
    let t = Table::new(9108);
    let game = t.game(GameStatus::Disputed, GameResult::Winner(t.white.pubkey()), base - 60);
    let hold = t.dispute(t.review.pubkey(), 0, base + DAY * 7);
    let mut ctx = t.start(game, Some(hold), 10_000_000).await?;

    assert_eq!(
        code(send(&mut ctx, t.resolve(t.review.pubkey(), Some(t.review.pubkey())), &[&t.review]).await),
        Some(ec(GameErrorCode::InvalidWinner))
    );
    send(&mut ctx, t.resolve(t.review.pubkey(), Some(t.black.pubkey())), &[&t.review])
        .await
        .context("review key decides the hold")?;
    let decided = fetch_game(&mut ctx, t.id).await?;
    assert_eq!(decided.status, GameStatus::Finished);
    assert_eq!(decided.result, GameResult::Winner(t.black.pubkey()));

    let black_before = balance(&mut ctx, t.black.pubkey()).await?;
    let treasury_before = balance(&mut ctx, treasury()).await?;
    send(&mut ctx, t.finalize(Some(t.review.pubkey())), &[&t.review])
        .await
        .context("the decision is paid")?;
    assert!(balance(&mut ctx, t.black.pubkey()).await? > black_before + WAGER);
    assert_eq!(balance(&mut ctx, treasury()).await?, treasury_before);
    Ok(())
}

// E9: a running game cannot be disputed; it ends on the clock. E14: nor can anyone but
// its players dispute it.
#[tokio::test]
async fn a_running_game_cannot_be_disputed() -> anyhow::Result<()> {
    let t = Table::new(9109);
    let game = t.game(GameStatus::Active, GameResult::None, bank_time().await? - 60);
    let mut ctx = t.start(game, None, 0).await?;
    assert_eq!(
        code(send(&mut ctx, t.dispute_ix(t.black.pubkey()), &[&t.black]).await),
        Some(ec(GameErrorCode::GameNotFinishedForDispute))
    );
    assert_eq!(
        code(send(&mut ctx, t.dispute_ix(t.review.pubkey()), &[&t.review]).await),
        Some(ec(GameErrorCode::NotInGame))
    );
    Ok(())
}

// E10: the loser disputes after the game and nobody answers: the original result is paid
// and the bond comes back.
#[tokio::test]
async fn an_undecided_dispute_pays_the_original_result() -> anyhow::Result<()> {
    let base = bank_time().await?;
    let t = Table::new(9110);
    let game = t.game(GameStatus::Finished, GameResult::Winner(t.white.pubkey()), base - 60);
    let mut ctx = t.start(game, None, 0).await?;
    send(&mut ctx, t.dispute_ix(t.black.pubkey()), &[&t.black])
        .await
        .context("the loser disputes during the wait")?;
    // E14: one dispute per game, each with a bond.
    assert!(send(&mut ctx, t.dispute_ix(t.black.pubkey()), &[&t.black]).await.is_err());
    assert_eq!(dispute_record(&mut ctx, t.id).await?.bond_amount, BOND);
    // Not before the dispute time is over.
    assert_eq!(
        code(send(&mut ctx, t.claim_stale(ctx.payer.pubkey()), &[]).await),
        Some(ec(GameErrorCode::TimeoutNotExpired))
    );

    // Long after: the record has expired and nobody decided.
    let t2 = Table::new(9111);
    let game = t2.game(GameStatus::Disputed, GameResult::Winner(t2.white.pubkey()), base - DAY * 9);
    let record = t2.dispute(t2.black.pubkey(), BOND, base - DAY);
    let mut ctx = t2.start(game, Some(record), 10_000_000 + BOND).await?;
    let black_before = balance(&mut ctx, t2.black.pubkey()).await?;
    send(&mut ctx, t2.claim_stale(ctx.payer.pubkey()), &[])
        .await
        .context("anyone ends an undecided dispute")?;
    let game = fetch_game(&mut ctx, t2.id).await?;
    assert_eq!(game.status, GameStatus::Finished);
    assert_eq!(game.result, GameResult::Winner(t2.white.pubkey()));
    assert_eq!(dispute_record(&mut ctx, t2.id).await?.status, DisputeStatus::Dismissed);
    assert_eq!(balance(&mut ctx, t2.black.pubkey()).await?, black_before + BOND);

    let white_before = balance(&mut ctx, t2.white.pubkey()).await?;
    send(&mut ctx, t2.finalize(None), &[])
        .await
        .context("the original result is paid")?;
    assert!(balance(&mut ctx, t2.white.pubkey()).await? > white_before + WAGER);
    Ok(())
}

// A dispute the decision rejects costs the bond, which goes to the other player, never us.
#[tokio::test]
async fn a_rejected_dispute_bond_goes_to_the_other_player() -> anyhow::Result<()> {
    let base = bank_time().await?;
    let t = Table::new(9112);
    let game = t.game(GameStatus::Disputed, GameResult::Winner(t.white.pubkey()), base - 60);
    let record = t.dispute(t.black.pubkey(), BOND, base + DAY * 7);
    let mut ctx = t.start(game, Some(record), 10_000_000 + BOND).await?;
    let white_before = balance(&mut ctx, t.white.pubkey()).await?;
    let treasury_before = balance(&mut ctx, treasury()).await?;
    send(&mut ctx, t.resolve(t.review.pubkey(), Some(t.white.pubkey())), &[&t.review])
        .await
        .context("the result stands")?;
    assert_eq!(balance(&mut ctx, t.white.pubkey()).await?, white_before + BOND);
    assert_eq!(balance(&mut ctx, treasury()).await?, treasury_before);
    Ok(())
}

// A dispute from before the wait is decided only by the dispute key: its fee goes to the
// treasury, and the review key never moves money to us.
#[tokio::test]
async fn the_review_key_cannot_decide_an_old_dispute() -> anyhow::Result<()> {
    let base = bank_time().await?;
    let t = Table::new(9113);
    let game = t.game(GameStatus::Disputed, GameResult::None, base - 60);
    let record = t.dispute(t.black.pubkey(), BOND, base + DAY * 7);
    let mut ctx = t.start(game, Some(record), 10_000_000 + BOND).await?;
    assert_eq!(
        code(send(&mut ctx, t.resolve(t.review.pubkey(), Some(t.white.pubkey())), &[&t.review]).await),
        Some(ec(GameErrorCode::UnauthorizedDisputeResolution))
    );
    Ok(())
}

// Rule 1: the wait can never be set so long that money is stuck.
#[test]
fn the_wait_is_bounded() {
    assert!(xfchess_game::constants::MAX_WAGER_SETTLE_WAIT_SECS <= 7 * DAY);
    assert_eq!(xfchess_game::constants::DEFAULT_WAGER_SETTLE_WAIT_SECS, DAY);
}
