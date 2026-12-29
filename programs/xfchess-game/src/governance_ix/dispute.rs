use crate::common::usdc;
use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use anchor_lang::prelude::*;

#[derive(Accounts)]
#[instruction(game_id: u64)]
pub struct DisputeGame<'info> {
    #[account(mut, seeds = [GAME_SEED, &game_id.to_le_bytes()], bump)]
    pub game: Account<'info, Game>,
    #[account(
        init,
        payer = fee_payer,
        space = 8 + DisputeRecord::INIT_SPACE,
        seeds = [b"dispute".as_ref(), &game_id.to_le_bytes()],
        bump
    )]
    pub dispute_record: Account<'info, DisputeRecord>,
    #[account(
        mut,
        constraint = player.key() == game.white || player.key() == game.black
            @ GameErrorCode::NotInGame
    )]
    pub player: Signer<'info>,
    /// Pays the record's deposit, so a player needs no SOL.
    #[account(mut)]
    pub fee_payer: Signer<'info>,
    pub system_program: Program<'info, System>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, ProgramConfig>,
}

/// Extra accounts for a game staked in USDC, whose bond joins the stakes in its escrow:
/// those of `usdc::pay_in`.
pub fn handler<'info>(
    ctx: Context<'info, DisputeGame<'info>>,
    _game_id: u64,
    reason: String,
    evidence_hash: [u8; 32],
) -> Result<()> {
    crate::governance_ix::resolution::require_text_fits(&reason)?;
    let game = &mut ctx.accounts.game;
    let dispute = &mut ctx.accounts.dispute_record;

    let now = Clock::get()?.unix_timestamp;
    // A running game ends on the clock; only a finished wager can be disputed, during
    // its wait. Its result and finish time stay, so a dispute nobody decides pays them.
    crate::lifecycle::guards::require_undelegated(game)?;
    crate::governance_ix::hold::require_in_wait(&ctx.accounts.config, game, now)?;
    game.status = GameStatus::Disputed;

    dispute.game_id = _game_id;
    dispute.challenger = ctx.accounts.player.key();
    dispute.reason = reason;
    dispute.evidence_hash = evidence_hash;
    dispute.status = DisputeStatus::Pending;
    dispute.expires_at = now
        .checked_add(crate::constants::DISPUTE_TTL_SECS)
        .ok_or(GameErrorCode::ArithmeticOverflow)?;
    dispute.created_at = now;
    let in_usdc = usdc::is_usdc_game(game)?;
    dispute.bond_amount = if in_usdc {
        DISPUTE_BOND_UNITS
    } else {
        DISPUTE_BOND_LAMPORTS
    };
    dispute.bump = ctx.bumps.dispute_record;

    if in_usdc {
        let escrow =
            Pubkey::find_program_address(&[WAGER_ESCROW_SEED, &_game_id.to_le_bytes()], &crate::ID)
                .0;
        return usdc::pay_in(
            ctx.remaining_accounts,
            &escrow,
            &ctx.accounts.player,
            &[],
            DISPUTE_BOND_UNITS,
        );
    }

    anchor_lang::system_program::transfer(
        CpiContext::new(
            System::id(),
            anchor_lang::system_program::Transfer {
                from: ctx.accounts.player.to_account_info(),
                to: ctx.accounts.dispute_record.to_account_info(),
            },
        ),
        DISPUTE_BOND_LAMPORTS,
    )?;

    Ok(())
}
