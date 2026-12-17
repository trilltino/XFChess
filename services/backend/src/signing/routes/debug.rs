use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde::Serialize;
use solana_sdk::signature::{Signature, Signer};
use std::str::FromStr;

use crate::signing::{
    solana::{debug_transaction, format_debug_info, TransactionDebugInfo},
    AppState,
};

#[derive(Serialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    pub git_sha: String,
    pub timestamp: String,
}

#[derive(Serialize)]
pub struct DetailedHealthResponse {
    pub status: String,
    pub version: String,
    pub timestamp: String,
    pub checks: Vec<HealthCheck>,
}

#[derive(Serialize)]
pub struct HealthCheck {
    pub name: String,
    pub status: String,
    pub message: Option<String>,
    pub response_time_ms: u64,
}

#[derive(Serialize)]
pub struct RuntimeInfoResponse {
    pub environment: String,
    pub cluster: String,
    pub program_id: String,
    pub git_sha: String,
}

/// The oldest client version each platform may use for wagered play, from `MIN_CLIENT_VERSIONS`.
/// Store reviews delay phone releases, so an older app can still be installed after a backend
/// change it cannot handle. A client below its platform's minimum keeps casual and offline play.
#[derive(Serialize)]
pub struct ClientPolicyResponse {
    pub min_versions: std::collections::BTreeMap<String, String>,
}

#[derive(Serialize)]
pub struct DebugTxResponse {
    pub signature: String,
    pub debug_info: TransactionDebugInfo,
    pub formatted: String,
}

pub async fn health_check() -> impl IntoResponse {
    Json(HealthResponse {
        status: "ok".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        git_sha: option_env!("GIT_SHA").unwrap_or("unknown").to_string(),
        timestamp: chrono::Utc::now().to_rfc3339(),
    })
}

pub async fn readiness_check(State(state): State<AppState>) -> impl IntoResponse {
    match check_database(&state).await {
        Ok(_) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "ready",
                "git_sha": option_env!("GIT_SHA").unwrap_or("unknown"),
            })),
        ),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "status": "not_ready", "error": e.to_string() })),
        ),
    }
}

/// The Solana network a server runs on: `SOLANA_CLUSTER` when it names one, else read from
/// the RPC URL. "custom" means neither says; the admin panel then warns before money moves.
pub fn cluster_name(setting: Option<&str>, rpc_url: &str) -> &'static str {
    match setting
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("mainnet" | "mainnet-beta") => return "mainnet",
        Some("devnet") => return "devnet",
        Some("testnet") => return "testnet",
        Some("localnet") => return "localnet",
        _ => {}
    }
    let rpc_url = rpc_url.to_ascii_lowercase();
    if rpc_url.contains("mainnet") {
        "mainnet"
    } else if rpc_url.contains("devnet") {
        "devnet"
    } else if rpc_url.contains("testnet") {
        "testnet"
    } else if rpc_url.contains("localhost") || rpc_url.contains("127.0.0.1") {
        "localnet"
    } else {
        "custom"
    }
}

pub async fn runtime_info(State(state): State<AppState>) -> impl IntoResponse {
    let cluster = cluster_name(
        std::env::var("SOLANA_CLUSTER").ok().as_deref(),
        &state.config.solana_rpc_url,
    );

    Json(RuntimeInfoResponse {
        environment: std::env::var("APP_ENV").unwrap_or_else(|_| "development".to_string()),
        cluster: cluster.to_string(),
        program_id: state.program_id.to_string(),
        git_sha: option_env!("GIT_SHA").unwrap_or("unknown").to_string(),
    })
}

/// Parses `MIN_CLIENT_VERSIONS`, such as `android=0.2.0,windows=0.1.1`. Entries without a
/// platform or a numeric `x.y.z` version are skipped, so a typo cannot block every client.
pub fn parse_min_client_versions(raw: &str) -> std::collections::BTreeMap<String, String> {
    raw.split(',')
        .filter_map(|entry| {
            let (platform, version) = entry.split_once('=')?;
            let platform = platform.trim().to_ascii_lowercase();
            let version = version.trim();
            let numeric = version.split('.').count() == 3
                && version
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
            (!platform.is_empty() && numeric).then(|| (platform, version.to_string()))
        })
        .collect()
}

/// Whether `current` is older than `minimum`. Both are `x.y.z`, optionally with a `v` in
/// front and a pre-release after `-`, which counts as older than its release. A version
/// that does not parse is never called too old.
pub fn version_below(current: &str, minimum: &str) -> bool {
    fn parse(v: &str) -> Option<((u64, u64, u64), bool)> {
        let v = v.trim().trim_start_matches('v');
        let (core, pre) = match v.split_once('-') {
            Some((core, _)) => (core, true),
            None => (v, false),
        };
        let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
        let triple = (parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some((triple, pre))
    }
    match (parse(current), parse(minimum)) {
        (Some((cur, cur_pre)), Some((min, _))) => cur < min || (cur == min && cur_pre),
        _ => false,
    }
}

/// The version this request's app must update to before it may join money play, when
/// `MIN_CLIENT_VERSIONS` asks more of its platform than it runs. The game sends
/// `X-Client-Version` and `X-Client-Platform`; a request without them (the website, or an
/// app too old to send them) is not refused here.
pub fn update_required(headers: &axum::http::HeaderMap) -> Option<String> {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let version = header("x-client-version")?;
    let platform = header("x-client-platform")?.to_ascii_lowercase();
    let raw = std::env::var("MIN_CLIENT_VERSIONS").unwrap_or_default();
    let minimum = parse_min_client_versions(&raw).remove(&platform)?;
    version_below(version, &minimum).then_some(minimum)
}

pub async fn client_policy() -> impl IntoResponse {
    let raw = std::env::var("MIN_CLIENT_VERSIONS").unwrap_or_default();
    Json(ClientPolicyResponse {
        min_versions: parse_min_client_versions(&raw),
    })
}

pub async fn detailed_health_check(State(state): State<AppState>) -> impl IntoResponse {
    let _start = std::time::Instant::now();
    let mut checks = vec![];

    // Check database connectivity
    let db_start = std::time::Instant::now();
    let db_check = match check_database(&state).await {
        Ok(_) => HealthCheck {
            name: "database".to_string(),
            status: "ok".to_string(),
            message: None,
            response_time_ms: db_start.elapsed().as_millis() as u64,
        },
        Err(e) => HealthCheck {
            name: "database".to_string(),
            status: "error".to_string(),
            message: Some(e.to_string()),
            response_time_ms: db_start.elapsed().as_millis() as u64,
        },
    };
    checks.push(db_check);

    // Check Solana RPC
    let rpc_start = std::time::Instant::now();
    let rpc_check = match check_solana_rpc(&state).await {
        Ok(slot) => HealthCheck {
            name: "solana_rpc".to_string(),
            status: "ok".to_string(),
            message: Some(format!("Current slot: {}", slot)),
            response_time_ms: rpc_start.elapsed().as_millis() as u64,
        },
        Err(e) => HealthCheck {
            name: "solana_rpc".to_string(),
            status: "error".to_string(),
            message: Some(e.to_string()),
            response_time_ms: rpc_start.elapsed().as_millis() as u64,
        },
    };
    checks.push(rpc_check);

    // Check fee payer pool
    let feepayer_start = std::time::Instant::now();
    let feepayer_check = check_feepayer_pool(&state).await;
    checks.push(HealthCheck {
        name: "feepayer_pool".to_string(),
        status: feepayer_check.1.clone(),
        message: feepayer_check.0,
        response_time_ms: feepayer_start.elapsed().as_millis() as u64,
    });

    // An empty puzzle bank means `just puzzles-refresh` never ran on this host.
    let puzzles_start = std::time::Instant::now();
    let puzzles: Result<i64, _> =
        sqlx::query_scalar("SELECT COUNT(*) FROM puzzles WHERE enabled = 1")
            .fetch_one(&state.store.pool())
            .await;
    checks.push(HealthCheck {
        name: "puzzle_bank".to_string(),
        status: match puzzles {
            Ok(n) if n > 0 => "ok",
            Ok(_) => "warning",
            Err(_) => "error",
        }
        .to_string(),
        message: Some(match puzzles {
            Ok(n) => format!("{n} enabled puzzles"),
            Err(e) => e.to_string(),
        }),
        response_time_ms: puzzles_start.elapsed().as_millis() as u64,
    });

    // Check disk space
    let disk_start = std::time::Instant::now();
    let disk_check = check_disk_space().await;
    checks.push(HealthCheck {
        name: "disk_space".to_string(),
        status: disk_check.1,
        message: disk_check.0,
        response_time_ms: disk_start.elapsed().as_millis() as u64,
    });

    // Check memory
    let memory_start = std::time::Instant::now();
    let memory_check = check_memory().await;
    checks.push(HealthCheck {
        name: "memory".to_string(),
        status: memory_check.1,
        message: memory_check.0,
        response_time_ms: memory_start.elapsed().as_millis() as u64,
    });

    let overall_status = if checks.iter().all(|c| c.status == "ok") {
        "healthy"
    } else if checks.iter().any(|c| c.status == "critical") {
        "critical"
    } else {
        "degraded"
    };

    let response = DetailedHealthResponse {
        status: overall_status.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        timestamp: chrono::Utc::now().to_rfc3339(),
        checks,
    };

    let status_code = match overall_status {
        "healthy" => StatusCode::OK,
        "degraded" => StatusCode::OK,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };

    (status_code, Json(response))
}

pub async fn debug_transaction_endpoint(
    Path(signature): Path<String>,
    State(state): State<AppState>,
) -> impl IntoResponse {
    // Parse signature
    let sig = match Signature::from_str(&signature) {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": format!("Invalid signature: {}", e)
                })),
            );
        }
    };

    let rpc = match crate::signing::solana::make_rpc(&state.config.solana_rpc_url) {
        Ok(rpc) => rpc,
        Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({ "error": "RPC client unavailable" })),
            )
        }
    };

    match debug_transaction(&rpc, &sig).await {
        Ok(debug_info) => {
            let formatted = format_debug_info(&debug_info);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "signature": signature,
                    "debug_info": debug_info,
                    "formatted": formatted
                })),
            )
        }
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": format!("Failed to fetch transaction: {}", e)
            })),
        ),
    }
}

pub fn debug_routes() -> Router<AppState> {
    Router::new()
        .route("/health", get(health_check))
        .route("/readyz", get(readiness_check))
        .route("/api/runtime-info", get(runtime_info))
        .route("/api/client/policy", get(client_policy))
        .route("/health/detailed", get(detailed_health_check))
        .route("/api/debug/tx/{signature}", get(debug_transaction_endpoint))
}

// Health check helpers

async fn check_database(state: &AppState) -> Result<(), Box<dyn std::error::Error>> {
    // Try a simple query on the vault pool
    let _row: (i64,) = sqlx::query_as("SELECT 1")
        .fetch_one(&*state.vault_pool)
        .await?;
    Ok(())
}

// Run synchronous RPC health probes on the blocking pool so concurrent
// unauthenticated probes cannot occupy async workers.

async fn check_solana_rpc(state: &AppState) -> Result<u64, Box<dyn std::error::Error>> {
    let rpc = std::sync::Arc::clone(&state.solana_rpc);
    let started = std::time::Instant::now();
    let result = tokio::task::spawn_blocking(move || rpc.get_slot()).await?;
    state.metrics.record_solana_rpc_call(
        "getSlot",
        result.is_ok(),
        started.elapsed().as_millis() as f64,
    );
    let slot = result?;
    Ok(slot)
}

async fn check_feepayer_pool(state: &AppState) -> (Option<String>, String) {
    let fee_payer_pubkey = state.feepayer.next().pubkey();
    let rpc = std::sync::Arc::clone(&state.solana_rpc);

    let balance = tokio::task::spawn_blocking(move || rpc.get_balance(&fee_payer_pubkey)).await;
    let balance = match balance {
        Ok(inner) => inner,
        Err(e) => {
            return (
                Some(format!("Balance check task failed: {e}")),
                "error".to_string(),
            )
        }
    };

    match balance {
        Ok(balance) => {
            // Slot 0 tracks the most recently checked fee payer; the round-robin pool hides its index.
            state.metrics.update_feepayer_balance(0, balance);
            let sol = balance as f64 / 1_000_000_000.0;
            if balance < 10_000_000 {
                // Less than 0.01 SOL
                (
                    Some(format!("Low balance: {} SOL", sol)),
                    "warning".to_string(),
                )
            } else {
                (Some(format!("Balance: {} SOL", sol)), "ok".to_string())
            }
        }
        Err(e) => (
            Some(format!("Error checking balance: {}", e)),
            "error".to_string(),
        ),
    }
}

async fn check_disk_space() -> (Option<String>, String) {
    use sysinfo::Disks;

    let cwd = match std::env::current_dir() {
        Ok(p) => p,
        Err(e) => {
            return (
                Some(format!("Could not determine working directory: {e}")),
                "error".to_string(),
            )
        }
    };

    let disks = Disks::new_with_refreshed_list();
    // Pick the disk whose mount point is the longest prefix of `cwd` — the
    // most specific match (e.g. a separate /data mount over the root disk).
    let best = disks
        .list()
        .iter()
        .filter(|d| cwd.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len());

    let Some(disk) = best else {
        return (
            Some("No disk found containing the working directory".to_string()),
            "warning".to_string(),
        );
    };

    let total = disk.total_space();
    if total == 0 {
        return (
            Some("Disk reported zero total space".to_string()),
            "warning".to_string(),
        );
    }
    let used = total.saturating_sub(disk.available_space());
    let usage_percent = (used as f64 / total as f64) * 100.0;
    let msg = format!(
        "Disk usage: {:.1}% ({} used of {} on {})",
        usage_percent,
        format_bytes(used),
        format_bytes(total),
        disk.mount_point().display()
    );

    if usage_percent > 90.0 {
        (Some(msg), "critical".to_string())
    } else if usage_percent > 80.0 {
        (Some(msg), "warning".to_string())
    } else {
        (Some(msg), "ok".to_string())
    }
}

fn format_bytes(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    format!("{:.2} GB", bytes as f64 / GB)
}

async fn check_memory() -> (Option<String>, String) {
    use sysinfo::System;

    let mut sys = System::new();
    sys.refresh_memory();
    let total = sys.total_memory();
    if total == 0 {
        return (
            Some("Could not determine total system memory".to_string()),
            "warning".to_string(),
        );
    }
    let used = sys.used_memory();
    let usage_percent = (used as f64 / total as f64) * 100.0;
    let msg = format!(
        "Memory usage: {:.1}% ({} used of {})",
        usage_percent,
        format_bytes(used),
        format_bytes(total)
    );

    if usage_percent > 90.0 {
        (Some(msg), "critical".to_string())
    } else if usage_percent > 80.0 {
        (Some(msg), "warning".to_string())
    } else {
        (Some(msg), "ok".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number_and_pre_release() {
        assert!(version_below("0.1.2", "0.2.0"));
        assert!(version_below("v0.9.9", "0.10.0"));
        assert!(version_below("0.2.0-beta", "0.2.0"));
        assert!(!version_below("0.2.0", "0.2.0"));
        assert!(!version_below("0.2.1", "0.2.0"));
        assert!(
            !version_below("garbage", "0.2.0"),
            "an unparseable version never blocks"
        );
    }

    #[test]
    fn min_client_versions_keep_only_well_formed_entries() {
        let parsed = parse_min_client_versions(
            " Android=0.2.0 , windows=1.0, linux=0.1.x,=1.2.3,macos=0.3.1",
        );
        assert_eq!(parsed.get("android").map(String::as_str), Some("0.2.0"));
        assert_eq!(parsed.get("macos").map(String::as_str), Some("0.3.1"));
        assert_eq!(parsed.len(), 2, "{parsed:?}");
        assert!(parse_min_client_versions("").is_empty());
    }

    #[test]
    fn the_network_comes_from_the_setting_then_the_rpc_url() {
        assert_eq!(
            cluster_name(Some("Mainnet-Beta"), "https://x.devnet.y"),
            "mainnet"
        );
        assert_eq!(
            cluster_name(Some("devnet"), "https://rpc.example"),
            "devnet"
        );
        assert_eq!(
            cluster_name(None, "https://api.devnet.solana.com"),
            "devnet"
        );
        assert_eq!(cluster_name(Some(""), "https://x.mainnet.y"), "mainnet");
        assert_eq!(cluster_name(None, "https://rpc.example/token"), "custom");
    }

    #[tokio::test]
    async fn test_health_check() {
        let _response = health_check().await;
        // Just verify it doesn't panic
    }
}
