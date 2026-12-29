use xfchess_client_compat::prelude::*;
mod admin_connection;
use admin_connection::{abbreviate, is_insecure_remote, prefix};
use anyhow::Context;
use std::env;
use std::io::{self, Write};

use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use xfchess_platform_api::money;

static SERVICE_URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn server_url() -> anyhow::Result<String> {
    if let Some(url) = SERVICE_URL.get() {
        return Ok(url.clone());
    }
    let url = resolve_service_url()?;
    let _ = SERVICE_URL.set(url.clone());
    Ok(url)
}

fn resolve_service_url() -> anyhow::Result<String> {
    if let Ok(url) = env::var("SIGNING_SERVICE_URL") {
        if is_insecure_remote(&url) {
            anyhow::bail!(
                "SIGNING_SERVICE_URL={url} is plain http to a non-loopback host. \
                 Use https, or a loopback SSH-tunnel port (http://127.0.0.1:8091)."
            );
        }
        return Ok(url);
    }

    println!("\nSelect environment:");
    println!("  1. LOCAL      http://127.0.0.1:8090");
    println!("  2. PRODUCTION http://127.0.0.1:8091  (requires an SSH tunnel)");
    print!("  Choice [1/2]: ");
    io::stdout().flush().context("terminal output failed")?;
    let mut buf = String::new();
    if io::stdin().read_line(&mut buf)? == 0 {
        anyhow::bail!("terminal input closed");
    }
    Ok(match buf.trim() {
        "2" => {
            let url = "http://127.0.0.1:8091".to_string();
            if !health_ok(&url) {
                eprintln!("\n[!] No backend reachable at {url}. Open the tunnel first:");
                eprintln!(
                    "    ssh -i ~/.ssh/xfchess_vps -N -L 8091:127.0.0.1:8090 tunnel@178.104.55.19\n"
                );
                std::process::exit(1);
            }
            url
        }
        _ => "http://127.0.0.1:8090".to_string(),
    })
}

fn health_ok(url: &str) -> bool {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .ok()
        .and_then(|c| c.get(format!("{url}/health")).send().ok())
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

/// A client that sends the admin session, signing in on first use.
fn client() -> anyhow::Result<reqwest::blocking::Client> {
    let token = admin_connection::session_token(&server_url()?)?;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "Content-Type",
        reqwest::header::HeaderValue::from_static("application/json"),
    );
    headers.insert(
        admin_connection::SESSION_HEADER,
        reqwest::header::HeaderValue::from_str(&token)
            .context("the session token is not a valid header value")?,
    );
    reqwest::blocking::Client::builder()
        .default_headers(headers)
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .context("Failed to build HTTP client")
}

fn prompt(label: &str) -> anyhow::Result<String> {
    print!("  {}: ", label);
    io::stdout().flush().context("terminal output failed")?;
    let mut buf = String::new();
    if io::stdin().read_line(&mut buf)? == 0 {
        anyhow::bail!("terminal input closed");
    }
    Ok(buf.trim().to_string())
}

fn prompt_default(label: &str, default: &str) -> anyhow::Result<String> {
    print!("  {} [{}]: ", label, default);
    io::stdout().flush().context("terminal output failed")?;
    let mut buf = String::new();
    if io::stdin().read_line(&mut buf)? == 0 {
        anyhow::bail!("terminal input closed");
    }
    let s = buf.trim().to_string();
    Ok(if s.is_empty() { default.to_string() } else { s })
}

fn confirm(label: &str) -> anyhow::Result<bool> {
    let s = prompt_default(label, "N")?.to_lowercase();
    Ok(s == "y" || s == "yes")
}

fn read_u64(label: &str) -> anyhow::Result<u64> {
    loop {
        match prompt(label)?.parse::<u64>() {
            Ok(n) => return Ok(n),
            Err(_) => println!("  [!] Not a valid number, try again."),
        }
    }
}

fn read_u16(label: &str) -> anyhow::Result<u16> {
    loop {
        match prompt(label)?.parse::<u16>() {
            Ok(n) => return Ok(n),
            Err(_) => println!("  [!] Not a valid number, try again."),
        }
    }
}

fn read_usize(label: &str) -> anyhow::Result<usize> {
    loop {
        match prompt(label)?.parse::<usize>() {
            Ok(n) => return Ok(n),
            Err(_) => println!("  [!] Not a valid number, try again."),
        }
    }
}

fn read_u32_opt(label: &str) -> anyhow::Result<Option<u32>> {
    let s = prompt(&format!("{} (leave blank to skip)", label))?;
    Ok(if s.is_empty() { None } else { s.parse().ok() })
}

fn parse_datetime(s: &str) -> Option<i64> {
    let fmts = ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"];
    for fmt in &fmts {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(Utc.from_utc_datetime(&naive).timestamp());
        }
    }
    None
}

fn read_scheduled_at() -> anyhow::Result<Option<i64>> {
    println!("  Enter scheduled start time in UTC (format: YYYY-MM-DD HH:MM)");
    println!("  Leave blank to open tournament immediately.");
    let s = prompt("Scheduled at (UTC)")?;
    if s.is_empty() {
        return Ok(None);
    }
    Ok(match parse_datetime(&s) {
        Some(ts) => {
            let dt: DateTime<Utc> = DateTime::from_timestamp(ts, 0).unwrap_or_default();
            println!(
                "  [OK] Scheduled for: {} UTC (Unix: {})",
                dt.format("%Y-%m-%d %H:%M:%S"),
                ts
            );
            Some(ts)
        }
        None => {
            println!("  [!] Could not parse datetime — tournament will open immediately.");
            None
        }
    })
}

fn read_max_players() -> anyhow::Result<u16> {
    println!("  For Single Elimination: must be a power of 2 (2, 4, 8, 16, 32, 64, 128, 256)");
    println!("  For Swiss: any value >= 2");
    loop {
        let n = read_u16("Max entrants")?;
        if n >= 2 {
            return Ok(n);
        }
        println!("  [!] Minimum 2 players required.");
    }
}

/// A USDC amount in units; blank is 0.
fn read_usdc(label: &str) -> anyhow::Result<u64> {
    loop {
        let typed = prompt(label)?;
        if typed.is_empty() {
            return Ok(0);
        }
        match money::parse(&typed) {
            Ok(units) => return Ok(units),
            Err(_) => println!("  Type an amount such as 5.00."),
        }
    }
}

fn read_prize_shares(max_players: u16, is_free: bool) -> anyhow::Result<[u16; 4]> {
    if is_free {
        println!("  [FREE] No monetary prizes.");
        return Ok([0, 0, 0, 0]);
    }
    let default_shares = if max_players >= 16 {
        [5000u16, 3000, 1500, 500]
    } else {
        [10000u16, 0, 0, 0]
    };
    let default_label = format!(
        "{:.0}% / {:.0}% / {:.0}% / {:.0}%",
        default_shares[0] as f32 / 100.0,
        default_shares[1] as f32 / 100.0,
        default_shares[2] as f32 / 100.0,
        default_shares[3] as f32 / 100.0,
    );
    println!("  Default prize split: {}", default_label);
    if !confirm("Customise prize shares?")? {
        return Ok(default_shares);
    }
    println!("  Enter shares as basis points (10000 = 100%). Must sum to ≤ 10000.");
    let first = read_u16("1st place (bps)")?;
    let second = read_u16("2nd place (bps)")?;
    let third = read_u16("3rd place (bps)")?;
    let fourth = read_u16("4th place (bps)")?;
    let total = first as u32 + second as u32 + third as u32 + fourth as u32;
    if total > 10000 {
        println!("  [!] Total {} bps > 10000. Using defaults.", total);
        return Ok(default_shares);
    }
    Ok([first, second, third, fourth])
}

#[derive(Debug, Deserialize)]
struct TournamentSummary {
    tournament_id: u64,
    name: String,
    entry_fee_units: Option<u64>,
    max_players: u16,
    registered: usize,
    status: String,
}

#[derive(Debug, Deserialize)]
struct TournamentDetail {
    tournament_id: u64,
    name: String,
    status: String,
    max_players: u16,
    entry_fee: u64,
    currency: Option<String>,
    players: Vec<String>,
    player_elos: Option<Vec<u32>>,
    #[serde(default)]
    usdc_prize_units: u64,
    prize_shares: Vec<u16>,
    winner: Option<String>,
    second_place: Option<String>,
    third_place: Option<String>,
    fourth_place: Option<String>,
    kyc_required: Option<bool>,
    scheduled_at: Option<i64>,
    elo_min: Option<u32>,
    elo_max: Option<u32>,
}

#[derive(Debug, Serialize)]
struct CreateTournamentReq {
    tournament_id: u64,
    name: String,
    entry_fee: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    usdc_sponsor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usdc_prize: Option<String>,
    max_players: u16,
    format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    swiss_rounds: Option<u8>,
    prize_shares: Option<[u16; 10]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    elo_min: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    elo_max: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_players: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scheduled_at: Option<i64>,
    kyc_required: bool,
}

#[derive(Debug, Serialize)]
struct RecordResultReq {
    match_index: usize,
    winner: String,
    loser: String,
}

#[derive(Debug, Serialize)]
struct SetMatchGameIdReq {
    match_index: usize,
    game_id: u64,
}

#[derive(Debug, Deserialize)]
struct KycStatus {
    verified: bool,
    verified_at: Option<i64>,
}

fn shorten(text: &str, length: usize) -> String {
    abbreviate(text, length)
}

/// What an event costs to enter. `None`: an old event, from before fees were in USDC.
fn fee_text(currency: Option<&str>, entry_fee: u64) -> String {
    match (currency, entry_fee) {
        (_, 0) => "FREE".to_string(),
        (Some("USDC"), units) => money::usdc(units),
        _ => "old event".to_string(),
    }
}

fn fmt_timestamp(ts: i64) -> String {
    DateTime::from_timestamp(ts, 0)
        .map(|dt: DateTime<Utc>| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| ts.to_string())
}

fn list_tournaments() -> anyhow::Result<()> {
    println!("\n[LIST] Fetching all tournaments…\n");
    let url = format!("{}/api/tournaments", server_url()?);
    match client()?.get(&url).send() {
        Ok(r) if r.status().is_success() => match r.json::<Vec<TournamentSummary>>() {
            Ok(ts) if ts.is_empty() => println!("  No tournaments found."),
            Ok(ts) => {
                println!("┌────────────┬─────────────────────────┬──────────┬─────────────┬───────────────┐");
                println!("│ ID         │ Name                    │ Status   │ Players     │ Entry Fee     │");
                println!("├────────────┼─────────────────────────┼──────────┼─────────────┼───────────────┤");
                for t in &ts {
                    let fee = fee_text(
                        t.entry_fee_units.map(|_| "USDC"),
                        t.entry_fee_units.unwrap_or(1),
                    );
                    println!(
                        "│ {:<10} │ {:<23} │ {:<8} │ {:>3}/{:<3}     │ {:<13} │",
                        t.tournament_id,
                        shorten(&t.name, 23),
                        prefix(&t.status, 8),
                        t.registered,
                        t.max_players,
                        fee,
                    );
                }
                println!("└────────────┴─────────────────────────┴──────────┴─────────────┴───────────────┘");
                println!("  {} tournament(s) total.", ts.len());
            }
            Err(e) => println!("  [ERROR] Parse error: {}", e),
        },
        Ok(r) => println!("  [ERROR] HTTP {}", r.status()),
        Err(e) => println!("  [ERROR] {}", e),
    }
    Ok(())
}

fn create_tournament() -> anyhow::Result<()> {
    println!("\n[CREATE] New Tournament\n");

    let tournament_id = read_u64("Tournament ID (unique number)")?;
    let name = prompt("Tournament name")?;

    println!("\n  Format options:");
    println!("    1  Single Elimination");
    println!("    2  Swiss");
    let (format_str, swiss_rounds) = loop {
        match prompt("Format [1/2]")?.as_str() {
            "1" | "" => break ("SingleElimination".to_string(), None),
            "2" => {
                let rounds = loop {
                    let r = read_u16("Number of Swiss rounds (e.g. 5)")?;
                    if r >= 2 {
                        break r as u8;
                    }
                    println!("  [!] Need at least 2 rounds.");
                };
                break ("Swiss".to_string(), Some(rounds));
            }
            _ => println!("  [!] Enter 1 or 2."),
        }
    };

    println!();
    let max_players = read_max_players()?;

    let min_players: Option<u16> = {
        let s = prompt(&format!(
            "Minimum players to start (leave blank for {})",
            max_players
        ))?;
        s.parse().ok()
    };

    println!("\n  A paid event needs a prize, funded by a sponsor before anyone can enter.");
    let entry_fee = read_usdc("Entry fee in USDC, e.g. 5.00 (blank for free)")?;
    let prize = read_usdc("Prize in USDC, e.g. 100 (blank for none)")?;
    let usdc_sponsor = if prize > 0 {
        Some(prompt("Wallet that will fund the prize")?)
    } else {
        None
    };

    println!();
    let prize_shares = read_prize_shares(max_players, prize == 0)?;

    println!("\n  ELO gating (optional — leave blank to allow all ratings)");
    let elo_min = read_u32_opt("Minimum ELO")?;
    let elo_max = read_u32_opt("Maximum ELO")?;

    println!("\n  CACF KYC — require players to have completed identity verification?");
    println!("  (Players must register via /identity/register on the website or in-game)");
    let kyc_required = confirm("Require KYC/CACF for all entrants?")?;

    println!();
    let scheduled_at = read_scheduled_at()?;

    println!("\n  ┌── Tournament Summary ──────────────────────────────────┐");
    println!("  │ ID:        {:<44}│", tournament_id);
    println!("  │ Name:      {:<44}│", shorten(&name, 44));
    println!(
        "  │ Format:    {:<44}│",
        swiss_rounds.map_or_else(
            || "Single Elimination".to_string(),
            |rounds| format!("Swiss ({rounds} rounds)")
        )
    );
    println!(
        "  │ Players:   max={}, min={:<36}│",
        max_players,
        min_players
            .map(|n| n.to_string())
            .unwrap_or_else(|| max_players.to_string())
    );
    println!("  │ Entry fee: {:<44}│", fee_text(Some("USDC"), entry_fee));
    println!(
        "  │ Prizes:    {:.0}% / {:.0}% / {:.0}% / {:.0}%{:<31}│",
        prize_shares[0] as f32 / 100.0,
        prize_shares[1] as f32 / 100.0,
        prize_shares[2] as f32 / 100.0,
        prize_shares[3] as f32 / 100.0,
        ""
    );
    println!(
        "  │ ELO range: {:<44}│",
        match (elo_min, elo_max) {
            (Some(mn), Some(mx)) => format!("{} – {}", mn, mx),
            (Some(mn), None) => format!("{} – (no max)", mn),
            (None, Some(mx)) => format!("(no min) – {}", mx),
            (None, None) => "Unrestricted".to_string(),
        }
    );
    println!(
        "  │ KYC req'd: {:<44}│",
        if kyc_required { "YES (CACF)" } else { "No" }
    );
    println!(
        "  │ Scheduled: {:<44}│",
        scheduled_at
            .map(fmt_timestamp)
            .unwrap_or_else(|| "Immediate (open now)".to_string())
    );
    println!("  └────────────────────────────────────────────────────────┘");

    if !confirm("\nConfirm creation?")? {
        println!("  Aborted.");
        return Ok(());
    }

    let req = CreateTournamentReq {
        tournament_id,
        name: name.clone(),
        entry_fee: money::amount(entry_fee),
        usdc_sponsor,
        usdc_prize: (prize > 0).then(|| money::amount(prize)),
        max_players,
        format: format_str,
        swiss_rounds,
        prize_shares: Some(std::array::from_fn(|place| {
            prize_shares.get(place).copied().unwrap_or(0)
        })),
        elo_min,
        elo_max,
        min_players,
        scheduled_at,
        kyc_required,
    };

    let url = format!("{}/admin/tournament/create", server_url()?);
    match client()?.post(&url).json(&req).send() {
        Ok(r) if r.status().is_success() => {
            println!(
                "  [OK] Tournament '{}' (ID {}) created.",
                name, tournament_id
            );
        }
        Ok(r) => {
            let status = r.status();
            let body = r.text().unwrap_or_default();
            println!("  [ERROR] HTTP {} — {}", status, body);
        }
        Err(e) => println!("  [ERROR] {}", e),
    }
    Ok(())
}

fn view_tournament() -> anyhow::Result<()> {
    let id = read_u64("Tournament ID")?;
    let url = format!("{}/api/tournament/{}", server_url()?, id);
    match client()?.get(&url).send() {
        Ok(r) if r.status().is_success() => match r.json::<TournamentDetail>() {
            Ok(t) => print_tournament_detail(&t),
            Err(e) => println!("  [ERROR] Parse error: {}", e),
        },
        Ok(r) if r.status() == 404 => println!("  [ERROR] Tournament {} not found.", id),
        Ok(r) => println!("  [ERROR] HTTP {}", r.status()),
        Err(e) => println!("  [ERROR] {}", e),
    }
    Ok(())
}

fn print_tournament_detail(t: &TournamentDetail) {
    let share = |place: usize| f32::from(t.prize_shares.get(place).copied().unwrap_or(0)) / 100.0;

    println!(
        "\n  ┌── Tournament #{} ─────────────────────────────────────┐",
        t.tournament_id
    );
    println!("  │ Name:      {:<44}│", shorten(&t.name, 44));
    println!("  │ Status:    {:<44}│", t.status);
    println!(
        "  │ Players:   {:>3}/{:<41}│",
        t.players.len(),
        t.max_players
    );
    println!(
        "  │ Entry fee: {:<44}│",
        fee_text(t.currency.as_deref(), t.entry_fee)
    );
    if t.usdc_prize_units > 0 {
        println!("  │ Prize pool:{:<44}│", money::usdc(t.usdc_prize_units));
        println!(
            "  │ Prize dist:{:.0}% / {:.0}% / {:.0}% / {:.0}%{:<31}│",
            share(0),
            share(1),
            share(2),
            share(3),
            ""
        );
    }
    println!(
        "  │ KYC req'd: {:<44}│",
        if t.kyc_required.unwrap_or(false) {
            "YES (CACF)"
        } else {
            "No"
        }
    );
    if let Some(ts) = t.scheduled_at {
        println!("  │ Scheduled: {:<44}│", fmt_timestamp(ts));
    }
    if let (Some(mn), Some(mx)) = (t.elo_min, t.elo_max) {
        println!("  │ ELO range: {:<44}│", format!("{} – {}", mn, mx));
    }
    if let Some(ref w) = t.winner {
        println!("  │ Winner:    {:<44}│", shorten(w, 44));
    }
    if let Some(ref p) = t.second_place {
        println!("  │ 2nd place: {:<44}│", shorten(p, 44));
    }
    if let Some(ref p) = t.third_place {
        println!("  │ 3rd place: {:<44}│", shorten(p, 44));
    }
    if let Some(ref p) = t.fourth_place {
        println!("  │ 4th place: {:<44}│", shorten(p, 44));
    }
    println!("  ├── Registered Players ──────────────────────────────────┤");
    if t.players.is_empty() {
        println!("  │ (none yet)                                              │");
    } else {
        let elos = t.player_elos.as_deref().unwrap_or(&[]);
        for (i, p) in t.players.iter().enumerate() {
            let elo_str = elos
                .get(i)
                .map(|e| format!("ELO {}", e))
                .unwrap_or_default();
            println!("  │ #{:<3} {:<36} {:<10}│", i + 1, shorten(p, 36), elo_str);
        }
    }
    println!("  └────────────────────────────────────────────────────────┘");
}

fn view_matches() -> anyhow::Result<()> {
    let id = read_u64("Tournament ID")?;
    let url = format!("{}/api/tournament/{}/bracket", server_url()?, id);
    match client()?.get(&url).send() {
        Ok(r) if r.status().is_success() => {
            match r.json::<serde_json::Value>() {
                Ok(v) => {
                    let matches = match v.get("matches").and_then(|m| m.as_array()) {
                        Some(ms) => ms.clone(),
                        None => {
                            println!("  No bracket data.");
                            return Ok(());
                        }
                    };
                    println!("\n  ┌── Matches ─────────────────────────────────────────────────────────┐");
                    println!(
                        "  │ {:^4} │ {:^5} │ {:^30} │ {:^30} │",
                        "Idx", "Round", "White", "Black"
                    );
                    println!(
                        "  ├──────┼───────┼────────────────────────────────┼────────────────────┤"
                    );
                    for (i, m_val) in matches.iter().enumerate() {
                        if m_val.is_null() {
                            println!("  │ {:>4} │  TBD  │ {:<30} │ {:<30} │", i, "-", "-");
                            continue;
                        }
                        let white = m_val["player_white"].as_str().unwrap_or("TBD");
                        let black = m_val["player_black"].as_str().unwrap_or("TBD");
                        let round = m_val["round"].as_u64().unwrap_or(0);
                        let status = m_val["status"].as_str().unwrap_or("?");
                        let idx = m_val["match_index"].as_u64().unwrap_or(i as u64);
                        let marker = match status {
                            "Completed" => "[DONE]   ",
                            "Active" => "[ACTIVE] ",
                            _ => "[PENDING]",
                        };
                        println!(
                            "  │ {:>4} │ {:>5} │ {:<30} │ {:<30} │  {}",
                            idx,
                            round,
                            shorten(white, 30),
                            shorten(black, 30),
                            marker
                        );
                        if let Some(winner) = m_val["winner"].as_str() {
                            println!("  │      │       │  Winner: {:<53}│", shorten(winner, 53));
                        }
                    }
                    println!(
                        "  └──────┴───────┴────────────────────────────────┴────────────────────┘"
                    );
                }
                Err(e) => println!("  [ERROR] Parse error: {}", e),
            }
        }
        Ok(r) if r.status() == 404 => println!("  [ERROR] Tournament not found."),
        Ok(r) => println!("  [ERROR] HTTP {}", r.status()),
        Err(e) => println!("  [ERROR] {}", e),
    }
    Ok(())
}

fn record_result() -> anyhow::Result<()> {
    println!("\n[RECORD RESULT]");
    let tournament_id = read_u64("Tournament ID")?;
    let match_index = read_usize("Match index")?;
    let winner = prompt("Winner pubkey (base58)")?;
    let loser = prompt("Loser pubkey (base58)")?;

    let url = format!(
        "{}/admin/tournament/{}/record-result",
        server_url()?,
        tournament_id
    );
    match client()?
        .post(&url)
        .json(&RecordResultReq {
            match_index,
            winner: winner.clone(),
            loser,
        })
        .send()
    {
        Ok(r) if r.status().is_success() => {
            println!("  [OK] Result recorded. Winner: {}", shorten(&winner, 50));
        }
        Ok(r) => {
            let status = r.status();
            let body = r.text().unwrap_or_default();
            println!("  [ERROR] HTTP {} — {}", status, body);
        }
        Err(e) => println!("  [ERROR] {}", e),
    }
    Ok(())
}

fn set_match_game_id() -> anyhow::Result<()> {
    println!("\n[SET GAME ID]");
    let tournament_id = read_u64("Tournament ID")?;
    let match_index = read_usize("Match index")?;
    let game_id = read_u64("Solana game ID")?;

    let url = format!(
        "{}/admin/tournament/{}/set-match-game-id",
        server_url()?,
        tournament_id
    );
    match client()?
        .post(&url)
        .json(&SetMatchGameIdReq {
            match_index,
            game_id,
        })
        .send()
    {
        Ok(r) if r.status().is_success() => {
            println!("  [OK] Match {} linked to game {}.", match_index, game_id);
        }
        Ok(r) => {
            let status = r.status();
            let body = r.text().unwrap_or_default();
            println!("  [ERROR] HTTP {} — {}", status, body);
        }
        Err(e) => println!("  [ERROR] {}", e),
    }
    Ok(())
}

fn start_swiss() -> anyhow::Result<()> {
    println!("\n[START SWISS]");
    let id = read_u64("Tournament ID")?;
    let url = format!("{}/admin/tournament/{}/initialize-swiss", server_url()?, id);
    match client()?.post(&url).json(&serde_json::json!({})).send() {
        Ok(r) if r.status().is_success() => println!("  [OK] Swiss tournament start queued."),
        Ok(r) => {
            let status = r.status();
            let body = r.text().unwrap_or_default();
            println!("  [ERROR] HTTP {} — {}", status, body);
        }
        Err(e) => println!("  [ERROR] {}", e),
    }
    Ok(())
}

fn check_kyc() -> anyhow::Result<()> {
    println!("\n[KYC STATUS CHECK]");
    println!("  Check whether a player has completed CACF identity verification.");
    let pubkey = prompt("Player wallet pubkey (base58)")?;
    if pubkey.is_empty() {
        println!("  Aborted.");
        return Ok(());
    }

    let url = format!("{}/identity/status/{}", server_url()?, pubkey);
    match client()?.get(&url).send() {
        Ok(r) if r.status().is_success() => match r.json::<KycStatus>() {
            Ok(k) => {
                let status = if k.verified {
                    "VERIFIED"
                } else {
                    "NOT VERIFIED"
                };
                let when = k
                    .verified_at
                    .map(fmt_timestamp)
                    .unwrap_or_else(|| "—".to_string());
                println!("  ┌─ KYC / CACF Status ───────────────────────────────┐");
                println!("  │ Wallet:    {:<42}│", shorten(&pubkey, 42));
                println!("  │ Status:    {:<42}│", status);
                println!("  │ Verified:  {:<42}│", when);
                println!("  └───────────────────────────────────────────────────┘");
            }
            Err(e) => println!("  [ERROR] Parse error: {}", e),
        },
        Ok(r) if r.status() == 404 => {
            println!("  [INFO] Wallet not found in KYC vault — NOT verified.");
        }
        Ok(r) => println!("  [ERROR] HTTP {}", r.status()),
        Err(e) => println!("  [ERROR] {}", e),
    }
    Ok(())
}

fn batch_kyc_check() -> anyhow::Result<()> {
    println!("\n[BATCH KYC CHECK]");
    println!("  Enter player pubkeys one per line. Empty line when done.");
    let mut pubkeys = Vec::new();
    loop {
        let s = prompt("Pubkey")?;
        if s.is_empty() {
            break;
        }
        pubkeys.push(s);
    }
    if pubkeys.is_empty() {
        println!("  No pubkeys entered.");
        return Ok(());
    }

    println!("\n  Checking {} wallet(s)…\n", pubkeys.len());
    let mut pass = 0usize;
    let mut fail = 0usize;
    for pk in &pubkeys {
        let url = format!("{}/identity/status/{}", server_url()?, pk);
        match client()?.get(&url).send() {
            Ok(r) if r.status().is_success() => match r.json::<KycStatus>() {
                Ok(k) if k.verified => {
                    let when = k.verified_at.map(fmt_timestamp).unwrap_or_default();
                    println!("  [PASS] {} — verified {}", shorten(pk, 46), when);
                    pass += 1;
                }
                Ok(_) => {
                    println!("  [FAIL] {} — NOT verified", shorten(pk, 46));
                    fail += 1;
                }
                Err(_) => {
                    println!("  [ERR]  {} — parse error", shorten(pk, 46));
                    fail += 1;
                }
            },
            Ok(r) if r.status() == 404 => {
                println!("  [FAIL] {} — NOT in KYC vault", shorten(pk, 46));
                fail += 1;
            }
            Ok(r) => println!("  [ERR]  {} — HTTP {}", shorten(pk, 46), r.status()),
            Err(e) => println!("  [ERR]  {} — {}", shorten(pk, 46), e),
        }
    }
    println!(
        "\n  Result: {} passed, {} failed / not verified.",
        pass, fail
    );
    Ok(())
}

fn calculate_prizes() -> anyhow::Result<()> {
    let id = read_u64("Tournament ID")?;
    let url = format!("{}/api/tournament/{}", server_url()?, id);
    match client()?.get(&url).send() {
        Ok(r) if r.status().is_success() => match r.json::<TournamentDetail>() {
            Ok(t) => {
                let pool = t.usdc_prize_units;
                let share = |place: usize| t.prize_shares.get(place).copied().unwrap_or(0);
                println!("\n  ┌── Prize Breakdown ─────────────────────────────────┐");
                if pool == 0 {
                    println!("  │ No prize for this tournament.                      │");
                } else {
                    println!("  │ Total pool: {:<39}│", money::usdc(pool));
                    let places = [
                        ("1st", share(0), t.winner.as_deref()),
                        ("2nd", share(1), t.second_place.as_deref()),
                        ("3rd", share(2), t.third_place.as_deref()),
                        ("4th", share(3), t.fourth_place.as_deref()),
                    ];
                    println!("  ├─────────────────────────────────────────────────────┤");
                    for (place, bps, wallet) in places {
                        if bps == 0 {
                            continue;
                        }
                        let amount = (pool as u128 * bps as u128 / 10000) as u64;
                        let recipient = wallet.unwrap_or("TBD");
                        println!(
                            "  │ {:<4} {:>13}  {:<36}│",
                            place,
                            money::usdc(amount),
                            shorten(recipient, 36)
                        );
                    }
                }
                println!("  └────────────────────────────────────────────────────┘");
            }
            Err(e) => println!("  [ERROR] Parse error: {}", e),
        },
        Ok(r) => println!("  [ERROR] HTTP {}", r.status()),
        Err(e) => println!("  [ERROR] {}", e),
    }
    Ok(())
}

// Permissionless Swiss round recovery uses direct RPC when the backend is
// unavailable. Requires a funded fee payer, not a privileged authority.

const DEFAULT_PROGRAM_ID: &str = "6idpQeH5YzXUT4sg8mG8dzxdK7ytmxfEyWkzUcNJJv4N";

fn advance_tournament_round_directly() -> anyhow::Result<()> {
    use sha2::{Digest, Sha256};
    use solana_sdk::{
        instruction::{AccountMeta, Instruction},
        pubkey::Pubkey,
        signature::{read_keypair_file, Signer},
        transaction::Transaction,
    };
    use std::str::FromStr;

    let tournament_id = read_u64("Tournament ID")?;
    let rpc_url = prompt_default(
        "Solana RPC URL",
        &env::var("SOLANA_RPC_URL").unwrap_or_else(|_| "https://api.devnet.solana.com".into()),
    )?;
    let program_id = match Pubkey::from_str(&prompt_default("Program ID", DEFAULT_PROGRAM_ID)?) {
        Ok(p) => p,
        Err(e) => {
            println!("  [ERROR] Invalid program ID: {e}");
            return Ok(());
        }
    };
    let boards_in_round: u16 = match prompt("Boards paired in the current round")?.trim().parse() {
        Ok(n) => n,
        Err(e) => {
            println!("  [ERROR] Invalid board count: {e}");
            return Ok(());
        }
    };
    let keypair_path = prompt("Path to the tournament authority keypair JSON file")?;
    let authority = match read_keypair_file(&keypair_path) {
        Ok(kp) => kp,
        Err(e) => {
            println!("  [ERROR] Could not read keypair: {e}");
            return Ok(());
        }
    };

    let (tournament_pda, _) =
        Pubkey::find_program_address(&[b"tournament", &tournament_id.to_le_bytes()], &program_id);

    // Anchor discriminator = sha256("global:advance_round")[..8], followed by
    // `tournament_id: u64` and `boards_in_round: u16` (borsh little-endian).
    let mut hasher = Sha256::new();
    hasher.update(b"global:advance_round");
    let mut disc = [0u8; 8];
    disc.copy_from_slice(&hasher.finalize()[..8]);
    let mut data = disc.to_vec();
    data.extend_from_slice(&tournament_id.to_le_bytes());
    data.extend_from_slice(&boards_in_round.to_le_bytes());

    // Account order must match `AdvanceRound`: tournament, authority.
    let accounts = vec![
        AccountMeta::new(tournament_pda, false),
        AccountMeta::new_readonly(authority.pubkey(), true),
    ];
    let ix = Instruction {
        program_id,
        accounts,
        data,
    };

    let rpc = solana_client::rpc_client::RpcClient::new(rpc_url);
    let blockhash = match rpc.get_latest_blockhash() {
        Ok(h) => h,
        Err(e) => {
            println!("  [ERROR] Could not fetch blockhash: {e}");
            return Ok(());
        }
    };
    let tx = Transaction::new_signed_with_payer(
        &[ix],
        Some(&authority.pubkey()),
        &[&authority],
        blockhash,
    );

    match rpc.send_sdk_and_confirm_transaction(&tx) {
        Ok(sig) => println!("  [OK] Round advanced. Signature: {sig}"),
        Err(e) => println!(
            "  [ERROR] {e}\n  (TournamentRoundIncomplete means not all {boards_in_round} boards of \
             the current round have been recorded on-chain yet; NotTournamentAuthority means \
             the keypair is not the tournament authority)"
        ),
    }
    Ok(())
}

fn print_header() -> anyhow::Result<()> {
    println!("\n╔═══════════════════════════════════════════════════════════════════╗");
    println!("║         XFChess Tournament Admin CLI                              ║");
    println!("╚═══════════════════════════════════════════════════════════════════╝");
    // Backend options sign in on first use; option 11 (direct-RPC recovery) needs no backend.
    let admin = env::var("ADMIN_USERNAME")
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "asked for".to_string());
    println!("  Admin  : {admin} (signs in at the first backend option)\n");
    Ok(())
}

fn print_menu() -> anyhow::Result<()> {
    println!("┌── Tournaments ────────────────────────────────────────────────────┐");
    println!("│  1.  List all tournaments                                         │");
    println!("│  2.  Create new tournament                                        │");
    println!("│  3.  View tournament details                                      │");
    println!("│  4.  View tournament bracket / matches                            │");
    println!("├── Match Operations ────────────────────────────────────────────────┤");
    println!("│  5.  Record match result                                          │");
    println!("│  6.  Set match game ID                                            │");
    println!("│  7.  Start Swiss tournament (initialize & open round 1)           │");
    println!("├── KYC / CACF ──────────────────────────────────────────────────────┤");
    println!("│  8.  Check single player KYC status                               │");
    println!("│  9.  Batch KYC check (multiple wallets)                           │");
    println!("├── Finance ─────────────────────────────────────────────────────────┤");
    println!("│  10. Calculate prize payout                                       │");
    println!("├── Recovery (direct RPC — works with no backend running) ─────────┤");
    println!("│  11. Advance a stalled Swiss tournament's round                  │");
    println!("│                                                                   │");
    println!("│  0.  Exit                                                         │");
    println!("└───────────────────────────────────────────────────────────────────┘");
    print!("\n  Choice: ");
    io::stdout().flush().context("terminal output failed")?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    print_header()?;
    loop {
        print_menu()?;
        let choice = {
            let mut buf = String::new();
            if io::stdin().read_line(&mut buf)? == 0 {
                anyhow::bail!("terminal input closed");
            }
            buf.trim().to_string()
        };
        println!();
        match choice.as_str() {
            "1" => list_tournaments()?,
            "2" => create_tournament()?,
            "3" => view_tournament()?,
            "4" => view_matches()?,
            "5" => record_result()?,
            "6" => set_match_game_id()?,
            "7" => start_swiss()?,
            "8" => check_kyc()?,
            "9" => batch_kyc_check()?,
            "10" => calculate_prizes()?,
            "11" => advance_tournament_round_directly()?,
            "0" | "q" | "quit" | "exit" => {
                println!("  Goodbye.\n");
                break;
            }
            _ => println!("  [!] Unknown option."),
        }
        println!();
    }
    Ok(())
}
