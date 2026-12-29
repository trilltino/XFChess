use backend::signing::load_keypair_from_env_value;
use backend::signing::solana::{make_rpc, sign_and_submit, withdraw_treasury_usdc_ix};
use solana_sdk::pubkey::Pubkey;
use solana_sdk::signature::Signer;
use std::io::{self, Write};
use std::str::FromStr;
use xfchess_client_solana::instructions::{create_usdc_account_ix, usdc_account};
use xfchess_platform_api::money;

const DEFAULT_PROGRAM_ID: &str = "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N";
const DEFAULT_RPC_URL: &str = "https://api.devnet.solana.com";

fn usage() -> ! {
    eprintln!(
        "usage: treasury_signer <destination-wallet> <USDC amount, e.g. 12.50> [reason]\n\n\
         Requires TREASURY_AUTHORITY_KEY (base58 secret key or a JSON keyfile \
         path) in the environment. Never run this on the same host/process as \
         signing-server — see this binary's module doc for why."
    );
    std::process::exit(2);
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 || args.len() > 3 {
        usage();
    }

    let destination = match Pubkey::from_str(&args[0]) {
        Ok(pk) => pk,
        Err(e) => {
            eprintln!(
                "[treasury_signer] invalid destination pubkey '{}': {e}",
                args[0]
            );
            std::process::exit(1);
        }
    };
    let units: u64 = match money::parse(&args[1]) {
        Ok(n) if n > 0 => n,
        _ => {
            eprintln!(
                "[treasury_signer] the amount must be USDC such as 12.50, got '{}'",
                args[1]
            );
            std::process::exit(1);
        }
    };
    let reason = args
        .get(2)
        .map(String::as_str)
        .unwrap_or("(no reason given)");

    let key_val = std::env::var("TREASURY_AUTHORITY_KEY").unwrap_or_else(|_| {
        eprintln!("[treasury_signer] TREASURY_AUTHORITY_KEY is not set — refusing to run");
        std::process::exit(1);
    });
    let authority = load_keypair_from_env_value(&key_val).unwrap_or_else(|e| {
        eprintln!("[treasury_signer] TREASURY_AUTHORITY_KEY is set but invalid: {e}");
        std::process::exit(1);
    });

    let program_id_str =
        std::env::var("PROGRAM_ID").unwrap_or_else(|_| DEFAULT_PROGRAM_ID.to_string());
    let program_id = Pubkey::from_str(&program_id_str).unwrap_or_else(|e| {
        eprintln!("[treasury_signer] invalid PROGRAM_ID '{program_id_str}': {e}");
        std::process::exit(1);
    });
    let rpc_url = std::env::var("SOLANA_RPC_URL").unwrap_or_else(|_| DEFAULT_RPC_URL.to_string());

    println!("=== Treasury Withdrawal ===");
    println!("  Authority:   {}", authority.pubkey());
    println!("  Destination: {destination}");
    println!("  Amount:      {}", money::usdc(units));
    println!("  Reason:      {reason}");
    println!("  RPC:         {rpc_url}");
    println!("  Program:     {program_id}");
    print!("\nThis is irreversible. Type CONFIRM to proceed: ");
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    if input.trim() != "CONFIRM" {
        println!("Aborted — no transaction submitted.");
        std::process::exit(1);
    }

    let rpc = make_rpc(&rpc_url)?;
    let ixs = [
        create_usdc_account_ix(authority.pubkey(), destination),
        withdraw_treasury_usdc_ix(
            &program_id,
            &authority.pubkey(),
            &usdc_account(&destination),
            units,
        ),
    ];
    match sign_and_submit(&rpc, &authority, &ixs) {
        Ok(sig) => {
            println!("\n[treasury_signer] SUCCESS — signature: {sig}");
        }
        Err(e) => {
            eprintln!("\n[treasury_signer] FAILED: {e}");
            std::process::exit(1);
        }
    }
    Ok(())
}
