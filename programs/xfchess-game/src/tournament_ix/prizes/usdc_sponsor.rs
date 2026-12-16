//! Sponsored USDC prizes: naming the sponsor, paying winners without claims, and
//! returning what was not won.
//!
//! A tournament's USDC prize sits in the escrow token account owned by the
//! `TOURNAMENT_USDC_PRIZE_SEED` PDA. Only the authority or the sponsor it names may
//! fund it (`fund_usdc_prize`), and every unit either reaches a winner or goes back
//! to whoever funded it.

use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use crate::tournament_ix::lifecycle::initialize_escrow::TournamentEscrow;
use crate::tournament_ix::prizes::ledger;
use anchor_lang::prelude::*;
use anchor_spl::token::{self, Token, TokenAccount, TransferChecked};

#[derive(Accounts)]
#[instruction(tournament_id: u64)]
pub struct SetUsdcPrizeSponsor<'info> {
    #[account(
        mut,
        seeds = [TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        bump = tournament.bump,
        constraint = tournament.authority == authority.key() @ GameErrorCode::NotTournamentAuthority
    )]
    pub tournament: Account<'info, Tournament>,
    pub authority: Signer<'info>,
}

/// Name the wallet that may fund the USDC prize. Allowed until the prize is funded.
pub fn set_sponsor_handler(
    ctx: Context<SetUsdcPrizeSponsor>,
    tournament_id: u64,
    sponsor: Pubkey,
) -> Result<()> {
    let tournament = &mut ctx.accounts.tournament;
    require!(
        tournament.tournament_id == tournament_id,
        GameErrorCode::UnauthorizedAccess
    );
    require!(
        tournament.usdc_prize_mint.is_some(),
        GameErrorCode::UsdcPrizeNotConfigured
    );
    require!(
        tournament.status == TournamentStatus::Registration,
        GameErrorCode::TournamentNotInRegistration
    );
    require!(
        !tournament.usdc_prize_funded,
        GameErrorCode::PrizeAlreadyFunded
    );
    tournament.usdc_prize_sponsor = Some(sponsor);
    msg!("USDC prize sponsor for tournament {tournament_id}: {sponsor}");
    Ok(())
}

#[derive(Accounts)]
#[instruction(tournament_id: u64)]
pub struct DistributeUsdcPrizes<'info> {
    #[account(
        mut,
        seeds = [TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        bump = tournament.bump
    )]
    pub tournament: Box<Account<'info, Tournament>>,
    #[account(
        mut,
        seeds = [TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        bump
    )]
    pub escrow_pda: Box<Account<'info, TournamentEscrow>>,
    #[account(
        seeds = [TOURNAMENT_USDC_PRIZE_SEED, &tournament_id.to_le_bytes()],
        bump
    )]
    /// CHECK: Canonical per-tournament PDA; signs transfers out of its constrained escrow ATA.
    pub usdc_prize_escrow_authority: UncheckedAccount<'info>,
    #[account(
        mut,
        associated_token::mint = usdc_mint,
        associated_token::authority = usdc_prize_escrow_authority,
    )]
    pub usdc_prize_escrow: Box<Account<'info, TokenAccount>>,
    #[account(
        constraint = tournament.usdc_prize_mint == Some(usdc_mint.key()) @ GameErrorCode::InvalidMint
    )]
    pub usdc_mint: Box<Account<'info, token::Mint>>,
    pub cranker: Signer<'info>,
    #[account(address = token::ID @ GameErrorCode::UnsupportedMintExtension)]
    pub token_program: Program<'info, Token>,
}

/// Pay every unpaid prize place its USDC share, and its SOL share when the tournament
/// also has a SOL pool. Permissionless, like `distribute_tournament_prizes`.
///
/// Remaining accounts, two per unpaid place in place order: the winner's wallet
/// (writable) and a USDC token account the winner owns (writable).
pub fn distribute_handler<'info>(
    ctx: Context<'info, DistributeUsdcPrizes<'info>>,
    tournament_id: u64,
) -> Result<()> {
    let tournament = &mut ctx.accounts.tournament;
    require!(
        tournament.tournament_id == tournament_id,
        GameErrorCode::UnauthorizedAccess
    );
    require!(
        tournament.status == TournamentStatus::Completed,
        GameErrorCode::TournamentNotCompleted
    );
    require!(
        tournament.usdc_prize_funded && tournament.usdc_prize_pool > 0,
        GameErrorCode::UsdcPrizeNotFunded
    );
    require!(
        tournament.payout_type == PayoutType::LumpSum,
        GameErrorCode::NoPrizeToClaim
    );

    let places = ledger::places(tournament);
    let mut unpaid: Vec<(usize, Pubkey)> = Vec::with_capacity(ledger::MAX_PRIZE_PLACES);
    for (index, place) in places.iter().enumerate() {
        if let Some(winner) = place {
            if ledger::funded_place_unclaimed(tournament, index)? {
                require!(
                    !unpaid.iter().any(|(_, seen)| seen == winner),
                    GameErrorCode::InvalidRemainingAccounts
                );
                unpaid.push((index, *winner));
            }
        }
    }
    require!(
        ctx.remaining_accounts.len() == unpaid.len() * 2,
        GameErrorCode::InvalidRemainingAccounts
    );

    let mint = ctx.accounts.usdc_mint.key();
    let decimals = ctx.accounts.usdc_mint.decimals;
    let tournament_id_bytes = tournament_id.to_le_bytes();
    let bump = ctx.bumps.usdc_prize_escrow_authority;
    let escrow_seeds: &[&[&[u8]]] = &[&[TOURNAMENT_USDC_PRIZE_SEED, &tournament_id_bytes, &[bump]]];

    let mut paid = 0usize;
    for (slot, (index, winner)) in unpaid.iter().enumerate() {
        let wallet = &ctx.remaining_accounts[slot * 2];
        let destination = &ctx.remaining_accounts[slot * 2 + 1];
        require_keys_eq!(
            wallet.key(),
            *winner,
            GameErrorCode::InvalidRemainingAccounts
        );
        require!(
            destination.is_writable,
            GameErrorCode::InvalidRemainingAccounts
        );
        let token_account = Account::<TokenAccount>::try_from(destination)
            .map_err(|_| GameErrorCode::MissingTokenAccounts)?;
        require_keys_eq!(
            token_account.owner,
            *winner,
            GameErrorCode::UnauthorizedAccess
        );
        require_keys_eq!(token_account.mint, mint, GameErrorCode::InvalidMint);

        let share_bps = tournament.prize_shares[*index];
        let usdc_prize = ledger::prize_amount(tournament.usdc_prize_pool, share_bps)?;
        if usdc_prize > 0 {
            token::transfer_checked(
                CpiContext::new_with_signer(
                    Token::id(),
                    TransferChecked {
                        from: ctx.accounts.usdc_prize_escrow.to_account_info(),
                        mint: ctx.accounts.usdc_mint.to_account_info(),
                        to: destination.clone(),
                        authority: ctx.accounts.usdc_prize_escrow_authority.to_account_info(),
                    },
                    escrow_seeds,
                ),
                usdc_prize,
                decimals,
            )?;
        }

        if tournament.prize_pool > 0 {
            require!(
                wallet.is_writable && wallet.owner == &system_program::ID,
                GameErrorCode::InvalidRemainingAccounts
            );
            let sol_prize = ledger::prize_amount(tournament.prize_pool, share_bps)?;
            if sol_prize > 0 {
                crate::common::escrow::debit_program_pda(
                    &ctx.accounts.escrow_pda.to_account_info(),
                    wallet,
                    sol_prize,
                )
                .map_err(|_| GameErrorCode::InsufficientPrizeFunds)?;
            }
        }

        tournament.prizes_claimed |= ledger::place_bit(*index)?;
        paid += 1;
    }

    msg!("distribute_usdc_prizes: paid {} place(s)", paid);
    Ok(())
}

#[derive(Accounts)]
#[instruction(tournament_id: u64)]
pub struct ReturnUsdcPrizeRemainder<'info> {
    #[account(
        seeds = [TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        bump = tournament.bump
    )]
    pub tournament: Box<Account<'info, Tournament>>,
    #[account(
        seeds = [TOURNAMENT_USDC_PRIZE_SEED, &tournament_id.to_le_bytes()],
        bump
    )]
    /// CHECK: Canonical per-tournament PDA; signs the transfer out of its constrained escrow ATA.
    pub usdc_prize_escrow_authority: UncheckedAccount<'info>,
    #[account(
        mut,
        associated_token::mint = usdc_mint,
        associated_token::authority = usdc_prize_escrow_authority,
    )]
    pub usdc_prize_escrow: Box<Account<'info, TokenAccount>>,
    #[account(
        mut,
        constraint = sponsor_usdc_ata.mint == usdc_mint.key() @ GameErrorCode::InvalidMint
    )]
    pub sponsor_usdc_ata: Box<Account<'info, TokenAccount>>,
    #[account(
        constraint = tournament.usdc_prize_mint == Some(usdc_mint.key()) @ GameErrorCode::InvalidMint
    )]
    pub usdc_mint: Box<Account<'info, token::Mint>>,
    pub caller: Signer<'info>,
    #[account(address = token::ID @ GameErrorCode::UnsupportedMintExtension)]
    pub token_program: Program<'info, Token>,
}

/// Send whatever USDC is left in a finished tournament's escrow (places nobody
/// filled, rounding) back to the sponsor. Permissionless: the destination is fixed.
pub fn return_remainder_handler(
    ctx: Context<ReturnUsdcPrizeRemainder>,
    tournament_id: u64,
) -> Result<()> {
    let tournament = &ctx.accounts.tournament;
    require!(
        tournament.tournament_id == tournament_id,
        GameErrorCode::UnauthorizedAccess
    );
    // Closed means every funded place was paid (`close_tournament` checks it);
    // Cancelled means the prize itself was already refunded.
    require!(
        tournament.status == TournamentStatus::Closed
            || tournament.status == TournamentStatus::Cancelled,
        GameErrorCode::InvalidTournamentStatus
    );
    require_keys_eq!(
        ctx.accounts.sponsor_usdc_ata.owner,
        tournament
            .usdc_prize_sponsor
            .unwrap_or(tournament.authority),
        GameErrorCode::PrizeRefundRecipientMismatch
    );

    let remainder = ctx.accounts.usdc_prize_escrow.amount;
    if remainder == 0 {
        msg!("return_usdc_prize_remainder: nothing left for tournament {tournament_id}");
        return Ok(());
    }

    let tournament_id_bytes = tournament_id.to_le_bytes();
    let bump = ctx.bumps.usdc_prize_escrow_authority;
    let escrow_seeds: &[&[&[u8]]] = &[&[TOURNAMENT_USDC_PRIZE_SEED, &tournament_id_bytes, &[bump]]];
    token::transfer_checked(
        CpiContext::new_with_signer(
            Token::id(),
            TransferChecked {
                from: ctx.accounts.usdc_prize_escrow.to_account_info(),
                mint: ctx.accounts.usdc_mint.to_account_info(),
                to: ctx.accounts.sponsor_usdc_ata.to_account_info(),
                authority: ctx.accounts.usdc_prize_escrow_authority.to_account_info(),
            },
            escrow_seeds,
        ),
        remainder,
        ctx.accounts.usdc_mint.decimals,
    )?;
    msg!("return_usdc_prize_remainder: returned {remainder} to the sponsor of tournament {tournament_id}");
    Ok(())
}
