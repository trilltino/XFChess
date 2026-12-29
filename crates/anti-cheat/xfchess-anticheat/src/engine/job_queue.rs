use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};
use std::sync::Arc;
use tokio::sync::Notify;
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

/// A waiting game, ordered by need: tournament games, then wagers by size, then free
/// games; equal needs in the order they arrived.
struct Waiting {
    priority: i64,
    seq: u64,
    job: AnalysisJob,
}

impl PartialEq for Waiting {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Waiting {}
impl PartialOrd for Waiting {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Waiting {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority
            .cmp(&other.priority)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

#[derive(Default)]
struct Waiters {
    heap: BinaryHeap<Waiting>,
    /// Games waiting or being analysed, so a retry sweep cannot queue one twice.
    known: HashSet<String>,
    seq: u64,
}

struct Shared {
    waiting: parking_lot::Mutex<Waiters>,
    ready: Notify,
    capacity: usize,
}

impl Shared {
    fn take(&self) -> Option<AnalysisJob> {
        self.waiting.lock().heap.pop().map(|waiting| waiting.job)
    }

    fn finished(&self, game_id: &str) {
        self.waiting.lock().known.remove(game_id);
    }
}

#[derive(Clone)]
pub struct AnalysisQueue {
    shared: Arc<Shared>,
    cfg: Arc<AcConfig>,
    detector: Arc<dyn Detector>,
}

impl AnalysisQueue {
    /// Queues a game unless it is already waiting or being analysed.
    pub async fn enqueue(&self, game: GameRecord) -> AcResult<JobId> {
        let job_id = game.game_id.clone();
        {
            let mut waiting = self.shared.waiting.lock();
            if waiting.known.contains(&job_id) {
                return Ok(job_id);
            }
            if waiting.heap.len() >= self.shared.capacity {
                return Err(crate::error::AcError::QueueFull);
            }
            waiting.seq += 1;
            let seq = waiting.seq;
            waiting.known.insert(job_id.clone());
            waiting.heap.push(Waiting {
                priority: game.context.priority(),
                seq,
                job: AnalysisJob { game },
            });
        }
        self.shared.ready.notify_one();
        Ok(job_id)
    }

    pub fn config(&self) -> &AcConfig {
        &self.cfg
    }

    /// The detector the workers use.
    pub fn detector(&self) -> &dyn Detector {
        self.detector.as_ref()
    }

    /// Games waiting, not counting those being analysed.
    pub fn depth(&self) -> usize {
        self.shared.waiting.lock().heap.len()
    }

    /// A queue with no workers, so tests can see the order games would be taken in.
    #[cfg(test)]
    fn idle(capacity: usize, detector: Arc<dyn Detector>) -> Self {
        Self {
            shared: Arc::new(Shared {
                waiting: parking_lot::Mutex::new(Waiters::default()),
                ready: Notify::new(),
                capacity,
            }),
            cfg: Arc::new(AcConfig::default()),
            detector,
        }
    }
}

pub fn spawn_workers(
    cfg: Arc<AcConfig>,
    detector: Arc<dyn Detector>,
    pool: sqlx::SqlitePool,
) -> AcResult<AnalysisQueue> {
    cfg.validate()?;
    let shared = Arc::new(Shared {
        waiting: parking_lot::Mutex::new(Waiters::default()),
        ready: Notify::new(),
        capacity: cfg.queue_capacity,
    });

    for worker_id in 0..cfg.worker_count {
        let cfg = Arc::clone(&cfg);
        let detector = Arc::clone(&detector);
        let pool = pool.clone();
        let shared = Arc::clone(&shared);

        tokio::spawn(async move {
            info!("[anticheat worker {worker_id}] starting");
            loop {
                let Some(job) = shared.take() else {
                    // A notification sent while nobody waited is kept for the next wait.
                    shared.ready.notified().await;
                    continue;
                };
                let game_id = job.game.game_id.clone();
                info!("[anticheat worker {worker_id}] analysing game {game_id}");
                let started = std::time::Instant::now();
                let outcome = analyse_game(job.game, &cfg, detector.as_ref()).await;
                {
                    use std::sync::atomic::Ordering;
                    crate::metrics::ANALYSIS_MILLIS_LAST
                        .store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                    match &outcome {
                        Ok(_) => crate::metrics::ANALYSES_TOTAL.fetch_add(1, Ordering::Relaxed),
                        Err(_) => {
                            crate::metrics::ANALYSIS_FAILURES_TOTAL.fetch_add(1, Ordering::Relaxed)
                        }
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
                shared.finished(&game_id);
            }
        });
    }

    Ok(AnalysisQueue {
        shared,
        cfg,
        detector,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detector::{Judgement, Screen};
    use crate::types::{GameContext, GameResult, PlayerRef, PlyEval, TimeControl};

    struct Silent;

    impl Detector for Silent {
        fn screen(&self, _game: &GameRecord) -> Screen {
            Screen::default()
        }

        fn judge(&self, _game: &GameRecord, _parity: usize, _evals: &[PlyEval]) -> Judgement {
            Judgement::default()
        }
    }

    fn game(id: &str, context: GameContext) -> GameRecord {
        let player = PlayerRef {
            pubkey: id.into(),
            elo: 1_500,
        };
        GameRecord {
            game_id: id.into(),
            context,
            white: player.clone(),
            black: player,
            time_control: TimeControl {
                base_sec: 600,
                inc_sec: 0,
            },
            start_fen: String::new(),
            moves: Vec::new(),
            result: GameResult::Draw,
            ended_at_ms: 0,
        }
    }

    #[tokio::test]
    async fn games_are_checked_in_order_of_need_and_never_queued_twice() -> anyhow::Result<()> {
        let queue = AnalysisQueue::idle(4, Arc::new(Silent));
        let wager = |stake_units| GameContext::Pvp { stake_units };
        queue.enqueue(game("free", wager(0))).await?;
        queue.enqueue(game("small wager", wager(2_000_000))).await?;
        queue
            .enqueue(game(
                "tournament",
                GameContext::Tournament {
                    tournament_id: 1,
                    round: 1,
                },
            ))
            .await?;
        queue
            .enqueue(game("large wager", wager(100_000_000)))
            .await?;
        // Already waiting: a retry sweep may offer it again; it keeps its place.
        queue.enqueue(game("free", wager(0))).await?;
        assert_eq!(queue.depth(), 4);
        assert!(matches!(
            queue.enqueue(game("one too many", wager(0))).await,
            Err(crate::error::AcError::QueueFull)
        ));

        let mut order = Vec::new();
        while let Some(job) = queue.shared.take() {
            order.push(job.game.game_id);
        }
        assert_eq!(order, ["tournament", "large wager", "small wager", "free"]);

        // Still being analysed until the worker says it finished.
        queue.enqueue(game("free", wager(0))).await?;
        assert_eq!(queue.depth(), 0);
        queue.shared.finished("free");
        queue.enqueue(game("free", wager(0))).await?;
        assert_eq!(queue.depth(), 1);
        Ok(())
    }
}
