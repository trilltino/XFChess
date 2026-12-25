//! Dollar prices for wagered games, converted to lamports with Pyth's SOL/USD feed.
//!
//! The contract reads the price itself, so no client can lower the stake limit or the
//! platform fee. Free games never read it.
use crate::constants::{CONFIG_SEED, MAX_WAGER_AMOUNT};
use crate::errors::GameErrorCode;
use crate::state::ProgramConfig;
use anchor_lang::prelude::*;

/// Pyth's sponsored SOL/USD account. The address is the same on mainnet and devnet.
pub const SOL_USD_FEED: Pubkey = pubkey!("7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE");
/// The Pyth receiver program, which owns every price account.
pub const PYTH_RECEIVER: Pubkey = pubkey!("rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ");
/// Pyth's id for SOL/USD.
pub const SOL_USD_FEED_ID: [u8; 32] = [
    0xef, 0x0d, 0x8b, 0x6f, 0xda, 0x2c, 0xeb, 0xa4, 0x1d, 0xa1, 0x5d, 0x40, 0x95, 0xd1, 0xda, 0x39,
    0x2a, 0x0d, 0x2f, 0x8e, 0xd0, 0xc6, 0xc7, 0xbc, 0x0f, 0x4c, 0xfa, 0xc8, 0xc2, 0x80, 0xb5, 0x6d,
];
/// First eight bytes of every `PriceUpdateV2` account.
pub const PRICE_UPDATE_DISCRIMINATOR: [u8; 8] = [0x22, 0xf1, 0x23, 0x63, 0x9d, 0x7e, 0xf4, 0xcd];
/// `VerificationLevel::Full`: the price carries a full set of guardian signatures.
const FULLY_VERIFIED: u8 = 1;

/// Pyth refreshes the feed about once a minute.
pub const MAX_PRICE_AGE_SECS: i64 = 120;
/// Refuse a price whose uncertainty is above 1% of it.
const MAX_UNCERTAINTY_DIVISOR: u64 = 100;
/// A stake may fall this far below the minimum, because the price moves between the
/// player choosing "$2" and the transaction landing.
const MIN_STAKE_TOLERANCE_PERCENT: u64 = 2;

const LAMPORTS_PER_SOL: u128 = 1_000_000_000;
const CENTS_PER_USD: u128 = 100;

/// One SOL in dollars: `price * 10^-decimals`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolPrice {
    price: u64,
    decimals: u32,
}

impl SolPrice {
    /// Lamports worth `cents` US cents, rounded up.
    pub fn lamports(&self, cents: u64) -> Result<u64> {
        let scale = 10u128
            .checked_pow(self.decimals)
            .ok_or(GameErrorCode::ArithmeticOverflow)?;
        let numerator = u128::from(cents)
            .checked_mul(LAMPORTS_PER_SOL)
            .and_then(|v| v.checked_mul(scale))
            .ok_or(GameErrorCode::ArithmeticOverflow)?;
        let denominator = u128::from(self.price)
            .checked_mul(CENTS_PER_USD)
            .ok_or(GameErrorCode::ArithmeticOverflow)?;
        require!(denominator > 0, GameErrorCode::PriceUnavailable);
        u64::try_from(numerator.div_ceil(denominator))
            .map_err(|_| error!(GameErrorCode::ArithmeticOverflow))
    }
}

fn bytes<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    at.checked_add(N)
        .and_then(|end| data.get(at..end))
        .and_then(|slice| slice.try_into().ok())
        .ok_or_else(|| error!(GameErrorCode::PriceUnavailable))
}

/// Reads a `PriceUpdateV2`: discriminator (8), write authority (32), verification level
/// (1 when full), then feed id, price, confidence, exponent and publish time.
fn parse_price(data: &[u8], now: i64) -> Result<SolPrice> {
    require!(
        bytes::<8>(data, 0)? == PRICE_UPDATE_DISCRIMINATOR
            && bytes::<1>(data, 40)? == [FULLY_VERIFIED]
            && bytes::<32>(data, 41)? == SOL_USD_FEED_ID,
        GameErrorCode::PriceUnavailable
    );
    let price = i64::from_le_bytes(bytes(data, 73)?);
    let confidence = u64::from_le_bytes(bytes(data, 81)?);
    let exponent = i32::from_le_bytes(bytes(data, 89)?);
    let published_at = i64::from_le_bytes(bytes(data, 93)?);

    require!(price > 0 && exponent <= 0, GameErrorCode::PriceUnavailable);
    let price = price.unsigned_abs();
    require!(
        now.saturating_sub(published_at) <= MAX_PRICE_AGE_SECS,
        GameErrorCode::PriceTooOld
    );
    require!(
        confidence <= price / MAX_UNCERTAINTY_DIVISOR,
        GameErrorCode::PriceTooUncertain
    );
    Ok(SolPrice {
        price,
        decimals: exponent.unsigned_abs(),
    })
}

fn read_sol_price(feed: &AccountInfo<'_>, now: i64) -> Result<SolPrice> {
    require!(
        *feed.key == SOL_USD_FEED && *feed.owner == PYTH_RECEIVER,
        GameErrorCode::PriceUnavailable
    );
    parse_price(&feed.try_borrow_data()?, now)
}

fn read_config(info: &AccountInfo<'_>) -> Result<ProgramConfig> {
    let expected = Pubkey::find_program_address(&[CONFIG_SEED], &crate::ID).0;
    require!(
        *info.key == expected && info.owner == &crate::ID,
        GameErrorCode::WagerPricingAccountsMissing
    );
    ProgramConfig::try_deserialize(&mut &info.try_borrow_data()?[..])
}

/// Checks a new game's stake and returns its platform fee in lamports.
///
/// A wagered game must pass the settings account, then the SOL/USD feed, as its first two
/// extra accounts. A free game needs neither and pays no fee.
pub fn check_stake_and_fee(
    wager_amount: u64,
    extra_accounts: &[AccountInfo<'_>],
    now: i64,
) -> Result<u64> {
    if wager_amount == 0 {
        return Ok(0);
    }
    let [config, feed, ..] = extra_accounts else {
        return err!(GameErrorCode::WagerPricingAccountsMissing);
    };
    let config = read_config(config)?;
    require!(
        wager_amount <= config.max_wager_amount.min(MAX_WAGER_AMOUNT),
        GameErrorCode::WagerTooHigh
    );

    let sol = read_sol_price(feed, now)?;
    let minimum = sol.lamports(config.min_wager_cents())?;
    let tolerance = minimum / 100 * MIN_STAKE_TOLERANCE_PERCENT;
    require!(
        wager_amount >= minimum.saturating_sub(tolerance),
        GameErrorCode::StakeTooLow
    );

    let fee = sol.lamports(config.platform_fee_cents())?;
    require!(
        fee <= config.max_platform_fee_lamports,
        GameErrorCode::PlatformFeeTooLarge
    );
    Ok(fee)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn feed(price: i64, confidence: u64, published_at: i64) -> Vec<u8> {
        let mut data = PRICE_UPDATE_DISCRIMINATOR.to_vec();
        data.extend_from_slice(&[0; 32]);
        data.push(FULLY_VERIFIED);
        data.extend_from_slice(&SOL_USD_FEED_ID);
        data.extend_from_slice(&price.to_le_bytes());
        data.extend_from_slice(&confidence.to_le_bytes());
        data.extend_from_slice(&(-8i32).to_le_bytes());
        data.extend_from_slice(&published_at.to_le_bytes());
        data.resize(134, 0);
        data
    }

    #[test]
    fn dollars_become_lamports_at_the_feed_price() -> Result<()> {
        let sol = parse_price(&feed(6_100_000_000, 1_000_000, NOW), NOW)?;
        assert_eq!(sol.lamports(200)?, 32_786_886); // $2.00 at $61
        assert_eq!(sol.lamports(25)?, 4_098_361); // $0.25 at $61
        Ok(())
    }

    #[test]
    fn unusable_prices_are_refused() {
        let good = feed(6_100_000_000, 1_000_000, NOW);
        assert!(parse_price(&good, NOW + MAX_PRICE_AGE_SECS).is_ok());
        assert!(parse_price(&good, NOW + MAX_PRICE_AGE_SECS + 1).is_err());
        assert!(parse_price(&feed(0, 0, NOW), NOW).is_err());
        assert!(parse_price(&feed(-1, 0, NOW), NOW).is_err());
        assert!(parse_price(&feed(6_100_000_000, 61_000_001, NOW), NOW).is_err());
        assert!(parse_price(&good[..90], NOW).is_err());
        // 0 discriminator, 40 verification level, 41 feed id.
        for at in [0, 40, 41] {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(parse_price(&bad, NOW).is_err(), "byte {at}");
        }
    }
}
