pub mod accounts;
mod budget;
pub mod flows;
pub mod instructions;
pub mod moves;
pub mod recovery;
pub mod rpc;
pub mod wallets;

pub use accounts::{fetch_profile_elo, fetch_tournament_places, TOURNAMENT_STATUS_COMPLETED};
pub use budget::apply_compute_budget;
pub use rpc::{base_client, er_client, get_blockhash_for_accounts, with_retry};

pub const PROGRAM_ID: &str = "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N";

pub const BASE_RPC_URL: &str = "https://api.devnet.solana.com";

pub const ER_RPC_URL: &str = "https://devnet-router.magicblock.app";

/// XFChess reimbursement accounting, independent of MagicBlock deployment pricing.
pub const CONTRACT_ER_SESSION_REIMBURSEMENT: u64 = 300_000;

pub const MASTER_MIN_BALANCE: u64 = 50_000_000;

pub const CHILD_FUNDING_AMOUNT: u64 = 50_000_000;

/// The operator's keypair folder: `XFCHESS_KEYS_DIR`, else `~/.xfchess/keys`. It sits
/// outside the repository so nothing that copies or reads the project folder sees the keys.
pub fn keys_dir() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("XFCHESS_KEYS_DIR") {
        return dir.into();
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .unwrap_or_default();
    std::path::PathBuf::from(home).join(".xfchess").join("keys")
}

pub const MASTER_KEYPAIR_FILE: &str = "program-authority.json";

pub const CHILDREN_KEYPAIR_FILE: &str = "er-cu-children.json";

pub const RPC_RETRY_COUNT: u32 = 5;

pub const RPC_RETRY_DELAY_MS: u64 = 2_000;

pub fn unique_id() -> anyhow::Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}
