//! Placeholder for XFChess's anti-cheat detector.
//!
//! The rules and thresholds that judge games are private, so that cheaters can't tune
//! their play to them. The deploy replaces this crate's `src/` with the private one, which
//! has the same [`PRESENT`] and [`detector`]. This version judges nothing, and a
//! production server refuses to start with it (`tasks::anticheat_worker::require_detector`).
//!
//! To run your own server with anti-cheat, implement [`Detector`] here.

use std::sync::Arc;

use xfchess_anticheat::detector::{Detector, Judgement, Screen};
use xfchess_anticheat::types::{GameRecord, PlyEval};

/// Whether this build can judge games.
pub const PRESENT: bool = false;

pub fn detector() -> Arc<dyn Detector> {
    Arc::new(NoDetector)
}

struct NoDetector;

impl Detector for NoDetector {
    fn screen(&self, _game: &GameRecord) -> Screen {
        Screen::default()
    }

    fn judge(&self, _game: &GameRecord, _parity: usize, _evals: &[PlyEval]) -> Judgement {
        Judgement {
            signals: serde_json::json!({ "detector": "none" }),
            ..Judgement::default()
        }
    }
}
