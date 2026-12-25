//! What a wagered game costs right now, read from the same two accounts the contract
//! reads (its settings and Pyth's SOL/USD feed), so the server never shows a different
//! minimum stake or fee from the one the contract applies.

use solana_sdk::pubkey::Pubkey;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SOL_USD_FEED: Pubkey = Pubkey::from_str_const("7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE");
const PYTH_RECEIVER: Pubkey = Pubkey::from_str_const("rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ");
/// The contract's own values while the settings account holds 0.
const DEFAULT_MIN_WAGER_CENTS: u32 = 200;
const DEFAULT_PLATFORM_FEE_CENTS: u32 = 25;
/// What a finished game's pot repays: the MagicBlock session (3,000,000), the create,
/// join, delegate and undelegate fees (20,000) and the settlement fee (10,000).
pub const NETWORK_COST_LAMPORTS: u64 = 3_030_000;
const CACHE_FOR: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct WagerPrices {
    pub min_wager_usd_cents: u32,
    pub platform_fee_usd_cents: u32,
    pub min_wager_lamports: u64,
    pub platform_fee_lamports: u64,
    pub network_cost_lamports: u64,
}

fn read<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at + N)?.try_into().ok()
}

/// The minimum stake and platform fee in US cents, from the settings account. They follow
/// the fair play settings: see `WagerWait::parse` for the layout before them.
pub fn cents(config: &[u8]) -> Option<(u32, u32)> {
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

/// One SOL as (price, decimals), from a fully verified `PriceUpdateV2`.
fn sol_price(feed: &[u8]) -> Option<(u64, u32)> {
    if read::<1>(feed, 40)? != [1] {
        return None;
    }
    let price = u64::try_from(i64::from_le_bytes(read(feed, 73)?)).ok()?;
    let exponent = i32::from_le_bytes(read(feed, 89)?);
    (price > 0 && exponent <= 0).then_some((price, exponent.unsigned_abs()))
}

fn lamports((price, decimals): (u64, u32), cents: u32) -> Option<u64> {
    let numerator = u128::from(cents)
        .checked_mul(1_000_000_000)?
        .checked_mul(10u128.checked_pow(decimals)?)?;
    u64::try_from(numerator.div_ceil(u128::from(price) * 100)).ok()
}

pub fn parse(config: &[u8], feed: &[u8]) -> Option<WagerPrices> {
    let (min_wager_usd_cents, platform_fee_usd_cents) = cents(config)?;
    let sol = sol_price(feed)?;
    Some(WagerPrices {
        min_wager_usd_cents,
        platform_fee_usd_cents,
        min_wager_lamports: lamports(sol, min_wager_usd_cents)?,
        platform_fee_lamports: lamports(sol, platform_fee_usd_cents)?,
        network_cost_lamports: NETWORK_COST_LAMPORTS,
    })
}

/// Reads both accounts. Blocking.
pub fn fetch(
    rpc: &solana_client::rpc_client::RpcClient,
    program_id: &Pubkey,
) -> Option<WagerPrices> {
    let config = crate::signing::solana::config_pda(program_id);
    let accounts = rpc.get_multiple_accounts(&[config, SOL_USD_FEED]).ok()?;
    let [Some(config), Some(feed)] = accounts.as_slice() else {
        return None;
    };
    if config.owner != *program_id || feed.owner != PYTH_RECEIVER {
        return None;
    }
    parse(&config.data, &feed.data)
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

    fn feed(price: i64) -> Vec<u8> {
        let mut data = vec![0; 134];
        data[40] = 1;
        data[73..81].copy_from_slice(&price.to_le_bytes());
        data[89..93].copy_from_slice(&(-8i32).to_le_bytes());
        data
    }

    #[test]
    fn prices_match_the_contract() -> Result<(), &'static str> {
        let mut config = vec![0; 329];
        // The contract's own test expects these two numbers at $61 per SOL.
        let prices = parse(&config, &feed(6_100_000_000)).ok_or("defaults")?;
        assert_eq!(prices.min_wager_lamports, 32_786_886);
        assert_eq!(prices.platform_fee_lamports, 4_098_361);

        config[313..317].copy_from_slice(&500u32.to_le_bytes());
        config[317..321].copy_from_slice(&40u32.to_le_bytes());
        assert_eq!(cents(&config), Some((500, 40)));
        assert_eq!(parse(&config, &feed(0)), None);
        assert_eq!(parse(&config[..310], &feed(6_100_000_000)), None);
        Ok(())
    }
}
