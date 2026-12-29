use crate::common::usdc;
use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use anchor_lang::prelude::*;

#[derive(Accounts)]
#[instruction(game_id: u64)]
pub struct JoinGameCore<'info> {
    #[account(mut, seeds = [GAME_SEED, &game_id.to_le_bytes()], bump)]
    pub game: Account<'info, Game>,
    #[account(mut, seeds = [PROFILE_SEED, player.key().as_ref()], bump)]
    pub player_profile: Account<'info, PlayerProfile>,
    #[account(mut, seeds = [WAGER_ESCROW_SEED, &game_id.to_le_bytes()], bump)]
    /// CHECK: Canonical escrow PDA; it owns the USDC account that receives the stake.
    pub escrow_pda: UncheckedAccount<'info>,
    #[account(seeds = [PROFILE_SEED, game.white.as_ref()], bump)]
    pub white_profile: Account<'info, PlayerProfile>,
    #[account(mut)]
    pub player: Signer<'info>,
    #[account(mut)]
    pub fee_payer: Signer<'info>,
    pub system_program: Program<'info, System>,
}

/// A wagered game's extra accounts are those of `usdc::pay_in`.
pub fn handler<'info>(ctx: Context<'info, JoinGameCore<'info>>, _game_id: u64) -> Result<()> {
    let game = &mut ctx.accounts.game;
    let player = ctx.accounts.player.key();
    let fee_payer = ctx.accounts.fee_payer.key();

    require!(
        game.game_type == GameType::PvP,
        GameErrorCode::GameAlreadyFull
    );

    let now = Clock::get()?.unix_timestamp;
    crate::lifecycle::transitions::join_waiting_game(game, player, fee_payer, now)?;
    #[cfg(feature = "move-validation")]
    crate::fide::start_account_clock(&game.to_account_info(), game, now)?;

    if game.wager_amount > 0 {
        require!(usdc::is_usdc_game(game)?, GameErrorCode::SolMoneyRetired);
        usdc::pay_in(
            ctx.remaining_accounts,
            ctx.accounts.escrow_pda.key,
            &ctx.accounts.player,
            &[],
            game.wager_amount,
        )?;
    }

    Ok(())
}
