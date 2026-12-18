use sqlx::SqlitePool;
use std::path::Path;
use tracing::{info, warn};

use crate::config::AcConfig;
use crate::cross_game;
use crate::detector::Detector;
use crate::report::{json, txt};
use crate::types::{AcReport, PlyEval, Verdict};

/// The engine results stored for a game, in ply order, if it had a full analysis.
pub async fn load_evals(
    pool: &SqlitePool,
    game_id: &str,
    engine_version: &str,
) -> crate::error::AcResult<Option<Vec<PlyEval>>> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT evals FROM anticheat_analyses WHERE game_id = ? AND engine_version = ?",
    )
    .bind(game_id)
    .bind(engine_version)
    .fetch_optional(pool)
    .await?;
    row.map(|(json,)| serde_json::from_str(&json).map_err(Into::into))
        .transpose()
}

pub async fn save_report(
    pool: &SqlitePool,
    report: &AcReport,
    cfg: &AcConfig,
    detector: &dyn Detector,
) -> crate::error::AcResult<()> {
    let mut transaction = pool.begin().await?;
    let existing: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM anticheat_verdicts WHERE game_id = ?")
            .bind(&report.game_id)
            .fetch_one(&mut *transaction)
            .await?;

    // Compare with each player's earlier games before this one is added to them, and move
    // their running score on. A score that alerts holds the game for a person.
    let mut report = report.clone();
    let mut scores = [None, None];
    for (side, score) in [&mut report.white, &mut report.black]
        .into_iter()
        .zip(&mut scores)
    {
        let history = cross_game::load_stats_on(&mut transaction, &side.pubkey).await?;
        let running = if existing == 0 {
            if let Some(note) = detector.compare_with_history(side, &history) {
                warn!("[anticheat] {}: {note}", side.pubkey);
            }
            let running = detector.running_score(history.running_score, side);
            *score = Some(running);
            running
        } else {
            // A retry: the score already counts this game.
            history.running_score
        };
        if detector.running_score_alert(running) && side.verdict == Verdict::Clean {
            warn!(
                "[anticheat] {}: the account's running score asks for a person to look",
                side.pubkey
            );
            side.verdict = Verdict::Review;
            if let Some(signals) = side.signals.as_object_mut() {
                signals.insert("account_running_score".into(), running.into());
            }
            side.summary.push(format!(
                "account running score: {running:.2}, a person looks"
            ));
        }
    }

    let report_path =
        if report.white.verdict != Verdict::Clean || report.black.verdict != Verdict::Clean {
            Some(write_report_files(&report, cfg).await?)
        } else {
            None
        };

    let path_str = report_path.as_deref().unwrap_or("");
    let white_signals = serde_json::to_string(&report.white.signals)?;
    let black_signals = serde_json::to_string(&report.black.signals)?;

    sqlx::query(
        r#"INSERT OR REPLACE INTO anticheat_verdicts
           (game_id, engine_version, analysis_depth, analysis_nodes,
            white_pubkey, black_pubkey,
            white_verdict, black_verdict,
            white_score, black_score,
            white_signals, black_signals, report_path)
           VALUES (?, ?, 0, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(&report.game_id)
    .bind(&report.engine_version)
    .bind(i64::try_from(report.analysis_nodes).unwrap_or(i64::MAX))
    .bind(&report.white.pubkey)
    .bind(&report.black.pubkey)
    .bind(report.white.verdict.as_str())
    .bind(report.black.verdict.as_str())
    .bind(report.white.score)
    .bind(report.black.score)
    .bind(&white_signals)
    .bind(&black_signals)
    .bind(path_str)
    .execute(&mut *transaction)
    .await?;

    let mut evals: Vec<&PlyEval> = report
        .white
        .ply_evals
        .iter()
        .chain(&report.black.ply_evals)
        .collect();
    evals.sort_by_key(|eval| eval.ply);
    sqlx::query(
        "INSERT OR REPLACE INTO anticheat_analyses (game_id, engine_version, evals)
         VALUES (?, ?, ?)",
    )
    .bind(&report.game_id)
    .bind(&report.engine_version)
    .bind(serde_json::to_string(&evals)?)
    .execute(&mut *transaction)
    .await?;

    info!(
        "[anticheat] game {} — white: {} ({:.2}), black: {} ({:.2})",
        report.game_id,
        report.white.verdict.as_str(),
        report.white.score,
        report.black.verdict.as_str(),
        report.black.score,
    );

    if existing == 0 {
        cross_game::update_stats_on(&mut transaction, &report.white, scores[0]).await?;
        cross_game::update_stats_on(&mut transaction, &report.black, scores[1]).await?;
    }
    transaction.commit().await?;

    Ok(())
}

async fn write_report_files(report: &AcReport, cfg: &AcConfig) -> crate::error::AcResult<String> {
    if report.game_id.is_empty()
        || !report
            .game_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(crate::error::AcError::InvalidInput(
            "game ID is not a report filename".into(),
        ));
    }
    let dir = Path::new(&cfg.reports_dir);
    tokio::fs::create_dir_all(dir).await?;

    let base = dir.join(&report.game_id);
    let txt_path = base.with_extension("txt");
    let json_path = base.with_extension("json");

    tokio::fs::write(&txt_path, txt::render(report)).await?;
    tokio::fs::write(
        &json_path,
        serde_json::to_string_pretty(&json::render(report))?,
    )
    .await?;

    info!("[anticheat] report written to {}", txt_path.display());
    Ok(txt_path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detector::{Judgement, Screen};
    use crate::types::{GameContext, GameRecord, GameResult, PlyEval, SideAnalysis};

    struct Silent;

    impl Detector for Silent {
        fn screen(&self, _game: &GameRecord) -> Screen {
            Screen::default()
        }

        fn judge(&self, _game: &GameRecord, _parity: usize, _evals: &[PlyEval]) -> Judgement {
            Judgement::default()
        }
    }

    fn side(player: &str) -> SideAnalysis {
        SideAnalysis {
            pubkey: player.into(),
            elo: 1_500,
            score: 0.0,
            verdict: Verdict::Clean,
            avg_cpl: 20.0,
            t1_rate: 0.5,
            signals: serde_json::Value::Null,
            summary: vec![],
            ply_notes: vec![],
            ply_evals: vec![],
        }
    }

    /// Adds one per game; asks for a person from two.
    struct Counting;

    impl Detector for Counting {
        fn screen(&self, _game: &GameRecord) -> Screen {
            Screen::default()
        }

        fn judge(&self, _game: &GameRecord, _parity: usize, _evals: &[PlyEval]) -> Judgement {
            Judgement::default()
        }

        fn running_score(&self, previous: f64, _side: &SideAnalysis) -> f64 {
            previous + 1.0
        }

        fn running_score_alert(&self, score: f64) -> bool {
            score >= 2.0
        }
    }

    async fn schema() -> anyhow::Result<SqlitePool> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        let schema = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../services/backend/migrations/session/006_anticheat.sql"
        ))
        .lines()
        .filter(|line| !line.trim_start().starts_with("ALTER TABLE "))
        .collect::<Vec<_>>()
        .join("\n");
        sqlx::raw_sql(sqlx::AssertSqlSafe(schema.as_str()))
            .execute(&pool)
            .await?;
        Ok(pool)
    }

    #[tokio::test]
    async fn a_running_score_that_alerts_holds_the_game_that_raised_it() -> anyhow::Result<()> {
        let pool = schema().await?;
        let report = |id: &str| AcReport {
            game_id: id.into(),
            context: GameContext::Pvp { wager_sol: 0.0 },
            result: GameResult::Draw,
            white: side("white"),
            black: side("black"),
            engine_version: "fake".into(),
            analysis_nodes: 1,
            analysed_at_ms: 0,
        };
        let cfg = AcConfig {
            reports_dir: std::env::temp_dir()
                .join(format!("xfchess-ac-reports-{}", std::process::id()))
                .to_string_lossy()
                .into_owned(),
            ..AcConfig::default()
        };
        save_report(&pool, &report("1"), &cfg, &Counting).await?;
        save_report(&pool, &report("2"), &cfg, &Counting).await?;
        // A retry of the second game neither counts it again nor loses the hold.
        save_report(&pool, &report("2"), &cfg, &Counting).await?;
        let verdicts: Vec<(String, String)> = sqlx::query_as(
            "SELECT game_id, white_verdict FROM anticheat_verdicts ORDER BY game_id",
        )
        .fetch_all(&pool)
        .await?;
        assert_eq!(
            verdicts,
            [("1".into(), "Clean".into()), ("2".into(), "Review".into())]
        );
        let stats = cross_game::load_stats(&pool, "white").await?;
        assert_eq!((stats.games_analysed, stats.running_score), (2, 2.0));
        let _ = std::fs::remove_dir_all(&cfg.reports_dir);
        Ok(())
    }

    #[tokio::test]
    async fn retries_do_not_double_count_and_stats_failure_rolls_back_verdict() -> anyhow::Result<()>
    {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        // Fresh-test schema is checked-in SQL; CREATEs include upgrade columns.
        let schema = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../services/backend/migrations/session/006_anticheat.sql"
        ))
        .lines()
        .filter(|line| !line.trim_start().starts_with("ALTER TABLE "))
        .collect::<Vec<_>>()
        .join("\n");
        sqlx::raw_sql(sqlx::AssertSqlSafe(schema.as_str()))
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO anticheat_queue (game_id) VALUES ('42')")
            .execute(&pool)
            .await?;
        let mut report = AcReport {
            game_id: "42".into(),
            context: GameContext::Pvp { wager_sol: 0.0 },
            result: GameResult::Draw,
            white: side("white"),
            black: side("black"),
            engine_version: "fake".into(),
            analysis_nodes: 1,
            analysed_at_ms: 0,
        };
        let best = vec![crate::types::EngineLine {
            move_uci: "d2d4".into(),
            cp: 30,
        }];
        report.black.ply_evals.push(PlyEval {
            ply: 1,
            move_uci: "e7e5".into(),
            ..PlyEval::default()
        });
        report.white.ply_evals.push(PlyEval {
            ply: 0,
            move_uci: "e2e4".into(),
            lines: best.clone(),
            ..PlyEval::default()
        });
        crate::engine::job_queue::save_and_complete(&pool, &report, &AcConfig::default(), &Silent)
            .await?;
        crate::engine::job_queue::save_and_complete(&pool, &report, &AcConfig::default(), &Silent)
            .await?;
        let stored = load_evals(&pool, "42", "fake")
            .await?
            .ok_or_else(|| anyhow::anyhow!("the engine results were not kept"))?;
        let moves: Vec<&str> = stored.iter().map(|e| e.move_uci.as_str()).collect();
        assert_eq!(moves, ["e2e4", "e7e5"], "both sides, in the order played");
        assert_eq!(stored[0].lines, best);
        assert!(load_evals(&pool, "42", "other engine").await?.is_none());
        let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM anticheat_queue")
            .fetch_one(&pool)
            .await?;
        assert_eq!(queued, 0);
        assert_eq!(
            cross_game::load_stats(&pool, "white").await?.games_analysed,
            1
        );
        sqlx::query("DROP TABLE player_anticheat_stats")
            .execute(&pool)
            .await?;
        let mut next = report;
        next.game_id = "43".into();
        sqlx::query("INSERT INTO anticheat_queue (game_id) VALUES ('43')")
            .execute(&pool)
            .await?;
        assert!(crate::engine::job_queue::save_and_complete(
            &pool,
            &next,
            &AcConfig::default(),
            &Silent
        )
        .await
        .is_err());
        let queued: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM anticheat_queue WHERE game_id = '43'")
                .fetch_one(&pool)
                .await?;
        assert_eq!(queued, 1);
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM anticheat_verdicts WHERE game_id = '43'")
                .fetch_one(&pool)
                .await?;
        assert_eq!(count, 0);
        Ok(())
    }
}
