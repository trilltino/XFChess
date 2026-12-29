use crate::common::usdc;
use crate::constants::MAX_SESSION_DURATION_SECS;
use crate::errors::XfchessGameError;
use crate::state::GlobalSessionDelegation;
use anchor_lang::prelude::*;

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug)]
pub struct AuthorizeGlobalSessionArgs {
    pub session_key: Pubkey,
    pub duration_secs: Option<i64>,
    pub spending_limit: Option<u64>,
    pub max_wager: Option<u64>,
    pub games: Option<u16>,
    /// USDC units to put in the vault for stakes.
    pub deposit_units: u64,
}

/// Extra accounts when depositing: those of `usdc::pay_in`.
pub fn handler_authorize_global_session<'info>(
    ctx: Context<'info, AuthorizeGlobalSessionCtx<'info>>,
    args: AuthorizeGlobalSessionArgs,
) -> Result<()> {
    let delegation = &mut ctx.accounts.session_delegation;
    let player = &ctx.accounts.player;

    let now = Clock::get()?.unix_timestamp;
    if delegation.enabled && now < delegation.expires_at && delegation.games_remaining > 0 {
        require!(
            delegation.player == Pubkey::default(),
            XfchessGameError::GlobalSessionAlreadyActive
        );
    }

    if args.deposit_units > 0 {
        usdc::pay_in(
            ctx.remaining_accounts,
            &delegation.key(),
            player,
            &[],
            args.deposit_units,
        )?;
    }

    let duration = args
        .duration_secs
        .unwrap_or(GlobalSessionDelegation::DEFAULT_DURATION);
    require!(duration > 0, XfchessGameError::UnauthorizedAccess);
    require!(
        duration <= MAX_SESSION_DURATION_SECS,
        XfchessGameError::DurationTooLarge
    );
    let expires_at = now
        .checked_add(duration)
        .ok_or(XfchessGameError::MathOverflow)?;

    delegation.player = player.key();
    delegation.session_key = args.session_key;
    delegation.expires_at = expires_at;
    delegation.spending_limit = args
        .spending_limit
        .unwrap_or(GlobalSessionDelegation::DEFAULT_SPENDING_LIMIT);
    delegation.total_spent = 0;
    delegation.max_wager = args
        .max_wager
        .unwrap_or(GlobalSessionDelegation::DEFAULT_MAX_WAGER);
    delegation.games_remaining = args.games.unwrap_or(GlobalSessionDelegation::DEFAULT_GAMES);
    delegation.enabled = true;
    delegation.bump = ctx.bumps.session_delegation;

    Ok(())
}

pub fn handler_revoke_global_session(ctx: Context<RevokeGlobalSessionCtx>) -> Result<()> {
    let delegation = &mut ctx.accounts.session_delegation;
    let player = &ctx.accounts.player;

    require_keys_eq!(
        delegation.player,
        player.key(),
        XfchessGameError::UnauthorizedAccess
    );

    delegation.enabled = false;
    delegation.expires_at = Clock::get()?.unix_timestamp;
    Ok(())
}

/// Gives the player everything in the vault. Extra accounts for its USDC: mint, token
/// program, the vault's USDC account, the player's USDC account. SOL left from before USDC
/// is always returned.
pub fn handler_withdraw_global_session<'info>(
    ctx: Context<'info, WithdrawGlobalSessionCtx<'info>>,
) -> Result<()> {
    if let [mint, token_program, vault_usdc, player_usdc, ..] = ctx.remaining_accounts {
        let player = ctx.accounts.player.key();
        let bump = [ctx.accounts.session_delegation.bump];
        let seeds = [GlobalSessionDelegation::SEED, player.as_ref(), &bump];
        let vault = usdc::Escrow::new(
            mint,
            vault_usdc,
            token_program,
            ctx.accounts.session_delegation.to_account_info(),
            &seeds,
        )?;
        vault.pay(player_usdc, &player, vault.balance()?)?;
    }

    let delegation_info = ctx.accounts.session_delegation.to_account_info();
    let player_info = ctx.accounts.player.to_account_info();
    let rent_min = Rent::get()?.minimum_balance(delegation_info.data_len());
    let withdrawable = delegation_info.lamports().saturating_sub(rent_min);
    crate::common::escrow::debit_program_pda(&delegation_info, &player_info, withdrawable)?;
    Ok(())
}

#[derive(Accounts)]
pub struct AuthorizeGlobalSessionCtx<'info> {
    #[account(
        init_if_needed,
        payer = fee_payer,
        seeds = [GlobalSessionDelegation::SEED, player.key().as_ref()],
        bump,
        space = 8 + GlobalSessionDelegation::INIT_SPACE,
    )]
    pub session_delegation: Account<'info, GlobalSessionDelegation>,

    #[account(mut)]
    pub player: Signer<'info>,

    /// Pays the record's deposit, so a player needs no SOL.
    #[account(mut)]
    pub fee_payer: Signer<'info>,

    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct RevokeGlobalSessionCtx<'info> {
    #[account(
        mut,
        seeds = [GlobalSessionDelegation::SEED, player.key().as_ref()],
        bump = session_delegation.bump,
    )]
    pub session_delegation: Account<'info, GlobalSessionDelegation>,

    #[account(mut)]
    pub player: Signer<'info>,
}

#[derive(Accounts)]
pub struct WithdrawGlobalSessionCtx<'info> {
    #[account(
        mut,
        seeds = [GlobalSessionDelegation::SEED, player.key().as_ref()],
        bump = session_delegation.bump,
        constraint = session_delegation.player == player.key() @ XfchessGameError::UnauthorizedAccess,
    )]
    pub session_delegation: Account<'info, GlobalSessionDelegation>,

    #[account(mut)]
    pub player: Signer<'info>,
}
