//! Rematches of free lobby games over the real router and a database file.
mod common;

use anyhow::Context as _;
use axum::http::StatusCode;
use common::{spawn_app_on, TestApp};
use serde_json::{json, Value};
use solana_sdk::signature::{Keypair, Signer};

/// A shared in-memory database ignores the busy timeout, so simultaneous writes need a file.
async fn app_on_file() -> anyhow::Result<(TestApp, tempfile::TempDir)> {
    let dir = tempfile::tempdir()?;
    let url = |name: &str| format!("sqlite:{}?mode=rwc", dir.path().join(name).display());
    let app = spawn_app_on(&url("session.db"), &url("vault.db")).await?;
    Ok((app, dir))
}

async fn start_game(
    app: &TestApp,
    game_id: &str,
    host: &Keypair,
    joiner: &Keypair,
    stake: f64,
) -> anyhow::Result<()> {
    let host_id = host.pubkey().to_string();
    let joiner_id = joiner.pubkey().to_string();
    for (key, path, body) in [
        (
            host,
            "/p2p/announce",
            json!({
                "game_id": game_id, "host_node_id": host_id, "display_name": "Ada",
                "stake_amount": stake, "game_type": "P2P", "base_time_seconds": 300,
                "increment_seconds": 2, "username": null, "elo": null,
                "region": null, "password": null
            }),
        ),
        (
            joiner,
            "/p2p/join",
            json!({ "game_id": game_id, "joiner_node_id": joiner_id, "password": null }),
        ),
        (
            host,
            "/p2p/accept",
            json!({ "game_id": game_id, "host_node_id": host_id }),
        ),
    ] {
        let (_, answer) = app.as_node(key, "POST", path, Some(&body)).await?;
        anyhow::ensure!(answer["success"] == true, "{path}: {answer}");
    }
    Ok(())
}

async fn call(
    app: &TestApp,
    key: &Keypair,
    path: &str,
    game_id: &str,
) -> anyhow::Result<(StatusCode, Value)> {
    app.as_node(key, "POST", path, Some(&json!({ "game_id": game_id })))
        .await
}

const ASK: &str = "/p2p/rematch";
const STATUS: &str = "/p2p/rematch/status";
const CANCEL: &str = "/p2p/rematch/cancel";

#[tokio::test]
async fn both_asking_starts_one_game_with_the_sides_swapped() -> anyhow::Result<()> {
    let (app, _dir) = app_on_file().await?;
    let (host, joiner) = (Keypair::new(), Keypair::new());
    start_game(&app, "g1", &host, &joiner, 0.0).await?;

    assert_eq!(call(&app, &host, STATUS, "g1").await?.1["state"], "none");
    assert_eq!(call(&app, &host, ASK, "g1").await?.1["state"], "waiting");
    assert_eq!(
        call(&app, &joiner, STATUS, "g1").await?.1["state"],
        "offered"
    );
    let (_, ready) = call(&app, &joiner, ASK, "g1").await?;
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["you_are_host"], true, "the last joiner hosts");
    assert_eq!(ready["opponent_node_id"], host.pubkey().to_string());
    assert_eq!(ready["base_time_seconds"], 300);
    assert_eq!(ready["increment_seconds"], 2);
    let (_, seen) = call(&app, &host, STATUS, "g1").await?;
    assert_eq!(seen["new_game_id"], ready["new_game_id"]);
    assert_eq!(seen["you_are_host"], false);

    // Asking again, or leaving the end screen late, changes nothing.
    assert_eq!(
        call(&app, &host, ASK, "g1").await?.1["new_game_id"],
        ready["new_game_id"]
    );
    assert_eq!(call(&app, &host, CANCEL, "g1").await?.1["state"], "ready");

    let new_id = ready["new_game_id"].as_str().context("no new id")?;
    assert_eq!(
        app.state.game_log.node_pair(new_id).await?,
        Some((joiner.pubkey().to_string(), host.pubkey().to_string())),
        "only these two may write its moves"
    );

    // A rematch of the rematch swaps back.
    call(&app, &host, ASK, new_id).await?;
    let (_, again) = call(&app, &joiner, ASK, new_id).await?;
    assert_eq!(again["state"], "ready");
    assert_eq!(again["you_are_host"], false);
    assert_ne!(again["new_game_id"], ready["new_game_id"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn asking_at_the_same_moment_always_gives_exactly_one_game() -> anyhow::Result<()> {
    let (app, _dir) = app_on_file().await?;
    let (host, joiner) = (Keypair::new(), Keypair::new());
    for round in 0..50 {
        let id = format!("g{round}");
        start_game(&app, &id, &host, &joiner, 0.0).await?;
        let (a, b) = tokio::join!(call(&app, &host, ASK, &id), call(&app, &joiner, ASK, &id));
        assert_eq!((a?.0, b?.0), (StatusCode::OK, StatusCode::OK));
        let (_, a) = call(&app, &host, STATUS, &id).await?;
        let (_, b) = call(&app, &joiner, STATUS, &id).await?;
        assert_eq!(a["state"], "ready", "round {round}");
        assert_eq!(a["new_game_id"], b["new_game_id"]);
    }
    let created: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM casual_pairs WHERE game_id LIKE 'RM-%'")
            .fetch_one(&app.state.store.pool())
            .await?;
    assert_eq!(created, 50);
    Ok(())
}

#[tokio::test]
async fn a_wish_taken_back_or_a_player_gone_starts_nothing() -> anyhow::Result<()> {
    let (app, _dir) = app_on_file().await?;
    let (host, joiner) = (Keypair::new(), Keypair::new());
    start_game(&app, "g1", &host, &joiner, 0.0).await?;
    call(&app, &host, ASK, "g1").await?;
    assert_eq!(call(&app, &host, CANCEL, "g1").await?.1["state"], "none");
    assert_eq!(call(&app, &joiner, ASK, "g1").await?.1["state"], "waiting");

    app.as_node(
        &host,
        "POST",
        CANCEL,
        Some(&json!({ "game_id": "g1", "leaving": true })),
    )
    .await?;
    assert_eq!(
        call(&app, &joiner, STATUS, "g1").await?.1["state"],
        "opponent_left"
    );
    Ok(())
}

#[tokio::test]
async fn only_the_two_players_of_a_recent_free_game_can_ask() -> anyhow::Result<()> {
    let (app, _dir) = app_on_file().await?;
    let (host, joiner, stranger) = (Keypair::new(), Keypair::new(), Keypair::new());
    start_game(&app, "free", &host, &joiner, 0.0).await?;
    start_game(&app, "staked", &host, &joiner, 0.5).await?;
    for path in [ASK, STATUS, CANCEL] {
        assert_eq!(
            call(&app, &stranger, path, "free").await?.0,
            StatusCode::FORBIDDEN
        );
        for id in ["staked", "unknown"] {
            assert_eq!(
                call(&app, &host, path, id).await?.0,
                StatusCode::NOT_FOUND,
                "{path} {id}"
            );
        }
    }
    let pool = &app.state.store.pool();
    sqlx::query("UPDATE casual_pairs SET created_at = created_at - 7 * 3600")
        .execute(pool)
        .await?;
    assert_eq!(
        call(&app, &host, ASK, "free").await?.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(backend::signing::p2p_relay::rematch::sweep(pool).await?, 0);
    sqlx::query("UPDATE casual_pairs SET created_at = created_at - 24 * 3600")
        .execute(pool)
        .await?;
    assert_eq!(backend::signing::p2p_relay::rematch::sweep(pool).await?, 1);
    Ok(())
}
