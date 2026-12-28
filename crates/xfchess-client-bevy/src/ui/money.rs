//! Money as players read it: "12.34 USDC", always two decimals.
//!
//! Stakes, fees and prizes move in SOL. The figure shown is their value at Pyth's
//! SOL/USD price, the feed the contract prices stakes with. The rate is kept here so
//! that any text, in or out of a system, is converted the same way.

use std::sync::atomic::{AtomicU64, Ordering};

/// The bits of the dollar price of one SOL; 0.0 while no price is known.
static USD_PER_SOL: AtomicU64 = AtomicU64::new(0);

pub fn set_rate(usd_per_sol: Option<f64>) {
    let value = usd_per_sol.filter(|r| r.is_finite() && *r > 0.0);
    USD_PER_SOL.store(value.unwrap_or(0.0).to_bits(), Ordering::Relaxed);
}

pub fn rate() -> Option<f64> {
    let value = f64::from_bits(USD_PER_SOL.load(Ordering::Relaxed));
    (value > 0.0).then_some(value)
}

fn format(sol: f64, usd_per_sol: Option<f64>) -> String {
    match usd_per_sol {
        _ if sol == 0.0 => "0.00 USDC".to_string(),
        Some(rate) => format!("{:.2} USDC", sol * rate),
        // Never a guess: without a price there is no figure.
        None => "— USDC".to_string(),
    }
}

/// An amount of SOL.
pub fn sol(amount: f64) -> String {
    format(amount, rate())
}

/// An amount of lamports.
pub fn lamports(amount: u64) -> String {
    sol(amount as f64 / 1e9)
}

#[cfg(test)]
mod tests {
    use super::format;

    #[test]
    fn amounts_read_in_usdc_to_two_places() {
        assert_eq!(format(0.5, Some(150.0)), "75.00 USDC");
        assert_eq!(format(0.0123, Some(100.0)), "1.23 USDC");
        assert_eq!(format(0.0, None), "0.00 USDC");
        assert_eq!(format(1.0, None), "— USDC");
    }
}
