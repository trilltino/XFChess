//! Links between wallets that may belong to one person: the same device, the same network,
//! or money from one wallet to the other.
//!
//! A link alone never bans anyone, because families and chess clubs share devices and
//! connections. A strong link (the same device, or one wallet funded the other) stops the
//! two wallets playing each other for money or entering the same event, and opens a case
//! when they meet anyway. Weak links (the same network, the same funder) are only shown on
//! cases: a home network or an exchange funds many honest players.
//!
//! Devices and networks are stored as keyed hashes, never as the raw value.

use std::collections::BTreeSet;
use std::net::IpAddr;

use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// Both wallets claimed a seat from the same device.
    SameDevice,
    /// One wallet's first money came from the other.
    Funded,
    /// Both played from the same network (a /24 for IPv4, a /48 for IPv6).
    SameNetwork,
    /// Both got their first money from the same third wallet.
    SameFunder,
}

impl LinkKind {
    /// Whether this link keeps the two wallets apart where money is at stake.
    pub fn strong(self) -> bool {
        matches!(self, Self::SameDevice | Self::Funded)
    }
}

const DEVICE: &str = "device";
const NETWORK: &str = "network";
const FUNDER: &str = "funder";

fn signal_secret() -> String {
    let secret = std::env::var("JWT_SECRET").unwrap_or_default();
    format!("xfchess-wallet-signal|{secret}")
}

/// The stored form of a device id or network: a hash keyed with the server's secret.
fn keyed(kind: &str, value: &str) -> String {
    let mut h = Sha256::new();
    h.update(signal_secret().as_bytes());
    h.update([0]);
    h.update(kind.as_bytes());
    h.update([0]);
    h.update(value.as_bytes());
    hex::encode(&h.finalize()[..16])
}

/// The network an address belongs to: its /24 for IPv4, its /48 for IPv6.
pub fn network_of(ip: &str) -> Option<String> {
    match ip.trim().parse::<IpAddr>().ok()? {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            Some(format!("{a}.{b}.{c}.0/24"))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                let [a, b, c, _] = v4.octets();
                return Some(format!("{a}.{b}.{c}.0/24"));
            }
            let s = v6.segments();
            Some(format!("{:x}:{:x}:{:x}::/48", s[0], s[1], s[2]))
        }
    }
}

async fn record(pool: &SqlitePool, wallet: &str, kind: &str, value: &str) {
    if let Err(e) = sqlx::query(
        "INSERT INTO wallet_signals (wallet, kind, value) VALUES (?, ?, ?)
         ON CONFLICT(wallet, kind, value) DO UPDATE SET last_seen = strftime('%s','now')",
    )
    .bind(wallet)
    .bind(kind)
    .bind(value)
    .execute(pool)
    .await
    {
        tracing::warn!("[linkage] could not record a {kind} for {wallet}: {e}");
    }
}

/// Records the device a wallet played from (the seat claim's device id).
pub async fn record_device(pool: &SqlitePool, wallet: &str, device_id: &str) {
    if !device_id.is_empty() {
        record(pool, wallet, DEVICE, &keyed(DEVICE, device_id)).await;
    }
}

/// Records the network of the address a wallet's request came from.
pub async fn record_network(pool: &SqlitePool, wallet: &str, ip: &str) {
    if let Some(net) = network_of(ip) {
        record(pool, wallet, NETWORK, &keyed(NETWORK, &net)).await;
    }
}

/// Records the wallet that first sent `wallet` money.
pub async fn record_funder(pool: &SqlitePool, wallet: &str, funder: &str) {
    record(pool, wallet, FUNDER, funder).await;
}

async fn values(pool: &SqlitePool, wallet: &str, kind: &str) -> Result<Vec<String>, sqlx::Error> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT value FROM wallet_signals WHERE wallet = ? AND kind = ?")
            .bind(wallet)
            .bind(kind)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(v,)| v).collect())
}

/// How `a` and `b` are linked, strongest first; empty when they are not.
pub async fn links(pool: &SqlitePool, a: &str, b: &str) -> Result<Vec<LinkKind>, sqlx::Error> {
    if a == b {
        return Ok(Vec::new());
    }
    let mut found = BTreeSet::new();
    let shared = |x: &[String], y: &[String]| x.iter().any(|v| y.contains(v));

    if shared(
        &values(pool, a, DEVICE).await?,
        &values(pool, b, DEVICE).await?,
    ) {
        found.insert(LinkKind::SameDevice);
    }
    let (fa, fb) = (
        values(pool, a, FUNDER).await?,
        values(pool, b, FUNDER).await?,
    );
    if fa.iter().any(|f| f == b) || fb.iter().any(|f| f == a) {
        found.insert(LinkKind::Funded);
    }
    if shared(&fa, &fb) {
        found.insert(LinkKind::SameFunder);
    }
    if shared(
        &values(pool, a, NETWORK).await?,
        &values(pool, b, NETWORK).await?,
    ) {
        found.insert(LinkKind::SameNetwork);
    }
    Ok(found.into_iter().collect())
}

/// Whether `a` and `b` are strongly linked.
pub async fn strongly_linked(pool: &SqlitePool, a: &str, b: &str) -> Result<bool, sqlx::Error> {
    Ok(links(pool, a, b).await?.into_iter().any(LinkKind::strong))
}

/// Strongly linked pairs among `wallets`, each pair once.
pub async fn strong_pairs(
    pool: &SqlitePool,
    wallets: &[String],
) -> Result<Vec<(String, String, Vec<LinkKind>)>, sqlx::Error> {
    let mut out = Vec::new();
    for (i, a) in wallets.iter().enumerate() {
        for b in &wallets[i + 1..] {
            let kinds = links(pool, a, b).await?;
            if kinds.iter().any(|k| k.strong()) {
                out.push((a.clone(), b.clone(), kinds));
            }
        }
    }
    Ok(out)
}

/// Whether the wallet is barred from wagers over the new-wallet limit by an earlier
/// decision (`account_linkage.hard_blocked`).
pub async fn is_hard_blocked(pool: &SqlitePool, wallet: &str) -> Result<bool, sqlx::Error> {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM account_linkage WHERE wallet = ? AND hard_blocked != 0",
    )
    .bind(wallet)
    .fetch_one(pool)
    .await?;
    Ok(n > 0)
}

/// The wallet that sent `wallet` its first money, from that transaction's balances: the
/// account whose balance fell most while `wallet`'s went up from nothing. `keys` are the
/// transaction's accounts in balance order.
pub fn first_funder(keys: &[String], pre: &[u64], post: &[u64], wallet: &str) -> Option<String> {
    let w = keys.iter().position(|k| k == wallet)?;
    if *pre.get(w)? != 0 || *post.get(w)? == 0 {
        return None;
    }
    keys.iter()
        .enumerate()
        .filter(|(i, _)| *i != w)
        .filter_map(|(i, k)| {
            let fell = pre.get(i)?.checked_sub(*post.get(i)?)?;
            (fell > 0).then_some((fell, k))
        })
        .max_by_key(|(fell, _)| *fell)
        .map(|(_, k)| k.clone())
}

/// Pages of history searched backwards for a wallet's first transaction. A wallet with
/// more is old and busy, and its funder is not looked for.
const FUNDER_PAGES: usize = 3;

/// Looks up on chain who first funded `wallet`. `Ok(None)` means there is no answer to
/// find (no history, too much history, or the first transaction did not fund it).
pub fn lookup_funder(
    rpc: &solana_client::rpc_client::RpcClient,
    wallet: &str,
) -> anyhow::Result<Option<String>> {
    use solana_client::rpc_client::GetConfirmedSignaturesForAddress2Config;
    use solana_commitment_config::CommitmentConfig;
    use std::str::FromStr;

    let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet)?;
    let mut before = None;
    let mut oldest = None;
    let mut reached_first = false;
    for _ in 0..FUNDER_PAGES {
        let page = rpc.get_signatures_for_address_with_config(
            &pubkey,
            GetConfirmedSignaturesForAddress2Config {
                before,
                until: None,
                limit: Some(1000),
                commitment: Some(CommitmentConfig::confirmed()),
            },
        )?;
        if let Some(last) = page.last() {
            let sig = solana_sdk::signature::Signature::from_str(&last.signature)?;
            oldest = Some(sig);
            before = Some(sig);
        }
        if page.len() < 1000 {
            reached_first = true;
            break;
        }
    }
    let (true, Some(sig)) = (reached_first, oldest) else {
        return Ok(None);
    };
    let tx = crate::signing::solana::transaction_fetch::fetch_transaction_v1_aware(rpc, &sig)?;
    let Some(meta) = tx.confirmed.transaction.meta.as_ref() else {
        return Ok(None);
    };
    let mut keys: Vec<String> = tx
        .static_account_keys
        .iter()
        .map(|k| k.to_string())
        .collect();
    keys.extend(tx.loaded_writable_accounts.iter().cloned());
    keys.extend(tx.loaded_readonly_accounts.iter().cloned());
    Ok(first_funder(
        &keys,
        &meta.pre_balances,
        &meta.post_balances,
        wallet,
    ))
}

/// Wallets that played but whose funder was never looked up, or whose lookup failed.
pub async fn wallets_without_funder(
    pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<String>, sqlx::Error> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT DISTINCT s.wallet FROM wallet_signals s
         LEFT JOIN funder_lookups f ON f.wallet = s.wallet
         WHERE s.kind != 'funder'
           AND (f.wallet IS NULL OR (f.outcome = 'failed' AND f.attempts < 5))
         LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(w,)| w).collect())
}

pub async fn record_lookup(pool: &SqlitePool, wallet: &str, outcome: &str) {
    let now = chrono::Utc::now().timestamp();
    if let Err(e) = sqlx::query(
        "INSERT INTO funder_lookups (wallet, outcome, attempts, looked_at) VALUES (?, ?, 1, ?)
         ON CONFLICT(wallet) DO UPDATE SET outcome = excluded.outcome,
             attempts = funder_lookups.attempts + 1, looked_at = excluded.looked_at",
    )
    .bind(wallet)
    .bind(outcome)
    .bind(now)
    .execute(pool)
    .await
    {
        tracing::warn!("[linkage] could not record the funder lookup for {wallet}: {e}");
    }
}

/// Looks up the first funder of wallets that played, a few at a time, every few minutes.
pub fn spawn_funder_lookups(pool: SqlitePool, rpc_url: String) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(120));
        loop {
            tick.tick().await;
            let wallets = match wallets_without_funder(&pool, 10).await {
                Ok(w) => w,
                Err(e) => {
                    tracing::warn!("[linkage] funder lookup list failed: {e}");
                    continue;
                }
            };
            for wallet in wallets {
                let url = rpc_url.clone();
                let w = wallet.clone();
                let found = tokio::task::spawn_blocking(move || {
                    let rpc = crate::signing::solana::make_rpc(&url)?;
                    lookup_funder(&rpc, &w)
                })
                .await;
                match found {
                    Ok(Ok(Some(funder))) => {
                        record_funder(&pool, &wallet, &funder).await;
                        record_lookup(&pool, &wallet, "found").await;
                    }
                    Ok(Ok(None)) => record_lookup(&pool, &wallet, "none").await,
                    Ok(Err(e)) => {
                        tracing::debug!(
                            "[linkage] funder lookup for {wallet} failed: {}",
                            crate::signing::solana::redact_urls_in(&e.to_string())
                        );
                        record_lookup(&pool, &wallet, "failed").await;
                    }
                    Err(e) => tracing::warn!("[linkage] funder lookup task failed: {e}"),
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> anyhow::Result<SqlitePool> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        crate::infrastructure::database::migrate_session_db(&pool).await?;
        Ok(pool)
    }

    #[test]
    fn networks_group_addresses_without_keeping_them() {
        assert_eq!(network_of("81.2.69.160").as_deref(), Some("81.2.69.0/24"));
        assert_eq!(network_of("81.2.69.7"), network_of("81.2.69.160"));
        assert_ne!(network_of("81.2.70.7"), network_of("81.2.69.160"));
        assert_eq!(
            network_of("2001:db8:abcd:12::1").as_deref(),
            Some("2001:db8:abcd::/48")
        );
        assert_eq!(network_of("::ffff:81.2.69.7"), network_of("81.2.69.1"));
        assert_eq!(network_of("unknown-peer"), None);
        assert_ne!(keyed(NETWORK, "81.2.69.0/24"), "81.2.69.0/24");
    }

    #[test]
    fn the_funder_is_who_paid_for_the_first_money() {
        let keys: Vec<String> = ["payer", "new", "system"].map(String::from).to_vec();
        assert_eq!(
            first_funder(&keys, &[10_000, 0, 1], &[4_995, 5_000, 1], "new").as_deref(),
            Some("payer")
        );
        // A wallet that already had money: not its first funding.
        assert_eq!(
            first_funder(&keys, &[10_000, 7, 1], &[4_995, 5_007, 1], "new"),
            None
        );
        assert_eq!(
            first_funder(&keys, &[10_000, 0, 1], &[4_995, 5_000, 1], "other"),
            None
        );
    }

    #[tokio::test]
    async fn a_shared_device_or_money_between_them_is_a_strong_link() -> anyhow::Result<()> {
        let pool = pool().await?;
        record_network(&pool, "A", "81.2.69.10").await;
        record_network(&pool, "B", "81.2.69.20").await;
        assert_eq!(links(&pool, "A", "B").await?, vec![LinkKind::SameNetwork]);
        assert!(
            !strongly_linked(&pool, "A", "B").await?,
            "a shared network is weak"
        );

        record_funder(&pool, "A", "EXCHANGE").await;
        record_funder(&pool, "B", "EXCHANGE").await;
        assert!(
            !strongly_linked(&pool, "A", "B").await?,
            "a shared funder is weak"
        );

        record_device(&pool, "A", "device-1").await;
        record_device(&pool, "B", "device-1").await;
        assert!(strongly_linked(&pool, "A", "B").await?);

        record_funder(&pool, "C", "A").await;
        assert_eq!(links(&pool, "C", "A").await?, vec![LinkKind::Funded]);
        assert_eq!(
            strong_pairs(&pool, &["A".into(), "B".into(), "C".into(), "D".into()])
                .await?
                .into_iter()
                .map(|(a, b, _)| (a, b))
                .collect::<Vec<_>>(),
            vec![("A".into(), "B".into()), ("A".into(), "C".into())]
        );
        assert!(links(&pool, "A", "A").await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn wallets_that_played_get_one_funder_lookup() -> anyhow::Result<()> {
        let pool = pool().await?;
        record_network(&pool, "A", "81.2.69.10").await;
        record_device(&pool, "B", "d").await;
        assert_eq!(wallets_without_funder(&pool, 10).await?.len(), 2);
        record_lookup(&pool, "A", "none").await;
        record_lookup(&pool, "B", "failed").await;
        assert_eq!(
            wallets_without_funder(&pool, 10).await?,
            vec!["B".to_string()]
        );
        for _ in 0..4 {
            record_lookup(&pool, "B", "failed").await;
        }
        assert!(wallets_without_funder(&pool, 10).await?.is_empty());
        Ok(())
    }
}
