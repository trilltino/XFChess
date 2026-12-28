use crate::signing::identity::IdentityVault;
use solana_sdk::{pubkey::Pubkey, signature::Keypair, signer::Signer};
use sqlx::SqlitePool;
use std::str::FromStr;

#[derive(Clone)]
pub struct SessionEntry {
    keypair: std::sync::Arc<Keypair>,
    pub wallet_pubkey: Pubkey,
    pub active: bool,
    pub is_global: bool,
}

impl SessionEntry {
    pub fn keypair(&self) -> std::sync::Arc<Keypair> {
        self.keypair.clone()
    }

    pub fn session_pubkey(&self) -> Pubkey {
        self.keypair.pubkey()
    }
}

#[derive(Clone)]
pub struct SessionStore {
    pool: SqlitePool,
    vault: IdentityVault,
}

impl SessionStore {
    pub fn new(pool: SqlitePool, vault: IdentityVault) -> Self {
        Self { pool, vault }
    }

    pub fn pool(&self) -> SqlitePool {
        self.pool.clone()
    }

    pub async fn revoke_tokens_before(
        &self,
        subject: &str,
        valid_after: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO jwt_revocations (subject, valid_after) VALUES (?, ?)
             ON CONFLICT(subject) DO UPDATE SET valid_after = MAX(valid_after, excluded.valid_after)",
        )
        .bind(subject)
        .bind(valid_after)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn token_is_revoked(&self, subject: &str, iat: i64) -> Result<bool, sqlx::Error> {
        let cutoff: Option<(i64,)> =
            sqlx::query_as("SELECT valid_after FROM jwt_revocations WHERE subject = ?")
                .bind(subject)
                .fetch_optional(&self.pool)
                .await?;
        Ok(match cutoff {
            // Strict `<` so a token re-issued in the same second as the logout
            // (a normal logout-then-login) is not itself revoked.
            Some((valid_after,)) => iat < valid_after,
            None => false,
        })
    }

    pub async fn find_user_by_wallet(
        &self,
        wallet: &str,
    ) -> Option<(String, String, Option<String>, String, Option<String>)> {
        sqlx::query_as(
            "SELECT wallet, username, email, kyc_status, password_hash FROM users WHERE wallet = ? AND deleted_at IS NULL",
        )
        .bind(wallet)
        .fetch_one(&self.pool)
        .await
        .ok()
    }

    pub async fn find_user_by_email(
        &self,
        email: &str,
    ) -> Option<(String, String, Option<String>, String, Option<String>)> {
        sqlx::query_as(
            "SELECT wallet, username, email, kyc_status, password_hash FROM users WHERE email = ? AND deleted_at IS NULL",
        )
        .bind(email)
        .fetch_one(&self.pool)
        .await
        .ok()
    }

    pub async fn register_with_email(
        &self,
        email: &str,
        username: &str,
        password_hash: &str,
    ) -> Result<(), sqlx::Error> {
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "INSERT INTO users (wallet, username, email, password_hash, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind("") // Wallet is empty until linked
        .bind(username)
        .bind(email)
        .bind(password_hash)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn link_wallet(&self, email: &str, wallet: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE users SET wallet = ? WHERE email = ?")
            .bind(wallet)
            .bind(email)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_email(&self, wallet: &str, email: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE users SET email = ? WHERE wallet = ?")
            .bind(email)
            .bind(wallet)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn create_wallet_user(
        &self,
        wallet: &str,
        username: &str,
        email: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        let now = chrono::Utc::now().timestamp();
        sqlx::query("INSERT INTO users (wallet, username, email, created_at) VALUES (?, ?, ?, ?)")
            .bind(wallet)
            .bind(username)
            .bind(email)
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn find_wallet_by_social(&self, provider: &str, subject: &str) -> Option<String> {
        sqlx::query_as::<_, (String,)>(
            "SELECT wallet FROM social_identities WHERE provider = ? AND subject = ?",
        )
        .bind(provider)
        .bind(subject)
        .fetch_one(&self.pool)
        .await
        .ok()
        .map(|(w,)| w)
    }

    pub async fn find_wallet_by_social_email(&self, provider: &str, email: &str) -> Option<String> {
        sqlx::query_as::<_, (String,)>(
            "SELECT wallet FROM social_identities WHERE provider = ? AND LOWER(email) = LOWER(?)",
        )
        .bind(provider)
        .bind(email)
        .fetch_one(&self.pool)
        .await
        .ok()
        .map(|(w,)| w)
    }

    pub async fn upsert_social_identity(
        &self,
        provider: &str,
        subject: &str,
        wallet: &str,
        login_method: &str,
        email: Option<&str>,
        embedded: bool,
    ) -> Result<(), sqlx::Error> {
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "INSERT INTO social_identities \
               (provider, subject, wallet, login_method, email, embedded, created_at, last_login_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(provider, subject) DO UPDATE SET \
               last_login_at = excluded.last_login_at, \
               login_method  = excluded.login_method",
        )
        .bind(provider)
        .bind(subject)
        .bind(wallet)
        .bind(login_method)
        .bind(email)
        .bind(if embedded { 1 } else { 0 })
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn social_login_methods(&self, wallet: &str) -> Vec<String> {
        sqlx::query_as::<_, (String,)>(
            "SELECT DISTINCT login_method FROM social_identities WHERE wallet = ?",
        )
        .bind(wallet)
        .fetch_all(&self.pool)
        .await
        .map(|rows| rows.into_iter().map(|(m,)| m).collect())
        .unwrap_or_default()
    }

    pub async fn wallet_is_embedded(&self, wallet: &str) -> bool {
        sqlx::query_as::<_, (i64,)>(
            "SELECT COUNT(*) FROM social_identities WHERE wallet = ? AND embedded = 1",
        )
        .bind(wallet)
        .fetch_one(&self.pool)
        .await
        .map(|(n,)| n > 0)
        .unwrap_or(false)
    }

    pub async fn count_social_identities_since(&self, since: i64) -> i64 {
        sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM social_identities WHERE created_at >= ?")
            .bind(since)
            .fetch_one(&self.pool)
            .await
            .map(|(n,)| n)
            .unwrap_or(0)
    }

    pub async fn update_username(&self, wallet: &str, username: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE users SET username = ? WHERE wallet = ?")
            .bind(username)
            .bind(wallet)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_kyc_status(&self, wallet: &str, status: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE users SET kyc_status = ? WHERE wallet = ?")
            .bind(status)
            .bind(wallet)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn profile_sponsored_at(&self, wallet: &str) -> Option<i64> {
        let row: Option<(Option<i64>,)> =
            sqlx::query_as("SELECT profile_sponsored_at FROM users WHERE wallet = ?")
                .bind(wallet)
                .fetch_one(&self.pool)
                .await
                .ok();
        row.and_then(|(v,)| v)
    }

    pub async fn mark_profile_sponsored(&self, wallet: &str, now: i64) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE users SET profile_sponsored_at = ? WHERE wallet = ?")
            .bind(now)
            .bind(wallet)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn record_casual_game(
        &self,
        account_id: &str,
        opponent_type: &str,
        result: &str,
        pgn: Option<&str>,
        now: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO casual_games (account_id, opponent_type, result, pgn, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(account_id)
        .bind(opponent_type)
        .bind(result)
        .bind(pgn)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn username_taken(&self, username: &str) -> bool {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM users WHERE LOWER(username) = LOWER(?) AND deleted_at IS NULL",
        )
        .bind(username)
        .fetch_one(&self.pool)
        .await
        .unwrap_or((0,));
        count > 0
    }

    pub async fn erase_user(&self, wallet: &str) -> Result<(), sqlx::Error> {
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "UPDATE users SET username = '[erased]', email = NULL, deleted_at = ? WHERE wallet = ?",
        )
        .bind(now)
        .bind(wallet)
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM seeker_badges WHERE wallet = ?")
            .bind(wallet)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn create(&self, game_id: u64, wallet_pubkey: Pubkey) -> anyhow::Result<Pubkey> {
        if let Some(existing) = self.get(game_id).await? {
            return Ok(existing.session_pubkey());
        }

        let kp = Keypair::new();
        let keypair_bytes = kp.to_bytes();
        let wallet_str = wallet_pubkey.to_string();
        let encrypted = self
            .vault
            .encrypt_bytes(&keypair_bytes)
            .map_err(|e| anyhow::anyhow!("Failed to encrypt session keypair: {e}"))?;

        let insert = sqlx::query(
            r#"
            INSERT OR IGNORE INTO sessions (game_id, keypair, wallet, active, created_at)
            VALUES (?1, ?2, ?3, 0, strftime('%s', 'now'))
            "#,
        )
        .bind(game_id as i64)
        .bind(&encrypted[..])
        .bind(&wallet_str)
        .execute(&self.pool)
        .await;
        if let Err(e) = insert {
            if !e.to_string().contains("no column named created_at") {
                return Err(anyhow::anyhow!("Failed to insert session: {e}"));
            }
            sqlx::query(
                "INSERT OR IGNORE INTO sessions (game_id, keypair, wallet, active)
                 VALUES (?1, ?2, ?3, 0)",
            )
            .bind(game_id as i64)
            .bind(&encrypted[..])
            .bind(wallet_str)
            .execute(&self.pool)
            .await
            .map_err(|fallback| anyhow::anyhow!("Failed to insert session: {fallback}"))?;
        }

        // A concurrent request may have won INSERT OR IGNORE. Return the key
        // actually persisted, never an unused key the server cannot co-sign with.
        self.get(game_id)
            .await?
            .map(|entry| entry.session_pubkey())
            .ok_or_else(|| anyhow::anyhow!("Session was not persisted"))
    }

    pub async fn count_pending_for_wallet(&self, wallet: &str) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM sessions s
                         WHERE s.wallet = ? AND s.active = 0
                             AND s.abandoned_at IS NULL
                             AND s.created_at >= strftime('%s', 'now') - 1800
                             AND NOT EXISTS (
                                     SELECT 1 FROM session_wallet_activations a
                                     WHERE a.game_id = s.game_id
                             )",
        )
        .bind(wallet)
        .fetch_one(&self.pool)
        .await
        .unwrap_or(0)
    }

    /// Frees the wallet's pending slot. The row stays: it holds the only copy of a key the
    /// server funded, and `tasks::session_reclaim` sends that balance back.
    pub async fn abandon_unactivated(&self, game_id: u64, wallet: &str) -> bool {
        sqlx::query(
            "UPDATE sessions SET abandoned_at = strftime('%s', 'now')
             WHERE game_id = ? AND wallet = ? AND active = 0 AND abandoned_at IS NULL
               AND NOT EXISTS (
                   SELECT 1 FROM session_wallet_activations a
                   WHERE a.game_id = sessions.game_id
               )",
        )
        .bind(game_id as i64)
        .bind(wallet)
        .execute(&self.pool)
        .await
        .map(|result| result.rows_affected() == 1)
        .unwrap_or(false)
    }

    /// Per-game sessions whose key may hold lamports nobody will spend: not global (those
    /// keys are the player's), not active, not yet reclaimed, and either abandoned or older
    /// than `unactivated_grace_secs`, so a wallet prompt still open is left alone. The caller
    /// checks on chain that the game can no longer use the key.
    pub async fn reclaim_candidates(
        &self,
        now: i64,
        unactivated_grace_secs: i64,
        limit: i64,
    ) -> Result<Vec<u64>, sqlx::Error> {
        let rows = sqlx::query_as::<_, (i64,)>(
            "SELECT game_id FROM sessions
             WHERE is_global = 0 AND active = 0 AND reclaimed_at IS NULL
               AND (abandoned_at IS NOT NULL OR created_at < ?)
             ORDER BY created_at
             LIMIT ?",
        )
        .bind(now.saturating_sub(unactivated_grace_secs))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(id,)| id as u64).collect())
    }

    /// Marks the session's key as emptied, unless it became active again meanwhile.
    pub async fn mark_reclaimed(&self, game_id: u64) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE sessions SET reclaimed_at = strftime('%s', 'now')
             WHERE game_id = ? AND active = 0",
        )
        .bind(game_id as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The server funded the key again, so it may need reclaiming again.
    pub async fn mark_funded(&self, game_id: u64) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE sessions SET reclaimed_at = NULL WHERE game_id = ?")
            .bind(game_id as i64)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn create_with_keypair(
        &self,
        game_id: u64,
        wallet_pubkey: Pubkey,
        keypair_bytes: [u8; 64],
    ) -> anyhow::Result<()> {
        Keypair::try_from(keypair_bytes.as_slice())
            .map_err(|_| anyhow::anyhow!("Invalid session keypair"))?;
        let wallet_str = wallet_pubkey.to_string();

        // Reject changing an active session's owner. Retracking the same wallet is idempotent.
        if let Some((existing_wallet, active)) = sqlx::query_as::<_, (String, i64)>(
            "SELECT wallet, active FROM sessions WHERE game_id = ?",
        )
        .bind(game_id as i64)
        .fetch_optional(&self.pool)
        .await?
        {
            if active != 0 && existing_wallet != wallet_str {
                anyhow::bail!(
                    "session for game {game_id} is already active under a different wallet"
                );
            }
        }

        let encrypted = self
            .vault
            .encrypt_bytes(&keypair_bytes)
            .map_err(|e| anyhow::anyhow!("Failed to encrypt session keypair: {e}"))?;
        sqlx::query(
            r#"
            INSERT INTO sessions (game_id, keypair, wallet, active, is_global, created_at)
            VALUES (?1, ?2, ?3, 1, 1, strftime('%s', 'now'))
            ON CONFLICT(game_id) DO UPDATE SET
                keypair = excluded.keypair,
                wallet = excluded.wallet,
                active = 1,
                is_global = 1,
                created_at = COALESCE(created_at, strftime('%s', 'now'))
            "#,
        )
        .bind(game_id as i64)
        .bind(&encrypted[..])
        .bind(wallet_str)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to insert session (with keypair): {}", e);
            anyhow::anyhow!("Failed to insert session: {}", e)
        })?;
        Ok(())
    }

    fn decrypt_keypair_column(&self, blob: &[u8]) -> anyhow::Result<Keypair> {
        let bytes = match self.vault.decrypt_bytes(blob) {
            Ok(bytes) => bytes,
            // Legacy sessions stored raw 64-byte keys before encryption at rest.
            Err(_) if blob.len() == 64 => blob.to_vec(),
            Err(error) => return Err(anyhow::anyhow!("Session decryption failed: {error}")),
        };
        Keypair::try_from(bytes.as_slice())
            .map_err(|_| anyhow::anyhow!("Stored session keypair is malformed"))
    }

    pub async fn get(&self, game_id: u64) -> anyhow::Result<Option<SessionEntry>> {
        let row: Option<(Vec<u8>, String, i64, i64)> = sqlx::query_as(
            "SELECT keypair, wallet, active, is_global FROM sessions WHERE game_id = ?",
        )
        .bind(game_id as i64)
        .fetch_optional(&self.pool)
        .await?;
        let Some((bytes, wallet, active, is_global)) = row else {
            return Ok(None);
        };
        Ok(Some(SessionEntry {
            keypair: std::sync::Arc::new(self.decrypt_keypair_column(&bytes)?),
            wallet_pubkey: Pubkey::from_str(&wallet)?,
            active: active != 0,
            is_global: is_global != 0,
        }))
    }

    pub async fn activate(&self, game_id: u64) {
        sqlx::query("UPDATE sessions SET active = 1 WHERE game_id = ?")
            .bind(game_id as i64)
            .execute(&self.pool)
            .await
            .ok();
    }

    pub async fn deactivate(&self, game_id: u64) {
        sqlx::query("UPDATE sessions SET active = 0 WHERE game_id = ?")
            .bind(game_id as i64)
            .execute(&self.pool)
            .await
            .ok();
    }

    pub async fn list_active_game_ids(&self) -> Vec<u64> {
        self.try_list_active_game_ids().await.unwrap_or_default()
    }

    pub async fn try_list_active_game_ids(&self) -> Result<Vec<u64>, sqlx::Error> {
        let rows = sqlx::query_as::<_, (i64,)>("SELECT game_id FROM sessions WHERE active = 1")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(|(id,)| id as u64).collect())
    }

    /// Unix seconds the session row was created (0 for rows predating the
    /// column), or `None` when the session does not exist.
    pub async fn created_at(&self, game_id: u64) -> Result<Option<i64>, sqlx::Error> {
        let row = sqlx::query_as::<_, (i64,)>("SELECT created_at FROM sessions WHERE game_id = ?")
            .bind(game_id as i64)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|(t,)| t))
    }

    pub async fn wallet_activated(&self, game_id: u64, wallet: &Pubkey) -> bool {
        sqlx::query_as::<_, (i64,)>(
            "SELECT 1 FROM session_wallet_activations WHERE game_id = ? AND wallet = ?",
        )
        .bind(game_id as i64)
        .bind(wallet.to_string())
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()
        .is_some()
    }

    pub async fn record_wallet_activation(&self, game_id: u64, wallet: &Pubkey, sig: &str) {
        sqlx::query(
            "INSERT OR IGNORE INTO session_wallet_activations (game_id, wallet, sig) VALUES (?1, ?2, ?3)",
        )
        .bind(game_id as i64)
        .bind(wallet.to_string())
        .bind(sig)
        .execute(&self.pool)
        .await
        .ok();
    }

    pub async fn is_active(&self, game_id: u64) -> bool {
        let (active,): (i64,) = sqlx::query_as("SELECT active FROM sessions WHERE game_id = ?")
            .bind(game_id as i64)
            .fetch_one(&self.pool)
            .await
            .unwrap_or((0,));
        active != 0
    }

    pub async fn count_active(&self) -> u64 {
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sessions WHERE active = 1")
            .fetch_one(&self.pool)
            .await
            .unwrap_or((0,));
        count as u64
    }

    pub async fn count_unique_players(&self) -> u64 {
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(DISTINCT wallet) FROM sessions")
            .fetch_one(&self.pool)
            .await
            .unwrap_or((0,));
        count as u64
    }

    pub async fn count_total_sessions(&self) -> u64 {
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM sessions")
            .fetch_one(&self.pool)
            .await
            .unwrap_or((0,));
        count as u64
    }

    pub async fn increment_move_count(&self, game_id: u64) -> i32 {
        let result: Result<(i64,), _> = sqlx::query_as(
            "UPDATE sessions SET move_count = move_count + 1 WHERE game_id = ? RETURNING move_count",
        )
        .bind(game_id as i64)
        .fetch_one(&self.pool)
        .await;
        result.map(|(n,)| n as i32).unwrap_or(1)
    }

    pub async fn list_players(
        &self,
        limit: i32,
    ) -> Result<Vec<(String, String, String)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT wallet, username, kyc_status FROM users WHERE deleted_at IS NULL ORDER BY created_at DESC LIMIT ?"
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;
    use solana_sdk::signer::Signer;

    async fn test_store() -> anyhow::Result<SessionStore> {
        Ok({
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .connect("sqlite::memory:")
                .await
                .context("in-memory sqlite pool")?;
            let vault = IdentityVault::new(&"1".repeat(64), &"2".repeat(64))
                .map_err(|error| anyhow::anyhow!("{error:?}"))
                .context("test vault")?;
            let store = SessionStore::new(pool, vault);
            crate::infrastructure::migrate_session_db(&store.pool)
                .await
                .context("migrate")?;
            store
        })
    }

    #[tokio::test]
    async fn corrupted_or_unavailable_sessions_are_distinct_from_missing_rows() -> anyhow::Result<()>
    {
        let store = test_store().await?;
        assert!(store.get(55).await?.is_none());
        store.create(55, Keypair::new().pubkey()).await?;
        sqlx::query("UPDATE sessions SET keypair = ? WHERE game_id = 55")
            .bind(vec![0u8; 3])
            .execute(&store.pool)
            .await?;
        assert!(store.get(55).await.is_err());
        store.pool.close().await;
        assert!(store.get(56).await.is_err());
        assert!(store.token_is_revoked("wallet", 1).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn session_keypair_is_encrypted_at_rest() -> anyhow::Result<()> {
        let store = test_store().await?;
        let wallet = Keypair::new().pubkey();
        let session_pubkey = store.create(1, wallet).await.context("create session")?;

        // Read the raw column directly, bypassing `get()`'s decryption — this
        // is what a stolen SQLite backup would actually contain.
        let (raw,): (Vec<u8>,) = sqlx::query_as("SELECT keypair FROM sessions WHERE game_id = 1")
            .fetch_one(&store.pool)
            .await
            .context("raw row")?;

        assert_ne!(
            raw.len(),
            64,
            "encrypted blob (nonce + ciphertext + AEAD tag) must not be the \
             same length as a raw plaintext keypair"
        );
        // The nonce/ciphertext framing means the plaintext pubkey bytes
        // shouldn't appear verbatim in the stored blob either.
        assert!(
            !raw.windows(32).any(|w| w == session_pubkey.to_bytes()),
            "raw stored bytes must not contain the plaintext pubkey"
        );

        // But the store's own decrypt path must still recover it correctly —
        // this is the round-trip the game's record_move flow depends on.
        let entry = store.get(1).await?.context("get session")?;
        assert_eq!(entry.session_pubkey(), session_pubkey);
        Ok(())
    }

    #[tokio::test]
    async fn abandoning_keeps_the_funded_key_but_frees_the_pending_slot() -> anyhow::Result<()> {
        let store = test_store().await?;
        let wallet = Keypair::new().pubkey();
        let key = store.create(7, wallet).await?;
        assert_eq!(store.count_pending_for_wallet(&wallet.to_string()).await, 1);

        assert!(store.abandon_unactivated(7, &wallet.to_string()).await);
        assert!(!store.abandon_unactivated(7, &wallet.to_string()).await);
        assert_eq!(store.count_pending_for_wallet(&wallet.to_string()).await, 0);
        let entry = store.get(7).await?.context("abandoned row is kept")?;
        assert_eq!(entry.session_pubkey(), key);
        Ok(())
    }

    #[tokio::test]
    async fn reclaim_candidates_skip_live_global_and_recent_sessions() -> anyhow::Result<()> {
        let store = test_store().await?;
        let wallet = Keypair::new().pubkey();
        for game_id in 1..=5 {
            store.create(game_id, wallet).await?;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        sqlx::query("UPDATE sessions SET created_at = ? WHERE game_id <> 5")
            .bind(now - 7_200)
            .execute(&store.pool)
            .await?;
        store.activate(2).await;
        sqlx::query("UPDATE sessions SET is_global = 1 WHERE game_id = 3")
            .execute(&store.pool)
            .await?;
        store.mark_reclaimed(4).await?;

        // 1: old and finished. 2: active. 3: the player's own key. 4: done. 5: prompt still open.
        assert_eq!(store.reclaim_candidates(now, 3_600, 100).await?, vec![1]);

        // A recent session the wallet abandoned does not wait out the grace period.
        assert!(store.abandon_unactivated(5, &wallet.to_string()).await);
        let mut candidates = store.reclaim_candidates(now, 3_600, 100).await?;
        candidates.sort_unstable();
        assert_eq!(candidates, vec![1, 5]);

        // Funding the key again puts it back in line.
        store.mark_funded(4).await?;
        let mut candidates = store.reclaim_candidates(now, 3_600, 100).await?;
        candidates.sort_unstable();
        assert_eq!(candidates, vec![1, 4, 5]);

        // An active session is never marked, even if a reclaim pass raced its activation.
        store.mark_reclaimed(2).await?;
        store.deactivate(2).await;
        let mut candidates = store.reclaim_candidates(now, 3_600, 100).await?;
        candidates.sort_unstable();
        assert_eq!(candidates, vec![1, 2, 4, 5]);
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_creation_returns_the_persisted_session_key() -> anyhow::Result<()> {
        let store = test_store().await?;
        let wallet = Keypair::new().pubkey();
        let (first, second) = tokio::join!(store.create(991, wallet), store.create(991, wallet));
        let persisted = store
            .get(991)
            .await?
            .context("test setup failed")?
            .session_pubkey();
        assert_eq!(first.context("test setup failed")?, persisted);
        assert_eq!(second.context("test setup failed")?, persisted);
        Ok(())
    }

    #[tokio::test]
    async fn legacy_plaintext_keypair_rows_still_decode() -> anyhow::Result<()> {
        let store = test_store().await?;
        let wallet = Keypair::new().pubkey();
        let kp = Keypair::new();
        let expected_pubkey = kp.pubkey();

        // Simulate a row written before at-rest encryption existed: raw
        // 64-byte plaintext, not a [nonce][ciphertext] blob.
        sqlx::query(
            "INSERT INTO sessions (game_id, keypair, wallet, active) VALUES (?1, ?2, ?3, 0)",
        )
        .bind(2i64)
        .bind(&kp.to_bytes()[..])
        .bind(wallet.to_string())
        .execute(&store.pool)
        .await
        .context("insert legacy row")?;

        let entry = store
            .get(2)
            .await
            .context("legacy plaintext row should still decode")?
            .context("legacy plaintext row is missing")?;
        assert_eq!(entry.session_pubkey(), expected_pubkey);
        Ok(())
    }

    #[tokio::test]
    async fn create_with_keypair_is_also_encrypted_at_rest() -> anyhow::Result<()> {
        let store = test_store().await?;
        let wallet = Keypair::new().pubkey();
        let kp = Keypair::new();
        let expected_pubkey = kp.pubkey();

        store
            .create_with_keypair(3, wallet, kp.to_bytes())
            .await
            .context("create_with_keypair")?;

        let (raw,): (Vec<u8>,) = sqlx::query_as("SELECT keypair FROM sessions WHERE game_id = 3")
            .fetch_one(&store.pool)
            .await
            .context("raw row")?;
        assert_ne!(
            raw.len(),
            64,
            "global-session keypair must be encrypted too"
        );

        let entry = store.get(3).await?.context("get session")?;
        assert_eq!(entry.session_pubkey(), expected_pubkey);
        Ok(())
    }

    #[tokio::test]
    async fn create_with_keypair_rejects_repointing_an_active_sessions_wallet() -> anyhow::Result<()>
    {
        let store = test_store().await?;
        let wallet_a = Keypair::new().pubkey();
        let wallet_b = Keypair::new().pubkey();
        let kp = Keypair::new();

        store
            .create_with_keypair(7, wallet_a, kp.to_bytes())
            .await
            .context("first create_with_keypair should succeed")?;

        // Re-tracking the SAME wallet for the same game_id is a no-op retry
        // and must still succeed.
        store
            .create_with_keypair(7, wallet_a, kp.to_bytes())
            .await
            .context("re-tracking the same wallet must still succeed")?;

        // A DIFFERENT wallet claiming the same, still-active game_id must
        // be rejected rather than silently repointing the session.
        let err = store
            .create_with_keypair(7, wallet_b, kp.to_bytes())
            .await
            .err()
            .context("a different wallet must not silently take over an active session")?;
        assert!(
            err.to_string().contains("different wallet"),
            "unexpected error: {err}"
        );

        // The session must still record the ORIGINAL wallet, not `wallet_b`.
        let (recorded_wallet,): (String,) =
            sqlx::query_as("SELECT wallet FROM sessions WHERE game_id = 7")
                .fetch_one(&store.pool)
                .await
                .context("raw row")?;
        assert_eq!(recorded_wallet, wallet_a.to_string());
        Ok(())
    }

    #[tokio::test]
    async fn create_with_keypair_sets_created_at_timestamp() -> anyhow::Result<()> {
        let store = test_store().await?;
        let wallet = Keypair::new().pubkey();
        let kp = Keypair::new();

        store
            .create_with_keypair(11, wallet, kp.to_bytes())
            .await
            .context("create_with_keypair should succeed")?;

        let (created_at,): (i64,) =
            sqlx::query_as("SELECT created_at FROM sessions WHERE game_id = 11")
                .fetch_one(&store.pool)
                .await
                .context("created_at row")?;

        assert!(
            created_at > 0,
            "global-session tracked rows must get a real created_at timestamp"
        );
        Ok(())
    }
}
