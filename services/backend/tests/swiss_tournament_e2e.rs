mod common;

use anyhow::Context as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt; // for `oneshot`

use backend::infrastructure::{build_app_router, initialize_pools, run_migrations};
use backend::signing::orchestrator::spawn_orchestrator;
use backend::signing::storage::tournament::{
    GameOutcome, TournamentFormat, TournamentRecord, TournamentStatus, TournamentStore,
};
use backend::signing::OrchestratorEvent;
use backend::signing::{AppState, SigningConfig};
use backend::tasks::tournament_scheduler::TournamentTrigger;

fn unique_db_url(tag: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("sqlite:file:xfchess_swiss_e2e_{tag}_{n}_{nanos}?mode=memory&cache=shared")
}

fn test_config() -> SigningConfig {
    SigningConfig {
        port: 0,
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_mainnet_rpc_url: None,
        er_rpc_url: "http://127.0.0.1:9".into(),
        magic_router_rpc_url: "http://127.0.0.1:9".into(),
        program_id: "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N".into(),
        jwt_secret: "test-secret-not-for-production".into(),
        identity_encryption_key: "0".repeat(64),
        identity_salt: "0".repeat(64),
        fee_payer_keys: vec![],
        vps_authority_key: None,
        kyc_authority_key: None,
        link_authority_key: None,
        treasury_authority_pubkey: "9jpjASzudVvpbgw5G7zCf7o6EvCw4ejRVcEN1aBLq4Kd".to_string(),
        admin_token: Some("test-admin-token".into()),
        usdc_mint_pubkey: "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".into(),
        lichess_client_id: String::new(),
        allowed_origins: vec![],
    }
}

struct TestApp {
    state: AppState,
}

impl TestApp {
    fn router(&self) -> Router {
        build_app_router(self.state.clone()).with_state(self.state.clone())
    }

    async fn get(&self, uri: &str) -> anyhow::Result<(StatusCode, Value)> {
        Ok({
            let req = Request::builder()
                .uri(uri)
                .method("GET")
                .body(Body::empty())
                .context("test setup failed")?;
            self.send(req).await?
        })
    }

    async fn post_json(&self, uri: &str, body: &Value) -> anyhow::Result<(StatusCode, Value)> {
        Ok({
            let req = Request::builder()
                .uri(uri)
                .method("POST")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(body).context("test setup failed")?,
                ))
                .context("test setup failed")?;
            self.send(req).await?
        })
    }

    async fn get_admin(&self, uri: &str) -> anyhow::Result<(StatusCode, Value)> {
        Ok({
            let req = Request::builder()
                .uri(uri)
                .method("GET")
                .header(
                    "X-Admin-Session",
                    common::admin_session(self.router()).await?,
                )
                .body(Body::empty())
                .context("test setup failed")?;
            self.send(req).await?
        })
    }

    async fn get_as(&self, uri: &str, wallet: &str) -> anyhow::Result<(StatusCode, Value)> {
        let req = Request::builder()
            .uri(uri)
            .header(
                "authorization",
                format!("Bearer {}", self.state.jwt.issue(wallet)?),
            )
            .body(Body::empty())
            .context("test setup failed")?;
        self.send(req).await
    }

    async fn post_json_as(
        &self,
        uri: &str,
        wallet: &str,
        body: &Value,
    ) -> anyhow::Result<(StatusCode, Value)> {
        Ok({
            let req = Request::builder()
                .uri(uri)
                .method("POST")
                .header("content-type", "application/json")
                .header(
                    "authorization",
                    format!("Bearer {}", self.state.jwt.issue(wallet)?),
                )
                .body(Body::from(
                    serde_json::to_vec(body).context("test setup failed")?,
                ))
                .context("test setup failed")?;
            self.send(req).await?
        })
    }

    async fn post_json_admin(
        &self,
        uri: &str,
        body: &Value,
    ) -> anyhow::Result<(StatusCode, Value)> {
        Ok({
            let req = Request::builder()
                .uri(uri)
                .method("POST")
                .header("content-type", "application/json")
                .header(
                    "X-Admin-Session",
                    common::admin_session(self.router()).await?,
                )
                .body(Body::from(
                    serde_json::to_vec(body).context("test setup failed")?,
                ))
                .context("test setup failed")?;
            self.send(req).await?
        })
    }

    async fn send(&self, req: Request<Body>) -> anyhow::Result<(StatusCode, Value)> {
        Ok({
            let resp = self
                .router()
                .oneshot(req)
                .await
                .context("test setup failed")?;
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .context("test setup failed")?;
            let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            (status, value)
        })
    }
}

async fn spawn_app() -> anyhow::Result<TestApp> {
    Ok({
        let pools = initialize_pools(&unique_db_url("session"), &unique_db_url("vault"))
            .await
            .context("init pools")?;
        run_migrations(&pools).await.context("run migrations")?;

        let tournament_store = TournamentStore::new(pools.session_pool.clone()).await?;

        let state = AppState::new(
            test_config(),
            pools.session_pool.clone(),
            pools.vault_pool.clone(),
            Arc::new(tournament_store),
        )?;

        TestApp { state }
    })
}

#[tokio::test]
async fn swiss_tournament_full_lifecycle_via_http() -> anyhow::Result<()> {
    let app = spawn_app().await?;
    let tournament_id = 9001_u64;

    let players: [(&str, u32); 8] = [
        ("gm_wallet", 2600),
        ("m1_wallet", 2400),
        ("m2_wallet", 2300),
        ("e1_wallet", 2100),
        ("e2_wallet", 2000),
        ("c1_wallet", 1600),
        ("c2_wallet", 1500),
        ("novice_wallet", 1200),
    ];

    // Seed the tournament directly into the store (see module doc: this
    // skips the on-chain-coupled `POST /admin/tournament/create`).
    let record = TournamentRecord::with_config(
        tournament_id,
        "Test Swiss Tournament".to_string(),
        1_000_000,
        0,
        8,
        [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
        TournamentFormat::Swiss { rounds: 5 },
        None,
        None,
        Some(8),
        None,
        false,
    );
    app.state.tournament_store.create(record).await;

    seed_players(&app, tournament_id, players).await;

    // Initialize Swiss: seeds by ELO, marks Active, starts round 1.
    let (status, body) = app
        .post_json_admin(
            &format!("/admin/tournament/{tournament_id}/initialize-swiss"),
            &json!({}),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "initialize-swiss: {body}");

    let (status, tournament) = app.get(&format!("/tournament/{tournament_id}")).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tournament["status"], json!("Active"));
    assert_eq!(
        tournament["players"]
            .as_array()
            .context("test setup failed")?
            .len(),
        8
    );

    let (status, round) = app
        .get(&format!("/tournament/{tournament_id}/current-round"))
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(round["round"], json!(1));
    assert_eq!(round["total_rounds"], json!(5));
    assert_eq!(round["is_active"], json!(true));

    let (status, my_match) = app
        .get(&format!(
            "/tournament/{tournament_id}/my-match?player=gm_wallet"
        ))
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(my_match["found"], json!(true));
    assert_eq!(my_match["round"], json!(0), "0-based like bracket rounds");
    assert!(my_match["board"].is_number());

    // Round 1 pairings: 4 boards, no self-pairings.
    let (status, pairings_r1) = app
        .get(&format!("/tournament/{tournament_id}/pairings/1"))
        .await?;
    assert_eq!(status, StatusCode::OK);
    let boards_r1 = pairings_r1["pairings"]
        .as_array()
        .context("test setup failed")?
        .clone();
    assert_eq!(boards_r1.len(), 4, "round 1: {pairings_r1}");
    for board in &boards_r1 {
        assert_ne!(board["white"], board["black"], "self-pairing: {board}");
    }

    // Use the recorded pairing board/color, not a separately derived my-match view.
    let gm_pairing = boards_r1
        .iter()
        .find(|b| b["white"] == json!("gm_wallet") || b["black"] == json!("gm_wallet"))
        .context("GrandMaster should have a round 1 pairing")?;
    let gm_board = gm_pairing["board"].as_u64().context("test setup failed")?;
    let gm_is_white = gm_pairing["white"] == json!("gm_wallet");

    // Give GrandMaster the sole round-1 win to avoid standings tiebreak ambiguity.
    for board in &boards_r1 {
        let board_num = board["board"].as_u64().context("test setup failed")?;
        let result = if board_num == gm_board {
            if gm_is_white {
                "1-0"
            } else {
                "0-1"
            }
        } else {
            "0.5-0.5"
        };
        let (status, body) = app
            .post_json_admin(
                &format!("/admin/tournament/{tournament_id}/result"),
                &json!({ "round": 1, "board": board_num, "result": result }),
            )
            .await?;
        assert_eq!(
            status,
            StatusCode::OK,
            "record result board {board_num}: {body}"
        );
    }

    // All 4 results recorded -> the service auto-starts round 2.
    let (status, round) = app
        .get(&format!("/tournament/{tournament_id}/current-round"))
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(round["round"], json!(2), "should auto-advance to round 2");

    let (status, pairings_r2) = app
        .get(&format!("/tournament/{tournament_id}/pairings/2"))
        .await?;
    assert_eq!(status, StatusCode::OK);
    let boards_r2 = pairings_r2["pairings"]
        .as_array()
        .context("test setup failed")?;
    assert!(!boards_r2.is_empty(), "round 2 should have pairings");
    assert!(
        boards_r2.len() <= boards_r1.len(),
        "Swiss rounds should not create more pairings than the previous round"
    );
    for board in boards_r2 {
        assert_ne!(board["white"], board["black"], "self-pairing: {board}");
    }

    // Standings reflect round 1 only (round 2 has no results yet): sorted
    // descending by score, GrandMaster alone at the top.
    let (status, standings) = app
        .get(&format!("/tournament/{tournament_id}/standings"))
        .await?;
    assert_eq!(status, StatusCode::OK);
    let standings = standings.as_array().context("test setup failed")?;
    assert_eq!(standings.len(), 8);
    for pair in standings.windows(2) {
        let a = pair[0]["score"].as_f64().context("test setup failed")?;
        let b = pair[1]["score"].as_f64().context("test setup failed")?;
        assert!(a >= b, "standings should be sorted by score: {a} then {b}");
    }
    assert_eq!(standings[0]["player_id"], json!("gm_wallet"));
    assert_eq!(standings[0]["score"], json!(1.0));

    Ok(())
}

#[tokio::test]
async fn approve_prize_release_route_sets_the_flag() -> anyhow::Result<()> {
    let app = spawn_app().await?;
    let tournament_id = 9100_u64;

    let record = TournamentRecord::new(tournament_id, "Big Prize Tournament", 0);
    app.state.tournament_store.create(record).await;

    let fetched = app
        .state
        .tournament_store
        .get(tournament_id)
        .await
        .context("seeded tournament")?;
    assert!(!fetched.prize_release_approved, "should start unapproved");

    // No admin session → rejected before the handler runs, same as every other
    // admin route.
    let (status, _) = app
        .post_json(
            &format!("/admin/tournament/{tournament_id}/approve-prize-release"),
            &json!({}),
        )
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        !app.state
            .tournament_store
            .get(tournament_id)
            .await
            .context("test setup failed")?
            .prize_release_approved,
        "unauthorized call must not have flipped the flag"
    );

    // With the admin key → approved.
    let (status, body) = app
        .post_json_admin(
            &format!("/admin/tournament/{tournament_id}/approve-prize-release"),
            &json!({}),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        app.state
            .tournament_store
            .get(tournament_id)
            .await
            .context("test setup failed")?
            .prize_release_approved,
        "approved flag should now be set"
    );

    // Unknown tournament → 404, not a silent success.
    let (status, _) = app
        .post_json_admin("/admin/tournament/999999/approve-prize-release", &json!({}))
        .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);

    Ok(())
}

// Removing a player from the prizes moves money, so it needs the admin token as well as
// the session, and it changes nothing until the program has done it.
#[tokio::test]
async fn removing_a_player_from_the_prizes_needs_the_admin_token() -> anyhow::Result<()> {
    let app = spawn_app().await?;
    let id = 9200_u64;
    let player = "11111111111111111111111111111111";
    app.state
        .tournament_store
        .create(TournamentRecord::new(id, "Held event", 0))
        .await;
    app.state
        .tournament_store
        .update(id, |t| t.players = vec![player.to_string()])
        .await;
    let uri = format!("/admin/tournament/{id}/remove-from-prizes");
    let ask = |token: &str, wallet: &str| json!({ "wallet": wallet, "note": "test", "admin_token": token });

    let (status, _) = app
        .post_json(&uri, &ask("test-admin-token", player))
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no admin session");
    let (status, _) = app.post_json_admin(&uri, &ask("wrong", player)).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "wrong admin token");
    let (status, _) = app
        .post_json_admin(&uri, &json!({ "wallet": player }))
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no admin token");
    let (status, _) = app
        .post_json_admin(
            "/admin/tournament/999999/remove-from-prizes",
            &ask("test-admin-token", player),
        )
        .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = app
        .post_json_admin(
            &uri,
            &ask(
                "test-admin-token",
                "So11111111111111111111111111111111111111112",
            ),
        )
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not a player in the event");

    // This server has no review key, so nothing is sent and nothing is recorded.
    let (status, _) = app
        .post_json_admin(&uri, &ask("test-admin-token", player))
        .await?;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let t = app
        .state
        .tournament_store
        .get(id)
        .await
        .context("seeded event")?;
    assert!(t.fair_play_removed.is_empty());

    app.state
        .tournament_store
        .update(id, |t| t.prizes_distributed = true)
        .await;
    let (status, _) = app
        .post_json_admin(&uri, &ask("test-admin-token", player))
        .await?;
    assert_eq!(status, StatusCode::CONFLICT, "the prizes are already paid");
    Ok(())
}

// A held wager is listed for the admin, and deciding it needs the admin token.
#[tokio::test]
async fn held_wagers_are_listed_and_deciding_needs_the_admin_token() -> anyhow::Result<()> {
    use backend::signing::wager_hold::{record_hold, NewHold};
    let app = spawn_app().await?;
    let (status, body) = app.get_admin("/admin/dispute/wagers/held").await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["wagers"], json!([]));

    let (white, black) = (
        "11111111111111111111111111111111",
        "So11111111111111111111111111111111111111112",
    );
    record_hold(
        &app.state.store.pool(),
        NewHold {
            game_id: 77,
            white,
            black,
            winner: Some(black),
            wager_lamports: 500_000_000,
            reason: "flagged",
            sig: "sig",
        },
    )
    .await?;
    let (status, body) = app.get_admin("/admin/dispute/wagers/held").await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["wagers"][0]["game_id"], "77");
    assert_eq!(body["wagers"][0]["winner"], black);

    let decide = |token: &str, decision: &str| json!({ "decision": decision, "note": "test", "admin_token": token });
    let (status, _) = app
        .post_json(
            "/admin/dispute/wagers/77/decide",
            &decide("test-admin-token", "white"),
        )
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no admin session");
    let (status, _) = app
        .post_json_admin("/admin/dispute/wagers/77/decide", &decide("wrong", "white"))
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "wrong admin token");
    let (status, _) = app
        .post_json_admin(
            "/admin/dispute/wagers/78/decide",
            &decide("test-admin-token", "white"),
        )
        .await?;
    assert_eq!(status, StatusCode::NOT_FOUND, "no hold on that game");
    let (status, _) = app
        .post_json_admin(
            "/admin/dispute/wagers/77/decide",
            &decide("test-admin-token", "maybe"),
        )
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // No review key on this server: nothing is decided.
    let (status, _) = app
        .post_json_admin(
            "/admin/dispute/wagers/77/decide",
            &decide("test-admin-token", "white"),
        )
        .await?;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (_, body) = app.get_admin("/admin/dispute/wagers/held").await?;
    assert_eq!(body["wagers"].as_array().map(Vec::len), Some(1));
    Ok(())
}

// Fair play cases are listed for the admin, and closing one needs the admin token.
#[tokio::test]
async fn fair_play_cases_are_listed_and_closing_one_needs_the_admin_token() -> anyhow::Result<()> {
    use backend::signing::fair_play_cases::{open, NewCase};
    let app = spawn_app().await?;
    let (status, body) = app.get_admin("/admin/anti-cheat/cases?open=true").await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["cases"], json!([]));
    let (status, _) = app.get("/admin/anti-cheat/cases").await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no admin session");

    let wallets = ["A".to_string(), "B".to_string()];
    open(
        &app.state.store.pool(),
        NewCase {
            kind: "linked_players",
            game_id: Some(42),
            tournament_id: None,
            wallets: &wallets,
            note: "same device",
            dedupe_key: "linked:42".into(),
        },
    )
    .await?;
    let (_, body) = app.get_admin("/admin/anti-cheat/cases?open=true").await?;
    assert_eq!(body["cases"][0]["kind"], "linked_players");
    assert_eq!(body["cases"][0]["game_id"], "42");
    assert_eq!(body["cases"][0]["wallets"], json!(["A", "B"]));
    let id = body["cases"][0]["id"].as_i64().context("case id")?;

    let uri = format!("/admin/anti-cheat/cases/{id}/close");
    let close = |token: &str, decision: &str| json!({ "decision": decision, "note": "friends", "admin_token": token });
    let (status, _) = app
        .post_json(&uri, &close("test-admin-token", "no_action"))
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no admin session");
    let (status, _) = app
        .post_json_admin(&uri, &close("wrong", "no_action"))
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "wrong admin token");
    let (status, _) = app
        .post_json_admin(&uri, &close("test-admin-token", "maybe"))
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = app
        .post_json_admin(&uri, &close("test-admin-token", "no_action"))
        .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = app
        .post_json_admin(&uri, &close("test-admin-token", "no_action"))
        .await?;
    assert_eq!(status, StatusCode::CONFLICT, "already closed");

    let (_, body) = app.get_admin("/admin/anti-cheat/cases?open=true").await?;
    assert_eq!(body["cases"], json!([]));
    let (_, body) = app.get_admin("/admin/anti-cheat/cases").await?;
    assert_eq!(body["cases"][0]["decision"], "no_action");
    assert_eq!(body["cases"][0]["decision_note"], "friends");
    Ok(())
}

// A held game goes from hold to appeal: the player explains, the admin writes and reads
// the case file, the hold is decided, the player appeals and the admin decides it.
#[tokio::test]
async fn a_held_game_goes_from_hold_to_appeal() -> anyhow::Result<()> {
    use backend::signing::fair_play_reviews::{record_decision, wager_outcome, Subject};
    use backend::signing::wager_hold::{record_hold, NewHold};
    let app = spawn_app().await?;
    let (white, black, stranger) = (
        "11111111111111111111111111111111",
        "So11111111111111111111111111111111111111112",
        "SysvarC1ock11111111111111111111111111111111",
    );
    let pool = app.state.store.pool();
    record_hold(
        &pool,
        NewHold {
            game_id: 88,
            white,
            black,
            winner: Some(white),
            wager_lamports: 500_000_000,
            reason: "flagged",
            sig: "sig",
        },
    )
    .await?;

    let (status, _) = app.get("/fair-play/reviews").await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no login");
    let (status, body) = app.get_as("/fair-play/reviews", white).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reviews"][0]["subject"], "game:88");
    assert_eq!(body["reviews"][0]["status"], "under_review");
    assert_eq!(body["reviews"][0]["can_explain"], true);
    let (_, body) = app.get_as("/fair-play/reviews", stranger).await?;
    assert_eq!(body["reviews"], json!([]));

    let say = |text: &str| json!({ "subject": "game:88", "text": text });
    let (status, _) = app
        .post_json_as("/fair-play/statement", stranger, &say("hi"))
        .await?;
    assert_eq!(status, StatusCode::FORBIDDEN, "not their game");
    let (status, _) = app
        .post_json_as("/fair-play/statement", white, &say(""))
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = app
        .post_json_as(
            "/fair-play/statement",
            white,
            &json!({ "subject": "board:1", "text": "x" }),
        )
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = app
        .post_json_as("/fair-play/statement", white, &say("I study this opening"))
        .await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = app
        .post_json_as("/fair-play/appeal", white, &say("no"))
        .await?;
    assert_eq!(status, StatusCode::FORBIDDEN, "nothing decided yet");

    let message =
        json!({ "subject": "game:88", "wallet": white, "body": "Which club do you play at?" });
    let (status, _) = app
        .post_json("/admin/anti-cheat/messages", &message)
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no admin session");
    let (status, body) = app
        .post_json_admin("/admin/anti-cheat/messages", &message)
        .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, file) = app
        .get_admin("/admin/anti-cheat/case-file?subject=game:88")
        .await?;
    assert_eq!(status, StatusCode::OK, "{file}");
    assert_eq!(file["hold"]["reason"], "flagged");
    let bodies: Vec<&str> = file["messages"]
        .as_array()
        .context("messages")?
        .iter()
        .filter_map(|m| m["body"].as_str())
        .collect();
    assert_eq!(
        bodies,
        vec!["I study this opening", "Which club do you play at?"]
    );
    let (status, _) = app
        .get_admin("/admin/anti-cheat/case-file?subject=nothing")
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The decision as the hold route records it (the on-chain part needs devnet).
    backend::signing::wager_hold::record_decision(&pool, 88, "black", "", "sig").await?;
    for wallet in [white, black] {
        record_decision(&pool, Subject::Game(88), wallet, wager_outcome("black")).await;
    }
    let (_, body) = app.get_as("/fair-play/reviews", white).await?;
    assert_eq!(body["reviews"][0]["status"], "decided");
    assert_eq!(body["reviews"][0]["outcome"], wager_outcome("black"));
    assert_eq!(body["reviews"][0]["can_appeal"], true);
    let (status, body) = app
        .post_json_as(
            "/fair-play/appeal",
            white,
            &say("Please look at my rating history"),
        )
        .await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = app
        .post_json_as("/fair-play/appeal", white, &say("again"))
        .await?;
    assert_eq!(status, StatusCode::FORBIDDEN, "one appeal");

    let (status, body) = app.get_admin("/admin/anti-cheat/appeals?open=true").await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["appeals"][0]["wallet"], white);
    let id = body["appeals"][0]["id"].as_i64().context("appeal id")?;
    let uri = format!("/admin/anti-cheat/appeals/{id}/decide");
    let (status, _) = app
        .post_json(&uri, &json!({ "decision": "decision_stands" }))
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no admin session");
    let (status, _) = app
        .post_json_admin(&uri, &json!({ "decision": "maybe" }))
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let decide = json!({ "decision": "decision_stands", "note": "engine moves at every turn" });
    let (status, body) = app.post_json_admin(&uri, &decide).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = app.post_json_admin(&uri, &decide).await?;
    assert_eq!(status, StatusCode::CONFLICT);
    let (_, body) = app.get_as("/fair-play/reviews", white).await?;
    assert_eq!(
        body["reviews"][0]["outcome"],
        "Your appeal was read: the decision stands."
    );
    assert_eq!(body["reviews"][0]["appeal"]["status"], "decision_stands");
    Ok(())
}

// A player reports the opponent of a game they played; nobody else can, and the admin
// panel lists the report.
#[tokio::test]
async fn a_player_reports_the_opponent_and_the_admin_sees_it() -> anyhow::Result<()> {
    let app = spawn_app().await?;
    let (white, black, stranger) = (
        "11111111111111111111111111111111",
        "So11111111111111111111111111111111111111112",
        "SysvarC1ock11111111111111111111111111111111",
    );
    sqlx::query(
        "INSERT INTO games (id, player_white, player_black, status, end_time)
         VALUES ('501', ?, ?, 'completed', strftime('%s','now'))",
    )
    .bind(white)
    .bind(black)
    .execute(&app.state.store.pool())
    .await?;
    let report = json!({ "game_id": "501", "reason": "moves too fast" });

    let (status, _) = app.post_json("/fair-play/report", &report).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no login");
    let (status, _) = app
        .post_json_as("/fair-play/report", stranger, &report)
        .await?;
    assert_eq!(status, StatusCode::FORBIDDEN, "not a player of the game");
    let (status, body) = app
        .post_json_as("/fair-play/report", white, &report)
        .await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _) = app
        .post_json_as("/fair-play/report", white, &report)
        .await?;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "a second report of the same game changes nothing"
    );

    let (status, body) = app.get_admin("/admin/anti-cheat/player-reports").await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reports = body["reports"].as_array().context("reports list")?;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["reported"], black);
    assert_eq!(reports[0]["reason"], "moves too fast");
    Ok(())
}

/// Mirrors what the settlement worker does when a tournament game settles on-chain:
/// it hands the orchestrator the Game's id, players and result.
async fn settle(
    tx: &tokio::sync::mpsc::Sender<OrchestratorEvent>,
    tournament_id: u64,
    game_id: u64,
    white: &str,
    black: &str,
    outcome: GameOutcome,
) -> anyhow::Result<()> {
    tx.send(OrchestratorEvent::GameEnded {
        tournament_id,
        game_id,
        white: white.to_string(),
        black: black.to_string(),
        outcome,
    })
    .await
    .context("test setup failed")?;

    Ok(())
}

/// Waits for the orchestrator (a separate task) to apply queued events.
async fn wait_until<F: Fn(&TournamentRecord) -> anyhow::Result<bool>>(
    app: &TestApp,
    id: u64,
    done: F,
) -> anyhow::Result<TournamentRecord> {
    for _ in 0..200 {
        let t = app
            .state
            .tournament_store
            .get(id)
            .await
            .context("test setup failed")?;
        if done(&t)? {
            return Ok(t);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    anyhow::bail!("orchestrator did not reach the expected state")
}

#[tokio::test]
async fn swiss_tournament_runs_end_to_end_from_settled_games() -> anyhow::Result<()> {
    use backend::signing::storage::tournament::TournamentStatus;
    use swiss_pairing::MatchResult;

    let app = spawn_app().await?;
    let tournament_id = 9200_u64;
    let rounds = 3u8;

    let mut record = TournamentRecord::with_config(
        tournament_id,
        "Settled Swiss".to_string(),
        0,
        0,
        7,
        [5000, 3000, 2000, 0, 0, 0, 0, 0, 0, 0],
        TournamentFormat::Swiss { rounds },
        None,
        None,
        Some(2),
        None,
        false,
    );
    record.max_players = 7;
    app.state.tournament_store.create(record).await;
    // Odd field: every round has exactly one bye.
    let players = ["a", "b", "c", "d", "e", "f", "g"];
    seed_players(
        &app,
        tournament_id,
        players
            .iter()
            .enumerate()
            .map(|(i, p)| (*p, 2000 - i as u32 * 50)),
    )
    .await;

    let (status, body) = app
        .post_json_admin(
            &format!("/admin/tournament/{tournament_id}/initialize-swiss"),
            &json!({}),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "initialize-swiss: {body}");

    // No chain config: this exercises the off-chain half of the orchestrator.
    let tx = spawn_orchestrator(
        (*app.state.tournament_store).clone(),
        app.state.swiss_service.clone(),
        None,
        &app.state.shutdown,
    );

    for round in 1..=rounds {
        let (_, pairings) = app
            .get(&format!("/tournament/{tournament_id}/pairings/{round}"))
            .await?;
        let boards = pairings["pairings"]
            .as_array()
            .context("test setup failed")?
            .clone();
        assert_eq!(boards.len(), 3, "round {round}: {pairings}");
        assert_eq!(
            pairings["byes"]
                .as_array()
                .context("test setup failed")?
                .len(),
            1,
            "round {round}"
        );

        // Every paired player is told to play their board's deterministic game.
        for b in &boards {
            let board = b["board"].as_u64().context("test setup failed")? as u16;
            let game_id = TournamentStore::swiss_game_id(tournament_id, round, board)
                .context("test setup failed")?;
            for (side, color) in [("white", "white"), ("black", "black")] {
                let player = b[side].as_str().context("test setup failed")?;
                let (_, s) = app
                    .get(&format!(
                        "/tournament/{tournament_id}/my-status?player={player}"
                    ))
                    .await?;
                assert_eq!(
                    s["state"],
                    json!("MatchReady"),
                    "{player} round {round}: {s}"
                );
                assert_eq!(s["match"]["game_id"], json!(game_id), "{player}: {s}");
                assert_eq!(s["match"]["your_color"], json!(color));
            }
        }

        // The round cannot be skipped while boards are open.
        let (status, _) = app
            .post_json_admin(
                &format!("/admin/tournament/{tournament_id}/advance-round"),
                &json!({}),
            )
            .await?;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "round {round} skipped while open"
        );

        // A game whose on-chain players don't match the pairing is ignored.
        let first = &boards[0];
        let first_board = first["board"].as_u64().context("test setup failed")? as u16;
        let first_game = TournamentStore::swiss_game_id(tournament_id, round, first_board)
            .context("test setup failed")?;
        settle(
            &tx,
            tournament_id,
            first_game,
            first["black"].as_str().context("test setup failed")?,
            first["white"].as_str().context("test setup failed")?,
            GameOutcome::WhiteWin,
        )
        .await?;

        for (i, b) in boards.iter().enumerate() {
            let board = b["board"].as_u64().context("test setup failed")? as u16;
            let result = if i == 0 {
                GameOutcome::WhiteWin
            } else {
                GameOutcome::Draw
            };
            let game_id = TournamentStore::swiss_game_id(tournament_id, round, board)
                .context("test setup failed")?;
            let (white, black) = (
                b["white"].as_str().context("test setup failed")?,
                b["black"].as_str().context("test setup failed")?,
            );
            settle(&tx, tournament_id, game_id, white, black, result).await?;
            // A settlement retry for the same game is harmless.
            settle(&tx, tournament_id, game_id, white, black, result).await?;

            if round == rounds && i + 1 < boards.len() {
                let t = wait_until(&app, tournament_id, |t| {
                    Ok({
                        t.swiss().context("test setup failed")?.results.len()
                            == (round as usize - 1) * 3 + i + 1
                    })
                })
                .await?;
                assert_eq!(
                    t.status,
                    TournamentStatus::Active,
                    "final round must not complete before its last board"
                );
            }
        }

        let t = wait_until(&app, tournament_id, |t| {
            Ok({
                let sd = t.swiss().context("test setup failed")?;
                sd.round_complete(round) && (sd.current_round > round || round == rounds)
            })
        })
        .await?;
        let sd = t.swiss().context("test setup failed")?;
        assert_eq!(
            sd.results.len(),
            round as usize * 3,
            "one result per board, no duplicates"
        );
        let first_result = sd
            .results
            .iter()
            .find(|(r, b, _)| *r == round && *b == first_board)
            .context("test setup failed")?;
        assert_eq!(
            first_result.2,
            MatchResult::WhiteWin,
            "mismatched-player result was ignored"
        );
    }

    let t = app
        .state
        .tournament_store
        .get(tournament_id)
        .await
        .context("test setup failed")?;
    assert_eq!(t.status, TournamentStatus::Completed);
    let standings = &t.swiss().context("test setup failed")?.standings;
    assert_eq!(t.winner.as_deref(), Some(standings[0].player_id.as_str()));
    assert_eq!(
        t.seventh_place.as_deref(),
        Some(standings[6].player_id.as_str())
    );
    let mut byes: Vec<String> = t
        .swiss()
        .context("test setup failed")?
        .rounds
        .iter()
        .flat_map(|r| r.byes.clone())
        .collect();
    byes.sort();
    byes.dedup();
    assert_eq!(byes.len(), rounds as usize, "nobody gets a second bye");

    // A completed event takes no further results.
    let (status, _) = app
        .post_json_admin(
            &format!("/admin/tournament/{tournament_id}/result"),
            &json!({ "round": rounds, "board": 1, "result": "0-1" }),
        )
        .await?;
    assert_eq!(status, StatusCode::CONFLICT);

    Ok(())
}

#[tokio::test]
async fn admin_views_show_swiss_boards_and_hide_private_fields() -> anyhow::Result<()> {
    let app = spawn_app().await?;
    let tournament_id = 9300_u64;
    let mut record = TournamentRecord::with_config(
        tournament_id,
        "Private Swiss".to_string(),
        0,
        0,
        4,
        [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
        TournamentFormat::Swiss { rounds: 2 },
        None,
        None,
        Some(2),
        None,
        false,
    );
    record.password_hash = Some("argon2-hash-must-not-leak".into());
    record.node_ids.insert("p0".into(), "node-p0".into());
    app.state.tournament_store.create(record).await;
    seed_players(
        &app,
        tournament_id,
        [("p0", 2000), ("p1", 1900), ("p2", 1800), ("p3", 1700)],
    )
    .await;

    let (status, _) = app
        .post_json_admin(
            &format!("/admin/tournament/{tournament_id}/initialize-swiss"),
            &json!({}),
        )
        .await?;
    assert_eq!(status, StatusCode::OK);

    let (status, detail) = app.get(&format!("/api/tournament/{tournament_id}")).await?;
    assert_eq!(status, StatusCode::OK);
    assert!(detail.get("password_hash").is_none(), "{detail}");
    assert!(detail.get("node_ids").is_none(), "{detail}");
    assert_eq!(detail["is_private"], json!(true));

    let (status, bracket) = app
        .get(&format!("/api/tournament/{tournament_id}/bracket"))
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        bracket["current_round"],
        json!(0),
        "0-based like bracket rounds"
    );
    let matches = bracket["matches"].as_array().context("test setup failed")?;
    assert_eq!(matches.len(), 2, "{bracket}");
    for m in matches {
        assert_eq!(m["round"], json!(0));
        assert_eq!(m["status"], json!("Active"));
        let board = m["board"].as_u64().context("test setup failed")? as u16;
        assert_eq!(
            m["game_id"],
            json!(TournamentStore::swiss_game_id(tournament_id, 1, board))
        );
    }

    // A decided board shows as completed with its winner.
    let board = matches[0]["board"].as_u64().context("test setup failed")?;
    let white = matches[0]["player_white"].clone();
    let (status, _) = app
        .post_json_admin(
            &format!("/admin/tournament/{tournament_id}/result"),
            &json!({ "round": 1, "board": board, "result": "1-0" }),
        )
        .await?;
    assert_eq!(status, StatusCode::OK);
    let (_, bracket) = app
        .get(&format!("/api/tournament/{tournament_id}/bracket"))
        .await?;
    let decided = bracket["matches"]
        .as_array()
        .context("test setup failed")?
        .iter()
        .find(|m| m["board"].as_u64() == Some(board))
        .context("test setup failed")?;
    assert_eq!(decided["status"], json!("Completed"));
    assert_eq!(decided["winner"], white);

    Ok(())
}

#[tokio::test]
async fn start_route_explains_partial_brackets_and_starts_swiss() -> anyhow::Result<()> {
    let mut app = spawn_app().await?;
    // Stands in for the scheduler, which starts an event on-chain before pairing it.
    let (trigger, mut queued) = tokio::sync::mpsc::channel(4);
    app.state.tournament_trigger = Some(trigger);

    // A 4-player bracket with 3 registered cannot start on-chain: clear 409.
    let bracket_id = 9400_u64;
    app.state
        .tournament_store
        .create(TournamentRecord::with_config(
            bracket_id,
            "Bracket".to_string(),
            0,
            0,
            4,
            [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
            TournamentFormat::SingleElimination,
            None,
            None,
            None,
            None,
            false,
        ))
        .await;
    seed_players(&app, bracket_id, [("a", 2000), ("b", 1900), ("c", 1800)]).await;
    let (status, _) = app
        .post_json_admin(&format!("/admin/tournament/{bracket_id}/start"), &json!({}))
        .await?;
    assert_eq!(status, StatusCode::CONFLICT);

    // Swiss starts at its minimum through the same route.
    let swiss_id = 9401_u64;
    app.state
        .tournament_store
        .create(TournamentRecord::with_config(
            swiss_id,
            "Swiss".to_string(),
            0,
            0,
            8,
            [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
            TournamentFormat::Swiss { rounds: 3 },
            None,
            None,
            Some(2),
            None,
            false,
        ))
        .await;
    seed_players(
        &app,
        swiss_id,
        [("p0", 2000), ("p1", 1900), ("p2", 1800), ("p3", 1700)],
    )
    .await;
    let (status, body) = app
        .post_json_admin(&format!("/admin/tournament/{swiss_id}/start"), &json!({}))
        .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["queued"], json!(true));
    assert!(
        matches!(
            queued.try_recv(),
            Ok(TournamentTrigger::AdminStart { tournament_id }) if tournament_id == swiss_id
        ),
        "the start was not handed to the scheduler"
    );

    // A started tournament cannot be started again.
    app.state
        .tournament_store
        .update_status(swiss_id, TournamentStatus::Active)
        .await;
    let (status, _) = app
        .post_json_admin(&format!("/admin/tournament/{swiss_id}/start"), &json!({}))
        .await?;
    assert_eq!(status, StatusCode::CONFLICT);

    Ok(())
}

/// Match `index` as the public bracket view shows it.
async fn bracket_match(app: &TestApp, id: u64, index: usize) -> anyhow::Result<Value> {
    Ok({
        let (status, bracket) = app.get(&format!("/api/tournament/{id}/bracket")).await?;
        assert_eq!(status, StatusCode::OK);
        bracket["matches"][index].clone()
    })
}

async fn my_status(app: &TestApp, id: u64, player: &str) -> anyhow::Result<Value> {
    Ok({
        let (status, s) = app
            .get(&format!("/tournament/{id}/my-status?player={player}"))
            .await?;
        assert_eq!(status, StatusCode::OK);
        s
    })
}

#[tokio::test]
async fn bracket_runs_end_to_end_from_settled_games_replaying_draws() -> anyhow::Result<()> {
    use backend::signing::elimination::MAX_REPLAYS;
    use backend::signing::storage::tournament::{ResultSource, TournamentStatus};

    let app = spawn_app().await?;
    let tournament_id = 9500_u64;
    app.state
        .tournament_store
        .create(TournamentRecord::with_config(
            tournament_id,
            "Settled Bracket".to_string(),
            0,
            0,
            4,
            [5000, 3000, 1500, 500, 0, 0, 0, 0, 0, 0],
            TournamentFormat::SingleElimination,
            None,
            None,
            None,
            None,
            false,
        ))
        .await;
    // Registered out of rating order; starting seeds them.
    seed_players(
        &app,
        tournament_id,
        [("d", 1700), ("b", 1900), ("a", 2000), ("c", 1800)],
    )
    .await;
    // What the scheduler does once the on-chain start has landed.
    app.state
        .tournament_store
        .start_tournament(tournament_id)
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))
        .context("test setup failed")?;
    // No chain config: this exercises the off-chain half of the orchestrator.
    let tx = spawn_orchestrator(
        (*app.state.tournament_store).clone(),
        app.state.swiss_service.clone(),
        None,
        &app.state.shutdown,
    );

    // Round one plays the best seed against the worst.
    let semi = bracket_match(&app, tournament_id, 0).await?;
    assert_eq!(semi["player_white"], json!("a"), "{semi}");
    assert_eq!(semi["player_black"], json!("d"), "{semi}");
    let first_game = semi["game_id"].as_u64().context("test setup failed")?;
    let s = my_status(&app, tournament_id, "a").await?;
    assert_eq!(s["state"], json!("MatchReady"), "{s}");
    assert_eq!(s["match"]["game_id"], json!(first_game));
    assert_eq!(s["match"]["your_color"], json!("white"));

    // A drawn game is replayed under a new id with colours reversed.
    settle(&tx, tournament_id, first_game, "a", "d", GameOutcome::Draw).await?;
    wait_until(&app, tournament_id, |t| {
        Ok(t.elimination().context("test setup failed")?.matches[0].drawn_games == 1)
    })
    .await?;
    let s = my_status(&app, tournament_id, "a").await?;
    assert_eq!(s["state"], json!("MatchReady"), "{s}");
    assert_eq!(s["match"]["your_color"], json!("black"));
    let replay = s["match"]["game_id"]
        .as_u64()
        .context("test setup failed")?;
    assert_ne!(replay, first_game);

    // A retried settlement of the drawn game changes nothing; the replay decides.
    settle(&tx, tournament_id, first_game, "a", "d", GameOutcome::Draw).await?;
    settle(&tx, tournament_id, replay, "d", "a", GameOutcome::WhiteWin).await?;
    let t = wait_until(&app, tournament_id, |t| {
        Ok(t.elimination().context("test setup failed")?.matches[0].is_decided())
    })
    .await?;
    let decided = &t.elimination().context("test setup failed")?.matches[0];
    assert_eq!(decided.winner.as_deref(), Some("d"));
    assert_eq!(
        decided.drawn_games, 1,
        "the retried draw is not counted twice"
    );
    assert_eq!(t.fourth_place.as_deref(), Some("a"));
    assert_eq!(
        my_status(&app, tournament_id, "a").await?["state"],
        json!("Eliminated")
    );

    // Every game of the other semifinal drawn: the higher seed goes through.
    for game in 0..=MAX_REPLAYS {
        let m = bracket_match(&app, tournament_id, 1).await?;
        let (white, black) = (
            m["player_white"]
                .as_str()
                .context("test setup failed")?
                .to_string(),
            m["player_black"]
                .as_str()
                .context("test setup failed")?
                .to_string(),
        );
        let expected_white = if game % 2 == 0 { "b" } else { "c" };
        assert_eq!(white, expected_white, "colours alternate: {m}");
        let game_id = m["game_id"].as_u64().context("test setup failed")?;
        settle(
            &tx,
            tournament_id,
            game_id,
            &white,
            &black,
            GameOutcome::Draw,
        )
        .await?;
        wait_until(&app, tournament_id, |t| {
            Ok(
                {
                    t.elimination().context("test setup failed")?.matches[1].drawn_games == game + 1
                },
            )
        })
        .await?;
    }
    let t = app
        .state
        .tournament_store
        .get(tournament_id)
        .await
        .context("test setup failed")?;
    let tiebreak = &t.elimination().context("test setup failed")?.matches[1];
    assert_eq!(tiebreak.winner.as_deref(), Some("b"));
    assert_eq!(tiebreak.result_source, Some(ResultSource::SeedTiebreak));
    assert_eq!(t.third_place.as_deref(), Some("c"));

    // The final: a game with the wrong players is ignored, the right one decides.
    let final_match = bracket_match(&app, tournament_id, 2).await?;
    let (white, black) = (
        final_match["player_white"]
            .as_str()
            .context("test setup failed")?
            .to_string(),
        final_match["player_black"]
            .as_str()
            .context("test setup failed")?
            .to_string(),
    );
    assert_eq!(
        (white.as_str(), black.as_str()),
        ("d", "b"),
        "{final_match}"
    );
    let final_game = final_match["game_id"]
        .as_u64()
        .context("test setup failed")?;
    assert_eq!(
        my_status(&app, tournament_id, "b").await?["state"],
        json!("MatchReady")
    );
    settle(
        &tx,
        tournament_id,
        final_game,
        &black,
        &white,
        GameOutcome::WhiteWin,
    )
    .await?;
    settle(
        &tx,
        tournament_id,
        final_game,
        &white,
        &black,
        GameOutcome::BlackWin,
    )
    .await?;
    let t = wait_until(&app, tournament_id, |t| {
        Ok(t.status == TournamentStatus::Completed)
    })
    .await?;
    assert_eq!(t.winner.as_deref(), Some("b"));
    assert_eq!(t.second_place.as_deref(), Some("d"));
    assert_eq!(
        my_status(&app, tournament_id, "b").await?["state"],
        json!("Champion")
    );

    // Spectators see each match's deciding game, all finished.
    let (status, games) = app
        .get(&format!("/api/tournament/{tournament_id}/games"))
        .await?;
    assert_eq!(status, StatusCode::OK);
    let games = games["games"].as_array().context("test setup failed")?;
    assert_eq!(games.len(), 3, "{games:?}");
    assert!(
        games.iter().all(|g| g["state"] == json!("finished")),
        "{games:?}"
    );

    // A completed bracket takes no further results.
    let (status, _) = app
        .post_json_admin(
            &format!("/admin/tournament/{tournament_id}/record-result"),
            &json!({ "match_index": 2, "winner": "d", "loser": "b" }),
        )
        .await?;
    assert_eq!(status, StatusCode::CONFLICT);

    Ok(())
}

#[tokio::test]
async fn admin_results_and_round_advances_follow_the_format() -> anyhow::Result<()> {
    let app = spawn_app().await?;
    let (bracket_id, swiss_id) = (9600_u64, 9601_u64);
    for (id, format) in [
        (bracket_id, TournamentFormat::SingleElimination),
        (swiss_id, TournamentFormat::Swiss { rounds: 2 }),
    ] {
        app.state
            .tournament_store
            .create(TournamentRecord::with_config(
                id,
                "Admin".to_string(),
                0,
                0,
                4,
                [6000, 3000, 1000, 0, 0, 0, 0, 0, 0, 0],
                format,
                None,
                None,
                Some(2),
                None,
                false,
            ))
            .await;
        seed_players(
            &app,
            id,
            [("p0", 2000), ("p1", 1900), ("p2", 1800), ("p3", 1700)],
        )
        .await;
    }
    app.state
        .tournament_store
        .start_tournament(bracket_id)
        .await
        .map_err(|error| anyhow::anyhow!("{error:?}"))
        .context("test setup failed")?;
    let (status, _) = app
        .post_json_admin(
            &format!("/admin/tournament/{swiss_id}/initialize-swiss"),
            &json!({}),
        )
        .await?;
    assert_eq!(status, StatusCode::OK);

    let result =
        |winner: &str, loser: &str| json!({ "match_index": 0, "winner": winner, "loser": loser });
    let record_result = |id: u64| format!("/admin/tournament/{id}/record-result");

    // Bracket results are checked against the match's seats.
    let (status, _) = app
        .post_json_admin(&record_result(bracket_id), &result("p0", "p1"))
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST, "p1 is not in match 0");
    let (status, _) = app
        .post_json_admin(&record_result(bracket_id), &result("p3", "p0"))
        .await?;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = app
        .post_json_admin(&record_result(bracket_id), &result("p0", "p3"))
        .await?;
    assert_eq!(status, StatusCode::CONFLICT, "match 0 is already decided");
    let t = app
        .state
        .tournament_store
        .get(bracket_id)
        .await
        .context("test setup failed")?;
    assert_eq!(
        t.elimination().context("test setup failed")?.matches[2]
            .player_white
            .as_deref(),
        Some("p3")
    );

    // Swiss boards have their own result route; brackets have no rounds to advance.
    let (status, _) = app
        .post_json_admin(&record_result(swiss_id), &result("p0", "p3"))
        .await?;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = app
        .post_json_admin(
            &format!("/admin/tournament/{bracket_id}/advance-round"),
            &json!({}),
        )
        .await?;
    assert_eq!(status, StatusCode::CONFLICT);

    Ok(())
}

/// Registers players directly in the store. `POST /tournament/{id}/join` requires a
/// wallet JWT matching the player (`RequireWallet`), which these chain-free tests
/// don't mint; everything after registration still goes over HTTP.
async fn seed_players(app: &TestApp, id: u64, players: impl IntoIterator<Item = (&str, u32)>) {
    let players: Vec<(String, u32)> = players
        .into_iter()
        .map(|(p, elo)| (p.to_string(), elo))
        .collect();
    assert!(
        app.state
            .tournament_store
            .update(id, |t| {
                for (p, elo) in players {
                    t.players.push(p);
                    t.player_elos.push(elo);
                }
            })
            .await
    );
}
