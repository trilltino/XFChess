use crate::error::{AcError, AcResult};

/// The most moves the engine is asked to rank in each position.
pub const MAX_MULTIPV: u8 = 8;

/// How the analysis runs. What its results mean is up to the [`Detector`](crate::detector::Detector).
#[derive(Debug, Clone)]
pub struct AcConfig {
    pub stockfish_path: String,
    /// Work per position, in positions searched. A fixed amount of work instead of a time
    /// limit means a busy server gives the same answer as an idle one, and a result can be
    /// repeated exactly for an appeal.
    pub analysis_nodes: u64,
    /// How many of the best moves are kept for each position.
    pub multipv: u8,
    /// A guard against a stuck engine, not a search limit.
    pub search_timeout_ms: u64,
    pub worker_count: usize,
    pub reports_dir: String,
    pub queue_capacity: usize,
    pub max_attempts: u32,
}

impl Default for AcConfig {
    fn default() -> Self {
        Self {
            stockfish_path: "stockfish".into(),
            analysis_nodes: 1_000_000,
            multipv: 5,
            search_timeout_ms: 60_000,
            worker_count: 2,
            reports_dir: "reports".into(),
            queue_capacity: 512,
            max_attempts: 3,
        }
    }
}

impl AcConfig {
    pub fn validate(&self) -> AcResult<()> {
        let valid = self.worker_count > 0
            && self.queue_capacity > 0
            && self.queue_capacity <= tokio::sync::Semaphore::MAX_PERMITS
            && self.analysis_nodes > 0
            && (1..=MAX_MULTIPV).contains(&self.multipv)
            && self.search_timeout_ms > 0;
        if !valid {
            return Err(AcError::InvalidInput("invalid analysis limits".into()));
        }
        Ok(())
    }

    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(p) = std::env::var("STOCKFISH_PATH") {
            cfg.stockfish_path = p;
        }
        if let Ok(n) = std::env::var("AC_NODES")
            .and_then(|v| v.parse().map_err(|_| std::env::VarError::NotPresent))
        {
            cfg.analysis_nodes = n;
        }
        if let Ok(n) = std::env::var("AC_MULTIPV")
            .and_then(|v| v.parse().map_err(|_| std::env::VarError::NotPresent))
        {
            cfg.multipv = n;
        }
        if let Ok(w) = std::env::var("AC_WORKERS")
            .and_then(|v| v.parse().map_err(|_| std::env::VarError::NotPresent))
        {
            cfg.worker_count = w;
        }
        if let Ok(r) = std::env::var("AC_REPORTS_DIR") {
            cfg.reports_dir = r;
        }
        cfg
    }
}
