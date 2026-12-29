//! Shows or sets the program's fair play settings: the review key, how long a finished
//! wager waits before anyone may settle it, and the stake below which it does not wait.
//!
//! Reading needs nothing. Setting needs `CONFIG_AUTHORITY_KEY` (a keyfile path or the key
//! itself), the settings authority; this tool never prints a secret.
use backend::signing::load_keypair_from_env_value;
use backend::signing::solana::{
    config_pda, make_rpc, sign_and_submit, update_fair_play_settings_ix,
};
use backend::signing::wager_hold::WagerWait;
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::Signer;
use std::str::FromStr;
use xfchess_platform_api::money;

const DEFAULT_PROGRAM_ID: &str = "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N";
const DEFAULT_RPC_URL: &str = "https://api.devnet.solana.com";

fn usage() -> ! {
    eprintln!(
        "usage: fair_play_settings                                   show the settings\n       \
         fair_play_settings <review-pubkey> <wait-secs> <min-stake-usdc>   set them, e.g. … 86400 20.00\n\n\
         PROGRAM_ID and SOLANA_RPC_URL choose the program and cluster (devnet by default)."
    );
    std::process::exit(2);
}

fn show(rpc: &solana_client::rpc_client::RpcClient, program_id: &Pubkey) -> anyhow::Result<()> {
    let account = rpc.get_account(&config_pda(program_id))?;
    match WagerWait::parse(&account.data) {
        Some(wait) => println!(
            "review key: {}\nwager wait: {} s\nno wait below: {} per player",
            wait.review.map_or("not set".to_string(), |k| k.to_string()),
            wait.wait_secs,
            money::usdc(wait.min_units)
        ),
        None => println!("the settings account is too short for the fair play settings"),
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let program_id = Pubkey::from_str(
        &std::env::var("PROGRAM_ID").unwrap_or_else(|_| DEFAULT_PROGRAM_ID.to_string()),
    )?;
    let rpc_url = std::env::var("SOLANA_RPC_URL").unwrap_or_else(|_| DEFAULT_RPC_URL.to_string());
    let rpc = make_rpc(&rpc_url)?;
    match args.len() {
        0 => show(&rpc, &program_id),
        3 => {
            let review = Pubkey::from_str(&args[0])?;
            let wait_secs: i64 = args[1].parse()?;
            let min_units =
                money::parse(&args[2]).map_err(|e| anyhow::anyhow!("{}: {e}", args[2]))?;
            let key = std::env::var("CONFIG_AUTHORITY_KEY").unwrap_or_else(|_| {
                eprintln!("[fair_play_settings] CONFIG_AUTHORITY_KEY is not set");
                std::process::exit(1);
            });
            let authority = load_keypair_from_env_value(&key)
                .map_err(|e| anyhow::anyhow!("CONFIG_AUTHORITY_KEY is invalid: {e}"))?;
            let ix = update_fair_play_settings_ix(
                &program_id,
                &authority.pubkey(),
                &review,
                wait_secs,
                min_units,
            );
            let sig = sign_and_submit(&rpc, &authority, &[ix])?;
            println!("updated, sig {sig}");
            show(&rpc, &program_id)
        }
        _ => usage(),
    }
}
