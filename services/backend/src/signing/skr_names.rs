//! A wallet's primary `.skr` name, read from mainnet.
//!
//! Port of `getPrimarySkrDomain` from Solana Mobile's TypeScript package
//! `@solana-mobile/skr-domain` (github.com/solana-mobile/skr-js, commit
//! `541eb8a`, `packages/skr-domain/src`). Program addresses, seeds,
//! discriminator and account offsets all come from its `constants.ts`,
//! `derive.ts`, `decode.ts` and `resolve-skr-domain.ts`.
//!
//! Only the primary name is ever returned: anyone can send a `.skr` name to any
//! wallet, but only the wallet itself can pick its primary one. The pick is not
//! cleared when the name is transferred or expires, so the name is resolved
//! forward and its current owner compared with the wallet.
//!
//! Names are for display only. Every failure means "no name", and callers show
//! the address.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use solana_sdk::pubkey::Pubkey;
use tokio::sync::Semaphore;

/// AllDomains name service program.
const ANS_PROGRAM: Pubkey = solana_sdk::pubkey!("ALTNSZ46uaAUU7XUV6awvdorLGqAsPwa9shm7h4uP2FK");
/// AllDomains TLD House program, which owns `MainDomain` accounts.
const TLD_HOUSE_PROGRAM: Pubkey =
    solana_sdk::pubkey!("TLDHkysf5pCnKsVA4gXpNvmy7psXLPEu4LAdDJthT9S");
/// Parent name account of every `.skr` name.
const SKR_PARENT: Pubkey = solana_sdk::pubkey!("F3A8kuikEiu6k2399oSJ1PWfcJYDHqpwoQ2e8psSDNuF");

/// Prefix the name service hashes in front of every name.
const HASH_PREFIX: &str = "ALT Name Service";
/// TLD a `MainDomain` account stores for a `.skr` name, dot included.
const SKR_TLD: &str = ".skr";

/// Anchor discriminator of a `MainDomain` account.
const MAIN_DOMAIN_DISCRIMINATOR: [u8; 8] = [109, 239, 227, 199, 98, 226, 66, 175];
/// Offset of the `u32` length prefix of `tld`; `domain` follows with its own.
const MAIN_DOMAIN_TLD_OFFSET: usize = 40;

/// Size of the fixed name record header, padding included.
const NAME_RECORD_HEADER_LENGTH: usize = 200;
const NAME_RECORD_PARENT_OFFSET: usize = 8;
const NAME_RECORD_OWNER_OFFSET: usize = 40;
/// `u64` of unix seconds; `0` means the name never expires.
const NAME_RECORD_EXPIRES_AT_OFFSET: usize = 104;

const PUBLIC_MAINNET_RPC: &str = "https://api.mainnet-beta.solana.com";
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(4);
/// How long an answer, a name or none, is reused.
const CACHE_TTL: Duration = Duration::from_secs(600);
/// Shorter, so an RPC outage is retried soon without being hammered.
const FAILURE_TTL: Duration = Duration::from_secs(60);
const CACHE_LIMIT: usize = 10_000;
/// Lookups in flight at once; the public RPC rate-limits.
const MAX_CONCURRENT_LOOKUPS: usize = 8;
/// Longer labels are not shown.
const MAX_LABEL_CHARS: usize = 64;

struct CacheEntry {
    name: Option<String>,
    expires: Instant,
}

pub struct SkrNameResolver {
    http: reqwest::Client,
    rpc_url: String,
    cache: Mutex<HashMap<Pubkey, CacheEntry>>,
    permits: Semaphore,
}

impl SkrNameResolver {
    /// `mainnet_rpc_url` falls back to the public mainnet endpoint. `.skr`
    /// names exist on mainnet only, whatever cluster games run on.
    pub fn new(mainnet_rpc_url: Option<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            rpc_url: mainnet_rpc_url.unwrap_or_else(|| PUBLIC_MAINNET_RPC.to_string()),
            cache: Mutex::new(HashMap::new()),
            permits: Semaphore::new(MAX_CONCURRENT_LOOKUPS),
        }
    }

    /// The wallet's primary `.skr` name as `alice.skr`, or `None` when it has
    /// none or the lookup failed or timed out.
    pub async fn primary_name(&self, wallet: &Pubkey) -> Option<String> {
        if let Some(name) = self.cached(wallet) {
            return name;
        }
        let lookup = tokio::time::timeout(LOOKUP_TIMEOUT, self.lookup(wallet)).await;
        let (name, ttl) = match lookup {
            Ok(Ok(name)) => (name, CACHE_TTL),
            Ok(Err(error)) => {
                tracing::debug!("[skr] lookup failed: {error}");
                (None, FAILURE_TTL)
            }
            Err(_) => {
                tracing::debug!("[skr] lookup timed out");
                (None, FAILURE_TTL)
            }
        };
        self.store(*wallet, name.clone(), ttl);
        name
    }

    /// `Some(answer)` while the cached answer is fresh.
    fn cached(&self, wallet: &Pubkey) -> Option<Option<String>> {
        let cache = self.cache.lock().ok()?;
        cache
            .get(wallet)
            .filter(|entry| entry.expires > Instant::now())
            .map(|entry| entry.name.clone())
    }

    fn store(&self, wallet: Pubkey, name: Option<String>, ttl: Duration) {
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        let now = Instant::now();
        if cache.len() >= CACHE_LIMIT {
            cache.retain(|_, entry| entry.expires > now);
            if cache.len() >= CACHE_LIMIT {
                cache.clear();
            }
        }
        cache.insert(
            wallet,
            CacheEntry {
                name,
                expires: now + ttl,
            },
        );
    }

    /// Two `getAccountInfo` requests at most.
    async fn lookup(&self, wallet: &Pubkey) -> Result<Option<String>, String> {
        let _permit = self.permits.acquire().await.map_err(|e| e.to_string())?;

        let main_domain = main_domain_address(wallet);
        let Some(data) = self.account(&main_domain, &TLD_HOUSE_PROGRAM).await? else {
            return Ok(None);
        };
        let Some(label) = decode_main_domain(&data).and_then(|main| main.skr_label()) else {
            return Ok(None);
        };

        let Some(data) = self.account(&name_address(&label), &ANS_PROGRAM).await? else {
            return Ok(None);
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs();
        // A name wrapped as an NFT is owned by its NFT record, not the wallet,
        // so it fails this check too.
        Ok(owns_name(&data, wallet, now).then(|| format!("{label}{SKR_TLD}")))
    }

    /// The account's data, or `None` when it does not exist or `owner` does not
    /// own it.
    async fn account(&self, address: &Pubkey, owner: &Pubkey) -> Result<Option<Vec<u8>>, String> {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getAccountInfo",
            "params": [address.to_string(), {"commitment": "confirmed", "encoding": "base64"}],
        });
        // Errors are stripped of the URL, which may carry an API key.
        let response: serde_json::Value = self
            .http
            .post(&self.rpc_url)
            .json(&body)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| e.without_url().to_string())?
            .json()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let value = response
            .get("result")
            .and_then(|result| result.get("value"))
            .ok_or("getAccountInfo returned no result")?;
        if value.is_null() || value["owner"].as_str() != Some(owner.to_string().as_str()) {
            return Ok(None);
        }
        let encoded = value["data"][0]
            .as_str()
            .ok_or("getAccountInfo returned no data")?;
        STANDARD
            .decode(encoded)
            .map(Some)
            .map_err(|e| e.to_string())
    }
}

/// `MainDomain` account of `wallet`, which exists once it picked a primary name.
fn main_domain_address(wallet: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"main_domain", wallet.as_ref()], &TLD_HOUSE_PROGRAM).0
}

/// Name account of the `.skr` name `label`.
fn name_address(label: &str) -> Pubkey {
    let hash = Sha256::digest(format!("{HASH_PREFIX}{label}").as_bytes());
    // The middle seed is the name's class: none, 32 zero bytes.
    Pubkey::find_program_address(
        &[hash.as_slice(), &[0u8; 32], SKR_PARENT.as_ref()],
        &ANS_PROGRAM,
    )
    .0
}

struct MainDomain {
    tld: String,
    domain: String,
}

impl MainDomain {
    /// The lowercase label, when this is a `.skr` name fit to show.
    fn skr_label(&self) -> Option<String> {
        if self.tld != SKR_TLD {
            return None;
        }
        // `normalizeSkrName`, then refusing what could disguise the name or the
        // address shown beside it.
        let label = self.domain.trim().to_lowercase();
        let label = label.strip_suffix(SKR_TLD).unwrap_or(&label);
        let fit = !label.is_empty()
            && label.chars().count() <= MAX_LABEL_CHARS
            && !label.chars().any(|c| {
                c == '.'
                    || c == '('
                    || c == ')'
                    || c.is_whitespace()
                    || c.is_control()
                    // Zero-width and direction-changing characters.
                    || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
                        | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
            });
        fit.then(|| label.to_string())
    }
}

/// `None` when the discriminator differs or the data ends before the strings do.
fn decode_main_domain(data: &[u8]) -> Option<MainDomain> {
    if !data.starts_with(&MAIN_DOMAIN_DISCRIMINATOR) {
        return None;
    }
    let (tld, next) = decode_string(data, MAIN_DOMAIN_TLD_OFFSET)?;
    let (domain, _) = decode_string(data, next)?;
    Some(MainDomain { tld, domain })
}

/// A `u32`-length-prefixed utf8 string and the offset right after it.
fn decode_string(data: &[u8], offset: usize) -> Option<(String, usize)> {
    let start = offset.checked_add(4)?;
    let length = u32::from_le_bytes(data.get(offset..start)?.try_into().ok()?);
    let end = start.checked_add(usize::try_from(length).ok()?)?;
    let text = std::str::from_utf8(data.get(start..end)?).ok()?;
    Some((text.to_string(), end))
}

/// Whether the name record is an unexpired `.skr` name owned by `wallet`.
fn owns_name(data: &[u8], wallet: &Pubkey, now_seconds: u64) -> bool {
    if data.len() < NAME_RECORD_HEADER_LENGTH {
        return false;
    }
    let key_at = |offset: usize| &data[offset..offset + 32];
    let mut expires_at = [0u8; 8];
    expires_at
        .copy_from_slice(&data[NAME_RECORD_EXPIRES_AT_OFFSET..NAME_RECORD_EXPIRES_AT_OFFSET + 8]);
    let expires_at = u64::from_le_bytes(expires_at);
    key_at(NAME_RECORD_PARENT_OFFSET) == SKR_PARENT.as_ref()
        && key_at(NAME_RECORD_OWNER_OFFSET) == wallet.as_ref()
        && (expires_at == 0 || expires_at >= now_seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // The `beeman.skr` accounts captured from mainnet for the package's tests
    // (`test/fixtures/beeman-*.json`), and the addresses its tests expect.
    const WALLET: Pubkey = solana_sdk::pubkey!("2c43Cag8oYcLKdSDKde9dj632LpejDAXB6DF32z9Ef7P");
    const MAIN_DOMAIN: Pubkey = solana_sdk::pubkey!("EFkEVbebRnZqrmhE4EtNubncEmS5VwtKfbWgegdZq91T");
    const NAME_ACCOUNT: Pubkey =
        solana_sdk::pubkey!("52ADjN72dV5q1ktf222M3dmpAwMAanX3CcTgEKfBJGiv");
    const MAIN_DOMAIN_DATA: &str = "be/jx2LiQq87usDGPUtmpHS/kK5QkHki/XXJQkz3wmMvN8x/kYwrowQAAAAuc2tyBgAAAGJlZW1hbgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    const NAME_ACCOUNT_DATA: &str = "REhYLA+nZ/PQkRssJac6RUW3MEbYZkOSyaLiM38ITowKt0gsuxZTuhfWc0K75JLQOCdMOsbINCQmZEy7d3EOHPihpSyvJkcyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAjprmgAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    fn bytes(encoded: &str) -> Vec<u8> {
        // A fixture that is not base64 decodes to nothing, which every test notices.
        STANDARD.decode(encoded).unwrap_or_default()
    }

    async fn requests(server: &MockServer) -> usize {
        server
            .received_requests()
            .await
            .map_or(0, |seen| seen.len())
    }

    fn main_domain_data(tld: &str, domain: &str) -> Vec<u8> {
        let mut data = bytes(MAIN_DOMAIN_DATA)[..MAIN_DOMAIN_TLD_OFFSET].to_vec();
        for text in [tld, domain] {
            data.extend_from_slice(&(text.len() as u32).to_le_bytes());
            data.extend_from_slice(text.as_bytes());
        }
        data
    }

    #[test]
    fn derives_the_addresses_the_package_tests_expect() {
        assert_eq!(main_domain_address(&WALLET), MAIN_DOMAIN);
        assert_eq!(name_address("beeman"), NAME_ACCOUNT);
    }

    #[test]
    fn decodes_the_captured_main_domain() -> anyhow::Result<()> {
        let main = decode_main_domain(&bytes(MAIN_DOMAIN_DATA))
            .ok_or_else(|| anyhow::anyhow!("the captured account does not decode"))?;
        assert_eq!(main.tld, ".skr");
        assert_eq!(main.domain, "beeman");
        Ok(())
    }

    #[test]
    fn rejects_bad_main_domain_data() {
        let data = bytes(MAIN_DOMAIN_DATA);
        assert!(decode_main_domain(&data[..MAIN_DOMAIN_TLD_OFFSET]).is_none());
        assert!(decode_main_domain(&data[..50]).is_none());
        let mut other = data.clone();
        other[0] ^= 1;
        assert!(decode_main_domain(&other).is_none());
        let mut huge = data;
        huge[MAIN_DOMAIN_TLD_OFFSET..MAIN_DOMAIN_TLD_OFFSET + 4]
            .copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_main_domain(&huge).is_none());
    }

    #[test]
    fn only_shows_clean_skr_labels() {
        let label = |tld: &str, domain: &str| {
            decode_main_domain(&main_domain_data(tld, domain)).and_then(|m| m.skr_label())
        };
        assert_eq!(label(".skr", "Beeman"), Some("beeman".to_string()));
        assert_eq!(label(".sol", "beeman"), None);
        for bad in ["", "a.b", "a b", "a\u{202E}b", "a(b)", &"a".repeat(65)] {
            assert_eq!(label(".skr", bad), None, "{bad:?}");
        }
    }

    #[test]
    fn checks_owner_parent_and_expiry_of_the_captured_name() {
        let data = bytes(NAME_ACCOUNT_DATA);
        assert!(owns_name(&data, &WALLET, u64::MAX));
        assert!(!owns_name(&data, &MAIN_DOMAIN, 0));
        assert!(!owns_name(
            &data[..NAME_RECORD_HEADER_LENGTH - 1],
            &WALLET,
            0
        ));

        let mut expiring = data.clone();
        expiring[NAME_RECORD_EXPIRES_AT_OFFSET..NAME_RECORD_EXPIRES_AT_OFFSET + 8]
            .copy_from_slice(&100u64.to_le_bytes());
        assert!(owns_name(&expiring, &WALLET, 100));
        assert!(!owns_name(&expiring, &WALLET, 101));

        let mut other_parent = data;
        other_parent[NAME_RECORD_PARENT_OFFSET] ^= 1;
        assert!(!owns_name(&other_parent, &WALLET, 0));
    }

    async fn serve(server: &MockServer, address: Pubkey, owner: Pubkey, data: &str) {
        Mock::given(method("POST"))
            .and(body_partial_json(serde_json::json!({
                "method": "getAccountInfo",
                "params": [address.to_string()],
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {"value": {"owner": owner.to_string(), "data": [data, "base64"]}},
            })))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn resolves_beeman_and_caches_it() {
        let server = MockServer::start().await;
        serve(&server, MAIN_DOMAIN, TLD_HOUSE_PROGRAM, MAIN_DOMAIN_DATA).await;
        serve(&server, NAME_ACCOUNT, ANS_PROGRAM, NAME_ACCOUNT_DATA).await;
        let resolver = SkrNameResolver::new(Some(server.uri()));

        for _ in 0..2 {
            assert_eq!(
                resolver.primary_name(&WALLET).await,
                Some("beeman.skr".to_string())
            );
        }
        assert_eq!(requests(&server).await, 2, "each account is read once");
    }

    #[tokio::test]
    async fn an_rpc_failure_is_no_name() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;
        let resolver = SkrNameResolver::new(Some(server.uri()));

        assert_eq!(resolver.primary_name(&WALLET).await, None);
        assert_eq!(resolver.primary_name(&WALLET).await, None);
        assert_eq!(requests(&server).await, 1, "a failure is cached");
    }
}
