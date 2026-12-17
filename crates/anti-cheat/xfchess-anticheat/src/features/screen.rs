use crate::config::Tuning;
use crate::types::GameRecord;

#[derive(Debug, Clone, Copy)]
pub struct ScreenResult {
    pub white_score: f64,
    pub black_score: f64,
    pub suspicious: bool,
}

pub fn t0_screen(game: &GameRecord, tuning: &Tuning) -> ScreenResult {
    let white_score = side_score(game, 0, tuning);
    let black_score = side_score(game, 1, tuning);
    let limit = tuning.screen.suspicious_score;
    ScreenResult {
        white_score,
        black_score,
        suspicious: white_score >= limit || black_score >= limit,
    }
}

fn side_score(game: &GameRecord, parity: usize, tuning: &Tuning) -> f64 {
    use crate::features::timing::{effective_latency, source_for};

    let screen = &tuning.screen;

    let mut score: f64 = 0.0;

    // Collapsed batches lack per-move timing; return None rather than infer instant moves.
    let source = source_for(&game.moves, parity, &tuning.timing);
    if source != crate::types::TimingSource::None {
        let latencies: Vec<f64> = game
            .moves
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 2 == parity)
            .skip(screen.book_plies_per_side)
            .map(|(_, m)| effective_latency(m, source) as f64)
            .collect();

        if latencies.len() >= screen.min_samples {
            let n = latencies.len() as f64;
            let mean = latencies.iter().sum::<f64>() / n;
            if mean > 0.0 {
                let variance = latencies.iter().map(|l| (l - mean).powi(2)).sum::<f64>() / n;
                let cv = variance.sqrt() / mean;

                // Low timing variation over a slow game triggers the metronome heuristic.
                if mean >= screen.flat_min_mean_ms {
                    if cv < screen.flat_strong_cv {
                        score += screen.flat_strong_score;
                    } else if cv < screen.flat_weak_cv {
                        score += screen.flat_weak_score;
                    }
                }

                // No snap moves at all: even strong humans bang out recaptures
                // and forced replies; an engine relay round-trips every move.
                let snaps = latencies
                    .iter()
                    .filter(|l| **l < f64::from(screen.snap_move_ms))
                    .count();
                if snaps == 0 {
                    score += screen.no_snap_score;
                }
            }
        }
    }

    // Frequent client-reported blur triggers full analysis regardless of timing source.
    let blur = crate::features::blur::blur_rate(&game.moves, parity);
    if blur >= screen.blur_high_rate {
        score += screen.blur_high_score;
    } else if blur >= screen.blur_medium_rate {
        score += screen.blur_medium_score;
    }

    score.min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{GameContext, GameRecord, GameResult, MoveRecord, PlayerRef, TimeControl};

    fn limit() -> f64 {
        Tuning::default().screen.suspicious_score
    }

    fn game(plies: usize, white_ms: &[u32], black_ms: &[u32]) -> GameRecord {
        let mut clock: u64 = 1_700_000_000_000;
        let moves = (0..plies)
            .map(|i| {
                let lat = if i % 2 == 0 {
                    white_ms[(i / 2) % white_ms.len()]
                } else {
                    black_ms[(i / 2) % black_ms.len()]
                };
                clock += lat as u64;
                MoveRecord {
                    ply: i as u32,
                    move_uci: "e2e4".into(),
                    fen_after: String::new(),
                    signed_at_ms: clock,
                    latency_ms: lat,
                    blurred: false,
                    think_ms: None,
                }
            })
            .collect();
        GameRecord {
            game_id: "t".into(),
            context: GameContext::Pvp { wager_sol: 0.0 },
            white: PlayerRef {
                pubkey: "w".into(),
                elo: 1500,
            },
            black: PlayerRef {
                pubkey: "b".into(),
                elo: 1500,
            },
            time_control: TimeControl {
                base_sec: 600,
                inc_sec: 0,
            },
            start_fen: String::new(),
            moves,
            result: GameResult::Draw,
            ended_at_ms: 0,
        }
    }

    #[test]
    fn metronome_play_is_suspicious() {
        // White moves every ~8s like clockwork and never snaps; black varies.
        let g = game(
            60,
            &[7_900, 8_000, 8_100],
            &[500, 3_000, 12_000, 25_000, 1_000],
        );
        let r = t0_screen(&g, &Tuning::default());
        assert!(r.white_score >= limit(), "white {}", r.white_score);
        assert!(r.black_score < limit(), "black {}", r.black_score);
        assert!(r.suspicious);
    }

    #[test]
    fn human_variance_is_clean() {
        let human = &[800, 2_500, 15_000, 4_000, 600, 30_000, 9_000, 1_200];
        let g = game(60, human, human);
        let r = t0_screen(&g, &Tuning::default());
        assert!(
            !r.suspicious,
            "white {} black {}",
            r.white_score, r.black_score
        );
    }

    #[test]
    fn short_games_abstain() {
        let g = game(16, &[8_000], &[8_000]);
        let r = t0_screen(&g, &Tuning::default());
        assert_eq!(r.white_score, 0.0);
        assert!(!r.suspicious);
    }

    #[test]
    fn fast_uniform_bullet_is_not_flagged() {
        // Uniformly fast play is normal blitz behavior, not metronoming.
        let g = game(60, &[900, 1_000, 1_100], &[900, 1_000, 1_100]);
        let r = t0_screen(&g, &Tuning::default());
        assert!(
            !r.suspicious,
            "white {} black {}",
            r.white_score, r.black_score
        );
    }

    #[test]
    fn heavy_blur_escalates_even_with_human_timing() {
        let human = &[800, 2_500, 15_000, 4_000, 600, 30_000, 9_000, 1_200];
        let mut g = game(60, human, human);
        // White's client reports blur on nearly every move.
        for (i, m) in g.moves.iter_mut().enumerate() {
            if i % 2 == 0 {
                m.blurred = true;
            }
        }
        let r = t0_screen(&g, &Tuning::default());
        assert!(r.white_score >= limit(), "white {}", r.white_score);
        assert!(r.suspicious);
    }

    #[test]
    fn batch_collapsed_timing_does_not_false_positive() {
        // Collapsed batch timestamps resolve to None and must not trigger timing heuristics.
        let mut g = game(60, &[8_000, 8_000, 8_000], &[8_000, 8_000, 8_000]);
        let base = 1_700_000_000_000u64;
        for (i, m) in g.moves.iter_mut().enumerate() {
            m.signed_at_ms = base + i as u64 * 5; // ~5ms apart: implausible
        }
        let r = t0_screen(&g, &Tuning::default());
        assert!(
            !r.suspicious,
            "white {} black {}",
            r.white_score, r.black_score
        );
    }

    #[test]
    fn client_think_times_drive_screen_when_batched() {
        // Same batched timestamps, but white reports flat 8s think times.
        // The screen should catch white via the client source and clear black.
        let mut g = game(60, &[8_000, 8_000, 8_000], &[8_000, 8_000, 8_000]);
        let base = 1_700_000_000_000u64;
        for (i, m) in g.moves.iter_mut().enumerate() {
            m.signed_at_ms = base + i as u64 * 5;
            if i % 2 == 0 {
                m.think_ms = Some(8_000); // white: metronome think times
            }
        }
        let r = t0_screen(&g, &Tuning::default());
        assert!(r.white_score >= limit(), "white {}", r.white_score);
        assert_eq!(r.black_score, 0.0, "black has no trusted timing");
    }
}
