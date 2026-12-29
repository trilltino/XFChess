//! Helpers shared by the opt-in live devnet tests.
#![allow(dead_code)]

use anyhow::{anyhow, ensure, Context as _, Result};
use backend::signing::solana;
use solana_client::{rpc_client::RpcClient, rpc_config::RpcSimulateTransactionConfig};
use solana_commitment_config::CommitmentConfig;
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    message::{v0, VersionedMessage},
    pubkey::Pubkey,
    signature::{read_keypair_file, Keypair, Signature, Signer},
    transaction::VersionedTransaction,
};
use std::time::{Duration, Instant};
use xfchess_client_compat::prelude::*;
use xfchess_client_solana::instructions::{create_usdc_account_ix, usdc_account, TOKEN_PROGRAM};

pub const PROGRAM_ID: &str = "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N";

/// The keypair file named by the environment variable `var`.
pub fn keypair_from(var: &str) -> Result<Keypair> {
    let path = std::env::var(var).with_context(|| format!("set {var} to a keypair file"))?;
    read_keypair_file(&path).map_err(|e| anyhow!("read the keypair in {var}: {e}"))
}

/// Retry `check` until it yields a value. Covers the gap between the base layer, the
/// router and the rollup agreeing about where an account lives.
pub fn wait_for<T>(what: &str, mut check: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let last = match check() {
            Ok(Some(value)) => return Ok(value),
            Ok(None) => "not yet".to_string(),
            Err(e) => solana::redact_urls_in(&format!("{e:#}")),
        };
        ensure!(
            Instant::now() < deadline,
            "gave up waiting for {what}: {last}"
        );
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The client's wallet path: the wallet pays the fee, the message is simulated
/// unsigned, and only then signed and submitted to `rpc`.
pub fn send_as_wallet(
    rpc: &RpcClient,
    wallet: &Keypair,
    cosigners: &[&Keypair],
    instructions: &[Instruction],
) -> Result<Signature> {
    let (blockhash, _) = rpc.get_latest_blockhash_with_commitment(CommitmentConfig::finalized())?;
    let message = v0::Message::try_compile(&wallet.pubkey(), instructions, &[], blockhash)?;
    let mut signers = vec![wallet];
    signers.extend_from_slice(cosigners);
    let tx = VersionedTransaction::try_new(VersionedMessage::V0(message), signers.as_slice())?;

    let simulation = rpc
        .simulate_sdk_transaction_with_config(
            &tx,
            RpcSimulateTransactionConfig {
                sig_verify: false,
                commitment: Some(CommitmentConfig::confirmed()),
                ..Default::default()
            },
        )?
        .value;
    if let Some(error) = simulation.err {
        return Err(anyhow!(
            "simulation failed: {error:?}\n{}",
            simulation.logs.unwrap_or_default().join("\n")
        ));
    }
    solana::submit_signed_tx(rpc, &bincode::serialize(&tx)?)
}

/// What `owner` holds in its standard USDC account, in units.
pub fn usdc_of(rpc: &RpcClient, owner: &Pubkey) -> Result<u64> {
    solana::usdc_accounts::spendable(rpc, owner)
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

/// Gives each wallet the USDC beside it, from the funder's own.
pub fn give_usdc(rpc: &RpcClient, funder: &Keypair, to: &[(Pubkey, u64)]) -> Result<()> {
    let needed: u64 = to.iter().map(|(_, units)| units).sum();
    let held = usdc_of(rpc, &funder.pubkey())?;
    ensure!(
        held >= needed,
        "the funder holds {held} USDC units and the test needs {needed}; \
         get test USDC for it at https://faucet.circle.com (Solana Devnet)"
    );
    let instructions: Vec<_> = to
        .iter()
        .flat_map(|(wallet, units)| {
            [
                create_usdc_account_ix(funder.pubkey(), *wallet),
                usdc_transfer(&funder.pubkey(), wallet, *units),
            ]
        })
        .collect();
    solana::sign_and_submit(rpc, funder, &instructions).context("hand out test USDC")?;
    Ok(())
}

/// Sends the USDC `wallet` holds above `keep` back to the funder, who pays the fee.
/// Failures are only printed, as in [`return_funds`].
pub fn return_usdc(rpc: &RpcClient, wallet: &Keypair, funder: &Keypair, keep: u64) {
    let result = usdc_of(rpc, &wallet.pubkey()).and_then(|held| {
        let units = held.saturating_sub(keep);
        if units > 0 {
            let back = usdc_transfer(&wallet.pubkey(), &funder.pubkey(), units);
            send_as_wallet(rpc, funder, &[wallet], &[back])?;
        }
        Ok(())
    });
    if let Err(e) = result {
        println!(
            "could not return test USDC: {}",
            solana::redact_urls_in(&format!("{e:#}"))
        );
    }
}

/// Send everything `wallet` holds, less the fee, to `to`. Failures are only printed:
/// this runs on the way out of a test that may already have failed.
pub fn return_funds(rpc: &RpcClient, wallet: &Keypair, to: &Pubkey) {
    let result = rpc.get_balance(&wallet.pubkey()).map(|balance| {
        let amount = balance.saturating_sub(5_000);
        (amount > 0).then(|| {
            solana::sign_and_submit(
                rpc,
                wallet,
                &[solana_system_interface::instruction::transfer(
                    &wallet.pubkey(),
                    to,
                    amount,
                )],
            )
        })
    });
    match result {
        // Client errors carry the RPC URL, whose path is a secret.
        Ok(Some(Err(e))) => println!(
            "could not return funds: {}",
            solana::redact_urls_in(&e.to_string())
        ),
        Err(e) => println!(
            "could not read a wallet balance: {}",
            solana::redact_urls_in(&e.to_string())
        ),
        _ => {}
    }
}

pub mod players;
