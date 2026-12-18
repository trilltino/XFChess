use crate::error::{AcError, AcResult};
#[cfg(test)]
use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};

use crate::types::{SideAnalysis, Verdict};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerStats {
    pub pubkey: String,
    pub games_analysed: u32,
    pub lifetime_cpl: f64,
    pub last_30_cpls: Vec<f64>,
    pub last_30_t1s: Vec<f64>,
    pub flags_received: u32,
    pub reviews_received: u32,
    /// The detector's running score for the account; see `Detector::running_score`.
    pub running_score: f64,
}

pub async fn load_stats(pool: &SqlitePool, pubkey: &str) -> AcResult<PlayerStats> {
    load_stats_on(&mut *pool.acquire().await?, pubkey).await
}

pub(crate) async fn load_stats_on(
    connection: &mut SqliteConnection,
    pubkey: &str,
) -> AcResult<PlayerStats> {
    let row: Option<(i64, f64, String, String, i64, i64, f64)> = sqlx::query_as(
        "SELECT games_analysed, lifetime_cpl, last_30_cpls, last_30_t1s,
                flags_received, reviews_received, running_score
         FROM player_anticheat_stats WHERE pubkey = ?",
    )
    .bind(pubkey)
    .fetch_optional(connection)
    .await?;

    let count = |value| {
        u32::try_from(value)
            .map_err(|_| AcError::InvalidInput("invalid stored analysis count".into()))
    };
    Ok(match row {
        Some((games, cpl, cpls_json, t1s_json, flags, reviews, running_score)) => PlayerStats {
            pubkey: pubkey.to_string(),
            games_analysed: count(games)?,
            lifetime_cpl: cpl,
            last_30_cpls: serde_json::from_str(&cpls_json)?,
            last_30_t1s: serde_json::from_str(&t1s_json)?,
            flags_received: count(flags)?,
            reviews_received: count(reviews)?,
            running_score,
        },
        None => PlayerStats {
            pubkey: pubkey.to_string(),
            games_analysed: 0,
            lifetime_cpl: 0.0,
            last_30_cpls: vec![],
            last_30_t1s: vec![],
            flags_received: 0,
            reviews_received: 0,
            running_score: 0.0,
        },
    })
}

/// Adds a game to the player's statistics, keeping the running score as it is.
pub async fn update_stats(pool: &SqlitePool, side: &SideAnalysis) -> AcResult<()> {
    let mut transaction = pool.begin().await?;
    update_stats_on(&mut transaction, side, None).await?;
    transaction.commit().await?;
    Ok(())
}

pub(crate) async fn update_stats_on(
    connection: &mut SqliteConnection,
    side: &SideAnalysis,
    running_score: Option<f64>,
) -> AcResult<()> {
    let pubkey = &side.pubkey;
    let mut stats = load_stats_on(connection, pubkey).await?;
    if let Some(score) = running_score {
        stats.running_score = score;
    }

    let game_cpl = side.avg_cpl;
    let game_t1 = side.t1_rate;

    stats.games_analysed = stats
        .games_analysed
        .checked_add(1)
        .ok_or_else(|| AcError::InvalidInput("analysis counter exhausted".into()))?;
    stats.lifetime_cpl = (stats.lifetime_cpl * (stats.games_analysed - 1) as f64 + game_cpl)
        / stats.games_analysed as f64;

    stats.last_30_cpls.insert(0, game_cpl);
    stats.last_30_cpls.truncate(30);
    stats.last_30_t1s.insert(0, game_t1);
    stats.last_30_t1s.truncate(30);

    match side.verdict {
        Verdict::Flag => {
            stats.flags_received = stats
                .flags_received
                .checked_add(1)
                .ok_or_else(|| AcError::InvalidInput("flag counter exhausted".into()))?
        }
        Verdict::Review => {
            stats.reviews_received = stats
                .reviews_received
                .checked_add(1)
                .ok_or_else(|| AcError::InvalidInput("review counter exhausted".into()))?
        }
        Verdict::Clean => {}
    }

    let cpls_json = serde_json::to_string(&stats.last_30_cpls)?;
    let t1s_json = serde_json::to_string(&stats.last_30_t1s)?;

    sqlx::query(
        r#"INSERT INTO player_anticheat_stats
               (pubkey, games_analysed, lifetime_cpl, last_30_cpls, last_30_t1s,
                flags_received, reviews_received, running_score, last_updated)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, strftime('%s','now'))
           ON CONFLICT(pubkey) DO UPDATE SET
               games_analysed   = excluded.games_analysed,
               lifetime_cpl     = excluded.lifetime_cpl,
               last_30_cpls     = excluded.last_30_cpls,
               last_30_t1s      = excluded.last_30_t1s,
               flags_received   = excluded.flags_received,
               reviews_received = excluded.reviews_received,
               running_score    = excluded.running_score,
               last_updated     = excluded.last_updated"#,
    )
    .bind(&stats.pubkey)
    .bind(stats.games_analysed as i64)
    .bind(stats.lifetime_cpl)
    .bind(&cpls_json)
    .bind(&t1s_json)
    .bind(stats.flags_received as i64)
    .bind(stats.reviews_received as i64)
    .bind(stats.running_score)
    .execute(connection)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn memory_pool() -> anyhow::Result<SqlitePool> {
        Ok({
            let pool = SqlitePool::connect("sqlite::memory:")
                .await
                .context("required operation value")?;
            sqlx::query(
                r#"CREATE TABLE player_anticheat_stats (
                pubkey          TEXT    PRIMARY KEY,
                games_analysed  INTEGER NOT NULL DEFAULT 0,
                lifetime_cpl    REAL    NOT NULL DEFAULT 0.0,
                last_30_cpls    TEXT    NOT NULL DEFAULT '[]',
                last_30_t1s     TEXT    NOT NULL DEFAULT '[]',
                flags_received  INTEGER NOT NULL DEFAULT 0,
                reviews_received INTEGER NOT NULL DEFAULT 0,
                last_updated    INTEGER NOT NULL DEFAULT (strftime('%s','now')),
                running_score   REAL    NOT NULL DEFAULT 0.0
            )"#,
            )
            .execute(&pool)
            .await
            .context("required operation value")?;
            pool
        })
    }

    fn side(avg_cpl: f64) -> SideAnalysis {
        SideAnalysis {
            pubkey: "player1".into(),
            elo: 1500,
            score: 0.0,
            verdict: Verdict::Clean,
            avg_cpl,
            t1_rate: 0.0,
            signals: serde_json::Value::Null,
            summary: Vec::new(),
            ply_notes: Vec::new(),
            ply_evals: Vec::new(),
        }
    }

    #[tokio::test]
    async fn no_history_reads_back_as_zeroed_stats() -> anyhow::Result<()> {
        let pool = memory_pool().await?;
        let stats = load_stats(&pool, "nobody").await?;
        assert_eq!(stats.games_analysed, 0);
        assert!(stats.last_30_cpls.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn update_then_load_round_trips() -> anyhow::Result<()> {
        let pool = memory_pool().await?;
        update_stats(&pool, &side(50.0)).await?;

        let stats = load_stats(&pool, "player1").await?;
        assert_eq!(stats.games_analysed, 1);
        assert_eq!(stats.last_30_cpls, vec![50.0]);
        assert_eq!(stats.lifetime_cpl, 50.0);
        Ok(())
    }

    #[tokio::test]
    async fn flags_and_reviews_counted_from_verdict() -> anyhow::Result<()> {
        let pool = memory_pool().await?;
        let mut flagged = side(10.0);
        flagged.verdict = Verdict::Flag;
        update_stats(&pool, &flagged).await?;

        let stats = load_stats(&pool, "player1").await?;
        assert_eq!(stats.flags_received, 1);
        assert_eq!(stats.reviews_received, 0);
        Ok(())
    }
}
