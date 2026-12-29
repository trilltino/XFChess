use crate::account_ix::session_guards;
use crate::common::usdc;
use crate::constants::{GAME_SEED, WAGER_ESCROW_SEED};
use crate::errors::GameErrorCode;
use crate::game_ix::common::{init_game_fields, InitGameArgs};
use crate::state::{Game, GlobalSessionDelegation, MatchType};
use anchor_lang::prelude::*;

#[derive(Accounts)]
#[instruction(game_id: u64, wager_amount: u64, match_type: MatchType, platform_fee: u64, base_time_seconds: u64, increment_seconds: u16)]
pub struct GlobalCreateGameCore<'info> {
    #[account(
        mut,
        seeds = [GlobalSessionDelegation::SEED, player.key().as_ref()],
        bump = session_delegation.bump,
        constraint = session_delegation.session_key == session_signer.key() @ GameErrorCode::InvalidSessionKey,
        constraint = session_delegation.player == player.key() @ GameErrorCode::UnauthorizedAccess,
    )]
    pub session_delegation: Account<'info, GlobalSessionDelegation>,

    pub session_signer: Signer<'info>,

    /// CHECK: Key is bound to the typed session player; its registered session key must sign.
    pub player: UncheckedAccount<'info>,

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

    /// Pays the account deposits, and gets them back when the game is settled.
    #[account(mut)]
    pub fee_payer: Signer<'info>,

    pub system_program: Program<'info, System>,
}

/// A wagered game's extra accounts: settings, then those of `usdc::pay_in`, where the payer
/// is the quick-sign vault's USDC account.
pub fn handler<'info>(
    ctx: Context<'info, GlobalCreateGameCore<'info>>,
    game_id: u64,
    wager_amount: u64,
    match_type: MatchType,
    _platform_fee: u64,
    base_time_seconds: u64,
    increment_seconds: u16,
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let session = &ctx.accounts.session_delegation;

    require!(
        session.is_valid(now),
        GameErrorCode::SessionExpiredOrDisabled
    );
    require!(
        session.games_remaining > 0,
        GameErrorCode::GlobalSessionNoGamesRemaining
    );
    // The fee in the arguments is ignored: a client could send 0.
    let platform_fee = crate::pricing::check_stake_and_fee(wager_amount, ctx.remaining_accounts)?;
    require!(
        session.has_budget(wager_amount),
        GameErrorCode::GlobalSessionSpendingLimitExceeded
    );

    if wager_amount > 0 {
        usdc::pay_in(
            &ctx.remaining_accounts[1..],
            ctx.accounts.escrow_pda.key,
            &ctx.accounts.session_delegation.to_account_info(),
            &[&[
                GlobalSessionDelegation::SEED,
                ctx.accounts.player.key.as_ref(),
                &[ctx.accounts.session_delegation.bump],
            ]],
            wager_amount,
        )?;
    }

    let session = &mut ctx.accounts.session_delegation;
    session.total_spent = session_guards::checked_session_total(session.total_spent, wager_amount)?;
    session.games_remaining = session.games_remaining.saturating_sub(1);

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

    Ok(())
}
