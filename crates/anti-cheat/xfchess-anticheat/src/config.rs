use serde::{Deserialize, Serialize};

use crate::error::{AcError, AcResult};

/// Names the JSON file holding the private [`Tuning`] values.
pub const TUNING_FILE_VAR: &str = "AC_TUNING_FILE";

#[derive(Debug, Clone)]
pub struct AcConfig {
    pub stockfish_path: String,
    pub analysis_depth: u8,
    pub movetime_ms: u64,
    pub worker_count: usize,
    pub reports_dir: String,
    pub queue_capacity: usize,
    pub max_attempts: u32,
    pub tuning: Tuning,
}

impl Default for AcConfig {
    fn default() -> Self {
        Self {
            stockfish_path: "stockfish".into(),
            analysis_depth: 18,
            movetime_ms: 2_000,
            worker_count: 2,
            reports_dir: "reports".into(),
            queue_capacity: 512,
            max_attempts: 3,
            tuning: Tuning::default(),
        }
    }
}

/// Every number that decides whether a game looks suspicious.
///
/// This repository is public, so the values the server uses are not in it: they come
/// from the file named by `AC_TUNING_FILE`. [`Tuning::default`] holds round example
/// values for development and tests. Do not copy real values into the code, tests or
/// docs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tuning {
    /// Evaluation gap between the two best moves below which a ply is forced.
    pub forced_delta_cp: i32,
    /// Gap from which a ply is complex.
    pub complex_delta_cp: i32,
    /// Games with fewer complex plies are never scored.
    pub min_complex_plies: u32,

    pub review_threshold: f64,
    pub flag_threshold: f64,

    pub weight_timing: f64,
    pub weight_cpl_vs_elo: f64,
    pub weight_t1_rate: f64,
    pub weight_blur: f64,

    pub timing: TimingTuning,
    pub screen: ScreenTuning,
    pub cross_game: CrossGameTuning,

    /// `[elo, expected average centipawn loss, standard deviation]`, by rising Elo.
    pub elo_baseline: Vec<(u32, f64, f64)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimingTuning {
    pub fast_threshold_ms: u32,
    /// After this ply, `endgame_fast_threshold_ms` applies instead.
    pub endgame_ply: u32,
    pub endgame_fast_threshold_ms: u32,
    /// Share of a side's moves that need client think times before they are used.
    pub client_coverage_min: f64,
    /// Server timestamps closer together than this were sent as one batch.
    pub min_plausible_ms_per_ply: u64,
    /// Claimed think time may exceed the game's real duration by this factor.
    pub think_time_slack: f64,
}

/// The cheap first look that decides whether a casual game gets engine analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenTuning {
    pub min_samples: usize,
    pub book_plies_per_side: usize,
    pub suspicious_score: f64,
    /// Uniform timing only counts in games at least this slow on average.
    pub flat_min_mean_ms: f64,
    pub flat_strong_cv: f64,
    pub flat_strong_score: f64,
    pub flat_weak_cv: f64,
    pub flat_weak_score: f64,
    pub snap_move_ms: u32,
    pub no_snap_score: f64,
    pub blur_high_rate: f64,
    pub blur_high_score: f64,
    pub blur_medium_rate: f64,
    pub blur_medium_score: f64,
}

/// How a game is compared with the player's own recent games.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrossGameTuning {
    pub min_history: usize,
    pub z_alert: f64,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            forced_delta_cp: 10,
            complex_delta_cp: 40,
            min_complex_plies: 10,

            review_threshold: 0.50,
            flag_threshold: 0.75,

            weight_timing: 0.30,
            weight_cpl_vs_elo: 0.30,
            weight_t1_rate: 0.40,
            weight_blur: 0.20,

            timing: TimingTuning {
                fast_threshold_ms: 1_000,
                endgame_ply: 80,
                endgame_fast_threshold_ms: 500,
                client_coverage_min: 0.9,
                min_plausible_ms_per_ply: 250,
                think_time_slack: 1.5,
            },
            screen: ScreenTuning {
                min_samples: 10,
                book_plies_per_side: 5,
                suspicious_score: 0.5,
                flat_min_mean_ms: 5_000.0,
                flat_strong_cv: 0.2,
                flat_strong_score: 0.6,
                flat_weak_cv: 0.4,
                flat_weak_score: 0.3,
                snap_move_ms: 1_000,
                no_snap_score: 0.2,
                blur_high_rate: 0.8,
                blur_high_score: 0.6,
                blur_medium_rate: 0.5,
                blur_medium_score: 0.3,
            },
            cross_game: CrossGameTuning {
                min_history: 4,
                z_alert: 3.0,
            },
            elo_baseline: vec![
                (600, 300.0, 90.0),
                (1_200, 120.0, 36.0),
                (1_800, 40.0, 12.0),
                (2_400, 10.0, 3.0),
            ],
        }
    }
}

impl Tuning {
    pub fn from_json(json: &str) -> AcResult<Self> {
        let tuning: Self = serde_json::from_str(json)?;
        tuning.validate()?;
        Ok(tuning)
    }

    pub fn validate(&self) -> AcResult<()> {
        let share = |value: f64| (0.0..=1.0).contains(&value);
        let positive = |value: f64| value.is_finite() && value > 0.0;
        let timing = &self.timing;
        let screen = &self.screen;

        let checks = [
            (
                self.forced_delta_cp >= 0 && self.complex_delta_cp >= self.forced_delta_cp,
                "complex_delta_cp must be at least forced_delta_cp, and neither negative",
            ),
            (
                share(self.review_threshold)
                    && share(self.flag_threshold)
                    && self.flag_threshold >= self.review_threshold,
                "thresholds must be between 0 and 1, with flag at or above review",
            ),
            (
                [
                    self.weight_timing,
                    self.weight_cpl_vs_elo,
                    self.weight_t1_rate,
                    self.weight_blur,
                ]
                .into_iter()
                .all(|weight| weight.is_finite() && weight >= 0.0),
                "weights must not be negative",
            ),
            (
                share(timing.client_coverage_min)
                    && timing.think_time_slack.is_finite()
                    && timing.think_time_slack >= 1.0,
                "timing needs a coverage between 0 and 1 and a slack of at least 1",
            ),
            (
                [
                    screen.suspicious_score,
                    screen.flat_strong_score,
                    screen.flat_weak_score,
                    screen.no_snap_score,
                    screen.blur_high_rate,
                    screen.blur_high_score,
                    screen.blur_medium_rate,
                    screen.blur_medium_score,
                ]
                .into_iter()
                .all(share)
                    && screen.min_samples > 0
                    && positive(screen.suspicious_score)
                    && positive(screen.flat_min_mean_ms)
                    && positive(screen.flat_strong_cv)
                    && screen.flat_weak_cv.is_finite()
                    && screen.flat_weak_cv >= screen.flat_strong_cv
                    && screen.blur_high_rate >= screen.blur_medium_rate,
                "screen values are out of range or in the wrong order",
            ),
            (
                self.cross_game.min_history >= 2 && positive(self.cross_game.z_alert),
                "cross_game needs at least 2 games of history and a positive z_alert",
            ),
            (
                !self.elo_baseline.is_empty()
                    && self
                        .elo_baseline
                        .iter()
                        .all(|(_, cpl, sigma)| positive(*cpl) && positive(*sigma))
                    && self
                        .elo_baseline
                        .windows(2)
                        .all(|pair| pair[0].0 < pair[1].0),
                "elo_baseline needs rows by rising Elo with positive values",
            ),
        ];
        for (valid, problem) in checks {
            if !valid {
                return Err(AcError::InvalidInput(format!("tuning: {problem}")));
            }
        }
        Ok(())
    }
}

/// The private tuning file, or `None` when `AC_TUNING_FILE` is not set.
fn private_tuning() -> AcResult<Option<Tuning>> {
    let path = match std::env::var(TUNING_FILE_VAR) {
        Ok(path) if !path.trim().is_empty() => path,
        _ => return Ok(None),
    };
    let json = std::fs::read_to_string(&path)
        .map_err(|error| AcError::InvalidInput(format!("cannot read {path}: {error}")))?;
    Tuning::from_json(&json).map(Some)
}

/// Why the server would judge games with the wrong numbers, if it would. Startup
/// validation reports it (fatal in production).
pub fn configuration_problem() -> Option<String> {
    match private_tuning() {
        Ok(Some(tuning)) if tuning == Tuning::default() => Some(format!(
            "{TUNING_FILE_VAR} still holds the public example values"
        )),
        Ok(Some(_)) => None,
        Ok(None) => Some(format!(
            "{TUNING_FILE_VAR} not set — anti-cheat would use the public example values \
             (see infra/ops/SECRETS_ROTATION.md)"
        )),
        Err(error) => Some(format!("{TUNING_FILE_VAR} is unusable: {error}")),
    }
}

impl AcConfig {
    pub fn validate(&self) -> AcResult<()> {
        let valid = self.worker_count > 0
            && self.queue_capacity > 0
            && self.queue_capacity <= tokio::sync::Semaphore::MAX_PERMITS
            && self.analysis_depth > 0
            && self.movetime_ms > 0
            && self.movetime_ms.checked_mul(3).is_some();
        if !valid {
            return Err(AcError::InvalidInput("invalid analysis limits".into()));
        }
        self.tuning.validate()
    }

    /// Fails when `AC_TUNING_FILE` is set but unusable, rather than falling back to the
    /// example values.
    pub fn from_env() -> AcResult<Self> {
        let mut cfg = Self::default();
        if let Ok(p) = std::env::var("STOCKFISH_PATH") {
            cfg.stockfish_path = p;
        }
        if let Ok(d) = std::env::var("AC_DEPTH")
            .and_then(|v| v.parse().map_err(|_| std::env::VarError::NotPresent))
        {
            cfg.analysis_depth = d;
        }
        if let Ok(w) = std::env::var("AC_WORKERS")
            .and_then(|v| v.parse().map_err(|_| std::env::VarError::NotPresent))
        {
            cfg.worker_count = w;
        }
        if let Ok(r) = std::env::var("AC_REPORTS_DIR") {
            cfg.reports_dir = r;
        }
        if let Some(tuning) = private_tuning()? {
            cfg.tuning = tuning;
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../infra/ops/backend/anticheat-tuning.example.json"
    ));

    #[test]
    fn example_file_matches_the_built_in_example() -> AcResult<()> {
        assert_eq!(Tuning::from_json(EXAMPLE)?, Tuning::default());
        Ok(())
    }

    #[test]
    fn missing_and_misspelt_fields_are_refused() {
        let missing = EXAMPLE.replacen("\"flag_threshold\": 0.75,", "", 1);
        assert_ne!(missing, EXAMPLE);
        assert!(Tuning::from_json(&missing).is_err());
        let misspelt = EXAMPLE.replacen("\"z_alert\"", "\"z_alarm\"", 1);
        assert_ne!(misspelt, EXAMPLE);
        assert!(Tuning::from_json(&misspelt).is_err());
    }

    #[test]
    fn unsafe_values_are_refused() {
        let broken: [fn(&mut Tuning); 8] = [
            |t| t.flag_threshold = t.review_threshold - 0.1,
            |t| t.weight_blur = f64::NAN,
            |t| t.complex_delta_cp = t.forced_delta_cp - 1,
            |t| t.timing.think_time_slack = 0.5,
            |t| t.screen.suspicious_score = 0.0,
            |t| t.cross_game.min_history = 0,
            |t| t.elo_baseline.clear(),
            |t| t.elo_baseline.reverse(),
        ];
        for (index, break_it) in broken.into_iter().enumerate() {
            let mut tuning = Tuning::default();
            break_it(&mut tuning);
            assert!(tuning.validate().is_err(), "case {index}");
        }
    }
}
