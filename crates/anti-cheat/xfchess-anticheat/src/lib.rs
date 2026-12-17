pub mod config;
pub mod cross_game;
pub mod detector;
pub mod engine;
pub mod error;
pub mod ingest;
pub mod metrics;
pub mod report;
pub mod types;

use std::time::{SystemTime, UNIX_EPOCH};

use config::AcConfig;
use detector::Detector;
use engine::stockfish::StockfishHandle;
use error::AcResult;
use types::{AcReport, GameRecord, PlayerRef, PlyEval, SideAnalysis};

pub async fn analyse_game(
    game: GameRecord,
    cfg: &AcConfig,
    detector: &dyn Detector,
) -> AcResult<AcReport> {
    cfg.validate()?;
    let sf_path = cfg.stockfish_path.clone();
    let depth = cfg.analysis_depth;
    let analysis_cfg = cfg.clone();

    // Run the CPU-bound Stockfish work on a blocking thread
    let (game, white_evals, black_evals) = tokio::task::spawn_blocking(move || {
        let mut sf = StockfishHandle::spawn(&sf_path)?;
        sf.set_multipv(2)?;
        let (white, black) = evaluate_all_plies(&mut sf, &game, &analysis_cfg)?;
        AcResult::Ok((game, white, black))
    })
    .await
    .map_err(|e| error::AcError::Stockfish(format!("spawn_blocking panicked: {e}")))??;

    let white = build_side_analysis(&game, &game.white, white_evals, 0, detector);
    let black = build_side_analysis(&game, &game.black, black_evals, 1, detector);

    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| {
            error::AcError::InvalidInput(format!("system clock unavailable: {error}"))
        })?;
    let now_ms = u64::try_from(elapsed.as_millis())
        .map_err(|_| error::AcError::InvalidInput("analysis timestamp is out of range".into()))?;

    Ok(AcReport {
        game_id: game.game_id,
        context: game.context,
        result: game.result,
        white,
        black,
        engine_version: format!("stockfish-depth{depth}"),
        analysis_depth: depth,
        analysed_at_ms: now_ms,
    })
}

fn evaluate_all_plies(
    sf: &mut StockfishHandle,
    game: &GameRecord,
    cfg: &AcConfig,
) -> AcResult<(Vec<PlyEval>, Vec<PlyEval>)> {
    let mut white_evals: Vec<PlyEval> = Vec::new();
    let mut black_evals: Vec<PlyEval> = Vec::new();

    let mut fen_before = game.start_fen.as_str();
    for (index, mv) in game.moves.iter().enumerate() {
        if usize::try_from(mv.ply).ok() != Some(index) {
            return Err(error::AcError::InvalidInput(
                "analysis plies must be contiguous and zero-based".into(),
            ));
        }

        if fen_before.is_empty() {
            return Err(error::AcError::InvalidInput(format!(
                "missing position before ply {}",
                mv.ply
            )));
        }

        let pos = sf.analyse(fen_before, cfg.analysis_depth, cfg.movetime_ms)?;

        let played_eval =
            eval_after_played_move(sf, &mv.fen_after, cfg.analysis_depth, cfg.movetime_ms)?;
        let cpl = cpl_from_evals(pos.top1_cp, played_eval);
        let is_t1 = pos.best_move == mv.move_uci;

        let eval = PlyEval {
            ply: mv.ply,
            move_uci: mv.move_uci.clone(),
            top1_cp: pos.top1_cp,
            top2_cp: pos.top2_cp,
            cpl,
            is_t1,
            latency_ms: mv.latency_ms,
        };

        if mv.ply % 2 == 0 {
            white_evals.push(eval);
        } else {
            black_evals.push(eval);
        }
        fen_before = &mv.fen_after;
    }

    Ok((white_evals, black_evals))
}

fn eval_after_played_move(
    sf: &mut StockfishHandle,
    fen_after: &str,
    depth: u8,
    movetime: u64,
) -> AcResult<i32> {
    if fen_after.is_empty() {
        return Err(error::AcError::InvalidInput(
            "missing position after move".into(),
        ));
    }
    Ok(sf
        .analyse(fen_after, depth, movetime)?
        .top1_cp
        .saturating_neg())
}

fn cpl_from_evals(best_before_cp: i32, played_after_cp: i32) -> i32 {
    best_before_cp.saturating_sub(played_after_cp).max(0)
}

fn build_side_analysis(
    game: &GameRecord,
    player: &PlayerRef,
    ply_evals: Vec<PlyEval>,
    parity: usize,
    detector: &dyn Detector,
) -> SideAnalysis {
    let judgement = detector.judge(game, parity, &ply_evals);
    SideAnalysis {
        pubkey: player.pubkey.clone(),
        elo: player.elo,
        score: judgement.score,
        verdict: judgement.verdict,
        avg_cpl: judgement.avg_cpl,
        t1_rate: judgement.t1_rate,
        signals: judgement.signals,
        summary: judgement.summary,
        ply_notes: judgement.ply_notes,
        ply_evals,
    }
}

#[cfg(test)]
mod tests {
    use super::cpl_from_evals;

    #[test]
    fn cpl_from_evals_zero_when_best_move_played() {
        // Best move before was +50; the reached position also evals +50 — no loss.
        assert_eq!(cpl_from_evals(50, 50), 0);
    }

    #[test]
    fn cpl_from_evals_is_the_difference_not_the_raw_eval() {
        // A +50 best move followed by a +10 position loses 40 centipawns.
        assert_eq!(cpl_from_evals(50, 10), 40);
    }

    #[test]
    fn cpl_from_evals_clamps_negative_to_zero() {
        // Played continuation scored higher than the pre-move "best" line —
        // never report negative loss.
        assert_eq!(cpl_from_evals(50, 60), 0);
    }
}
