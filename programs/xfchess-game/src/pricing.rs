//! Prices for wagered games. A dollar price is the same number of USDC, so nothing here
//! depends on an exchange rate.
use crate::constants::{
    CONFIG_SEED, MAX_PLATFORM_FEE_UNITS, MAX_WAGER_AMOUNT, USDC_UNITS_PER_CENT,
};
use crate::errors::GameErrorCode;
use crate::state::ProgramConfig;
use anchor_lang::prelude::*;

fn units(cents: u64) -> Result<u64> {
    cents
        .checked_mul(USDC_UNITS_PER_CENT)
        .ok_or_else(|| error!(GameErrorCode::ArithmeticOverflow))
}

/// Amounts players choose are whole cents, so what they see is exactly what they pay.
pub fn require_whole_cents(amount: u64) -> Result<()> {
    require!(
        amount.is_multiple_of(USDC_UNITS_PER_CENT),
        GameErrorCode::NotWholeCents
    );
    Ok(())
}

fn read_config(info: &AccountInfo<'_>) -> Result<ProgramConfig> {
    let expected = Pubkey::find_program_address(&[CONFIG_SEED], &crate::ID).0;
    require!(
        *info.key == expected && info.owner == &crate::ID,
        GameErrorCode::WagerPricingAccountsMissing
    );
    ProgramConfig::try_deserialize(&mut &info.try_borrow_data()?[..])
}

/// Checks a stake against the settings and returns the platform fee, both in USDC units.
fn stake_and_fee(wager_amount: u64, config: &ProgramConfig) -> Result<u64> {
    require_whole_cents(wager_amount)?;
    require!(
        wager_amount <= config.max_wager_amount.min(MAX_WAGER_AMOUNT),
        GameErrorCode::WagerTooHigh
    );
    require!(
        wager_amount >= units(config.min_wager_cents())?,
        GameErrorCode::StakeTooLow
    );
    let fee = units(config.platform_fee_cents())?;
    require!(
        fee <= config.max_platform_fee_units.min(MAX_PLATFORM_FEE_UNITS) && fee <= wager_amount,
        GameErrorCode::PlatformFeeTooLarge
    );
    Ok(fee)
}

/// Checks a new game's stake and returns its platform fee in USDC units.
///
/// A wagered game must pass the settings account as its first extra account. A free game
/// needs no extra accounts and pays no fee.
pub fn check_stake_and_fee(wager_amount: u64, extra_accounts: &[AccountInfo<'_>]) -> Result<u64> {
    if wager_amount == 0 {
        return Ok(0);
    }
    let config = extra_accounts
        .first()
        .ok_or(GameErrorCode::WagerPricingAccountsMissing)?;
    stake_and_fee(wager_amount, &read_config(config)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Result<ProgramConfig> {
        let mut config =
            ProgramConfig::try_deserialize_unchecked(&mut &[0u8; ProgramConfig::LEN][..])?;
        // What the live settings account holds from the SOL days: 10 SOL and 1 SOL.
        config.max_wager_amount = 10_000_000_000;
        config.max_platform_fee_units = 1_000_000_000;
        Ok(config)
    }

    #[test]
    fn stakes_run_from_two_to_a_hundred_dollars_in_whole_cents() -> Result<()> {
        let config = config()?;
        for stake in [2_000_000, 2_010_000, 100_000_000] {
            assert_eq!(stake_and_fee(stake, &config)?, 250_000);
        }
        for stake in [1_990_000, 2_000_001, 100_010_000] {
            assert!(stake_and_fee(stake, &config).is_err(), "{stake}");
        }
        Ok(())
    }

    #[test]
    fn a_fee_above_its_limit_or_the_stake_is_refused() -> Result<()> {
        let mut config = config()?;
        config.platform_fee_usd_cents = 201;
        assert!(stake_and_fee(2_000_000, &config).is_err());
        config.platform_fee_usd_cents = 1_001;
        assert!(stake_and_fee(100_000_000, &config).is_err());
        Ok(())
    }
}
