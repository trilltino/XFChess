use crate::constants::*;
use crate::errors::GameErrorCode;
use anchor_lang::prelude::*;
use anchor_lang::system_program::{self, Transfer};
use anchor_spl::token::{Mint, Token, TokenAccount};

#[event]
pub struct TreasuryWithdrawn {
    pub authority: Pubkey,
    pub destination: Pubkey,
    pub amount: u64,
    pub remaining: u64,
}

#[derive(Accounts)]
#[instruction(amount: u64)]
pub struct WithdrawTreasury<'info> {
    #[account(mut, seeds = [TREASURY_VAULT_SEED], bump)]
    pub treasury_vault: SystemAccount<'info>,
    #[account(
        mut,
        address = crate::constants::treasury_authority::ID @ GameErrorCode::UnauthorizedAccess
    )]
    pub authority: Signer<'info>,
    #[account(mut)]
    pub destination: SystemAccount<'info>,
    pub system_program: Program<'info, System>,
}

pub fn handler(ctx: Context<WithdrawTreasury>, amount: u64) -> Result<()> {
    require!(amount > 0, GameErrorCode::InvalidArgument);

    let vault = &ctx.accounts.treasury_vault;
    let rent_min = Rent::get()?.minimum_balance(vault.data_len());
    let remaining = vault
        .lamports()
        .checked_sub(amount)
        .ok_or(GameErrorCode::InsufficientFunds)?;
    require!(remaining >= rent_min, GameErrorCode::InsufficientFunds);

    let bump = ctx.bumps.treasury_vault;
    let signer: &[&[&[u8]]] = &[&[TREASURY_VAULT_SEED, &[bump]]];
    system_program::transfer(
        CpiContext::new_with_signer(
            System::id(),
            Transfer {
                from: ctx.accounts.treasury_vault.to_account_info(),
                to: ctx.accounts.destination.to_account_info(),
            },
            signer,
        ),
        amount,
    )?;

    emit!(TreasuryWithdrawn {
        authority: ctx.accounts.authority.key(),
        destination: ctx.accounts.destination.key(),
        amount,
        remaining,
    });
    Ok(())
}

#[event]
pub struct TreasuryUsdcWithdrawn {
    pub authority: Pubkey,
    pub destination: Pubkey,
    pub amount: u64,
    pub remaining: u64,
}

#[derive(Accounts)]
#[instruction(amount: u64)]
pub struct WithdrawTreasuryUsdc<'info> {
    #[account(seeds = [TREASURY_VAULT_SEED], bump)]
    pub treasury_vault: SystemAccount<'info>,
    #[account(
        mut,
        associated_token::mint = usdc_mint,
        associated_token::authority = treasury_vault,
    )]
    pub treasury_usdc: Account<'info, TokenAccount>,
    #[account(
        address = crate::constants::treasury_authority::ID @ GameErrorCode::UnauthorizedAccess
    )]
    pub authority: Signer<'info>,
    #[account(mut, token::mint = usdc_mint)]
    pub destination: Account<'info, TokenAccount>,
    #[account(address = USDC_MINT @ GameErrorCode::InvalidMint)]
    pub usdc_mint: Account<'info, Mint>,
    pub token_program: Program<'info, Token>,
}

pub fn usdc_handler(ctx: Context<WithdrawTreasuryUsdc>, amount: u64) -> Result<()> {
    require!(amount > 0, GameErrorCode::InvalidArgument);
    let remaining = ctx
        .accounts
        .treasury_usdc
        .amount
        .checked_sub(amount)
        .ok_or(GameErrorCode::InsufficientFunds)?;
    let bump = [ctx.bumps.treasury_vault];
    let seeds = [TREASURY_VAULT_SEED, &bump];
    crate::common::usdc::Escrow::new(
        &ctx.accounts.usdc_mint.to_account_info(),
        &ctx.accounts.treasury_usdc.to_account_info(),
        &ctx.accounts.token_program,
        ctx.accounts.treasury_vault.to_account_info(),
        &seeds,
    )?
    .pay(
        &ctx.accounts.destination.to_account_info(),
        &ctx.accounts.destination.owner,
        amount,
    )?;
    emit!(TreasuryUsdcWithdrawn {
        authority: ctx.accounts.authority.key(),
        destination: ctx.accounts.destination.key(),
        amount,
        remaining,
    });
    Ok(())
}
