use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use crate::tournament_ix::lifecycle::initialize_escrow::TournamentEscrow;
use anchor_lang::prelude::*;

#[derive(Accounts)]
#[instruction(tournament_id: u64, amount: u64)]
pub struct FundSolPrize<'info> {
    #[account(
        mut,
        seeds = [TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        bump = tournament.bump
    )]
    pub tournament: Account<'info, Tournament>,
    #[account(
        mut,
        seeds = [TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        bump
    )]
    pub escrow_pda: Account<'info, TournamentEscrow>,
    #[account(mut)]
    pub operator: Signer<'info>,
    pub system_program: Program<'info, System>,
}

/// Prizes are in USDC now (`fund_usdc_prize`). Kept, always refusing, so an older server
/// gets a clear answer; prizes already funded in SOL are still paid.
pub fn handler(_ctx: Context<FundSolPrize>, _tournament_id: u64, _amount: u64) -> Result<()> {
    err!(GameErrorCode::SolMoneyRetired)
}
