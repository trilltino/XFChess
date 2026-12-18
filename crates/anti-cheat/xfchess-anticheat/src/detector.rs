//! The interface between this crate, which runs the analysis and stores its results, and
//! the detector, which decides what they mean.
//!
//! The detector XFChess runs is private; see `crates/anti-cheat/xfchess-detector`.

use crate::cross_game::PlayerStats;
use crate::ingest::MoveRow;
use crate::types::{GameRecord, PlyEval, SideAnalysis, Verdict};

pub trait Detector: Send + Sync {
    /// Removes client-reported move data that can't be true, and names the sides affected.
    fn clean_telemetry(
        &self,
        _rows: &mut [MoveRow],
        _reported_at: &[Option<i64>],
    ) -> Vec<&'static str> {
        Vec::new()
    }

    /// A quick look without an engine, for games that aren't analysed as a matter of course.
    fn screen(&self, game: &GameRecord) -> Screen;

    /// Judges one side (`parity` 0 is white) from the engine's evaluation of its moves.
    fn judge(&self, game: &GameRecord, parity: usize, evals: &[PlyEval]) -> Judgement;

    /// A note for the log if the game doesn't fit the player's earlier ones.
    fn compare_with_history(&self, _side: &SideAnalysis, _history: &PlayerStats) -> Option<String> {
        None
    }

    /// The player's running score after this game, from the one before it. A detector that
    /// keeps one makes it grow with surprising games and shrink with normal ones, so it can
    /// be looked at after every game.
    fn running_score(&self, previous: f64, _side: &SideAnalysis) -> f64 {
        previous
    }

    /// Whether a running score is high enough for a person to look at the account. The game
    /// that raised it is then held for review, whatever its own verdict.
    fn running_score_alert(&self, _score: f64) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Screen {
    pub white_score: f64,
    pub black_score: f64,
    /// Whether the game should get a full engine analysis.
    pub suspicious: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Judgement {
    pub score: f64,
    pub verdict: Verdict,
    /// Average centipawn loss and share of first-choice moves, kept per player.
    pub avg_cpl: f64,
    pub t1_rate: f64,
    /// The evidence, as stored with the verdict and shown to admins.
    pub signals: serde_json::Value,
    /// The same evidence as lines for the text report.
    pub summary: Vec<String>,
    /// One note per move for the text report; may be empty.
    pub ply_notes: Vec<String>,
}
