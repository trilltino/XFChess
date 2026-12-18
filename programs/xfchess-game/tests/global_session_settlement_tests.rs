#[path = "common/agave.rs"]
pub mod agave;
use anyhow::Context as _;
pub mod common;

use anchor_lang::{InstructionData, Space, ToAccountMetas};
use common::*;
use solana_sdk::{instruction::Instruction, pubkey::Pubkey, signature::Keypair, signer::Signer};
use xfchess_game::errors::GameErrorCode;
use xfchess_game::state::{Game, GameResult, GameStatus, GameType, MatchType, PlayerProfile};

fn treasury_vault_pda() -> Pubkey {
    Pubkey::find_program_address(&[b"treasury_vault"], &xfchess_game::ID).0
}

fn profile_pda(player: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"profile", player.as_ref()], &xfchess_game::ID).0
}

fn profile_account(authority: Pubkey) -> anyhow::Result<(Pubkey, solana_sdk::account::Account)> {
    Ok({
        let pda = profile_pda(&authority);
        let profile = PlayerProfile {
            authority,
            ..Default::default()
        };
        (
            pda,
            program_account(&profile, 8 + PlayerProfile::INIT_SPACE)?,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn finished_game_account(
    game_id: u64,
    white: Pubkey,
    black: Pubkey,
    fee_payer: Pubkey,
    wager_amount: u64,
    country_fee: u64,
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
            result: GameResult::Winner(white),
            board_state: start_board(),
            move_count: 10,
            halfmove_clock: 0,
            turn: 11,
            created_at: 0,
            updated_at: 0,
            wager_amount,
            wager_token: None,
            game_type: GameType::PvP,
            match_type: MatchType::Rated,
            country_fee,
            base_time_seconds: 300,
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

#[allow(clippy::too_many_arguments)]
fn cancelled_game_account(
    game_id: u64,
    white: Pubkey,
    black: Pubkey,
    fee_payer: Pubkey,
    wager_amount: u64,
) -> anyhow::Result<(Pubkey, solana_sdk::account::Account)> {
    Ok({
        let (pda, bump) = game_pda(game_id);
        let game = Game {
            game_id,
            white,
            black,
            status: GameStatus::Cancelled,
            last_move_timestamp: 0,
            fees_advanced: 0,
            fee_payer,
            result: GameResult::None,
            board_state: start_board(),
            move_count: 0,
            halfmove_clock: 0,
            turn: 1,
            created_at: 0,
            updated_at: 0,
            wager_amount,
            wager_token: None,
            game_type: GameType::PvP,
            match_type: MatchType::Free,
            country_fee: 0,
            base_time_seconds: 300,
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

fn finalize_game_ix(game_id: u64, white: Pubkey, black: Pubkey, fee_payer: Pubkey) -> Instruction {
    let accounts = xfchess_game::__client_accounts_end_game::EndGame {
        game: game_pda(game_id).0,
        white_profile: profile_pda(&white),
        black_profile: profile_pda(&black),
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

fn escrow_pda(game_id: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"escrow", &game_id.to_le_bytes()], &xfchess_game::ID).0
}

#[tokio::test]
async fn finalize_game_pays_the_nonzero_country_fee_to_treasury() -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let fee_payer = Keypair::new();
    let game_id = 4045u64; // 0.00045 SOL below â€” the exact figure the popup-fee bug surfaced as
    let wager_amount = 10_000_000u64; // 0.01 SOL
    let country_fee = 450_000u64; // 0.00045 SOL â€” the platform fee this test guards

    let (game_pda_key, game_account_data) = finished_game_account(
        game_id,
        white,
        black,
        fee_payer.pubkey(),
        wager_amount,
        country_fee,
    )?;
    let (white_profile_pda, white_profile_data) = profile_account(white)?;
    let (black_profile_pda, black_profile_data) = profile_account(black)?;

    let mut ctx = start(vec![
        (game_pda_key, game_account_data),
        (white_profile_pda, white_profile_data),
        (black_profile_pda, black_profile_data),
        (escrow_pda(game_id), system_account(wager_amount * 2)),
        (treasury_vault_pda(), system_account(1_000_000)),
        (fee_payer.pubkey(), system_account(1_000_000)),
        (white, system_account(1_000_000)),
        (black, system_account(1_000_000)),
    ])
    .await;

    let treasury_before = ctx
        .banks_client
        .get_balance(treasury_vault_pda())
        .await
        .context("required operation value")?;

    let ix = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    send(&mut ctx, ix, &[])
        .await
        .context("finalize_game should settle a Finished game with a nonzero country_fee")?;

    let treasury_after = ctx
        .banks_client
        .get_balance(treasury_vault_pda())
        .await
        .context("required operation value")?;

    // Set fees_advanced to zero to isolate the country_fee inflow.
    assert_eq!(
        treasury_after - treasury_before,
        country_fee,
        "treasury_vault must receive exactly the game's country_fee at settlement"
    );

    // Game account closes to fee_payer on finalize â€” confirms settlement
    // actually ran to completion rather than erroring out before reaching it.
    let closed = ctx
        .banks_client
        .get_account(game_pda_key)
        .await
        .context("required operation value")?;
    assert!(
        closed.is_none(),
        "Game account should be closed after finalize_game"
    );
    Ok(())
}

#[tokio::test]
async fn finalize_game_refunds_cancelled_zero_move_game_to_both_players() -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let fee_payer = Keypair::new();
    let game_id = 4046u64;
    let wager_amount = 2_000_000u64;

    let (game_pda_key, game_account_data) =
        cancelled_game_account(game_id, white, black, fee_payer.pubkey(), wager_amount)?;
    let (white_profile_pda, white_profile_data) = profile_account(white)?;
    let (black_profile_pda, black_profile_data) = profile_account(black)?;
    let white_start = 10_000_000u64;
    let black_start = 11_000_000u64;
    let treasury_start = 1_000_000u64;

    let mut ctx = start(vec![
        (game_pda_key, game_account_data),
        (white_profile_pda, white_profile_data),
        (black_profile_pda, black_profile_data),
        (white, system_account(white_start)),
        (black, system_account(black_start)),
        (fee_payer.pubkey(), system_account(1_000_000)),
        (escrow_pda(game_id), system_account(wager_amount * 2)),
        (treasury_vault_pda(), system_account(treasury_start)),
    ])
    .await;

    let ix = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    send(&mut ctx, ix, &[])
        .await
        .context("finalize_game should refund a Cancelled zero-move game")?;

    assert_eq!(
        ctx.banks_client
            .get_balance(white)
            .await
            .context("required operation value")?,
        white_start + wager_amount
    );
    assert_eq!(
        ctx.banks_client
            .get_balance(black)
            .await
            .context("required operation value")?,
        black_start + wager_amount
    );
    assert_eq!(
        ctx.banks_client
            .get_balance(treasury_vault_pda())
            .await
            .context("required operation value")?,
        treasury_start,
        "cancelled refunds must not pay treasury"
    );
    assert!(
        ctx.banks_client
            .get_account(game_pda_key)
            .await
            .context("required operation value")?
            .is_none(),
        "Game account should be closed after cancelled finalize"
    );
    Ok(())
}

#[tokio::test]
async fn finalize_game_rejects_mismatched_fee_payer() -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let real_fee_payer = Keypair::new();
    let wrong_fee_payer = Keypair::new(); // funded, but NOT game.fee_payer
    let game_id = 4046u64;
    let wager_amount = 10_000_000u64;
    let country_fee = 450_000u64;

    let (game_pda_key, game_account_data) = finished_game_account(
        game_id,
        white,
        black,
        real_fee_payer.pubkey(), // game.fee_payer records the REAL payer
        wager_amount,
        country_fee,
    )?;
    let (white_profile_pda, white_profile_data) = profile_account(white)?;
    let (black_profile_pda, black_profile_data) = profile_account(black)?;

    let mut ctx = start(vec![
        (game_pda_key, game_account_data),
        (white_profile_pda, white_profile_data),
        (black_profile_pda, black_profile_data),
        (escrow_pda(game_id), system_account(wager_amount * 2)),
        (treasury_vault_pda(), system_account(1_000_000)),
        (real_fee_payer.pubkey(), system_account(1_000_000)),
        (wrong_fee_payer.pubkey(), system_account(1_000_000)),
        (white, system_account(1_000_000)),
        (black, system_account(1_000_000)),
    ])
    .await;

    // Substitute the wrong (but validly funded) SystemAccount for `fee_payer`.
    let ix = finalize_game_ix(game_id, white, black, wrong_fee_payer.pubkey());
    let err = send(&mut ctx, ix, &[])
        .await
        .err()
        .context("finalize_game must reject a fee_payer that doesn't match game.fee_payer")?;

    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::FeePayerMismatch)),
        "expected FeePayerMismatch, got {err:?}"
    );

    // The rejected transaction must not have mutated or closed the game.
    let game = fetch_game(&mut ctx, game_id).await?;
    assert_eq!(game.status, GameStatus::Finished);
    Ok(())
}

#[tokio::test]
async fn finalize_game_refunds_exact_rent_and_tx_fee_to_correct_fee_payer() -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let black = Pubkey::new_unique();
    let fee_payer = Keypair::new();
    let game_id = 4047u64;
    let wager_amount = 10_000_000u64; // pot = 20_000_000
    let country_fee = 450_000u64;
    let fee_payer_starting_balance = 1_000_000u64;

    let (game_pda_key, game_account_data) = finished_game_account(
        game_id,
        white,
        black,
        fee_payer.pubkey(),
        wager_amount,
        country_fee,
    )?;
    // Closing the fixture Game refunds its full 1_000_000_000-lamport balance as rent.
    let game_account_rent = game_account_data.lamports;

    let (white_profile_pda, white_profile_data) = profile_account(white)?;
    let (black_profile_pda, black_profile_data) = profile_account(black)?;

    let mut ctx = start(vec![
        (game_pda_key, game_account_data),
        (white_profile_pda, white_profile_data),
        (black_profile_pda, black_profile_data),
        (escrow_pda(game_id), system_account(wager_amount * 2)),
        (treasury_vault_pda(), system_account(1_000_000)),
        (
            fee_payer.pubkey(),
            system_account(fee_payer_starting_balance),
        ),
        (white, system_account(1_000_000)),
        (black, system_account(1_000_000)),
    ])
    .await;

    let ix = finalize_game_ix(game_id, white, black, fee_payer.pubkey());
    send(&mut ctx, ix, &[])
        .await
        .context("finalize_game should settle with the correct fee_payer")?;

    let fee_payer_after = ctx
        .banks_client
        .get_balance(fee_payer.pubkey())
        .await
        .context("required operation value")?;

    // escrow tx-fee reimbursement is min(10_000, pot) â€” the pot here (2 * 10M)
    // comfortably exceeds 10_000, so the reimbursement is the flat 10_000.
    let expected_tx_fee_reimbursement = 10_000u64;
    let expected_delta = game_account_rent + expected_tx_fee_reimbursement;

    assert_eq!(
        fee_payer_after,
        fee_payer_starting_balance + expected_delta,
        "fee_payer must receive exactly the closed Game account's rent plus the escrow tx-fee reimbursement"
    );
    Ok(())
}

fn finalize_game_ix_with_spoofed_black_authority(
    game_id: u64,
    white: Pubkey,
    real_black: Pubkey,
    spoofed_black_authority: Pubkey,
    fee_payer: Pubkey,
) -> Instruction {
    let accounts = xfchess_game::__client_accounts_end_game::EndGame {
        game: game_pda(game_id).0,
        white_profile: profile_pda(&white),
        // Use the correct profile PDA to isolate black_authority validation from seed validation.
        black_profile: profile_pda(&real_black),
        white_authority: white,
        black_authority: spoofed_black_authority, // simulates a spoofed opponent_pubkey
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

#[tokio::test]
async fn finalize_game_rejects_spoofed_black_authority() -> anyhow::Result<()> {
    let white = Pubkey::new_unique();
    let real_black = Pubkey::new_unique();
    let spoofed_black_authority = Pubkey::new_unique(); // NOT game.black
    let fee_payer = Keypair::new();
    let game_id = 4048u64;
    let wager_amount = 10_000_000u64;
    let country_fee = 450_000u64;

    let (game_pda_key, game_account_data) = finished_game_account(
        game_id,
        white,
        real_black,
        fee_payer.pubkey(),
        wager_amount,
        country_fee,
    )?;
    let (white_profile_pda, white_profile_data) = profile_account(white)?;
    let (black_profile_pda, black_profile_data) = profile_account(real_black)?;

    let mut ctx = start(vec![
        (game_pda_key, game_account_data),
        (white_profile_pda, white_profile_data),
        (black_profile_pda, black_profile_data),
        (escrow_pda(game_id), system_account(wager_amount * 2)),
        (treasury_vault_pda(), system_account(1_000_000)),
        (fee_payer.pubkey(), system_account(1_000_000)),
        (white, system_account(1_000_000)),
        (real_black, system_account(1_000_000)),
        (spoofed_black_authority, system_account(1_000_000)),
    ])
    .await;

    let escrow_before = ctx
        .banks_client
        .get_balance(escrow_pda(game_id))
        .await
        .context("required operation value")?;
    let spoofed_balance_before = ctx
        .banks_client
        .get_balance(spoofed_black_authority)
        .await
        .context("required operation value")?;

    let ix = finalize_game_ix_with_spoofed_black_authority(
        game_id,
        white,
        real_black,
        spoofed_black_authority,
        fee_payer.pubkey(),
    );
    let err = send(&mut ctx, ix, &[])
        .await
        .err()
        .context("finalize_game must reject a black_authority that doesn't match game.black")?;

    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::UnauthorizedAccess)),
        "expected UnauthorizedAccess, got {err:?}"
    );

    // No funds moved anywhere, and the game was not closed.
    let escrow_after = ctx
        .banks_client
        .get_balance(escrow_pda(game_id))
        .await
        .context("required operation value")?;
    let spoofed_balance_after = ctx
        .banks_client
        .get_balance(spoofed_black_authority)
        .await
        .context("required operation value")?;
    assert_eq!(escrow_before, escrow_after, "escrow must be untouched");
    assert_eq!(
        spoofed_balance_before, spoofed_balance_after,
        "the spoofed account must receive nothing"
    );
    let game = fetch_game(&mut ctx, game_id).await?;
    assert_eq!(
        game.status,
        GameStatus::Finished,
        "a rejected finalize must not close or mutate the game"
    );
    Ok(())
}

/// Every lamport that leaves the escrow lands somewhere accountable, and
/// lamports donated to the escrow beyond the pot are never paid out.
#[tokio::test]
async fn finalize_game_conserves_lamports_and_never_pays_out_escrow_donations() -> anyhow::Result<()>
{
    use anchor_lang::{AccountDeserialize, AccountSerialize};
    for (draw, country_fee) in [(false, 450_000u64), (true, 450_001u64)] {
        let white = Pubkey::new_unique();
        let black = Pubkey::new_unique();
        let fee_payer = Keypair::new();
        let (game_id, wager) = (4046u64, 10_000_000u64);
        let donation = 890_880u64; // rent-exempt minimum: see the S5 test below for smaller donations

        let (game_key, mut game_acc) = finished_game_account(
            game_id,
            white,
            black,
            fee_payer.pubkey(),
            wager,
            country_fee,
        )?;
        if draw {
            let mut game = Game::try_deserialize(&mut game_acc.data.as_slice())?;
            game.result = GameResult::Draw;
            let mut data = Vec::new();
            game.try_serialize(&mut data)?;
            data.resize(game_acc.data.len(), 0);
            game_acc.data = data;
        }
        let (wp, wp_acc) = profile_account(white)?;
        let (bp, bp_acc) = profile_account(black)?;
        let escrow = escrow_pda(game_id);
        let treasury = treasury_vault_pda();
        let mut ctx = start(vec![
            (game_key, game_acc),
            (wp, wp_acc),
            (bp, bp_acc),
            (escrow, system_account(wager * 2 + donation)),
            (treasury, system_account(1_000_000)),
            (fee_payer.pubkey(), system_account(1_000_000)),
            (white, system_account(1_000_000)),
            (black, system_account(1_000_000)),
        ])
        .await;
        let tracked = [
            game_key,
            wp,
            bp,
            escrow,
            treasury,
            fee_payer.pubkey(),
            white,
            black,
        ];
        let mut before = Vec::new();
        for key in tracked {
            before.push(ctx.banks_client.get_balance(key).await?);
        }

        send(
            &mut ctx,
            finalize_game_ix(game_id, white, black, fee_payer.pubkey()),
            &[],
        )
        .await
        .context("finalize")?;

        let mut after = Vec::new();
        for key in tracked {
            after.push(ctx.banks_client.get_balance(key).await?);
        }
        assert_eq!(
            before.iter().sum::<u64>(),
            after.iter().sum::<u64>(),
            "draw={draw}: lamports must be conserved across finalize"
        );
        assert_eq!(after[3], donation, "draw={draw}: only the donation stays");
        assert!(ctx.banks_client.get_account(game_key).await?.is_none());
        let (white_gain, black_gain) = (after[6] - before[6], after[7] - before[7]);
        if draw {
            assert!(white_gain.abs_diff(black_gain) <= 1, "draw split is even");
        } else {
            assert!(white_gain > black_gain, "winner takes the pot");
        }

        // A second finalize has no Game left to settle.
        ctx.last_blockhash = ctx.banks_client.get_latest_blockhash().await?;
        let again = send(
            &mut ctx,
            finalize_game_ix(game_id, white, black, fee_payer.pubkey()),
            &[],
        )
        .await;
        assert!(again.is_err(), "draw={draw}: replay must fail");
        assert_eq!(ctx.banks_client.get_balance(escrow).await?, donation);
    }
    Ok(())
}

/// S5: anyone can send lamports to a game's escrow PDA. A payout that leaves a
/// sub-rent balance behind is rejected by the runtime, so settlement sweeps
/// that dust to the treasury. Balances at or above the rent minimum stay put.
#[tokio::test]
async fn settlement_sweeps_sub_rent_escrow_donations_to_the_treasury() -> anyhow::Result<()> {
    for cancelled in [false, true] {
        for donation in [1u64, 890_879] {
            let white = Pubkey::new_unique();
            let black = Pubkey::new_unique();
            let fee_payer = Keypair::new();
            let (game_id, wager) = (4047u64, 10_000_000u64);
            let (game_key, game_acc) = if cancelled {
                cancelled_game_account(game_id, white, black, fee_payer.pubkey(), wager)?
            } else {
                finished_game_account(game_id, white, black, fee_payer.pubkey(), wager, 450_000)?
            };
            let (wp, wp_acc) = profile_account(white)?;
            let (bp, bp_acc) = profile_account(black)?;
            let escrow = escrow_pda(game_id);
            let treasury = treasury_vault_pda();
            let mut ctx = start(vec![
                (game_key, game_acc),
                (wp, wp_acc),
                (bp, bp_acc),
                (escrow, system_account(wager * 2 + donation)),
                (treasury, system_account(1_000_000)),
                (fee_payer.pubkey(), system_account(1_000_000)),
                (white, system_account(1_000_000)),
                (black, system_account(1_000_000)),
            ])
            .await;
            let treasury_before = ctx.banks_client.get_balance(treasury).await?;
            send(
                &mut ctx,
                finalize_game_ix(game_id, white, black, fee_payer.pubkey()),
                &[],
            )
            .await
            .context("a sub-rent donation must not block settlement")?;
            assert_eq!(ctx.banks_client.get_balance(escrow).await?, 0);
            let gained = ctx.banks_client.get_balance(treasury).await? - treasury_before;
            assert!(
                gained >= donation,
                "cancelled={cancelled} donation={donation}: dust reaches the treasury"
            );
        }
    }
    Ok(())
}
