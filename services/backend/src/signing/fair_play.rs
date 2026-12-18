//! Holds an event's prizes until every one of its games has an anti-cheat result, and
//! decides who may enter an event.
//!
//! Only the tournament authority can mark an event finished on chain, and the program
//! lets nobody claim or distribute a prize before that. So the server holds prizes by
//! keeping back an event's last on-chain result (the final of a bracket,
//! `complete_swiss_tournament` for a Swiss event) until [`release_decision`] allows it.
//! Every way of paying a prize, ours or a player's, waits for that result.
//!
//! The rules:
//! - Every game needs a result. A game with none, one the analysis could not check, one
//!   sent to review or flagged, and one ended early by the players holds the event.
//! - A database error holds the event too; it never counts as "nothing waiting".
//! - A large event (5 SOL or 500 USDC in prizes, or more) also waits
//!   [`LARGE_EVENT_REPORT_WINDOW_SECS`] for player reports, and needs an admin's approval.
//! - An admin's approval pays the event as played. "Keep holding" stops it until approved.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::SqlitePool;

use crate::signing::storage::tournament::{TournamentRecord, TournamentStatus};

/// Fewer half-moves than this are too few to judge, the same limit the analysis uses.
pub const MIN_PLIES: u32 = 10;

/// From this many lamports in prizes an event is large.
pub const LARGE_EVENT_LAMPORTS: u64 = 5_000_000_000;
/// From this many USDC base units (6 decimals) in prizes an event is large.
pub const LARGE_EVENT_USDC_UNITS: u64 = 500_000_000;
/// How long a large event waits after its last game for players to report a game.
pub const LARGE_EVENT_REPORT_WINDOW_SECS: i64 = 48 * 60 * 60;

/// Checked games a wallet needs before it may enter an event that asks for them, when the
/// event does not say. Events default to open (0), so this only applies when an admin
/// chooses "qualified" without a number.
pub const DEFAULT_CHECKED_GAMES_NEEDED: u32 = 20;

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Whether an event is large enough to need the report window and an admin's approval.
/// `PRIZE_AUTO_RELEASE_THRESHOLD_LAMPORTS` and `PRIZE_AUTO_RELEASE_THRESHOLD_USDC_UNITS`
/// override the limits.
pub fn is_large_event(t: &TournamentRecord) -> bool {
    is_large(
        t.prize_pool,
        t.usdc_prize_units,
        env_u64(
            "PRIZE_AUTO_RELEASE_THRESHOLD_LAMPORTS",
            LARGE_EVENT_LAMPORTS,
        ),
        env_u64(
            "PRIZE_AUTO_RELEASE_THRESHOLD_USDC_UNITS",
            LARGE_EVENT_USDC_UNITS,
        ),
    )
}

fn is_large(prize_lamports: u64, usdc_units: u64, lamports_limit: u64, usdc_limit: u64) -> bool {
    prize_lamports >= lamports_limit || usdc_units >= usdc_limit
}

/// Whether the event has anything to pay at all.
pub fn has_prizes(t: &TournamentRecord) -> bool {
    t.prize_pool > 0 || t.usdc_prize_units > 0
}

/// One game's anti-cheat result, as far as paying prizes is concerned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum GameCheck {
    /// No result yet: waiting in the queue, being analysed, or never queued.
    Pending,
    Clean,
    /// Fewer than [`MIN_PLIES`] half-moves were played. With none at all the game was a
    /// no-show forfeit; otherwise the players ended it early.
    TooShort {
        plies: u32,
    },
    /// The analysis failed every attempt.
    NotChecked {
        reason: String,
    },
    Review,
    Flag {
        wallets: Vec<String>,
    },
    /// An open fair play case on the game, such as linked players or a pair whose games
    /// look arranged (`fair_play_cases`). A person decides.
    Case {
        kind: String,
    },
}

impl GameCheck {
    /// Whether this game alone keeps the event's prizes back.
    pub fn holds(&self) -> bool {
        match self {
            Self::Clean => false,
            // A no-show cannot hide an engine; a game the players cut short can hide a
            // result they agreed between them, so a person looks at it.
            Self::TooShort { plies } => *plies > 0,
            Self::Pending
            | Self::NotChecked { .. }
            | Self::Review
            | Self::Flag { .. }
            | Self::Case { .. } => true,
        }
    }
}

/// Worst verdict first, so one bad side decides the game.
fn verdict_rank(verdict: &str) -> u8 {
    match verdict {
        "Flag" => 2,
        "Review" => 1,
        _ => 0,
    }
}

type VerdictRow = (String, String, String, String, String, String);

/// The result of each of `game_ids`. Any database error is returned, never read as
/// "nothing found": the caller then holds the money.
pub async fn game_checks(
    pool: &SqlitePool,
    game_ids: &[u64],
) -> Result<Vec<(u64, GameCheck)>, sqlx::Error> {
    if game_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = game_ids.iter().map(u64::to_string).collect();
    let placeholders = vec!["?"; ids.len()].join(",");

    // SAFETY (all three queries): the only dynamic SQL is `placeholders`, a run of
    // literal "?" bind markers; every value is bound, never interpolated.
    let sql = format!(
        "SELECT game_id, engine_version, white_pubkey, black_pubkey, white_verdict, black_verdict
         FROM anticheat_verdicts WHERE game_id IN ({placeholders})"
    );
    let mut q = sqlx::query_as::<_, VerdictRow>(sqlx::AssertSqlSafe(sql));
    for id in &ids {
        q = q.bind(id);
    }
    let mut verdicts: HashMap<String, GameCheck> = HashMap::new();
    let mut ranks: HashMap<String, u8> = HashMap::new();
    for (game_id, engine, white, black, white_verdict, black_verdict) in q.fetch_all(pool).await? {
        // The quick look on free games never clears a game that has stakes.
        if engine == "screen-v1" {
            continue;
        }
        let rank = verdict_rank(&white_verdict).max(verdict_rank(&black_verdict));
        if ranks.get(&game_id).is_some_and(|r| *r >= rank) {
            continue;
        }
        let check = match rank {
            2 => {
                let mut wallets = Vec::new();
                if white_verdict == "Flag" {
                    wallets.push(white);
                }
                if black_verdict == "Flag" {
                    wallets.push(black);
                }
                GameCheck::Flag { wallets }
            }
            1 => GameCheck::Review,
            _ => GameCheck::Clean,
        };
        ranks.insert(game_id.clone(), rank);
        verdicts.insert(game_id, check);
    }

    let sql = format!(
        "SELECT game_id, attempts, COALESCE(last_error, '') FROM anticheat_queue
         WHERE game_id IN ({placeholders})"
    );
    let mut q = sqlx::query_as::<_, (String, i64, String)>(sqlx::AssertSqlSafe(sql));
    for id in &ids {
        q = q.bind(id);
    }
    let max_attempts = i64::from(xfchess_anticheat::config::AcConfig::default().max_attempts);
    let queued: HashMap<String, (i64, String)> = q
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|(id, attempts, error)| (id, (attempts, error)))
        .collect();

    let sql = format!(
        "SELECT game_id, COUNT(*) FROM moves WHERE game_id IN ({placeholders}) GROUP BY game_id"
    );
    let mut q = sqlx::query_as::<_, (String, i64)>(sqlx::AssertSqlSafe(sql));
    for id in &ids {
        q = q.bind(id);
    }
    let plies: HashMap<String, i64> = q.fetch_all(pool).await?.into_iter().collect();
    let cases = crate::signing::fair_play_cases::open_on_games(pool, &ids).await?;

    Ok(game_ids
        .iter()
        .zip(&ids)
        .map(|(game_id, id)| {
            let verdict = verdicts.get(id);
            let check = if let Some(check @ GameCheck::Flag { .. }) = verdict {
                check.clone()
            } else if let Some(kind) = cases.get(id) {
                GameCheck::Case { kind: kind.clone() }
            } else if let Some(check) = verdict {
                check.clone()
            } else if let Some((attempts, error)) = queued.get(id) {
                if *attempts >= max_attempts {
                    GameCheck::NotChecked {
                        reason: if error.is_empty() {
                            "analysis failed".to_string()
                        } else {
                            error.clone()
                        },
                    }
                } else {
                    GameCheck::Pending
                }
            } else {
                let played = plies.get(id).copied().unwrap_or(0);
                match u32::try_from(played) {
                    Ok(p) if p < MIN_PLIES => GameCheck::TooShort { plies: p },
                    _ => GameCheck::Pending,
                }
            };
            (*game_id, check)
        })
        .collect())
}

/// Why an event's prizes are held. Shown to the admin, never to players.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum HoldReason {
    /// Games without a result yet.
    Unchecked {
        games: Vec<u64>,
    },
    NotChecked {
        games: Vec<u64>,
    },
    Review {
        games: Vec<u64>,
    },
    Flagged {
        games: Vec<u64>,
        wallets: Vec<String>,
    },
    /// Games the players ended before [`MIN_PLIES`] half-moves.
    EndedEarly {
        games: Vec<u64>,
    },
    /// Open fair play cases, on games of the event or on the event itself.
    OpenCases {
        games: Vec<u64>,
        cases: Vec<i64>,
    },
    /// A large event waits this long for player reports.
    ReportWindow {
        until: i64,
    },
    /// A large event needs an admin's approval.
    NeedsApproval,
    /// An admin chose "Keep holding".
    KeptByAdmin,
    /// The checks could not be read.
    LookupFailed {
        error: String,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseDecision {
    pub release: bool,
    pub large: bool,
    pub reasons: Vec<HoldReason>,
    pub games: Vec<(u64, GameCheck)>,
}

/// Whether the event's last on-chain result may be sent, which opens its prizes.
/// Only meaningful once the event is finished off-chain.
pub async fn release_decision(
    pool: &SqlitePool,
    t: &TournamentRecord,
    now: i64,
) -> ReleaseDecision {
    // Linked players who got in another way than through the server (a sign-up sent
    // straight to the program) open a case here.
    let linked = if has_prizes(t) {
        crate::signing::fair_play_cases::check_event_players(pool, t.tournament_id, &t.players)
            .await
    } else {
        Ok(())
    };
    let checks = game_checks(pool, &t.state.game_ids(t.tournament_id))
        .await
        .and_then(|c| linked.map(|()| c));
    let cases = match crate::signing::fair_play_cases::open_on_event(pool, t.tournament_id).await {
        Ok(cases) => Ok(cases.into_iter().map(|c| c.id).collect()),
        Err(e) => Err(e),
    };
    decide(t, checks.and_then(|c| cases.map(|ids| (c, ids))), now)
}

/// Each game's result and the ids of open cases on the event itself, or the error that
/// kept them from being read.
pub type EventChecks = Result<(Vec<(u64, GameCheck)>, Vec<i64>), sqlx::Error>;

/// The pure part of [`release_decision`].
pub fn decide(
    t: &TournamentRecord,
    checks: EventChecks,
    now: i64,
) -> ReleaseDecision {
    let large = is_large_event(t);
    if !has_prizes(t) {
        // Nothing to protect: finish the event on chain as soon as it is played.
        return ReleaseDecision {
            release: true,
            large,
            reasons: Vec::new(),
            games: checks.map(|(games, _)| games).unwrap_or_default(),
        };
    }

    let mut reasons = Vec::new();
    let (games, event_cases) = match checks {
        Ok(found) => found,
        Err(e) => {
            reasons.push(HoldReason::LookupFailed {
                error: e.to_string(),
            });
            (Vec::new(), Vec::new())
        }
    };

    let mut unchecked = Vec::new();
    let mut not_checked = Vec::new();
    let mut review = Vec::new();
    let mut flagged = Vec::new();
    let mut flagged_wallets: Vec<String> = Vec::new();
    let mut ended_early = Vec::new();
    let mut case_games = Vec::new();
    for (game_id, check) in &games {
        match check {
            GameCheck::Clean => {}
            GameCheck::TooShort { plies } if *plies == 0 => {}
            GameCheck::TooShort { .. } => ended_early.push(*game_id),
            GameCheck::Pending => unchecked.push(*game_id),
            GameCheck::NotChecked { .. } => not_checked.push(*game_id),
            GameCheck::Review => review.push(*game_id),
            GameCheck::Case { .. } => case_games.push(*game_id),
            GameCheck::Flag { wallets } => {
                flagged.push(*game_id);
                for w in wallets {
                    if !flagged_wallets.contains(w) {
                        flagged_wallets.push(w.clone());
                    }
                }
            }
        }
    }
    if !unchecked.is_empty() {
        reasons.push(HoldReason::Unchecked { games: unchecked });
    }
    if !not_checked.is_empty() {
        reasons.push(HoldReason::NotChecked { games: not_checked });
    }
    if !review.is_empty() {
        reasons.push(HoldReason::Review { games: review });
    }
    if !flagged.is_empty() {
        reasons.push(HoldReason::Flagged {
            games: flagged,
            wallets: flagged_wallets,
        });
    }
    if !ended_early.is_empty() {
        reasons.push(HoldReason::EndedEarly { games: ended_early });
    }
    if !case_games.is_empty() || !event_cases.is_empty() {
        reasons.push(HoldReason::OpenCases {
            games: case_games,
            cases: event_cases,
        });
    }

    if large {
        let until = report_window_end(t, now);
        if now < until {
            reasons.push(HoldReason::ReportWindow { until });
        }
    }

    if t.prize_release_approved {
        // An admin looked and chose to pay as played. A large event's report window
        // still applies; approval is refused before it ends.
        reasons.retain(|r| matches!(r, HoldReason::ReportWindow { .. }));
    } else if t.prize_hold_kept {
        reasons.push(HoldReason::KeptByAdmin);
    } else if large {
        reasons.push(HoldReason::NeedsApproval);
    }

    ReleaseDecision {
        release: reasons.is_empty(),
        large,
        reasons,
        games,
    }
}

/// When a large event's report window ends. An event without a finish time has just
/// finished as far as this rule is concerned.
pub fn report_window_end(t: &TournamentRecord, now: i64) -> i64 {
    t.completed_at.unwrap_or(now) + LARGE_EVENT_REPORT_WINDOW_SECS
}

/// What players see while an event's prizes are held: only that results are under
/// review, never why. Older apps ignore the field and keep showing "Completed".
pub fn results_under_review(t: &TournamentRecord) -> bool {
    t.status == TournamentStatus::Completed && t.prize_hold_since.is_some()
}

/// Games of this wallet that the full analysis checked and found clean on its side.
pub async fn checked_games(pool: &SqlitePool, wallet: &str) -> Result<u32, sqlx::Error> {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT COUNT(DISTINCT game_id) FROM anticheat_verdicts
         WHERE engine_version != 'screen-v1'
           AND ((white_pubkey = ?1 AND white_verdict = 'Clean')
             OR (black_pubkey = ?1 AND black_verdict = 'Clean'))",
    )
    .bind(wallet)
    .fetch_one(pool)
    .await?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Whether any game of this wallet was flagged. Until cases can be decided (phase 6), a
/// flag keeps the wallet out of qualified events.
pub async fn has_flag(pool: &SqlitePool, wallet: &str) -> Result<bool, sqlx::Error> {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM anticheat_verdicts
         WHERE (white_pubkey = ?1 AND white_verdict = 'Flag')
            OR (black_pubkey = ?1 AND black_verdict = 'Flag')",
    )
    .bind(wallet)
    .fetch_one(pool)
    .await?;
    Ok(n > 0)
}

/// Whether `wallet` meets the event's "Who may enter" setting. `Err` means the history
/// could not be read; the caller refuses entry rather than guess.
pub async fn meets_entry_requirement(
    pool: &SqlitePool,
    t: &TournamentRecord,
    wallet: &str,
) -> Result<bool, sqlx::Error> {
    if t.checked_games_needed == 0 {
        return Ok(true);
    }
    if has_flag(pool, wallet).await? {
        return Ok(false);
    }
    Ok(checked_games(pool, wallet).await? >= t.checked_games_needed)
}

/// What a new wallet may play for, per player and game: 1 SOL.
pub const NEW_WALLET_MAX_WAGER_LAMPORTS: u64 = 1_000_000_000;
/// Checked games after which a wallet may play for the contract's full limit.
pub const KNOWN_WALLET_CHECKED_GAMES: u32 = 20;

/// Whether `wallet` may play a wager of `wager_lamports` per player. Up to 1 SOL is open
/// to anyone; more needs 20 checked games, no flagged game and no block from a linked
/// wallet. `Err` means the history could not be read; the caller refuses.
pub async fn may_wager(
    pool: &SqlitePool,
    wallet: &str,
    wager_lamports: u64,
) -> Result<bool, sqlx::Error> {
    if wager_lamports <= NEW_WALLET_MAX_WAGER_LAMPORTS {
        return Ok(true);
    }
    if has_flag(pool, wallet).await? {
        return Ok(false);
    }
    let (blocked,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM account_linkage WHERE wallet = ? AND hard_blocked != 0",
    )
    .bind(wallet)
    .fetch_one(pool)
    .await?;
    if blocked > 0 {
        return Ok(false);
    }
    Ok(checked_games(pool, wallet).await? >= KNOWN_WALLET_CHECKED_GAMES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(prize_pool: u64) -> TournamentRecord {
        let mut t = TournamentRecord::new(7, "held", 0);
        t.prize_pool = prize_pool;
        t.status = TournamentStatus::Completed;
        t.completed_at = Some(1_000);
        t
    }

    fn games(checks: Vec<GameCheck>) -> EventChecks {
        Ok((
            checks
                .into_iter()
                .enumerate()
                .map(|(i, c)| (i as u64 + 1, c))
                .collect(),
            Vec::new(),
        ))
    }

    #[test]
    fn a_small_clean_event_is_released() {
        let d = decide(
            &event(1_000),
            games(vec![GameCheck::Clean, GameCheck::Clean]),
            2_000,
        );
        assert!(d.release, "{:?}", d.reasons);
    }

    #[test]
    fn a_no_show_does_not_hold_but_a_game_cut_short_does() {
        let d = decide(
            &event(1_000),
            games(vec![GameCheck::TooShort { plies: 0 }]),
            2_000,
        );
        assert!(d.release);
        let d = decide(
            &event(1_000),
            games(vec![GameCheck::TooShort { plies: 4 }]),
            2_000,
        );
        assert_eq!(d.reasons, vec![HoldReason::EndedEarly { games: vec![1] }]);
    }

    #[test]
    fn every_kind_of_missing_or_bad_result_holds() {
        for check in [
            GameCheck::Pending,
            GameCheck::NotChecked {
                reason: "engine missing".into(),
            },
            GameCheck::Review,
            GameCheck::Flag {
                wallets: vec!["w".into()],
            },
            GameCheck::Case {
                kind: "linked_players".into(),
            },
        ] {
            let d = decide(
                &event(1_000),
                games(vec![GameCheck::Clean, check.clone()]),
                2_000,
            );
            assert!(!d.release, "{check:?} released the prizes");
        }
    }

    #[test]
    fn an_open_case_on_a_game_or_the_event_holds_until_approved() {
        let d = decide(
            &event(1_000),
            games(vec![
                GameCheck::Clean,
                GameCheck::Case {
                    kind: "pair_pattern".into(),
                },
            ]),
            2_000,
        );
        assert_eq!(
            d.reasons,
            vec![HoldReason::OpenCases {
                games: vec![2],
                cases: vec![]
            }]
        );
        let d = decide(
            &event(1_000),
            Ok((vec![(1, GameCheck::Clean)], vec![5])),
            2_000,
        );
        assert_eq!(
            d.reasons,
            vec![HoldReason::OpenCases {
                games: vec![],
                cases: vec![5]
            }]
        );
        let mut approved = event(1_000);
        approved.prize_release_approved = true;
        assert!(decide(&approved, Ok((vec![(1, GameCheck::Clean)], vec![5])), 2_000).release);
    }

    #[test]
    fn a_database_error_holds() {
        let d = decide(&event(1_000), Err(sqlx::Error::PoolTimedOut), 2_000);
        assert!(!d.release);
        assert!(matches!(d.reasons[0], HoldReason::LookupFailed { .. }));
    }

    #[test]
    fn an_event_without_prizes_is_never_held() {
        let d = decide(&event(0), games(vec![GameCheck::Pending]), 2_000);
        assert!(d.release);
    }

    #[test]
    fn large_means_five_sol_or_five_hundred_usdc_and_up() {
        assert!(is_large(
            5_000_000_000,
            0,
            LARGE_EVENT_LAMPORTS,
            LARGE_EVENT_USDC_UNITS
        ));
        assert!(!is_large(
            4_999_999_999,
            0,
            LARGE_EVENT_LAMPORTS,
            LARGE_EVENT_USDC_UNITS
        ));
        assert!(is_large(
            0,
            500_000_000,
            LARGE_EVENT_LAMPORTS,
            LARGE_EVENT_USDC_UNITS
        ));
        assert!(!is_large(
            0,
            499_999_999,
            LARGE_EVENT_LAMPORTS,
            LARGE_EVENT_USDC_UNITS
        ));
    }

    #[test]
    fn a_large_clean_event_waits_for_the_window_and_an_approval() {
        let mut t = event(LARGE_EVENT_LAMPORTS);
        let before = 1_000 + LARGE_EVENT_REPORT_WINDOW_SECS - 1;
        let after = 1_000 + LARGE_EVENT_REPORT_WINDOW_SECS;
        let d = decide(&t, games(vec![GameCheck::Clean]), before);
        assert!(!d.release);
        let d = decide(&t, games(vec![GameCheck::Clean]), after);
        assert_eq!(d.reasons, vec![HoldReason::NeedsApproval]);
        t.prize_release_approved = true;
        assert!(!decide(&t, games(vec![GameCheck::Clean]), before).release);
        assert!(decide(&t, games(vec![GameCheck::Clean]), after).release);
    }

    #[test]
    fn a_usdc_prize_counts_toward_large() {
        let mut t = event(0);
        t.usdc_prize_units = LARGE_EVENT_USDC_UNITS;
        let d = decide(&t, games(vec![GameCheck::Clean]), 10_000_000);
        assert_eq!(d.reasons, vec![HoldReason::NeedsApproval]);
    }

    #[test]
    fn approval_pays_a_small_event_as_played() {
        let mut t = event(1_000);
        t.prize_release_approved = true;
        let d = decide(
            &t,
            games(vec![GameCheck::Flag {
                wallets: vec!["w".into()],
            }]),
            2_000,
        );
        assert!(d.release);
    }

    #[test]
    fn keep_holding_stops_a_clean_event() {
        let mut t = event(1_000);
        t.prize_hold_kept = true;
        let d = decide(&t, games(vec![GameCheck::Clean]), 2_000);
        assert_eq!(d.reasons, vec![HoldReason::KeptByAdmin]);
    }

    async fn pool() -> anyhow::Result<SqlitePool> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        crate::infrastructure::database::migrate_session_db(&pool).await?;
        Ok(pool)
    }

    async fn verdict(
        pool: &SqlitePool,
        game: u64,
        engine: &str,
        white: &str,
        black: &str,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO anticheat_verdicts (game_id, engine_version, white_pubkey, black_pubkey,
             white_verdict, black_verdict, white_score, black_score, white_signals, black_signals)
             VALUES (?, ?, 'W', 'B', ?, ?, 0, 0, '{}', '{}')",
        )
        .bind(game.to_string())
        .bind(engine)
        .bind(white)
        .bind(black)
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn moves(pool: &SqlitePool, game: u64, n: u32) -> anyhow::Result<()> {
        sqlx::query("INSERT OR IGNORE INTO games (id) VALUES (?)")
            .bind(game.to_string())
            .execute(pool)
            .await?;
        for ply in 0..n {
            sqlx::query("INSERT INTO moves (game_id, move_number, move_uci, player) VALUES (?, ?, 'e2e4', 'W')")
                .bind(game.to_string())
                .bind(ply)
                .execute(pool)
                .await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn results_come_from_verdicts_the_queue_and_the_moves() -> anyhow::Result<()> {
        let pool = pool().await?;
        verdict(&pool, 1, "stockfish-depth18", "Clean", "Clean").await?;
        verdict(&pool, 2, "stockfish-depth18", "Clean", "Flag").await?;
        // A quick look never clears a game.
        verdict(&pool, 3, "screen-v1", "Clean", "Clean").await?;
        moves(&pool, 3, 40).await?;
        sqlx::query("INSERT INTO anticheat_queue (game_id, attempts) VALUES ('4', 1), ('5', 3)")
            .execute(&pool)
            .await?;
        sqlx::query("UPDATE anticheat_queue SET last_error = 'engine missing' WHERE game_id = '5'")
            .execute(&pool)
            .await?;
        moves(&pool, 6, 6).await?;
        // 7: no moves, no queue row, no verdict: a no-show.

        let checks = game_checks(&pool, &[1, 2, 3, 4, 5, 6, 7]).await?;
        assert_eq!(
            checks,
            vec![
                (1, GameCheck::Clean),
                (
                    2,
                    GameCheck::Flag {
                        wallets: vec!["B".into()]
                    }
                ),
                (3, GameCheck::Pending),
                (4, GameCheck::Pending),
                (
                    5,
                    GameCheck::NotChecked {
                        reason: "engine missing".into()
                    }
                ),
                (6, GameCheck::TooShort { plies: 6 }),
                (7, GameCheck::TooShort { plies: 0 }),
            ]
        );

        // An open case outranks every result but a flag; a closed one counts for nothing.
        for game in [1u64, 2, 6] {
            let wallets = ["W".to_string(), "B".to_string()];
            crate::signing::fair_play_cases::open(
                &pool,
                crate::signing::fair_play_cases::NewCase {
                    kind: "pair_pattern",
                    game_id: Some(game),
                    tournament_id: None,
                    wallets: &wallets,
                    note: "",
                    dedupe_key: format!("t:{game}"),
                },
            )
            .await?;
        }
        let case = GameCheck::Case {
            kind: "pair_pattern".into(),
        };
        let checks = game_checks(&pool, &[1, 2, 6]).await?;
        assert_eq!(checks[0], (1, case.clone()));
        assert!(matches!(checks[1].1, GameCheck::Flag { .. }));
        assert_eq!(checks[2], (6, case));
        crate::signing::fair_play_cases::close_on_game(&pool, 1, "no_action", "", "admin").await?;
        assert_eq!(game_checks(&pool, &[1]).await?, vec![(1, GameCheck::Clean)]);
        Ok(())
    }

    #[tokio::test]
    async fn only_clean_full_checks_count_toward_entry() -> anyhow::Result<()> {
        let pool = pool().await?;
        verdict(&pool, 1, "stockfish-depth18", "Clean", "Review").await?;
        verdict(&pool, 2, "stockfish-depth18", "Clean", "Clean").await?;
        verdict(&pool, 3, "screen-v1", "Clean", "Clean").await?;
        assert_eq!(checked_games(&pool, "W").await?, 2);
        assert_eq!(checked_games(&pool, "B").await?, 1);

        let mut t = event(0);
        assert!(
            meets_entry_requirement(&pool, &t, "nobody").await?,
            "open events admit anyone"
        );
        t.checked_games_needed = 2;
        assert!(meets_entry_requirement(&pool, &t, "W").await?);
        assert!(!meets_entry_requirement(&pool, &t, "B").await?);

        verdict(&pool, 4, "stockfish-depth18", "Flag", "Clean").await?;
        assert!(
            !meets_entry_requirement(&pool, &t, "W").await?,
            "a flag keeps a wallet out"
        );
        Ok(())
    }

    #[tokio::test]
    async fn new_wallets_wager_up_to_1_sol_until_20_checked_games() -> anyhow::Result<()> {
        let pool = pool().await?;
        let sol = NEW_WALLET_MAX_WAGER_LAMPORTS;
        assert!(may_wager(&pool, "W", sol).await?, "1 SOL is open to anyone");
        assert!(!may_wager(&pool, "W", sol + 1).await?, "more needs history");
        for game in 0..u64::from(KNOWN_WALLET_CHECKED_GAMES) - 1 {
            verdict(&pool, game, "stockfish-depth18", "Clean", "Clean").await?;
        }
        assert!(
            !may_wager(&pool, "W", 5 * sol).await?,
            "19 checked games are not enough"
        );
        verdict(&pool, 100, "stockfish-depth18", "Clean", "Clean").await?;
        assert!(
            may_wager(&pool, "W", 5 * sol).await?,
            "20 checked games are"
        );

        sqlx::query("INSERT INTO account_linkage (wallet, hard_blocked) VALUES ('W', 1)")
            .execute(&pool)
            .await?;
        assert!(
            !may_wager(&pool, "W", 5 * sol).await?,
            "a block from a linked wallet keeps the limit"
        );
        assert!(may_wager(&pool, "W", sol).await?);

        assert!(may_wager(&pool, "B", sol).await?);
        verdict(&pool, 101, "stockfish-depth18", "Clean", "Flag").await?;
        assert!(
            !may_wager(&pool, "B", 5 * sol).await?,
            "a flagged game keeps the limit"
        );
        Ok(())
    }
}
