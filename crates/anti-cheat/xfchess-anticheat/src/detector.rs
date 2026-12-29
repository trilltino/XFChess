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

    /// Whether the games two wallets played against each other look arranged rather than
    /// played: one side always winning, quick agreed results, the same game again. `games`
    /// holds every finished game between the two, oldest first, the newest just ended.
    /// `Some` opens a case for a person; it never decides one.
    fn judge_pair(&self, _games: &[PairGame]) -> Option<Finding> {
        None
    }

    /// Whether a player's recent results look like losing on purpose, for instance to get
    /// under an event's rating limit. `games` is the player's latest finished games,
    /// oldest first. `Some` opens a case for a person.
    fn judge_form(&self, _wallet: &str, _games: &[FormGame]) -> Option<Finding> {
        None
    }
}

/// One finished game, for [`Detector::judge_pair`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairGame {
    pub game_id: String,
    pub white: String,
    pub black: String,
    /// The winner's wallet; `None` is a draw.
    pub winner: Option<String>,
    pub plies: u32,
    /// The first half-moves in UCI, at most ten.
    pub opening: Vec<String>,
    /// The stake per player in USDC units (millionths).
    pub stake_units: u64,
    pub tournament_id: Option<u64>,
    /// Ratings when the game was played.
    pub white_elo: u32,
    pub black_elo: u32,
    pub ended_at: i64,
}

/// One finished game from one player's side, for [`Detector::judge_form`].
#[derive(Debug, Clone, PartialEq)]
pub struct FormGame {
    pub game_id: String,
    /// 1.0 a win, 0.5 a draw, 0.0 a loss.
    pub score: f64,
    pub plies: u32,
    pub own_elo: u32,
    pub opponent_elo: u32,
    /// Average centipawn loss on this player's side, if the game was analysed.
    pub avg_cpl: Option<f64>,
    pub ended_at: i64,
}

/// Why a person should look at some games. `kind` is a short fixed name for the admin
/// screen; `note` explains it in a sentence for the admin. Neither is shown to players.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub kind: &'static str,
    pub note: String,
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
