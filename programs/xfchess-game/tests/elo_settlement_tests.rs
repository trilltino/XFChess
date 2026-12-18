#[path = "common/agave.rs"]
pub mod agave;
use anyhow::Context as _;
pub mod common;

use crate::agave::ProgramTestBanksClientExt;
use anchor_lang::{InstructionData, Space, ToAccountMetas};
use common::*;
use solana_sdk::{instruction::Instruction, pubkey::Pubkey, signature::Keypair, signer::Signer};
use xfchess_game::constants::MIN_RATED_WAGER_LAMPORTS;
use xfchess_game::elo::k_factor::{SCORE_DRAW, SCORE_WIN};
use xfchess_game::elo::{calculate_elo_update, Side};
use xfchess_game::state::{Game, GameResult, GameStatus, GameType, MatchType, PlayerProfile};

fn treasury_vault_pda() -> Pubkey {
    Pubkey::find_program_address(&[b"treasury_vault"], &xfchess_game::ID).0
}

fn rated_profile_account(
    authority: Pubkey,
    elo_rating: u32,
) -> anyhow::Result<(Pubkey, solana_sdk::account::Account)> {
    Ok({
        let pda = profile_pda(&authority).0;
        let profile = PlayerProfile {
            authority,
            elo_rating,
            ..Default::default()
        };
        (
            pda,
            program_account(&profile, 8 + PlayerProfile::INIT_SPACE)?,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn settlement_game_account(
    game_id: u64,
    white: Pubkey,
    black: Pubkey,
    fee_payer: Pubkey,
    result: GameResult,
    match_type: MatchType,
    wager_amount: u64,
) -> anyhow::Result<(Pubkey, solana_sdk::account::Account)> {
    Ok({
        let (pda, bump) = game_pda(game_id);
        let game = Game {
            game_id,
            white,
            black,
            status: GameStatus::Finished,
            last_move_timestamp: 0,
            fees_advanced: 0,
            fee_payer,
            result,
            board_state: start_board(),
            move_count: 10,
            halfmove_clock: 0,
            turn: 11,
            created_at: 0,
            updated_at: 0,
            wager_amount,
            wager_token: None,
            game_type: GameType::PvP,
            match_type,
            country_fee: 0,
            // Use 1800s to select Classical Elo; other controls update different rating fields.
            base_time_seconds: 1800,
            increment_seconds: 0,
            bump,
            is_delegated: false,
            tournament_id: None,
            nonce: 0,
            draw_offered_by: None,
        };
        (pda, program_account(&game, 8 + Game::INIT_SPACE)?)
    })
}

async fn send_as_distinct_tx(
    ctx: &mut crate::agave::ProgramTestContext,
    ix: Instruction,
    extra: &[&Keypair],
) -> anyhow::Result<Result<(), solana_sdk::transaction::TransactionError>> {
    Ok({
        let blockhash = ctx
            .banks_client
            .get_new_latest_blockhash(&ctx.last_blockhash)
            .await
            .context("failed to get a fresh blockhash")?;
        ctx.last_blockhash = blockhash;
        send(ctx, ix, extra).await
    })
}

fn escrow_pda(game_id: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"escrow", &game_id.to_le_bytes()], &xfchess_game::ID).0
}

fn finalize_game_ix(game_id: u64, white: Pubkey, black: Pubkey, fee_payer: Pubkey) -> Instruction {
    let accounts = xfchess_game::__client_accounts_end_game::EndGame {
        game: game_pda(game_id).0,
        white_profile: profile_pda(&white).0,
        black_profile: profile_pda(&black).0,
        white_authority: white,
        black_authority: black,
        escrow_pda: escrow_pda(game_id),
        treasury_vault: treasury_vault_pda(),
        fee_payer,
        system_program: solana_system_interface::program::ID,
        config: config_pda(),
        review_authority: None,
    }
    .to_account_metas(None);
    let data = xfchess_game::instruction::FinalizeGame { game_id }.data();
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data,
    }
}

#[allow(clippy::too_many_arguments)]
async fn start_with_profiles(
    game_id: u64,
    white: Pubkey,
    black: Pubkey,
    fee_payer: Pubkey,
    white_elo: u32,
    black_elo: u32,
    result: GameResult,
    match_type: MatchType,
    wager: u64,
) -> anyhow::Result<crate::agave::ProgramTestContext> {
    Ok({
        let (game_pda_key, game_account_data) =
            settlement_game_account(game_id, white, black, fee_payer, result, match_type, wager)?;
        let (white_profile_pda, white_profile_data) = rated_profile_account(white, white_elo)?;
        let (black_profile_pda, black_profile_data) = rated_profile_account(black, black_elo)?;

        start(vec![
            (game_pda_key, game_account_data),
            (white_profile_pda, white_profile_data),
            (black_profile_pda, black_profile_data),
            (escrow_pda(game_id), system_account(wager * 2)),
            (treasury_vault_pda(), system_account(1_000_000)),
            (fee_payer, system_account(1_000_000)),
            (white, system_account(1_000_000)),
            (black, system_account(1_000_000)),
        ])
        .await
    })
}

/// A player with no rated games yet: provisional K, no repeat-opponent discount.
fn new_side(rating: u32) -> Side {
    Side {
        rating,
        games: 0,
        weight_pct: 100,
    }
}

#[tokio::test]
async fn finalize_game_applies_the_provisional_k_update_to_winner_and_loser() -> anyhow::Result<()>
{
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let fee_payer = Keypair::new();
    let game_id = 9101u64;
    let white_elo = 120_000;
    let black_elo = 120_000;

    let mut ctx = start_with_profiles(
        game_id,
        white,
        black,
        fee_payer.pubkey(),
        white_elo,
        black_elo,
        GameResult::Winner(white),
        MatchType::Rated,
        MIN_RATED_WAGER_LAMPORTS,
    )
    .await?;

    let ix = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    send(&mut ctx, ix, &[])
        .await
        .context("finalize_game should settle a Finished Rated game")?;

    let (expected_white, expected_black) =
        calculate_elo_update(new_side(white_elo), new_side(black_elo), SCORE_WIN);

    let white_profile = fetch_profile(&mut ctx, &white).await?;
    let black_profile = fetch_profile(&mut ctx, &black).await?;

    assert!(
        white_profile.elo_rating == expected_white,
        "winner's rating must match calculate_elo_update's own output: got {}, expected {}",
        white_profile.elo_rating,
        expected_white
    );
    assert!(
        black_profile.elo_rating == expected_black,
        "loser's rating must match calculate_elo_update's own output: got {}, expected {}",
        black_profile.elo_rating,
        expected_black
    );
    assert!(
        white_profile.elo_rating > white_elo,
        "winner's rating must have gone up"
    );
    assert!(
        black_profile.elo_rating < black_elo,
        "loser's rating must have gone down"
    );

    assert_eq!(white_profile.wins, 1);
    assert_eq!(white_profile.losses, 0);
    assert_eq!(black_profile.wins, 0);
    assert_eq!(black_profile.losses, 1);
    assert_eq!(white_profile.win_streak, 1);
    assert_eq!(white_profile.best_streak, 1);
    assert_eq!(black_profile.win_streak, 0);
    assert_eq!(white_profile.games_played, 1);
    assert_eq!(black_profile.games_played, 1);
    assert_eq!(white_profile.ranked_games, 1);
    assert_eq!(black_profile.ranked_games, 1);
    assert!(white_profile.last_played > 0);
    assert!(black_profile.last_played > 0);
    Ok(())
}

#[tokio::test]
async fn finalize_game_applies_elo_update_for_a_draw() -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let fee_payer = Keypair::new();
    let game_id = 9102u64;
    // Unequal ratings so a draw's rating shift is actually observable
    // (higher-rated white should lose a little, lower-rated black gain).
    let white_elo = 140_000;
    let black_elo = 120_000;

    let mut ctx = start_with_profiles(
        game_id,
        white,
        black,
        fee_payer.pubkey(),
        white_elo,
        black_elo,
        GameResult::Draw,
        MatchType::Rated,
        MIN_RATED_WAGER_LAMPORTS,
    )
    .await?;

    let ix = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    send(&mut ctx, ix, &[])
        .await
        .context("finalize_game should settle a Finished Rated draw")?;

    let (expected_white, expected_black) =
        calculate_elo_update(new_side(white_elo), new_side(black_elo), SCORE_DRAW);

    let white_profile = fetch_profile(&mut ctx, &white).await?;
    let black_profile = fetch_profile(&mut ctx, &black).await?;

    assert!(white_profile.elo_rating == expected_white);
    assert!(black_profile.elo_rating == expected_black);
    assert!(
        white_profile.elo_rating < white_elo,
        "favorite drawing a lower-rated opponent must lose rating"
    );
    assert!(
        black_profile.elo_rating > black_elo,
        "underdog drawing a higher-rated opponent must gain rating"
    );

    assert_eq!(white_profile.draws, 1);
    assert_eq!(black_profile.draws, 1);
    assert_eq!(white_profile.wins, 0);
    assert_eq!(white_profile.losses, 0);
    assert_eq!(white_profile.win_streak, 0);
    assert_eq!(black_profile.win_streak, 0);
    Ok(())
}

#[tokio::test]
async fn finalize_game_does_not_change_elo_for_a_free_match() -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let fee_payer = Keypair::new();
    let game_id = 9103u64;
    let white_elo = 120_000;
    let black_elo = 120_000;

    let mut ctx = start_with_profiles(
        game_id,
        white,
        black,
        fee_payer.pubkey(),
        white_elo,
        black_elo,
        GameResult::Winner(white),
        MatchType::Free,
        MIN_RATED_WAGER_LAMPORTS,
    )
    .await?;

    let ix = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    send(&mut ctx, ix, &[])
        .await
        .context("finalize_game should settle a Finished Free game")?;

    let white_profile = fetch_profile(&mut ctx, &white).await?;
    let black_profile = fetch_profile(&mut ctx, &black).await?;

    assert_eq!(
        white_profile.elo_rating, white_elo,
        "a Free game must never move ELO"
    );
    assert_eq!(
        black_profile.elo_rating, black_elo,
        "a Free game must never move ELO"
    );
    assert_eq!(white_profile.ranked_games, 0, "Free games aren't ranked");
    assert_eq!(black_profile.ranked_games, 0, "Free games aren't ranked");

    // Win/loss/games_played bookkeeping still applies to Free games â€” only
    // the rating and ranked-games counter are gated.
    assert_eq!(white_profile.wins, 1);
    assert_eq!(black_profile.losses, 1);
    assert_eq!(white_profile.games_played, 1);
    assert_eq!(black_profile.games_played, 1);
    Ok(())
}

#[tokio::test]
async fn finalize_game_cannot_be_replayed_to_double_apply_elo() -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let fee_payer = Keypair::new();
    let game_id = 9104u64;
    let white_elo = 120_000;
    let black_elo = 120_000;

    let mut ctx = start_with_profiles(
        game_id,
        white,
        black,
        fee_payer.pubkey(),
        white_elo,
        black_elo,
        GameResult::Winner(white),
        MatchType::Rated,
        MIN_RATED_WAGER_LAMPORTS,
    )
    .await?;

    let ix = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    send(&mut ctx, ix, &[])
        .await
        .context("first finalize must succeed")?;

    let after_first = fetch_profile(&mut ctx, &white).await?;
    assert!(after_first.elo_rating > white_elo);

    // The Game account is closed now â€” replaying the exact same instruction
    // must fail (account no longer exists to load), not re-run settlement.
    let replay = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    let err = send_as_distinct_tx(&mut ctx, replay, &[])
        .await?
        .err()
        .context("a second finalize_game for the same game_id must fail")?;
    let _ = err; // exact error shape (AccountNotInitialized) isn't the point; failure is.

    let after_replay = fetch_profile(&mut ctx, &white).await?;
    assert_eq!(
        after_replay.elo_rating, after_first.elo_rating,
        "a rejected replay must not mutate elo_rating a second time"
    );
    Ok(())
}

#[tokio::test]
async fn finalize_game_counts_rated_games_and_remembers_the_opponent() -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let fee_payer = Keypair::new();
    let game_id = 9105u64;

    let mut ctx = start_with_profiles(
        game_id,
        white,
        black,
        fee_payer.pubkey(),
        120_000,
        120_000,
        GameResult::Winner(white),
        MatchType::Rated,
        MIN_RATED_WAGER_LAMPORTS,
    )
    .await?;
    let ix = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    send(&mut ctx, ix, &[])
        .await
        .context("finalize_game should settle a Finished Rated game")?;

    let white_profile = fetch_profile(&mut ctx, &white).await?;
    let black_profile = fetch_profile(&mut ctx, &black).await?;
    // Base time 1800 s is the classical bucket.
    assert_eq!(white_profile.games_classical, 1);
    assert_eq!(black_profile.games_classical, 1);
    assert_eq!(white_profile.games_blitz, 0);
    assert_eq!(white_profile.last_rated_opponent, black.to_bytes()[..8]);
    assert_eq!(black_profile.last_rated_opponent, white.to_bytes()[..8]);
    assert_eq!(white_profile.repeat_streak, 0);
    Ok(())
}

#[tokio::test]
async fn finalize_game_below_the_minimum_wager_settles_but_does_not_move_ratings(
) -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let fee_payer = Keypair::new();
    let game_id = 9106u64;
    let rating = 120_000;

    let mut ctx = start_with_profiles(
        game_id,
        white,
        black,
        fee_payer.pubkey(),
        rating,
        rating,
        GameResult::Winner(white),
        MatchType::Rated,
        MIN_RATED_WAGER_LAMPORTS - 1,
    )
    .await?;
    let ix = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    send(&mut ctx, ix, &[])
        .await
        .context("finalize_game should still settle an under-minimum rated game")?;

    let white_profile = fetch_profile(&mut ctx, &white).await?;
    let black_profile = fetch_profile(&mut ctx, &black).await?;
    assert_eq!(
        white_profile.elo_rating, rating,
        "no rating change below the minimum"
    );
    assert_eq!(black_profile.elo_rating, rating);
    assert_eq!(white_profile.games_classical, 0);
    assert_eq!(white_profile.last_rated_opponent, [0u8; 8]);
    // The record still counts.
    assert_eq!(white_profile.wins, 1);
    assert_eq!(black_profile.losses, 1);
    assert_eq!(white_profile.games_played, 1);
    Ok(())
}
