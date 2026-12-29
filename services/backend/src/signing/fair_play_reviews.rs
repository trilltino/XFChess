//! Reviews as players see them, what they say about them, and the written record.
//!
//! A player sees each of their games and events that is under review or was decided, in
//! plain words and never with the method or an accusation. While it is under review they
//! may explain (up to three statements); after a decision they may appeal once, within 14
//! days. A person reads every statement and decides every appeal. Every decision a player
//! is told is kept as a message with its time, so the record shows what was decided, when
//! and why.

use std::collections::BTreeMap;

use serde::Serialize;
use sqlx::SqlitePool;

use crate::signing::storage::tournament::TournamentRecord;

/// Statements a player may send about one subject.
pub const MAX_STATEMENTS: usize = 3;
/// Longest statement or appeal, in characters.
pub const MAX_TEXT: usize = 2_000;
/// How long after a decision it may be appealed.
pub const APPEAL_WINDOW_SECS: i64 = 14 * 86_400;
/// Decided reviews stay listed for the player this long.
const SHOWN_FOR_SECS: i64 = 60 * 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subject {
    Game(u64),
    Event(u64),
}

impl Subject {
    pub fn parse(s: &str) -> Option<Self> {
        let (kind, id) = s.split_once(':')?;
        let id = id.parse().ok()?;
        match kind {
            "game" => Some(Self::Game(id)),
            "event" => Some(Self::Event(id)),
            _ => None,
        }
    }
}

impl std::fmt::Display for Subject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Game(id) => write!(f, "game:{id}"),
            Self::Event(id) => write!(f, "event:{id}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    UnderReview,
    Decided,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Message {
    pub id: i64,
    pub subject: String,
    pub wallet: String,
    pub author: String,
    pub kind: String,
    pub body: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Appeal {
    pub id: i64,
    pub subject: String,
    pub wallet: String,
    pub body: String,
    pub status: String,
    pub decision_note: Option<String>,
    pub decided_at: Option<i64>,
    pub created_at: i64,
}

/// One of a player's games or events, as the player sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    pub subject: String,
    pub title: String,
    pub status: ReviewStatus,
    pub since: i64,
    /// The latest decision, in the words the player was given.
    pub outcome: Option<String>,
    pub can_explain: bool,
    pub can_appeal: bool,
    pub appeal: Option<Appeal>,
    pub messages: Vec<Message>,
}

#[derive(Debug)]
pub enum ReviewError {
    /// Not one of this player's reviews, or not in the state the action needs.
    NotAllowed(&'static str),
    BadText,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ReviewError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

impl std::fmt::Display for ReviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAllowed(why) => f.write_str(why),
            Self::BadText => write!(f, "write between 1 and {MAX_TEXT} characters"),
            Self::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for ReviewError {}

async fn insert_message(
    pool: &SqlitePool,
    subject: Subject,
    wallet: &str,
    author: &str,
    kind: &str,
    body: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO fair_play_messages (subject, wallet, author, kind, body) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(subject.to_string())
    .bind(wallet)
    .bind(author)
    .bind(kind)
    .bind(body)
    .execute(pool)
    .await?;
    Ok(())
}

/// Records a decision as the player is told it. Logged, not returned: the money has
/// already moved when this is called, and the record must not undo that.
pub async fn record_decision(pool: &SqlitePool, subject: Subject, wallet: &str, body: &str) {
    if let Err(e) = insert_message(pool, subject, wallet, "admin", "decision", body).await {
        tracing::error!("[fair-play] decision for {subject} not recorded for {wallet}: {e}");
    }
}

/// A message from the admin to a player about a subject.
pub async fn send_message(
    pool: &SqlitePool,
    subject: Subject,
    wallet: &str,
    body: &str,
) -> Result<(), ReviewError> {
    let body = clean(body)?;
    Ok(insert_message(pool, subject, wallet, "admin", "message", &body).await?)
}

/// What a held wager's decision means to its players.
pub fn wager_outcome(decision: &str) -> &'static str {
    match decision {
        "white" => "The review is finished: the wager was awarded to white.",
        "black" => "The review is finished: the wager was awarded to black.",
        "draw" => "The review is finished: the game was settled as a draw.",
        "stale" => "The review was not finished in time, so the result stands as played.",
        _ => "The review is finished: the result stands as played.",
    }
}

pub const REMOVED_FROM_PRIZES: &str =
    "The review is finished: you were removed from this event's prizes for fair play reasons.";

fn clean(text: &str) -> Result<String, ReviewError> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_TEXT {
        return Err(ReviewError::BadText);
    }
    Ok(text.to_string())
}

async fn messages_for(pool: &SqlitePool, wallet: &str) -> Result<Vec<Message>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, subject, wallet, author, kind, body, created_at FROM fair_play_messages
         WHERE wallet = ? ORDER BY created_at, id",
    )
    .bind(wallet)
    .fetch_all(pool)
    .await
}

async fn appeals_of(pool: &SqlitePool, wallet: &str) -> Result<Vec<Appeal>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, subject, wallet, body, status, decision_note, decided_at, created_at
         FROM fair_play_appeals WHERE wallet = ?",
    )
    .bind(wallet)
    .fetch_all(pool)
    .await
}

/// The player's reviews, newest first: games and events under review now, and those
/// decided in the last 60 days. `events` is every event the server knows.
pub async fn reviews_for(
    pool: &SqlitePool,
    events: &[TournamentRecord],
    wallet: &str,
    now: i64,
) -> Result<Vec<Review>, sqlx::Error> {
    // subject -> (title, under review since)
    let mut open: BTreeMap<Subject, (String, i64)> = BTreeMap::new();
    let mut titles: BTreeMap<Subject, String> = BTreeMap::new();

    let holds: Vec<(String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT game_id, held_at, decided_at FROM wager_holds WHERE white = ?1 OR black = ?1",
    )
    .bind(wallet)
    .fetch_all(pool)
    .await?;
    for (game, held_at, decided_at) in holds {
        let Ok(id) = game.parse() else { continue };
        let subject = Subject::Game(id);
        titles.insert(subject, format!("Game {id}"));
        if decided_at.is_none() {
            open.insert(subject, (format!("Game {id}"), held_at));
        }
    }

    let cases: Vec<(Option<String>, Option<i64>, i64)> = sqlx::query_as(
        "SELECT game_id, tournament_id, opened_at FROM fair_play_cases
         WHERE status = 'open' AND EXISTS (SELECT 1 FROM json_each(wallets) WHERE value = ?)",
    )
    .bind(wallet)
    .fetch_all(pool)
    .await?;
    for (game, event, opened_at) in cases {
        let subject = match (game.and_then(|g| g.parse().ok()), event) {
            (Some(g), _) => Subject::Game(g),
            (None, Some(e)) => match u64::try_from(e) {
                Ok(e) => Subject::Event(e),
                Err(_) => continue,
            },
            (None, None) => continue,
        };
        let title = match subject {
            Subject::Game(g) => format!("Game {g}"),
            Subject::Event(e) => event_title(events, e),
        };
        titles.insert(subject, title.clone());
        open.entry(subject)
            .and_modify(|(_, since)| *since = (*since).min(opened_at))
            .or_insert((title, opened_at));
    }

    for t in events {
        if !t.players.iter().any(|p| p == wallet)
            && !t.fair_play_removed.iter().any(|p| p == wallet)
        {
            continue;
        }
        let subject = Subject::Event(t.tournament_id);
        titles.insert(subject, format!("Event: {}", t.name));
        // A removed player's part is decided, even while the event is still held for
        // the others, so they can appeal at once.
        let removed = t.fair_play_removed.iter().any(|p| p == wallet);
        if !removed && crate::signing::fair_play::results_under_review(t) {
            let since = t.prize_hold_since.or(t.completed_at).unwrap_or(now);
            open.entry(subject)
                .or_insert((format!("Event: {}", t.name), since));
        }
    }

    let messages = messages_for(pool, wallet).await?;
    let appeals = appeals_of(pool, wallet).await?;
    let mut subjects: Vec<Subject> = open.keys().copied().collect();
    for m in &messages {
        if let Some(s) = Subject::parse(&m.subject) {
            if !subjects.contains(&s) {
                subjects.push(s);
            }
        }
    }

    let mut out = Vec::new();
    for subject in subjects {
        let key = subject.to_string();
        let own: Vec<Message> = messages
            .iter()
            .filter(|m| m.subject == key)
            .cloned()
            .collect();
        let decision = own.iter().rev().find(|m| m.kind == "decision");
        let appeal = appeals.iter().find(|a| a.subject == key).cloned();
        let statements = own.iter().filter(|m| m.kind == "statement").count();
        let (status, since) = if let Some((_, since)) = open.get(&subject) {
            (ReviewStatus::UnderReview, *since)
        } else if let Some(d) = decision {
            (ReviewStatus::Decided, d.created_at)
        } else {
            // Only messages, no hold and no decision: nothing to show.
            continue;
        };
        if status == ReviewStatus::Decided && now - since > SHOWN_FOR_SECS {
            continue;
        }
        let title = titles
            .get(&subject)
            .cloned()
            .unwrap_or_else(|| match subject {
                Subject::Game(g) => format!("Game {g}"),
                Subject::Event(e) => event_title(events, e),
            });
        out.push(Review {
            subject: key,
            title,
            status,
            since,
            outcome: decision.map(|d| d.body.clone()),
            can_explain: status == ReviewStatus::UnderReview && statements < MAX_STATEMENTS,
            can_appeal: status == ReviewStatus::Decided
                && appeal.is_none()
                && now - since <= APPEAL_WINDOW_SECS,
            appeal,
            messages: own,
        });
    }
    out.sort_by(|a, b| {
        b.since
            .cmp(&a.since)
            .then_with(|| a.subject.cmp(&b.subject))
    });
    Ok(out)
}

fn event_title(events: &[TournamentRecord], id: u64) -> String {
    events
        .iter()
        .find(|t| t.tournament_id == id)
        .map_or_else(|| format!("Event {id}"), |t| format!("Event: {}", t.name))
}

/// A player explains a game or event that is under review.
pub async fn add_statement(
    pool: &SqlitePool,
    events: &[TournamentRecord],
    wallet: &str,
    subject: Subject,
    text: &str,
    now: i64,
) -> Result<(), ReviewError> {
    let text = clean(text)?;
    let reviews = reviews_for(pool, events, wallet, now).await?;
    let review = reviews
        .iter()
        .find(|r| r.subject == subject.to_string())
        .ok_or(ReviewError::NotAllowed(
            "nothing of yours is under review there",
        ))?;
    if !review.can_explain {
        return Err(ReviewError::NotAllowed(
            "you cannot add more to this review",
        ));
    }
    Ok(insert_message(pool, subject, wallet, "player", "statement", &text).await?)
}

/// A player appeals a decision. Returns the appeal's id.
pub async fn add_appeal(
    pool: &SqlitePool,
    events: &[TournamentRecord],
    wallet: &str,
    subject: Subject,
    text: &str,
    now: i64,
) -> Result<i64, ReviewError> {
    let text = clean(text)?;
    let reviews = reviews_for(pool, events, wallet, now).await?;
    let review = reviews
        .iter()
        .find(|r| r.subject == subject.to_string())
        .ok_or(ReviewError::NotAllowed(
            "there is no decision of yours to appeal there",
        ))?;
    if !review.can_appeal {
        return Err(ReviewError::NotAllowed(
            "this decision can no longer be appealed",
        ));
    }
    let done = sqlx::query(
        "INSERT OR IGNORE INTO fair_play_appeals (subject, wallet, body) VALUES (?, ?, ?)",
    )
    .bind(subject.to_string())
    .bind(wallet)
    .bind(&text)
    .execute(pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(ReviewError::NotAllowed(
            "you already appealed this decision",
        ));
    }
    Ok(done.last_insert_rowid())
}

/// Appeals, oldest first; `open_only` leaves out decided ones.
pub async fn appeals(pool: &SqlitePool, open_only: bool) -> Result<Vec<Appeal>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, subject, wallet, body, status, decision_note, decided_at, created_at
         FROM fair_play_appeals WHERE (?1 = 0 OR status = 'open') ORDER BY created_at, id
         LIMIT 200",
    )
    .bind(i64::from(open_only))
    .fetch_all(pool)
    .await
}

/// A person decides an appeal: the decision stands, or it is changed (the admin then
/// makes the change: a refund, a rating correction, a lifted removal). The player is told.
pub async fn decide_appeal(
    pool: &SqlitePool,
    id: i64,
    changed: bool,
    note: &str,
) -> Result<bool, sqlx::Error> {
    let status = if changed {
        "decision_changed"
    } else {
        "decision_stands"
    };
    let appeal: Option<Appeal> = sqlx::query_as(
        "UPDATE fair_play_appeals SET status = ?, decision_note = ?, decided_at = strftime('%s','now')
         WHERE id = ? AND status = 'open'
         RETURNING id, subject, wallet, body, status, decision_note, decided_at, created_at",
    )
    .bind(status)
    .bind(note)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(appeal) = appeal else {
        return Ok(false);
    };
    let told = if changed {
        "Your appeal was accepted: the decision was changed."
    } else {
        "Your appeal was read: the decision stands."
    };
    if let Some(subject) = Subject::parse(&appeal.subject) {
        record_decision(pool, subject, &appeal.wallet, told).await;
    }
    Ok(true)
}

/// A row of `fair_play_results`: white, black, winner, plies, wager, event, white Elo,
/// black Elo, ended at.
type ResultRow = (
    String,
    String,
    Option<String>,
    i64,
    i64,
    Option<i64>,
    i64,
    i64,
    i64,
);

/// Everything about a subject for the admin's case screen.
pub async fn case_file(
    pool: &SqlitePool,
    events: &[TournamentRecord],
    subject: Subject,
) -> Result<serde_json::Value, sqlx::Error> {
    use serde_json::json;
    let key = subject.to_string();
    let messages: Vec<Message> = sqlx::query_as(
        "SELECT id, subject, wallet, author, kind, body, created_at FROM fair_play_messages
         WHERE subject = ? ORDER BY created_at, id",
    )
    .bind(&key)
    .fetch_all(pool)
    .await?;
    let appeals: Vec<Appeal> = sqlx::query_as(
        "SELECT id, subject, wallet, body, status, decision_note, decided_at, created_at
         FROM fair_play_appeals WHERE subject = ? ORDER BY created_at",
    )
    .bind(&key)
    .fetch_all(pool)
    .await?;

    match subject {
        Subject::Game(id) => {
            let game = id.to_string();
            type MoveRow = (
                i64,
                String,
                Option<String>,
                Option<String>,
                String,
                i64,
                Option<i64>,
                Option<i64>,
            );
            let moves: Vec<MoveRow> = sqlx::query_as(
                "SELECT m.move_number, m.move_uci, m.move_san, m.fen_after, m.player, m.timestamp,
                        t.think_ms, t.blurred
                 FROM moves m LEFT JOIN move_telemetry t
                   ON t.game_id = m.game_id AND t.move_number = m.move_number
                 WHERE m.game_id = ? ORDER BY m.move_number",
            )
            .bind(&game)
            .fetch_all(pool)
            .await?;
            let moves: Vec<serde_json::Value> = moves
                .into_iter()
                .map(|(n, uci, san, fen, player, at, think, blurred)| {
                    json!({ "ply": n, "uci": uci, "san": san, "fen_after": fen, "player": player,
                            "at": at, "think_ms": think, "left_window": blurred.map(|b| b != 0) })
                })
                .collect();
            type VerdictRow = (
                String,
                String,
                String,
                String,
                String,
                f64,
                f64,
                String,
                String,
                i64,
            );
            let verdicts: Vec<VerdictRow> = sqlx::query_as(
                "SELECT engine_version, white_pubkey, black_pubkey, white_verdict, black_verdict,
                        white_score, black_score, white_signals, black_signals, analysed_at
                 FROM anticheat_verdicts WHERE game_id = ? ORDER BY analysed_at",
            )
            .bind(&game)
            .fetch_all(pool)
            .await?;
            let verdicts: Vec<serde_json::Value> = verdicts
                .into_iter()
                .map(|(engine, w, b, wv, bv, ws, bs, wsig, bsig, at)| {
                    let parse = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap_or(json!({}));
                    json!({ "engine": engine, "analysed_at": at,
                            "white": { "wallet": w, "verdict": wv, "score": ws, "signals": parse(&wsig) },
                            "black": { "wallet": b, "verdict": bv, "score": bs, "signals": parse(&bsig) } })
                })
                .collect();
            let analysis: Option<(String,)> = sqlx::query_as(
                "SELECT evals FROM anticheat_analyses WHERE game_id = ? ORDER BY analysed_at DESC LIMIT 1",
            )
            .bind(&game)
            .fetch_optional(pool)
            .await?;
            let evals = analysis
                .and_then(|(e,)| serde_json::from_str::<serde_json::Value>(&e).ok())
                .unwrap_or(serde_json::Value::Null);
            let result: Option<ResultRow> = sqlx::query_as(
                "SELECT white, black, winner, plies, stake_units, tournament_id, white_elo,
                            black_elo, ended_at
                     FROM fair_play_results WHERE game_id = ?",
            )
            .bind(&game)
            .fetch_optional(pool)
            .await?;
            let hold = crate::signing::wager_hold::get(pool, id).await?;
            let cases: Vec<crate::signing::fair_play_cases::Case> =
                crate::signing::fair_play_cases::list(pool, false, 500)
                    .await?
                    .into_iter()
                    .filter(|c| c.game_id.as_deref() == Some(game.as_str()))
                    .collect();
            let (white, black) = match (&result, &hold) {
                (Some(r), _) => (Some(r.0.clone()), Some(r.1.clone())),
                (None, Some(h)) => (Some(h.white.clone()), Some(h.black.clone())),
                _ => (None, None),
            };
            let mut players = Vec::new();
            for wallet in [&white, &black].into_iter().flatten() {
                players.push(json!({
                    "wallet": wallet,
                    "earlier_games": earlier_games(pool, wallet, id).await?,
                }));
            }
            let links = match (&white, &black) {
                (Some(w), Some(b)) => crate::signing::linkage::links(pool, w, b).await?,
                _ => Vec::new(),
            };
            Ok(json!({
                "subject": key,
                "game_id": game,
                "result": result.map(|(w, b, winner, plies, wager, tournament, we, be, ended)| json!({
                    "white": w, "black": b, "winner": winner, "plies": plies, "stake_units": wager,
                    "tournament_id": tournament, "white_elo": we, "black_elo": be, "ended_at": ended })),
                "moves": moves,
                "verdicts": verdicts,
                "evals": evals,
                "hold": hold,
                "cases": cases,
                "links": links,
                "players": players,
                "messages": messages,
                "appeals": appeals,
            }))
        }
        Subject::Event(id) => {
            let event = events.iter().find(|t| t.tournament_id == id);
            let game_ids = event
                .map(|t| t.state.game_ids(t.tournament_id))
                .unwrap_or_default();
            let checks = crate::signing::fair_play::game_checks(pool, &game_ids).await?;
            let cases: Vec<crate::signing::fair_play_cases::Case> =
                crate::signing::fair_play_cases::list(pool, false, 500)
                    .await?
                    .into_iter()
                    .filter(|c| c.tournament_id.and_then(|t| u64::try_from(t).ok()) == Some(id))
                    .collect();
            Ok(json!({
                "subject": key,
                "tournament_id": id,
                "name": event.map(|t| t.name.clone()),
                "players": event.map(|t| t.players.clone()).unwrap_or_default(),
                "removed": event.map(|t| t.fair_play_removed.clone()).unwrap_or_default(),
                "games": checks.into_iter().map(|(g, c)| json!({ "game_id": g.to_string(), "check": c })).collect::<Vec<_>>(),
                "cases": cases,
                "messages": messages,
                "appeals": appeals,
            }))
        }
    }
}

/// The wallet's latest other games with their analysis result on its side.
async fn earlier_games(
    pool: &SqlitePool,
    wallet: &str,
    except: u64,
) -> Result<Vec<serde_json::Value>, sqlx::Error> {
    type Row = (
        String,
        String,
        String,
        Option<String>,
        i64,
        i64,
        Option<i64>,
        i64,
        Option<String>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.game_id, r.white, r.black, r.winner, r.plies, r.stake_units, r.tournament_id,
                r.ended_at,
                (SELECT CASE WHEN v.white_pubkey = ?1 THEN v.white_verdict ELSE v.black_verdict END
                   FROM anticheat_verdicts v
                  WHERE v.game_id = r.game_id AND v.engine_version != 'screen-v1'
                  ORDER BY v.analysed_at DESC LIMIT 1)
         FROM fair_play_results r
         WHERE (r.white = ?1 OR r.black = ?1) AND r.game_id != ?2
         ORDER BY r.ended_at DESC LIMIT 20",
    )
    .bind(wallet)
    .bind(except.to_string())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(game, white, black, winner, plies, wager, tournament, ended, verdict)| {
                let opponent = if white == wallet { black } else { white };
                let result = match winner.as_deref() {
                    None => "draw",
                    Some(w) if w == wallet => "win",
                    Some(_) => "loss",
                };
                serde_json::json!({ "game_id": game, "opponent": opponent, "result": result,
                "plies": plies, "stake_units": wager, "tournament_id": tournament,
                "ended_at": ended, "verdict": verdict })
            },
        )
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signing::wager_hold::{record_hold, NewHold};

    async fn pool() -> anyhow::Result<SqlitePool> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        crate::infrastructure::database::migrate_session_db(&pool).await?;
        Ok(pool)
    }

    async fn hold(pool: &SqlitePool, game: u64) -> anyhow::Result<()> {
        record_hold(
            pool,
            NewHold {
                game_id: game,
                white: "W",
                black: "B",
                winner: Some("W"),
                stake: crate::signing::stake::Stake::usdc(1),
                reason: "flagged",
                sig: "s",
            },
        )
        .await?;
        Ok(())
    }

    #[test]
    fn subjects_read_and_write_the_same() {
        assert_eq!(Subject::parse("game:12"), Some(Subject::Game(12)));
        assert_eq!(Subject::parse("event:3"), Some(Subject::Event(3)));
        assert_eq!(Subject::Game(12).to_string(), "game:12");
        assert_eq!(Subject::parse("game:x"), None);
        assert_eq!(Subject::parse("table:1"), None);
    }

    #[tokio::test]
    async fn a_held_wager_can_be_explained_then_appealed_once() -> anyhow::Result<()> {
        let pool = pool().await?;
        hold(&pool, 5).await?;
        let now = 10_000_000;
        let r = reviews_for(&pool, &[], "B", now).await?;
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].subject, "game:5");
        assert_eq!(r[0].status, ReviewStatus::UnderReview);
        assert!(r[0].can_explain && !r[0].can_appeal);
        assert!(
            reviews_for(&pool, &[], "X", now).await?.is_empty(),
            "not a player"
        );

        let game = Subject::Game(5);
        assert!(matches!(
            add_statement(&pool, &[], "X", game, "hi", now).await,
            Err(ReviewError::NotAllowed(_))
        ));
        assert!(matches!(
            add_statement(&pool, &[], "B", game, "   ", now).await,
            Err(ReviewError::BadText)
        ));
        for _ in 0..MAX_STATEMENTS {
            add_statement(&pool, &[], "B", game, "I was playing at a club", now).await?;
        }
        assert!(add_statement(&pool, &[], "B", game, "more", now)
            .await
            .is_err());
        assert!(
            add_appeal(&pool, &[], "B", game, "no", now).await.is_err(),
            "not decided"
        );

        crate::signing::wager_hold::record_decision(&pool, 5, "white", "", "sig").await?;
        record_decision(&pool, game, "B", wager_outcome("white")).await;
        let r = reviews_for(&pool, &[], "B", now).await?;
        assert_eq!(r[0].status, ReviewStatus::Decided);
        assert_eq!(r[0].outcome.as_deref(), Some(wager_outcome("white")));
        assert!(r[0].can_appeal && !r[0].can_explain);
        assert_eq!(r[0].messages.len(), MAX_STATEMENTS + 1);

        let id = add_appeal(&pool, &[], "B", game, "Please look again", now).await?;
        assert!(add_appeal(&pool, &[], "B", game, "again", now)
            .await
            .is_err());
        assert_eq!(appeals(&pool, true).await?.len(), 1);
        assert!(decide_appeal(&pool, id, false, "the moves match an engine").await?);
        assert!(!decide_appeal(&pool, id, true, "").await?, "decided once");
        let r = reviews_for(&pool, &[], "B", now).await?;
        assert_eq!(
            r[0].outcome.as_deref(),
            Some("Your appeal was read: the decision stands.")
        );
        assert_eq!(
            r[0].appeal.as_ref().map(|a| a.status.as_str()),
            Some("decision_stands")
        );
        assert!(appeals(&pool, true).await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn an_appeal_window_closes_and_old_decisions_drop_off() -> anyhow::Result<()> {
        let pool = pool().await?;
        record_decision(&pool, Subject::Event(4), "P", REMOVED_FROM_PRIZES).await;
        let at = reviews_for(&pool, &[], "P", 0).await?;
        let decided = at[0].since;
        let r = reviews_for(&pool, &[], "P", decided + APPEAL_WINDOW_SECS + 1).await?;
        assert_eq!(r.len(), 1);
        assert!(!r[0].can_appeal, "window over");
        assert_eq!(r[0].title, "Event 4");
        assert!(reviews_for(&pool, &[], "P", decided + SHOWN_FOR_SECS + 1)
            .await?
            .is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn an_open_case_and_a_held_event_are_shown_as_under_review() -> anyhow::Result<()> {
        let pool = pool().await?;
        let wallets = ["P".to_string(), "Q".to_string()];
        crate::signing::fair_play_cases::open(
            &pool,
            crate::signing::fair_play_cases::NewCase {
                kind: "linked_players",
                game_id: Some(8),
                tournament_id: None,
                wallets: &wallets,
                note: "",
                dedupe_key: "t".into(),
            },
        )
        .await?;
        let mut t = TournamentRecord::new(2, "Friday blitz", 0);
        t.players = vec!["P".into()];
        t.status = crate::signing::storage::tournament::TournamentStatus::Completed;
        t.prize_hold_since = Some(50);
        let r = reviews_for(&pool, std::slice::from_ref(&t), "P", 100).await?;
        let subjects: Vec<(&str, &str)> = r
            .iter()
            .map(|r| (r.subject.as_str(), r.title.as_str()))
            .collect();
        assert_eq!(subjects.len(), 2);
        assert!(subjects.contains(&("game:8", "Game 8")));
        assert!(subjects.contains(&("event:2", "Event: Friday blitz")));
        assert!(r.iter().all(|r| r.status == ReviewStatus::UnderReview));
        add_statement(
            &pool,
            std::slice::from_ref(&t),
            "P",
            Subject::Event(2),
            "I played fair",
            100,
        )
        .await?;
        let file = case_file(&pool, std::slice::from_ref(&t), Subject::Event(2)).await?;
        assert_eq!(file["messages"][0]["body"], "I played fair");
        assert_eq!(file["name"], "Friday blitz");
        Ok(())
    }

    #[tokio::test]
    async fn a_removed_player_can_appeal_while_the_event_is_still_held() -> anyhow::Result<()> {
        let pool = pool().await?;
        let mut t = TournamentRecord::new(3, "Sunday rapid", 0);
        t.players = vec!["P".into(), "Q".into()];
        t.status = crate::signing::storage::tournament::TournamentStatus::Completed;
        t.prize_hold_since = Some(50);
        t.fair_play_removed = vec!["P".into()];
        record_decision(&pool, Subject::Event(3), "P", REMOVED_FROM_PRIZES).await;
        let events = std::slice::from_ref(&t);
        let p = reviews_for(&pool, events, "P", 100).await?;
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].status, ReviewStatus::Decided);
        assert!(p[0].can_appeal);
        assert_eq!(p[0].outcome.as_deref(), Some(REMOVED_FROM_PRIZES));
        let q = reviews_for(&pool, events, "Q", 100).await?;
        assert_eq!(
            q[0].status,
            ReviewStatus::UnderReview,
            "still held for the others"
        );
        add_appeal(
            &pool,
            events,
            "P",
            Subject::Event(3),
            "I did not cheat",
            100,
        )
        .await?;
        Ok(())
    }
}
