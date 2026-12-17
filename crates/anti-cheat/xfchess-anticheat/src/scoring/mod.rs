use crate::config::Tuning;
use crate::types::{SignalValues, Verdict};

pub fn score(signals: &SignalValues, tuning: &Tuning) -> (f64, Verdict) {
    let s = tuning.weight_timing * signals.timing_anomaly
        + tuning.weight_cpl_vs_elo * signals.cpl_vs_elo
        + tuning.weight_t1_rate * signals.t1_rate
        + tuning.weight_blur * signals.blur_rate;
    let clamped = s.clamp(0.0, 1.0);
    let verdict = Verdict::from_score(clamped, tuning);
    (clamped, verdict)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{SignalValues, Verdict};

    fn signals(t: f64, c: f64, r: f64) -> SignalValues {
        SignalValues {
            timing_anomaly: t,
            cpl_vs_elo: c,
            t1_rate: r,
            avg_cpl: 10.0,
            complex_ply_count: 10,
            blur_rate: 0.0,
            timing_source: crate::types::TimingSource::Server,
        }
    }

    #[test]
    fn clean_when_all_zero() {
        let (s, v) = score(&signals(0.0, 0.0, 0.0), &Tuning::default());
        assert_eq!(s, 0.0);
        assert_eq!(v, Verdict::Clean);
    }

    #[test]
    fn flag_when_all_high() {
        let (s, v) = score(&signals(1.0, 1.0, 1.0), &Tuning::default());
        assert!(s >= Tuning::default().flag_threshold);
        assert_eq!(v, Verdict::Flag);
    }

    #[test]
    fn review_at_midpoint() {
        let (_, v) = score(&signals(0.7, 0.7, 0.7), &Tuning::default());
        assert_eq!(v, Verdict::Review);
    }

    #[test]
    fn blur_escalates_borderline_evidence() {
        // 0.7 engine evidence = Review on its own; full blur pushes it to Flag.
        let mut s = signals(0.7, 0.7, 0.7);
        s.blur_rate = 1.0;
        let (score_val, v) = score(&s, &Tuning::default());
        assert!(
            score_val >= Tuning::default().flag_threshold,
            "score {score_val}"
        );
        assert_eq!(v, Verdict::Flag);
    }

    #[test]
    fn blur_alone_never_flags() {
        let mut s = signals(0.0, 0.0, 0.0);
        s.blur_rate = 1.0;
        let (score_val, v) = score(&s, &Tuning::default());
        assert!(
            score_val < Tuning::default().review_threshold,
            "score {score_val}"
        );
        assert_eq!(v, Verdict::Clean);
    }
}
