use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use anchor_lang::prelude::*;

/// Freezes a finished wager during its fair play wait, so a person can look at it before
/// anyone is paid. The hold is an ordinary dispute record with no bond: the review key
/// decides it with `resolve_dispute`, and if nobody does, `claim_stale_dispute` pays the
/// original result after the dispute time.
#[derive(Accounts)]
#[instruction(game_id: u64)]
pub struct HoldGame<'info> {
    #[account(mut, seeds = [GAME_SEED, &game_id.to_le_bytes()], bump)]
    pub game: Account<'info, Game>,
    #[account(
        init,
        payer = review_authority,
        space = 8 + DisputeRecord::INIT_SPACE,
        seeds = [b"dispute".as_ref(), &game_id.to_le_bytes()],
        bump
    )]
    pub dispute_record: Account<'info, DisputeRecord>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, ProgramConfig>,
    #[account(
        mut,
        constraint = config.review_key() == Some(review_authority.key())
            @ GameErrorCode::NotReviewAuthority
    )]
    pub review_authority: Signer<'info>,
    pub system_program: Program<'info, System>,
}

/// A finished wager may be held or disputed only while its wait runs.
pub fn require_in_wait(config: &ProgramConfig, game: &Game, now: i64) -> Result<()> {
    require!(
        game.status == GameStatus::Finished && game.result != GameResult::None,
        GameErrorCode::GameNotFinishedForDispute
    );
    require!(
        config.wager_waits(game.wager_amount) && now < config.wait_ends(game.updated_at),
        GameErrorCode::WagerWaitOver
    );
    Ok(())
}

pub fn handler(ctx: Context<HoldGame>, game_id: u64, evidence_hash: [u8; 32]) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    let game = &mut ctx.accounts.game;
    crate::lifecycle::guards::require_undelegated(game)?;
    require_in_wait(&ctx.accounts.config, game, now)?;

    // The finish time stays in updated_at: the result and when it was reached are kept,
    // so a hold nobody decides pays exactly what the game said.
    game.status = GameStatus::Disputed;

    let dispute = &mut ctx.accounts.dispute_record;
    dispute.game_id = game_id;
    dispute.challenger = ctx.accounts.review_authority.key();
    dispute.reason = "fair play review".to_string();
    dispute.evidence_hash = evidence_hash;
    dispute.status = DisputeStatus::Pending;
    dispute.resolved_by = None;
    dispute.resolution = String::new();
    dispute.created_at = now;
    dispute.expires_at = now
        .checked_add(DISPUTE_TTL_SECS)
        .ok_or(GameErrorCode::ArithmeticOverflow)?;
    dispute.resolved_at = None;
    dispute.bond_amount = 0;
    dispute.bump = ctx.bumps.dispute_record;
    Ok(())
}
