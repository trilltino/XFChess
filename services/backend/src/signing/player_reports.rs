//! Player reports. A player who suspects the opponent reports the game they played. The
//! reported player's recent games are then checked in full, free games included, which
//! otherwise only get the quick look. A report decides nothing by itself: a person reads
//! the results, and the reporter is never told what was found.

use sqlx::SqlitePool;

/// Reports one wallet may file in 24 hours, so reports cannot flood the analysis.
pub const MAX_REPORTS_PER_DAY: i64 = 5;
/// How many of the reported player's latest games are checked in full.
pub const RECENT_GAMES_TO_CHECK: i64 = 10;
/// The longest reason kept, in characters.
pub const MAX_REASON_CHARS: usize = 500;

#[derive(Debug)]
pub enum ReportError {
    /// No game with that id is known to have the reporter as a player.
    NotYourGame,
    TooMany,
    AlreadyReported,
    Db(sqlx::Error),
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotYourGame => f.write_str("not a game of the reporter"),
            Self::TooMany => f.write_str("too many reports today"),
            Self::AlreadyReported => f.write_str("already reported"),
            Self::Db(e) => write!(f, "database: {e}"),
        }
    }
}

impl std::error::Error for ReportError {}

impl From<sqlx::Error> for ReportError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

/// A report, as the admin panel lists it.
#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct PlayerReport {
    pub id: i64,
    pub reporter: String,
    pub reported: String,
    pub game_id: String,
    pub reason: String,
    pub created_at: i64,
    /// Reports against this player from different wallets.
    pub reporters_total: i64,
}

/// A game of the reported player to check in full.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct GameToCheck {
    pub id: String,
    pub player_white: String,
    pub player_black: String,
    pub winner: Option<String>,
    pub currency: String,
    pub stake_units: i64,
    pub stake_amount: f64,
}

impl GameToCheck {
    pub fn stake(&self) -> crate::signing::stake::Stake {
        crate::db::repository::stored_stake(&self.currency, self.stake_units, self.stake_amount)
    }
}

/// Records `reporter`'s report on `game_id` and returns the reported wallet: the other
/// player of that game. `on_chain` names the players (White, Black) of a game that is not
/// in the games table yet.
pub async fn file(
    pool: &SqlitePool,
    reporter: &str,
    game_id: &str,
    reason: &str,
    on_chain: Option<(String, String)>,
) -> Result<String, ReportError> {
    let players: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT player_white, player_black FROM games WHERE id = ? AND status = 'completed'",
    )
    .bind(game_id)
    .fetch_optional(pool)
    .await?;
    let players = players.or(on_chain.map(|(white, black)| (Some(white), Some(black))));
    let reported = match players {
        Some((Some(white), Some(black))) if white == reporter && black != reporter => black,
        Some((Some(white), Some(black))) if black == reporter && white != reporter => white,
        _ => return Err(ReportError::NotYourGame),
    };
    let (recent,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM player_reports
         WHERE reporter = ? AND created_at > strftime('%s','now') - 86400",
    )
    .bind(reporter)
    .fetch_one(pool)
    .await?;
    if recent >= MAX_REPORTS_PER_DAY {
        return Err(ReportError::TooMany);
    }
    let reason: String = reason.trim().chars().take(MAX_REASON_CHARS).collect();
    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO player_reports (reporter, reported, game_id, reason)
         VALUES (?, ?, ?, ?)",
    )
    .bind(reporter)
    .bind(&reported)
    .bind(game_id)
    .bind(reason)
    .execute(pool)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(ReportError::AlreadyReported);
    }
    Ok(reported)
}

/// Whether a player reported the opponent of this game.
pub async fn has_report(pool: &SqlitePool, game_id: u64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM player_reports WHERE game_id = ?)")
        .bind(game_id.to_string())
        .fetch_one(pool)
        .await
}

/// The reported player's latest finished games that have not had a full check.
pub async fn games_to_check(
    pool: &SqlitePool,
    reported: &str,
) -> Result<Vec<GameToCheck>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, g.player_white, g.player_black, g.winner, g.currency,
                g.stake_units, g.stake_amount
         FROM games g
         WHERE (g.player_white = ?1 OR g.player_black = ?1)
           AND g.status = 'completed'
           AND g.player_white IS NOT NULL AND g.player_black IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM anticheat_verdicts v
                           WHERE v.game_id = g.id AND v.engine_version != 'screen-v1')
         ORDER BY COALESCE(g.end_time, g.created_at) DESC
         LIMIT ?2",
    )
    .bind(reported)
    .bind(RECENT_GAMES_TO_CHECK)
    .fetch_all(pool)
    .await
}

/// The latest reports, newest first.
pub async fn recent(pool: &SqlitePool, limit: i64) -> Result<Vec<PlayerReport>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.id, r.reporter, r.reported, r.game_id, r.reason, r.created_at,
                (SELECT COUNT(DISTINCT r2.reporter) FROM player_reports r2
                 WHERE r2.reported = r.reported) AS reporters_total
         FROM player_reports r
         ORDER BY r.created_at DESC, r.id DESC
         LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> anyhow::Result<SqlitePool> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        crate::infrastructure::database::migrate_session_db(&pool).await?;
        Ok(pool)
    }

    async fn game(pool: &SqlitePool, id: &str, white: &str, black: &str) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO games (id, player_white, player_black, status, end_time)
             VALUES (?, ?, ?, 'completed', strftime('%s','now'))",
        )
        .bind(id)
        .bind(white)
        .bind(black)
        .execute(pool)
        .await?;
        Ok(())
    }

    #[tokio::test]
    async fn only_a_player_reports_the_other_once() -> anyhow::Result<()> {
        let pool = pool().await?;
        game(&pool, "1", "W", "B").await?;
        assert_eq!(file(&pool, "W", "1", "too fast", None).await?, "B");
        assert!(matches!(
            file(&pool, "W", "1", "again", None).await,
            Err(ReportError::AlreadyReported)
        ));
        assert_eq!(file(&pool, "B", "1", "", None).await?, "W");
        assert!(matches!(
            file(&pool, "X", "1", "not mine", None).await,
            Err(ReportError::NotYourGame)
        ));
        assert!(matches!(
            file(&pool, "W", "2", "no such game", None).await,
            Err(ReportError::NotYourGame)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn an_unpaid_game_is_reported_by_its_on_chain_players() -> anyhow::Result<()> {
        let pool = pool().await?;
        let players = Some(("W".to_string(), "B".to_string()));
        assert!(!has_report(&pool, 9).await?);
        assert!(matches!(
            file(&pool, "X", "9", "", players.clone()).await,
            Err(ReportError::NotYourGame)
        ));
        assert_eq!(file(&pool, "W", "9", "", players).await?, "B");
        assert!(has_report(&pool, 9).await?);
        assert!(!has_report(&pool, 90).await?);
        Ok(())
    }

    #[tokio::test]
    async fn a_wallet_files_at_most_five_reports_a_day() -> anyhow::Result<()> {
        let pool = pool().await?;
        for n in 0..=MAX_REPORTS_PER_DAY {
            game(&pool, &n.to_string(), "W", &format!("B{n}")).await?;
        }
        for n in 0..MAX_REPORTS_PER_DAY {
            file(&pool, "W", &n.to_string(), "", None).await?;
        }
        assert!(matches!(
            file(&pool, "W", &MAX_REPORTS_PER_DAY.to_string(), "", None).await,
            Err(ReportError::TooMany)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn the_reported_players_unchecked_games_are_picked() -> anyhow::Result<()> {
        let pool = pool().await?;
        game(&pool, "1", "W", "B").await?;
        game(&pool, "2", "B", "C").await?;
        game(&pool, "3", "C", "D").await?;
        game(&pool, "4", "B", "D").await?;
        // Game 4 already had a full check; a quick look alone does not count.
        for (id, engine) in [("4", "stockfish"), ("2", "screen-v1")] {
            sqlx::query(
                "INSERT INTO anticheat_verdicts (game_id, engine_version, white_pubkey, black_pubkey,
                 white_verdict, black_verdict, white_score, black_score, white_signals, black_signals)
                 VALUES (?, ?, 'x', 'y', 'Clean', 'Clean', 0, 0, '{}', '{}')",
            )
            .bind(id)
            .bind(engine)
            .execute(&pool)
            .await?;
        }
        let mut ids: Vec<String> = games_to_check(&pool, "B")
            .await?
            .into_iter()
            .map(|g| g.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["1", "2"]);

        file(&pool, "W", "1", "fast", None).await?;
        file(&pool, "C", "2", "", None).await?;
        let reports = recent(&pool, 10).await?;
        assert_eq!(reports.len(), 2);
        assert!(reports
            .iter()
            .all(|r| r.reported == "B" && r.reporters_total == 2));
        Ok(())
    }
}
