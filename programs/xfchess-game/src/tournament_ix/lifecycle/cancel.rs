use crate::common::usdc;
use crate::constants::*;
use crate::errors::GameErrorCode;
use crate::state::*;
use crate::tournament_ix::lifecycle::initialize_escrow::TournamentEscrow;
use crate::tournament_ix::shards;
use anchor_lang::prelude::*;
use anchor_spl::token::{self, Token, TokenAccount, TransferChecked};

#[derive(Accounts)]
#[instruction(tournament_id: u64)]
pub struct CancelTournament<'info> {
    #[account(
        mut,
        seeds = [TOURNAMENT_SEED, &tournament_id.to_le_bytes()],
        bump = tournament.bump,
        constraint = tournament.authority == authority.key() @ GameErrorCode::NotTournamentAuthority
    )]
    pub tournament: Box<Account<'info, Tournament>>,
    #[account(
        seeds = [TOURNAMENT_PLAYERS_SEED, &[0u8], &tournament_id.to_le_bytes()],
        bump
    )]
    pub tournament_players_shard_0: Box<Account<'info, TournamentPlayersShard>>,
    #[account(
        seeds = [TOURNAMENT_PLAYERS_SEED, &[1u8], &tournament_id.to_le_bytes()],
        bump
    )]
    pub tournament_players_shard_1: Option<Box<Account<'info, TournamentPlayersShard>>>,
    #[account(
        seeds = [TOURNAMENT_PLAYERS_SEED, &[2u8], &tournament_id.to_le_bytes()],
        bump
    )]
    pub tournament_players_shard_2: Option<Box<Account<'info, TournamentPlayersShard>>>,
    #[account(
        seeds = [TOURNAMENT_PLAYERS_SEED, &[3u8], &tournament_id.to_le_bytes()],
        bump
    )]
    pub tournament_players_shard_3: Option<Box<Account<'info, TournamentPlayersShard>>>,
    #[account(
        seeds = [TOURNAMENT_USDC_PRIZE_SEED, &tournament_id.to_le_bytes()],
        bump
    )]
    /// CHECK: Canonical per-tournament PDA used only as the token escrow ATA authority and CPI signer.
    pub usdc_prize_escrow_authority: UncheckedAccount<'info>,
    #[account(
        mut,
        associated_token::mint = usdc_mint,
        associated_token::authority = usdc_prize_escrow_authority,
    )]
    pub usdc_prize_escrow: Option<Box<Account<'info, TokenAccount>>>,
    #[account(mut)]
    pub operator_usdc_ata: Option<Box<Account<'info, TokenAccount>>>,
    pub usdc_mint: Option<Box<Account<'info, token::Mint>>>,
    #[account(
        mut,
        seeds = [TOURNAMENT_ESCROW_SEED, &tournament_id.to_le_bytes()],
        bump
    )]
    pub escrow_pda: Box<Account<'info, TournamentEscrow>>,
    #[account(
        mut,
        constraint = host_treasury.key() == tournament.host_treasury @ GameErrorCode::UnauthorizedAccess
    )]
    pub host_treasury: Signer<'info>,
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(address = token::ID @ GameErrorCode::UnsupportedMintExtension)]
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

#[event]
pub struct TournamentCancelled {
    pub tournament_id: u64,
    pub authority: Pubkey,
    pub registered_players: u32,
    pub refund_amount_per_player: u64,
    pub sol_guarantee_returned: u64,
    pub usdc_prize_returned: u64,
    pub timestamp: i64,
}

/// Gives every player their USDC entry fee back: from the event's own account before the
/// start, from the host's (who signs) after it.
///
/// Extra accounts: mint, the event's entry fee account, the host's USDC account, then one
/// USDC account per player, in registration order.
fn refund_usdc_entries<'info>(
    ctx: &Context<'info, CancelTournament<'info>>,
    tournament_id: u64,
    players: &[Pubkey],
) -> Result<()> {
    let [mint, entry_usdc, host_usdc, player_accounts @ ..] = ctx.remaining_accounts else {
        return err!(GameErrorCode::MissingTokenAccounts);
    };
    require!(
        player_accounts.len() == players.len(),
        GameErrorCode::InvalidRemainingAccounts
    );
    let tournament = &ctx.accounts.tournament;
    let payees = players.iter().zip(player_accounts);

    if tournament.status == TournamentStatus::Active {
        for (player, account) in payees {
            usdc::pay_from_wallet(
                mint,
                host_usdc,
                account,
                player,
                &ctx.accounts.host_treasury,
                tournament.entry_fee,
            )?;
        }
        return Ok(());
    }

    let id = tournament_id.to_le_bytes();
    let bump = [ctx.bumps.escrow_pda];
    let seeds = [TOURNAMENT_ESCROW_SEED, &id, &bump];
    let entries = usdc::Escrow::new(
        mint,
        entry_usdc,
        &ctx.accounts.token_program,
        ctx.accounts.escrow_pda.to_account_info(),
        &seeds,
    )?;
    let owed = tournament
        .entry_fee
        .checked_mul(players.len() as u64)
        .ok_or(GameErrorCode::Overflow)?;
    require!(
        entries.balance()? >= owed,
        GameErrorCode::InsufficientTreasuryForRefund
    );
    for (player, account) in payees {
        entries.pay(account, player, tournament.entry_fee)?;
    }
    entries.close(
        host_usdc,
        &tournament.host_treasury,
        &ctx.accounts.authority,
    )
}

pub fn handler<'info>(
    ctx: Context<'info, CancelTournament<'info>>,
    tournament_id: u64,
) -> Result<()> {
    require!(
        ctx.accounts.tournament.status == TournamentStatus::Registration
            || ctx.accounts.tournament.status == TournamentStatus::Active,
        GameErrorCode::TournamentNotActive
    );

    let tournament = &ctx.accounts.tournament;
    let refund_amount = tournament.entry_fee;
    let refund_from_escrow = tournament.status == TournamentStatus::Registration;
    let sol_guarantee = tournament.prize_pool;

    let shard_slots = [
        Some(ctx.accounts.tournament_players_shard_0.as_ref().as_ref()),
        ctx.accounts
            .tournament_players_shard_1
            .as_deref()
            .map(|s| s.as_ref()),
        ctx.accounts
            .tournament_players_shard_2
            .as_deref()
            .map(|s| s.as_ref()),
        ctx.accounts
            .tournament_players_shard_3
            .as_deref()
            .map(|s| s.as_ref()),
    ];
    let required = shards::required_shards(tournament.max_players) as usize;
    require!(
        shard_slots[..required].iter().all(Option::is_some),
        GameErrorCode::InvalidTournamentStatus
    );
    let shard_refs: Vec<&TournamentPlayersShard> = shard_slots.into_iter().flatten().collect();
    let all_players: Vec<Pubkey> = shards::collect_players(&shard_refs)?
        .into_iter()
        .map(|(player, _)| player)
        .collect();
    let registered = all_players.len();
    require!(
        registered == tournament.num_registered_players as usize,
        GameErrorCode::InvalidTournamentStatus
    );
    let mut seen_players = std::collections::HashSet::new();
    for player_key in all_players.iter() {
        require!(
            seen_players.insert(player_key),
            GameErrorCode::DuplicatePlayerAccount
        );
    }

    if tournament.usdc_prize_mint.is_some() && tournament.usdc_prize_funded {
        let usdc_prize_escrow = ctx
            .accounts
            .usdc_prize_escrow
            .as_ref()
            .ok_or(GameErrorCode::MissingTokenAccounts)?;
        let operator_usdc_ata = ctx
            .accounts
            .operator_usdc_ata
            .as_ref()
            .ok_or(GameErrorCode::MissingTokenAccounts)?;
        let usdc_mint = ctx
            .accounts
            .usdc_mint
            .as_ref()
            .ok_or(GameErrorCode::MissingTokenAccounts)?;

        require_keys_eq!(
            usdc_mint.key(),
            tournament
                .usdc_prize_mint
                .ok_or(GameErrorCode::InvalidMint)?,
            GameErrorCode::InvalidMint
        );
        require_keys_eq!(
            operator_usdc_ata.mint,
            usdc_mint.key(),
            GameErrorCode::InvalidMint
        );
        // The prize goes back to whoever funded it. Tournaments funded before
        // the sponsor was recorded were funded by the authority.
        require_keys_eq!(
            operator_usdc_ata.owner,
            tournament
                .usdc_prize_sponsor
                .unwrap_or(tournament.authority),
            GameErrorCode::PrizeRefundRecipientMismatch
        );

        let usdc_balance = usdc_prize_escrow.amount;

        if usdc_balance > 0 {
            let tournament_id_bytes = tournament_id.to_le_bytes();
            let bump = ctx.bumps.usdc_prize_escrow_authority;
            let escrow_seeds: &[&[&[u8]]] =
                &[&[TOURNAMENT_USDC_PRIZE_SEED, &tournament_id_bytes, &[bump]]];

            token::transfer_checked(
                CpiContext::new_with_signer(
                    Token::id(),
                    TransferChecked {
                        from: usdc_prize_escrow.to_account_info(),
                        mint: usdc_mint.to_account_info(),
                        to: operator_usdc_ata.to_account_info(),
                        authority: ctx.accounts.usdc_prize_escrow_authority.to_account_info(),
                    },
                    escrow_seeds,
                ),
                usdc_balance,
                usdc_mint.decimals,
            )?;
        }
    }

    if refund_amount > 0 && tournament.entry_fee_in_usdc {
        refund_usdc_entries(&ctx, tournament_id, &all_players)?;
    } else if refund_amount > 0 && registered > 0 {
        require!(
            ctx.remaining_accounts.len() == registered,
            GameErrorCode::InvalidRemainingAccounts
        );

        let total_refund = refund_amount
            .checked_mul(registered as u64)
            .ok_or(GameErrorCode::Overflow)?;
        let refund_source_balance = if refund_from_escrow {
            ctx.accounts.escrow_pda.to_account_info().lamports()
        } else {
            ctx.accounts.host_treasury.lamports()
        };
        require!(
            refund_source_balance >= total_refund,
            GameErrorCode::InsufficientTreasuryForRefund
        );

        for (i, &player_key) in all_players.iter().take(registered).enumerate() {
            let player_wallet = &ctx.remaining_accounts[i];
            require_keys_eq!(
                player_wallet.key(),
                player_key,
                GameErrorCode::InvalidRemainingAccounts
            );
            require!(
                player_wallet.is_writable && player_wallet.owner == &system_program::ID,
                GameErrorCode::InvalidRemainingAccounts
            );

            if refund_from_escrow {
                crate::common::escrow::debit_program_pda(
                    &ctx.accounts.escrow_pda.to_account_info(),
                    player_wallet,
                    refund_amount,
                )
                .map_err(|_| GameErrorCode::InsufficientTreasuryForRefund)?;
            } else {
                anchor_lang::system_program::transfer(
                    CpiContext::new(
                        System::id(),
                        anchor_lang::system_program::Transfer {
                            from: ctx.accounts.host_treasury.to_account_info(),
                            to: player_wallet.to_account_info(),
                        },
                    ),
                    refund_amount,
                )?;
            }
        }
    }

    if sol_guarantee > 0 {
        crate::common::escrow::debit_program_pda(
            &ctx.accounts.escrow_pda.to_account_info(),
            &ctx.accounts.host_treasury.to_account_info(),
            sol_guarantee,
        )?;
    }

    let usdc_prize_returned = ctx
        .accounts
        .usdc_prize_escrow
        .as_ref()
        .map(|a| a.amount)
        .unwrap_or(0);

    ctx.accounts.tournament.status = TournamentStatus::Cancelled;
    ctx.accounts.tournament.usdc_prize_funded = false;
    ctx.accounts.tournament.prize_pool = 0;

    emit!(TournamentCancelled {
        tournament_id,
        authority: ctx.accounts.authority.key(),
        registered_players: registered as u32,
        refund_amount_per_player: refund_amount,
        sol_guarantee_returned: sol_guarantee,
        usdc_prize_returned,
        timestamp: Clock::get()?.unix_timestamp,
    });

    Ok(())
}
