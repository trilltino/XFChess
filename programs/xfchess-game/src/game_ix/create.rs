use crate::constants::{GAME_SEED, MIN_WAGER_LAMPORTS, WAGER_ESCROW_SEED};
use crate::errors::GameErrorCode;
use crate::game_ix::common::{init_game_fields, InitGameArgs};
use crate::state::{Game, MatchType};
use anchor_lang::prelude::*;

#[derive(Accounts)]
#[instruction(game_id: u64, wager_amount: u64, match_type: MatchType, platform_fee: u64, base_time_seconds: u64, increment_seconds: u16)]
pub struct CreateGameCore<'info> {
    #[account(
        init,
        payer = fee_payer,
        space = crate::fide::GAME_ACCOUNT_SPACE,
        seeds = [GAME_SEED, &game_id.to_le_bytes()],
        bump
    )]
    pub game: Account<'info, Game>,
    #[account(mut, seeds = [WAGER_ESCROW_SEED, &game_id.to_le_bytes()], bump)]
    /// CHECK: Canonical escrow PDA receives the player-signed native SOL transfer; no account data is read.
    pub escrow_pda: UncheckedAccount<'info>,
    #[account(mut)]
    pub player: Signer<'info>,
    #[account(mut)]
    pub fee_payer: Signer<'info>,
    pub system_program: Program<'info, System>,
}

pub fn handler(
    ctx: Context<CreateGameCore>,
    game_id: u64,
    wager_amount: u64,
    match_type: MatchType,
    platform_fee: u64,
    base_time_seconds: u64,
    increment_seconds: u16,
) -> Result<()> {
    require!(
        wager_amount <= crate::game_ix::common::wager_limit(ctx.remaining_accounts)?,
        GameErrorCode::WagerTooHigh
    );
    require!(
        wager_amount == 0 || wager_amount >= MIN_WAGER_LAMPORTS,
        GameErrorCode::StakeTooLow
    );

    init_game_fields(
        &mut ctx.accounts.game,
        InitGameArgs {
            game_id,
            white: ctx.accounts.player.key(),
            fee_payer: ctx.accounts.fee_payer.key(),
            wager_amount,
            match_type,
            platform_fee,
            base_time_seconds,
            increment_seconds,
            tournament_id: None,
        },
        Clock::get()?.unix_timestamp,
        ctx.bumps.game,
    )?;

    #[cfg(feature = "move-validation")]
    crate::fide::FideState::initialize(
        &mut ctx.accounts.game.to_account_info().try_borrow_mut_data()?,
        &ctx.accounts.game,
    )?;

    if wager_amount > 0 {
        anchor_lang::system_program::transfer(
            CpiContext::new(
                System::id(),
                anchor_lang::system_program::Transfer {
                    from: ctx.accounts.player.to_account_info(),
                    to: ctx.accounts.escrow_pda.to_account_info(),
                },
            ),
            wager_amount,
        )?;
    }

    Ok(())
}
