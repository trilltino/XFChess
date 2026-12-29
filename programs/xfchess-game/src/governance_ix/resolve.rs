use crate::common::escrow;
use crate::common::usdc::{self, GamePayout, GameSeeds};
use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use anchor_lang::prelude::*;

#[derive(Accounts)]
#[instruction(game_id: u64)]
pub struct ResolveDispute<'info> {
    #[account(mut, seeds = [GAME_SEED, &game_id.to_le_bytes()], bump)]
    pub game: Account<'info, Game>,
    #[account(mut, seeds = [b"dispute", &game_id.to_le_bytes()], bump)]
    pub dispute: Account<'info, DisputeRecord>,
    #[account(mut, seeds = [WAGER_ESCROW_SEED, &game_id.to_le_bytes()], bump)]
    pub escrow_pda: SystemAccount<'info>,
    /// The dispute key, or the fair play review key from the settings.
    #[account(
        constraint = dispute_authority.key() == crate::constants::dispute_authority::ID
            || config.review_key() == Some(dispute_authority.key())
            @ GameErrorCode::UnauthorizedDisputeResolution
    )]
    pub dispute_authority: Signer<'info>,
    #[account(mut, constraint = white_account.key() == game.white @ GameErrorCode::NotInGame)]
    pub white_account: SystemAccount<'info>,
    #[account(mut, constraint = black_account.key() == game.black @ GameErrorCode::NotInGame)]
    pub black_account: SystemAccount<'info>,
    #[account(mut, seeds = [TREASURY_VAULT_SEED], bump)]
    pub platform_treasury: SystemAccount<'info>,
    pub system_program: Program<'info, System>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, ProgramConfig>,
}

/// Pays a player's bond back out of the game's escrow (USDC) or the record itself (a game
/// from before USDC). Extra accounts for USDC: the recovery record, then `GamePayout`'s.
#[allow(
    clippy::too_many_arguments,
    reason = "Shared by two instructions with different account structs"
)]
pub fn pay_bond<'info>(
    game: &Game,
    remaining_accounts: &'info [AccountInfo<'info>],
    escrow_pda: &AccountInfo<'info>,
    escrow_bump: u8,
    dispute_record: &AccountInfo<'info>,
    white: &AccountInfo<'info>,
    black: &AccountInfo<'info>,
    to_white: bool,
    bond: u64,
) -> Result<()> {
    if !usdc::is_usdc_game(game)? {
        let dest = if to_white { white } else { black };
        return escrow::debit_program_pda(dispute_record, dest, bond);
    }
    let seeds = GameSeeds::new(game.game_id, escrow_bump);
    let seeds = seeds.as_seeds();
    let payout = GamePayout::new(
        &remaining_accounts[1..],
        escrow_pda.clone(),
        &seeds,
        game.white,
        game.black,
    )?;
    payout.pay_player(if to_white { game.white } else { game.black }, bond)
}

/// A finished wager that was held or disputed: the decision becomes its result and the game
/// is finished again, so `finalize_game` pays it with the usual fees and rating change. A
/// player's bond comes back when the decision changed the result, and otherwise goes to the
/// other player, never to us.
fn decide_finished_game<'info>(
    ctx: Context<'info, ResolveDispute<'info>>,
    resolution: String,
    decided: GameResult,
) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let original = ctx.accounts.game.result;
    let challenger = ctx.accounts.dispute.challenger;
    let bond = ctx.accounts.dispute.bond_amount;
    let game_white = ctx.accounts.game.white;

    {
        let dispute = &mut ctx.accounts.dispute;
        dispute.status = DisputeStatus::Resolved;
        dispute.resolution = resolution;
        dispute.resolved_at = Some(now);
        dispute.resolved_by = Some(ctx.accounts.dispute_authority.key());
    }
    {
        let game = &mut ctx.accounts.game;
        game.result = decided;
        game.status = GameStatus::Finished;
    }

    if bond > 0 {
        // A bond only comes from a player's own dispute.
        crate::game_ix::common::require_player(&ctx.accounts.game, challenger)?;
        let to_challenger = decided != original;
        pay_bond(
            &ctx.accounts.game,
            ctx.remaining_accounts,
            &ctx.accounts.escrow_pda,
            ctx.bumps.escrow_pda,
            &ctx.accounts.dispute.to_account_info(),
            &ctx.accounts.white_account,
            &ctx.accounts.black_account,
            to_challenger == (challenger == game_white),
            bond,
        )?;
    }
    Ok(())
}

pub fn handler<'info>(
    ctx: Context<'info, ResolveDispute<'info>>,
    game_id: u64,
    resolution: String,
    winner: Option<Pubkey>,
) -> Result<()> {
    crate::governance_ix::resolution::require_text_fits(&resolution)?;
    require!(
        ctx.accounts.dispute.status == DisputeStatus::Pending,
        GameErrorCode::GameNotDisputed
    );
    require!(
        ctx.accounts.dispute.game_id == game_id,
        GameErrorCode::InvalidGameStatus
    );

    let game_white = ctx.accounts.game.white;
    let result = crate::governance_ix::resolution::validate_resolution(&ctx.accounts.game, winner)?;
    if ctx.accounts.game.result != GameResult::None {
        return decide_finished_game(ctx, resolution, result);
    }
    // Games in USDC can only be disputed once they have a result.
    require!(
        !usdc::is_usdc_game(&ctx.accounts.game)?,
        GameErrorCode::InvalidGameStatus
    );
    // A dispute from before the fair play wait charges a fee to the treasury, so only the
    // dispute key may decide it; the review key never moves money to us.
    require_keys_eq!(
        ctx.accounts.dispute_authority.key(),
        crate::constants::dispute_authority::ID,
        GameErrorCode::UnauthorizedDisputeResolution
    );

    let now = Clock::get()?.unix_timestamp;
    let challenger = ctx.accounts.dispute.challenger;
    let bond = ctx.accounts.dispute.bond_amount;
    let wager = ctx.accounts.game.wager_amount;
    let escrow_bump = ctx.bumps.escrow_pda;

    crate::governance_ix::resolution::apply_resolution(
        &mut ctx.accounts.game,
        &mut ctx.accounts.dispute,
        result,
        resolution,
        ctx.accounts.dispute_authority.key(),
        now,
    )?;

    if wager > 0 {
        let pot = escrow::pot(wager)?;
        if ctx.accounts.escrow_pda.lamports() >= pot {
            let sp = &ctx.accounts.system_program;
            let escrow = &ctx.accounts.escrow_pda;
            let fee = DISPUTE_RESOLUTION_COST_LAMPORTS.min(pot);
            let distributable = pot.saturating_sub(fee);

            escrow::pay_from_game_escrow(
                sp,
                escrow,
                ctx.accounts.platform_treasury.as_ref(),
                fee,
                game_id,
                escrow_bump,
            )?;
            match winner {
                Some(k) => {
                    let dest = if k == game_white {
                        ctx.accounts.white_account.as_ref()
                    } else {
                        ctx.accounts.black_account.as_ref()
                    };
                    escrow::pay_from_game_escrow(
                        sp,
                        escrow,
                        dest,
                        distributable,
                        game_id,
                        escrow_bump,
                    )?;
                }
                None => {
                    let each = distributable / 2;
                    escrow::pay_from_game_escrow(
                        sp,
                        escrow,
                        ctx.accounts.white_account.as_ref(),
                        each,
                        game_id,
                        escrow_bump,
                    )?;
                    escrow::pay_from_game_escrow(
                        sp,
                        escrow,
                        ctx.accounts.black_account.as_ref(),
                        each,
                        game_id,
                        escrow_bump,
                    )?;
                }
            }
            escrow::sweep_sub_rent_dust(
                &ctx.accounts.escrow_pda.to_account_info(),
                &ctx.accounts.platform_treasury.to_account_info(),
                game_id,
                escrow_bump,
            )?;
        }
    }

    // Refunded when the challenger's claim is upheld or the game is a draw; forfeited to the treasury otherwise.
    if bond > 0 {
        let refund = match winner {
            Some(k) => k == challenger,
            None => true,
        };
        let dispute_info = ctx.accounts.dispute.to_account_info();
        let dest = if refund {
            if challenger == game_white {
                ctx.accounts.white_account.as_ref()
            } else {
                ctx.accounts.black_account.as_ref()
            }
        } else {
            ctx.accounts.platform_treasury.as_ref()
        };
        escrow::debit_program_pda(&dispute_info, dest, bond)?;
    }

    Ok(())
}
