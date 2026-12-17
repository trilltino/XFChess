use crate::config::Tuning;
use crate::types::Complexity;

pub fn classify(top1_cp: i32, top2_cp: i32, tuning: &Tuning) -> Complexity {
    let delta = (i64::from(top1_cp) - i64::from(top2_cp)).abs();
    if delta < i64::from(tuning.forced_delta_cp) {
        Complexity::Forced
    } else if delta < i64::from(tuning.complex_delta_cp) {
        Complexity::Simple
    } else {
        Complexity::Complex
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gap_between_the_two_best_moves_sets_the_class() {
        let tuning = Tuning::default();
        let class = |gap| classify(100, 100 - gap, &tuning);
        assert_eq!(class(tuning.forced_delta_cp - 1), Complexity::Forced);
        assert_eq!(class(tuning.forced_delta_cp), Complexity::Simple);
        assert_eq!(class(tuning.complex_delta_cp - 1), Complexity::Simple);
        assert_eq!(class(tuning.complex_delta_cp), Complexity::Complex);
    }
}
