use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{error, info, warn};

use crate::analyse_game;
use crate::config::AcConfig;
use crate::detector::Detector;
use crate::error::AcResult;
use crate::types::{AcReport, GameRecord};

pub type JobId = String;

pub struct AnalysisJob {
    pub game: GameRecord,
}

#[derive(Clone)]
pub struct AnalysisQueue {
    tx: mpsc::Sender<AnalysisJob>,
    cfg: Arc<AcConfig>,
    detector: Arc<dyn Detector>,
}

impl AnalysisQueue {
    pub async fn enqueue(&self, game: GameRecord) -> AcResult<JobId> {
        let job_id = game.game_id.clone();
        self.tx
            .try_send(AnalysisJob { game })
            .map_err(|_| crate::error::AcError::QueueFull)?;
        Ok(job_id)
    }

    pub fn config(&self) -> &AcConfig {
        &self.cfg
    }

    /// The detector the workers use.
    pub fn detector(&self) -> &dyn Detector {
        self.detector.as_ref()
    }

    pub fn depth(&self) -> usize {
        self.tx.max_capacity() - self.tx.capacity()
    }
}

pub fn spawn_workers(
    cfg: Arc<AcConfig>,
    detector: Arc<dyn Detector>,
    pool: sqlx::SqlitePool,
) -> AcResult<AnalysisQueue> {
    cfg.validate()?;
    let (tx, rx) = mpsc::channel::<AnalysisJob>(cfg.queue_capacity);
    let rx = Arc::new(tokio::sync::Mutex::new(rx));

    for worker_id in 0..cfg.worker_count {
        let cfg = Arc::clone(&cfg);
        let detector = Arc::clone(&detector);
        let pool = pool.clone();
        let rx = Arc::clone(&rx);

        tokio::spawn(async move {
            info!("[anticheat worker {worker_id}] starting");
            loop {
                let job = {
                    let mut guard = rx.lock().await;
                    guard.recv().await
                };
                match job {
                    None => {
                        info!("[anticheat worker {worker_id}] queue closed, shutting down");
                        break;
                    }
                    Some(job) => {
                        let game_id = job.game.game_id.clone();
                        info!("[anticheat worker {worker_id}] analysing game {game_id}");
                        let started = std::time::Instant::now();
                        let outcome = analyse_game(job.game, &cfg, detector.as_ref()).await;
                        {
                            use std::sync::atomic::Ordering;
                            crate::metrics::ANALYSIS_MILLIS_LAST
                                .store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                            match &outcome {
                                Ok(_) => {
                                    crate::metrics::ANALYSES_TOTAL.fetch_add(1, Ordering::Relaxed)
                                }
                                Err(_) => crate::metrics::ANALYSIS_FAILURES_TOTAL
                                    .fetch_add(1, Ordering::Relaxed),
                            };
                        }
                        match outcome {
                            Ok(report) => {
                                if let Err(e) =
                                    save_and_complete(&pool, &report, &cfg, detector.as_ref()).await
                                {
                                    error!("[anticheat worker {worker_id}] save_report failed for {game_id}: {e}");
                                    if let Err(error) = sqlx::query("UPDATE anticheat_queue SET attempts = attempts + 1, last_error = ? WHERE game_id = ?")
                                        .bind(e.to_string()).bind(&game_id).execute(&pool).await {
                                        error!("[anticheat worker {worker_id}] could not retain report failure for {game_id}: {error}");
                                    }
                                    continue;
                                }
                            }
                            Err(e) => {
                                warn!("[anticheat worker {worker_id}] analysis failed for {game_id}: {e}");
                                let e_str = e.to_string();
                                let _ = sqlx::query(
                                    "UPDATE anticheat_queue SET attempts = attempts + 1, last_error = ? WHERE game_id = ?"
                                )
                                .bind(&e_str)
                                .bind(&game_id)
                                .execute(&pool)
                                .await;
                            }
                        }
                    }
                }
            }
        });
    }

    Ok(AnalysisQueue { tx, cfg, detector })
}

pub(crate) async fn save_and_complete(
    pool: &sqlx::SqlitePool,
    report: &AcReport,
    cfg: &AcConfig,
    detector: &dyn Detector,
) -> AcResult<()> {
    crate::report::store::save_report(pool, report, cfg, detector).await?;
    sqlx::query("DELETE FROM anticheat_queue WHERE game_id = ?")
        .bind(&report.game_id)
        .execute(pool)
        .await?;
    Ok(())
}
