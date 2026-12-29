use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use anchor_lang::prelude::*;

#[derive(Accounts)]
#[instruction(game_id: u64)]
pub struct EndGame<'info> {
    #[account(
        mut,
        close = fee_payer,
        seeds = [GAME_SEED, &game_id.to_le_bytes()],
        bump,
    )]
    pub game: Account<'info, Game>,
    #[account(mut, seeds = [PROFILE_SEED, game.white.as_ref()], bump)]
    pub white_profile: Account<'info, PlayerProfile>,
    #[account(mut, seeds = [PROFILE_SEED, game.black.as_ref()], bump)]
    pub black_profile: Account<'info, PlayerProfile>,
    #[account(mut, constraint = white_authority.key() == game.white @ GameErrorCode::UnauthorizedAccess)]
    pub white_authority: SystemAccount<'info>,
    #[account(mut, constraint = black_authority.key() == game.black @ GameErrorCode::UnauthorizedAccess)]
    pub black_authority: SystemAccount<'info>,
    #[account(mut, seeds = [WAGER_ESCROW_SEED, &game_id.to_le_bytes()], bump)]
    pub escrow_pda: SystemAccount<'info>,
    #[account(mut, seeds = [TREASURY_VAULT_SEED], bump)]
    pub treasury_vault: SystemAccount<'info>,
    #[account(mut, constraint = fee_payer.key() == game.fee_payer @ GameErrorCode::FeePayerMismatch)]
    pub fee_payer: SystemAccount<'info>,
    pub system_program: Program<'info, System>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, ProgramConfig>,
    /// The review key, when a checked wager is paid before its wait ends.
    pub review_authority: Option<Signer<'info>>,
}

/// A finished wager that waits for fair play checks can only be settled once the wait is
/// over, or at once with the review key, which signs only for checked games.
pub fn require_wait_over(
    config: &ProgramConfig,
    game: &Game,
    review_signer: Option<Pubkey>,
    now: i64,
) -> Result<()> {
    if !config.wager_waits(game.wager_amount) {
        return Ok(());
    }
    if let (Some(signer), Some(review)) = (review_signer, config.review_key()) {
        if signer == review {
            return Ok(());
        }
    }
    require!(
        now >= config.wait_ends(game.updated_at),
        GameErrorCode::WagerWaitNotOver
    );
    Ok(())
}

pub fn handler<'info>(ctx: Context<'info, EndGame<'info>>, game_id: u64) -> Result<()> {
    match ctx.accounts.game.status {
        GameStatus::Finished => crate::lifecycle::settlement::settle_finished_game(ctx, game_id),
        GameStatus::Cancelled => crate::lifecycle::settlement::settle_cancelled_game(ctx, game_id),
        _ => Err(GameErrorCode::GameNotFinished.into()),
    }
}
