use std::sync::Arc;
use tracing::info;

use xfchess_anticheat::config::AcConfig;
use xfchess_anticheat::engine::job_queue::{spawn_workers, AnalysisQueue};

/// Refuses to run a production server that would clear every game unjudged. The public
/// repository only has a placeholder detector; the deploy adds the real one.
pub fn require_detector(production: bool, present: bool) -> Result<(), String> {
    const PROBLEM: &str = "this build has no anti-cheat detector, so every game would pass";
    if present {
        return Ok(());
    }
    if production {
        return Err(format!(
            "{PROBLEM}; deploy with infra/ops/scripts/deploy.ps1, which adds it"
        ));
    }
    tracing::warn!("[anticheat] {PROBLEM} (APP_ENV != production, continuing)");
    Ok(())
}

pub fn spawn_anticheat_workers(pool: sqlx::SqlitePool) -> anyhow::Result<AnalysisQueue> {
    let cfg = Arc::new(AcConfig::from_env());
    info!(
        "[anticheat] starting {} Stockfish worker(s): {} nodes per position, best {} moves",
        cfg.worker_count, cfg.analysis_nodes, cfg.multipv
    );
    Ok(spawn_workers(cfg, xfchess_detector::detector(), pool)?)
}

#[cfg(test)]
mod tests {
    use super::require_detector;

    #[test]
    fn only_production_needs_the_private_detector() {
        assert!(require_detector(true, false).is_err());
        assert!(require_detector(true, true).is_ok());
        assert!(require_detector(false, false).is_ok());
    }
}
