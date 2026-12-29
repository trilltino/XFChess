use crate::constants::{GAME_SEED, WAGER_ESCROW_SEED};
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
    /// CHECK: Canonical escrow PDA; it owns the USDC account that receives the stake.
    pub escrow_pda: UncheckedAccount<'info>,
    #[account(mut)]
    pub player: Signer<'info>,
    #[account(mut)]
    pub fee_payer: Signer<'info>,
    pub system_program: Program<'info, System>,
}

/// A wagered game's extra accounts: settings, then those of `usdc::pay_in`.
pub fn handler<'info>(
    ctx: Context<'info, CreateGameCore<'info>>,
    game_id: u64,
    wager_amount: u64,
    match_type: MatchType,
    _platform_fee: u64,
    base_time_seconds: u64,
    increment_seconds: u16,
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    // The fee in the arguments is ignored: a client could send 0.
    let platform_fee = crate::pricing::check_stake_and_fee(wager_amount, ctx.remaining_accounts)?;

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
        now,
        ctx.bumps.game,
    )?;

    #[cfg(feature = "move-validation")]
    crate::fide::FideState::initialize(
        &mut ctx.accounts.game.to_account_info().try_borrow_mut_data()?,
        &ctx.accounts.game,
    )?;

    if wager_amount > 0 {
        crate::common::usdc::pay_in(
            &ctx.remaining_accounts[1..],
            ctx.accounts.escrow_pda.key,
            &ctx.accounts.player,
            &[],
            wager_amount,
        )?;
    }

    Ok(())
}
