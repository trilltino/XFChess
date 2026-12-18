use crate::db::repository::{GameRecord, GameRepository, MoveRecord};
#[path = "admin_reporting.rs"]
mod reporting;
async fn tournament_transactions(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    Ok(Json(json!({
        "tournament_id": id,
        "transactions": state.tournament_store.transactions(id).await,
    })))
}
use crate::signing::AppState;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::Json,
    routing::{get, post},
    Router,
};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{error, info, warn};

#[derive(Clone, Serialize)]
struct IpBanEntry {
    ip: String,
    reason: String,
    banned_at: u64,
}

#[derive(Clone, Serialize)]
struct AuditEntry {
    timestamp: u64,
    actor: String,
    action: String,
    target: String,
    result: String,
}

static IP_BANS: Lazy<Mutex<Vec<IpBanEntry>>> = Lazy::new(|| Mutex::new(Vec::new()));
static AUDIT_LOG: Lazy<Mutex<Vec<AuditEntry>>> = Lazy::new(|| Mutex::new(Vec::new()));

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

async fn add_audit(pool: Option<sqlx::SqlitePool>, action: &str, target: &str, result: &str) {
    let actor = crate::infrastructure::auth_middleware::current_admin_actor();
    let ts = now_secs();
    let entry = AuditEntry {
        timestamp: ts,
        actor: actor.clone(),
        action: action.to_string(),
        target: target.to_string(),
        result: result.to_string(),
    };
    if let Ok(mut log) = AUDIT_LOG.lock() {
        log.push(entry);
        if log.len() > 500 {
            log.remove(0);
        }
    }
    if let Some(pool) = pool {
        if let Err(e) = sqlx::query(
            "INSERT INTO admin_audit_log (ts, actor, action, target, result, method, path, status) \
             VALUES (?, ?, ?, ?, ?, '', '', NULL)",
        )
        .bind(ts as i64)
        .bind(&actor)
        .bind(action)
        .bind(target)
        .bind(result)
        .execute(&pool)
        .await
        {
            error!("[admin] failed to persist audit entry ({action} {target}): {e}");
        }
    }
}

/// Stores a fair play decision in the admin audit log: who made it, on what, and why.
pub(crate) async fn record_admin_decision(
    state: &AppState,
    action: &str,
    target: &str,
    note: &str,
) {
    add_audit(Some(state.store.pool()), action, target, note).await;
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub limit: Option<i32>,
    pub elo_min: Option<i32>,
    pub elo_max: Option<i32>,
    pub kyc: Option<String>,
    pub banned: Option<bool>,
}

#[derive(Deserialize)]
struct BanReq {
    reason: String,
    duration_days: Option<u32>,
}

#[derive(Deserialize)]
struct ForceResignReq {
    winner: String,
}

#[derive(Deserialize)]
struct FlagGameReq {
    reason: String,
}

#[derive(Deserialize)]
struct RefundReq {
    wallet: String,
    lamports: u64,
    reason: String,
    #[serde(default)]
    admin_token: String,
}

#[derive(Deserialize)]
struct IpBanReq {
    ip: String,
    reason: String,
}

#[derive(Deserialize)]
struct AssignDisputeReq {
    reviewer: String,
}

#[derive(Deserialize)]
struct AuditLogQuery {
    limit: Option<usize>,
    tournament_id: Option<u64>,
}

#[derive(Deserialize)]
struct FeeReportQuery {
    period: Option<String>,
    from: Option<i64>,
    to: Option<i64>,
}

#[derive(Deserialize)]
struct TournamentCostRequest {
    max_players: u16,
    format: String,
    #[serde(default)]
    average_moves: u32,
}

#[derive(Deserialize)]
struct DebugGameSearchQuery {
    query: Option<String>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
struct AffordabilityQuery {
    max_players: Option<u16>,
    format: Option<String>,
    average_moves: Option<u32>,
}

pub(crate) fn tournament_cost_estimate(
    max_players: u16,
    format: &str,
    average_moves: u32,
) -> serde_json::Value {
    let games = max_players.saturating_sub(1) as u64;
    let shards = max_players.div_ceil(64) as u64;
    let shard_rent = shards * 34_100_000;
    let match_rent = games * 2_170_000;
    let game_rent = games * 3_400_000;
    let tx_count = if format.eq_ignore_ascii_case("swiss") {
        u64::from(max_players) * 3 + games
    } else {
        u64::from(max_players) * 2 + games * 3
    };
    let base_fees = tx_count * 5_000;
    let priority_fees = tx_count * 200_000 * 10_000 / 1_000_000;
    let er_session = games * 300_000;
    let er_moves = games * u64::from(average_moves) * 5_000;
    let gross =
        shard_rent + match_rent + game_rent + base_fees + priority_fees + er_session + er_moves;
    let refunds = shard_rent + match_rent + game_rent;
    serde_json::json!({
        "gross_lamports": gross,
        "net_lamports": gross.saturating_sub(refunds),
        "working_capital_lamports": gross,
        "per_player_lamports": if max_players == 0 { 0 } else { gross / u64::from(max_players) },
        "rent_lamports": shard_rent + match_rent + game_rent,
        "er_lamports": er_session + er_moves,
        "er_cost_confidence": "modeled",
        "assumptions": {
            "average_moves": average_moves,
            "format": format,
            "rent_refunds_modeled": true
        }
    })
}

async fn predict_tournament_cost(
    State(_state): State<AppState>,
    Json(req): Json<TournamentCostRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    Ok(Json(tournament_cost_estimate(
        req.max_players,
        &req.format,
        req.average_moves,
    )))
}

async fn operator_affordability(
    State(state): State<AppState>,
    Query(q): Query<AffordabilityQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use solana_sdk::signature::Signer;
    let rpc = state.solana_rpc.clone();
    let wallet = state.vps_authority.pubkey();
    let balance = tokio::task::spawn_blocking(move || rpc.get_balance(&wallet))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::BAD_GATEWAY)?;

    // Default to the largest bracket to report conservative affordability.
    let max_players = q.max_players.unwrap_or(256);
    let format = q.format.as_deref().unwrap_or("SingleElimination");
    let average_moves = q.average_moves.unwrap_or(40);
    let estimate = tournament_cost_estimate(max_players, format, average_moves);
    let required = estimate
        .get("working_capital_lamports")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(u64::MAX);

    Ok(Json(json!({
        "wallet": wallet.to_string(),
        "balance_lamports": balance,
        "balance_sol": balance as f64 / 1e9,
        "predicted_for": { "max_players": max_players, "format": format, "average_moves": average_moves },
        "required_working_capital_lamports": required,
        "covers_prediction": balance >= required
    })))
}

#[derive(Deserialize)]
struct SaveTemplateReq {
    name: String,
    data: serde_json::Value,
}

async fn list_templates(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let pool = state.store.pool();
    let rows: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT name, data_json, created_at, updated_at FROM tournament_templates ORDER BY name",
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| {
        error!("[admin] failed to list templates: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    let templates: Vec<_> = rows
        .into_iter()
        .map(|(name, data_json, created_at, updated_at)| {
            json!({
                "name": name,
                "data": serde_json::from_str::<serde_json::Value>(&data_json).unwrap_or(json!(null)),
                "created_at": created_at,
                "updated_at": updated_at,
            })
        })
        .collect();
    Ok(Json(json!({ "templates": templates })))
}

async fn save_template(
    State(state): State<AppState>,
    Json(req): Json<SaveTemplateReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if req.name.trim().is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let pool = state.store.pool();
    let now = now_secs() as i64;
    let data_json = serde_json::to_string(&req.data).map_err(|_| StatusCode::BAD_REQUEST)?;
    sqlx::query(
        "INSERT INTO tournament_templates (name, data_json, created_at, updated_at) VALUES (?, ?, ?, ?) \
         ON CONFLICT(name) DO UPDATE SET data_json = excluded.data_json, updated_at = excluded.updated_at",
    )
    .bind(&req.name)
    .bind(&data_json)
    .bind(now)
    .bind(now)
    .execute(&pool)
    .await
    .map_err(|e| {
        error!("[admin] failed to save template {}: {}", req.name, e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    add_audit(Some(pool), "save_template", &req.name, "ok").await;
    info!("[admin] Saved tournament template '{}'", req.name);
    Ok(Json(json!({ "ok": true, "name": req.name })))
}

async fn delete_template(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let pool = state.store.pool();
    let result = sqlx::query("DELETE FROM tournament_templates WHERE name = ?")
        .bind(&name)
        .execute(&pool)
        .await
        .map_err(|e| {
            error!("[admin] failed to delete template {}: {}", name, e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    if result.rows_affected() == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    add_audit(Some(pool), "delete_template", &name, "ok").await;
    info!("[admin] Deleted tournament template '{}'", name);
    Ok(Json(json!({ "ok": true, "name": name })))
}

pub fn admin_routes() -> Router<AppState> {
    Router::new()
        .merge(crate::signing::routes::money_actions::admin_money_action_routes())
        .route("/admin/players", get(list_players))
        .route("/admin/players/{wallet}", get(reporting::player_detail))
        .route("/admin/pvp/summary", get(reporting::pvp_summary))
        .route(
            "/admin/players/{wallet}/history",
            get(get_player_elo_history),
        )
        .route("/admin/players/{wallet}/ban", post(ban_player))
        .route("/admin/players/{wallet}/elo-override", post(elo_override))
        .route("/admin/active-sessions", get(list_active_sessions))
        // Wallet balances
        .route("/admin/feepayer-balance", get(get_feepayer_balance))
        .route("/admin/wallet-balances", get(get_wallet_balances))
        .route("/admin/anti-cheat/reports", get(anti_cheat_reports))
        .route("/admin/anti-cheat/player-reports", get(player_reports))
        .route("/admin/anti-cheat/cases", get(fair_play_cases))
        .route("/admin/anti-cheat/case-file", get(case_file))
        .route("/admin/anti-cheat/messages", post(message_player))
        .route("/admin/anti-cheat/appeals", get(list_appeals))
        .route("/admin/anti-cheat/appeals/{id}/decide", post(decide_appeal))
        .route(
            "/admin/anti-cheat/cases/{id}/close",
            post(close_fair_play_case),
        )
        .route("/admin/anti-cheat/game/{game_id}/eval", get(get_game_eval))
        .route(
            "/admin/anti-cheat/player/{pubkey}",
            get(crate::signing::routes::anticheat::get_player_stats),
        )
        .route("/admin/games/{game_id}/force-resign", post(force_resign))
        .route("/admin/games/{game_id}/flag", post(flag_game))
        .route("/admin/audit-log", get(get_audit_log))
        // Tournament templates
        .route(
            "/admin/tournament-templates",
            get(list_templates).post(save_template),
        )
        .route(
            "/admin/tournament-templates/{name}",
            axum::routing::delete(delete_template),
        )
        .route("/admin/logs/stream", get(logs_stream))
        .route("/admin/treasury/payouts", get(treasury_payouts))
        .route("/admin/treasury/fee-report", get(treasury_fee_report))
        .route("/admin/treasury/refund", post(treasury_refund))
        // Tournament extras
        .route(
            "/admin/tournament/{id}/escrow-balance",
            get(tournament_escrow_balance),
        )
        .route(
            "/admin/tournament/{id}/transactions",
            get(tournament_transactions),
        )
        .route(
            "/admin/tournament/{id}/fund-prize",
            post(fund_tournament_prize),
        )
        .route(
            "/admin/tournament/predict-cost",
            post(predict_tournament_cost),
        )
        .route("/admin/operator-affordability", get(operator_affordability))
        .route(
            "/admin/tournament/{id}/fill-bots",
            post(fill_tournament_bots),
        )
        // Tasks / infra
        .route("/admin/tasks/status", get(tasks_status))
        .route(
            "/admin/debug/tx/{signature}",
            get(crate::signing::routes::debug::debug_transaction_endpoint),
        )
        .route("/admin/debug/capabilities", get(debug_capabilities))
        .route("/admin/debug/games", get(search_debug_games))
        .route("/admin/debug/games/{game_id}", get(game_debug_bundle))
        .route(
            "/admin/debug/games/{game_id}/transactions",
            get(game_debug_transactions),
        )
        .route("/admin/metrics/summary", get(metrics_summary))
        .route("/admin/db/stats", get(db_stats))
        .route("/admin/tls/expiry", get(tls_expiry))
        .route("/admin/moderation/ip-ban", post(ip_ban))
        .route("/admin/moderation/ip-bans", get(list_ip_bans))
        .route("/admin/disputes/{game_id}/assign", post(assign_dispute))
}

#[derive(Deserialize)]
struct CasesQuery {
    #[serde(default)]
    open: bool,
}

/// Fair play cases, newest first; `?open=true` for open ones only.
async fn fair_play_cases(
    State(state): State<AppState>,
    Query(q): Query<CasesQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let cases = crate::signing::fair_play_cases::list(&state.store.pool(), q.open, 200)
        .await
        .map_err(reporting::query_error)?;
    Ok(Json(json!({ "cases": cases })))
}

#[derive(Deserialize)]
struct SubjectQuery {
    subject: String,
}

/// Everything about a game or event under review: moves, clock, engine results, earlier
/// games, links, cases, messages and appeals.
async fn case_file(
    State(state): State<AppState>,
    Query(q): Query<SubjectQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::signing::fair_play_reviews::{self, Subject};
    let subject = Subject::parse(&q.subject).ok_or(StatusCode::BAD_REQUEST)?;
    let events = state.tournament_store.list().await;
    fair_play_reviews::case_file(&state.store.pool(), &events, subject)
        .await
        .map(Json)
        .map_err(reporting::query_error)
}

#[derive(Deserialize)]
struct MessageReq {
    subject: String,
    wallet: String,
    body: String,
}

/// A message to a player about one of their reviews; they see it in the game.
async fn message_player(
    State(state): State<AppState>,
    Json(req): Json<MessageReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    use crate::signing::fair_play_reviews::{self, ReviewError, Subject};
    let fail =
        |status: StatusCode, error: &str| (status, Json(json!({ "ok": false, "error": error })));
    let subject = Subject::parse(&req.subject)
        .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "unknown subject"))?;
    match fair_play_reviews::send_message(&state.store.pool(), subject, &req.wallet, &req.body)
        .await
    {
        Ok(()) => {}
        Err(ReviewError::BadText) => {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "write between 1 and 2000 characters",
            ))
        }
        Err(e) => return Err(fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())),
    }
    record_admin_decision(
        &state,
        "fair_play_message",
        &format!("{subject}:{}", req.wallet),
        &req.body,
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

/// Appeals, oldest first; `?open=true` for undecided ones only.
async fn list_appeals(
    State(state): State<AppState>,
    Query(q): Query<CasesQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let appeals = crate::signing::fair_play_reviews::appeals(&state.store.pool(), q.open)
        .await
        .map_err(reporting::query_error)?;
    Ok(Json(json!({ "appeals": appeals })))
}

#[derive(Deserialize)]
struct DecideAppealReq {
    /// `decision_stands` or `decision_changed`.
    decision: String,
    #[serde(default)]
    note: String,
}

/// Decides an appeal; the player is told. Changing a decision is done separately (a
/// refund, a rating correction): this records it.
async fn decide_appeal(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<DecideAppealReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let fail =
        |status: StatusCode, error: &str| (status, Json(json!({ "ok": false, "error": error })));
    let changed = match req.decision.as_str() {
        "decision_stands" => false,
        "decision_changed" => true,
        _ => {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "decision must be decision_stands or decision_changed",
            ))
        }
    };
    let decided = crate::signing::fair_play_reviews::decide_appeal(
        &state.store.pool(),
        id,
        changed,
        &req.note,
    )
    .await
    .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    if !decided {
        return Err(fail(StatusCode::CONFLICT, "No open appeal with this id"));
    }
    record_admin_decision(
        &state,
        "fair_play_appeal_decided",
        &format!("appeal:{id}"),
        &format!("{}: {}", req.decision, req.note),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct CloseCaseReq {
    /// `no_action` (nothing wrong found) or `confirmed` (the admin acts elsewhere: removes
    /// the player from prizes, decides the held wager or bans).
    decision: String,
    #[serde(default)]
    note: String,
    /// `ADMIN_TOKEN`: closing a case can release held money.
    #[serde(default)]
    admin_token: String,
}

/// Closes a case with the admin's decision. Closing releases its hold; a held wager's
/// money still moves only through its own decision.
async fn close_fair_play_case(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<CloseCaseReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let fail =
        |status: StatusCode, error: &str| (status, Json(json!({ "ok": false, "error": error })));
    if !crate::signing::routes::dispute::admin_token_ok(&state, &req.admin_token) {
        return Err(fail(StatusCode::UNAUTHORIZED, "Wrong admin token"));
    }
    if !matches!(req.decision.as_str(), "no_action" | "confirmed") {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "decision must be no_action or confirmed",
        ));
    }
    let pool = state.store.pool();
    let closed =
        crate::signing::fair_play_cases::close(&pool, id, &req.decision, &req.note, "admin")
            .await
            .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    if !closed {
        return Err(fail(StatusCode::CONFLICT, "No open case with this id"));
    }
    record_admin_decision(
        &state,
        "fair_play_case_closed",
        &format!("case:{id}"),
        &format!("{}: {}", req.decision, req.note),
    )
    .await;
    if let (Some(tx), Ok(Some(case))) = (
        &state.orchestrator_tx,
        crate::signing::fair_play_cases::get(&pool, id).await,
    ) {
        if let Some(tournament_id) = case.tournament_id.and_then(|t| u64::try_from(t).ok()) {
            let _ = tx
                .send(crate::signing::orchestrator::OrchestratorEvent::Reconcile { tournament_id })
                .await;
        }
    }
    Ok(Json(json!({ "ok": true })))
}

/// Reports players filed against their opponents, newest first.
async fn player_reports(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let reports = crate::signing::player_reports::recent(&state.store.pool(), 200)
        .await
        .map_err(reporting::query_error)?;
    Ok(Json(json!({ "reports": reports })))
}

async fn anti_cheat_reports(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let flagged_repo = crate::db::repository::FlaggedGameRepository::new(state.store.pool());
    let flagged = flagged_repo.list().await.map_err(reporting::query_error)?;
    let reports: Vec<serde_json::Value> = flagged
        .into_iter()
        .map(|f| {
            json!({
                "game_id": f.game_id,
                "white": "—",
                "black": "—",
                "suspect": "Unknown",
                "verdict": "Flag",
                "wager": "—",
                "score": null,
                "reason": f.reason,
                "status": "Flagged",
                "created_at": f.flagged_at,
                "assigned_to": f.assigned_to,
            })
        })
        .collect();
    Ok(Json(json!({ "reports": reports })))
}

#[derive(sqlx::FromRow)]
struct AnticheatVerdictRow {
    white_pubkey: String,
    black_pubkey: String,
    white_verdict: String,
    black_verdict: String,
    white_score: f64,
    black_score: f64,
    white_signals: String,
    black_signals: String,
    analysed_at: i64,
}

async fn get_game_eval(
    Path(game_id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let row = sqlx::query_as::<_, AnticheatVerdictRow>(
        "SELECT white_pubkey, black_pubkey, white_verdict, black_verdict, \
         white_score, black_score, white_signals, black_signals, analysed_at \
         FROM anticheat_verdicts WHERE game_id = ? ORDER BY analysed_at DESC LIMIT 1",
    )
    .bind(game_id.to_string())
    .fetch_optional(&state.store.pool())
    .await
    .map_err(|e| {
        error!("[admin] eval query failed for game {}: {}", game_id, e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    match row {
        None => Ok(Json(json!({ "game_id": game_id, "analysed": false }))),
        Some(r) => {
            let white_signals: serde_json::Value =
                serde_json::from_str(&r.white_signals).unwrap_or(json!({}));
            let black_signals: serde_json::Value =
                serde_json::from_str(&r.black_signals).unwrap_or(json!({}));
            Ok(Json(json!({
                "game_id": game_id,
                "analysed": true,
                "white": { "pubkey": r.white_pubkey, "verdict": r.white_verdict, "score": r.white_score, "signals": white_signals },
                "black": { "pubkey": r.black_pubkey, "verdict": r.black_verdict, "score": r.black_score, "signals": black_signals },
                "analysed_at": r.analysed_at,
            })))
        }
    }
}

fn section_state(
    available: &mut Vec<String>,
    missing: &mut Vec<String>,
    name: &'static str,
    present: bool,
) {
    if present {
        available.push(name.to_string());
    } else {
        missing.push(name.to_string());
    }
}

fn assemble_pgn_from_moves(moves: &[MoveRecord]) -> String {
    use xfchess_rules::{PgnAssembler, PgnResult};
    let mut assembler = PgnAssembler::new();
    assembler.tag("Event", "XFChess PVP").tag("Site", "XFChess");
    for mv in moves {
        if let Some(san) = &mv.move_san {
            assembler.add_move(san.clone());
        }
    }
    assembler.set_result(PgnResult::Unfinished);
    assembler.to_string()
}

async fn load_anticheat_value(state: &AppState, game_id: &str) -> Result<Value, sqlx::Error> {
    let row = sqlx::query_as::<_, AnticheatVerdictRow>(
        "SELECT white_pubkey, black_pubkey, white_verdict, black_verdict, \
         white_score, black_score, white_signals, black_signals, analysed_at \
         FROM anticheat_verdicts WHERE game_id = ? ORDER BY analysed_at DESC LIMIT 1",
    )
    .bind(game_id)
    .fetch_optional(&state.store.pool())
    .await?;

    Ok(match row {
        None => json!({ "game_id": game_id, "analysed": false }),
        Some(r) => {
            let white_signals: Value = serde_json::from_str(&r.white_signals).unwrap_or(json!({}));
            let black_signals: Value = serde_json::from_str(&r.black_signals).unwrap_or(json!({}));
            json!({
                "game_id": game_id,
                "analysed": true,
                "white": { "pubkey": r.white_pubkey, "verdict": r.white_verdict, "score": r.white_score, "signals": white_signals },
                "black": { "pubkey": r.black_pubkey, "verdict": r.black_verdict, "score": r.black_score, "signals": black_signals },
                "analysed_at": r.analysed_at,
            })
        }
    })
}

async fn linked_tournament_context(state: &AppState, game_id: &str) -> Option<Value> {
    let numeric_game_id = game_id.parse::<u64>().ok()?;
    for tournament in state.tournament_store.list().await {
        let Some(m) = tournament
            .state
            .match_view(tournament.tournament_id, numeric_game_id)
        else {
            continue;
        };
        let transactions = state
            .tournament_store
            .transactions(tournament.tournament_id)
            .await;
        let registration_transactions = state
            .tournament_store
            .registration_transactions(tournament.tournament_id)
            .await;
        return Some(json!({
            "tournament": tournament,
            "match": m,
            "transactions": transactions,
            "registration_transactions": registration_transactions,
        }));
    }
    None
}

async fn related_game_transactions(
    state: &AppState,
    game: &GameRecord,
) -> Result<Vec<Value>, sqlx::Error> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if let Some(sig) = game.finalize_sig.as_ref().filter(|s| !s.trim().is_empty()) {
        seen.insert(sig.clone());
        out.push(json!({
            "signature": sig,
            "source": "games.finalize_sig",
            "operation": "finalize_game",
            "status": "recorded",
            "created_at": game.end_time.or(Some(game.start_time)),
        }));
    }

    if let Some(ctx) = linked_tournament_context(state, &game.id).await {
        if let Some(txs) = ctx.get("transactions").and_then(Value::as_array) {
            for tx in txs {
                if let Some(sig) = tx.get("signature").and_then(Value::as_str) {
                    if seen.insert(sig.to_string()) {
                        out.push(json!({
                            "signature": sig,
                            "source": "tournament_transactions",
                            "operation": tx.get("operation").and_then(Value::as_str).unwrap_or("tournament"),
                            "status": tx.get("status").and_then(Value::as_str).unwrap_or("unknown"),
                            "created_at": tx.get("created_at").and_then(Value::as_i64),
                            "tournament_id": tx.get("tournament_id").and_then(Value::as_u64),
                        }));
                    }
                }
            }
        }
        if let Some(txs) = ctx
            .get("registration_transactions")
            .and_then(Value::as_array)
        {
            for tx in txs {
                if let Some(sig) = tx.get("signature").and_then(Value::as_str) {
                    if seen.insert(sig.to_string()) {
                        out.push(json!({
                            "signature": sig,
                            "source": "tournament_registration_transactions",
                            "operation": "registration",
                            "status": "confirmed",
                            "created_at": tx.get("confirmed_at").and_then(Value::as_i64),
                            "tournament_id": tx.get("tournament_id").and_then(Value::as_u64),
                            "player": tx.get("player").and_then(Value::as_str),
                        }));
                    }
                }
            }
        }
    }
    let actions = sqlx::query_as::<_, crate::signing::storage::money_action::MoneyActionRecord>(
        "SELECT * FROM money_actions WHERE CAST(game_id AS TEXT) = ? AND signature IS NOT NULL AND TRIM(signature) != '' ORDER BY updated_at DESC",
    ).bind(&game.id).fetch_all(&state.store.pool()).await?;
    for action in actions {
        if let Some(signature) = action.signature {
            if seen.insert(signature.clone()) {
                out.push(json!({"signature": signature, "source": "money_actions",
                    "operation": action.action_type, "status": action.status,
                    "created_at": action.created_at, "updated_at": action.updated_at,
                    "money_action_id": action.id}));
            }
        }
    }
    Ok(out)
}

async fn debug_capabilities(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    reporting::capabilities(State(state)).await
}

async fn search_debug_games(
    State(state): State<AppState>,
    Query(q): Query<DebugGameSearchQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let query = q.query.unwrap_or_default().trim().to_string();
    if query.is_empty() {
        return Ok(Json(json!({ "query": query, "games": [] })));
    }

    let limit = q.limit.unwrap_or(25).clamp(1, 100);
    let like = format!("%{}%", query);
    let repo = GameRepository::new(state.store.pool());
    let mut seen = HashSet::new();
    let mut games = Vec::new();

    let direct = sqlx::query_as::<_, GameRecord>(
        "SELECT * FROM games \
         WHERE id = ? OR player_white = ? OR player_black = ? OR finalize_sig = ? \
            OR white_username LIKE ? OR black_username LIKE ? \
         ORDER BY start_time DESC LIMIT ?",
    )
    .bind(&query)
    .bind(&query)
    .bind(&query)
    .bind(&query)
    .bind(&like)
    .bind(&like)
    .bind(limit)
    .fetch_all(&state.store.pool())
    .await
    .map_err(|e| {
        error!("[admin-debug] game search failed for '{}': {}", query, e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    for game in direct {
        if seen.insert(game.id.clone()) {
            games.push(game);
        }
    }

    if let Ok(tournament_id) = query.parse::<u64>() {
        if let Some(tournament) = state.tournament_store.get(tournament_id).await {
            for game_id in tournament.state.game_ids(tournament_id) {
                if let Ok(Some(game)) = repo.get_game(&game_id.to_string()).await {
                    if seen.insert(game.id.clone()) {
                        games.push(game);
                    }
                }
            }
        }
    }

    games.truncate(limit as usize);
    info!(
        "[admin-debug] game search actor={} query={} results={}",
        crate::infrastructure::auth_middleware::current_admin_actor(),
        query,
        games.len()
    );
    Ok(Json(json!({ "query": query, "games": games })))
}

async fn game_debug_transactions(
    Path(game_id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let repo = GameRepository::new(state.store.pool());
    let game = repo
        .get_game(&game_id)
        .await
        .map_err(|e| {
            error!("[admin-debug] game lookup failed for {}: {}", game_id, e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?
        .ok_or(StatusCode::NOT_FOUND)?;
    let transactions = related_game_transactions(&state, &game)
        .await
        .map_err(reporting::query_error)?;
    Ok(Json(
        json!({ "game_id": game_id, "transactions": transactions }),
    ))
}

async fn game_debug_bundle(
    Path(game_id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let repo = GameRepository::new(state.store.pool());
    let game = repo
        .get_game(&game_id)
        .await
        .map_err(|e| {
            error!("[admin-debug] game lookup failed for {}: {}", game_id, e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?
        .ok_or(StatusCode::NOT_FOUND)?;

    let mut available_sections = vec!["game".to_string()];
    let mut missing_sections = Vec::new();
    let mut lookup_errors = Vec::new();

    let moves = match repo.get_moves(&game_id).await {
        Ok(m) => m,
        Err(e) => {
            warn!("[admin-debug] moves lookup failed for {}: {}", game_id, e);
            lookup_errors.push(json!({ "section": "moves", "error": e.to_string() }));
            Vec::new()
        }
    };
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "moves",
        !moves.is_empty(),
    );

    let stored_pgn = match repo.get_pgn_text(&game_id).await {
        Ok(p) => p,
        Err(e) => {
            warn!("[admin-debug] PGN lookup failed for {}: {}", game_id, e);
            lookup_errors.push(json!({ "section": "pgn", "error": e.to_string() }));
            None
        }
    };
    let pgn = stored_pgn.or_else(|| {
        if moves.iter().any(|m| m.move_san.is_some()) {
            Some(assemble_pgn_from_moves(&moves))
        } else {
            None
        }
    });
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "pgn",
        pgn.as_ref().is_some_and(|p| !p.trim().is_empty()),
    );

    let move_events = state.game_log.snapshot(&game_id, "moves").await;
    let chat_events = state.game_log.snapshot(&game_id, "chat").await;
    let events_present = move_events
        .get("entries")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
        || chat_events
            .get("entries")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "events",
        events_present,
    );

    let tournament_context = linked_tournament_context(&state, &game_id).await;
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "tournament",
        tournament_context.is_some(),
    );

    let transactions = match related_game_transactions(&state, &game).await {
        Ok(transactions) => transactions,
        Err(e) => {
            lookup_errors.push(json!({"section": "transactions", "error": e.to_string()}));
            Vec::new()
        }
    };
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "transactions",
        !transactions.is_empty(),
    );

    let money_actions = match game_id.parse::<i64>() {
        Ok(numeric_game_id) => match state
            .money_actions
            .by_scope(Some(numeric_game_id), None, None)
            .await
        {
            Ok(actions) => actions,
            Err(e) => {
                warn!(
                    "[admin-debug] money action lookup failed for {}: {}",
                    game_id, e
                );
                lookup_errors.push(json!({ "section": "money_actions", "error": e.to_string() }));
                Vec::new()
            }
        },
        Err(_) => Vec::new(),
    };
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "money_actions",
        !money_actions.is_empty(),
    );
    let money_actions_debug: Vec<Value> = money_actions
        .iter()
        .map(|action| {
            json!({
                "id": action.id,
                "action_type": action.action_type,
                "scope_type": action.scope_type,
                "game_id": action.game_id,
                "tournament_id": action.tournament_id,
                "wallet": action.wallet,
                "signature": action.signature,
                "status": action.status,
                "reason": action.reason,
                "attempt_count": action.attempt_count,
                "last_error": action.last_error,
                "next_retry_at": action.next_retry_at,
                "created_at": action.created_at,
                "updated_at": action.updated_at,
                "tx_version": null,
                "tx_version_note": "Use Analyze Tx to fetch version, ALT, v1 resource, and rent evidence from RPC."
            })
        })
        .collect();

    let anti_cheat = match load_anticheat_value(&state, &game_id).await {
        Ok(v) => v,
        Err(e) => {
            warn!(
                "[admin-debug] anti-cheat lookup failed for {}: {}",
                game_id, e
            );
            lookup_errors.push(json!({ "section": "anti_cheat", "error": e.to_string() }));
            json!({ "game_id": game_id, "analysed": false })
        }
    };
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "anti_cheat",
        anti_cheat
            .get("analysed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    );

    let flagged_repo = crate::db::repository::FlaggedGameRepository::new(state.store.pool());
    let moderation_flags: Vec<_> = flagged_repo
        .list()
        .await
        .unwrap_or_else(|e| {
            lookup_errors.push(json!({"section": "moderation", "error": e.to_string()}));
            Vec::new()
        })
        .into_iter()
        .filter(|f| f.game_id.to_string() == game_id)
        .collect();
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "moderation",
        !moderation_flags.is_empty(),
    );
    let sessions = match reporting::game_sessions(&state.store.pool(), &game_id).await {
        Ok(value) => value,
        Err(e) => {
            lookup_errors.push(json!({"section": "sessions", "error": e.to_string()}));
            Value::Null
        }
    };
    let dispute = match sqlx::query_as::<_, crate::db::repository::DisputeRecord>(
        "SELECT * FROM disputes WHERE CAST(game_id AS TEXT) = ?",
    )
    .bind(&game_id)
    .fetch_optional(&state.store.pool())
    .await
    {
        Ok(value) => json!(value),
        Err(e) => {
            lookup_errors.push(json!({"section": "dispute", "error": e.to_string()}));
            Value::Null
        }
    };
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "sessions",
        !sessions.is_null(),
    );
    section_state(
        &mut available_sections,
        &mut missing_sections,
        "dispute",
        !dispute.is_null(),
    );

    info!(
        "[admin-debug] bundle actor={} game_id={} available={:?} missing={:?} errors={}",
        crate::infrastructure::auth_middleware::current_admin_actor(),
        game_id,
        available_sections,
        missing_sections,
        lookup_errors.len()
    );

    Ok(Json(json!({
        "game_id": game_id,
        "available_sections": available_sections,
        "missing_sections": missing_sections,
        "lookup_errors": lookup_errors,
        "game": game,
        "players": {
            "white": { "wallet": game.player_white, "username": game.white_username },
            "black": { "wallet": game.player_black, "username": game.black_username }
        },
        "moves": moves,
        "pgn": pgn,
        "events": {
            "moves": move_events,
            "chat": chat_events
        },
        "tournament": tournament_context,
        "transactions": transactions,
        "money_actions": money_actions_debug,
        "transaction_version_support": {
            "max_supported_transaction_version": crate::signing::solana::MAX_SUPPORTED_TX_VERSION,
            "v1_reads_enabled": true,
            "v1_read_required": crate::signing::solana::v1_read_required(),
            "v1_send_enabled": crate::signing::solana::TransactionBuildPolicy::v1_send_enabled()
        },
        "rent_accounting": {
            "rent_minimum_source": "rpc_getMinimumBalanceForRentExemption",
            "note": "Analyze a related transaction to inspect account lamports, rent-exempt minimum, and reclaimable surplus."
        },
        "sessions": sessions,
        "anti_cheat": anti_cheat,
        "moderation": {
            "flags": moderation_flags,
            "dispute": dispute
        }
    })))
}

async fn list_players(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let limit = query.limit.unwrap_or(200).clamp(1, 1000);
    let players = state
        .store
        .list_players(limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let ban_repo = crate::db::repository::BanRepository::new(state.store.pool());
    let bans: HashMap<String, crate::db::repository::BanRecord> = ban_repo
        .list()
        .await
        .map_err(reporting::query_error)?
        .into_iter()
        .map(|b| (b.wallet.clone(), b))
        .collect();

    let players_json: Vec<_> = players
        .into_iter()
        .filter_map(|(wallet, username, kyc_status)| {
            let is_banned = bans.contains_key(&wallet);
            if let Some(true) = query.banned {
                if !is_banned {
                    return None;
                }
            }
            if let Some(false_) = query.banned {
                if !false_ && is_banned {
                    return None;
                }
            }
            let rating = reporting::cached_rating(&state, &wallet);
            let elo = rating.get("value").and_then(Value::as_f64);
            if let Some(min) = query.elo_min {
                if !elo.is_some_and(|v| v >= min as f64) {
                    return None;
                }
            }
            if let Some(max) = query.elo_max {
                if !elo.is_some_and(|v| v <= max as f64) {
                    return None;
                }
            }
            if let Some(ref kyc_filter) = query.kyc {
                if &kyc_status != kyc_filter {
                    return None;
                }
            }
            Some(json!({
                "wallet": wallet,
                "username": username,
                "kyc_status": kyc_status,
                "elo": elo,
                "rating": rating,
                "banned": is_banned,
                "ban_reason": bans.get(&wallet).map(|b| &b.reason),
            }))
        })
        .collect();

    Ok(Json(json!({ "players": players_json })))
}

// Report recorded outcomes; PlayerProfile does not retain per-game Elo snapshots.
async fn get_player_elo_history(
    Path(wallet): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let repo = GameRepository::new(state.store.pool());
    let games = repo
        .get_games_by_player(&wallet, 50)
        .await
        .map_err(reporting::query_error)?;
    let history: Vec<_> = games
        .iter()
        .map(|g| {
            let result = match &g.winner {
                None if g.status != "completed" => "in_progress",
                None => "draw",
                Some(w) if w == &wallet => "win",
                Some(_) => "loss",
            };
            json!({
                "game_id": g.id,
                "result": result,
                "stake_amount": g.stake_amount,
                "ended_at": g.end_time,
            })
        })
        .collect();
    Ok(Json(
        json!({ "wallet": wallet, "history": history, "elo_history_available": false }),
    ))
}

async fn ban_player(
    State(state): State<AppState>,
    Path(wallet): Path<String>,
    Json(req): Json<BanReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let bans = crate::db::repository::BanRepository::new(state.store.pool());
    bans.ban(&wallet, &req.reason, req.duration_days)
        .await
        .map_err(|e| {
            error!("[admin] Failed to persist ban for {}: {}", wallet, e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    add_audit(Some(state.store.pool()), "ban_player", &wallet, "ok").await;
    info!("[admin] Banned player {} reason={}", wallet, req.reason);
    Ok(Json(json!({ "ok": true, "wallet": wallet })))
}

async fn elo_override() -> (StatusCode, Json<Value>) {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "ok": false,
            "error": "authoritative_rating_mutation_unavailable"
        })),
    )
}

async fn list_active_sessions(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let repo = GameRepository::new(state.store.pool());
    let sessions = repo
        .list_active_sessions()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "sessions": sessions })))
}

async fn get_feepayer_balance(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use solana_sdk::signer::Signer;
    let rpc = crate::signing::solana::make_rpc(&state.config.solana_rpc_url)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let feepayer_pubkey = state.feepayer.next().pubkey();
    let balance = rpc
        .get_balance(&feepayer_pubkey)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let sol = balance as f64 / 1_000_000_000.0;
    Ok(Json(json!({
        "balance_lamports": balance,
        "balance_sol": format!("{:.4} SOL", sol),
        "pubkey": feepayer_pubkey.to_string()
    })))
}

async fn get_wallet_balances(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use solana_sdk::signer::Signer;
    let rpc = crate::signing::solana::make_rpc(&state.config.solana_rpc_url)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    let get_bal = |pubkey: &solana_sdk::pubkey::Pubkey| -> Result<(u64, String), StatusCode> {
        let balance = rpc
            .get_balance(pubkey)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let sol = format!("{:.4} SOL", balance as f64 / 1_000_000_000.0);
        Ok((balance, sol))
    };

    let fp_pk = state.feepayer.next().pubkey();
    let vps_pk = state.vps_authority.pubkey();
    let kyc_pk = state.kyc_authority.pubkey();
    let treasury_pk = state.treasury_authority_pubkey;

    let (fp_bal, fp_sol) = get_bal(&fp_pk)?;
    let (vps_bal, vps_sol) = get_bal(&vps_pk)?;
    let (kyc_bal, kyc_sol) = get_bal(&kyc_pk)?;
    let (treasury_bal, treasury_sol) = get_bal(&treasury_pk)?;

    Ok(Json(json!({
        "feepayer":   { "pubkey": fp_pk.to_string(),       "balance_lamports": fp_bal,       "balance_sol": fp_sol },
        "vps_signer": { "pubkey": vps_pk.to_string(),      "balance_lamports": vps_bal,      "balance_sol": vps_sol },
        "kyc_signer": { "pubkey": kyc_pk.to_string(),      "balance_lamports": kyc_bal,      "balance_sol": kyc_sol },
        "treasury":   { "pubkey": treasury_pk.to_string(), "balance_lamports": treasury_bal, "balance_sol": treasury_sol },
    })))
}

async fn force_resign(
    Path(game_id): Path<u64>,
    Json(req): Json<ForceResignReq>,
) -> (StatusCode, Json<serde_json::Value>) {
    // Force resign requires an on-chain instruction builder. Resolve disputed
    // outcomes through /admin/dispute/resolve until that path is implemented.
    add_audit(
        None,
        "force_resign_attempt",
        &format!("game_{}", game_id),
        &format!("winner={} (rejected: not implemented)", req.winner),
    )
    .await;
    warn!(
        "[admin] force_resign game {} rejected — no on-chain resign builder; use /admin/dispute/resolve",
        game_id
    );
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "ok": false,
            "error": "not_implemented",
            "detail": "Forcing a game outcome on-chain is not wired up. Use POST /admin/dispute/resolve to resolve a disputed game (dispute_authority). A direct admin resign instruction requires Phase 5 on-chain work.",
            "game_id": game_id,
        })),
    )
}

async fn flag_game(
    State(state): State<AppState>,
    Path(game_id): Path<u64>,
    Json(req): Json<FlagGameReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let flagged_repo = crate::db::repository::FlaggedGameRepository::new(state.store.pool());
    flagged_repo
        .flag(game_id as i64, &req.reason)
        .await
        .map_err(|e| {
            error!("[admin] Failed to persist flag for game {}: {}", game_id, e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    add_audit(
        Some(state.store.pool()),
        "flag_game",
        &format!("game_{}", game_id),
        &req.reason,
    )
    .await;
    info!("[admin] Flagged game {} reason={}", game_id, req.reason);
    Ok(Json(json!({ "ok": true, "game_id": game_id })))
}

#[derive(sqlx::FromRow, Serialize)]
struct PersistedAuditRow {
    timestamp: i64,
    actor: String,
    action: String,
    target: String,
    result: String,
}

async fn get_audit_log(
    State(state): State<AppState>,
    Query(q): Query<AuditLogQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let limit = q.limit.unwrap_or(100) as i64;
    let pool = state.store.pool();

    let rows: Result<Vec<PersistedAuditRow>, sqlx::Error> = if let Some(id) = q.tournament_id {
        let target_a = format!("tournament:{}", id);
        let target_b = format!("tournament_{}", id);
        let path_needle = format!("/tournament/{}/", id);
        sqlx::query_as(
            "SELECT ts as timestamp, actor, action, target, result \
             FROM admin_audit_log \
             WHERE target = ?1 OR target = ?2 OR path LIKE '%' || ?3 || '%' \
             ORDER BY id DESC LIMIT ?4",
        )
        .bind(&target_a)
        .bind(&target_b)
        .bind(&path_needle)
        .bind(limit)
        .fetch_all(&pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT ts as timestamp, actor, action, target, result \
             FROM admin_audit_log ORDER BY id DESC LIMIT ?1",
        )
        .bind(limit)
        .fetch_all(&pool)
        .await
    };

    let entries = match rows {
        Ok(rows) => serde_json::to_value(rows).unwrap_or(json!([])),
        Err(e) => {
            error!(
                "[admin] audit log DB read failed, falling back to in-memory tail: {}",
                e
            );
            let log = AUDIT_LOG.lock().map(|l| l.clone()).unwrap_or_default();
            let entries: Vec<_> = log
                .into_iter()
                .rev()
                .filter(|entry| {
                    q.tournament_id
                        .map(|id| {
                            entry.target == format!("tournament:{}", id)
                                || entry.target == format!("tournament_{}", id)
                        })
                        .unwrap_or(true)
                })
                .take(limit as usize)
                .collect();
            serde_json::to_value(entries).unwrap_or(json!([]))
        }
    };
    let total = entries.as_array().map(|a| a.len()).unwrap_or(0);
    Ok(Json(json!({ "entries": entries, "total": total })))
}

async fn logs_stream() -> Result<Json<serde_json::Value>, StatusCode> {
    // Return an empty stream until a real tracing or journald log source is connected.
    Ok(Json(json!({
        "lines": [],
        "note": "in-app log streaming not wired; tail journald via the Hetzner SSH panel or `journalctl -u xfchess-backend -f`",
    })))
}

async fn treasury_payouts(
    State(state): State<AppState>,
    Query(q): Query<FeeReportQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    reporting::payouts(&state, q).await.map(Json)
}

async fn treasury_fee_report(
    State(state): State<AppState>,
    Query(q): Query<FeeReportQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    reporting::fee_report(&state.store.pool(), q)
        .await
        .map(Json)
}

async fn treasury_refund(
    State(state): State<AppState>,
    Json(req): Json<RefundReq>,
) -> (StatusCode, Json<serde_json::Value>) {
    use crate::infrastructure::auth_middleware::constant_time_eq;
    use solana_sdk::pubkey::Pubkey;
    use std::str::FromStr;

    // Second factor — constant-time; reject if ADMIN_TOKEN is unset or mismatched.
    let expected = state.config.admin_token.clone().unwrap_or_default();
    if expected.is_empty() || !constant_time_eq(&req.admin_token, &expected) {
        warn!("[admin] treasury_refund rejected — bad/missing ADMIN_TOKEN second factor");
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "bad_admin_token" })),
        );
    }

    if req.lamports == 0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "amount_must_be_positive" })),
        );
    }
    if Pubkey::from_str(&req.wallet).is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "invalid_wallet_pubkey" })),
        );
    }

    add_audit(
        Some(state.store.pool()),
        "treasury_refund_requested",
        &req.wallet,
        &format!(
            "{} lamports reason={} — awaiting manual execution via treasury_signer",
            req.lamports, req.reason
        ),
    )
    .await;
    info!(
        "[admin] treasury_refund requested: {} lamports -> {} ({}); operator must run treasury_signer",
        req.lamports, req.wallet, req.reason
    );

    // Return structured arguments without RPC credentials. The isolated signer host
    // supplies its own RPC URL and treasury key; never interpolate operator text into shell commands.
    (
        StatusCode::ACCEPTED,
        Json(json!({
            "ok": true,
            "status": "awaiting_manual_execution",
            "wallet": req.wallet,
            "lamports": req.lamports,
            "reason": req.reason,
            "run_on_isolated_host": {
                "binary": "treasury_signer",
                "args": [req.wallet, req.lamports.to_string(), req.reason],
                "env_required": ["TREASURY_AUTHORITY_KEY", "SOLANA_RPC_URL"],
                "program_id": state.program_id.to_string(),
                "rpc_cluster": crate::signing::solana::redact_url(&state.config.solana_rpc_url),
                "note": "Set TREASURY_AUTHORITY_KEY and SOLANA_RPC_URL from the signing host's own \
                         environment. Pass the args exactly as listed — do not build a shell \
                         string from them.",
            },
        })),
    )
}

async fn tournament_escrow_balance(
    Path(id): Path<u64>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let program_id = state.program_id;
    // Tournament escrow seed is "t_escrow" ("escrow" is the per-game wager seed).
    let seeds = &[b"t_escrow", &id.to_le_bytes()[..]];
    let (escrow_pda, _bump) = solana_sdk::pubkey::Pubkey::find_program_address(seeds, &program_id);
    let rpc = state.solana_rpc.clone();
    let balance = tokio::task::spawn_blocking(move || rpc.get_balance(&escrow_pda))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    Ok(Json(json!({
        "tournament_id": id,
        "escrow_pda": escrow_pda.to_string(),
        "balance_lamports": balance,
        "balance_sol": balance as f64 / 1e9,
    })))
}

#[derive(Deserialize)]
struct FundPrizeRequest {
    amount_lamports: u64,
}

async fn fund_tournament_prize(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<FundPrizeRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::signing::solana::{fund_sol_prize_ix, make_rpc, sign_and_submit};
    use solana_sdk::signature::Signer;

    if req.amount_lamports == 0 {
        return Err(StatusCode::BAD_REQUEST);
    }

    let program_id = state.program_id;
    let rpc_url = state.config.solana_rpc_url.clone();
    let authority = state.vps_authority.clone();
    let amount = req.amount_lamports;

    let submit_started = std::time::Instant::now();
    state.metrics.record_transaction_submitted("solana");
    let sig = tokio::task::spawn_blocking(move || {
        let rpc = make_rpc(&rpc_url)?;
        let ix = fund_sol_prize_ix(&program_id, id, &authority.pubkey(), amount);
        sign_and_submit(&rpc, &authority, &[ix])
    })
    .await
    .map_err(|_| {
        state
            .metrics
            .record_transaction_failed("solana", "TaskJoinError");
        StatusCode::INTERNAL_SERVER_ERROR
    })?
    .map_err(|e| {
        let category = crate::signing::solana::classify_error_str(&e.to_string()).to_string();
        state.metrics.record_transaction_failed("solana", &category);
        tracing::error!("[admin] fund_sol_prize failed for tournament {}: {}", id, e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    state
        .metrics
        .record_transaction_confirmed("solana", submit_started.elapsed().as_millis() as f64);

    state
        .tournament_store
        .record_transaction(crate::signing::storage::tournament::TournamentTransaction {
            tournament_id: id,
            signature: sig.to_string(),
            operation: "fund_prize".to_string(),
            status: "confirmed".to_string(),
            retry_count: 0,
            last_error: None,
            next_retry_at: None,
            created_at: chrono::Utc::now().timestamp(),
        })
        .await;

    // Mirror the cumulative, confirmed on-chain prize funding into the store.
    state
        .tournament_store
        .update(id, |t| {
            t.prize_pool = t.prize_pool.saturating_add(amount);
        })
        .await;

    add_audit(
        Some(state.store.pool()),
        "fund_prize",
        &format!("tournament:{}", id),
        &format!("{} lamports", amount),
    )
    .await;
    info!(
        "[admin] Guaranteed prize of {} lamports locked for tournament {} ({})",
        amount, id, sig
    );
    Ok(Json(json!({
        "ok": true,
        "tournament_id": id,
        "amount_lamports": amount,
        "signature": sig.to_string(),
    })))
}

async fn tasks_status() -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::telemetry::worker_metrics::{
        PRIZE_DISTRIBUTOR_LAST_TICK_UNIX, SETTLEMENT_LAST_TICK_UNIX,
        TOURNAMENT_SCHEDULER_LAST_TICK_UNIX,
    };
    use std::sync::atomic::Ordering;

    let now = now_secs();
    let worker_status = |last_tick_unix: u64, expected_interval_secs: u64| {
        if last_tick_unix == 0 {
            return json!({ "last_tick": null, "status": "not_yet_ticked" });
        }
        let age = now.saturating_sub(last_tick_unix);
        let status = if age > expected_interval_secs * 2 {
            "stale"
        } else {
            "ok"
        };
        json!({ "last_tick": last_tick_unix, "status": status, "age_seconds": age })
    };

    Ok(Json(json!({
        "settlement_worker": worker_status(SETTLEMENT_LAST_TICK_UNIX.load(Ordering::Relaxed), 30),
        "tournament_scheduler": worker_status(
            TOURNAMENT_SCHEDULER_LAST_TICK_UNIX.load(Ordering::Relaxed),
            30
        ),
        "prize_distributor": worker_status(
            PRIZE_DISTRIBUTOR_LAST_TICK_UNIX.load(Ordering::Relaxed),
            60
        ),
    })))
}

async fn metrics_summary(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::telemetry::worker_metrics::*;
    use std::sync::atomic::Ordering;

    let now = now_secs();
    let last_push = ER_LAST_PUSH_UNIX.load(Ordering::Relaxed);

    // None means the worker has never ticked; zero means a fresh heartbeat.
    let age = |unix: u64| -> Option<u64> {
        if unix == 0 {
            None
        } else {
            Some(now.saturating_sub(unix))
        }
    };
    let n = |m: &std::sync::atomic::AtomicU64| m.load(Ordering::Relaxed);
    let resources = tokio::task::spawn_blocking(crate::telemetry::host::snapshot)
        .await
        .map_err(reporting::query_error)?;

    Ok(Json(json!({
        "online_count": state.presence.count_in_game(),
        "resources": resources,
        "games_in_progress": state.presence.count_games_in_progress(),
        "transactions_confirmed_solana": state.metrics.transactions_confirmed("solana"),
        "er_stale_delegated_count": SETTLEMENT_STALE_DELEGATED_GAUGE.load(Ordering::Relaxed),
        "er_subscription_connected": ER_SUBSCRIPTION_CONNECTED.load(Ordering::Relaxed) == 1,
        "er_last_push_age_seconds": age(last_push),
        "feepayer_balance_lamports": state.metrics.feepayer_balance(0),

        "settlement": {
            "ticks_total": n(&SETTLEMENT_TICKS_TOTAL),
            "tick_millis": n(&SETTLEMENT_TICK_MILLIS),
            "last_tick_age_seconds": age(n(&SETTLEMENT_LAST_TICK_UNIX)),
            "games_scanned_total": n(&SETTLEMENT_GAMES_SCANNED_TOTAL),
            "finalized_total": n(&SETTLEMENT_FINALIZED_TOTAL),
            "undelegated_total": n(&SETTLEMENT_UNDELEGATED_TOTAL),
            "rpc_calls_total": n(&SETTLEMENT_RPC_CALLS_TOTAL),
            "redelegate_retried_total": n(&SETTLEMENT_REDELEGATE_RETRIED_TOTAL),
            "redelegate_failed_total": n(&SETTLEMENT_REDELEGATE_FAILED_TOTAL),
            "force_undelegated_awaiting_recovery": n(&FORCE_UNDELEGATED_AWAITING_RECOVERY_TOTAL),
            "stuck_delegation_auto_recovered": n(&STUCK_DELEGATION_AUTO_RECOVERED_TOTAL)
        },
        "schedulers": {
            "tournament_last_tick_age_seconds": age(n(&TOURNAMENT_SCHEDULER_LAST_TICK_UNIX)),
            "prize_distributor_last_tick_age_seconds": age(n(&PRIZE_DISTRIBUTOR_LAST_TICK_UNIX)),
            "time_check_scheduled_total": n(&TIME_CHECK_SCHEDULED_TOTAL),
            "time_check_schedule_failed_total": n(&TIME_CHECK_SCHEDULE_FAILED_TOTAL),
            "time_check_cancelled_total": n(&TIME_CHECK_CANCELLED_TOTAL),
            "time_check_cancel_failed_total": n(&TIME_CHECK_CANCEL_FAILED_TOTAL)
        },
        "anticheat": {
            "queue_depth": n(&ANTICHEAT_QUEUE_DEPTH),
            "enqueued_total": n(&ANTICHEAT_ENQUEUED_TOTAL),
            "dropped_total": n(&ANTICHEAT_DROPPED_TOTAL),
            "screened_out_total": n(&ANTICHEAT_SCREENED_OUT_TOTAL),
            "telemetry_discarded_total": n(&TELEMETRY_DISCARDED_TOTAL),
            "linkage_flagged_total": n(&LINKAGE_FLAGGED_TOTAL),
            "linkage_hard_blocked_total": n(&LINKAGE_HARD_BLOCKED_TOTAL)
        },
        "prizes": {
            "distributed_total": n(&PRIZE_DISTRIBUTED_TOTAL),
            "held_total": n(&PRIZE_DISTRIBUTION_HELD_TOTAL),
            "events_held": n(&PRIZE_EVENTS_HELD),
            "not_checked_games": n(&ANTICHEAT_NOT_CHECKED_GAMES)
        },
        "guards": {
            "auth_unconfigured_relay_rejected_total": n(&AUTH_UNCONFIGURED_RELAY_REJECTED_TOTAL),
            "session_create_throttled_total": n(&SESSION_CREATE_THROTTLED_TOTAL),
            "sponsorship_budget_exhausted_total": n(&SPONSORSHIP_BUDGET_EXHAUSTED_TOTAL),
            "rates_fetch_failed_total": n(&RATES_FETCH_FAILED_TOTAL),
            "rates_sanity_rejected_total": n(&RATES_SANITY_REJECTED_TOTAL),
            "rates_source_divergence_total": n(&RATES_SOURCE_DIVERGENCE_TOTAL)
        }
    })))
}

async fn db_stats(State(state): State<AppState>) -> Result<Json<serde_json::Value>, StatusCode> {
    let pool = state.store.pool();
    let sessions_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions")
        .fetch_one(&pool)
        .await
        .map_err(reporting::query_error)?;
    let games_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM games")
        .fetch_one(&pool)
        .await
        .map_err(reporting::query_error)?;
    let users_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE deleted_at IS NULL")
        .fetch_one(&pool)
        .await
        .map_err(reporting::query_error)?;

    let db_path = pool.connect_options().get_filename().to_path_buf();
    let db_bytes = std::fs::metadata(&db_path).ok().map(|m| {
        let wal = std::path::PathBuf::from(format!("{}-wal", db_path.display()));
        m.len() + std::fs::metadata(wal).map_or(0, |m| m.len())
    });

    Ok(Json(json!({
        "sessions_rows": sessions_rows,
        "games_rows": games_rows,
        "users_rows": users_rows,
        "db_bytes": db_bytes,
        "db_mb": db_bytes.map(|bytes| bytes as f64 / 1_048_576.0),
    })))
}

async fn tls_expiry() -> Result<Json<serde_json::Value>, StatusCode> {
    let domain = std::env::var("TLS_DOMAIN").unwrap_or_default();
    if domain.is_empty() {
        return Ok(Json(json!([{
            "domain": null,
            "status": "no_cert",
            "days_remaining": null,
            "note": "TLS_DOMAIN not set in .env — nothing to check",
        }])));
    }

    let cert_path = format!("/etc/letsencrypt/live/{domain}/cert.pem");
    let Ok(pem_bytes) = std::fs::read(&cert_path) else {
        return Ok(Json(json!([{
            "domain": domain,
            "cert_path": cert_path,
            "status": "no_cert",
            "days_remaining": null,
            "note": "TLS not yet configured on this node",
        }])));
    };

    match parse_cert_not_after_unix(&pem_bytes) {
        Some(not_after_unix) => {
            let days_remaining = (not_after_unix - now_secs() as i64).div_euclid(86_400);
            Ok(Json(json!([{
                "domain": domain,
                "cert_path": cert_path,
                "status": "found",
                "days_remaining": days_remaining,
            }])))
        }
        None => Ok(Json(json!([{
            "domain": domain,
            "cert_path": cert_path,
            "status": "found",
            "days_remaining": null,
            "note": "cert file present but could not be parsed",
        }]))),
    }
}

fn parse_cert_not_after_unix(pem_bytes: &[u8]) -> Option<i64> {
    let (_, pem) = x509_parser::pem::parse_x509_pem(pem_bytes).ok()?;
    let cert = pem.parse_x509().ok()?;
    Some(cert.validity().not_after.timestamp())
}

async fn ip_ban(Json(req): Json<IpBanReq>) -> Result<Json<serde_json::Value>, StatusCode> {
    let entry = IpBanEntry {
        ip: req.ip.clone(),
        reason: req.reason.clone(),
        banned_at: now_secs(),
    };
    if let Ok(mut bans) = IP_BANS.lock() {
        bans.push(entry);
    }
    add_audit(None, "ip_ban", &req.ip, &req.reason).await;
    info!("[admin] IP banned: {} reason={}", req.ip, req.reason);
    Ok(Json(json!({ "ok": true, "ip": req.ip })))
}

async fn list_ip_bans() -> Result<Json<serde_json::Value>, StatusCode> {
    let bans = IP_BANS.lock().map(|b| b.clone()).unwrap_or_default();
    Ok(Json(json!({ "bans": bans })))
}

async fn assign_dispute(
    State(state): State<AppState>,
    Path(game_id): Path<u64>,
    Json(req): Json<AssignDisputeReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let flagged_repo = crate::db::repository::FlaggedGameRepository::new(state.store.pool());
    flagged_repo
        .assign(game_id as i64, &req.reviewer)
        .await
        .map_err(|e| {
            error!(
                "[admin] Failed to persist dispute assignment for game {}: {}",
                game_id, e
            );
            StatusCode::INTERNAL_SERVER_ERROR
        })?;
    add_audit(
        Some(state.store.pool()),
        "assign_dispute",
        &format!("game_{}", game_id),
        &req.reviewer,
    )
    .await;
    Ok(Json(
        json!({ "ok": true, "game_id": game_id, "reviewer": req.reviewer }),
    ))
}

#[derive(Deserialize)]
struct FillBotsReq {
    count: Option<u16>,
    elo: Option<u32>,
}

async fn fill_tournament_bots(
    Path(id): Path<u64>,
    State(state): State<AppState>,
    Json(req): Json<FillBotsReq>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let store = &state.tournament_store;
    let tournament = store.get(id).await.ok_or(StatusCode::NOT_FOUND)?;

    let max = tournament.max_players as usize;
    let current = tournament.players.len();
    let bot_elo = req.elo.unwrap_or(1200);
    let fill_count = req
        .count
        .map(|c| (c as usize).min(max.saturating_sub(current)))
        .unwrap_or(max.saturating_sub(current));

    if fill_count == 0 {
        return Ok(Json(
            json!({ "ok": true, "added": 0, "message": "tournament already full" }),
        ));
    }

    let bots: Vec<String> = (0..fill_count)
        .map(|i| format!("Bot{:04}_{:08x}", i, id))
        .collect();

    store
        .update(id, |t| {
            for bot in &bots {
                t.players.push(bot.clone());
                t.player_elos.push(bot_elo);
            }
        })
        .await;

    match store.start_tournament(id).await {
        Ok(()) => {
            add_audit(
                Some(state.store.pool()),
                "fill_bots",
                &format!("tournament_{}", id),
                &format!("added {} bots", fill_count),
            )
            .await;
            info!(
                "[admin] Filled tournament {} with {} bots, started bracket",
                id, fill_count
            );
            Ok(Json(json!({
                "ok": true,
                "tournament_id": id,
                "added": fill_count,
                "total_players": current + fill_count,
                "bots": bots,
            })))
        }
        Err(e) => {
            tracing::error!("[admin] fill-bots: start_tournament failed: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}
