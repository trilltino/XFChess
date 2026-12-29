use crate::agave::{BanksClientError, ProgramTest, ProgramTestContext};
use anchor_lang::{AccountDeserialize, AccountSerialize, InstructionData, Space, ToAccountMetas};
use anyhow::Context as _;
use solana_sdk::{
    account::Account,
    instruction::{AccountMeta, Instruction, InstructionError},
    pubkey::Pubkey,
    signature::{Keypair, Signer},
    transaction::{Transaction, TransactionError},
};
use xfchess_game::chess_logic_on_chain::CompactBoard;
use xfchess_game::state::{
    Game, GameResult, GameStatus, GameType, MatchType, PlayerProfile, ProgramConfig,
    RecoveryIdentity, RecoveryStatus, SessionDelegation,
};

pub const PROGRAM: &str = "xfchess_game";

pub const MAGIC_PROGRAM: &str = "Magic11111111111111111111111111111111111111";
pub const MAGIC_CONTEXT: &str = "MagicContext1111111111111111111111111111111";

pub fn game_pda(game_id: u64) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[b"game", &game_id.to_le_bytes()], &xfchess_game::ID)
}

pub fn profile_pda(player: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[b"profile", player.as_ref()], &xfchess_game::ID)
}

pub fn sd_pda(game_id: u64, player: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(
        &[
            b"session_delegation",
            &game_id.to_le_bytes(),
            player.as_ref(),
        ],
        &xfchess_game::ID,
    )
}

pub fn uci(s: &str) -> [u8; 5] {
    let mut a = [0u8; 5];
    for (i, b) in s.bytes().enumerate() {
        a[i] = b;
    }
    a
}

pub fn start_board() -> [u8; 68] {
    CompactBoard::starting_position().to_bytes()
}

pub fn board_from_fen(fen: &str) -> [u8; 68] {
    CompactBoard::from_fen(fen).to_bytes()
}

pub fn apply(board: &[u8; 68], mv: &[u8; 5]) -> anyhow::Result<[u8; 68]> {
    Ok({
        let mut g = CompactBoard::from_bytes(board).to_on_chain_game();
        xfchess_game::chess_logic_on_chain::validate_and_apply(&mut g, mv)
            .map_err(|_| anyhow::anyhow!("test move is not legal"))?;
        g.to_compact_board().to_bytes()
    })
}

pub fn ec(e: xfchess_game::errors::GameErrorCode) -> u32 {
    6000 + e as u32
}

pub fn program_account<T: AccountSerialize>(value: &T, space: usize) -> anyhow::Result<Account> {
    Ok({
        let mut data = Vec::with_capacity(space);
        value
            .try_serialize(&mut data)
            .context("required operation value")?;
        if data.len() < space {
            data.resize(space, 0);
        }
        Account {
            lamports: 1_000_000_000,
            data,
            owner: xfchess_game::ID,
            executable: false,
            rent_epoch: 0,
        }
    })
}

/// A `Game` account as the program creates it: the Borsh prefix followed by an initialized
/// FIDE rules extension, `fide::GAME_ACCOUNT_SPACE` bytes in total. The program refuses a
/// prefix-only account with `LegacyGameRules`. `FideState::initialize` accepts only a game at
/// move 0, so a mid-game fixture is initialized from its position and then given its real
/// ply and halfmove counters, which `FideState::load` checks against the `Game`.
pub fn fide_game_account(game: &Game) -> anyhow::Result<Account> {
    let mut account = program_account(game, xfchess_game::fide::GAME_ACCOUNT_SPACE)?;
    let mut fresh = game.clone();
    fresh.move_count = 0;
    xfchess_game::fide::FideState::initialize(&mut account.data, &fresh)
        .map_err(|e| anyhow::anyhow!("FIDE extension init failed: {e}"))?;
    set_fide_counters(&mut account.data, game.move_count, game.halfmove_clock);
    Ok(account)
}

/// Rewrite a FIDE game account's `Game` prefix in place, keeping the extension and its
/// ply/halfmove counters in step with the edited game.
pub fn write_game_prefix(data: &mut [u8], game: &Game) -> anyhow::Result<()> {
    let mut prefix = Vec::new();
    game.try_serialize(&mut prefix)
        .context("serialize game prefix")?;
    data.get_mut(..prefix.len())
        .context("game account shorter than its prefix")?
        .copy_from_slice(&prefix);
    set_fide_counters(data, game.move_count, game.halfmove_clock);
    Ok(())
}

/// The repetition checkpoint's ply (offset 51) and halfmove (offset 55) counters.
fn set_fide_counters(data: &mut [u8], move_count: u16, halfmove_clock: u16) {
    let ext = xfchess_game::fide::LEGACY_GAME_SPACE;
    data[ext + 51..ext + 55].copy_from_slice(&u32::from(move_count).to_le_bytes());
    data[ext + 55..ext + 57].copy_from_slice(&halfmove_clock.to_le_bytes());
}

/// The `RecoveryIdentity` record every create instruction writes next to its game.
pub fn recovery_identity_account(
    game_id: u64,
    white: Pubkey,
    black: Pubkey,
    wager_amount: u64,
    status: RecoveryStatus,
) -> anyhow::Result<(Pubkey, Account)> {
    let (key, bump) = recovery_identity_pda(game_id);
    let record = RecoveryIdentity {
        game_id,
        white,
        black,
        wager_amount,
        status,
        bump,
    };
    Ok((
        key,
        program_account(&record, 8 + RecoveryIdentity::INIT_SPACE)?,
    ))
}

pub fn recovery_identity_pda(game_id: u64) -> (Pubkey, u8) {
    Pubkey::find_program_address(
        &[RecoveryIdentity::SEED, &game_id.to_le_bytes()],
        &xfchess_game::ID,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn game_account(
    game_id: u64,
    white: Pubkey,
    black: Pubkey,
    board_state: [u8; 68],
    turn: u16,
    nonce: u64,
    status: GameStatus,
) -> anyhow::Result<(Pubkey, Account)> {
    Ok({
        game_account_with_delegation(
            game_id,
            white,
            black,
            board_state,
            turn,
            nonce,
            status,
            true,
        )?
    })
}

#[allow(clippy::too_many_arguments)]
pub fn game_account_with_delegation(
    game_id: u64,
    white: Pubkey,
    black: Pubkey,
    board_state: [u8; 68],
    turn: u16,
    nonce: u64,
    status: GameStatus,
    is_delegated: bool,
) -> anyhow::Result<(Pubkey, Account)> {
    Ok({
        let (pda, bump) = game_pda(game_id);
        let g = Game {
            game_id,
            white,
            black,
            status,
            last_move_timestamp: 0,
            fees_advanced: 0,
            fee_payer: white,
            result: GameResult::None,
            board_state,
            move_count: turn.saturating_sub(1),
            halfmove_clock: 0,
            turn,
            created_at: 0,
            updated_at: 0,
            wager_amount: 0,
            wager_token: None,
            game_type: GameType::PvP,
            match_type: MatchType::Free,
            country_fee: 0,
            base_time_seconds: 0,
            increment_seconds: 0,
            bump,
            is_delegated,
            tournament_id: None,
            nonce,
            draw_offered_by: None,
        };
        (pda, fide_game_account(&g)?)
    })
}

pub fn system_account(lamports: u64) -> Account {
    Account {
        lamports,
        data: Vec::new(),
        owner: solana_system_interface::program::ID,
        executable: false,
        rent_epoch: 0,
    }
}

pub fn session_account(
    game_id: u64,
    player: Pubkey,
    session_key: Pubkey,
    expires_at: i64,
    enabled: bool,
) -> anyhow::Result<(Pubkey, Account)> {
    Ok({
        let (pda, bump) = sd_pda(game_id, &player);
        let sd = SessionDelegation {
            game_id,
            player,
            session_key,
            expires_at,
            max_batch_len: 0,
            enabled,
            bump,
        };
        (
            pda,
            program_account(&sd, 8 + SessionDelegation::INIT_SPACE)?,
        )
    })
}

pub fn config_pda() -> Pubkey {
    Pubkey::find_program_address(&[b"config"], &xfchess_game::ID).0
}

/// The settings account with a review key, a fair play wait and the stake below which a
/// wager does not wait. Every other value is the program's default.
pub fn config_fixture(
    review_authority: Pubkey,
    wager_settle_wait_secs: i64,
    wager_wait_min_units: u64,
) -> anyhow::Result<(Pubkey, Account)> {
    let (key, bump) = Pubkey::find_program_address(&[b"config"], &xfchess_game::ID);
    let config = ProgramConfig {
        authority: Pubkey::new_unique(),
        treasury_authority: Pubkey::new_unique(),
        vps_authority: Pubkey::new_unique(),
        dispute_authority: Pubkey::new_unique(),
        link_authority: Pubkey::new_unique(),
        kyc_authority: Pubkey::new_unique(),
        max_wager_amount: xfchess_game::constants::MAX_WAGER_AMOUNT,
        min_wager_lamports: xfchess_game::constants::MIN_WAGER_LAMPORTS,
        max_platform_fee_units: xfchess_game::constants::MAX_PLATFORM_FEE_UNITS,
        er_session_fee_lamports: xfchess_game::constants::ER_SESSION_FEE_LAMPORTS,
        dispute_bond_units: xfchess_game::constants::DISPUTE_BOND_UNITS,
        dispute_ttl_secs: xfchess_game::constants::DISPUTE_TTL_SECS,
        crank_max_slot_delay: xfchess_game::constants::CRANK_MAX_SLOT_DELAY,
        crank_max_seconds_early: xfchess_game::constants::CRANK_MAX_SECONDS_EARLY,
        bump,
        review_authority,
        wager_settle_wait_secs,
        wager_wait_min_units,
        min_wager_usd_cents: xfchess_game::constants::DEFAULT_MIN_WAGER_USD_CENTS,
        platform_fee_usd_cents: xfchess_game::constants::DEFAULT_PLATFORM_FEE_USD_CENTS,
        reserved: [0; 8],
    };
    Ok((key, program_account(&config, ProgramConfig::LEN)?))
}

/// The network's USDC mint, which every wager and entry fee uses.
pub fn usdc_mint_fixture() -> (Pubkey, Account) {
    let mut data = vec![0u8; 82];
    data[44] = xfchess_game::constants::USDC_DECIMALS;
    data[45] = 1; // initialized
    (xfchess_game::constants::USDC_MINT, token_owned(data))
}

/// The standard USDC account of `owner`, holding `units`.
pub fn usdc_account(owner: Pubkey, units: u64) -> (Pubkey, Account) {
    let mut data = vec![0u8; 165];
    data[..32].copy_from_slice(xfchess_game::constants::USDC_MINT.as_ref());
    data[32..64].copy_from_slice(owner.as_ref());
    data[64..72].copy_from_slice(&units.to_le_bytes());
    data[108] = 1; // initialized
    (usdc_address(&owner), token_owned(data))
}

fn token_owned(data: Vec<u8>) -> Account {
    Account {
        lamports: 10_000_000,
        data,
        owner: anchor_spl::token::ID,
        ..Default::default()
    }
}

pub fn usdc_address(owner: &Pubkey) -> Pubkey {
    xfchess_game::common::usdc::account_of(owner)
}

/// What the standard USDC account of `owner` holds; 0 when there is none.
pub async fn usdc_of(ctx: &mut ProgramTestContext, owner: Pubkey) -> anyhow::Result<u64> {
    let Some(account) = ctx.banks_client.get_account(usdc_address(&owner)).await? else {
        return Ok(0);
    };
    let bytes = account.data.get(64..72).context("a token account")?;
    Ok(u64::from_le_bytes(bytes.try_into()?))
}

/// The extra accounts of `usdc::pay_in`.
pub fn pay_in_metas(from: &Pubkey, escrow: &Pubkey) -> Vec<AccountMeta> {
    vec![
        AccountMeta::new_readonly(xfchess_game::constants::USDC_MINT, false),
        AccountMeta::new(usdc_address(from), false),
        AccountMeta::new(usdc_address(escrow), false),
        AccountMeta::new_readonly(anchor_spl::token::ID, false),
    ]
}

/// The extra accounts of a wagered create: the settings, then the stake.
pub fn stake_metas(from: &Pubkey, escrow: &Pubkey) -> Vec<AccountMeta> {
    let mut metas = vec![AccountMeta::new_readonly(config_pda(), false)];
    metas.extend(pay_in_metas(from, escrow));
    metas
}

/// The extra accounts of `usdc::GamePayout`, with the treasury's.
pub fn payout_metas(
    game_id: u64,
    white: &Pubkey,
    black: &Pubkey,
    fee_payer: Pubkey,
) -> Vec<AccountMeta> {
    let pda = |seeds: &[&[u8]]| Pubkey::find_program_address(seeds, &xfchess_game::ID).0;
    let escrow = pda(&[b"escrow", &game_id.to_le_bytes()]);
    vec![
        AccountMeta::new_readonly(xfchess_game::constants::USDC_MINT, false),
        AccountMeta::new_readonly(anchor_spl::token::ID, false),
        AccountMeta::new(usdc_address(&escrow), false),
        AccountMeta::new(usdc_address(white), false),
        AccountMeta::new(usdc_address(black), false),
        AccountMeta::new(fee_payer, false),
        AccountMeta::new(usdc_address(&pda(&[b"treasury_vault"])), false),
    ]
}

/// The recovery record, then the payout accounts: everything a payout instruction adds.
pub fn recovery_and_payout_metas(
    game_id: u64,
    white: &Pubkey,
    black: &Pubkey,
    fee_payer: Pubkey,
) -> Vec<AccountMeta> {
    let mut metas = vec![AccountMeta::new(recovery_identity_pda(game_id).0, false)];
    metas.extend(payout_metas(game_id, white, black, fee_payer));
    metas
}

/// Starts the program with `accounts`. A settings account without a review key or a wait
/// is added unless `accounts` has one, so settlement behaves as it did before the wait.
pub async fn start(mut accounts: Vec<(Pubkey, Account)>) -> ProgramTestContext {
    if !accounts.iter().any(|(key, _)| *key == config_pda()) {
        if let Ok(config) = config_fixture(Pubkey::default(), 0, 0) {
            accounts.push(config);
        }
    }
    if !accounts
        .iter()
        .any(|(key, _)| *key == xfchess_game::constants::USDC_MINT)
    {
        accounts.push(usdc_mint_fixture());
    }
    start_bare(accounts).await
}

/// Starts the program with exactly `accounts`.
pub async fn start_bare(accounts: Vec<(Pubkey, Account)>) -> ProgramTestContext {
    std::env::set_var(
        "SBF_OUT_DIR",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/deploy"),
    );
    let mut pt = ProgramTest::new(PROGRAM, xfchess_game::ID, None);
    for (key, account) in accounts {
        pt.add_account(key, account);
    }
    pt.start_with_context().await
}

pub fn record_move_ix(
    game_id: u64,
    player_wallet: &Pubkey,
    session_signer: &Pubkey,
    move_uci: [u8; 5],
    next_board: [u8; 68],
    nonce: u64,
    parent_nonce: Option<u64>,
) -> Instruction {
    let accounts = xfchess_game::__client_accounts_record_move::RecordMove {
        game: game_pda(game_id).0,
        player: *session_signer,
        session_delegation: sd_pda(game_id, player_wallet).0,
    }
    .to_account_metas(None);
    let data = xfchess_game::instruction::RecordMove {
        game_id,
        move_uci,
        next_board,
        nonce,
        signature: None,
        parent_nonce,
    }
    .data();
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data,
    }
}

pub fn undelegate_ix(
    game_id: u64,
    payer: Pubkey,
    magic_context: Pubkey,
    magic_program: Pubkey,
) -> Instruction {
    let accounts = xfchess_game::__client_accounts_undelegate_game_ctx::UndelegateGameCtx {
        game: game_pda(game_id).0,
        payer,
        magic_context,
        magic_program,
    }
    .to_account_metas(None);
    let data = xfchess_game::instruction::UndelegateGame { game_id }.data();
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data,
    }
}

pub fn process_undelegation_ix(
    game_id: u64,
    payer: Pubkey,
    buffer: Pubkey,
    account_seeds: Vec<Vec<u8>>,
) -> Instruction {
    let accounts =
        xfchess_game::__client_accounts_initialize_after_undelegation::InitializeAfterUndelegation {
            base_account: game_pda(game_id).0,
            buffer,
            payer,
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None);
    let data = xfchess_game::instruction::ProcessUndelegation { account_seeds }.data();
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data,
    }
}

pub fn resign_ix(game_id: u64, player: Pubkey) -> Instruction {
    let accounts = xfchess_game::__client_accounts_resign_game::ResignGame {
        game: game_pda(game_id).0,
        player,
    }
    .to_account_metas(None);
    let data = xfchess_game::instruction::Resign { game_id }.data();
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data,
    }
}

pub fn cancel_time_check_ix(
    game_id: u64,
    payer: Pubkey,
    task_id: u64,
    magic_program: Pubkey,
) -> Instruction {
    let accounts = xfchess_game::__client_accounts_cancel_time_check::CancelTimeCheck {
        payer,
        game: game_pda(game_id).0,
        magic_program,
    }
    .to_account_metas(None);
    let data = xfchess_game::instruction::CancelTimeCheck {
        args: xfchess_game::CancelTimeCheckArgs { task_id },
    }
    .data();
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data,
    }
}

pub fn claim_timeout_ix(game_id: u64, caller: Pubkey) -> Instruction {
    let accounts = xfchess_game::__client_accounts_claim_timeout::ClaimTimeout {
        game: game_pda(game_id).0,
        caller,
    }
    .to_account_metas(None);
    let data = xfchess_game::instruction::ClaimTimeout { game_id }.data();
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data,
    }
}

pub async fn send(
    ctx: &mut ProgramTestContext,
    mut ix: Instruction,
    extra: &[&Keypair],
) -> Result<(), TransactionError> {
    // The payout ABI retains its declared prefix and now requires the canonical
    // recovery record as a trailing account, including for nonexistent legacy records.
    use anchor_lang::Discriminator;
    let payouts = [
        xfchess_game::instruction::FinalizeGame::DISCRIMINATOR,
        xfchess_game::instruction::CancelGame::DISCRIMINATOR,
        xfchess_game::instruction::WithdrawExpiredWager::DISCRIMINATOR,
        xfchess_game::instruction::ResolveDispute::DISCRIMINATOR,
        xfchess_game::instruction::ClaimStaleDispute::DISCRIMINATOR,
    ];
    let legacy_single = [
        xfchess_game::instruction::CreateGame::DISCRIMINATOR,
        xfchess_game::instruction::JoinGame::DISCRIMINATOR,
        xfchess_game::instruction::GlobalCreateGame::DISCRIMINATOR,
        xfchess_game::instruction::GlobalJoinGame::DISCRIMINATOR,
    ];
    let legacy_tournament = [
        xfchess_game::instruction::CreateTournamentGame::DISCRIMINATOR,
        xfchess_game::instruction::SessionCreateGame::DISCRIMINATOR,
        xfchess_game::instruction::SessionJoinGame::DISCRIMINATOR,
    ];
    let id_start = if legacy_tournament
        .iter()
        .any(|disc| ix.data.starts_with(disc))
    {
        Some(16)
    } else if payouts
        .iter()
        .chain(legacy_single.iter())
        .any(|disc| ix.data.starts_with(disc))
    {
        Some(8)
    } else {
        None
    };
    if let Some(id_start) = id_start.filter(|start| ix.data.len() >= start + 8) {
        let mut id = [0u8; 8];
        id.copy_from_slice(&ix.data[id_start..id_start + 8]);
        let record =
            Pubkey::find_program_address(&[b"recovery_identity", &id], &xfchess_game::ID).0;
        if !ix.accounts.iter().any(|account| account.pubkey == record) {
            ix.accounts
                .push(solana_sdk::instruction::AccountMeta::new(record, false));
        }
    }
    let blockhash = ctx.last_blockhash;
    let payer_pk = ctx.payer.pubkey();
    let mut signers: Vec<&Keypair> = vec![&ctx.payer];
    signers.extend_from_slice(extra);
    let mut tx = Transaction::new_with_payer(&[ix], Some(&payer_pk));
    tx.sign(&signers, blockhash);
    ctx.banks_client
        .process_transaction(tx)
        .await
        .map_err(transaction_error)
}

fn transaction_error(e: BanksClientError) -> TransactionError {
    match e {
        BanksClientError::TransactionError(te) => te,
        BanksClientError::SimulationError { err, .. } => err,
        other => panic!("unexpected banks error: {other:?}"),
    }
}

/// Execute a privileged role fixture without reading any deployed signing key.
/// BanksServer metadata execution skips transaction signature verification;
/// this checks the real SBF instruction's signer-role and address constraints.
pub async fn send_with_signer_role(
    ctx: &mut ProgramTestContext,
    ix: Instruction,
) -> Result<(), TransactionError> {
    let mut tx = Transaction::new_with_payer(&[ix], Some(&ctx.payer.pubkey()));
    tx.partial_sign(&[&ctx.payer], ctx.last_blockhash);
    ctx.banks_client
        .process_transaction_with_metadata(tx)
        .await
        .map_err(transaction_error)?
        .result
}

pub fn custom_code(err: &TransactionError) -> Option<u32> {
    match err {
        TransactionError::InstructionError(_, InstructionError::Custom(c)) => Some(*c),
        _ => None,
    }
}

pub async fn fetch_game(ctx: &mut ProgramTestContext, game_id: u64) -> anyhow::Result<Game> {
    Ok({
        let acc = ctx
            .banks_client
            .get_account(game_pda(game_id).0)
            .await
            .context("required operation value")?
            .context("game account missing")?;
        Game::try_deserialize(&mut &acc.data[..]).context("required operation value")?
    })
}

pub async fn fetch_profile(
    ctx: &mut ProgramTestContext,
    player: &Pubkey,
) -> anyhow::Result<PlayerProfile> {
    Ok({
        let acc = ctx
            .banks_client
            .get_account(profile_pda(player).0)
            .await
            .context("required operation value")?
            .context("profile account missing")?;
        PlayerProfile::try_deserialize(&mut &acc.data[..]).context("required operation value")?
    })
}
