#[path = "common/agave.rs"]
pub mod agave;
use anyhow::Context as _;
pub mod common;

use anchor_lang::{AccountDeserialize, InstructionData, ToAccountMetas};
use solana_sdk::{
    instruction::Instruction,
    pubkey::Pubkey,
    signature::{read_keypair_file, Keypair, Signer},
    transaction::Transaction,
};
use solana_system_interface::instruction as system_instruction;
use xfchess_game::state::{Tournament, TournamentPlayersShard, TournamentType};

fn tournament_pda(id: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"tournament", &id.to_le_bytes()], &xfchess_game::ID).0
}
fn escrow_pda(id: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"t_escrow", &id.to_le_bytes()], &xfchess_game::ID).0
}
fn shard_pda(id: u64, idx: u8) -> Pubkey {
    Pubkey::find_program_address(
        &[b"tourney_players", &[idx], &id.to_le_bytes()],
        &xfchess_game::ID,
    )
    .0
}
fn profile_pda(player: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"profile", player.as_ref()], &xfchess_game::ID).0
}
fn username_record_pda(username: &str) -> Pubkey {
    Pubkey::find_program_address(&[b"username", username.as_bytes()], &xfchess_game::ID).0
}

fn init_profile_ix(player: &Pubkey, username: &str) -> Instruction {
    let accounts = xfchess_game::__client_accounts_init_profile::InitProfile {
        player_profile: profile_pda(player),
        username_record: username_record_pda(username),
        player: *player,
        system_program: solana_system_interface::program::ID,
    }
    .to_account_metas(None);
    let data = xfchess_game::instruction::InitProfile {
        username: username.to_string(),
        country: "GB".to_string(),
        date_of_birth: 631_152_000, // 1990-01-01
    }
    .data();
    Instruction {
        program_id: xfchess_game::ID,
        accounts,
        data,
    }
}

fn register_player_ix(tournament_id: u64, player: &Pubkey, host_treasury: &Pubkey) -> Instruction {
    let program_id = xfchess_game::ID;
    let accounts = xfchess_game::__client_accounts_register_player::RegisterPlayer {
        tournament: tournament_pda(tournament_id),
        player_profile: profile_pda(player),
        player: *player,
        escrow_pda: escrow_pda(tournament_id),
        tournament_players_shard_0: shard_pda(tournament_id, 0),
        tournament_players_shard_1: Some(program_id), // None sentinel: <=64 players needs only shard 0
        tournament_players_shard_2: Some(program_id),
        tournament_players_shard_3: Some(program_id),
        host_treasury: *host_treasury,
        system_program: solana_system_interface::program::ID,
        // No pass binding for this tournament, so no pass accounts are needed.
        pass_binding: Pubkey::find_program_address(
            &[b"t_pass", &tournament_id.to_le_bytes()],
            &program_id,
        )
        .0,
        pass_mint: None,
        player_pass_account: None,
        token_program_2022: None,
    }
    .to_account_metas(None);
    let data = xfchess_game::instruction::RegisterPlayer { tournament_id }.data();
    Instruction {
        program_id,
        accounts,
        data,
    }
}

/// The operator's keypair folder: `XFCHESS_KEYS_DIR`, else `~/.xfchess/keys`.
fn vps_authority_keypair() -> Option<Keypair> {
    let dir = std::env::var_os("XFCHESS_KEYS_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|home| std::path::PathBuf::from(home).join(".xfchess").join("keys"))
        })?;
    read_keypair_file(dir.join("vps_authority.json")).ok()
}

// Ignored test requires the real VPS authority key; provision it before
// running cargo test -- --ignored.
#[tokio::test]
#[ignore = "needs vps_authority.json in the keys folder (XFCHESS_KEYS_DIR, default ~/.xfchess/keys); devnet-only"]
async fn register_player_deposits_entry_fee_and_adds_to_shard() -> anyhow::Result<()> {
    let authority = vps_authority_keypair().context(
        "explicit authority integration test requires vps_authority.json in the keys folder",
    )?;
    let ctx = common::start(vec![]).await;

    // Fund the authority (it pays for every account it creates below).
    let fund =
        system_instruction::transfer(&ctx.payer.pubkey(), &authority.pubkey(), 10_000_000_000);
    let mut tx = Transaction::new_with_payer(&[fund], Some(&ctx.payer.pubkey()));
    tx.sign(&[&ctx.payer], ctx.last_blockhash);
    ctx.banks_client
        .process_transaction(tx)
        .await
        .context("required operation value")?;

    let tournament_id: u64 = 999_777;
    const ENTRY_FEE: u64 = 20_000_000; // 0.02 SOL
    const PRIZE: u64 = 50_000_000; // 0.05 SOL guaranteed prize

    let init_accounts =
        xfchess_game::__client_accounts_initialize_tournament::InitializeTournament {
            tournament: tournament_pda(tournament_id),
            usdc_prize_escrow_authority: Pubkey::find_program_address(
                &[b"t_usdc_prize", &tournament_id.to_le_bytes()],
                &xfchess_game::ID,
            )
            .0,
            usdc_prize_escrow: None,
            usdc_mint: None,
            authority: authority.pubkey(),
            token_program: anchor_spl::token::ID,
            associated_token_program: anchor_spl::associated_token::ID,
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None);
    let init_data = xfchess_game::instruction::InitializeTournament {
        tournament_id,
        name: "E2E Register Test".to_string(),
        entry_fee: ENTRY_FEE,
        max_players: 2,
        tournament_type: TournamentType::SingleElimination,
        elo_min: 0,
        elo_max: 10_000,
        min_players: 2,
        prize_shares: [7000, 3000, 0, 0, 0, 0, 0, 0, 0, 0],
        platform_fee: 0,
        winner_takes_all: false,
        host_treasury: authority.pubkey(),
        usdc_mint: None,
        base_time_seconds: 300,
        increment_seconds: 0,
    }
    .data();
    let init_ix = Instruction {
        program_id: xfchess_game::ID,
        accounts: init_accounts,
        data: init_data,
    };

    let escrow_accounts =
        xfchess_game::__client_accounts_initialize_tournament_escrow::InitializeTournamentEscrow {
            tournament: tournament_pda(tournament_id),
            escrow_pda: escrow_pda(tournament_id),
            authority: authority.pubkey(),
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None);
    let escrow_data =
        xfchess_game::instruction::InitializeTournamentEscrow { tournament_id }.data();
    let escrow_ix = Instruction {
        program_id: xfchess_game::ID,
        accounts: escrow_accounts,
        data: escrow_data,
    };

    let shards_accounts =
        xfchess_game::__client_accounts_initialize_shards_small::InitializeShardsSmall {
            tournament: tournament_pda(tournament_id),
            tournament_players_shard_0: shard_pda(tournament_id, 0),
            authority: authority.pubkey(),
            system_program: solana_system_interface::program::ID,
        }
        .to_account_metas(None);
    let shards_data = xfchess_game::instruction::InitializeShardsSmall { tournament_id }.data();
    let shards_ix = Instruction {
        program_id: xfchess_game::ID,
        accounts: shards_accounts,
        data: shards_data,
    };

    let mut tx =
        Transaction::new_with_payer(&[init_ix, escrow_ix, shards_ix], Some(&authority.pubkey()));
    tx.sign(&[&authority], ctx.last_blockhash);
    ctx.banks_client
        .process_transaction(tx)
        .await
        .context("tournament setup (init + escrow + shards) should succeed")?;

    // 4. fund_sol_prize â€” guaranteed prize must be locked before anyone can register.
    let fund_prize_accounts = xfchess_game::__client_accounts_fund_sol_prize::FundSolPrize {
        tournament: tournament_pda(tournament_id),
        escrow_pda: escrow_pda(tournament_id),
        operator: authority.pubkey(),
        system_program: solana_system_interface::program::ID,
    }
    .to_account_metas(None);
    let fund_prize_data = xfchess_game::instruction::FundSolPrize {
        tournament_id,
        amount: PRIZE,
    }
    .data();
    let fund_prize_ix = Instruction {
        program_id: xfchess_game::ID,
        accounts: fund_prize_accounts,
        data: fund_prize_data,
    };
    let mut tx = Transaction::new_with_payer(&[fund_prize_ix], Some(&authority.pubkey()));
    tx.sign(&[&authority], ctx.last_blockhash);
    ctx.banks_client
        .process_transaction(tx)
        .await
        .context("fund_sol_prize should succeed")?;

    let escrow_before = ctx
        .banks_client
        .get_balance(escrow_pda(tournament_id))
        .await
        .context("required operation value")?;
    assert!(
        escrow_before >= PRIZE,
        "escrow should hold the guaranteed prize before registration"
    );

    // 5. Set up a real player: fund wallet + init_profile (real instruction,
    // same as the sponsored-profile test).
    let player = Keypair::new();
    let fund_player =
        system_instruction::transfer(&ctx.payer.pubkey(), &player.pubkey(), 5_000_000_000);
    let mut tx = Transaction::new_with_payer(&[fund_player], Some(&ctx.payer.pubkey()));
    tx.sign(&[&ctx.payer], ctx.last_blockhash);
    ctx.banks_client
        .process_transaction(tx)
        .await
        .context("required operation value")?;

    let init_profile = init_profile_ix(&player.pubkey(), "e2eregistrant");
    let mut tx = Transaction::new_with_payer(&[init_profile], Some(&player.pubkey()));
    tx.sign(&[&player], ctx.last_blockhash);
    ctx.banks_client
        .process_transaction(tx)
        .await
        .context("init_profile should succeed")?;

    // 6. THE thing this test exists to prove: register_player, built exactly
    // the way the fixed game client builds it.
    let player_balance_before = ctx
        .banks_client
        .get_balance(player.pubkey())
        .await
        .context("required operation value")?;
    // The rating is read from the profile `init_profile` just created (1200 in the blitz
    // bucket of this 300-second tournament), so the caller passes no Elo.
    let register_ix = register_player_ix(tournament_id, &player.pubkey(), &authority.pubkey());
    let mut tx = Transaction::new_with_payer(&[register_ix], Some(&player.pubkey()));
    tx.sign(&[&player], ctx.last_blockhash);
    ctx.banks_client
        .process_transaction(tx)
        .await
        .context("register_player should succeed with the client's account layout")?;

    // â”€â”€ Assertions: the actual on-chain effects a real player should see â”€â”€

    // Entry fee really left the player's wallet (fee + entry_fee debited).
    let player_balance_after = ctx
        .banks_client
        .get_balance(player.pubkey())
        .await
        .context("required operation value")?;
    assert!(
        player_balance_before - player_balance_after >= ENTRY_FEE,
        "player should have paid at least the entry fee (before={player_balance_before}, after={player_balance_after})"
    );

    // Entry fee really landed in escrow (on top of the guaranteed prize already there).
    let escrow_after = ctx
        .banks_client
        .get_balance(escrow_pda(tournament_id))
        .await
        .context("required operation value")?;
    assert_eq!(
        escrow_after,
        escrow_before + ENTRY_FEE,
        "escrow should hold prize + entry fee after registration"
    );

    // Player really appears in the on-chain shard (not just an off-chain roster).
    let shard_acc = ctx
        .banks_client
        .get_account(shard_pda(tournament_id, 0))
        .await
        .context("required operation value")?
        .context("required operation value")?;
    let shard = TournamentPlayersShard::try_deserialize(&mut &shard_acc.data[..])
        .context("required operation value")?;
    assert_eq!(shard.players, vec![player.pubkey()]);
    assert_eq!(shard.player_elos, vec![1200]);

    // Tournament's registered-player counter really incremented on-chain.
    let t_acc = ctx
        .banks_client
        .get_account(tournament_pda(tournament_id))
        .await
        .context("required operation value")?
        .context("required operation value")?;
    let t =
        Tournament::try_deserialize(&mut &t_acc.data[..]).context("required operation value")?;
    assert_eq!(t.num_registered_players, 1);
    Ok(())
}
