//! The public Solana Actions (Blinks) endpoints, in process and without a chain.
//!
//! What runs here: the cards other sites load, the refusals given before any
//! transaction is built, the cross-site headers, and the rule that the registration
//! callback admits nobody the chain has not confirmed. The paths that build and land
//! real transactions run against devnet in `tournament_live.rs`.

mod common;

use anyhow::Context as _;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use backend::signing::storage::tournament::{TournamentRecord, TournamentStatus};
use serde_json::{json, Value};
use tower::ServiceExt;

const DIAL_TO: &str = "https://dial.to";
/// A well-formed wallet that holds nothing; nothing here reaches the chain with it.
const WALLET: &str = "9jpjASzudVvpbgw5G7zCf7o6EvCw4ejRVcEN1aBLq4Kd";
/// A well-formed transaction signature for a transaction that does not exist.
const SIGNATURE: &str =
    "5VERv8NMvzbJMEkV8xnrLkEaWRtSz9CosKDYjCJjBRnbJLgp8uirBgmQpjKhoR4tjF3ZpRzrFmBV6UjKdiSZkQUW";

async fn open_tournament(app: &common::TestApp, id: u64) {
    let mut record = TournamentRecord::new(id, "Friday Knockout", 0);
    record.max_players = 4;
    app.state.tournament_store.create(record).await;
}

/// Sends `request` from dial.to, returning the status, headers and JSON body.
async fn from_dial_to(
    app: &common::TestApp,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> anyhow::Result<(StatusCode, HeaderMap, Value)> {
    let mut builder = Request::builder()
        .uri(uri)
        .method(method)
        .header("origin", DIAL_TO);
    let body = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&value)?)
        }
        None => Body::empty(),
    };
    let response = app
        .router()
        .oneshot(builder.body(body).context("build request")?)
        .await
        .context("send request")?;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await?;
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok((status, headers, json))
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

#[tokio::test]
async fn a_join_card_loads_from_any_site_and_offers_registration() -> anyhow::Result<()> {
    let app = common::spawn_app().await?;
    open_tournament(&app, 7001).await;

    let (status, headers, card) =
        from_dial_to(&app, "GET", "/api/actions/tournament/7001", None).await?;
    assert_eq!(status, StatusCode::OK, "{card}");
    assert_eq!(header(&headers, "access-control-allow-origin"), "*");
    assert!(!header(&headers, "x-action-version").is_empty());
    assert!(header(&headers, "x-blockchain-ids").starts_with("solana:"));

    assert_eq!(card["type"], json!("action"));
    assert_eq!(card["label"], json!("Register for free"));
    assert_eq!(
        card["links"]["actions"][0]["href"],
        json!("/api/actions/tournament/7001/register")
    );
    assert!(
        card["description"]
            .as_str()
            .is_some_and(|text| text.contains("0/4 registered")),
        "{card}"
    );

    let (status, headers, _) = from_dial_to(
        &app,
        "OPTIONS",
        "/api/actions/tournament/7001/register",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(header(&headers, "access-control-allow-origin"), "*");
    assert!(header(&headers, "access-control-allow-headers").contains("X-Accept-Action-Version"));
    Ok(())
}

#[tokio::test]
async fn a_missing_tournament_answers_with_a_message() -> anyhow::Result<()> {
    let app = common::spawn_app().await?;
    let (status, headers, body) =
        from_dial_to(&app, "GET", "/api/actions/tournament/424242", None).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(header(&headers, "access-control-allow-origin"), "*");
    assert_eq!(body, json!({ "message": "Tournament not found" }));
    Ok(())
}

#[tokio::test]
async fn registration_is_refused_before_any_transaction_is_built() -> anyhow::Result<()> {
    let app = common::spawn_app().await?;
    open_tournament(&app, 7002).await;
    let register = "/api/actions/tournament/7002/register";

    let (status, _, body) = from_dial_to(
        &app,
        "POST",
        register,
        Some(json!({ "account": "not-a-wallet" })),
    )
    .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!("Invalid wallet address"));

    app.state
        .tournament_store
        .update(7002, |record| record.password_hash = Some("hash".into()))
        .await;
    let (status, _, body) =
        from_dial_to(&app, "POST", register, Some(json!({ "account": WALLET }))).await?;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body["message"]
        .as_str()
        .is_some_and(|text| text.contains("invite-only")));

    app.state
        .tournament_store
        .update(7002, |record| {
            record.password_hash = None;
            record.status = TournamentStatus::Active;
        })
        .await;
    let (status, _, body) =
        from_dial_to(&app, "POST", register, Some(json!({ "account": WALLET }))).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["message"].is_string());

    let (_, _, card) = from_dial_to(&app, "GET", "/api/actions/tournament/7002", None).await?;
    assert_eq!(card["disabled"], json!(true));
    assert_eq!(card["label"], json!("Registration closed"));
    Ok(())
}

#[tokio::test]
async fn the_callback_admits_nobody_the_chain_has_not_confirmed() -> anyhow::Result<()> {
    let app = common::spawn_app().await?;
    open_tournament(&app, 7003).await;
    let confirm = "/api/actions/tournament/7003/register/confirm";

    let (status, _, body) = from_dial_to(
        &app,
        "POST",
        confirm,
        Some(json!({ "account": WALLET, "signature": "garbage" })),
    )
    .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!("Invalid transaction signature"));

    // Before, any confirmed signature put the named wallet on the roster. Now the
    // transaction is read back from Solana, which this app cannot reach.
    let (status, _, body) = from_dial_to(
        &app,
        "POST",
        confirm,
        Some(json!({ "account": WALLET, "signature": SIGNATURE })),
    )
    .await?;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    let record = app
        .state
        .tournament_store
        .get(7003)
        .await
        .context("tournament")?;
    assert!(record.players.is_empty(), "{:?}", record.players);
    Ok(())
}

#[tokio::test]
async fn the_claim_card_waits_for_the_end_of_the_tournament() -> anyhow::Result<()> {
    let app = common::spawn_app().await?;
    open_tournament(&app, 7004).await;
    let (status, _, card) = from_dial_to(
        &app,
        "GET",
        "/api/actions/tournament/7004/claim-prize",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(card["disabled"], json!(true));
    assert_eq!(
        card["label"],
        json!("Prizes are paid when the tournament ends")
    );

    let (status, _, body) = from_dial_to(
        &app,
        "POST",
        "/api/actions/tournament/7004/claim-prize",
        Some(json!({ "account": "not-a-wallet" })),
    )
    .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!("Invalid wallet address"));
    Ok(())
}

#[tokio::test]
async fn the_funding_card_exists_only_for_a_sponsored_prize() -> anyhow::Result<()> {
    let app = common::spawn_app().await?;
    open_tournament(&app, 7005).await;
    let fund = "/api/actions/tournament/7005/fund-prize";

    let (status, _, body) = from_dial_to(&app, "GET", fund, None).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body["message"],
        json!("This tournament has no sponsored prize")
    );

    let (status, _, body) = from_dial_to(
        &app,
        "POST",
        fund,
        Some(json!({ "account": "not-a-wallet" })),
    )
    .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!("Invalid wallet address"));

    let (status, _, body) = from_dial_to(
        &app,
        "POST",
        "/api/actions/tournament/424242/fund-prize",
        Some(json!({ "account": WALLET })),
    )
    .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Tournament not found"));
    Ok(())
}
