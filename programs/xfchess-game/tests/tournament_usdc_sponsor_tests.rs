//! Sponsored USDC prizes: who may fund, where a cancelled or unawarded prize goes,
//! the registration gate, and the automatic USDC payout.

#[path = "common/agave.rs"]
pub mod agave;
use anyhow::Context as _;
pub mod common;

use crate::agave::{ProgramTestBanksClientExt, ProgramTestContext};
use anchor_lang::solana_program::{program_option::COption, program_pack::Pack};
use anchor_lang::{AccountDeserialize, InstructionData, Space, ToAccountMetas};
use anchor_spl::token::spl_token::state::{Account as TokenAccount, AccountState, Mint};
use common::*;
use solana_sdk::{
    account::{Account, AccountSharedData},
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
    signature::{Keypair, Signer},
};
use xfchess_game::errors::GameErrorCode;
use xfchess_game::state::{PlayerProfile, Tournament, TournamentPlayersShard, TournamentStatus};
use xfchess_game::tournament_ix::lifecycle::initialize_escrow::TournamentEscrow;

const TID: u64 = 91;
const PRIZE: u64 = 500_000_000; // 500 USDC at 6 decimals

fn pda(seed: &[u8]) -> Pubkey {
    Pubkey::find_program_address(&[seed, &TID.to_le_bytes()], &xfchess_game::ID).0
}

fn shard0_pda() -> Pubkey {
    Pubkey::find_program_address(
        &[b"tourney_players", &[0u8], &TID.to_le_bytes()],
        &xfchess_game::ID,
    )
    .0
}

fn token_escrow(mint: &Pubkey) -> Pubkey {
    anchor_spl::associated_token::get_associated_token_address(&pda(b"t_usdc_prize"), mint)
}

fn token_account(mint: Pubkey, owner: Pubkey, amount: u64) -> anyhow::Result<Account> {
    let mut data = vec![0; TokenAccount::LEN];
    TokenAccount::pack(
        TokenAccount {
            mint,
            owner,
            amount,
            delegate: COption::None,
            state: AccountState::Initialized,
            is_native: COption::None,
            delegated_amount: 0,
            close_authority: COption::None,
        },
        &mut data,
    )?;
    Ok(Account {
        lamports: 10_000_000,
        data,
        owner: anchor_spl::token::ID,
        executable: false,
        rent_epoch: 0,
    })
}

fn mint_account(supply: u64) -> anyhow::Result<Account> {
    let mut data = vec![0; Mint::LEN];
    Mint::pack(
        Mint {
            mint_authority: COption::None,
            supply,
            decimals: 6,
            is_initialized: true,
            freeze_authority: COption::None,
        },
        &mut data,
    )?;
    Ok(Account {
        lamports: 10_000_000,
        data,
        owner: anchor_spl::token::ID,
        executable: false,
        rent_epoch: 0,
    })
}

/// A tournament with a USDC prize mint, built from zeroed bytes so every optional
/// field starts empty.
fn tournament(
    authority: Pubkey,
    host: Pubkey,
    mint: Pubkey,
    status: TournamentStatus,
) -> anyhow::Result<Tournament> {
    let mut t =
        Tournament::try_deserialize_unchecked(&mut &vec![0u8; 8 + Tournament::INIT_SPACE][..])
            .context("zeroed tournament")?;
    t.tournament_id = TID;
    t.authority = authority;
    t.host_treasury = host;
    t.bump =
        Pubkey::find_program_address(&[b"tournament", &TID.to_le_bytes()], &xfchess_game::ID).1;
    t.status = status;
    t.max_players = 2;
    t.elo_max = u32::MAX;
    t.usdc_prize_mint = Some(mint);
    Ok(t)
}

fn shard0(players: Vec<Pubkey>) -> anyhow::Result<Account> {
    program_account(
        &TournamentPlayersShard {
            tournament_id: TID,
            shard_id: 0,
            player_elos: vec![1200; players.len()],
            players,
            swiss_standings: Vec::new(),
        },
        8 + TournamentPlayersShard::space_for(),
    )
}

async fn fetch_tournament(ctx: &mut ProgramTestContext) -> anyhow::Result<Tournament> {
    let account = ctx
        .banks_client
        .get_account(pda(b"tournament"))
        .await?
        .context("tournament account")?;
    Ok(Tournament::try_deserialize(&mut &account.data[..])?)
}

async fn token_balance(ctx: &mut ProgramTestContext, address: Pubkey) -> anyhow::Result<u64> {
    let account = ctx
        .banks_client
        .get_account(address)
        .await?
        .context("token account")?;
    Ok(TokenAccount::unpack(&account.data)?.amount)
}

async fn fresh_blockhash(ctx: &mut ProgramTestContext) -> anyhow::Result<()> {
    ctx.last_blockhash = ctx
        .banks_client
        .get_new_latest_blockhash(&ctx.last_blockhash)
        .await?;
    Ok(())
}

fn set_sponsor_ix(authority: Pubkey, sponsor: Pubkey) -> Instruction {
    Instruction {
        program_id: xfchess_game::ID,
        accounts: xfchess_game::__client_accounts_set_usdc_prize_sponsor::SetUsdcPrizeSponsor {
            tournament: pda(b"tournament"),
            authority,
        }
        .to_account_metas(None),
        data: xfchess_game::instruction::SetUsdcPrizeSponsor {
            tournament_id: TID,
            sponsor,
        }
        .data(),
    }
}

fn fund_ix(funder: Pubkey, funder_ata: Pubkey, mint: Pubkey, amount: u64) -> Instruction {
    Instruction {
        program_id: xfchess_game::ID,
        accounts: xfchess_game::__client_accounts_fund_usdc_prize::FundUsdcPrize {
            tournament: pda(b"tournament"),
            usdc_prize_escrow_authority: pda(b"t_usdc_prize"),
            usdc_prize_escrow: token_escrow(&mint),
            operator_usdc_ata: funder_ata,
            usdc_mint: mint,
            operator: funder,
            token_program: anchor_spl::token::ID,
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None),
        data: xfchess_game::instruction::FundUsdcPrize {
            tournament_id: TID,
            amount,
        }
        .data(),
    }
}

fn cancel_ix(authority: Pubkey, host: Pubkey, mint: Pubkey, refund_to: Pubkey) -> Instruction {
    Instruction {
        program_id: xfchess_game::ID,
        accounts: xfchess_game::__client_accounts_cancel_tournament::CancelTournament {
            tournament: pda(b"tournament"),
            tournament_players_shard_0: shard0_pda(),
            tournament_players_shard_1: None,
            tournament_players_shard_2: None,
            tournament_players_shard_3: None,
            usdc_prize_escrow_authority: pda(b"t_usdc_prize"),
            usdc_prize_escrow: Some(token_escrow(&mint)),
            operator_usdc_ata: Some(refund_to),
            usdc_mint: Some(mint),
            escrow_pda: pda(b"t_escrow"),
            host_treasury: host,
            authority,
            token_program: anchor_spl::token::ID,
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None),
        data: xfchess_game::instruction::CancelTournament { tournament_id: TID }.data(),
    }
}

fn distribute_ix(cranker: Pubkey, mint: Pubkey, payees: &[(Pubkey, Pubkey)]) -> Instruction {
    let mut accounts =
        xfchess_game::__client_accounts_distribute_usdc_prizes::DistributeUsdcPrizes {
            tournament: pda(b"tournament"),
            escrow_pda: pda(b"t_escrow"),
            usdc_prize_escrow_authority: pda(b"t_usdc_prize"),
            usdc_prize_escrow: token_escrow(&mint),
            usdc_mint: mint,
            cranker,
            token_program: anchor_spl::token::ID,
        }
        .to_account_metas(None);
    for (wallet, ata) in payees {
        accounts.push(AccountMeta::new(*wallet, false));
        accounts.push(AccountMeta::new(*ata, false));
    }
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data: xfchess_game::instruction::DistributeUsdcPrizes { tournament_id: TID }.data(),
    }
}

fn remainder_ix(caller: Pubkey, mint: Pubkey, destination: Pubkey) -> Instruction {
    Instruction {
        program_id: xfchess_game::ID,
        accounts:
            xfchess_game::__client_accounts_return_usdc_prize_remainder::ReturnUsdcPrizeRemainder {
                tournament: pda(b"tournament"),
                usdc_prize_escrow_authority: pda(b"t_usdc_prize"),
                usdc_prize_escrow: token_escrow(&mint),
                sponsor_usdc_ata: destination,
                usdc_mint: mint,
                caller,
                token_program: anchor_spl::token::ID,
            }
            .to_account_metas(None),
        data: xfchess_game::instruction::ReturnUsdcPrizeRemainder { tournament_id: TID }.data(),
    }
}

#[tokio::test]
async fn only_the_authority_or_its_named_sponsor_funds_the_usdc_prize() -> anyhow::Result<()> {
    let authority = Keypair::new();
    let sponsor = Keypair::new();
    let stranger = Keypair::new();
    let mint = Pubkey::new_unique();
    let sponsor_ata = Pubkey::new_unique();
    let stranger_ata = Pubkey::new_unique();
    let t = tournament(
        authority.pubkey(),
        Pubkey::new_unique(),
        mint,
        TournamentStatus::Registration,
    )?;
    let mut ctx = start(vec![
        (
            pda(b"tournament"),
            program_account(&t, 8 + Tournament::INIT_SPACE)?,
        ),
        (mint, mint_account(2 * PRIZE)?),
        (
            token_escrow(&mint),
            token_account(mint, pda(b"t_usdc_prize"), 0)?,
        ),
        (sponsor_ata, token_account(mint, sponsor.pubkey(), PRIZE)?),
        (stranger_ata, token_account(mint, stranger.pubkey(), PRIZE)?),
        (authority.pubkey(), system_account(1_000_000_000)),
        (sponsor.pubkey(), system_account(1_000_000_000)),
        (stranger.pubkey(), system_account(1_000_000_000)),
    ])
    .await;

    // Funding happens once: an outsider locking in a tiny prize would block the real one.
    let err = send(
        &mut ctx,
        fund_ix(stranger.pubkey(), stranger_ata, mint, 1),
        &[&stranger],
    )
    .await
    .err()
    .context("a stranger must not fund the prize")?;
    assert_eq!(custom_code(&err), Some(ec(GameErrorCode::NotPrizeSponsor)));

    let err = send(
        &mut ctx,
        set_sponsor_ix(stranger.pubkey(), stranger.pubkey()),
        &[&stranger],
    )
    .await
    .err()
    .context("only the authority names the sponsor")?;
    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::NotTournamentAuthority))
    );

    send(
        &mut ctx,
        set_sponsor_ix(authority.pubkey(), sponsor.pubkey()),
        &[&authority],
    )
    .await
    .context("the authority names the sponsor")?;
    send(
        &mut ctx,
        fund_ix(sponsor.pubkey(), sponsor_ata, mint, PRIZE),
        &[&sponsor],
    )
    .await
    .context("the named sponsor funds the prize")?;

    let funded = fetch_tournament(&mut ctx).await?;
    assert!(funded.usdc_prize_funded);
    assert_eq!(funded.usdc_prize_pool, PRIZE);
    assert_eq!(funded.usdc_prize_sponsor, Some(sponsor.pubkey()));
    assert_eq!(token_balance(&mut ctx, token_escrow(&mint)).await?, PRIZE);
    assert_eq!(token_balance(&mut ctx, sponsor_ata).await?, 0);

    fresh_blockhash(&mut ctx).await?;
    let err = send(
        &mut ctx,
        set_sponsor_ix(authority.pubkey(), stranger.pubkey()),
        &[&authority],
    )
    .await
    .err()
    .context("the sponsor is fixed once the prize is funded")?;
    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::PrizeAlreadyFunded))
    );
    Ok(())
}

#[tokio::test]
async fn a_cancelled_tournament_refunds_the_sponsor_not_the_authority() -> anyhow::Result<()> {
    let authority = Keypair::new();
    let host = Keypair::new();
    let sponsor = Pubkey::new_unique();
    let mint = Pubkey::new_unique();
    let authority_ata = Pubkey::new_unique();
    let sponsor_ata = Pubkey::new_unique();
    let mut t = tournament(
        authority.pubkey(),
        host.pubkey(),
        mint,
        TournamentStatus::Registration,
    )?;
    t.usdc_prize_funded = true;
    t.usdc_prize_pool = PRIZE;
    t.usdc_prize_sponsor = Some(sponsor);
    let mut ctx = start(vec![
        (
            pda(b"tournament"),
            program_account(&t, 8 + Tournament::INIT_SPACE)?,
        ),
        (pda(b"t_escrow"), program_account(&TournamentEscrow {}, 8)?),
        (shard0_pda(), shard0(Vec::new())?),
        (mint, mint_account(PRIZE)?),
        (
            token_escrow(&mint),
            token_account(mint, pda(b"t_usdc_prize"), PRIZE)?,
        ),
        (authority_ata, token_account(mint, authority.pubkey(), 0)?),
        (sponsor_ata, token_account(mint, sponsor, 0)?),
        (authority.pubkey(), system_account(1_000_000_000)),
        (host.pubkey(), system_account(1_000_000_000)),
    ])
    .await;

    let err = send(
        &mut ctx,
        cancel_ix(authority.pubkey(), host.pubkey(), mint, authority_ata),
        &[&authority, &host],
    )
    .await
    .err()
    .context("the authority must not receive a sponsor's prize")?;
    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::PrizeRefundRecipientMismatch))
    );
    assert_eq!(token_balance(&mut ctx, token_escrow(&mint)).await?, PRIZE);

    fresh_blockhash(&mut ctx).await?;
    send(
        &mut ctx,
        cancel_ix(authority.pubkey(), host.pubkey(), mint, sponsor_ata),
        &[&authority, &host],
    )
    .await
    .context("cancel refunds the sponsor")?;
    assert_eq!(token_balance(&mut ctx, sponsor_ata).await?, PRIZE);
    assert_eq!(token_balance(&mut ctx, token_escrow(&mint)).await?, 0);
    assert_eq!(
        fetch_tournament(&mut ctx).await?.status,
        TournamentStatus::Cancelled
    );
    Ok(())
}

#[tokio::test]
async fn registration_waits_for_the_usdc_prize() -> anyhow::Result<()> {
    let mint = Pubkey::new_unique();
    let host = Pubkey::new_unique();
    let t = tournament(
        Pubkey::new_unique(),
        host,
        mint,
        TournamentStatus::Registration,
    )?;
    let mut ctx = start(vec![
        (
            pda(b"tournament"),
            program_account(&t, 8 + Tournament::INIT_SPACE)?,
        ),
        (pda(b"t_escrow"), program_account(&TournamentEscrow {}, 8)?),
        (shard0_pda(), shard0(Vec::new())?),
        (host, system_account(1_000_000_000)),
    ])
    .await;
    let player = ctx.payer.pubkey();
    ctx.set_account(
        &profile_pda(&player).0,
        &AccountSharedData::from(program_account(
            &PlayerProfile {
                authority: player,
                elo_rating: 120_000,
                elo_blitz: 120_000,
                ..Default::default()
            },
            8 + PlayerProfile::INIT_SPACE,
        )?),
    );
    let register = Instruction {
        program_id: xfchess_game::ID,
        accounts: xfchess_game::__client_accounts_register_player::RegisterPlayer {
            tournament: pda(b"tournament"),
            player_profile: profile_pda(&player).0,
            player,
            escrow_pda: pda(b"t_escrow"),
            tournament_players_shard_0: shard0_pda(),
            tournament_players_shard_1: None,
            tournament_players_shard_2: None,
            tournament_players_shard_3: None,
            host_treasury: host,
            system_program: solana_system_interface::program::ID,
            pass_binding: pda(b"t_pass"),
            pass_mint: None,
            player_pass_account: None,
            token_program_2022: None,
        }
        .to_account_metas(None),
        data: xfchess_game::instruction::RegisterPlayer { tournament_id: TID }.data(),
    };
    let err = send(&mut ctx, register, &[])
        .await
        .err()
        .context("nobody enters before the advertised prize is locked")?;
    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::UsdcPrizeNotFunded))
    );
    assert_eq!(fetch_tournament(&mut ctx).await?.num_registered_players, 0);
    Ok(())
}

#[tokio::test]
async fn usdc_prizes_are_paid_automatically_and_only_once() -> anyhow::Result<()> {
    let mint = Pubkey::new_unique();
    let first = Pubkey::new_unique();
    let second = Pubkey::new_unique();
    let first_ata = Pubkey::new_unique();
    let second_ata = Pubkey::new_unique();
    let someone_elses_ata = Pubkey::new_unique();
    let sol_pool = 2_000_000;
    let mut t = tournament(
        Pubkey::new_unique(),
        Pubkey::new_unique(),
        mint,
        TournamentStatus::Completed,
    )?;
    t.winner = Some(first);
    t.second_place = Some(second);
    t.prize_shares = [6000, 4000, 0, 0, 0, 0, 0, 0, 0, 0];
    t.usdc_prize_funded = true;
    t.usdc_prize_pool = PRIZE;
    t.prize_pool = sol_pool;
    let mut ctx = start(vec![
        (
            pda(b"tournament"),
            program_account(&t, 8 + Tournament::INIT_SPACE)?,
        ),
        (pda(b"t_escrow"), program_account(&TournamentEscrow {}, 8)?),
        (mint, mint_account(PRIZE)?),
        (
            token_escrow(&mint),
            token_account(mint, pda(b"t_usdc_prize"), PRIZE)?,
        ),
        (first, system_account(1_000_000)),
        (second, system_account(1_000_000)),
        (first_ata, token_account(mint, first, 0)?),
        (second_ata, token_account(mint, second, 0)?),
        (
            someone_elses_ata,
            token_account(mint, Pubkey::new_unique(), 0)?,
        ),
    ])
    .await;
    let cranker = ctx.payer.pubkey();

    let err = send(
        &mut ctx,
        distribute_ix(
            cranker,
            mint,
            &[(first, first_ata), (second, someone_elses_ata)],
        ),
        &[],
    )
    .await
    .err()
    .context("a prize must only reach the winner's own token account")?;
    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::UnauthorizedAccess))
    );

    let payees = [(first, first_ata), (second, second_ata)];
    send(&mut ctx, distribute_ix(cranker, mint, &payees), &[])
        .await
        .context("the crank pays both places")?;
    assert_eq!(token_balance(&mut ctx, first_ata).await?, PRIZE * 6 / 10);
    assert_eq!(token_balance(&mut ctx, second_ata).await?, PRIZE * 4 / 10);
    assert_eq!(token_balance(&mut ctx, token_escrow(&mint)).await?, 0);
    assert_eq!(
        ctx.banks_client.get_balance(first).await?,
        1_000_000 + sol_pool * 6 / 10
    );
    assert_eq!(
        ctx.banks_client.get_balance(second).await?,
        1_000_000 + sol_pool * 4 / 10
    );
    assert_eq!(fetch_tournament(&mut ctx).await?.prizes_claimed, 0b11);

    fresh_blockhash(&mut ctx).await?;
    let err = send(&mut ctx, distribute_ix(cranker, mint, &payees), &[])
        .await
        .err()
        .context("paid places are not paid again")?;
    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::InvalidRemainingAccounts))
    );
    Ok(())
}

#[tokio::test]
async fn an_unawarded_remainder_goes_back_to_the_sponsor_once_finished() -> anyhow::Result<()> {
    let mint = Pubkey::new_unique();
    let sponsor = Pubkey::new_unique();
    let sponsor_ata = Pubkey::new_unique();
    let authority_ata = Pubkey::new_unique();
    let authority = Pubkey::new_unique();
    let left = 7;
    let mut t = tournament(
        authority,
        Pubkey::new_unique(),
        mint,
        TournamentStatus::Completed,
    )?;
    t.usdc_prize_funded = true;
    t.usdc_prize_pool = PRIZE;
    t.usdc_prize_sponsor = Some(sponsor);
    let accounts = |t: &Tournament| -> anyhow::Result<Vec<(Pubkey, Account)>> {
        Ok(vec![
            (
                pda(b"tournament"),
                program_account(t, 8 + Tournament::INIT_SPACE)?,
            ),
            (mint, mint_account(PRIZE)?),
            (
                token_escrow(&mint),
                token_account(mint, pda(b"t_usdc_prize"), left)?,
            ),
            (sponsor_ata, token_account(mint, sponsor, 0)?),
            (authority_ata, token_account(mint, authority, 0)?),
        ])
    };

    // Completed is not finished: winners may still be owed their shares.
    let mut ctx = start(accounts(&t)?).await;
    let caller = ctx.payer.pubkey();
    let err = send(&mut ctx, remainder_ix(caller, mint, sponsor_ata), &[])
        .await
        .err()
        .context("no remainder before the tournament is closed")?;
    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::InvalidTournamentStatus))
    );

    t.status = TournamentStatus::Closed;
    let mut ctx = start(accounts(&t)?).await;
    let caller = ctx.payer.pubkey();
    let err = send(&mut ctx, remainder_ix(caller, mint, authority_ata), &[])
        .await
        .err()
        .context("the remainder belongs to the sponsor")?;
    assert_eq!(
        custom_code(&err),
        Some(ec(GameErrorCode::PrizeRefundRecipientMismatch))
    );

    fresh_blockhash(&mut ctx).await?;
    send(&mut ctx, remainder_ix(caller, mint, sponsor_ata), &[])
        .await
        .context("anyone may return the remainder to the sponsor")?;
    assert_eq!(token_balance(&mut ctx, sponsor_ata).await?, left);
    assert_eq!(token_balance(&mut ctx, token_escrow(&mint)).await?, 0);
    Ok(())
}
