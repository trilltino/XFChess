use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct MoneyActionRecord {
    pub id: String,
    pub action_type: String,
    pub scope_type: String,
    pub game_id: Option<i64>,
    pub tournament_id: Option<i64>,
    pub wallet: Option<String>,
    pub signature: Option<String>,
    pub status: String,
    pub reason: Option<String>,
    pub attempt_count: i64,
    pub last_error: Option<String>,
    pub next_retry_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewMoneyAction {
    pub action_type: String,
    pub scope_type: String,
    pub game_id: Option<i64>,
    pub tournament_id: Option<i64>,
    pub wallet: Option<String>,
    pub signature: Option<String>,
    pub status: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MoneyActionStore {
    pool: SqlitePool,
}

impl MoneyActionStore {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn init(&self) -> Result<(), sqlx::Error> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS money_actions (
                id TEXT PRIMARY KEY,
                action_type TEXT NOT NULL,
                scope_type TEXT NOT NULL,
                game_id INTEGER,
                tournament_id INTEGER,
                wallet TEXT,
                signature TEXT,
                status TEXT NOT NULL,
                reason TEXT,
                attempt_count INTEGER NOT NULL DEFAULT 0,
                last_error TEXT,
                next_retry_at INTEGER,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            )
            "#,
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_money_actions_scope \
             ON money_actions(scope_type, game_id, tournament_id, wallet)",
        )
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_money_actions_status_retry \
             ON money_actions(status, next_retry_at, updated_at)",
        )
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_money_actions_signature \
             ON money_actions(signature)",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn create_or_get(
        &self,
        input: NewMoneyAction,
    ) -> Result<MoneyActionRecord, sqlx::Error> {
        let now = Utc::now().timestamp();
        let id = format!("ma_{}", uuid::Uuid::new_v4());
        // One statement, so two callers with the same signature cannot both insert.
        let inserted = sqlx::query(
            r#"
            INSERT INTO money_actions (
                id, action_type, scope_type, game_id, tournament_id, wallet, signature,
                status, reason, attempt_count, last_error, next_retry_at, created_at, updated_at
            ) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, NULL, NULL, ?10, ?10
            WHERE COALESCE(?7, '') = ''
               OR NOT EXISTS (SELECT 1 FROM money_actions WHERE action_type = ?2 AND signature = ?7)
            "#,
        )
        .bind(&id)
        .bind(&input.action_type)
        .bind(&input.scope_type)
        .bind(input.game_id)
        .bind(input.tournament_id)
        .bind(input.wallet)
        .bind(&input.signature)
        .bind(input.status)
        .bind(input.reason)
        .bind(now)
        .execute(&self.pool)
        .await?;
        if inserted.rows_affected() == 0 {
            return sqlx::query_as::<_, MoneyActionRecord>(
                "SELECT * FROM money_actions WHERE action_type = ? AND signature = ? LIMIT 1",
            )
            .bind(&input.action_type)
            .bind(&input.signature)
            .fetch_one(&self.pool)
            .await;
        }

        self.get(&id).await?.ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn get(&self, id: &str) -> Result<Option<MoneyActionRecord>, sqlx::Error> {
        sqlx::query_as::<_, MoneyActionRecord>("SELECT * FROM money_actions WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn by_scope(
        &self,
        game_id: Option<i64>,
        tournament_id: Option<i64>,
        wallet: Option<&str>,
    ) -> Result<Vec<MoneyActionRecord>, sqlx::Error> {
        sqlx::query_as::<_, MoneyActionRecord>(
            r#"
            SELECT * FROM money_actions
            WHERE (? IS NULL OR game_id = ?)
              AND (? IS NULL OR tournament_id = ?)
              AND (? IS NULL OR wallet = ?)
            ORDER BY updated_at DESC, created_at DESC
            LIMIT 100
            "#,
        )
        .bind(game_id)
        .bind(game_id)
        .bind(tournament_id)
        .bind(tournament_id)
        .bind(wallet)
        .bind(wallet)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn retryable(&self, limit: i64) -> Result<Vec<MoneyActionRecord>, sqlx::Error> {
        let now = Utc::now().timestamp();
        sqlx::query_as::<_, MoneyActionRecord>(
            r#"
            SELECT * FROM money_actions
            WHERE status IN ('submitted', 'pending_reconciliation', 'confirmed')
              AND (next_retry_at IS NULL OR next_retry_at <= ?)
            ORDER BY updated_at ASC
            LIMIT ?
            "#,
        )
        .bind(now)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
    }

    /// Moves an action to `status`, and says whether it did. The checker may only move an
    /// action that is still open, so a check that finishes late cannot undo a result
    /// another one already wrote; an admin may move any action.
    #[allow(clippy::too_many_arguments)]
    pub async fn transition(
        &self,
        id: &str,
        by: Mover,
        status: &str,
        reason: Option<&str>,
        last_error: Option<&str>,
        next_retry_at: Option<i64>,
        increment_attempt: bool,
    ) -> Result<bool, sqlx::Error> {
        let from = match (by, status) {
            (Mover::Admin, _) => "",
            (Mover::Checker, "signing") => "signing",
            (Mover::Checker, "pending_reconciliation") => {
                "signing,submitted,pending_reconciliation"
            }
            (Mover::Checker, _) => "signing,submitted,pending_reconciliation,confirmed",
        };
        let updated = sqlx::query(
            r#"
            UPDATE money_actions
            SET status = ?1,
                reason = ?2,
                last_error = ?3,
                next_retry_at = ?4,
                attempt_count = attempt_count + ?5,
                updated_at = ?6
            WHERE id = ?7 AND (?8 = '' OR instr(',' || ?8 || ',', ',' || status || ',') > 0)
            "#,
        )
        .bind(status)
        .bind(reason)
        .bind(last_error)
        .bind(next_retry_at)
        .bind(i64::from(increment_attempt))
        .bind(Utc::now().timestamp())
        .bind(id)
        .bind(from)
        .execute(&self.pool)
        .await?;
        Ok(updated.rows_affected() > 0)
    }
}

/// Who changes an action's status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mover {
    /// The background check against the chain.
    Checker,
    Admin,
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn store() -> anyhow::Result<MoneyActionStore> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        let store = MoneyActionStore::new(pool);
        store.init().await?;
        Ok(store)
    }

    fn payout(signature: &str) -> NewMoneyAction {
        NewMoneyAction {
            action_type: "finalize_game".into(),
            scope_type: "game".into(),
            game_id: Some(1),
            tournament_id: None,
            wallet: None,
            signature: Some(signature.into()),
            status: "submitted".into(),
            reason: None,
        }
    }

    #[tokio::test]
    async fn eight_checks_at_once_resolve_an_action_once() -> anyhow::Result<()> {
        let store = store().await?;
        let id = store.create_or_get(payout("sig")).await?.id;
        let checks = (0..8).map(|_| {
            let (store, id) = (store.clone(), id.clone());
            tokio::spawn(async move {
                store
                    .transition(&id, Mover::Checker, "resolved", None, None, None, true)
                    .await
            })
        });
        let mut applied = 0;
        for check in futures::future::join_all(checks).await {
            applied += u32::from(check??);
        }
        assert_eq!(applied, 1);
        let action = store.get(&id).await?.ok_or(sqlx::Error::RowNotFound)?;
        assert_eq!(
            (action.status.as_str(), action.attempt_count),
            ("resolved", 1)
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_late_check_cannot_reopen_a_finished_action_but_an_admin_can() -> anyhow::Result<()> {
        let store = store().await?;
        let id = store.create_or_get(payout("sig")).await?.id;
        for (by, to, applies) in [
            (Mover::Checker, "confirmed", true),
            (Mover::Checker, "pending_reconciliation", false),
            (Mover::Checker, "resolved", true),
            (Mover::Checker, "failed", false),
            (Mover::Admin, "needs_admin_review", true),
            (Mover::Checker, "resolved", false),
        ] {
            let moved = store
                .transition(&id, by, to, None, None, None, false)
                .await?;
            assert_eq!(moved, applies, "{by:?} to {to}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn one_signature_is_recorded_once_however_many_ask() -> anyhow::Result<()> {
        let store = store().await?;
        let asks = (0..8).map(|_| {
            let store = store.clone();
            tokio::spawn(async move { store.create_or_get(payout("same")).await })
        });
        let mut ids = std::collections::HashSet::new();
        for ask in futures::future::join_all(asks).await {
            ids.insert(ask??.id);
        }
        assert_eq!(ids.len(), 1);
        Ok(())
    }
}
