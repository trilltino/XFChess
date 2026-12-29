use crate::common::escrow;
use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use anchor_lang::prelude::*;

#[derive(Accounts)]
#[instruction(game_id: u64)]
pub struct ClaimStaleDispute<'info> {
    #[account(mut, seeds = [GAME_SEED, &game_id.to_le_bytes()], bump)]
    pub game: Account<'info, Game>,
    #[account(mut, seeds = [b"dispute", &game_id.to_le_bytes()], bump)]
    pub dispute_record: Account<'info, DisputeRecord>,
    #[account(mut, seeds = [WAGER_ESCROW_SEED, &game_id.to_le_bytes()], bump)]
    pub escrow_pda: SystemAccount<'info>,
    pub caller: Signer<'info>,
    #[account(mut, constraint = white_authority.key() == game.white @ GameErrorCode::NotInGame)]
    pub white_authority: SystemAccount<'info>,
    #[account(mut, constraint = black_authority.key() == game.black @ GameErrorCode::NotInGame)]
    pub black_authority: SystemAccount<'info>,
    pub system_program: Program<'info, System>,
}

pub fn handler<'info>(ctx: Context<'info, ClaimStaleDispute<'info>>, game_id: u64) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    require!(
        ctx.accounts.dispute_record.status == DisputeStatus::Pending,
        GameErrorCode::GameNotDisputed
    );
    require!(
        now > ctx.accounts.dispute_record.expires_at,
        GameErrorCode::TimeoutNotExpired
    );

    let challenger = ctx.accounts.dispute_record.challenger;
    let bond = ctx.accounts.dispute_record.bond_amount;
    let game_white = ctx.accounts.game.white;
    let wager = ctx.accounts.game.wager_amount;
    let escrow_bump = ctx.bumps.escrow_pda;

    // A finished wager that was held or disputed and that nobody decided: nobody profits
    // from our silence, so the original result stands and `finalize_game` pays it. The
    // bond comes back, because the delay was ours.
    if ctx.accounts.game.result != GameResult::None {
        {
            let dispute = &mut ctx.accounts.dispute_record;
            dispute.status = DisputeStatus::Dismissed;
            dispute.resolution = "Not decided in time: the original result stands".to_string();
            dispute.resolved_at = Some(now);
        }
        ctx.accounts.game.status = GameStatus::Finished;
        if bond > 0 {
            super::resolve::pay_bond(
                &ctx.accounts.game,
                ctx.remaining_accounts,
                &ctx.accounts.escrow_pda,
                escrow_bump,
                &ctx.accounts.dispute_record.to_account_info(),
                &ctx.accounts.white_authority,
                &ctx.accounts.black_authority,
                challenger == game_white,
                bond,
            )?;
        }
        return Ok(());
    }
    // Games in USDC can only be disputed once they have a result.
    require!(
        !crate::common::usdc::is_usdc_game(&ctx.accounts.game)?,
        GameErrorCode::InvalidGameStatus
    );

    {
        let dispute = &mut ctx.accounts.dispute_record;
        dispute.status = DisputeStatus::Dismissed;
        dispute.resolution = "Auto-resolved: dispute TTL expired — escrow split 50/50".to_string();
        dispute.resolved_at = Some(now);
    }
    {
        let game = &mut ctx.accounts.game;
        game.result = GameResult::Draw;
        game.status = GameStatus::Settled;
        game.updated_at = now;
    }

    if wager > 0 {
        let pot = escrow::pot(wager)?;
        if ctx.accounts.escrow_pda.lamports() >= pot {
            let each = pot / 2;
            let sp = &ctx.accounts.system_program;
            let escrow = &ctx.accounts.escrow_pda;
            escrow::require_rent_exempt_after(ctx.accounts.white_authority.as_ref(), each)?;
            escrow::require_rent_exempt_after(ctx.accounts.black_authority.as_ref(), each)?;
            escrow::pay_from_game_escrow(
                sp,
                escrow,
                ctx.accounts.white_authority.as_ref(),
                each,
                game_id,
                escrow_bump,
            )?;
            escrow::pay_from_game_escrow(
                sp,
                escrow,
                ctx.accounts.black_authority.as_ref(),
                each,
                game_id,
                escrow_bump,
            )?;
            // No treasury account here; the white seat takes any sub-rent dust.
            escrow::sweep_sub_rent_dust(
                &ctx.accounts.escrow_pda.to_account_info(),
                &ctx.accounts.white_authority.to_account_info(),
                game_id,
                escrow_bump,
            )?;
        }
    }

    if bond > 0 {
        let dispute_info = ctx.accounts.dispute_record.to_account_info();
        let dest = if challenger == game_white {
            ctx.accounts.white_authority.as_ref()
        } else {
            ctx.accounts.black_authority.as_ref()
        };
        escrow::debit_program_pda(&dispute_info, dest, bond)?;
    }

    Ok(())
}
