mod common;

use anyhow::Context;
use cu_benchmark::system::{actors::register_casual_actors, report, runner, scenario::Scenario};
use serde_json::{json, Value};

#[tokio::test]
async fn benchmark_actors_authenticate_the_bundled_game_workflow() -> anyhow::Result<()> {
    let app = common::spawn_app().await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let router = app.router();
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let result = async {
        let mut config: Value = serde_json::from_str(include_str!(
            "../../../tools/cu_benchmark/scenarios/backend.json"
        ))?;
        config["backend_url"] = json!(base);
        config["stages"] = json!([{"name":"authenticated-game","games":1,"concurrency":1}]);
        config["workflow"]["move_interval_ms"] = json!(0);
        config["telemetry"] = json!([]);
        config["baseline_ms"] = json!(0);
        config["drain_ms"] = json!(0);
        config["limits"] = json!({"request_p95_ms":10000,"error_ratio":0,
            "min_duration_ms":0,"max_schedule_lag_ms":10000});
        config["pricing"] = json!({"configured":false,"currency":"GBP","monthly_games":1});
        let mut scenario: Scenario = serde_json::from_value(config)?;
        scenario.validate()?;
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let fingerprint = report::fingerprint(&scenario)?;
        register_casual_actors(&client, &mut scenario).await?;
        assert_eq!(report::fingerprint(&scenario)?, fingerprint);

        let mut credentials = Vec::new();
        for side in ["white", "black"] {
            let resolved_wallet = runner::render(
                &scenario.variables[&format!("{side}_wallet")],
                &scenario.variables,
            )?;
            let wallet = resolved_wallet.as_str().context("wallet missing")?;
            let resolved_node_token = runner::render(
                &scenario.variables[&format!("{side}_node_auth")],
                &scenario.variables,
            )?;
            let node_token = resolved_node_token.as_str().context("node token missing")?;
            assert_eq!(
                backend::signing::node_auth::verify_token(
                    node_token,
                    chrono::Utc::now().timestamp()
                ),
                Ok(wallet.to_string())
            );
            credentials.push(node_token.to_string());
            credentials.push(
                runner::render(
                    &scenario.variables[&format!("{side}_token")],
                    &scenario.variables,
                )?
                .as_str()
                .context("wallet token missing")?
                .to_string(),
            );
        }
        // Use the original announce/join/accept, move and result requests. They
        // exercise the backend's node-token and wallet-token handlers together.
        let observed = runner::execute(&scenario, false).await?;
        let measured = report::build(&scenario, observed)?;
        let stage = measured.stages.first().context("missing measured stage")?;
        assert_eq!(
            stage.observed.completed_games, 1,
            "{:?}",
            stage.observed.attempts
        );
        assert_eq!(stage.observed.streams.connections, 2);
        assert_eq!(stage.observed.streams.errors, 0);
        assert!(stage
            .observed
            .attempts
            .iter()
            .all(|attempt| attempt.error.is_none()));
        let moves: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM game_event_log WHERE kind = 'move'")
                .fetch_one(&app.state.store.pool())
                .await?;
        assert_eq!(moves, 4);
        let exported = serde_json::to_string(&measured)?;
        for credential in credentials {
            assert!(
                !exported.contains(&credential),
                "report exposed an actor credential"
            );
        }
        anyhow::Ok(())
    }
    .await;
    server.abort();
    result
}
