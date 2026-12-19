use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use solana_sdk::signature::{Keypair, Signer};
use std::time::{SystemTime, UNIX_EPOCH};

use super::scenario::Scenario;

/// Register the two casual-game actors used by the bundled backend scenarios.
/// Credentials stay in this process's environment. Keeping environment references
/// in the scenario preserves its fingerprint for offline repricing; reports do
/// not export the credential values or keys.
pub async fn register_casual_actors(
    client: &reqwest::Client,
    scenario: &mut Scenario,
) -> Result<()> {
    ensure!(
        !scenario.sends_transactions && scenario.chain.is_none(),
        "actor registration supports casual HTTP games only"
    );
    for side in ["white", "black"] {
        let key = Keypair::new();
        let wallet = key.pubkey().to_string();
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let message = format!("xfchess:register:{timestamp}");
        let response = client
            .post(format!(
                "{}/api/auth/register",
                scenario.backend_url.trim_end_matches('/')
            ))
            .json(&json!({
                "wallet": wallet,
                "signature": key.sign_message(message.as_bytes()).to_string(),
                "timestamp": timestamp,
                "username": format!("bench_{}", &wallet[..12])
            }))
            .send()
            .await
            .context("registration request failed")?;
        ensure!(
            response.status().is_success(),
            "test actor registration returned {}",
            response.status()
        );
        let body: Value = response
            .json()
            .await
            .context("invalid registration response")?;
        let token = body
            .get("token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .context("registration token missing")?;
        // The wallet is also the lobby node, so its key signs the node token.
        let issued_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        for (field, value) in [
            ("wallet", wallet.clone()),
            ("token", token.to_string()),
            ("node_auth", node_auth_token(&key, issued_at)),
        ] {
            let name = format!("BENCH_{}_{}", side.to_uppercase(), field.to_uppercase());
            std::env::set_var(&name, value);
            scenario
                .variables
                .insert(format!("{side}_{field}"), json!(format!("${{env:{name}}}")));
        }
    }
    Ok(())
}

/// An `X-Node-Auth` token for the node `key` names, in the form the backend's
/// `signing::node_auth::verify_token` accepts for an hour after `issued_at`.
pub fn node_auth_token(key: &Keypair, issued_at: u64) -> String {
    let node_id = key.pubkey().to_string();
    let signature =
        key.sign_message(format!("xfchess-node-auth-v1:{node_id}:{issued_at}").as_bytes());
    format!("v1.{node_id}.{issued_at}.{signature}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_auth_token_matches_the_one_the_backend_verifies() {
        // The same key, time and token as the game client's and the backend's own
        // pinned tests: Ed25519 is deterministic, so all three must agree exactly.
        let key = Keypair::new_from_array([7; 32]);
        assert_eq!(
            node_auth_token(&key, 1_000),
            "v1.GmaDrppBC7P5ARKV8g3djiwP89vz1jLK23V2GBjuAEGB.1000.4gHhj4H43dJeVWhjFZgTGo1p24TDwtiD8Box3AEzXRsmTQ3BUi3WV4pw8tYGrgLSkRywFhRCpZmJE8dthWQoRu7M"
        );
    }
}
