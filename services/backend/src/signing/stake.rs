//! What each player staked on a game. A stake is in USDC; a game from before USDC keeps its
//! SOL stake, marked as such everywhere, so its lamports are never read as dollars.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Currency {
    #[default]
    #[serde(rename = "USDC")]
    Usdc,
    #[serde(rename = "SOL")]
    Sol,
}

impl Currency {
    /// As the database stores it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Usdc => "USDC",
            Self::Sol => "SOL",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stake {
    amount: u64,
    currency: Currency,
}

impl Stake {
    pub const NONE: Stake = Stake {
        amount: 0,
        currency: Currency::Usdc,
    };

    pub fn usdc(units: u64) -> Self {
        Self {
            amount: units,
            currency: Currency::Usdc,
        }
    }

    pub fn sol(lamports: u64) -> Self {
        Self {
            amount: lamports,
            currency: Currency::Sol,
        }
    }

    /// A stake read back from a table with `stake_units` and `currency` columns, and the
    /// older column that holds lamports.
    pub fn stored(currency: &str, units: i64, lamports: i64) -> Self {
        if currency == Currency::Usdc.as_str() {
            Self::usdc(u64::try_from(units).unwrap_or(0))
        } else {
            Self::sol(u64::try_from(lamports).unwrap_or(0))
        }
    }

    pub fn is_staked(self) -> bool {
        self.amount > 0
    }

    pub fn currency(self) -> Currency {
        self.currency
    }

    /// The stake in USDC units; zero for one in SOL.
    pub fn usdc_units(self) -> u64 {
        match self.currency {
            Currency::Usdc => self.amount,
            Currency::Sol => 0,
        }
    }

    /// The stake in lamports; zero for one in USDC.
    pub fn lamports(self) -> u64 {
        match self.currency {
            Currency::Usdc => 0,
            Currency::Sol => self.amount,
        }
    }

    /// The amount in the smallest unit of its currency, as the program compares it.
    pub fn raw(self) -> u64 {
        self.amount
    }
}

/// What a finished game pays the winner, or each player after a draw: the pot less our
/// fee, in USDC units.
pub fn payout_units(stake: Stake, platform_fee: u64, has_winner: bool) -> u64 {
    let net = stake
        .usdc_units()
        .saturating_mul(2)
        .saturating_sub(platform_fee);
    if has_winner {
        net
    } else {
        net / 2
    }
}

/// `value` for an SQLite integer column.
pub fn column(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payouts_take_the_fee_off_the_pot() {
        let five = Stake::usdc(5_000_000);
        assert_eq!(payout_units(five, 250_000, true), 9_750_000);
        assert_eq!(payout_units(five, 250_000, false), 4_875_000);
        assert_eq!(payout_units(Stake::NONE, 0, true), 0);
        assert_eq!(payout_units(Stake::sol(5_000_000), 250_000, true), 0);
    }

    #[test]
    fn an_old_sol_stake_is_never_read_as_dollars() {
        // A row written before the currency column: the column's default is SOL.
        let old = Stake::stored("SOL", 0, 500_000_000);
        assert!(old.is_staked());
        assert_eq!((old.usdc_units(), old.lamports()), (0, 500_000_000));

        let new = Stake::stored("USDC", 5_000_000, 0);
        assert_eq!((new.usdc_units(), new.lamports()), (5_000_000, 0));
        assert!(!Stake::NONE.is_staked());
    }
}
