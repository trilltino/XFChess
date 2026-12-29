//! Compile the real desktop builders and compare their exact v2 wire interfaces.
#[allow(
    dead_code,
    clippy::too_many_arguments,
    reason = "Imports the complete client module with instruction-ABI-shaped builders"
)]
#[path = "../../../crates/xfchess-client-solana/src/instructions.rs"]
mod desktop;
use anchor_lang::{InstructionData, ToAccountMetas};
use solana_sdk::pubkey::Pubkey;

/// The accounts of `usdc::pay_in`, from the program's own addresses.
fn pay_in(payer: &Pubkey, escrow: &Pubkey) -> [solana_sdk::instruction::AccountMeta; 4] {
    use solana_sdk::instruction::AccountMeta;
    use xfchess_game::common::usdc::account_of;
    [
        AccountMeta::new_readonly(xfchess_game::constants::USDC_MINT, false),
        AccountMeta::new(account_of(payer), false),
        AccountMeta::new(account_of(escrow), false),
        AccountMeta::new_readonly(anchor_spl::token::ID, false),
    ]
}

#[test]
fn desktop_create_v2_matches_generated_arguments_and_account_order() -> anyhow::Result<()> {
    let program = xfchess_game::ID;
    let player = Pubkey::new_unique();
    let payer = Pubkey::new_unique();
    let ix = desktop::create_game_ix(program, player, payer, 42, 10_000_000, 1, 0, 300, 5)?;
    let expected = xfchess_game::instruction::CreateGame {
        game_id: 42,
        wager_amount: 10_000_000,
        match_type: xfchess_game::state::MatchType::Rated,
        platform_fee: 0,
        base_time_seconds: 300,
        increment_seconds: 5,
    }
    .data();
    assert_eq!(ix.data, expected);
    let pda = |seed: &[u8]| Pubkey::find_program_address(&[seed, &42u64.to_le_bytes()], &program).0;
    let expected = xfchess_game::accounts::CreateGame {
        core: xfchess_game::accounts::CreateGameCore {
            game: pda(b"game"),
            escrow_pda: pda(b"escrow"),
            player,
            fee_payer: payer,
            system_program: solana_system_interface::program::ID,
        },
        recovery_identity: pda(b"recovery_identity"),
    }
    .to_account_metas(None);
    let config = Pubkey::find_program_address(&[b"config"], &program).0;
    let mut wagered = expected.clone();
    wagered.push(solana_sdk::instruction::AccountMeta::new_readonly(
        config, false,
    ));
    wagered.extend(pay_in(&player, &pda(b"escrow")));
    assert_eq!(ix.accounts, wagered);
    let free = desktop::create_game_ix(program, player, payer, 42, 0, 1, 0, 300, 5)?;
    assert_eq!(free.accounts, expected);
    Ok(())
}

#[test]
fn desktop_join_v2_matches_generated_arguments_and_account_order() -> anyhow::Result<()> {
    let program = xfchess_game::ID;
    let player = Pubkey::new_unique();
    let white = Pubkey::new_unique();
    let payer = Pubkey::new_unique();
    let ix = desktop::join_game_ix(program, player, white, payer, 42, false)?;
    assert_eq!(
        ix.data,
        xfchess_game::instruction::JoinGame { game_id: 42 }.data()
    );
    let pda = |seed: &[u8]| Pubkey::find_program_address(&[seed, &42u64.to_le_bytes()], &program).0;
    let profile =
        |wallet: &Pubkey| Pubkey::find_program_address(&[b"profile", wallet.as_ref()], &program).0;
    let expected = xfchess_game::accounts::JoinGame {
        core: xfchess_game::accounts::JoinGameCore {
            game: pda(b"game"),
            player_profile: profile(&player),
            escrow_pda: pda(b"escrow"),
            white_profile: profile(&white),
            player,
            fee_payer: payer,
            system_program: solana_system_interface::program::ID,
        },
        recovery_identity: pda(b"recovery_identity"),
    }
    .to_account_metas(None);
    assert_eq!(ix.accounts, expected);
    let staked = desktop::join_game_ix(program, player, white, payer, 42, true)?;
    let mut paid = expected;
    paid.extend(pay_in(&player, &pda(b"escrow")));
    assert_eq!(staked.accounts, paid);
    Ok(())
}

#[test]
fn desktop_dispute_and_session_key_match_the_program() -> anyhow::Result<()> {
    let program = xfchess_game::ID;
    let (player, payer, session) = (
        Pubkey::new_unique(),
        Pubkey::new_unique(),
        Pubkey::new_unique(),
    );
    let pda = |seed: &[u8]| Pubkey::find_program_address(&[seed, &42u64.to_le_bytes()], &program).0;

    let ix = desktop::dispute_game_ix(program, player, payer, 42, "why", [7; 32], true);
    assert_eq!(
        ix.data,
        xfchess_game::instruction::DisputeGame {
            game_id: 42,
            reason: "why".into(),
            evidence_hash: [7; 32],
        }
        .data()
    );
    let mut expected = xfchess_game::accounts::DisputeGame {
        game: pda(b"game"),
        dispute_record: pda(b"dispute"),
        player,
        fee_payer: payer,
        system_program: solana_system_interface::program::ID,
        config: Pubkey::find_program_address(&[b"config"], &program).0,
    }
    .to_account_metas(None);
    expected.extend(pay_in(&player, &pda(b"escrow")));
    assert_eq!(ix.accounts, expected);

    let ix = desktop::authorize_session_key_ix(program, player, 42, session, 60, payer)?;
    let expected = xfchess_game::accounts::AuthorizeSessionCtx {
        game: pda(b"game"),
        session_delegation: ix.accounts[1].pubkey,
        player,
        fee_payer: payer,
        system_program: solana_system_interface::program::ID,
    }
    .to_account_metas(None);
    assert_eq!(ix.accounts, expected);
    Ok(())
}
