use crate::signing::stake::{column, Stake};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::HashMap;

pub struct CompletedGame<'a> {
    pub game_id: &'a str,
    pub player_white: Option<&'a str>,
    pub player_black: Option<&'a str>,
    pub white_username: Option<&'a str>,
    pub black_username: Option<&'a str>,
    pub winner: Option<&'a str>,
    pub final_fen: Option<&'a str>,
    pub finalize_sig: &'a str,
    pub stake: Stake,
    /// What the game paid us, in the stake's currency.
    pub platform_fee: u64,
}

const PGN_ZSTD_PREFIX: &str = "zstd:";

pub fn filter_visible_moves(
    moves: Vec<MoveRecord>,
    now_ts: i64,
    delay_secs: i64,
) -> Vec<MoveRecord> {
    if delay_secs <= 0 {
        return moves;
    }
    let horizon = now_ts - delay_secs;
    moves
        .into_iter()
        .filter(|m| m.timestamp <= horizon)
        .collect()
}

fn compress_pgn(pgn: &str) -> String {
    match zstd::encode_all(pgn.as_bytes(), 3) {
        Ok(compressed) => format!(
            "{}{}",
            PGN_ZSTD_PREFIX,
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &compressed)
        ),
        Err(_) => pgn.to_owned(),
    }
}

fn decompress_pgn(raw: &str) -> String {
    if let Some(encoded) = raw.strip_prefix(PGN_ZSTD_PREFIX) {
        if let Ok(bytes) =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded)
        {
            if let Ok(decompressed) = zstd::decode_all(bytes.as_slice()) {
                if let Ok(s) = String::from_utf8(decompressed) {
                    return s;
                }
            }
        }
    }
    raw.to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct GameRecord {
    pub id: String,
    pub player_white: Option<String>,
    pub player_black: Option<String>,
    pub white_username: Option<String>,
    pub black_username: Option<String>,
    pub stake_amount: f64,
    pub fee_lamports: i64,
    pub start_time: i64,
    pub end_time: Option<i64>,
    pub winner: Option<String>,
    pub final_fen: Option<String>,
    pub finalize_sig: Option<String>,
    pub status: String,
    pub archived_at: Option<i64>,
    pub pgn_text: Option<String>,
    pub created_at: i64,
    /// "USDC", or "SOL" for a game from before USDC.
    pub currency: String,
    pub stake_units: i64,
    pub fee_units: i64,
}

impl GameRecord {
    pub fn stake(&self) -> Stake {
        stored_stake(&self.currency, self.stake_units, self.stake_amount)
    }
}

/// The stake in a `games` row, whose older column holds SOL.
pub fn stored_stake(currency: &str, stake_units: i64, stake_sol: f64) -> Stake {
    Stake::stored(currency, stake_units, (stake_sol.max(0.0) * 1e9) as i64)
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct MoveRecord {
    pub id: Option<i64>,
    pub game_id: String,
    pub move_number: i32,
    pub move_uci: String,
    pub move_san: Option<String>,
    pub fen_before: Option<String>,
    pub fen_after: Option<String>,
    pub player: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct SpectatorMove {
    pub move_number: i32,
    pub move_uci: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct SpectatorGameSummary {
    pub game_id: String,
    pub status: String,
    pub winner: Option<String>,
    pub player_white: Option<String>,
    pub broadcast_delay_secs: i64,
    pub move_count: i64,
    pub last_move_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct SimpleMoveRecord {
    pub id: Option<i64>,
    pub game_id: String,
    pub move_number: i32,
    pub move_uci: String,
    pub fen_after: Option<String>,
    pub player: String,
    pub timestamp: i64,
}

pub struct GameRepository {
    pool: SqlitePool,
}

impl GameRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn upsert_game(&self, game_id: &str) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            r#"INSERT OR IGNORE INTO games (id, currency, start_time, status, created_at)
               VALUES (?, 'USDC', ?, 'playing', ?)
            "#,
        )
        .bind(game_id)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn complete_game(&self, input: CompletedGame<'_>) -> Result<()> {
        let CompletedGame {
            game_id,
            player_white,
            player_black,
            white_username,
            black_username,
            winner,
            final_fen,
            finalize_sig,
            stake,
            platform_fee,
        } = input;
        let in_usdc = stake.currency() == crate::signing::stake::Currency::Usdc;
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            r#"INSERT INTO games
               (id, player_white, player_black, white_username, black_username,
                stake_amount, fee_lamports, currency, stake_units, fee_units,
                start_time, end_time,
                winner, final_fen, finalize_sig, status, created_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'completed', ?)
               ON CONFLICT(id) DO UPDATE SET
                   player_white   = excluded.player_white,
                   player_black   = excluded.player_black,
                   white_username = excluded.white_username,
                   black_username = excluded.black_username,
                   stake_amount   = excluded.stake_amount,
                   fee_lamports   = excluded.fee_lamports,
                   currency       = excluded.currency,
                   stake_units    = excluded.stake_units,
                   fee_units      = excluded.fee_units,
                   end_time       = excluded.end_time,
                   winner         = excluded.winner,
                   final_fen      = excluded.final_fen,
                   finalize_sig   = excluded.finalize_sig,
                   status         = 'completed'
            "#,
        )
        .bind(game_id)
        .bind(player_white)
        .bind(player_black)
        .bind(white_username)
        .bind(black_username)
        .bind(stake.lamports() as f64 / 1e9)
        .bind(if in_usdc { 0 } else { column(platform_fee) })
        .bind(stake.currency().as_str())
        .bind(column(stake.usdc_units()))
        .bind(if in_usdc { column(platform_fee) } else { 0 })
        .bind(now) // start_time (only used when no prior row)
        .bind(now) // end_time
        .bind(winner)
        .bind(final_fen)
        .bind(finalize_sig)
        .bind(now) // created_at
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn add_move_simple(
        &self,
        game_id: &str,
        move_number: i32,
        move_uci: &str,
        move_san: Option<&str>,
        fen_after: Option<&str>,
        player: &str,
    ) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            r#"INSERT OR IGNORE INTO moves (game_id, move_number, move_uci, move_san, fen_after, player, timestamp)
               VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(game_id)
        .bind(move_number)
        .bind(move_uci)
        .bind(move_san)
        .bind(fen_after)
        .bind(player)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_next_move_number(&self, game_id: &str) -> Result<i64> {
        let result: Option<(i64,)> =
            sqlx::query_as("SELECT COALESCE(MAX(move_number), 0) FROM moves WHERE game_id = ?")
                .bind(game_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(result.map(|(n,)| n + 1).unwrap_or(1))
    }

    pub async fn get_username(&self, wallet: &str) -> Result<String> {
        let result: (String,) =
            sqlx::query_as("SELECT username FROM users WHERE wallet = ? AND deleted_at IS NULL")
                .bind(wallet)
                .fetch_one(&self.pool)
                .await?;
        Ok(result.0)
    }

    pub async fn create_game(
        &self,
        game_id: &str,
        player_white: &str,
        player_black: &str,
        stake_units: u64,
    ) -> Result<GameRecord> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;

        let game = sqlx::query_as::<_, GameRecord>(
            r#"
            INSERT INTO games (id, player_white, player_black, currency, stake_units, start_time, status)
            VALUES (?, ?, ?, 'USDC', ?, ?, 'playing')
            RETURNING *
            "#,
        )
        .bind(game_id)
        .bind(player_white)
        .bind(player_black)
        .bind(column(stake_units))
        .bind(now)
        .fetch_one(&self.pool)
        .await?;

        Ok(game)
    }

    pub async fn get_game(&self, game_id: &str) -> Result<Option<GameRecord>> {
        let game = sqlx::query_as::<_, GameRecord>("SELECT * FROM games WHERE id = ?")
            .bind(game_id)
            .fetch_optional(&self.pool)
            .await?;

        Ok(game)
    }

    pub async fn list_games(
        &self,
        limit: Option<i32>,
        offset: Option<i32>,
    ) -> Result<Vec<GameRecord>> {
        let query = match (limit, offset) {
            (Some(limit), Some(offset)) => sqlx::query_as::<_, GameRecord>(
                "SELECT * FROM games ORDER BY start_time DESC LIMIT ? OFFSET ?",
            )
            .bind(limit)
            .bind(offset),
            (Some(limit), None) => sqlx::query_as::<_, GameRecord>(
                "SELECT * FROM games ORDER BY start_time DESC LIMIT ?",
            )
            .bind(limit),
            (None, Some(offset)) => sqlx::query_as::<_, GameRecord>(
                "SELECT * FROM games ORDER BY start_time DESC OFFSET ?",
            )
            .bind(offset),
            (None, None) => {
                sqlx::query_as::<_, GameRecord>("SELECT * FROM games ORDER BY start_time DESC")
            }
        };

        let games = query.fetch_all(&self.pool).await?;
        Ok(games)
    }

    pub async fn get_moves(&self, game_id: &str) -> Result<Vec<MoveRecord>> {
        let moves = sqlx::query_as::<_, MoveRecord>(
            "SELECT * FROM moves WHERE game_id = ? ORDER BY move_number ASC",
        )
        .bind(game_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(moves)
    }

    /// The UCI of move `move_number` (1-based ply) recorded for `game_id`.
    pub async fn get_move_uci(&self, game_id: &str, move_number: i64) -> Result<Option<String>> {
        let row = sqlx::query_as::<_, (String,)>(
            "SELECT move_uci FROM moves WHERE game_id = ? AND move_number = ?",
        )
        .bind(game_id)
        .bind(move_number)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|(uci,)| uci))
    }

    pub async fn get_last_fen(&self, game_id: &str) -> Result<Option<String>> {
        let row = sqlx::query_as::<_, (Option<String>,)>(
            "SELECT fen_after FROM moves WHERE game_id = ? ORDER BY move_number DESC LIMIT 1",
        )
        .bind(game_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.and_then(|(fen,)| fen))
    }

    pub async fn get_spectator_summaries(
        &self,
        game_ids: &[String],
    ) -> Result<HashMap<String, SpectatorGameSummary>> {
        if game_ids.is_empty() {
            return Ok(HashMap::new());
        }

        // SQLite has no array binding; build one placeholder per id. The list
        // is bounded by a tournament's match count, so this stays small.
        let placeholders = std::iter::repeat_n("?", game_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            r#"
            SELECT  g.id                       AS game_id,
                    g.status                   AS status,
                    g.winner                   AS winner,
                    g.player_white             AS player_white,
                    g.broadcast_delay_secs     AS broadcast_delay_secs,
                    COUNT(m.id)                AS move_count,
                    COALESCE(MAX(m.timestamp), 0) AS last_move_at
            FROM games g
            LEFT JOIN moves m ON m.game_id = g.id
            WHERE g.id IN ({placeholders})
            GROUP BY g.id
            "#
        );

        // `sql` is built only from a fixed template plus one `?` per id — every
        // id is bound, never interpolated. Audited for injection.
        let mut query = sqlx::query_as::<_, SpectatorGameSummary>(sqlx::AssertSqlSafe(sql));
        for id in game_ids {
            query = query.bind(id);
        }

        Ok(query
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|s| (s.game_id.clone(), s))
            .collect())
    }

    pub async fn get_broadcast_delay(&self, game_id: &str) -> i64 {
        sqlx::query_as::<_, (i64,)>("SELECT broadcast_delay_secs FROM games WHERE id = ?")
            .bind(game_id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
            .map(|(d,)| d)
            .unwrap_or(0)
    }

    pub async fn set_broadcast_delay(&self, game_id: &str, secs: i64) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            r#"INSERT INTO games (id, currency, start_time, status, created_at, broadcast_delay_secs)
               VALUES (?, 'USDC', ?, 'playing', ?, ?)
               ON CONFLICT(id) DO UPDATE SET broadcast_delay_secs = excluded.broadcast_delay_secs"#,
        )
        .bind(game_id)
        .bind(now)
        .bind(now)
        .bind(secs)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_moves_visible(&self, game_id: &str, now_ts: i64) -> Result<Vec<MoveRecord>> {
        let cutoff = self.spectator_cutoff(game_id, now_ts).await?;
        Ok(sqlx::query_as::<_, MoveRecord>(
            "SELECT * FROM moves WHERE game_id = ? AND timestamp <= ? ORDER BY move_number",
        )
        .bind(game_id)
        .bind(cutoff)
        .fetch_all(&self.pool)
        .await?)
    }

    async fn spectator_cutoff(&self, game_id: &str, now_ts: i64) -> Result<i64> {
        let delay =
            sqlx::query_scalar::<_, i64>("SELECT broadcast_delay_secs FROM games WHERE id = ?")
                .bind(game_id)
                .fetch_optional(&self.pool)
                .await?
                .unwrap_or(0);
        Ok(if delay <= 0 {
            i64::MAX
        } else {
            now_ts.saturating_sub(delay)
        })
    }

    pub async fn get_spectator_moves_after(
        &self,
        game_id: &str,
        now_ts: i64,
        after_move: i32,
    ) -> Result<(Vec<SpectatorMove>, bool)> {
        let cutoff = self.spectator_cutoff(game_id, now_ts).await?;
        // A cursor must identify an already visible move. Reset stale or invalid
        // cursors to the beginning without exposing delayed rows.
        let valid = after_move == 0 || (after_move > 0 && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM moves WHERE game_id = ? AND move_number = ? AND timestamp <= ?)",
        ).bind(game_id).bind(after_move).bind(cutoff).fetch_one(&self.pool).await?);
        let moves = sqlx::query_as::<_, SpectatorMove>(
            "SELECT move_number, move_uci FROM moves WHERE game_id = ? AND move_number > ? AND timestamp <= ? ORDER BY move_number",
        ).bind(game_id).bind(if valid { after_move } else { 0 }).bind(cutoff)
            .fetch_all(&self.pool).await?;
        Ok((moves, !valid))
    }

    pub async fn end_game(
        &self,
        game_id: &str,
        winner: Option<&str>,
        final_fen: Option<&str>,
        status: &str,
    ) -> Result<GameRecord> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;

        let game = sqlx::query_as::<_, GameRecord>(
            r#"
            UPDATE games
            SET winner = ?, final_fen = ?, status = ?, end_time = ?
            WHERE id = ?
            RETURNING *
            "#,
        )
        .bind(winner)
        .bind(final_fen)
        .bind(status)
        .bind(now)
        .bind(game_id)
        .fetch_one(&self.pool)
        .await?;

        Ok(game)
    }

    pub async fn get_stats(&self) -> Result<GameStats> {
        let total_games: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM games")
            .fetch_one(&self.pool)
            .await?;

        let active_games: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM games WHERE status = 'playing'")
                .fetch_one(&self.pool)
                .await?;

        let completed_games: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM games WHERE status = 'completed'")
                .fetch_one(&self.pool)
                .await?;

        let total_moves: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM moves")
            .fetch_one(&self.pool)
            .await?;

        Ok(GameStats {
            total_games,
            active_games,
            completed_games,
            total_moves,
        })
    }

    pub async fn get_games_by_player(&self, wallet: &str, limit: i32) -> Result<Vec<GameRecord>> {
        let games = sqlx::query_as::<_, GameRecord>(
            "SELECT * FROM games WHERE player_white = ? OR player_black = ? ORDER BY start_time DESC LIMIT ?"
        )
        .bind(wallet)
        .bind(wallet)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(games)
    }

    pub async fn get_games_by_username(
        &self,
        username: &str,
        limit: i32,
    ) -> Result<Vec<GameRecord>> {
        let games = sqlx::query_as::<_, GameRecord>(
            "SELECT * FROM games WHERE white_username = ? OR black_username = ? ORDER BY start_time DESC LIMIT ?"
        )
        .bind(username)
        .bind(username)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(games)
    }

    pub async fn batch_add_moves(&self, moves: &[NewMove]) -> Result<()> {
        if moves.is_empty() {
            return Ok(());
        }

        let mut tx = self.pool.begin().await?;

        for new_move in moves {
            sqlx::query(
                r#"
                INSERT INTO moves (game_id, move_number, move_uci, move_san, fen_before, fen_after, player, timestamp)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(&new_move.game_id)
            .bind(new_move.move_number)
            .bind(&new_move.move_uci)
            .bind(&new_move.move_san)
            .bind(&new_move.fen_before)
            .bind(&new_move.fen_after)
            .bind(&new_move.player)
            .bind(new_move.timestamp)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    pub async fn get_unarchived_games(&self, limit: i32) -> Result<Vec<GameRecord>> {
        let games = sqlx::query_as::<_, GameRecord>(
            "SELECT * FROM games WHERE status = 'completed' AND archived_at IS NULL ORDER BY end_time ASC LIMIT ?"
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(games)
    }

    pub async fn set_pgn_text(&self, game_id: &str, pgn: &str) -> Result<()> {
        let stored = compress_pgn(pgn);
        sqlx::query("UPDATE games SET pgn_text = ? WHERE id = ?")
            .bind(stored)
            .bind(game_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_pgn_text(&self, game_id: &str) -> Result<Option<String>> {
        let result: Option<(String,)> = sqlx::query_as("SELECT pgn_text FROM games WHERE id = ?")
            .bind(game_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(result.map(|(raw,)| decompress_pgn(&raw)))
    }

    pub async fn mark_as_archived(&self, game_id: &str, timestamp: i64) -> Result<()> {
        sqlx::query("UPDATE games SET archived_at = ? WHERE id = ?")
            .bind(timestamp)
            .bind(game_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_active_sessions(&self) -> Result<Vec<serde_json::Value>> {
        let rows: Vec<sqlx::sqlite::SqliteRow> =
            sqlx::query("SELECT * FROM active_sessions WHERE status = 'active'")
                .fetch_all(&self.pool)
                .await?;

        let mut sessions = Vec::new();
        for row in rows {
            use sqlx::Row;
            sessions.push(serde_json::json!({
                "game_id": row.get::<i64, _>("game_id"),
                "white": row.get::<String, _>("player_white"),
                "black": row.get::<String, _>("player_black"),
                "fen": row.get::<String, _>("current_fen"),
                "status": row.get::<String, _>("status"),
                "last_activity": row.get::<i64, _>("last_activity"),
            }));
        }
        Ok(sessions)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameStats {
    pub total_games: i64,
    pub active_games: i64,
    pub completed_games: i64,
    pub total_moves: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct DisputeRecord {
    pub game_id: i64,
    pub challenger: String,
    pub reason: String,
    pub status: String,
    pub decision: Option<String>,
    pub resolution_text: Option<String>,
    pub tx_sig: Option<String>,
    pub notified_at: i64,
    pub analysed_at: Option<i64>,
    pub resolved_at: Option<i64>,
}

pub struct DisputeRepository {
    pool: SqlitePool,
}

impl DisputeRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn get(&self, game_id: i64) -> Result<Option<DisputeRecord>> {
        let rec = sqlx::query_as::<_, DisputeRecord>("SELECT * FROM disputes WHERE game_id = ?")
            .bind(game_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(rec)
    }

    pub async fn set_resolved(
        &self,
        game_id: i64,
        decision: &str,
        resolution_text: &str,
        tx_sig: &str,
    ) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        sqlx::query(
            "INSERT INTO disputes (game_id, challenger, reason, status, decision, resolution_text, tx_sig, notified_at, resolved_at)
             VALUES (?1, '', '', 'resolved', ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(game_id) DO UPDATE SET status = 'resolved', decision = excluded.decision,
             resolution_text = excluded.resolution_text, tx_sig = excluded.tx_sig,
             resolved_at = excluded.resolved_at",
        )
        .bind(game_id)
        .bind(decision)
        .bind(resolution_text)
        .bind(tx_sig)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BanRecord {
    pub wallet: String,
    pub reason: String,
    pub duration_days: Option<i64>,
    pub banned_at: i64,
    pub expires_at: Option<i64>,
}

pub struct BanRepository {
    pool: SqlitePool,
}

impl BanRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn ban(&self, wallet: &str, reason: &str, duration_days: Option<u32>) -> Result<()> {
        let banned_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        let expires_at = duration_days.map(|d| banned_at + d as i64 * 86400);
        sqlx::query(
            "INSERT INTO player_bans (wallet, reason, duration_days, banned_at, expires_at) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(wallet) DO UPDATE SET reason=excluded.reason, \
             duration_days=excluded.duration_days, banned_at=excluded.banned_at, \
             expires_at=excluded.expires_at",
        )
        .bind(wallet)
        .bind(reason)
        .bind(duration_days.map(|d| d as i64))
        .bind(banned_at)
        .bind(expires_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn is_banned(&self, wallet: &str) -> Result<bool> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        let rec = sqlx::query_as::<_, BanRecord>("SELECT * FROM player_bans WHERE wallet = ?")
            .bind(wallet)
            .fetch_optional(&self.pool)
            .await?;
        Ok(match rec {
            None => false,
            Some(b) => b.expires_at.map(|e| e > now).unwrap_or(true),
        })
    }

    pub async fn list(&self) -> Result<Vec<BanRecord>> {
        let recs = sqlx::query_as::<_, BanRecord>("SELECT * FROM player_bans")
            .fetch_all(&self.pool)
            .await?;
        Ok(recs)
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct FlaggedGameRecord {
    pub game_id: i64,
    pub reason: String,
    pub flagged_at: i64,
    pub assigned_to: Option<String>,
}

pub struct FlaggedGameRepository {
    pool: SqlitePool,
}

impl FlaggedGameRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn flag(&self, game_id: i64, reason: &str) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        sqlx::query(
            "INSERT INTO flagged_games (game_id, reason, flagged_at) VALUES (?, ?, ?) \
             ON CONFLICT(game_id) DO UPDATE SET reason=excluded.reason, flagged_at=excluded.flagged_at",
        )
        .bind(game_id)
        .bind(reason)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn assign(&self, game_id: i64, reviewer: &str) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        sqlx::query(
            "INSERT INTO flagged_games (game_id, reason, flagged_at, assigned_to) \
             VALUES (?, 'assigned', ?, ?) \
             ON CONFLICT(game_id) DO UPDATE SET assigned_to=excluded.assigned_to",
        )
        .bind(game_id)
        .bind(now)
        .bind(reviewer)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list(&self) -> Result<Vec<FlaggedGameRecord>> {
        let recs = sqlx::query_as::<_, FlaggedGameRecord>("SELECT * FROM flagged_games")
            .fetch_all(&self.pool)
            .await?;
        Ok(recs)
    }
}

#[derive(Debug, Clone)]
pub struct NewMove {
    pub game_id: String,
    pub move_number: i32,
    pub move_uci: String,
    pub move_san: Option<String>,
    pub fen_before: Option<String>,
    pub fen_after: Option<String>,
    pub player: String,
    pub timestamp: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;

    #[tokio::test]
    async fn spectator_cursor_filters_delay_and_resets_invalid_positions() -> anyhow::Result<()> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .context("test setup failed")?;
        crate::infrastructure::database::migrate_session_db(&pool)
            .await
            .context("test setup failed")?;
        let repo = GameRepository::new(pool.clone());
        repo.set_broadcast_delay("g", 10)
            .await
            .context("test setup failed")?;
        for (number, timestamp) in [(1, 80_i64), (2, 90), (3, 91)] {
            sqlx::query("INSERT INTO moves (game_id, move_number, move_uci, player, timestamp) VALUES ('g', ?, 'e2e4', 'w', ?)")
                .bind(number).bind(timestamp).execute(&pool).await.context("test setup failed")?;
        }
        let (moves, reset) = repo
            .get_spectator_moves_after("g", 100, 1)
            .await
            .context("test setup failed")?;
        assert!(!reset);
        assert_eq!(moves.iter().map(|m| m.move_number).collect::<Vec<_>>(), [2]);
        assert_eq!(
            repo.get_moves_visible("g", 100)
                .await
                .context("test setup failed")?
                .len(),
            2
        );
        let (moves, reset) = repo
            .get_spectator_moves_after("g", 100, 2)
            .await
            .context("test setup failed")?;
        assert!(!reset);
        assert!(moves.is_empty());
        for cursor in [-1, 3, 999] {
            let (moves, reset) = repo
                .get_spectator_moves_after("g", 100, cursor)
                .await
                .context("test setup failed")?;
            assert!(reset);
            assert_eq!(moves.len(), 2);
        }
        let (moves, reset) = repo
            .get_spectator_moves_after("g", 101, 2)
            .await
            .context("test setup failed")?;
        assert!(!reset);
        assert_eq!(moves[0].move_number, 3);
        sqlx::query("DROP TABLE games")
            .execute(&pool)
            .await
            .context("test setup failed")?;
        assert!(repo.get_spectator_moves_after("g", 100, 0).await.is_err());
        Ok(())
    }

    fn mv(move_number: i32, timestamp: i64) -> MoveRecord {
        MoveRecord {
            id: None,
            game_id: "g".into(),
            move_number,
            move_uci: "e2e4".into(),
            move_san: None,
            fen_before: None,
            fen_after: None,
            player: "w".into(),
            timestamp,
        }
    }

    #[test]
    fn zero_delay_shows_all_moves() {
        let now = 1_000_000;
        let moves = vec![mv(1, now - 1), mv(2, now)];
        let out = filter_visible_moves(moves, now, 0);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn delay_hides_recent_moves() {
        let now = 1_000_000;
        let delay = 900; // 15 minutes
        let moves = vec![
            mv(1, now - 1000), // older than horizon → visible
            mv(2, now - 901),  // just past horizon → visible
            mv(3, now - 899),  // inside the delay window → hidden
            mv(4, now),        // live → hidden
        ];
        let out = filter_visible_moves(moves, now, delay);
        let visible: Vec<i32> = out.iter().map(|m| m.move_number).collect();
        assert_eq!(visible, vec![1, 2]);
    }

    #[test]
    fn delay_can_hide_entire_game() {
        let now = 1_000_000;
        let moves = vec![mv(1, now - 10), mv(2, now - 5)];
        // A game whose every move is newer than the delay horizon shows nothing
        // publicly yet — the broadcast is fully behind.
        assert!(filter_visible_moves(moves, now, 1800).is_empty());
    }
}
