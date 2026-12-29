//! Shows or sets the contract's USDC prices for wagered games: the smallest stake per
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
use xfchess_platform_api::money;

const DEFAULT_PROGRAM_ID: &str = "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N";
const DEFAULT_RPC_URL: &str = "https://api.devnet.solana.com";
/// Catches a slip such as typing cents for dollars.
const MAX_UNITS: u64 = 100 * money::UNITS_PER_USDC;

fn cents(usdc: &str) -> anyhow::Result<u32> {
    let units = money::parse(usdc).map_err(|e| anyhow::anyhow!("{usdc}: {e}"))?;
    anyhow::ensure!(
        (money::UNITS_PER_CENT..=MAX_UNITS).contains(&units),
        "{usdc} is not between 0.01 and {}",
        money::usdc(MAX_UNITS)
    );
    Ok(u32::try_from(units / money::UNITS_PER_CENT)?)
}

fn show(rpc: &solana_client::rpc_client::RpcClient, program_id: &Pubkey) -> anyhow::Result<()> {
    let prices = wager_prices::fetch(rpc, program_id)
        .ok_or_else(|| anyhow::anyhow!("could not read the settings"))?;
    println!(
        "minimum stake: {}\nplatform fee:  {}",
        money::usdc(prices.min_wager_units),
        money::usdc(prices.platform_fee_units),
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
             wager_prices <min-stake-usdc> <platform-fee-usdc>   set them, e.g. 2.00 0.25\n\n\
             PROGRAM_ID and SOLANA_RPC_URL choose the program and cluster (devnet by default)."
        ),
    }
}
