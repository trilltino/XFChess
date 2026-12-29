use crate::common::usdc::{self, GamePayout, GameSeeds};
use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use anchor_lang::prelude::*;

#[derive(Accounts)]
#[instruction(game_id: u64)]
pub struct WithdrawExpiredWager<'info> {
    #[account(mut, seeds = [GAME_SEED, &game_id.to_le_bytes()], bump)]
    pub game: Account<'info, Game>,
    #[account(mut, seeds = [WAGER_ESCROW_SEED, &game_id.to_le_bytes()], bump)]
    /// CHECK: Canonical escrow PDA; it owns the USDC account, or holds the SOL of an older game.
    pub escrow_pda: UncheckedAccount<'info>,
    #[account(mut)]
    pub player: Signer<'info>,
    pub system_program: Program<'info, System>,
}

/// Extra accounts: the recovery record, then for a USDC game those of `GamePayout`.
pub fn handler<'info>(
    ctx: Context<'info, WithdrawExpiredWager<'info>>,
    _game_id: u64,
) -> Result<()> {
    let game = &mut ctx.accounts.game;
    let player = ctx.accounts.player.key();

    require!(
        game.status == GameStatus::WaitingForOpponent,
        GameErrorCode::GameNotExpired
    );
    require!(game.white == player, GameErrorCode::NotGameCreator);

    let expiration_time = game
        .created_at
        .checked_add(86400)
        .ok_or(GameErrorCode::ArithmeticOverflow)?;
    require!(
        Clock::get()?.unix_timestamp > expiration_time,
        GameErrorCode::GameNotExpired
    );

    if game.wager_amount > 0 {
        if usdc::is_usdc_game(game)? {
            let seeds = GameSeeds::new(_game_id, ctx.bumps.escrow_pda);
            let seeds = seeds.as_seeds();
            let payout = GamePayout::new(
                &ctx.remaining_accounts[1..],
                ctx.accounts.escrow_pda.to_account_info(),
                &seeds,
                game.white,
                game.black,
            )?;
            payout.pay_player(player, game.wager_amount)?;
            payout.close_to_creator(&game.fee_payer)?;
        } else {
            let pot = game.wager_amount;
            let game_id_bytes = _game_id.to_le_bytes();
            let escrow_bump = ctx.bumps.escrow_pda;
            let escrow_seeds: &[&[&[u8]]] = &[&[WAGER_ESCROW_SEED, &game_id_bytes, &[escrow_bump]]];
            anchor_lang::system_program::transfer(
                CpiContext::new_with_signer(
                    System::id(),
                    anchor_lang::system_program::Transfer {
                        from: ctx.accounts.escrow_pda.to_account_info(),
                        to: ctx.accounts.player.to_account_info(),
                    },
                    escrow_seeds,
                ),
                pot,
            )?;
            crate::common::escrow::sweep_sub_rent_dust(
                &ctx.accounts.escrow_pda.to_account_info(),
                &ctx.accounts.player.to_account_info(),
                _game_id,
                escrow_bump,
            )?;
        }
    }

    game.status = GameStatus::Expired;
    game.updated_at = Clock::get()?.unix_timestamp;

    Ok(())
}
