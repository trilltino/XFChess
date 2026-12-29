use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameRecord {
    pub game_id: String,
    pub context: GameContext,
    pub white: PlayerRef,
    pub black: PlayerRef,
    pub time_control: TimeControl,
    pub start_fen: String,
    pub moves: Vec<MoveRecord>,
    pub result: GameResult,
    pub ended_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GameContext {
    Pvp {
        /// USDC units (millionths). Zero in reports from before USDC.
        #[serde(default)]
        stake_units: u64,
    },
    Tournament {
        tournament_id: u64,
        round: u32,
    },
}

impl GameContext {
    /// Which game to check first: tournament games, whose event may be waiting to pay,
    /// then wagers by size, then free games. Higher goes first.
    pub fn priority(&self) -> i64 {
        match self {
            Self::Tournament { .. } => i64::MAX,
            // Capped below the tournament rank.
            Self::Pvp { stake_units } => i64::try_from(*stake_units)
                .unwrap_or(i64::MAX)
                .min(i64::MAX - 1),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerRef {
    pub pubkey: String,
    pub elo: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeControl {
    pub base_sec: u32,
    pub inc_sec: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveRecord {
    pub ply: u32,
    pub move_uci: String,
    pub fen_after: String,
    pub signed_at_ms: u64,
    pub latency_ms: u32,
    #[serde(default)]
    pub blurred: bool,
    #[serde(default)]
    pub think_ms: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum GameResult {
    WhiteWin,
    BlackWin,
    Draw,
}

/// One of the engine's best moves in a position, scored for the side to move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineLine {
    pub move_uci: String,
    pub cp: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlyEval {
    pub ply: u32,
    pub move_uci: String,
    pub top1_cp: i32,
    pub top2_cp: i32,
    pub cpl: i32,
    pub is_t1: bool,
    pub latency_ms: u32,
    /// The engine's best moves before this move, best first. Empty in results stored
    /// before they were kept, and in positions where the game was already over.
    #[serde(default)]
    pub lines: Vec<EngineLine>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub enum Verdict {
    #[default]
    Clean,
    Review,
    Flag,
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Clean => "Clean",
            Verdict::Review => "Review",
            Verdict::Flag => "Flag",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SideAnalysis {
    pub pubkey: String,
    pub elo: u32,
    pub score: f64,
    pub verdict: Verdict,
    pub avg_cpl: f64,
    pub t1_rate: f64,
    pub signals: serde_json::Value,
    pub summary: Vec<String>,
    pub ply_notes: Vec<String>,
    pub ply_evals: Vec<PlyEval>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcReport {
    pub game_id: String,
    pub context: GameContext,
    pub result: GameResult,
    pub white: SideAnalysis,
    pub black: SideAnalysis,
    /// The engine, its version and the work per position, enough to repeat the analysis.
    pub engine_version: String,
    pub analysis_nodes: u64,
    pub analysed_at_ms: u64,
}
