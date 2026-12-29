//! Fair play cases: what a person has to look at beyond one game's engine result.
//!
//! A case opens when strongly linked wallets meet where money is at stake, when the games
//! two wallets played each other look arranged, or when a player's results before an event
//! with a rating limit look like losing on purpose. The last two are judged by the private
//! detector ([`xfchess_anticheat::detector::Detector::judge_pair`] and `judge_form`).
//!
//! An open case on a game holds its wager like a flagged game; an open case on an event
//! holds its prizes. A person closes it. Opening a case accuses nobody, and players only
//! see that results are under review.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::SqlitePool;
use xfchess_anticheat::detector::{Detector, FormGame, PairGame};

use crate::signing::linkage;
use crate::signing::stake::{column, Stake};

/// The detector the pair and form checks use: the private one in a deployed build.
pub fn detector() -> &'static std::sync::Arc<dyn Detector> {
    static DETECTOR: std::sync::OnceLock<std::sync::Arc<dyn Detector>> = std::sync::OnceLock::new();
    DETECTOR.get_or_init(xfchess_detector::detector)
}

/// Half-moves of a game's opening kept for the pair check.
const OPENING_PLIES: usize = 10;
/// Earlier results of a player read for the form check.
const FORM_GAMES: i64 = 30;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Case {
    pub id: i64,
    pub kind: String,
    pub game_id: Option<String>,
    pub tournament_id: Option<i64>,
    pub wallets: Vec<String>,
    pub note: String,
    pub status: String,
    pub decision: Option<String>,
    pub decision_note: Option<String>,
    pub decided_by: Option<String>,
    pub decided_at: Option<i64>,
    pub opened_at: i64,
}

type CaseRow = (
    i64,
    String,
    Option<String>,
    Option<i64>,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    i64,
);

const CASE_COLUMNS: &str = "id, kind, game_id, tournament_id, wallets, note, status, decision,
     decision_note, decided_by, decided_at, opened_at";

fn case_from(row: CaseRow) -> Case {
    let (
        id,
        kind,
        game_id,
        tournament_id,
        wallets,
        note,
        status,
        decision,
        decision_note,
        decided_by,
        decided_at,
        opened_at,
    ) = row;
    Case {
        id,
        kind,
        game_id,
        tournament_id,
        wallets: serde_json::from_str(&wallets).unwrap_or_default(),
        note,
        status,
        decision,
        decision_note,
        decided_by,
        decided_at,
        opened_at,
    }
}

pub struct NewCase<'a> {
    pub kind: &'a str,
    pub game_id: Option<u64>,
    pub tournament_id: Option<u64>,
    pub wallets: &'a [String],
    pub note: &'a str,
    /// The same key never opens a second case.
    pub dedupe_key: String,
}

/// Opens a case. `Ok(true)` if it is new.
pub async fn open(pool: &SqlitePool, case: NewCase<'_>) -> Result<bool, sqlx::Error> {
    let wallets = serde_json::to_string(case.wallets).unwrap_or_else(|_| "[]".to_string());
    let tournament = case.tournament_id.and_then(|t| i64::try_from(t).ok());
    let done = sqlx::query(
        "INSERT OR IGNORE INTO fair_play_cases (kind, game_id, tournament_id, wallets, note, dedupe_key)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(case.kind)
    .bind(case.game_id.map(|g| g.to_string()))
    .bind(tournament)
    .bind(wallets)
    .bind(case.note)
    .bind(&case.dedupe_key)
    .execute(pool)
    .await?;
    let new = done.rows_affected() > 0;
    if new {
        tracing::warn!(
            "[fair-play] case opened: {} (game {:?}, event {:?})",
            case.kind,
            case.game_id,
            case.tournament_id
        );
    }
    Ok(new)
}

/// The kind of the oldest open case on each of `game_ids` that has one.
pub async fn open_on_games(
    pool: &SqlitePool,
    game_ids: &[String],
) -> Result<HashMap<String, String>, sqlx::Error> {
    if game_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = vec!["?"; game_ids.len()].join(",");
    // SAFETY: the only dynamic SQL is `placeholders`, literal "?" bind markers.
    let sql = format!(
        "SELECT game_id, kind FROM fair_play_cases
         WHERE status = 'open' AND game_id IN ({placeholders}) ORDER BY id DESC"
    );
    let mut q = sqlx::query_as::<_, (String, String)>(sqlx::AssertSqlSafe(sql));
    for id in game_ids {
        q = q.bind(id);
    }
    Ok(q.fetch_all(pool).await?.into_iter().collect())
}

/// Open cases on the event itself (not on one of its games).
pub async fn open_on_event(
    pool: &SqlitePool,
    tournament_id: u64,
) -> Result<Vec<Case>, sqlx::Error> {
    let sql = format!(
        "SELECT {CASE_COLUMNS} FROM fair_play_cases
         WHERE status = 'open' AND tournament_id = ? AND game_id IS NULL ORDER BY id"
    );
    let rows: Vec<CaseRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(i64::try_from(tournament_id).unwrap_or(i64::MAX))
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(case_from).collect())
}

/// Cases, newest first; `open_only` leaves out closed ones.
pub async fn list(
    pool: &SqlitePool,
    open_only: bool,
    limit: i64,
) -> Result<Vec<Case>, sqlx::Error> {
    let sql = format!(
        "SELECT {CASE_COLUMNS} FROM fair_play_cases
         WHERE (?1 = 0 OR status = 'open') ORDER BY id DESC LIMIT ?2"
    );
    let rows: Vec<CaseRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(i64::from(open_only))
        .bind(limit)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(case_from).collect())
}

pub async fn get(pool: &SqlitePool, id: i64) -> Result<Option<Case>, sqlx::Error> {
    let sql = format!("SELECT {CASE_COLUMNS} FROM fair_play_cases WHERE id = ?");
    let row: Option<CaseRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(case_from))
}

/// Closes an open case with a person's decision. `Ok(false)` if it was not open.
pub async fn close(
    pool: &SqlitePool,
    id: i64,
    decision: &str,
    note: &str,
    by: &str,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE fair_play_cases SET status = 'closed', decision = ?, decision_note = ?,
             decided_by = ?, decided_at = strftime('%s','now')
         WHERE id = ? AND status = 'open'",
    )
    .bind(decision)
    .bind(note)
    .bind(by)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Closes every open case on a game, when a person decided its held wager.
pub async fn close_on_game(
    pool: &SqlitePool,
    game_id: u64,
    decision: &str,
    note: &str,
    by: &str,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE fair_play_cases SET status = 'closed', decision = ?, decision_note = ?,
             decided_by = ?, decided_at = strftime('%s','now')
         WHERE game_id = ? AND status = 'open'",
    )
    .bind(decision)
    .bind(note)
    .bind(by)
    .bind(game_id.to_string())
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Closes every open case on an event and its games, when a person approved paying it.
pub async fn close_on_event(
    pool: &SqlitePool,
    tournament_id: u64,
    decision: &str,
    note: &str,
    by: &str,
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE fair_play_cases SET status = 'closed', decision = ?, decision_note = ?,
             decided_by = ?, decided_at = strftime('%s','now')
         WHERE tournament_id = ? AND status = 'open'",
    )
    .bind(decision)
    .bind(note)
    .bind(by)
    .bind(i64::try_from(tournament_id).unwrap_or(i64::MAX))
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// A finished game, as the pair and form checks read it.
#[derive(Debug, Clone)]
pub struct FinishedResult {
    pub game_id: u64,
    pub white: String,
    pub black: String,
    pub winner: Option<String>,
    pub plies: u32,
    pub opening: Vec<String>,
    pub stake: Stake,
    pub tournament_id: Option<u64>,
    pub white_elo: u32,
    pub black_elo: u32,
    pub ended_at: i64,
}

impl FinishedResult {
    fn at_stake(&self) -> bool {
        self.stake.is_staked() || self.tournament_id.is_some()
    }
}

pub async fn record_result(pool: &SqlitePool, r: &FinishedResult) -> Result<(), sqlx::Error> {
    let opening = r
        .opening
        .iter()
        .take(OPENING_PLIES)
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    sqlx::query(
        "INSERT OR IGNORE INTO fair_play_results
         (game_id, white, black, winner, plies, opening, wager_lamports, currency,
          stake_units, tournament_id, white_elo, black_elo, ended_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(r.game_id.to_string())
    .bind(&r.white)
    .bind(&r.black)
    .bind(&r.winner)
    .bind(i64::from(r.plies))
    .bind(opening)
    .bind(column(r.stake.lamports()))
    .bind(r.stake.currency().as_str())
    .bind(column(r.stake.usdc_units()))
    .bind(r.tournament_id.and_then(|t| i64::try_from(t).ok()))
    .bind(i64::from(r.white_elo))
    .bind(i64::from(r.black_elo))
    .bind(r.ended_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// Every finished game between `a` and `b`, oldest first.
pub async fn pair_history(
    pool: &SqlitePool,
    a: &str,
    b: &str,
) -> Result<Vec<PairGame>, sqlx::Error> {
    type Row = (
        String,
        String,
        String,
        Option<String>,
        i64,
        String,
        i64,
        Option<i64>,
        i64,
        i64,
        i64,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT game_id, white, black, winner, plies, opening, stake_units, tournament_id,
                white_elo, black_elo, ended_at
         FROM fair_play_results
         WHERE (white = ?1 AND black = ?2) OR (white = ?2 AND black = ?1)
         ORDER BY ended_at, game_id",
    )
    .bind(a)
    .bind(b)
    .fetch_all(pool)
    .await?;
    let num = |n: i64| u32::try_from(n).unwrap_or(0);
    Ok(rows
        .into_iter()
        .map(|row| {
            let (game_id, white, black, winner, plies, opening, stake, tournament) =
                (row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7);
            PairGame {
                game_id,
                white,
                black,
                winner,
                plies: num(plies),
                opening: opening.split_whitespace().map(str::to_string).collect(),
                stake_units: u64::try_from(stake).unwrap_or(0),
                tournament_id: tournament.and_then(|t| u64::try_from(t).ok()),
                white_elo: num(row.8),
                black_elo: num(row.9),
                ended_at: row.10,
            }
        })
        .collect())
}

/// The player's latest finished games, oldest first, with the accuracy the analysis
/// stored for their side when there is one.
pub async fn form_history(pool: &SqlitePool, wallet: &str) -> Result<Vec<FormGame>, sqlx::Error> {
    type Row = (
        String,
        String,
        Option<String>,
        i64,
        i64,
        i64,
        i64,
        Option<f64>,
        Option<f64>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.game_id, r.white, r.winner, r.plies, r.white_elo, r.black_elo, r.ended_at,
                (SELECT json_extract(v.white_signals, '$.avg_cpl') FROM anticheat_verdicts v
                  WHERE v.game_id = r.game_id AND v.engine_version != 'screen-v1' LIMIT 1),
                (SELECT json_extract(v.black_signals, '$.avg_cpl') FROM anticheat_verdicts v
                  WHERE v.game_id = r.game_id AND v.engine_version != 'screen-v1' LIMIT 1)
         FROM fair_play_results r
         WHERE r.white = ?1 OR r.black = ?1
         ORDER BY r.ended_at DESC, r.game_id DESC LIMIT ?2",
    )
    .bind(wallet)
    .bind(FORM_GAMES)
    .fetch_all(pool)
    .await?;
    let mut games: Vec<FormGame> = rows
        .into_iter()
        .map(
            |(game_id, white, winner, plies, white_elo, black_elo, ended_at, w_cpl, b_cpl)| {
                let is_white = white == wallet;
                let score = match winner.as_deref() {
                    None => 0.5,
                    Some(w) if w == wallet => 1.0,
                    Some(_) => 0.0,
                };
                let (own, opp, cpl) = if is_white {
                    (white_elo, black_elo, w_cpl)
                } else {
                    (black_elo, white_elo, b_cpl)
                };
                FormGame {
                    game_id,
                    score,
                    plies: u32::try_from(plies).unwrap_or(0),
                    own_elo: u32::try_from(own).unwrap_or(0),
                    opponent_elo: u32::try_from(opp).unwrap_or(0),
                    avg_cpl: cpl,
                    ended_at,
                }
            },
        )
        .collect();
    games.reverse();
    Ok(games)
}

/// The checks on a finished game that look beyond its moves. Records the result, then
/// opens a case if strongly linked wallets played for money, or if the private detector
/// finds the pair's games arranged. A database error is logged: the engine analysis and
/// the wait still protect the money.
pub async fn check_finished_game(pool: &SqlitePool, detector: &dyn Detector, r: &FinishedResult) {
    if let Err(e) = record_result(pool, r).await {
        tracing::warn!("[fair-play] game {}: result not recorded: {e}", r.game_id);
        return;
    }
    let wallets = [r.white.clone(), r.black.clone()];
    if r.at_stake() {
        match linkage::links(pool, &r.white, &r.black).await {
            Ok(kinds) if kinds.iter().any(|k| k.strong()) => {
                let note = format!(
                    "These wallets are linked ({}) and played for money.",
                    describe_links(&kinds)
                );
                let case = NewCase {
                    kind: "linked_players",
                    game_id: Some(r.game_id),
                    tournament_id: r.tournament_id,
                    wallets: &wallets,
                    note: &note,
                    dedupe_key: format!("linked:{}", r.game_id),
                };
                if let Err(e) = open(pool, case).await {
                    tracing::warn!("[fair-play] game {}: case not opened: {e}", r.game_id);
                }
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("[fair-play] game {}: links unreadable: {e}", r.game_id),
        }
    }
    let games = match pair_history(pool, &r.white, &r.black).await {
        Ok(g) => g,
        Err(e) => {
            tracing::warn!(
                "[fair-play] game {}: pair history unreadable: {e}",
                r.game_id
            );
            return;
        }
    };
    if let Some(finding) = detector.judge_pair(&games) {
        let case = NewCase {
            kind: finding.kind,
            game_id: Some(r.game_id),
            tournament_id: r.tournament_id,
            wallets: &wallets,
            note: &finding.note,
            dedupe_key: format!("pair:{}", r.game_id),
        };
        if let Err(e) = open(pool, case).await {
            tracing::warn!("[fair-play] game {}: case not opened: {e}", r.game_id);
        }
    }
}

/// The check when a player joins an event with a rating limit: whether their results
/// before it look like losing on purpose. Opens a case on the event; never refuses entry,
/// which would show the player what is checked.
pub async fn check_form_for_event(
    pool: &SqlitePool,
    detector: &dyn Detector,
    tournament_id: u64,
    wallet: &str,
) {
    let games = match form_history(pool, wallet).await {
        Ok(g) => g,
        Err(e) => {
            tracing::warn!("[fair-play] event {tournament_id}: form of {wallet} unreadable: {e}");
            return;
        }
    };
    if let Some(finding) = detector.judge_form(wallet, &games) {
        let wallets = [wallet.to_string()];
        let case = NewCase {
            kind: finding.kind,
            game_id: None,
            tournament_id: Some(tournament_id),
            wallets: &wallets,
            note: &finding.note,
            dedupe_key: format!("form:{tournament_id}:{wallet}"),
        };
        if let Err(e) = open(pool, case).await {
            tracing::warn!("[fair-play] event {tournament_id}: case not opened: {e}");
        }
    }
}

/// Opens a case for each pair of strongly linked players in an event. Linked wallets
/// cannot sign up through the server, so this catches sign-ups sent straight to the
/// program.
pub async fn check_event_players(
    pool: &SqlitePool,
    tournament_id: u64,
    players: &[String],
) -> Result<(), sqlx::Error> {
    for (a, b, kinds) in linkage::strong_pairs(pool, players).await? {
        let wallets = [a.clone(), b.clone()];
        let note = format!(
            "Two players in this event are linked ({}).",
            describe_links(&kinds)
        );
        open(
            pool,
            NewCase {
                kind: "linked_players",
                game_id: None,
                tournament_id: Some(tournament_id),
                wallets: &wallets,
                note: &note,
                dedupe_key: format!("event-linked:{tournament_id}:{a}:{b}"),
            },
        )
        .await?;
    }
    Ok(())
}

pub fn describe_links(kinds: &[linkage::LinkKind]) -> String {
    kinds
        .iter()
        .map(|k| match k {
            linkage::LinkKind::SameDevice => "same device",
            linkage::LinkKind::Funded => "one funded the other",
            linkage::LinkKind::SameNetwork => "same network",
            linkage::LinkKind::SameFunder => "same funder",
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use xfchess_anticheat::detector::{Finding, Judgement, Screen};
    use xfchess_anticheat::types::{GameRecord, PlyEval};

    async fn pool() -> anyhow::Result<SqlitePool> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        crate::infrastructure::database::migrate_session_db(&pool).await?;
        Ok(pool)
    }

    /// Flags any pair with three games or more, and any player with a loss; stands in
    /// for the private rules.
    struct Strict;
    impl Detector for Strict {
        fn screen(&self, _: &GameRecord) -> Screen {
            Screen::default()
        }
        fn judge(&self, _: &GameRecord, _: usize, _: &[PlyEval]) -> Judgement {
            Judgement::default()
        }
        fn judge_pair(&self, games: &[PairGame]) -> Option<Finding> {
            (games.len() >= 3).then(|| Finding {
                kind: "pair_pattern",
                note: format!("{} games", games.len()),
            })
        }
        fn judge_form(&self, _: &str, games: &[FormGame]) -> Option<Finding> {
            games.iter().any(|g| g.score == 0.0).then(|| Finding {
                kind: "form",
                note: "lost".into(),
            })
        }
    }

    fn result(id: u64, white: &str, black: &str, wager: u64) -> FinishedResult {
        FinishedResult {
            game_id: id,
            white: white.into(),
            black: black.into(),
            winner: Some(white.into()),
            plies: 30,
            opening: vec!["e2e4".into(), "e7e5".into()],
            stake: Stake::usdc(wager),
            tournament_id: None,
            white_elo: 1500,
            black_elo: 1400,
            ended_at: i64::try_from(id).unwrap_or(0),
        }
    }

    #[tokio::test]
    async fn linked_wallets_playing_for_money_open_a_case_on_the_game() -> anyhow::Result<()> {
        let pool = pool().await?;
        linkage::record_device(&pool, "A", "phone").await;
        linkage::record_device(&pool, "B", "phone").await;
        let none = xfchess_detector::detector();

        check_finished_game(&pool, none.as_ref(), &result(1, "A", "B", 0)).await;
        assert!(
            open_on_games(&pool, &["1".into()]).await?.is_empty(),
            "free game"
        );

        check_finished_game(&pool, none.as_ref(), &result(2, "A", "B", 5)).await;
        let open = open_on_games(&pool, &["2".into()]).await?;
        assert_eq!(open.get("2").map(String::as_str), Some("linked_players"));
        // Seeing the game again opens nothing new.
        check_finished_game(&pool, none.as_ref(), &result(2, "A", "B", 5)).await;
        assert_eq!(list(&pool, true, 10).await?.len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn the_detector_judges_the_whole_history_of_the_pair() -> anyhow::Result<()> {
        let pool = pool().await?;
        check_finished_game(&pool, &Strict, &result(1, "A", "B", 5)).await;
        check_finished_game(&pool, &Strict, &result(2, "B", "A", 5)).await;
        assert!(list(&pool, true, 10).await?.is_empty());
        check_finished_game(&pool, &Strict, &result(3, "A", "C", 5)).await;
        assert!(list(&pool, true, 10).await?.is_empty(), "another opponent");
        check_finished_game(&pool, &Strict, &result(4, "A", "B", 5)).await;
        let cases = list(&pool, true, 10).await?;
        assert_eq!(cases.len(), 1);
        assert_eq!(cases[0].kind, "pair_pattern");
        assert_eq!(cases[0].note, "3 games");
        assert_eq!(cases[0].game_id.as_deref(), Some("4"));
        assert_eq!(cases[0].wallets, vec!["A".to_string(), "B".to_string()]);

        let history = pair_history(&pool, "B", "A").await?;
        assert_eq!(
            history
                .iter()
                .map(|g| g.game_id.as_str())
                .collect::<Vec<_>>(),
            vec!["1", "2", "4"]
        );
        assert_eq!(
            history[0].opening,
            vec!["e2e4".to_string(), "e7e5".to_string()]
        );

        assert!(close(&pool, cases[0].id, "no_action", "friends", "admin").await?);
        assert!(!close(&pool, cases[0].id, "no_action", "again", "admin").await?);
        assert!(open_on_games(&pool, &["4".into()]).await?.is_empty());
        let closed = get(&pool, cases[0].id)
            .await?
            .ok_or(anyhow::anyhow!("case"))?;
        assert_eq!(closed.decision.as_deref(), Some("no_action"));
        assert_eq!(closed.decided_by.as_deref(), Some("admin"));
        Ok(())
    }

    #[tokio::test]
    async fn form_reads_the_players_own_side() -> anyhow::Result<()> {
        let pool = pool().await?;
        record_result(&pool, &result(1, "A", "B", 0)).await?;
        record_result(
            &pool,
            &FinishedResult {
                winner: None,
                ..result(2, "B", "A", 0)
            },
        )
        .await?;
        let a = form_history(&pool, "A").await?;
        assert_eq!(
            a.iter()
                .map(|g| (g.score, g.own_elo, g.opponent_elo))
                .collect::<Vec<_>>(),
            vec![(1.0, 1500, 1400), (0.5, 1400, 1500)]
        );
        let b = form_history(&pool, "B").await?;
        assert_eq!(b[0].score, 0.0);

        check_form_for_event(&pool, &Strict, 9, "A").await;
        assert!(open_on_event(&pool, 9).await?.is_empty(), "A never lost");
        check_form_for_event(&pool, &Strict, 9, "B").await;
        let cases = open_on_event(&pool, 9).await?;
        assert_eq!(cases.len(), 1);
        assert_eq!(cases[0].wallets, vec!["B".to_string()]);
        Ok(())
    }

    #[tokio::test]
    async fn linked_players_in_one_event_open_a_case_on_it() -> anyhow::Result<()> {
        let pool = pool().await?;
        linkage::record_funder(&pool, "B", "A").await;
        let players: Vec<String> = ["A", "B", "C"].map(String::from).to_vec();
        check_event_players(&pool, 4, &players).await?;
        check_event_players(&pool, 4, &players).await?;
        let cases = open_on_event(&pool, 4).await?;
        assert_eq!(cases.len(), 1);
        assert_eq!(
            cases[0].note,
            "Two players in this event are linked (one funded the other)."
        );
        Ok(())
    }
}
