//! Shows or sets the contract's dollar prices for wagered games: the smallest stake per
//! player and the platform fee.
//!
//! Reading needs nothing. Setting needs `CONFIG_AUTHORITY_KEY` (a keyfile path or the key
//! itself), the settings authority; this tool never prints a secret.
use backend::signing::load_keypair_from_env_value;
use backend::signing::solana::{make_rpc, sign_and_submit, update_wager_prices_ix};
use backend::signing::wager_prices;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::Signer;
use std::str::FromStr;

const DEFAULT_PROGRAM_ID: &str = "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N";
const DEFAULT_RPC_URL: &str = "https://api.devnet.solana.com";
/// Catches a slip such as typing cents for dollars.
const MAX_USD: f64 = 100.0;

fn cents(usd: &str) -> anyhow::Result<u32> {
    let value: f64 = usd.trim_start_matches('$').parse()?;
    anyhow::ensure!(
        (0.01..=MAX_USD).contains(&value),
        "{usd} is not between $0.01 and ${MAX_USD}"
    );
    Ok((value * 100.0).round() as u32)
}

fn show(rpc: &solana_client::rpc_client::RpcClient, program_id: &Pubkey) -> anyhow::Result<()> {
    let prices = wager_prices::fetch(rpc, program_id)
        .ok_or_else(|| anyhow::anyhow!("could not read the settings or the SOL price"))?;
    let sol = |lamports: u64| lamports as f64 / 1e9;
    println!(
        "minimum stake: ${:.2} ({:.6} SOL)\nplatform fee:  ${:.2} ({:.6} SOL)",
        f64::from(prices.min_wager_usd_cents) / 100.0,
        sol(prices.min_wager_lamports),
        f64::from(prices.platform_fee_usd_cents) / 100.0,
        sol(prices.platform_fee_lamports),
    );
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let program_id = Pubkey::from_str(
        &std::env::var("PROGRAM_ID").unwrap_or_else(|_| DEFAULT_PROGRAM_ID.to_string()),
    )?;
    let rpc_url = std::env::var("SOLANA_RPC_URL").unwrap_or_else(|_| DEFAULT_RPC_URL.to_string());
    let rpc = make_rpc(&rpc_url)?;
    match args.as_slice() {
        [] => show(&rpc, &program_id),
        [min_wager, fee] => {
            let (min_wager, fee) = (cents(min_wager)?, cents(fee)?);
            let key = std::env::var("CONFIG_AUTHORITY_KEY")
                .map_err(|_| anyhow::anyhow!("CONFIG_AUTHORITY_KEY is not set"))?;
            let authority = load_keypair_from_env_value(&key)
                .map_err(|e| anyhow::anyhow!("CONFIG_AUTHORITY_KEY is invalid: {e}"))?;
            let ix = update_wager_prices_ix(&program_id, &authority.pubkey(), min_wager, fee);
            let sig = sign_and_submit(&rpc, &authority, &[ix])?;
            println!("updated, sig {sig}");
            show(&rpc, &program_id)
        }
        _ => anyhow::bail!(
            "usage: wager_prices                                  show the prices\n       \
             wager_prices <min-stake-usd> <platform-fee-usd>   set them, e.g. 2.00 0.25\n\n\
             PROGRAM_ID and SOLANA_RPC_URL choose the program and cluster (devnet by default)."
        ),
    }
}
