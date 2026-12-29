use crate::signing::fair_play_cases::{self, FinishedResult};
use crate::signing::stake::Stake;
use crate::signing::AppState;
use crate::telemetry::worker_metrics;
use std::sync::atomic::Ordering;
use tracing::{error, info, warn};
use xfchess_anticheat::ingest::{build_game_record, GameMeta, MoveRow};

const MIN_PLIES: usize = 10;

pub struct FinalizedGame {
    pub game_id: u64,
    pub white: String,
    pub black: String,
    pub winner: Option<String>,
    pub stake: Stake,
    pub tournament_id: Option<u64>,
    pub base_time_seconds: u32,
    pub increment_seconds: u32,
    /// Check in full even a free game the quick look would let through: a player
    /// reported its opponent.
    pub full_check: bool,
}

pub async fn enqueue_game_analysis(state: &AppState, game: FinalizedGame) {
    let pool = state.store.pool();
    let game_id_str = game.game_id.to_string();

    type RawMove = (
        i64,
        String,
        Option<String>,
        String,
        i64,
        i64,
        Option<i64>,
        Option<i64>,
    );
    let raw_moves: Vec<RawMove> = sqlx::query_as(
        "SELECT m.move_number, m.move_uci, m.fen_after, m.player, m.timestamp,
                COALESCE(t.blurred, 0), t.think_ms, t.reported_at
         FROM moves m
         LEFT JOIN move_telemetry t
                ON t.game_id = m.game_id AND t.move_number = m.move_number
         WHERE m.game_id = ? ORDER BY m.move_number ASC",
    )
    .bind(&game_id_str)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    let white_elo = fetch_elo(state, &game.white).await;
    let black_elo = fetch_elo(state, &game.black).await;

    // The checks that look beyond this game's moves: linked players meeting for money,
    // and the earlier games of the same two players. Short games too, so a quickly
    // arranged result cannot pass unseen.
    let finished = FinishedResult {
        game_id: game.game_id,
        white: game.white.clone(),
        black: game.black.clone(),
        winner: game.winner.clone(),
        plies: u32::try_from(raw_moves.len()).unwrap_or(u32::MAX),
        opening: raw_moves.iter().take(10).map(|m| m.1.clone()).collect(),
        stake: game.stake,
        tournament_id: game.tournament_id,
        white_elo,
        black_elo,
        ended_at: chrono::Utc::now().timestamp(),
    };
    fair_play_cases::check_finished_game(&pool, fair_play_cases::detector().as_ref(), &finished)
        .await;

    let Some(queue) = state.anticheat_queue.clone() else {
        return;
    };
    if raw_moves.len() < MIN_PLIES {
        return;
    }

    let mut rows: Vec<MoveRow> = raw_moves
        .iter()
        .map(
            |(move_number, move_uci, fen_after, player, timestamp, blurred, think_ms, _)| MoveRow {
                move_number: *move_number,
                move_uci: move_uci.clone(),
                fen_after: fen_after.clone(),
                player: player.clone(),
                timestamp: *timestamp,
                blurred: *blurred != 0,
                think_ms: think_ms.map(|t| t.max(0) as u32),
            },
        )
        .collect();

    // Move times come from the players' own clients, so drop any that can't be true.
    let reported_at: Vec<Option<i64>> = raw_moves.iter().map(|r| r.7).collect();
    for side in queue.detector().clean_telemetry(&mut rows, &reported_at) {
        warn!("[anticheat] game {game_id_str}: discarded impossible move times from {side}");
        worker_metrics::TELEMETRY_DISCARDED_TOTAL.fetch_add(1, Ordering::Relaxed);
    }

    let (tournament_id, tournament_round) =
        resolve_tournament_context(state, game.tournament_id, game.game_id).await;

    let meta = GameMeta {
        game_id: game_id_str.clone(),
        player_white: game.white.clone(),
        player_black: game.black.clone(),
        white_elo,
        black_elo,
        stake_units: game.stake.raw(),
        tournament_id,
        tournament_round,
        winner: game.winner.clone(),
        end_time: Some(chrono::Utc::now().timestamp()),
        time_base_sec: if game.base_time_seconds == 0 {
            600
        } else {
            game.base_time_seconds
        },
        time_inc_sec: game.increment_seconds,
    };

    let record = match build_game_record(&rows, &meta) {
        Ok(r) => r,
        Err(e) => {
            warn!("[anticheat] cannot build record for game {game_id_str}: {e}");
            return;
        }
    };

    // Casual free games use engine analysis only when the quick look finds a reason; staked games
    // always do, and so do the free games of a player still short of the checked games
    // that open bigger wagers and qualified events. Those wait behind every money game.
    let stakes = game.full_check
        || game.stake.is_staked()
        || tournament_id.is_some()
        || building_history(&pool, &game.white).await
        || building_history(&pool, &game.black).await;
    if !stakes {
        let screen = queue.detector().screen(&record);
        if !screen.suspicious {
            worker_metrics::ANTICHEAT_SCREENED_OUT_TOTAL.fetch_add(1, Ordering::Relaxed);
            // Persist the screen result so cross-game queries can see the
            // game was looked at. Never produces Review/Flag on its own.
            sqlx::query(
                "INSERT OR IGNORE INTO anticheat_verdicts
                 (game_id, engine_version, analysis_depth,
                  white_pubkey, black_pubkey, white_verdict, black_verdict,
                  white_score, black_score, white_signals, black_signals, report_path)
                 VALUES (?, 'screen-v1', 0, ?, ?, 'Clean', 'Clean', ?, ?, '{}', '{}', '')",
            )
            .bind(&game_id_str)
            .bind(&game.white)
            .bind(&game.black)
            .bind(screen.white_score)
            .bind(screen.black_score)
            .execute(&pool)
            .await
            .ok();
            info!(
                "[anticheat] game {game_id_str} passed the quick look — skipping engine analysis"
            );
            return;
        }
        info!(
            "[anticheat] game {game_id_str} failed the quick look (w {:.2} / b {:.2}) — full analysis",
            screen.white_score, screen.black_score
        );
    }

    // Persist the pending row before enqueueing so queue saturation or crashes cannot bypass the prize gate.
    sqlx::query("INSERT OR IGNORE INTO anticheat_queue (game_id, priority) VALUES (?, ?)")
        .bind(&game_id_str)
        .bind(record.context.priority())
        .execute(&pool)
        .await
        .ok();

    match queue.enqueue(record).await {
        Ok(_) => {
            worker_metrics::ANTICHEAT_ENQUEUED_TOTAL.fetch_add(1, Ordering::Relaxed);
            info!("[anticheat] game {game_id_str} queued for analysis");
        }
        Err(e) => {
            worker_metrics::ANTICHEAT_DROPPED_TOTAL.fetch_add(1, Ordering::Relaxed);
            error!("[anticheat] failed to enqueue game {game_id_str}: {e}");
        }
    }
    worker_metrics::ANTICHEAT_QUEUE_DEPTH.store(queue.depth() as u64, Ordering::Relaxed);
}

const REINGEST_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5 * 60);
const REINGEST_MIN_AGE_SECS: i64 = 10 * 60;
const REINGEST_BATCH: i64 = 50;

pub fn spawn_reingest_sweep(state: std::sync::Arc<AppState>) {
    let Some(queue) = &state.anticheat_queue else {
        return;
    };
    let max_attempts = i64::from(queue.config().max_attempts);
    let shutdown = state.shutdown.clone();
    shutdown.spawn(async move {
        info!(
            "[anticheat] re-ingest sweep started ({}s interval)",
            REINGEST_INTERVAL.as_secs()
        );
        let mut ticker = tokio::time::interval(REINGEST_INTERVAL);
        ticker.tick().await; // skip immediate first tick
        while state.shutdown.tick(&mut ticker).await {
            sweep_once(&state, max_attempts).await;
        }
    });
}

async fn sweep_once(state: &AppState, max_attempts: i64) {
    let pool = state.store.pool();
    // Games past their last attempt are "not checked": they hold the money that depends on
    // them until an admin decides, and the alert on this gauge says so.
    match sqlx::query_as::<_, (i64,)>(
        "SELECT COUNT(*) FROM anticheat_queue q
         LEFT JOIN anticheat_verdicts v ON v.game_id = q.game_id
         WHERE v.game_id IS NULL AND q.attempts >= ?",
    )
    .bind(max_attempts)
    .fetch_one(&pool)
    .await
    {
        Ok((n,)) => {
            worker_metrics::ANTICHEAT_NOT_CHECKED_GAMES.store(n.max(0) as u64, Ordering::Relaxed)
        }
        Err(e) => warn!("[anticheat] could not count games that were not checked: {e}"),
    }
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT q.game_id FROM anticheat_queue q
         LEFT JOIN anticheat_verdicts v ON v.game_id = q.game_id
         WHERE v.game_id IS NULL
           AND q.attempts < ?
           AND q.queued_at < strftime('%s','now') - (? << q.attempts)
         ORDER BY q.priority DESC, q.queued_at ASC LIMIT ?",
    )
    .bind(max_attempts)
    // Each failed attempt doubles the wait: 10, 20, then 40 minutes after the game.
    .bind(REINGEST_MIN_AGE_SECS)
    .bind(REINGEST_BATCH)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    for (game_id_str,) in rows {
        let Ok(game_id) = game_id_str.parse::<u64>() else {
            continue;
        };
        // Rebuild the job from the completed game record.
        type GameRow = (
            Option<String>,
            Option<String>,
            Option<String>,
            String,
            i64,
            f64,
        );
        let game_row: Option<GameRow> = sqlx::query_as(
            "SELECT player_white, player_black, winner, currency, stake_units, stake_amount
             FROM games WHERE id = ?",
        )
        .bind(&game_id_str)
        .fetch_optional(&pool)
        .await
        .unwrap_or_default();

        let Some((Some(white), Some(black), winner, currency, stake_units, stake_sol)) = game_row
        else {
            // Nothing to rebuild from — count the attempt so the row ages out.
            sqlx::query(
                "UPDATE anticheat_queue SET attempts = attempts + 1,
                 last_error = 'no games row to rebuild from' WHERE game_id = ?",
            )
            .bind(&game_id_str)
            .execute(&pool)
            .await
            .ok();
            continue;
        };

        info!("[anticheat] re-ingesting game {game_id_str}");
        enqueue_game_analysis(
            state,
            FinalizedGame {
                game_id,
                white,
                black,
                winner,
                stake: crate::db::repository::stored_stake(&currency, stake_units, stake_sol),
                tournament_id: None,
                base_time_seconds: 0,
                increment_seconds: 0,
                // Only games picked for a full check get a queue row.
                full_check: true,
            },
        )
        .await;
    }
}

/// Whether the wallet has fewer checked games than a known wallet needs. A lookup error
/// counts as yes: the game is then checked in full.
async fn building_history(pool: &sqlx::SqlitePool, wallet: &str) -> bool {
    crate::signing::fair_play::checked_games(pool, wallet)
        .await
        .map_or(true, |n| {
            n < crate::signing::fair_play::KNOWN_WALLET_CHECKED_GAMES
        })
}

async fn fetch_elo(state: &AppState, pubkey: &str) -> u32 {
    state
        .elo_cache
        .get_elo(pubkey)
        .await
        .map(|e| (e.elo_rating / 100.0) as u32)
        .unwrap_or(1200)
}

async fn resolve_tournament_context(
    state: &AppState,
    hint: Option<u64>,
    game_id: u64,
) -> (Option<u64>, Option<u32>) {
    fn round_in(
        t: &crate::signing::storage::tournament::TournamentRecord,
        game_id: u64,
    ) -> Option<u32> {
        t.state
            .round_of_game(t.tournament_id, game_id)
            .map(|round| u32::from(round) + 1)
    }

    if let Some(tid) = hint {
        let round = match state.tournament_store.get(tid).await {
            Some(t) => round_in(&t, game_id),
            None => None,
        };
        return (Some(tid), round);
    }

    match state.tournament_store.find_by_game(game_id).await {
        Some(t) => (Some(t.tournament_id), round_in(&t, game_id)),
        None => (None, None),
    }
}
