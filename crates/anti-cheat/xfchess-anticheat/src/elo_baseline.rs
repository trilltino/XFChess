/// Expected average centipawn loss and its standard deviation for a rating, between the
/// two nearest rows of `table` (`Tuning::elo_baseline`, sorted by Elo).
pub fn expected_cpl(elo: u32, table: &[(u32, f64, f64)]) -> (f64, f64) {
    let (Some(first), Some(last)) = (table.first(), table.last()) else {
        return (0.0, 0.0);
    };
    if elo <= first.0 {
        return (first.1, first.2);
    }
    for window in table.windows(2) {
        let (lo_elo, lo_cpl, lo_sig) = window[0];
        let (hi_elo, hi_cpl, hi_sig) = window[1];
        if elo >= lo_elo && elo < hi_elo {
            let t = f64::from(elo - lo_elo) / f64::from(hi_elo - lo_elo);
            return (
                lo_cpl + t * (hi_cpl - lo_cpl),
                lo_sig + t * (hi_sig - lo_sig),
            );
        }
    }
    (last.1, last.2)
}

pub fn cpl_vs_elo_signal(elo: u32, observed_cpl: f64, table: &[(u32, f64, f64)]) -> f64 {
    let (expected, sigma) = expected_cpl(elo, table);
    if sigma <= 0.0 {
        return 0.0;
    }
    // Positive z means player is playing BETTER than expected (more suspicious)
    let z = (expected - observed_cpl) / sigma;
    sigmoid(z)
}

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &[(u32, f64, f64)] = &[(1_000, 100.0, 20.0), (2_000, 20.0, 4.0)];

    #[test]
    fn interpolates_between_rows_and_clamps_outside_them() {
        assert_eq!(expected_cpl(1_000, TABLE), (100.0, 20.0));
        assert_eq!(expected_cpl(1_500, TABLE), (60.0, 12.0));
        assert_eq!(expected_cpl(400, TABLE), (100.0, 20.0));
        assert_eq!(expected_cpl(2_000, TABLE), (20.0, 4.0));
        assert_eq!(expected_cpl(3_000, TABLE), (20.0, 4.0));
    }

    #[test]
    fn signal_is_high_when_unusually_good() {
        let signal = cpl_vs_elo_signal(1_500, 5.0, TABLE);
        assert!(signal > 0.9, "signal={signal}");
    }

    #[test]
    fn signal_is_neutral_when_expected() {
        let signal = cpl_vs_elo_signal(1_500, 60.0, TABLE);
        assert!((signal - 0.5).abs() < 0.01, "signal={signal}");
    }

    #[test]
    fn empty_table_gives_no_signal() {
        assert_eq!(cpl_vs_elo_signal(1_500, 5.0, &[]), 0.0);
    }
}
