//! USDC amounts as players read and type them. Every screen and message uses this module,
//! so the same amount always looks the same.
//!
//! An amount is held in USDC units (one millionth of a USDC) and shown to the cent, rounded
//! down: nobody is ever shown more than they have.

use std::fmt;

pub const UNITS_PER_USDC: u64 = 1_000_000;
pub const UNITS_PER_CENT: u64 = 10_000;

/// `5.00`, rounded down to the cent.
pub fn amount(units: u64) -> String {
    let cents = units / UNITS_PER_CENT;
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// `5.00 USDC`, rounded down to the cent.
pub fn usdc(units: u64) -> String {
    format!("{} USDC", amount(units))
}

/// [`usdc`], and on the test network a reminder that the money is not real.
pub fn usdc_on(units: u64, test_network: bool) -> String {
    if test_network {
        format!("{} test USDC (no cash value)", amount(units))
    } else {
        usdc(units)
    }
}

/// What is missing to pay `needed`, rounded up to the cent so that topping up by the shown
/// amount is enough. `None` when `held` already covers it.
pub fn shortfall(held: u64, needed: u64) -> Option<u64> {
    let missing = needed.checked_sub(held).filter(|missing| *missing > 0)?;
    Some(
        missing
            .div_ceil(UNITS_PER_CENT)
            .saturating_mul(UNITS_PER_CENT),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountError {
    /// Not a plain number such as `5`, `5.5` or `5.25`.
    NotANumber,
    /// More than two decimals.
    BelowOneCent,
    TooLarge,
}

impl fmt::Display for AmountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotANumber => "Enter an amount such as 5 or 5.25",
            Self::BelowOneCent => "Amounts go down to one cent (0.01 USDC)",
            Self::TooLarge => "That amount is too large",
        })
    }
}

impl std::error::Error for AmountError {}

/// Reads what a person typed (`5`, `5.5`, `5.25`) as USDC units, without going through a
/// floating point number.
pub fn parse(text: &str) -> Result<u64, AmountError> {
    let text = text.trim();
    let (whole, decimals) = text.split_once('.').unwrap_or((text, ""));
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    if (whole.is_empty() && decimals.is_empty()) || !digits(whole) || !digits(decimals) {
        return Err(AmountError::NotANumber);
    }
    if decimals.len() > 2 {
        return Err(AmountError::BelowOneCent);
    }
    let number = |part: &str| -> Result<u64, AmountError> {
        if part.is_empty() {
            return Ok(0);
        }
        part.parse().map_err(|_| AmountError::TooLarge)
    };
    let cents = number(&format!("{decimals:0<2}"))?;
    number(whole)?
        .checked_mul(100)
        .and_then(|whole| whole.checked_add(cents))
        .and_then(|cents| cents.checked_mul(UNITS_PER_CENT))
        .ok_or(AmountError::TooLarge)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_show_two_decimals_and_never_round_up() {
        assert_eq!(usdc(5_000_000), "5.00 USDC");
        assert_eq!(usdc(250_000), "0.25 USDC");
        assert_eq!(usdc(1_999_999), "1.99 USDC");
        assert_eq!(usdc(9_999), "0.00 USDC");
        assert_eq!(usdc_on(5_000_000, false), "5.00 USDC");
        assert_eq!(usdc_on(5_000_000, true), "5.00 test USDC (no cash value)");
    }

    #[test]
    fn typed_amounts_become_exact_units() {
        assert_eq!(parse("5"), Ok(5_000_000));
        assert_eq!(parse(" 2.5 "), Ok(2_500_000));
        assert_eq!(parse(".25"), Ok(250_000));
        assert_eq!(parse("100."), Ok(100_000_000));
        assert_eq!(parse("0.29"), Ok(290_000));
        assert_eq!(parse("0.001"), Err(AmountError::BelowOneCent));
        for bad in ["", ".", "-1", "1e3", "five", "1,50", "+2", "1.2.3"] {
            assert_eq!(parse(bad), Err(AmountError::NotANumber), "{bad}");
        }
        assert_eq!(parse("99999999999999999"), Err(AmountError::TooLarge));
        assert_eq!(parse("99999999999999999999999"), Err(AmountError::TooLarge));
    }

    #[test]
    fn a_shortfall_is_enough_to_pay_with() {
        assert_eq!(shortfall(5_000_000, 5_000_000), None);
        assert_eq!(shortfall(6_000_000, 5_000_000), None);
        assert_eq!(shortfall(1_250_000, 5_000_000), Some(3_750_000));
        assert_eq!(shortfall(4_999_999, 5_000_000), Some(10_000));
    }
}
