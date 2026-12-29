//! "Seeker" owner badge: does a wallet hold a Seeker Genesis Token (SGT) on mainnet?
//!
//! Cosmetic only. Nothing about money, eligibility or age may depend on it.
//!
//! An SGT is a Token-2022 mint whose `TokenGroupMember` group and `MetadataPointer`
//! address are both [`SGT_GROUP`]; the method follows
//! `solana-mobile/skr-js`, `packages/skr-genesis-token`. The caller must pass a wallet
//! the server has proven by signature. Every failure answers "no badge".

use std::collections::BTreeSet;
use std::str::FromStr;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde_json::{json, Value};
use solana_sdk::pubkey::Pubkey;
use sqlx::SqlitePool;

const SGT_GROUP: Pubkey = Pubkey::from_str_const("GT22s89nU4iWFkNXj1Bw6uYhJJWDRPpShHt4Bk8f99Te");
const TOKEN_2022: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
const PUBLIC_MAINNET_RPC: &str = "https://api.mainnet-beta.solana.com";

/// How long an answer is reused. A token moved to another wallet moves its badge as
/// soon as that wallet is checked, without waiting for this.
const OWNER_TTL_MS: i64 = 60 * 60 * 1000;
const NON_OWNER_TTL_MS: i64 = 10 * 60 * 1000;
const RPC_TIMEOUT: Duration = Duration::from_secs(8);
/// Most accounts one `getMultipleAccounts` request accepts.
const MINTS_PER_BATCH: usize = 100;
/// Bounds the RPC work one wallet full of spam tokens can cause.
const MAX_MINTS: usize = 1000;

/// Offset of the account type byte in a Token-2022 account with extensions.
const ACCOUNT_TYPE_OFFSET: usize = 165;
const ACCOUNT_TYPE_MINT: u8 = 1;
const EXT_METADATA_POINTER: u16 = 18;
const EXT_TOKEN_GROUP_MEMBER: u16 = 23;

/// Whether raw Token-2022 mint data describes a Seeker Genesis Token.
fn is_sgt_mint(data: &[u8]) -> bool {
    if data.get(ACCOUNT_TYPE_OFFSET) != Some(&ACCOUNT_TYPE_MINT) {
        return false;
    }
    let group = SGT_GROUP.to_bytes();
    let (mut pointer_ok, mut member_ok) = (false, false);
    let mut rest = &data[ACCOUNT_TYPE_OFFSET + 1..];
    // TLV entries: u16 type, u16 length, value.
    while let Some((header, body)) = rest.split_first_chunk::<4>() {
        let kind = u16::from_le_bytes([header[0], header[1]]);
        let len = usize::from(u16::from_le_bytes([header[2], header[3]]));
        if kind == 0 || len > body.len() {
            break;
        }
        let (value, tail) = body.split_at(len);
        match (kind, len) {
            // authority, metadata address
            (EXT_METADATA_POINTER, 64) => pointer_ok = value[32..64] == group,
            // mint, group, member number
            (EXT_TOKEN_GROUP_MEMBER, 72) => member_ok = value[32..64] == group,
            _ => {}
        }
        rest = tail;
    }
    pointer_ok && member_ok
}

async fn rpc(
    client: &reqwest::Client,
    url: &str,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    // `without_url`: the RPC URL may carry an API key and must not reach the logs.
    let mut reply: Value = client
        .post(url)
        .json(&body)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| format!("{method}: {}", e.without_url()))?
        .json()
        .await
        .map_err(|e| format!("{method}: {}", e.without_url()))?;
    match reply.pointer_mut("/result/value") {
        Some(value) => Ok(value.take()),
        None => Err(format!("{method}: no result")),
    }
}

/// The SGT mints `wallet` holds with a non-zero balance.
async fn held_sgt_mints(url: &str, wallet: &str) -> Result<Vec<String>, String> {
    let client = reqwest::Client::builder()
        .timeout(RPC_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;

    let accounts = rpc(
        &client,
        url,
        "getTokenAccountsByOwner",
        json!([wallet, { "programId": TOKEN_2022 },
               { "encoding": "jsonParsed", "commitment": "finalized" }]),
    )
    .await?;
    let mut mints = BTreeSet::new();
    for account in accounts.as_array().ok_or("token accounts: not a list")? {
        let info = &account["account"]["data"]["parsed"]["info"];
        let (Some(mint), Some(amount)) = (
            info["mint"].as_str(),
            info["tokenAmount"]["amount"].as_str(),
        ) else {
            return Err("token accounts: unexpected shape".into());
        };
        // An SGT is an NFT, so anything with decimals is not worth fetching.
        if amount != "0" && info["tokenAmount"]["decimals"].as_u64().unwrap_or(0) == 0 {
            mints.insert(mint.to_string());
        }
    }

    let mints: Vec<String> = mints.into_iter().take(MAX_MINTS).collect();
    let mut held = Vec::new();
    for batch in mints.chunks(MINTS_PER_BATCH) {
        let infos = rpc(
            &client,
            url,
            "getMultipleAccounts",
            json!([batch, { "encoding": "base64", "commitment": "finalized" }]),
        )
        .await?;
        let infos = infos.as_array().ok_or("mints: not a list")?;
        for (mint, info) in batch.iter().zip(infos) {
            let is_sgt = info["owner"].as_str() == Some(TOKEN_2022)
                && info["data"][0]
                    .as_str()
                    .and_then(|data| STANDARD.decode(data).ok())
                    .is_some_and(|data| is_sgt_mint(&data));
            if is_sgt {
                held.push(mint.clone());
            }
        }
    }
    Ok(held)
}

/// Records what a chain read started at `read_at` found, and answers whether `wallet`
/// gets the badge. Another wallet's row for a held token is cleared, unless it comes
/// from a later read.
async fn record(
    pool: &SqlitePool,
    wallet: &str,
    held: &[String],
    read_at: i64,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut badge_mint = None;
    for mint in held {
        let newer: Option<i64> = sqlx::query_scalar(
            "SELECT checked_at FROM seeker_badges \
             WHERE sgt_mint = ? AND wallet <> ? AND checked_at > ?",
        )
        .bind(mint)
        .bind(wallet)
        .bind(read_at)
        .fetch_optional(&mut *tx)
        .await?;
        if newer.is_some() {
            continue;
        }
        sqlx::query(
            "UPDATE seeker_badges SET sgt_mint = NULL, checked_at = 0 \
             WHERE sgt_mint = ? AND wallet <> ?",
        )
        .bind(mint)
        .bind(wallet)
        .execute(&mut *tx)
        .await?;
        badge_mint.get_or_insert(mint);
    }
    sqlx::query(
        "INSERT INTO seeker_badges (wallet, sgt_mint, checked_at) VALUES (?, ?, ?) \
         ON CONFLICT(wallet) DO UPDATE SET sgt_mint = excluded.sgt_mint, \
         checked_at = excluded.checked_at",
    )
    .bind(wallet)
    .bind(badge_mint)
    .bind(read_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(badge_mint.is_some())
}

async fn check_at(
    pool: &SqlitePool,
    rpc_url: &str,
    wallet: &str,
    now: i64,
) -> Result<bool, String> {
    let cached: Option<(Option<String>, i64)> =
        sqlx::query_as("SELECT sgt_mint, checked_at FROM seeker_badges WHERE wallet = ?")
            .bind(wallet)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?;
    if let Some((mint, checked_at)) = cached {
        let ttl = if mint.is_some() {
            OWNER_TTL_MS
        } else {
            NON_OWNER_TTL_MS
        };
        if now.saturating_sub(checked_at) < ttl {
            return Ok(mint.is_some());
        }
    }
    let held = held_sgt_mints(rpc_url, wallet).await?;
    record(pool, wallet, &held, now)
        .await
        .map_err(|e| e.to_string())
}

/// Whether the signature-proven `wallet` gets the Seeker badge. `mainnet_rpc_url` is
/// `SOLANA_MAINNET_RPC_URL`; without it the public endpoint is used. A subject that is
/// not a wallet (an email-only account) never does.
pub async fn has_badge(pool: &SqlitePool, mainnet_rpc_url: Option<&str>, wallet: &str) -> bool {
    if Pubkey::from_str(wallet).is_err() {
        return false;
    }
    let url = mainnet_rpc_url
        .filter(|url| !url.is_empty())
        .unwrap_or(PUBLIC_MAINNET_RPC);
    let now = chrono::Utc::now().timestamp_millis();
    check_at(pool, url, wallet, now)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!("[seeker] check failed, showing no badge: {error}");
            false
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;
    use wiremock::matchers::body_partial_json;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn mint_data(group: Pubkey, pointer: Pubkey) -> Vec<u8> {
        let mut data = vec![0; ACCOUNT_TYPE_OFFSET];
        data.push(ACCOUNT_TYPE_MINT);
        let mut extension = |kind: u16, value: Vec<u8>| {
            data.extend(kind.to_le_bytes());
            data.extend((value.len() as u16).to_le_bytes());
            data.extend(value);
        };
        extension(EXT_METADATA_POINTER, [[0; 32], pointer.to_bytes()].concat());
        let mut member = [[0; 32], group.to_bytes()].concat();
        member.extend(7u64.to_le_bytes());
        extension(EXT_TOKEN_GROUP_MEMBER, member);
        data
    }

    #[test]
    fn only_a_member_of_the_sgt_group_counts() {
        let other = Pubkey::new_unique();
        assert!(is_sgt_mint(&mint_data(SGT_GROUP, SGT_GROUP)));
        assert!(!is_sgt_mint(&mint_data(other, SGT_GROUP)));
        assert!(!is_sgt_mint(&mint_data(SGT_GROUP, other)));

        let good = mint_data(SGT_GROUP, SGT_GROUP);
        assert!(!is_sgt_mint(&good[..good.len() - 1]), "truncated");
        assert!(!is_sgt_mint(&good[..82]), "mint without extensions");
        assert!(!is_sgt_mint(&[]));
        let mut token_account = good;
        token_account[ACCOUNT_TYPE_OFFSET] = 2;
        assert!(!is_sgt_mint(&token_account));
    }

    async fn db() -> anyhow::Result<SqlitePool> {
        // One connection: each in-memory connection is its own database.
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        crate::infrastructure::database::migrate_session_db(&pool).await?;
        Ok(pool)
    }

    /// An RPC where the wallet holds `amount` of one mint with the given data.
    async fn chain(mint: &str, amount: &str, data: Vec<u8>) -> MockServer {
        let server = MockServer::start().await;
        let accounts = json!([{ "account": { "data": { "parsed": { "info": {
            "mint": mint, "tokenAmount": { "amount": amount, "decimals": 0 }
        }}}}}]);
        let infos = json!([{ "owner": TOKEN_2022, "data": [STANDARD.encode(data), "base64"] }]);
        for (method, value) in [
            ("getTokenAccountsByOwner", accounts),
            ("getMultipleAccounts", infos),
        ] {
            Mock::given(body_partial_json(json!({ "method": method })))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({ "result": { "value": value } })),
                )
                .mount(&server)
                .await;
        }
        server
    }

    const DOWN: &str = "http://127.0.0.1:1";

    #[tokio::test]
    async fn a_holder_is_badged_cached_and_dropped_when_the_cache_expires_offline(
    ) -> anyhow::Result<()> {
        let pool = db().await?;
        let server = chain("mint-a", "1", mint_data(SGT_GROUP, SGT_GROUP)).await;
        let check = |url: String, now| {
            let pool = pool.clone();
            async move { check_at(&pool, &url, "wallet-a", now).await }
        };
        let t = 1_000_000_000;
        assert!(check(server.uri(), t).await.map_err(anyhow::Error::msg)?);
        assert!(check(DOWN.into(), t + 1)
            .await
            .map_err(anyhow::Error::msg)?);
        assert!(check(DOWN.into(), t + OWNER_TTL_MS).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn no_badge_for_an_empty_account_or_a_failing_rpc() -> anyhow::Result<()> {
        let pool = db().await?;
        let server = chain("mint-a", "0", mint_data(SGT_GROUP, SGT_GROUP)).await;
        let held = held_sgt_mints(&server.uri(), "w")
            .await
            .map_err(anyhow::Error::msg)?;
        assert!(held.is_empty());

        let broken = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "error": { "code": -1 } })),
            )
            .mount(&broken)
            .await;
        let wallet = Pubkey::new_unique().to_string();
        assert!(!has_badge(&pool, Some(&broken.uri()), &wallet).await);
        assert!(!has_badge(&pool, Some(DOWN), "email:someone").await);
        Ok(())
    }

    #[tokio::test]
    async fn one_token_badges_one_wallet_at_a_time() -> anyhow::Result<()> {
        let pool = db().await?;
        let mint = vec!["mint-a".to_string()];
        let row = |wallet: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Option<String>>(
                    "SELECT sgt_mint FROM seeker_badges WHERE wallet = ?",
                )
                .bind(wallet)
                .fetch_one(&pool)
                .await
                .context("row")
            }
        };

        assert!(record(&pool, "first", &mint, 100).await?);
        assert!(record(&pool, "second", &mint, 200).await?);
        assert_eq!(row("first").await?, None, "the token moved");
        assert_eq!(row("second").await?.as_deref(), Some("mint-a"));

        // A read that started before the move cannot take the token back.
        assert!(!record(&pool, "first", &mint, 150).await?);
        assert_eq!(row("second").await?.as_deref(), Some("mint-a"));
        Ok(())
    }

    async fn app(mainnet_rpc_url: String) -> anyhow::Result<(axum::Router, String)> {
        use crate::signing::storage::tournament::TournamentStore;
        let name = Pubkey::new_unique();
        let url = |tag: &str| format!("sqlite:file:seeker_{tag}_{name}?mode=memory&cache=shared");
        let pools = crate::infrastructure::initialize_pools(&url("session"), &url("vault")).await?;
        crate::infrastructure::run_migrations(&pools).await?;
        let tournaments = TournamentStore::new(pools.session_pool.clone()).await?;
        let config = crate::signing::SigningConfig {
            port: 0,
            solana_rpc_url: DOWN.into(),
            solana_mainnet_rpc_url: Some(mainnet_rpc_url),
            er_rpc_url: DOWN.into(),
            magic_router_rpc_url: DOWN.into(),
            program_id: "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N".into(),
            jwt_secret: "test-secret-not-for-production".into(),
            identity_encryption_key: "0".repeat(64),
            identity_salt: "0".repeat(64),
            fee_payer_keys: vec![],
            vps_authority_key: None,
            kyc_authority_key: None,
            link_authority_key: None,
            treasury_authority_pubkey: "9jpjASzudVvpbgw5G7zCf7o6EvCw4ejRVcEN1aBLq4Kd".into(),
            admin_token: None,
            usdc_mint_pubkey: "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".into(),
            lichess_client_id: String::new(),
            allowed_origins: vec![],
        };
        let state = crate::signing::AppState::new(
            config,
            pools.session_pool.clone(),
            pools.vault_pool.clone(),
            std::sync::Arc::new(tournaments),
        )?;
        let token = state.jwt.issue(&Pubkey::new_unique().to_string())?;
        let app = crate::signing::routes::auth::auth_routes().with_state(state);
        Ok((app, token))
    }

    /// The route answers for the signed-in wallet only, and refuses anyone else.
    #[tokio::test]
    async fn the_badge_route_needs_a_sign_in() -> anyhow::Result<()> {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt as _;

        let server = chain("mint-a", "1", mint_data(SGT_GROUP, SGT_GROUP)).await;
        let (app, token) = app(server.uri()).await?;

        // A wallet named by the caller proves nothing.
        let unsigned = Request::builder()
            .uri("/seeker-badge?wallet=GT22s89nU4iWFkNXj1Bw6uYhJJWDRPpShHt4Bk8f99Te")
            .body(Body::empty())?;
        let response = app.clone().oneshot(unsigned).await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let signed_in = Request::builder()
            .uri("/seeker-badge")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::empty())?;
        let response = app.oneshot(signed_in).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024).await?;
        assert_eq!(
            serde_json::from_slice::<Value>(&body)?,
            json!({ "seeker": true })
        );
        Ok(())
    }
}
