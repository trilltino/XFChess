//! Opt-in live devnet cancellation drill using the client instruction builders.
//! Uses a throwaway wallet and returns remaining funds to XFCHESS_LIVE_FUNDER, which needs
//! 2 test USDC (https://faucet.circle.com).
//! Run cargo test --features solana --test live_devnet_lifecycle -- --ignored --nocapture.
#![cfg(feature = "solana")]

use anyhow::Context;
use solana_client::rpc_client::RpcClient;
use solana_commitment_config::CommitmentConfig;
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
    signature::{read_keypair_file, Keypair, Signer},
    transaction::Transaction,
};
use xfchess_app::solana::instructions::{
    cancel_game_ix, create_game_ix, create_usdc_account_ix, game_escrow, usdc_account, PROGRAM_ID,
    TOKEN_PROGRAM,
};
use xfchess_client_compat::prelude::*;

const RPC: &str = "https://api.devnet.solana.com";
/// 2 USDC, the smallest stake the program takes.
const WAGER: u64 = 2_000_000;
/// Network costs, most of which come back.
const FUND: u64 = 40_000_000;

fn send(rpc: &RpcClient, ixs: &[Instruction], payer: &Keypair) -> anyhow::Result<String> {
    let bh = rpc.get_latest_blockhash().context("blockhash")?;
    let tx = Transaction::new_signed_with_payer(ixs, Some(&payer.pubkey()), &[payer], bh);
    Ok(rpc
        .send_sdk_and_confirm_transaction(&tx)
        .context("transaction confirmed")?
        .to_string())
}

/// USDC units in the standard account of `owner`.
fn usdc_of(rpc: &RpcClient, owner: &Pubkey) -> anyhow::Result<u64> {
    let held = rpc
        .get_token_account_balance(&usdc_account(owner))
        .context("read USDC balance")?;
    Ok(held.amount.parse()?)
}

fn usdc_transfer(from: &Pubkey, to: &Pubkey, units: u64) -> Instruction {
    let mut data = vec![3u8]; // Transfer
    data.extend_from_slice(&units.to_le_bytes());
    Instruction {
        program_id: TOKEN_PROGRAM,
        accounts: vec![
            AccountMeta::new(usdc_account(from), false),
            AccountMeta::new(usdc_account(to), false),
            AccountMeta::new_readonly(*from, true),
        ],
        data,
    }
}

#[test]
#[ignore = "live devnet: spends ~0.01 SOL and needs 2 test USDC; set XFCHESS_LIVE_FUNDER and pass --ignored"]
fn creator_cancels_unjoined_wagered_game_and_is_refunded() -> anyhow::Result<()> {
    let funder_path = std::env::var("XFCHESS_LIVE_FUNDER")
        .context("set XFCHESS_LIVE_FUNDER to a funded keypair file")?;
    let funder = read_keypair_file(&funder_path)
        .map_err(|error| anyhow::anyhow!("read funder keypair: {error}"))?;
    let rpc = RpcClient::new_with_commitment(RPC.to_string(), CommitmentConfig::confirmed());
    let program_id: Pubkey = PROGRAM_ID.parse().context(concat!(file!(), ":", line!()))?;

    let creator = Keypair::new();
    let fund_ix =
        solana_system_interface::instruction::transfer(&funder.pubkey(), &creator.pubkey(), FUND);
    let stake_ixs = [
        fund_ix,
        create_usdc_account_ix(funder.pubkey(), creator.pubkey()),
        usdc_transfer(&funder.pubkey(), &creator.pubkey(), WAGER),
    ];
    send(&rpc, &stake_ixs, &funder)?;

    let game_id = 9_100_000_000
        + std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .context(concat!(file!(), ":", line!()))?
            .as_secs();
    let escrow = game_escrow(&program_id, game_id);
    let game_pda = Pubkey::find_program_address(&[b"game", &game_id.to_le_bytes()], &program_id).0;

    let create = create_game_ix(
        program_id,
        creator.pubkey(),
        creator.pubkey(),
        game_id,
        WAGER,
        0, // MatchType::Free
        0,
        300,
        0,
    )
    .context(concat!(file!(), ":", line!()))?;
    let create_sig = send(
        &rpc,
        &[create_usdc_account_ix(creator.pubkey(), escrow), create],
        &creator,
    )?;
    assert_eq!(usdc_of(&rpc, &escrow)?, WAGER, "stake escrowed");
    assert_eq!(usdc_of(&rpc, &creator.pubkey())?, 0, "stake taken");
    println!("game {game_id}: created {create_sig}");

    // The unjoined game’s black account is still Pubkey::default().
    let cancel = cancel_game_ix(
        program_id,
        creator.pubkey(),
        creator.pubkey(),
        Pubkey::default(),
        game_id,
        Some(creator.pubkey()),
    )
    .context(concat!(file!(), ":", line!()))?;
    let cancel_sig = send(&rpc, &[cancel], &creator)?;
    println!("game {game_id}: cancelled {cancel_sig}");

    assert_eq!(
        usdc_of(&rpc, &creator.pubkey())?,
        WAGER,
        "creator refunded the full stake"
    );
    assert!(
        rpc.get_account(&usdc_account(&escrow)).is_err(),
        "the escrow account is closed"
    );

    let data = rpc.get_account_data(&game_pda).context("game account")?;
    let game =
        xfchess_app::multiplayer::solana::wager_recovery::decode_game(&data).context("decode")?;
    assert_eq!(game.status, xfchess_game::state::GameStatus::Cancelled);
    assert_eq!(game.result, xfchess_game::state::GameResult::None);

    send(
        &rpc,
        &[usdc_transfer(&creator.pubkey(), &funder.pubkey(), WAGER)],
        &creator,
    )?;
    let left = rpc
        .get_balance(&creator.pubkey())
        .context(concat!(file!(), ":", line!()))?;
    let back = left.saturating_sub(5_000);
    if back > 0 {
        let ret = solana_system_interface::instruction::transfer(
            &creator.pubkey(),
            &funder.pubkey(),
            back,
        );
        send(&rpc, &[ret], &creator)?;
    }
    Ok(())
}
