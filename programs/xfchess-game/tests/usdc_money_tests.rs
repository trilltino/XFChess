//! Every way a USDC stake, bond, deposit or entry fee can end. Each case checks who was
//! paid, that no USDC appeared or vanished, and that an emptied escrow is closed with its
//! deposit returned to whoever paid it.
#[path = "common/agave.rs"]
pub mod agave;
use anyhow::Context as _;
pub mod common;

use agave::ProgramTestContext;
use anchor_lang::{AccountDeserialize, InstructionData, Space, ToAccountMetas};
use common::*;
use solana_sdk::{
    account::{Account, AccountSharedData},
    clock::Clock,
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
    signature::Keypair,
    signer::Signer,
};
use xfchess_game::constants::{DISPUTE_BOND_UNITS, DISPUTE_TTL_SECS, USDC_MINT};
use xfchess_game::errors::GameErrorCode as E;
use xfchess_game::state::*;
use xfchess_game::tournament_ix::lifecycle::initialize_escrow::TournamentEscrow;

const USDC: u64 = 1_000_000;
const STAKE: u64 = 10 * USDC;
const FEE: u64 = 250_000;
const START: u64 = 100 * USDC;
/// What the fixtures keep in every token account as its deposit.
const DEPOSIT: u64 = 10_000_000;
const DAY: i64 = 86_400;
const ID: u64 = 80_001;

fn pda(seeds: &[&[u8]]) -> Pubkey {
    Pubkey::find_program_address(seeds, &xfchess_game::ID).0
}

fn id_pda(seed: &[u8]) -> Pubkey {
    pda(&[seed, &ID.to_le_bytes()])
}

fn treasury() -> Pubkey {
    pda(&[b"treasury_vault"])
}

fn ix(accounts: Vec<AccountMeta>, data: Vec<u8>) -> Instruction {
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data,
    }
}

fn code(result: Result<(), solana_sdk::transaction::TransactionError>) -> Option<u32> {
    result.err().as_ref().and_then(custom_code)
}

async fn lamports(ctx: &mut ProgramTestContext, key: Pubkey) -> anyhow::Result<u64> {
    Ok(ctx.banks_client.get_balance(key).await?)
}

/// Without this an identical transaction would only be answered from the bank's cache.
async fn next_blockhash(ctx: &mut ProgramTestContext) -> anyhow::Result<()> {
    ctx.last_blockhash = ctx.get_new_latest_blockhash().await?;
    Ok(())
}

async fn bank_time() -> anyhow::Result<i64> {
    let ctx = start(vec![]).await;
    let clock: Clock = ctx.banks_client.get_sysvar().await?;
    Ok(clock.unix_timestamp)
}

struct Table {
    white: Keypair,
    black: Keypair,
    review: Keypair,
    fee_payer: Pubkey,
    now: i64,
}

impl Table {
    async fn new() -> anyhow::Result<Self> {
        Ok(Self {
            white: Keypair::new(),
            black: Keypair::new(),
            review: Keypair::new(),
            fee_payer: Pubkey::new_unique(),
            now: bank_time().await?,
        })
    }

    fn game(&self, status: GameStatus, result: GameResult, at: i64) -> Game {
        Game {
            game_id: ID,
            white: self.white.pubkey(),
            black: self.black.pubkey(),
            status,
            last_move_timestamp: at,
            // Would be charged to a SOL game; a USDC game must ignore it.
            fees_advanced: 1_000_000,
            fee_payer: self.fee_payer,
            result,
            board_state: start_board(),
            move_count: 40,
            halfmove_clock: 0,
            turn: 41,
            created_at: at,
            updated_at: at,
            wager_amount: STAKE,
            wager_token: Some(USDC_MINT),
            game_type: GameType::PvP,
            match_type: MatchType::Rated,
            country_fee: FEE,
            base_time_seconds: 300,
            increment_seconds: 0,
            bump: game_pda(ID).1,
            is_delegated: false,
            tournament_id: None,
            nonce: 0,
            draw_offered_by: None,
        }
    }

    fn won(&self, status: GameStatus) -> Game {
        let at = self.now - DAY - 60;
        self.game(status, GameResult::Winner(self.white.pubkey()), at)
    }

    /// The bank with this game and `escrow_units` in its USDC escrow.
    async fn start(
        &self,
        game: &Game,
        escrow_units: u64,
        extra: Vec<(Pubkey, Account)>,
    ) -> anyhow::Result<ProgramTestContext> {
        let mut accounts = vec![
            (game_pda(ID).0, program_account(game, 8 + Game::INIT_SPACE)?),
            usdc_account(id_pda(b"escrow"), escrow_units),
            usdc_account(treasury(), 0),
            (treasury(), system_account(1_000_000)),
            (self.fee_payer, system_account(1_000_000)),
            (self.review.pubkey(), system_account(1_000_000_000)),
            config_fixture(self.review.pubkey(), DAY, 0)?,
        ];
        for player in [self.white.pubkey(), self.black.pubkey()] {
            let profile = PlayerProfile {
                authority: player,
                ..Default::default()
            };
            accounts.push(usdc_account(player, START));
            accounts.push((player, system_account(1_000_000_000)));
            accounts.push((
                profile_pda(&player).0,
                program_account(&profile, 8 + PlayerProfile::INIT_SPACE)?,
            ));
        }
        accounts.extend(extra);
        Ok(start(accounts).await)
    }

    fn payout(&self) -> Vec<AccountMeta> {
        let (white, black) = (self.white.pubkey(), self.black.pubkey());
        recovery_and_payout_metas(ID, &white, &black, self.fee_payer)
    }

    fn finalize(&self) -> Instruction {
        let mut accounts = xfchess_game::__client_accounts_end_game::EndGame {
            game: game_pda(ID).0,
            white_profile: profile_pda(&self.white.pubkey()).0,
            black_profile: profile_pda(&self.black.pubkey()).0,
            white_authority: self.white.pubkey(),
            black_authority: self.black.pubkey(),
            escrow_pda: id_pda(b"escrow"),
            treasury_vault: treasury(),
            fee_payer: self.fee_payer,
            system_program: solana_system_interface::program::ID,
            config: config_pda(),
            review_authority: None,
        }
        .to_account_metas(None);
        accounts.extend(self.payout());
        ix(
            accounts,
            xfchess_game::instruction::FinalizeGame { game_id: ID }.data(),
        )
    }

    fn cancel(&self) -> Instruction {
        let mut accounts = xfchess_game::__client_accounts_cancel_game::CancelGame {
            game: game_pda(ID).0,
            escrow_pda: id_pda(b"escrow"),
            player: self.white.pubkey(),
            white_authority: self.white.pubkey(),
            black_authority: self.black.pubkey(),
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None);
        accounts[4].is_writable = true;
        accounts.extend(self.payout());
        ix(
            accounts,
            xfchess_game::instruction::CancelGame { game_id: ID }.data(),
        )
    }

    fn withdraw_expired(&self) -> Instruction {
        let mut accounts = vec![
            AccountMeta::new(game_pda(ID).0, false),
            AccountMeta::new(id_pda(b"escrow"), false),
            AccountMeta::new(self.white.pubkey(), true),
            AccountMeta::new_readonly(solana_system_interface::program::ID, false),
        ];
        accounts.extend(self.payout());
        ix(
            accounts,
            xfchess_game::instruction::WithdrawExpiredWager { game_id: ID }.data(),
        )
    }

    fn dispute(&self, player: Pubkey, fee_payer: Pubkey) -> Instruction {
        let mut accounts = xfchess_game::__client_accounts_dispute_game::DisputeGame {
            game: game_pda(ID).0,
            dispute_record: id_pda(b"dispute"),
            player,
            fee_payer,
            system_program: solana_system_interface::program::ID,
            config: config_pda(),
        }
        .to_account_metas(None);
        accounts.extend(pay_in_metas(&player, &id_pda(b"escrow")));
        ix(
            accounts,
            xfchess_game::instruction::DisputeGame {
                game_id: ID,
                reason: "engine use".to_string(),
                evidence_hash: [1; 32],
            }
            .data(),
        )
    }

    fn resolve(&self, winner: Pubkey) -> Instruction {
        let mut accounts = xfchess_game::__client_accounts_resolve_dispute::ResolveDispute {
            game: game_pda(ID).0,
            dispute: id_pda(b"dispute"),
            escrow_pda: id_pda(b"escrow"),
            dispute_authority: self.review.pubkey(),
            white_account: self.white.pubkey(),
            black_account: self.black.pubkey(),
            platform_treasury: treasury(),
            system_program: solana_system_interface::program::ID,
            config: config_pda(),
        }
        .to_account_metas(None);
        accounts.extend(self.payout());
        ix(
            accounts,
            xfchess_game::instruction::ResolveDispute {
                game_id: ID,
                resolution: "decided".to_string(),
                winner: Some(winner),
            }
            .data(),
        )
    }

    fn claim_stale(&self, caller: Pubkey) -> Instruction {
        let mut accounts = xfchess_game::__client_accounts_claim_stale_dispute::ClaimStaleDispute {
            game: game_pda(ID).0,
            dispute_record: id_pda(b"dispute"),
            escrow_pda: id_pda(b"escrow"),
            caller,
            white_authority: self.white.pubkey(),
            black_authority: self.black.pubkey(),
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None);
        accounts.extend(self.payout());
        ix(
            accounts,
            xfchess_game::instruction::ClaimStaleDispute { game_id: ID }.data(),
        )
    }

    /// What white, black, the treasury and the escrow hold.
    async fn money(&self, ctx: &mut ProgramTestContext) -> anyhow::Result<[u64; 4]> {
        Ok([
            usdc_of(ctx, self.white.pubkey()).await?,
            usdc_of(ctx, self.black.pubkey()).await?,
            usdc_of(ctx, treasury()).await?,
            usdc_of(ctx, id_pda(b"escrow")).await?,
        ])
    }

    /// The escrow account is gone and its deposit went back to the fee payer.
    async fn require_closed(&self, ctx: &mut ProgramTestContext, to: Pubkey) -> anyhow::Result<()> {
        let escrow = usdc_address(&id_pda(b"escrow"));
        assert!(ctx.banks_client.get_account(escrow).await?.is_none());
        assert!(lamports(ctx, to).await? >= 1_000_000 + DEPOSIT);
        Ok(())
    }
}

fn dispute_fixture(
    t: &Table,
    challenger: Pubkey,
    expires_at: i64,
) -> anyhow::Result<(Pubkey, Account)> {
    let (key, bump) =
        Pubkey::find_program_address(&[b"dispute", &ID.to_le_bytes()], &xfchess_game::ID);
    let record = DisputeRecord {
        game_id: ID,
        challenger,
        reason: "engine use".to_string(),
        evidence_hash: [7; 32],
        status: DisputeStatus::Pending,
        resolved_by: None,
        resolution: String::new(),
        created_at: t.now - DISPUTE_TTL_SECS,
        expires_at,
        resolved_at: None,
        bond_amount: DISPUTE_BOND_UNITS,
        bump,
    };
    Ok((
        key,
        program_account(&record, 8 + DisputeRecord::INIT_SPACE)?,
    ))
}

#[tokio::test]
async fn a_win_and_a_draw_pay_exactly_the_pot_and_nothing_twice() -> anyhow::Result<()> {
    let t = Table::new().await?;
    let pot = 2 * STAKE - FEE;
    // 7 units someone sent to the escrow go to the treasury with the fee.
    for (result, white, black) in [
        (GameResult::Winner(t.white.pubkey()), pot, 0),
        (GameResult::Winner(t.black.pubkey()), 0, pot),
        (GameResult::Draw, pot / 2, pot / 2),
    ] {
        let game = t.game(GameStatus::Finished, result, t.now - DAY - 60);
        let mut ctx = t.start(&game, 2 * STAKE + 7, vec![]).await?;
        send(&mut ctx, t.finalize(), &[]).await?;
        assert_eq!(
            t.money(&mut ctx).await?,
            [START + white, START + black, FEE + 7, 0]
        );
        t.require_closed(&mut ctx, t.fee_payer).await?;
        // Players' SOL is never touched.
        assert_eq!(lamports(&mut ctx, t.white.pubkey()).await?, 1_000_000_000);
        let after = t.money(&mut ctx).await?;
        next_blockhash(&mut ctx).await?;
        assert!(send(&mut ctx, t.finalize(), &[]).await.is_err());
        assert_eq!(t.money(&mut ctx).await?, after);
    }
    Ok(())
}

#[tokio::test]
async fn a_short_escrow_or_wrong_account_stops_the_payout() -> anyhow::Result<()> {
    let t = Table::new().await?;
    let game = t.won(GameStatus::Finished);
    let mut ctx = t.start(&game, 2 * STAKE - 1, vec![]).await?;
    assert_eq!(
        code(send(&mut ctx, t.finalize(), &[]).await),
        Some(ec(E::InsufficientFunds))
    );

    let stranger = Pubkey::new_unique();
    let mut ctx = t
        .start(&game, 2 * STAKE, vec![usdc_account(stranger, 0)])
        .await?;
    let before = t.money(&mut ctx).await?;
    // From the end: treasury, fee payer, black, white, escrow, token program, mint.
    let n = t.finalize().accounts.len();
    for (index, key, expected) in [
        (n - 4, usdc_address(&stranger), E::PayoutAccountMismatch),
        (n - 1, usdc_address(&stranger), E::PayoutAccountMismatch),
        (n - 2, stranger, E::FeePayerMismatch),
        (n - 5, usdc_address(&stranger), E::MissingTokenAccounts),
        (n - 7, stranger, E::InvalidMint),
    ] {
        let mut bad = t.finalize();
        bad.accounts[index].pubkey = key;
        assert_eq!(
            code(send(&mut ctx, bad, &[]).await),
            Some(ec(expected)),
            "account {index}"
        );
        assert_eq!(t.money(&mut ctx).await?, before);
    }
    Ok(())
}

// A player whose usual account is closed or frozen can be paid into another one they own.
#[tokio::test]
async fn any_usdc_account_the_winner_owns_can_be_paid() -> anyhow::Result<()> {
    let t = Table::new().await?;
    let other = Pubkey::new_unique();
    let (_, account) = usdc_account(t.white.pubkey(), 0);
    let mut ctx = t
        .start(
            &t.won(GameStatus::Finished),
            2 * STAKE,
            vec![(other, account)],
        )
        .await?;
    let mut finalize = t.finalize();
    let n = finalize.accounts.len();
    finalize.accounts[n - 4].pubkey = other;
    send(&mut ctx, finalize, &[]).await?;
    assert_eq!(t.money(&mut ctx).await?, [START, START, FEE, 0]);
    let paid = ctx
        .banks_client
        .get_account(other)
        .await?
        .context("account")?;
    assert_eq!(paid.data[64..72], (2 * STAKE - FEE).to_le_bytes());
    Ok(())
}

#[tokio::test]
async fn cancelling_refunds_each_stake_once_with_no_fee() -> anyhow::Result<()> {
    let mut t = Table::new().await?;
    let mut game = t.game(GameStatus::Active, GameResult::None, t.now);
    game.move_count = 0;
    let mut ctx = t.start(&game, 2 * STAKE, vec![]).await?;
    send(&mut ctx, t.cancel(), &[&t.white]).await?;
    assert_eq!(
        t.money(&mut ctx).await?,
        [START + STAKE, START + STAKE, 0, 0]
    );
    t.require_closed(&mut ctx, t.fee_payer).await?;

    // Settling a cancelled game cleans up without paying again.
    let _ = send(&mut ctx, t.finalize(), &[]).await;
    assert_eq!(
        t.money(&mut ctx).await?,
        [START + STAKE, START + STAKE, 0, 0]
    );

    // Nobody joined, and it expired: only the creator is refunded, by either route.
    t.now -= DAY + 60;
    let black = std::mem::replace(&mut t.black, Keypair::new()).pubkey();
    let mut game = t.game(GameStatus::WaitingForOpponent, GameResult::None, t.now);
    game.black = Pubkey::default();
    game.move_count = 0;
    let mut ctx = t
        .start(&game, STAKE, vec![usdc_account(black, START)])
        .await?;
    send(&mut ctx, t.withdraw_expired(), &[&t.white]).await?;
    assert_eq!(t.money(&mut ctx).await?, [START + STAKE, START, 0, 0]);
    t.require_closed(&mut ctx, t.fee_payer).await?;
    next_blockhash(&mut ctx).await?;
    assert!(send(&mut ctx, t.withdraw_expired(), &[&t.white])
        .await
        .is_err());
    Ok(())
}

// Games from before USDC still give their SOL back.
#[tokio::test]
async fn an_old_sol_game_still_refunds_sol() -> anyhow::Result<()> {
    let t = Table::new().await?;
    let mut game = t.game(GameStatus::Active, GameResult::None, t.now);
    game.move_count = 0;
    game.wager_token = None;
    let escrow = (id_pda(b"escrow"), system_account(2 * STAKE));
    let mut ctx = t.start(&game, 0, vec![escrow]).await?;
    send(&mut ctx, t.cancel(), &[&t.white]).await?;
    assert_eq!(
        lamports(&mut ctx, t.black.pubkey()).await?,
        1_000_000_000 + STAKE
    );
    assert_eq!(
        lamports(&mut ctx, t.white.pubkey()).await?,
        1_000_000_000 + STAKE
    );
    assert_eq!(t.money(&mut ctx).await?, [START, START, 0, 0]);
    Ok(())
}

#[tokio::test]
async fn a_dispute_bond_is_paid_in_and_goes_where_the_decision_says() -> anyhow::Result<()> {
    let t = Table::new().await?;
    let bond = DISPUTE_BOND_UNITS;
    for (winner, white, black) in [
        // The result stands: the bond goes to the other player.
        (
            t.white.pubkey(),
            START + bond + 2 * STAKE - FEE,
            START - bond,
        ),
        // The result changes: the bond comes back, and black is paid.
        (t.black.pubkey(), START, START + 2 * STAKE - FEE),
    ] {
        let game = t.game(
            GameStatus::Finished,
            GameResult::Winner(t.white.pubkey()),
            t.now - 60,
        );
        let mut ctx = t.start(&game, 2 * STAKE, vec![]).await?;
        let server = ctx.payer.pubkey();
        send(&mut ctx, t.dispute(t.black.pubkey(), server), &[&t.black]).await?;
        assert_eq!(
            t.money(&mut ctx).await?,
            [START, START - bond, 0, 2 * STAKE + bond]
        );
        // The server pays the record's deposit; the player needs no SOL.
        assert_eq!(lamports(&mut ctx, t.black.pubkey()).await?, 1_000_000_000);

        send(&mut ctx, t.resolve(winner), &[&t.review]).await?;
        assert_eq!(t.money(&mut ctx).await?[3], 2 * STAKE);
        let mut finalize = t.finalize();
        let review = finalize
            .accounts
            .iter_mut()
            .take(11)
            .next_back()
            .context("the review key's place")?;
        *review = AccountMeta::new_readonly(t.review.pubkey(), true);
        send(&mut ctx, finalize, &[&t.review]).await?;
        assert_eq!(t.money(&mut ctx).await?, [white, black, FEE, 0]);
        t.require_closed(&mut ctx, t.fee_payer).await?;
    }
    Ok(())
}

#[tokio::test]
async fn an_undecided_usdc_dispute_returns_the_bond_and_pays_as_played() -> anyhow::Result<()> {
    let t = Table::new().await?;
    let bond = DISPUTE_BOND_UNITS;
    let record = dispute_fixture(&t, t.black.pubkey(), t.now - DAY)?;
    let mut ctx = t
        .start(&t.won(GameStatus::Disputed), 2 * STAKE + bond, vec![record])
        .await?;
    let caller = ctx.payer.pubkey();
    send(&mut ctx, t.claim_stale(caller), &[]).await?;
    assert_eq!(
        t.money(&mut ctx).await?,
        [START, START + bond, 0, 2 * STAKE]
    );
    send(&mut ctx, t.finalize(), &[]).await?;
    assert_eq!(
        t.money(&mut ctx).await?,
        [START + 2 * STAKE - FEE, START + bond, FEE, 0]
    );
    Ok(())
}

#[tokio::test]
async fn a_stuck_usdc_game_is_refunded_and_never_paid_in_sol() -> anyhow::Result<()> {
    let t = Table::new().await?;
    let (white, black) = (t.white.pubkey(), t.black.pubkey());
    let record = recovery_identity_account(ID, white, black, STAKE, RecoveryStatus::Delegated)?;
    let mut wiped = system_account(5_000_000);
    wiped.owner = xfchess_game::ID;
    let authority = xfchess_game::constants::dispute_authority::ID;
    let mut ctx = t
        .start(
            &t.won(GameStatus::Active),
            2 * STAKE + 3,
            vec![record, (authority, system_account(1_000_000))],
        )
        .await?;
    ctx.set_account(&game_pda(ID).0, &AccountSharedData::from(wiped));

    let mut accounts = vec![
        AccountMeta::new(game_pda(ID).0, false),
        AccountMeta::new(id_pda(b"escrow"), false),
        AccountMeta::new(treasury(), false),
        AccountMeta::new(white, false),
        AccountMeta::new(black, false),
        AccountMeta::new(authority, true),
        AccountMeta::new_readonly(solana_system_interface::program::ID, false),
        AccountMeta::new(recovery_identity_pda(ID).0, false),
    ];
    let data = xfchess_game::instruction::RecoverStuckDelegation { game_id: ID }.data();
    let no_usdc = ix(accounts.clone(), data.clone());
    assert_eq!(
        code(send_with_signer_role(&mut ctx, no_usdc).await),
        Some(ec(E::MissingTokenAccounts))
    );
    accounts.extend(payout_metas(ID, &white, &black, treasury()));
    send_with_signer_role(&mut ctx, ix(accounts.clone(), data.clone())).await?;
    assert_eq!(
        t.money(&mut ctx).await?,
        [START + STAKE, START + STAKE, 3, 0]
    );
    t.require_closed(&mut ctx, treasury()).await?;
    next_blockhash(&mut ctx).await?;
    assert!(send_with_signer_role(&mut ctx, ix(accounts, data))
        .await
        .is_err());
    Ok(())
}

#[tokio::test]
async fn a_quick_sign_deposit_can_always_be_taken_back() -> anyhow::Result<()> {
    let player = Keypair::new();
    let vault = pda(&[GlobalSessionDelegation::SEED, player.pubkey().as_ref()]);
    // The player has no SOL at all.
    let mut ctx = start(vec![
        usdc_account(player.pubkey(), START),
        usdc_account(vault, 0),
    ])
    .await;
    let mut accounts = vec![
        AccountMeta::new(vault, false),
        AccountMeta::new(player.pubkey(), true),
        AccountMeta::new(ctx.payer.pubkey(), true),
        AccountMeta::new_readonly(solana_system_interface::program::ID, false),
    ];
    accounts.extend(pay_in_metas(&player.pubkey(), &vault));
    let data = xfchess_game::instruction::AuthorizeGlobalSession {
        args: xfchess_game::account_ix::global_session_ix::AuthorizeGlobalSessionArgs {
            session_key: Pubkey::new_unique(),
            duration_secs: None,
            spending_limit: None,
            max_wager: None,
            games: None,
            deposit_units: 30 * USDC,
        },
    }
    .data();
    send(&mut ctx, ix(accounts, data), &[&player]).await?;
    assert_eq!(usdc_of(&mut ctx, vault).await?, 30 * USDC);
    assert_eq!(usdc_of(&mut ctx, player.pubkey()).await?, START - 30 * USDC);
    assert_eq!(lamports(&mut ctx, player.pubkey()).await?, 0);

    let thief = Pubkey::new_unique();
    let withdraw = |to: Pubkey| {
        ix(
            vec![
                AccountMeta::new(vault, false),
                AccountMeta::new(player.pubkey(), true),
                AccountMeta::new_readonly(USDC_MINT, false),
                AccountMeta::new_readonly(anchor_spl::token::ID, false),
                AccountMeta::new(usdc_address(&vault), false),
                AccountMeta::new(usdc_address(&to), false),
            ],
            xfchess_game::instruction::WithdrawGlobalSession {}.data(),
        )
    };
    let (key, account) = usdc_account(thief, 0);
    ctx.set_account(&key, &AccountSharedData::from(account));
    assert_eq!(
        code(send(&mut ctx, withdraw(thief), &[&player]).await),
        Some(ec(E::PayoutAccountMismatch))
    );
    send(&mut ctx, withdraw(player.pubkey()), &[&player]).await?;
    assert_eq!(usdc_of(&mut ctx, vault).await?, 0);
    assert_eq!(usdc_of(&mut ctx, player.pubkey()).await?, START);
    Ok(())
}

#[tokio::test]
async fn only_the_treasury_key_withdraws_usdc_fees() -> anyhow::Result<()> {
    let authority = xfchess_game::constants::treasury_authority::ID;
    let (dest, stranger) = (Pubkey::new_unique(), Keypair::new());
    let mut ctx = start(vec![
        (treasury(), system_account(1_000_000)),
        usdc_account(treasury(), 5 * USDC),
        usdc_account(dest, 0),
        (authority, system_account(1_000_000)),
    ])
    .await;
    let withdraw = |signer: Pubkey, amount: u64| {
        ix(
            vec![
                AccountMeta::new_readonly(treasury(), false),
                AccountMeta::new(usdc_address(&treasury()), false),
                AccountMeta::new_readonly(signer, true),
                AccountMeta::new(usdc_address(&dest), false),
                AccountMeta::new_readonly(USDC_MINT, false),
                AccountMeta::new_readonly(anchor_spl::token::ID, false),
            ],
            xfchess_game::instruction::WithdrawTreasuryUsdc { amount }.data(),
        )
    };
    assert_eq!(
        code(send(&mut ctx, withdraw(stranger.pubkey(), USDC), &[&stranger]).await),
        Some(ec(E::UnauthorizedAccess))
    );
    for (amount, expected) in [
        (0, E::InvalidArgument),
        (5 * USDC + 1, E::InsufficientFunds),
    ] {
        assert_eq!(
            code(send_with_signer_role(&mut ctx, withdraw(authority, amount)).await),
            Some(ec(expected))
        );
    }
    send_with_signer_role(&mut ctx, withdraw(authority, 5 * USDC)).await?;
    assert_eq!(usdc_of(&mut ctx, dest).await?, 5 * USDC);
    assert_eq!(usdc_of(&mut ctx, treasury()).await?, 0);
    Ok(())
}

struct Event {
    authority: Keypair,
    host: Keypair,
    players: [Keypair; 2],
    tournament: Tournament,
}

const ENTRY: u64 = 5 * USDC;

impl Event {
    fn new() -> anyhow::Result<Self> {
        let (authority, host) = (Keypair::new(), Keypair::new());
        // Zero bytes give valid empty optional fields for this fixture.
        let zeroes = vec![0u8; 8 + Tournament::INIT_SPACE];
        let mut tournament = Tournament::try_deserialize_unchecked(&mut &zeroes[..])?;
        tournament.tournament_id = ID;
        tournament.authority = authority.pubkey();
        tournament.host_treasury = host.pubkey();
        tournament.bump =
            Pubkey::find_program_address(&[b"tournament", &ID.to_le_bytes()], &xfchess_game::ID).1;
        tournament.status = TournamentStatus::Registration;
        tournament.tournament_type = TournamentType::SingleElimination;
        tournament.max_players = 2;
        tournament.elo_max = u32::MAX;
        tournament.entry_fee = ENTRY;
        tournament.entry_fee_in_usdc = true;
        tournament.usdc_prize_funded = true;
        Ok(Self {
            authority,
            host,
            players: [Keypair::new(), Keypair::new()],
            tournament,
        })
    }

    async fn start(&self) -> anyhow::Result<ProgramTestContext> {
        let shard = TournamentPlayersShard {
            tournament_id: ID,
            shard_id: 0,
            players: vec![],
            player_elos: vec![],
            swiss_standings: vec![],
        };
        let mut accounts = vec![
            (
                id_pda(b"tournament"),
                program_account(&self.tournament, 8 + Tournament::INIT_SPACE)?,
            ),
            (
                id_pda(b"t_escrow"),
                program_account(&TournamentEscrow {}, 8)?,
            ),
            (
                shard_pda(),
                program_account(&shard, 8 + TournamentPlayersShard::space_for())?,
            ),
            usdc_account(id_pda(b"t_escrow"), 0),
            usdc_account(self.host.pubkey(), 0),
            (self.host.pubkey(), system_account(1_000_000)),
            (self.authority.pubkey(), system_account(1_000_000)),
        ];
        for player in &self.players {
            let profile = PlayerProfile {
                authority: player.pubkey(),
                ..Default::default()
            };
            accounts.push((
                profile_pda(&player.pubkey()).0,
                program_account(&profile, 8 + PlayerProfile::INIT_SPACE)?,
            ));
            accounts.push(usdc_account(player.pubkey(), START));
        }
        Ok(start(accounts).await)
    }

    fn register(&self, player: Pubkey) -> Instruction {
        let mut accounts = xfchess_game::accounts::RegisterPlayer {
            tournament: id_pda(b"tournament"),
            player_profile: profile_pda(&player).0,
            player,
            escrow_pda: id_pda(b"t_escrow"),
            tournament_players_shard_0: shard_pda(),
            tournament_players_shard_1: None,
            tournament_players_shard_2: None,
            tournament_players_shard_3: None,
            host_treasury: self.host.pubkey(),
            system_program: solana_system_interface::program::ID,
            pass_binding: Pubkey::find_program_address(
                &[
                    xfchess_game::constants::TOURNAMENT_PASS_BINDING_SEED,
                    &ID.to_le_bytes(),
                ],
                &xfchess_game::ID,
            )
            .0,
            pass_mint: None,
            player_pass_account: None,
            token_program_2022: None,
        }
        .to_account_metas(None);
        accounts.extend(pay_in_metas(&player, &id_pda(b"t_escrow")));
        ix(
            accounts,
            xfchess_game::instruction::RegisterPlayer { tournament_id: ID }.data(),
        )
    }

    /// Mint, token program, the entry fee account, and `payee`'s account.
    fn pay_out_metas(payee: Pubkey) -> Vec<AccountMeta> {
        vec![
            AccountMeta::new_readonly(USDC_MINT, false),
            AccountMeta::new_readonly(anchor_spl::token::ID, false),
            AccountMeta::new(usdc_address(&id_pda(b"t_escrow")), false),
            AccountMeta::new(usdc_address(&payee), false),
        ]
    }

    fn leave(&self, player: Pubkey, payee: Pubkey) -> Instruction {
        let mut accounts = xfchess_game::accounts::LeaveTournament {
            tournament: id_pda(b"tournament"),
            tournament_players_shard_0: shard_pda(),
            tournament_players_shard_1: None,
            tournament_players_shard_2: None,
            tournament_players_shard_3: None,
            player,
            escrow_pda: id_pda(b"t_escrow"),
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None);
        accounts.extend(Self::pay_out_metas(payee));
        ix(
            accounts,
            xfchess_game::instruction::LeaveTournament { tournament_id: ID }.data(),
        )
    }

    fn start_ix(&self) -> Instruction {
        let mut accounts = xfchess_game::accounts::StartTournament {
            tournament: id_pda(b"tournament"),
            tournament_players_shard_0: shard_pda(),
            tournament_players_shard_1: None,
            tournament_players_shard_2: None,
            tournament_players_shard_3: None,
            escrow_pda: id_pda(b"t_escrow"),
            host_treasury: self.host.pubkey(),
            authority: self.authority.pubkey(),
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None);
        accounts.extend(Self::pay_out_metas(self.host.pubkey()));
        ix(
            accounts,
            xfchess_game::instruction::StartTournament { tournament_id: ID }.data(),
        )
    }

    fn cancel(&self, payees: [Pubkey; 2]) -> Instruction {
        let mut accounts = xfchess_game::accounts::CancelTournament {
            tournament: id_pda(b"tournament"),
            tournament_players_shard_0: shard_pda(),
            tournament_players_shard_1: None,
            tournament_players_shard_2: None,
            tournament_players_shard_3: None,
            usdc_prize_escrow_authority: id_pda(b"t_usdc_prize"),
            usdc_prize_escrow: None,
            operator_usdc_ata: None,
            usdc_mint: None,
            escrow_pda: id_pda(b"t_escrow"),
            host_treasury: self.host.pubkey(),
            authority: self.authority.pubkey(),
            token_program: anchor_spl::token::ID,
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None);
        accounts.push(AccountMeta::new_readonly(USDC_MINT, false));
        accounts.extend(
            [
                id_pda(b"t_escrow"),
                self.host.pubkey(),
                payees[0],
                payees[1],
            ]
            .map(|owner| AccountMeta::new(usdc_address(&owner), false)),
        );
        ix(
            accounts,
            xfchess_game::instruction::CancelTournament { tournament_id: ID }.data(),
        )
    }

    fn keys(&self) -> [Pubkey; 2] {
        [self.players[0].pubkey(), self.players[1].pubkey()]
    }

    /// What both players, the host and the entry fee account hold.
    async fn money(&self, ctx: &mut ProgramTestContext) -> anyhow::Result<[u64; 4]> {
        let [first, second] = self.keys();
        Ok([
            usdc_of(ctx, first).await?,
            usdc_of(ctx, second).await?,
            usdc_of(ctx, self.host.pubkey()).await?,
            usdc_of(ctx, id_pda(b"t_escrow")).await?,
        ])
    }
}

fn shard_pda() -> Pubkey {
    pda(&[b"tourney_players", &[0], &ID.to_le_bytes()])
}

#[tokio::test]
async fn entry_fees_are_held_refunded_on_leaving_and_paid_to_the_host() -> anyhow::Result<()> {
    let e = Event::new()?;
    let [first, second] = e.keys();
    let mut ctx = e.start().await?;
    for player in &e.players {
        send(&mut ctx, e.register(player.pubkey()), &[player]).await?;
    }
    let paid = [START - ENTRY, START - ENTRY, 0, 2 * ENTRY];
    assert_eq!(e.money(&mut ctx).await?, paid);

    // Leaving pays the leaver, and nobody else.
    assert_eq!(
        code(send(&mut ctx, e.leave(first, second), &[&e.players[0]]).await),
        Some(ec(E::PayoutAccountMismatch))
    );
    send(&mut ctx, e.leave(first, first), &[&e.players[0]]).await?;
    assert_eq!(e.money(&mut ctx).await?, [START, START - ENTRY, 0, ENTRY]);
    next_blockhash(&mut ctx).await?;
    assert!(send(&mut ctx, e.leave(first, first), &[&e.players[0]])
        .await
        .is_err());
    send(&mut ctx, e.register(first), &[&e.players[0]]).await?;

    send(&mut ctx, e.start_ix(), &[&e.authority]).await?;
    assert_eq!(
        e.money(&mut ctx).await?,
        [START - ENTRY, START - ENTRY, 2 * ENTRY, 0]
    );
    // The empty entry fee account is closed, back to whoever runs the event.
    assert_eq!(
        lamports(&mut ctx, e.authority.pubkey()).await?,
        1_000_000 + DEPOSIT
    );

    // Cancelled after the start, the host gives every fee back.
    let [a, b] = shard_players(&mut ctx).await?;
    assert_eq!(
        code(send(&mut ctx, e.cancel([a, a]), &[&e.authority, &e.host]).await),
        Some(ec(E::PayoutAccountMismatch))
    );
    send(&mut ctx, e.cancel([a, b]), &[&e.authority, &e.host]).await?;
    assert_eq!(e.money(&mut ctx).await?, [START, START, 0, 0]);
    Ok(())
}

async fn shard_players(ctx: &mut ProgramTestContext) -> anyhow::Result<[Pubkey; 2]> {
    let account = ctx
        .banks_client
        .get_account(shard_pda())
        .await?
        .context("the player list")?;
    let shard = TournamentPlayersShard::try_deserialize(&mut &account.data[..])?;
    let [first, second] = shard.players[..] else {
        anyhow::bail!("two players expected");
    };
    Ok([first, second])
}

#[tokio::test]
async fn cancelling_before_the_start_refunds_every_entry_once() -> anyhow::Result<()> {
    let e = Event::new()?;
    let mut ctx = e.start().await?;
    for player in &e.players {
        send(&mut ctx, e.register(player.pubkey()), &[player]).await?;
    }
    let players = shard_players(&mut ctx).await?;
    send(&mut ctx, e.cancel(players), &[&e.authority, &e.host]).await?;
    assert_eq!(e.money(&mut ctx).await?, [START, START, 0, 0]);
    next_blockhash(&mut ctx).await?;
    assert_eq!(
        code(send(&mut ctx, e.cancel(players), &[&e.authority, &e.host]).await),
        Some(ec(E::TournamentNotActive))
    );
    assert_eq!(e.money(&mut ctx).await?, [START, START, 0, 0]);
    Ok(())
}

#[tokio::test]
async fn an_old_event_with_a_sol_fee_takes_no_new_players() -> anyhow::Result<()> {
    let mut e = Event::new()?;
    e.tournament.entry_fee_in_usdc = false;
    let mut ctx = e.start().await?;
    let player = &e.players[0];
    assert_eq!(
        code(send(&mut ctx, e.register(player.pubkey()), &[player]).await),
        Some(ec(E::SolMoneyRetired))
    );
    assert_eq!(e.money(&mut ctx).await?, [START, START, 0, 0]);
    Ok(())
}
