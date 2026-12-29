//! Durable cancellation evidence shared by owner actions and scheduled expiry.
use super::{
    solana::{
        cancel_tournament_ix, make_rpc, tournament_account::fetch_prize_ledger,
        transaction_fetch_config, usdc_prize::create_associated_token_account_idempotent_ix,
    },
    storage::tournament::{
        TournamentRecord, TournamentStatus, TournamentStore, TournamentTransaction,
    },
};
use anyhow::{anyhow, ensure, Context, Result};
use borsh::BorshDeserialize;
use serde::Serialize;
use sha2::{Digest, Sha256};
use solana_sdk::{
    pubkey::Pubkey,
    signature::{Keypair, Signature, Signer},
    transaction::Transaction,
};
use sqlx::SqlitePool;
use std::{str::FromStr, sync::Arc};
use xfchess_client_compat::prelude::*;

/// A cancellation sent this long ago but unknown to the chain can no longer land, since
/// its blockhash has expired. It is built and sent again.
const UNLANDED_RESEND_SECS: i64 = 300;

/// A step of a cancellation: its new status, and a note for the admin when there is one.
type Step = (&'static str, Option<String>);

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct TournamentOperation {
    pub id: String,
    pub tournament_id: String,
    pub action: String,
    pub actor: String,
    pub reason: String,
    pub status: String,
    pub signature: Option<String>,
    pub last_error: Option<String>,
    /// When the current signature was sent.
    #[serde(skip)]
    pub submitted_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

pub async fn init(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS tournament_operations (
        id TEXT PRIMARY KEY, tournament_id TEXT NOT NULL, action TEXT NOT NULL,
        actor TEXT NOT NULL, reason TEXT NOT NULL, status TEXT NOT NULL,
        signature TEXT, last_error TEXT, lease_until INTEGER NOT NULL DEFAULT 0,
        submitted_at INTEGER,
        created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)",
    )
    .execute(pool)
    .await?;
    if let Err(e) = sqlx::query("ALTER TABLE tournament_operations ADD COLUMN submitted_at INTEGER")
        .execute(pool)
        .await
    {
        if !e.to_string().contains("duplicate column") {
            return Err(e);
        }
    }
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS archived_tournaments (
        tournament_id INTEGER PRIMARY KEY, archived_at INTEGER NOT NULL)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list(
    pool: &SqlitePool,
    tournament_id: u64,
) -> Result<Vec<TournamentOperation>, sqlx::Error> {
    sqlx::query_as(
        "SELECT * FROM tournament_operations WHERE tournament_id = ? ORDER BY created_at DESC",
    )
    .bind(tournament_id.to_string())
    .fetch_all(pool)
    .await
}

async fn get(pool: &SqlitePool, id: &str) -> Result<TournamentOperation> {
    Ok(
        sqlx::query_as("SELECT * FROM tournament_operations WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?,
    )
}

#[derive(BorshDeserialize)]
struct TournamentPrefix {
    id: u64,
    authority: [u8; 32],
    _name: String,
    _entry_fee: u64,
    _platform_fee: u64,
    _prize_pool: u64,
    capacity: u16,
    _player_count: u16,
    registered: u16,
    status: u8,
}

#[derive(Clone)]
pub struct CancellationService {
    pub store: TournamentStore,
    pub rpc_url: String,
    pub program_id: Pubkey,
    pub authority: Arc<Keypair>,
    pub host_treasury: Pubkey,
}

impl CancellationService {
    pub async fn cancel(
        &self,
        tournament_id: u64,
        actor: &str,
        reason: &str,
    ) -> Result<TournamentOperation> {
        ensure!(!reason.trim().is_empty(), "Cancellation requires a reason");
        let id = format!("cancel_tournament:{tournament_id}");
        let pool = self.store.pool();
        sqlx::query(
            "INSERT OR IGNORE INTO tournament_operations
            (id,tournament_id,action,actor,reason,status,created_at,updated_at)
            VALUES (?,?,'cancel_tournament',?,?,'requested',unixepoch(),unixepoch())",
        )
        .bind(&id)
        .bind(tournament_id.to_string())
        .bind(actor)
        .bind(reason)
        .execute(pool)
        .await?;
        let operation = get(pool, &id).await?;
        if matches!(
            operation.status.as_str(),
            "resolved" | "failed" | "needs_admin_review"
        ) {
            return Ok(operation);
        }
        let claimed = sqlx::query(
            "UPDATE tournament_operations SET lease_until=unixepoch()+180
            WHERE id=? AND lease_until < unixepoch()",
        )
        .bind(&id)
        .execute(pool)
        .await?
        .rows_affected();
        if claimed == 0 {
            return get(pool, &id).await;
        }
        let result = self.execute(tournament_id, &operation).await;
        match result {
            Ok((status, note)) => {
                sqlx::query("UPDATE tournament_operations SET status=?,last_error=?,lease_until=0,updated_at=unixepoch() WHERE id=?")
                    .bind(status).bind(note).bind(&id).execute(pool).await?;
            }
            Err(error) => {
                // A signed transaction may already have landed, even when send
                // returned an error. Keep its signature for chain reconciliation.
                tracing::warn!(event="tournament_cancel_pending", tournament_id, operation=%id, "Cancellation requires reconciliation");
                sqlx::query("UPDATE tournament_operations SET status='pending_reconciliation',last_error=?,lease_until=0,updated_at=unixepoch() WHERE id=?")
                    .bind(error.to_string()).bind(&id).execute(pool).await?;
            }
        }
        get(pool, &id).await
    }

    async fn execute(&self, tournament_id: u64, operation: &TournamentOperation) -> Result<Step> {
        let record = self
            .store
            .get(tournament_id)
            .await
            .context("Tournament record unavailable")?;
        if let Some(signature) = &operation.signature {
            let sig = Signature::from_str(signature)?;
            let service = self.clone();
            let chain_result = tokio::task::spawn_blocking(move || -> Result<Option<bool>> {
                let rpc = make_rpc(&service.rpc_url)?;
                let statuses = rpc.get_signature_statuses_with_history(&[sig])?;
                let Some(status) = statuses.value.first().and_then(Option::as_ref) else {
                    return Ok(None);
                };
                if status.err.is_some() {
                    return Ok(Some(false));
                }
                // Fetch at confirmed commitment; processed status alone is insufficient.
                let tx = rpc.get_transaction_with_config(&sig, transaction_fetch_config())?;
                ensure!(
                    tx.transaction
                        .meta
                        .as_ref()
                        .is_some_and(|m| m.err.is_none()),
                    "Missing successful transaction metadata"
                );
                let chain = service.read_chain(tournament_id)?.ok_or_else(|| {
                    anyhow!("Cancellation landed but the tournament account is gone")
                })?;
                ensure!(
                    chain.status == 4,
                    "Cancellation landed but tournament is not Cancelled"
                );
                Ok(Some(true))
            })
            .await??;
            return match chain_result {
                Some(true) => {
                    self.store
                        .update_checked(tournament_id, |t| {
                            t.status = TournamentStatus::Cancelled;
                            t.prize_pool = 0;
                        })
                        .await?;
                    ensure!(
                        self.store
                            .record_transaction(TournamentTransaction {
                                tournament_id,
                                signature: signature.clone(),
                                operation: "cancel_tournament".into(),
                                status: "confirmed".into(),
                                retry_count: 0,
                                last_error: None,
                                next_retry_at: None,
                                created_at: chrono::Utc::now().timestamp(),
                            })
                            .await,
                        "Could not persist refund evidence"
                    );
                    Ok(("resolved", None))
                }
                Some(false) => Ok(("failed", None)),
                None => {
                    let sent_at = operation.submitted_at.unwrap_or(operation.updated_at);
                    if chrono::Utc::now().timestamp() - sent_at < UNLANDED_RESEND_SECS {
                        return Ok(("pending_reconciliation", None));
                    }
                    // The transaction never landed and now cannot: forget it, so the
                    // next pass builds and sends a fresh one.
                    sqlx::query("UPDATE tournament_operations SET signature=NULL,submitted_at=NULL WHERE id=?")
                        .bind(&operation.id)
                        .execute(self.store.pool())
                        .await?;
                    Ok((
                        "pending_reconciliation",
                        Some(
                            "The cancellation transaction never landed; it will be sent again"
                                .into(),
                        ),
                    ))
                }
            };
        }
        let service = self.clone();
        let roster = record.clone();
        let tx = tokio::task::spawn_blocking(move || -> Result<Option<Transaction>> {
            let record = roster;
            let Some(chain) = service.read_chain(tournament_id)? else {
                return Ok(None);
            };
            ensure!(chain.status <= 1, "Tournament is terminal on-chain; review its existing evidence");
            ensure!(chain.registered as usize == record.players.len() && chain.capacity == record.max_players,
                "Stored roster differs from chain; reconcile registration before cancelling");
            ensure!(service.host_treasury == service.authority.pubkey(), "Host treasury signer unavailable");
            let players = record.players.iter().map(|p| Pubkey::from_str(p)).collect::<std::result::Result<Vec<_>, _>>()?;
            let rpc = make_rpc(&service.rpc_url)?;
            // A funded USDC prize goes back to its sponsor, whose token account may need creating.
            let ledger = fetch_prize_ledger(&rpc, &service.program_id, tournament_id)
                .map_err(|e| anyhow::anyhow!("Could not read the tournament's prize: {e}"))?;
            let refund = ledger
                .usdc_prize_mint
                .filter(|_| ledger.usdc_prize_funded)
                .map(|mint| (mint, ledger.usdc_refund_recipient()));
            // Entry fees in USDC go back to each player's account, which may need creating.
            let usdc_entry_fee = ledger.has_usdc_entry_fee();
            if usdc_entry_fee {
                let mut owners = players.clone();
                owners.push(service.host_treasury);
                crate::signing::solana::usdc_accounts::ensure_usdc_accounts(
                    &rpc, service.authority.as_ref(), &owners)?;
            }
            let mut ixs = Vec::with_capacity(2);
            if let Some((mint, sponsor)) = refund {
                ixs.push(create_associated_token_account_idempotent_ix(
                    &service.authority.pubkey(), &sponsor, &mint));
            }
            ixs.push(cancel_tournament_ix(&service.program_id, tournament_id, record.max_players,
                &service.authority.pubkey(), &service.host_treasury, &players,
                refund.as_ref().map(|(mint, sponsor)| (mint, sponsor)), usdc_entry_fee));
            let tx = Transaction::new_signed_with_payer(&ixs, Some(&service.authority.pubkey()),
                &[service.authority.as_ref()], rpc.get_latest_blockhash()?);
            ensure!(bincode::serialized_size(&tx)? <= 1232, "Cancellation exceeds legacy transaction capacity; batch refund support is required");
            let simulation = rpc.simulate_sdk_transaction(&tx)?;
            ensure!(simulation.value.err.is_none(), "Cancellation simulation rejected: {:?}", simulation.value.err);
            Ok(Some(tx))
        }).await??;
        let Some(tx) = tx else {
            return self
                .cancel_without_chain_account(tournament_id, &record)
                .await;
        };
        let signature = tx.signatures[0].to_string();
        sqlx::query("UPDATE tournament_operations SET signature=?,status='submitted',submitted_at=unixepoch(),updated_at=unixepoch() WHERE id=?")
            .bind(&signature).bind(&operation.id).execute(self.store.pool()).await?;
        let rpc_url = self.rpc_url.clone();
        tokio::task::spawn_blocking(move || make_rpc(&rpc_url)?.send_sdk_transaction(&tx))
            .await??;
        Ok(("pending_reconciliation", None))
    }

    /// The program has no account for a tournament this server still lists: it was
    /// made under an earlier program deployment, or its account was closed. There is
    /// nothing on-chain to cancel. With nothing to give back it is cancelled here;
    /// otherwise an admin decides, since only they can find out who is owed what.
    async fn cancel_without_chain_account(
        &self,
        tournament_id: u64,
        record: &TournamentRecord,
    ) -> Result<Step> {
        match without_chain_account(record) {
            MissingAccount::CancelHere => {
                self.store
                    .update_checked(tournament_id, |t| t.status = TournamentStatus::Cancelled)
                    .await?;
                tracing::info!(
                    event = "tournament_cancelled_off_chain",
                    tournament_id,
                    "No on-chain account and nothing to refund; cancelled without a transaction"
                );
                Ok((
                    "resolved",
                    Some("Cancelled without a transaction: the program has no account for this tournament and nothing needed refunding".into()),
                ))
            }
            MissingAccount::Review(why) => {
                tracing::warn!(event = "tournament_cancel_needs_review", tournament_id, %why);
                Ok(("needs_admin_review", Some(why)))
            }
        }
    }

    /// The tournament's on-chain account, or `None` when the program holds none.
    fn read_chain(&self, tournament_id: u64) -> Result<Option<TournamentPrefix>> {
        let pda = Pubkey::find_program_address(
            &[b"tournament", &tournament_id.to_le_bytes()],
            &self.program_id,
        )
        .0;
        // At confirmed commitment: a stored tournament was confirmed on-chain before
        // it was stored, so an account missing here is not one still landing.
        let Some(account) = make_rpc(&self.rpc_url)?
            .get_account_with_commitment(
                &pda,
                solana_commitment_config::CommitmentConfig::confirmed(),
            )?
            .value
        else {
            return Ok(None);
        };
        ensure!(
            account.owner == self.program_id,
            "Tournament account has wrong owner"
        );
        let discriminator = Sha256::digest(b"account:Tournament");
        ensure!(
            account.data.get(..8) == Some(&discriminator[..8]),
            "Invalid tournament discriminator"
        );
        let prefix = TournamentPrefix::deserialize(&mut &account.data[8..])?;
        ensure!(
            prefix.id == tournament_id && prefix.authority == self.authority.pubkey().to_bytes(),
            "Wrong tournament identity or authority"
        );
        Ok(Some(prefix))
    }

    pub async fn reconcile_pending(&self) -> Result<()> {
        let ids: Vec<String> = sqlx::query_scalar("SELECT tournament_id FROM tournament_operations
            WHERE action='cancel_tournament' AND status IN ('requested','submitted','pending_reconciliation')
            AND lease_until < unixepoch() ORDER BY updated_at LIMIT 20")
            .fetch_all(self.store.pool()).await?;
        for id in ids {
            let id = id
                .parse()
                .map_err(|_| anyhow!("Invalid operation tournament ID"))?;
            self.cancel(id, "reconciler", "Resume persisted cancellation")
                .await?;
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum MissingAccount {
    CancelHere,
    Review(String),
}

/// What to do with a tournament the program holds no account for.
fn without_chain_account(record: &TournamentRecord) -> MissingAccount {
    if !record.players.is_empty() {
        return MissingAccount::Review(format!(
            "The program has no account for this tournament, but {} player(s) are registered here. \
             Check whether anyone paid an entry fee before closing it.",
            record.players.len()
        ));
    }
    if record.prize_pool > 0 {
        return MissingAccount::Review(
            "The program has no account for this tournament, but it records a prize pool. \
             Check where that money is before closing it."
                .into(),
        );
    }
    if record.usdc_mint.is_some() {
        return MissingAccount::Review(
            "The program has no account for this tournament, but it has a USDC prize. \
             Check its prize account before closing it."
                .into(),
        );
    }
    MissingAccount::CancelHere
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_tournament_without_an_account_is_cancelled_here() {
        let record = TournamentRecord::new(1, "orphan", 0);
        assert_eq!(without_chain_account(&record), MissingAccount::CancelHere);
    }

    #[test]
    fn anything_someone_may_be_owed_goes_to_an_admin() {
        let mut players = TournamentRecord::new(1, "t", 0);
        players.players.push("wallet".into());
        let mut pool = TournamentRecord::new(2, "t", 0);
        pool.prize_pool = 1;
        let mut usdc = TournamentRecord::new(3, "t", 0);
        usdc.usdc_mint = Some("mint".into());
        for record in [players, pool, usdc] {
            assert!(matches!(
                without_chain_account(&record),
                MissingAccount::Review(_)
            ));
        }
    }

    /// A JSON-RPC endpoint that holds no accounts.
    async fn rpc_without_accounts() -> Result<String> {
        use axum::{routing::post, Json, Router};
        async fn answer(Json(request): Json<serde_json::Value>) -> Json<serde_json::Value> {
            Json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": request["id"],
                "result": { "context": { "slot": 1 }, "value": null },
            }))
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        tokio::spawn(async move {
            let _ = axum::serve(listener, Router::new().route("/", post(answer))).await;
        });
        Ok(url)
    }

    async fn service_with(rpc_url: String) -> Result<CancellationService> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        crate::infrastructure::migrate_session_db(&pool).await?;
        Ok(CancellationService {
            store: TournamentStore::new(pool).await?,
            rpc_url,
            program_id: Pubkey::new_unique(),
            authority: Arc::new(Keypair::new()),
            host_treasury: Pubkey::new_unique(),
        })
    }

    #[tokio::test]
    async fn an_orphaned_tournament_cancels_without_retrying_forever() -> Result<()> {
        let service = service_with(rpc_without_accounts().await?).await?;
        service
            .store
            .create_checked(TournamentRecord::new(7, "orphan", 0))
            .await?;

        let operation = service
            .cancel(7, "tino", "Owner requested tournament cancellation")
            .await?;
        assert_eq!(operation.status, "resolved");
        let tournament = service
            .store
            .get(7)
            .await
            .ok_or_else(|| anyhow!("tournament gone"))?;
        assert_eq!(tournament.status, TournamentStatus::Cancelled);
        // The reconciler has nothing left to retry.
        service.reconcile_pending().await?;
        assert_eq!(
            get(service.store.pool(), "cancel_tournament:7")
                .await?
                .status,
            "resolved"
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_orphan_with_players_waits_for_an_admin() -> Result<()> {
        let service = service_with(rpc_without_accounts().await?).await?;
        let mut record = TournamentRecord::new(8, "orphan", 1_000);
        record.players.push(Pubkey::new_unique().to_string());
        service.store.create_checked(record).await?;

        let operation = service
            .cancel(8, "tino", "Owner requested tournament cancellation")
            .await?;
        assert_eq!(operation.status, "needs_admin_review");
        assert!(operation
            .last_error
            .is_some_and(|why| why.contains("1 player")));
        let tournament = service
            .store
            .get(8)
            .await
            .ok_or_else(|| anyhow!("tournament gone"))?;
        assert_eq!(tournament.status, TournamentStatus::Registration);
        Ok(())
    }
}
