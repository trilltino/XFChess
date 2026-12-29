//! What a wagered game costs right now, read from the contract's own settings account, so
//! the server never shows a different minimum stake or fee from the one it applies.

use solana_sdk::pubkey::Pubkey;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use xfchess_platform_api::money::{UNITS_PER_CENT, UNITS_PER_USDC};

/// The contract's own values while the settings account holds 0.
const DEFAULT_MIN_WAGER_CENTS: u32 = 200;
const DEFAULT_PLATFORM_FEE_CENTS: u32 = 25;
/// The contract's `MAX_WAGER_UNITS`.
const MAX_WAGER_UNITS: u64 = 100 * UNITS_PER_USDC;
const CACHE_FOR: Duration = Duration::from_secs(30);

/// All in USDC units; the stake limits are per player, the fee is per game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct WagerPrices {
    pub min_wager_units: u64,
    pub max_wager_units: u64,
    pub platform_fee_units: u64,
}

fn read<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at + N)?.try_into().ok()
}

/// The minimum stake and platform fee in US cents, from the settings account. They follow
/// the fair play settings: see `WagerWait::parse` for the layout before them.
fn cents(config: &[u8]) -> Option<(u32, u32)> {
    const MIN_WAGER: usize = 8 + 6 * 32 + 8 * 8 + 1 + 32 + 8 + 8;
    let or_default = |value, default| if value == 0 { default } else { value };
    Some((
        or_default(
            u32::from_le_bytes(read(config, MIN_WAGER)?),
            DEFAULT_MIN_WAGER_CENTS,
        ),
        or_default(
            u32::from_le_bytes(read(config, MIN_WAGER + 4)?),
            DEFAULT_PLATFORM_FEE_CENTS,
        ),
    ))
}

fn parse(config: &[u8]) -> Option<WagerPrices> {
    let (min_wager, platform_fee) = cents(config)?;
    Some(WagerPrices {
        min_wager_units: u64::from(min_wager) * UNITS_PER_CENT,
        max_wager_units: MAX_WAGER_UNITS,
        platform_fee_units: u64::from(platform_fee) * UNITS_PER_CENT,
    })
}

/// Reads the settings. Blocking.
pub fn fetch(
    rpc: &solana_client::rpc_client::RpcClient,
    program_id: &Pubkey,
) -> Option<WagerPrices> {
    let config = rpc
        .get_account(&crate::signing::solana::config_pda(program_id))
        .ok()?;
    if config.owner != *program_id {
        return None;
    }
    parse(&config.data)
}

static CACHED: Mutex<Option<(Instant, WagerPrices)>> = Mutex::new(None);

/// The current prices, read at most every 30 seconds. `None` when they cannot be read.
pub async fn current(rpc_url: &str, program_id: &Pubkey) -> Option<WagerPrices> {
    if let Ok(guard) = CACHED.lock() {
        if let Some((at, prices)) = *guard {
            if at.elapsed() < CACHE_FOR {
                return Some(prices);
            }
        }
    }
    let (rpc_url, program_id) = (rpc_url.to_string(), *program_id);
    let prices = tokio::task::spawn_blocking(move || {
        fetch(
            &crate::signing::solana::make_rpc(&rpc_url).ok()?,
            &program_id,
        )
    })
    .await
    .ok()
    .flatten()?;
    if let Ok(mut guard) = CACHED.lock() {
        *guard = Some((Instant::now(), prices));
    }
    Some(prices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_match_the_contract() {
        let mut config = vec![0; 329];
        let prices = |min, fee| {
            Some(WagerPrices {
                min_wager_units: min,
                max_wager_units: 100_000_000,
                platform_fee_units: fee,
            })
        };
        assert_eq!(parse(&config), prices(2_000_000, 250_000));
        config[313..317].copy_from_slice(&500u32.to_le_bytes());
        config[317..321].copy_from_slice(&40u32.to_le_bytes());
        assert_eq!(parse(&config), prices(5_000_000, 400_000));
        assert_eq!(parse(&config[..310]), None);
    }
}
