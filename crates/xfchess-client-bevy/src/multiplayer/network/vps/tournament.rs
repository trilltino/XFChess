use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use super::client::{client, vps_base};

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct TournamentSummary {
    pub tournament_id: u64,
    pub name: String,
    /// Per player, in USDC units. `None` when this version cannot enter the event.
    #[serde(default)]
    pub entry_fee_units: Option<u64>,
    #[serde(default)]
    pub prize_units: u64,
    pub registered: usize,
    pub status: String,
    pub is_private: bool,
    pub is_tournament: bool,
    #[serde(default = "default_tournament_source")]
    pub source: String,
    #[serde(default)]
    pub max_players: usize,
    #[serde(default)]
    pub min_elo: u32,
    #[serde(default)]
    pub max_elo: u32,
    #[serde(default)]
    pub round_deadline_at: Option<i64>,
    #[serde(default)]
    pub format: String,
    /// Finished, and the results are checked before prizes are paid.
    #[serde(default)]
    pub results_under_review: bool,
}

fn default_tournament_source() -> String {
    "on_chain".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameState {
    Live,
    Upcoming,
    Finished,
}

impl GameState {
    fn parse(s: &str) -> Self {
        match s {
            "live" => Self::Live,
            "finished" => Self::Finished,
            _ => Self::Upcoming,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TournamentGameListing {
    pub tournament_id: u64,
    pub tournament_name: String,
    pub round: u8,
    pub match_index: u16,
    pub white: Option<String>,
    pub black: Option<String>,
    pub white_name: Option<String>,
    pub black_name: Option<String>,
    pub game_id: u64,
    pub status: String,
    pub state: GameState,
    pub move_count: i64,
    pub last_move_at: i64,
    pub result: Option<String>,
    pub broadcast_delay_secs: i64,
    pub watchable: bool,
    pub not_watchable_reason: Option<String>,
}

impl TournamentGameListing {
    pub fn last_move_label(&self) -> Option<String> {
        if self.last_move_at == 0 {
            return None;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let age = (now - self.last_move_at).max(0);
        Some(match age {
            0..=59 => format!("last move {age}s ago"),
            60..=3599 => format!("last move {}m ago", age / 60),
            _ => format!("last move {}h ago", age / 3600),
        })
    }
}

impl TournamentGameListing {
    pub fn white_label(&self) -> String {
        player_label(&self.white_name, &self.white)
    }

    pub fn black_label(&self) -> String {
        player_label(&self.black_name, &self.black)
    }
}

fn player_label(name: &Option<String>, pubkey: &Option<String>) -> String {
    if let Some(n) = name {
        return n.clone();
    }
    match pubkey.as_deref() {
        Some(p) if p.len() > 8 => format!("{}…{}", &p[..4], &p[p.len() - 4..]),
        Some(p) => p.to_string(),
        None => "TBD".to_string(),
    }
}

static USERNAME_CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();

fn resolve_username(pubkey: &str) -> Option<String> {
    let cache = USERNAME_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().ok().and_then(|c| c.get(pubkey).cloned()) {
        return hit;
    }
    let resolved = super::identity::fetch_player_profile(pubkey)
        .ok()
        .map(|p| p.username)
        .filter(|u| !u.is_empty());
    if let Ok(mut c) = cache.lock() {
        c.insert(pubkey.to_string(), resolved.clone());
    }
    resolved
}

#[derive(Deserialize)]
struct BracketMatch {
    match_index: u16,
    round: u8,
    player_white: Option<String>,
    player_black: Option<String>,
    game_id: Option<u64>,
    status: String,
}

pub fn fetch_game_pgn(game_id: u64) -> Result<String, String> {
    let resp = client()?
        .get(format!("{}/games/{}/pgn", vps_base(), game_id))
        .send()
        .map_err(|e| format!("PGN request failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("PGN unavailable: HTTP {}", resp.status()));
    }

    let body: serde_json::Value = resp
        .json()
        .map_err(|e| format!("PGN response was not JSON: {e}"))?;

    body.get("pgn")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| "this game has no recorded moves to replay".to_string())
}

pub fn fetch_tournament_games(tournament_id: u64) -> Result<Vec<TournamentGameListing>, String> {
    let resp = client()?
        .get(format!(
            "{}/api/tournament/{}/games",
            vps_base(),
            tournament_id
        ))
        .send()
        .map_err(|e| format!("tournament games request failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("tournament games: HTTP {}", resp.status()));
    }

    let body: serde_json::Value = resp
        .json()
        .map_err(|e| format!("tournament games: bad JSON: {e}"))?;

    let tournament_name = body
        .get("tournament_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    let games = body
        .get("games")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    Ok(games
        .into_iter()
        .map(|g| {
            let str_at = |k: &str| {
                g.get(k)
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .filter(|s| !s.is_empty())
            };
            TournamentGameListing {
                tournament_id,
                tournament_name: tournament_name.clone(),
                round: g.get("round").and_then(|v| v.as_u64()).unwrap_or(0) as u8,
                match_index: g.get("board").and_then(|v| v.as_u64()).unwrap_or(0) as u16,
                white: str_at("white"),
                black: str_at("black"),
                white_name: str_at("white_name"),
                black_name: str_at("black_name"),
                game_id: g.get("game_id").and_then(|v| v.as_u64()).unwrap_or(0),
                status: str_at("state").unwrap_or_else(|| "upcoming".into()),
                state: GameState::parse(g.get("state").and_then(|v| v.as_str()).unwrap_or("")),
                move_count: g.get("move_count").and_then(|v| v.as_i64()).unwrap_or(0),
                last_move_at: g.get("last_move_at").and_then(|v| v.as_i64()).unwrap_or(0),
                result: str_at("result"),
                broadcast_delay_secs: g
                    .get("broadcast_delay_secs")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0),
                watchable: g
                    .get("watchable")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                not_watchable_reason: str_at("not_watchable_reason"),
            }
        })
        .collect())
}

pub fn list_tournament_games() -> Result<Vec<TournamentGameListing>, String> {
    let tournaments = list_tournaments()?;
    let mut out = Vec::new();
    for t in tournaments.into_iter().filter(|t| t.is_tournament) {
        let resp = match client()?
            .get(format!(
                "{}/api/tournament/{}/bracket",
                vps_base(),
                t.tournament_id
            ))
            .send()
        {
            Ok(r) if r.status().is_success() => r,
            _ => continue, // e.g. not started yet — no bracket, no games
        };
        let Ok(bracket) = resp.json::<serde_json::Value>() else {
            continue;
        };
        let matches: Vec<Option<BracketMatch>> = bracket
            .get("matches")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        for m in matches.into_iter().flatten() {
            let Some(game_id) = m.game_id else { continue };
            let white_name = m.player_white.as_deref().and_then(resolve_username);
            let black_name = m.player_black.as_deref().and_then(resolve_username);
            out.push(TournamentGameListing {
                tournament_id: t.tournament_id,
                tournament_name: t.name.clone(),
                round: m.round,
                match_index: m.match_index,
                white: m.player_white,
                black: m.player_black,
                white_name,
                black_name,
                game_id,
                // Bracket records lack watchability data; use fetch_tournament_games for Watch buttons.
                state: match m.status.as_str() {
                    "Active" => GameState::Live,
                    "Completed" => GameState::Finished,
                    _ => GameState::Upcoming,
                },
                move_count: 0,
                last_move_at: 0,
                result: None,
                broadcast_delay_secs: 0,
                watchable: false,
                not_watchable_reason: Some("open the tournament for live status".into()),
                status: m.status,
            });
        }
    }
    Ok(out)
}

pub fn list_tournaments() -> Result<Vec<TournamentSummary>, String> {
    let http = client()?;
    let configured_base = vps_base();
    let runtime = http
        .get(format!("{configured_base}/api/runtime-info"))
        .send()
        .map_err(|e| format!("vps runtime identity: {e}"))?;
    if !runtime.status().is_success() {
        return Err(format!("vps runtime identity: HTTP {}", runtime.status()));
    }
    let runtime: serde_json::Value = runtime
        .json()
        .map_err(|e| format!("vps runtime identity parse: {e}"))?;
    // `crate::solana` only exists with the `solana` feature; the default
    // (non-Solana) build has no program ID to compare against.
    #[cfg(feature = "solana")]
    {
        let expected_program = crate::solana::instructions::PROGRAM_ID;
        let actual_program = runtime
            .get("program_id")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        if actual_program != expected_program {
            return Err(format!(
                "vps runtime mismatch: expected program {expected_program}, got {actual_program}"
            ));
        }
    }
    #[cfg(not(feature = "solana"))]
    let _ = &runtime;

    let resp = http
        .get(format!("{configured_base}/api/tournaments"))
        .send()
        .map_err(|e| format!("vps list_tournaments: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("vps list_tournaments: HTTP {}", resp.status()));
    }

    let body = resp
        .text()
        .map_err(|e| format!("vps list_tournaments body: {e}"))?;
    parse_tournament_list_body(&body)
}

fn parse_tournament_list_body(body: &str) -> Result<Vec<TournamentSummary>, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("vps list_tournaments parse: {e}"))?;
    let tournaments_value = if value.is_array() {
        value
    } else {
        value
            .get("value")
            .or_else(|| value.get("Value"))
            .or_else(|| value.get("tournaments"))
            .cloned()
            .ok_or_else(|| {
                format!(
                    "vps list_tournaments parse: expected array or wrapped array, got {}",
                    body.chars().take(160).collect::<String>()
                )
            })?
    };
    let tournaments = serde_json::from_value::<Vec<TournamentSummary>>(tournaments_value)
        .map_err(|e| format!("vps list_tournaments parse entries: {e}"))?;

    Ok(tournaments
        .into_iter()
        .filter(|t| t.source == "on_chain" || t.source.is_empty() || t.is_tournament)
        .collect())
}

pub fn tournament_session_create_game(
    tournament_id: u64,
    game_id: u64,
    wallet_pubkey: &str,
) -> Result<String, String> {
    let resp = client()?
        .post(format!(
            "{}/api/tournament/{}/session-create-game",
            vps_base(),
            tournament_id
        ))
        .json(&serde_json::json!({ "game_id": game_id, "wallet_pubkey": wallet_pubkey }))
        .send()
        .map_err(|e| format!("tournament_session_create_game: {e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        return Err(format!(
            "tournament_session_create_game: HTTP {status} — {body}"
        ));
    }
    let data = resp
        .json::<serde_json::Value>()
        .map_err(|e| format!("tournament_session_create_game parse: {e}"))?;
    data.get("session_pubkey")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "Missing session_pubkey in response".to_string())
}

pub fn tournament_session_join_game(
    tournament_id: u64,
    game_id: u64,
    wallet_pubkey: &str,
) -> Result<String, String> {
    let resp = client()?
        .post(format!(
            "{}/api/tournament/{}/session-join-game",
            vps_base(),
            tournament_id
        ))
        .json(&serde_json::json!({ "game_id": game_id, "wallet_pubkey": wallet_pubkey }))
        .send()
        .map_err(|e| format!("tournament_session_join_game: {e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        return Err(format!(
            "tournament_session_join_game: HTTP {status} — {body}"
        ));
    }
    let data = resp
        .json::<serde_json::Value>()
        .map_err(|e| format!("tournament_session_join_game parse: {e}"))?;
    data.get("session_pubkey")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "Missing session_pubkey in response".to_string())
}

#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq)]
pub enum PlayerState {
    NotRegistered,
    Registered,
    MatchReady,
    AwaitingGameId,
    AwaitingOpponent,
    Eliminated,
    Champion,
    Cancelled,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct BlockedBy {
    pub round: u8,
    pub matches_remaining: usize,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct LastMatchResult {
    pub round: u8,
    pub won: bool,
    pub opponent: String,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct MyMatch {
    pub match_index: u16,
    pub round: Option<u8>,
    pub board: Option<u16>,
    pub game_id: Option<u64>,
    pub opponent_pubkey: String,
    pub opponent_node_id: Option<String>,
    pub your_color: String,
    pub is_bye: bool,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct MyTournamentStatus {
    pub state: PlayerState,
    pub registered: bool,
    pub round: Option<u8>,
    pub total_rounds: u8,
    #[serde(rename = "match")]
    pub my_match: Option<MyMatch>,
    pub blocked_by: Option<BlockedBy>,
    pub last_result: Option<LastMatchResult>,
    pub placing: Option<u8>,
    pub prize_units: Option<u64>,
}

pub fn my_tournament_status(
    tournament_id: u64,
    player_pubkey: &str,
) -> Result<MyTournamentStatus, String> {
    // Construct the query inline: reqwest query support is disabled and base58 needs no URL escaping.
    let resp = client()?
        .get(format!(
            "{}/api/tournament/{}/my-status?player={}",
            vps_base(),
            tournament_id,
            player_pubkey
        ))
        .send()
        .map_err(|e| format!("vps my_tournament_status: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("vps my_tournament_status: HTTP {}", resp.status()));
    }
    resp.json::<MyTournamentStatus>()
        .map_err(|e| format!("vps my_tournament_status parse: {e}"))
}

pub fn confirm_join(
    tournament_id: u64,
    player_pubkey: &str,
    elo: u32,
    signature: &str,
    password: Option<&str>,
) -> Result<u32, String> {
    let mut body = serde_json::json!({
        "player": player_pubkey,
        "elo": elo,
        "signature": signature,
    });
    if let Some(pw) = password {
        body["password"] = serde_json::Value::String(pw.to_string());
    }
    let resp = client()?
        .post(format!(
            "{}/api/tournament/{}/confirm-join",
            vps_base(),
            tournament_id
        ))
        .json(&body)
        .send()
        .map_err(|e| format!("vps confirm_join: {e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().unwrap_or_default();
        // Retry 202 while RPC propagation catches up with the registration transaction.
        return Err(format!("vps confirm_join: HTTP {status} - {body}"));
    }
    let data = resp
        .json::<serde_json::Value>()
        .map_err(|e| format!("vps confirm_join parse: {e}"))?;
    data.get("slot")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .ok_or_else(|| "Missing slot in confirm-join response".to_string())
}

pub fn confirm_join_with_retry(
    tournament_id: u64,
    player_pubkey: &str,
    elo: u32,
    signature: &str,
    password: Option<&str>,
) -> Result<u32, String> {
    let mut last_err = String::new();
    for attempt in 0..6 {
        match confirm_join(tournament_id, player_pubkey, elo, signature, password) {
            Ok(slot) => return Ok(slot),
            Err(e) => {
                last_err = e;
                // Retry propagation failures; 403/409 responses are definitive.
                if !(last_err.contains("202") || last_err.contains("502")) {
                    return Err(last_err);
                }
                std::thread::sleep(std::time::Duration::from_millis(1500 * (attempt + 1)));
            }
        }
    }
    Err(format!("confirm_join gave up after retries: {last_err}"))
}

#[cfg(test)]
mod tests {
    use super::parse_tournament_list_body;

    fn tournament_json() -> serde_json::Value {
        serde_json::json!({
            "tournament_id": 1789854523096u64,
            "name": "2-player Single-elimination",
            "entry_fee_units": 0,
            "prize_units": 0,
            "max_players": 2,
            "registered": 0,
            "status": "Registration",
            "is_private": false,
            "is_tournament": true,
            "source": "on_chain",
            "min_elo": 0,
            "max_elo": 4294967295u32,
            "format": "single_elimination",
            "scheduled_at": null
        })
    }

    #[test]
    fn parses_bare_tournament_array() -> Result<(), Box<dyn std::error::Error>> {
        let body = serde_json::to_string(&serde_json::json!([tournament_json()]))?;
        let list = parse_tournament_list_body(&body)?;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, "Registration");

        Ok(())
    }

    #[test]
    fn parses_wrapped_tournament_array() -> Result<(), Box<dyn std::error::Error>> {
        let body = serde_json::to_string(&serde_json::json!({
            "value": [tournament_json()],
            "Count": 1
        }))?;
        let list = parse_tournament_list_body(&body)?;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].tournament_id, 1789854523096);

        Ok(())
    }

    #[test]
    fn rejects_unexpected_tournament_shape() -> Result<(), Box<dyn std::error::Error>> {
        let err = parse_tournament_list_body(r#"{"ok":true}"#)
            .err()
            .ok_or("expected an error")?;
        assert!(err.contains("expected array or wrapped array"));

        Ok(())
    }
}
