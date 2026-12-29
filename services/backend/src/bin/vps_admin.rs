mod admin_connection;
use admin_connection::{abbreviate, is_insecure_remote, prefix};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::env;
use std::io::{self, Write};

use std::sync::OnceLock;
use xfchess_platform_api::money;

static SERVICE_URL: OnceLock<String> = OnceLock::new();

fn vps_base() -> anyhow::Result<String> {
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
    let token = admin_connection::session_token(&vps_base()?)?;

    let mut h = reqwest::header::HeaderMap::new();
    h.insert(
        "Content-Type",
        reqwest::header::HeaderValue::from_static("application/json"),
    );
    h.insert(
        admin_connection::SESSION_HEADER,
        reqwest::header::HeaderValue::from_str(&token)
            .context("the session token is not a valid header value")?,
    );
    reqwest::blocking::Client::builder()
        .default_headers(h)
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .context("Failed to build HTTP client - check system configuration")
}

#[derive(Debug, Deserialize)]
struct TournamentSummary {
    tournament_id: u64,
    name: String,
    entry_fee_units: Option<u64>,
    #[serde(default)]
    prize_units: u64,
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
    #[serde(default)]
    usdc_prize_units: u64,
    players: Vec<String>,
    player_elos: Vec<u32>,
    prize_shares: Vec<u16>,
    winner: Option<String>,
    second_place: Option<String>,
    third_place: Option<String>,
    fourth_place: Option<String>,
    matches: Vec<Option<MatchDetail>>,
}

#[derive(Debug, Deserialize)]
struct MatchDetail {
    match_index: u16,
    round: u8,
    player_white: Option<String>,
    player_black: Option<String>,
    winner: Option<String>,
    game_id: Option<u64>,
}

#[derive(Debug, Serialize)]
struct CreateTournamentReq {
    tournament_id: u64,
    name: String,
    max_players: u16,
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

/// What an event costs to enter. `None`: an old event, from before fees were in USDC.
fn fee_text(currency: Option<&str>, entry_fee: u64) -> String {
    match (currency, entry_fee) {
        (_, 0) => "FREE".to_string(),
        (Some("USDC"), units) => money::usdc(units),
        _ => "old event".to_string(),
    }
}

fn print_header() -> anyhow::Result<()> {
    println!("\n╔══════════════════════════════════════════════════════════════════╗");
    println!("║           XFChess VPS Tournament Admin Console                   ║");
    println!("╚══════════════════════════════════════════════════════════════════╝");
    println!(" VPS: {}\n", vps_base()?);
    Ok(())
}

fn print_menu() -> anyhow::Result<()> {
    println!("┌─────────────────────────────────────────────────────────────────┐");
    println!("│  TOURNAMENT MANAGEMENT                                          │");
    println!("├─────────────────────────────────────────────────────────────────┤");
    println!("│  1. List all tournaments                                        │");
    println!("│  2. Create new tournament                                       │");
    println!("│  3. View tournament details & bracket                           │");
    println!("│  4. View tournament matches                                     │");
    println!("├─────────────────────────────────────────────────────────────────┤");
    println!("│  MATCH OPERATIONS                                               │");
    println!("├─────────────────────────────────────────────────────────────────┤");
    println!("│  5. Record match result                                         │");
    println!("│  6. Set match game ID                                           │");
    println!("├─────────────────────────────────────────────────────────────────┤");
    println!("│  ADMIN                                                          │");
    println!("├─────────────────────────────────────────────────────────────────┤");
    println!("│  7. Cancel tournament (refund all)                              │");
    println!("│  8. Calculate prize payout                                      │");
    println!("│                                                                 │");
    println!("│  0. Exit                                                        │");
    println!("└─────────────────────────────────────────────────────────────────┘");
    print!("\nEnter choice: ");
    io::stdout().flush().context("terminal output failed")?;
    Ok(())
}

fn read_line() -> anyhow::Result<String> {
    let mut input = String::new();
    if io::stdin().read_line(&mut input)? == 0 {
        anyhow::bail!("terminal input closed");
    }
    Ok(input.trim().to_string())
}

fn read_u64(prompt: &str) -> anyhow::Result<u64> {
    loop {
        print!("{}: ", prompt);
        io::stdout().flush().context("terminal output failed")?;
        match read_line()?.parse::<u64>() {
            Ok(n) => return Ok(n),
            Err(_) => println!("  Invalid number, try again."),
        }
    }
}

fn read_u16(prompt: &str) -> anyhow::Result<u16> {
    loop {
        print!("{}: ", prompt);
        io::stdout().flush().context("terminal output failed")?;
        match read_line()?.parse::<u16>() {
            Ok(n) => return Ok(n),
            Err(_) => println!("  Invalid number, try again."),
        }
    }
}

fn read_usize(prompt: &str) -> anyhow::Result<usize> {
    loop {
        print!("{}: ", prompt);
        io::stdout().flush().context("terminal output failed")?;
        match read_line()?.parse::<usize>() {
            Ok(n) => return Ok(n),
            Err(_) => println!("  Invalid number, try again."),
        }
    }
}

fn read_string(prompt: &str) -> anyhow::Result<String> {
    print!("{}: ", prompt);
    io::stdout().flush().context("terminal output failed")?;
    read_line()
}

fn confirm(prompt: &str) -> anyhow::Result<bool> {
    print!("{} [y/N]: ", prompt);
    io::stdout().flush().context("terminal output failed")?;
    let input = read_line()?.to_lowercase();
    Ok(input == "y" || input == "yes")
}

fn list_tournaments() -> anyhow::Result<()> {
    println!("\n[LIST] Fetching tournaments...\n");

    match client()?
        .get(format!("{}/api/tournaments", vps_base()?))
        .send()
    {
        Ok(resp) if resp.status().is_success() => match resp.json::<Vec<TournamentSummary>>() {
            Ok(tournaments) => {
                if tournaments.is_empty() {
                    println!("  No tournaments found.");
                    return Ok(());
                }

                println!("┌────────────┬─────────────────────────┬──────────┬─────────────┬───────────────┬────────────────┐");
                println!("│ ID         │ Name                    │ Status   │ Players     │ Entry Fee     │ Prize Pool     │");
                println!("├────────────┼─────────────────────────┼──────────┼─────────────┼───────────────┼────────────────┤");

                for t in tournaments {
                    let fee_display = fee_text(
                        t.entry_fee_units.map(|_| "USDC"),
                        t.entry_fee_units.unwrap_or(1),
                    );
                    let prize_display = match t.prize_units {
                        0 => "None".to_string(),
                        units => money::usdc(units),
                    };
                    println!(
                        "│ {:<10} │ {:<23} │ {:<8} │ {:>3}/{:<3}     │ {:<13} │ {:<14} │",
                        t.tournament_id,
                        prefix(&t.name, 23),
                        t.status,
                        t.registered,
                        t.max_players,
                        fee_display,
                        prize_display
                    );
                }
                println!("└────────────┴─────────────────────────┴──────────┴─────────────┴───────────────┴────────────────┘");
            }
            Err(e) => println!("  [ERROR] Error parsing response: {}", e),
        },
        Ok(resp) => println!("  [ERROR] HTTP error: {}", resp.status()),
        Err(e) => println!("  [ERROR] Request failed: {}", e),
    }
    Ok(())
}

fn create_tournament() -> anyhow::Result<()> {
    println!(
        "\n[CREATE] Create a free tournament. Use the admin panel for paid events and prizes.\n"
    );

    let tournament_id = read_u64("Tournament ID (unique number)")?;
    let name = read_string("Tournament name")?;

    println!("\nPlayer count options: 2, 4, 8, 16, 32, 64, 128");
    let max_players = loop {
        let n = read_u16("Max players")?;
        if [2, 4, 8, 16, 32, 64, 128].contains(&n) {
            break n;
        }
        println!("  Invalid choice. Must be 2, 4, 8, 16, 32, 64, or 128.");
    };

    let req = CreateTournamentReq {
        tournament_id,
        name: name.clone(),
        max_players,
    };

    println!("\n[SENDING] Creating tournament...");
    match client()?
        .post(format!("{}/admin/tournament/create", vps_base()?))
        .json(&req)
        .send()
    {
        Ok(resp) if resp.status().is_success() => {
            println!("  [OK] Tournament '{}' created successfully!", name);
            println!("     ID: {}", tournament_id);
            println!("     Players: {}", max_players);
        }
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().unwrap_or_default();
            println!("  [ERROR] Failed: HTTP {} - {}", status, body);
        }
        Err(e) => println!("  [ERROR] Request failed: {}", e),
    }
    Ok(())
}

fn view_tournament() -> anyhow::Result<()> {
    let id = read_u64("Tournament ID")?;

    println!("\n[VIEW] Fetching tournament {}...\n", id);

    match client()?
        .get(format!("{}/api/tournament/{}", vps_base()?, id))
        .send()
    {
        Ok(resp) if resp.status().is_success() => match resp.json::<TournamentDetail>() {
            Ok(t) => {
                let share = |place: usize| t.prize_shares.get(place).copied().unwrap_or(0);

                println!("┌─────────────────────────────────────────────────────────────────┐");
                println!(
                    "│ TOURNAMENT #{} {:<48}│",
                    t.tournament_id,
                    prefix(&t.name, 48)
                );
                println!("├─────────────────────────────────────────────────────────────────┤");
                println!("│ Status:     {:<50}│", t.status);
                println!(
                    "│ Players:    {:>3}/{:<47}│",
                    t.players.len(),
                    t.max_players
                );

                println!(
                    "│ Entry Fee:  {:<52}│",
                    fee_text(t.currency.as_deref(), t.entry_fee)
                );
                println!("│ Prize:      {:<52}│", money::usdc(t.usdc_prize_units));

                println!(
                    "│ Prize Dist: {:>4}/{:>4}/{:>4}/{:>4} % (1st/2nd/3rd/4th){:>13}│",
                    share(0) / 100,
                    share(1) / 100,
                    share(2) / 100,
                    share(3) / 100,
                    ""
                );

                if let Some(ref w) = t.winner {
                    println!("│ Winner:     {:<50}│", prefix(w, 50));
                }
                if let Some(ref s) = t.second_place {
                    println!("│ 2nd Place:  {:<50}│", prefix(s, 50));
                }
                if let Some(ref t3) = t.third_place {
                    println!("│ 3rd Place:  {:<50}│", prefix(t3, 50));
                }
                if let Some(ref t4) = t.fourth_place {
                    println!("│ 4th Place:  {:<50}│", prefix(t4, 50));
                }

                println!("├─────────────────────────────────────────────────────────────────┤");
                println!("│ REGISTERED PLAYERS (sorted by ELO):                             │");
                println!("├─────────────────────────────────────────────────────────────────┤");

                for (i, (player, elo)) in t.players.iter().zip(t.player_elos.iter()).enumerate() {
                    let seed = i + 1;
                    let short_id = if player.len() > 40 {
                        abbreviate(player, 40)
                    } else {
                        player.clone()
                    };
                    println!("│ #{} {:<6} ELO: {:<5} {:<43}│", seed, "", elo, short_id);
                }

                println!("└─────────────────────────────────────────────────────────────────┘");
            }
            Err(e) => println!("  [ERROR] Error parsing: {}", e),
        },
        Ok(resp) if resp.status() == 404 => println!("  [ERROR] Tournament not found."),
        Ok(resp) => println!("  [ERROR] HTTP error: {}", resp.status()),
        Err(e) => println!("  [ERROR] Request failed: {}", e),
    }
    Ok(())
}

fn view_matches() -> anyhow::Result<()> {
    let id = read_u64("Tournament ID")?;

    println!("\n[MATCHES] Fetching matches for tournament {}...\n", id);

    match client()?
        .get(format!("{}/api/tournament/{}/bracket", vps_base()?, id))
        .send()
    {
        Ok(resp) if resp.status().is_success() => match resp.json::<TournamentDetail>() {
            Ok(t) => {
                if t.matches.is_empty() {
                    println!("  No matches yet. Tournament may not have started.");
                    return Ok(());
                }

                println!("┌─────────────────────────────────────────────────────────────────────────────────┐");
                println!("│ MATCHES                                                                          │");
                println!("├──────┬───────┬────────────────────────────────┬────────────────────────────────┤");
                println!("│ Idx  │ Round │ White                          │ Black                          │");
                println!("├──────┼───────┼────────────────────────────────┼────────────────────────────────┤");

                for (i, m_opt) in t.matches.iter().enumerate() {
                    if let Some(ref m) = m_opt {
                        let white = m
                            .player_white
                            .as_ref()
                            .map(|p| format!("{:.20}...", p))
                            .unwrap_or_else(|| "TBD".to_string());
                        let black = m
                            .player_black
                            .as_ref()
                            .map(|p| format!("{:.20}...", p))
                            .unwrap_or_else(|| "TBD".to_string());

                        let status_marker = if m.winner.is_some() {
                            "[DONE]"
                        } else if m.game_id.is_some() {
                            "[ACTIVE]"
                        } else {
                            "[PENDING]"
                        };

                        println!(
                            "│ {:>3}{} │ {:>5} │ {:<30} │ {:<30} │",
                            m.match_index, status_marker, m.round, white, black
                        );

                        if let Some(ref winner) = m.winner {
                            println!("│      │       │ Winner: {:<54} │", prefix(winner, 54));
                        }
                        if let Some(game_id) = m.game_id {
                            println!("│      │       │ Game ID: {:<53} │", game_id);
                        }
                    } else {
                        println!("│ {:>3}  │ TBD   │ {:<30} │ {:<30} │", i, "-", "-");
                    }
                }
                println!("└──────┴───────┴────────────────────────────────┴────────────────────────────────┘");
                println!("\nLegend: [PENDING] = Pending, [ACTIVE] = Active, [DONE] = Complete");
            }
            Err(e) => println!("  [ERROR] Error parsing: {}", e),
        },
        Ok(resp) if resp.status() == 404 => println!("  [ERROR] Tournament not found."),
        Ok(resp) => println!("  [ERROR] HTTP error: {}", resp.status()),
        Err(e) => println!("  [ERROR] Request failed: {}", e),
    }
    Ok(())
}

fn record_result() -> anyhow::Result<()> {
    let tournament_id = read_u64("Tournament ID")?;
    let match_index = read_usize("Match index")?;
    let winner = read_string("Winner pubkey (base58)")?;
    let loser = read_string("Loser pubkey (base58)")?;

    let req = RecordResultReq {
        match_index,
        winner: winner.clone(),
        loser: loser.clone(),
    };

    println!("\n[RECORD] Recording result for match {}...", match_index);

    match client()?
        .post(format!(
            "{}/admin/tournament/{}/record-result",
            vps_base()?,
            tournament_id
        ))
        .json(&req)
        .send()
    {
        Ok(resp) if resp.status().is_success() => {
            println!("  [OK] Result recorded!");
            println!("     Winner: {}", prefix(&winner, 50));
            println!("     Loser:  {}", prefix(&loser, 50));
        }
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().unwrap_or_default();
            println!("  [ERROR] Failed: HTTP {} - {}", status, body);
        }
        Err(e) => println!("  [ERROR] Request failed: {}", e),
    }
    Ok(())
}

fn set_match_game_id() -> anyhow::Result<()> {
    let tournament_id = read_u64("Tournament ID")?;
    let match_index = read_usize("Match index")?;
    let game_id = read_u64("Game ID (Solana on-chain game ID)")?;

    let req = SetMatchGameIdReq {
        match_index,
        game_id,
    };

    println!(
        "\n[LINK] Setting game ID {} for match {}...",
        game_id, match_index
    );

    match client()?
        .post(format!(
            "{}/admin/tournament/{}/set-match-game-id",
            vps_base()?,
            tournament_id
        ))
        .json(&req)
        .send()
    {
        Ok(resp) if resp.status().is_success() => {
            println!(
                "  [OK] Game ID set! Match {} is now linked to game {}.",
                match_index, game_id
            );
        }
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().unwrap_or_default();
            println!("  [ERROR] Failed: HTTP {} - {}", status, body);
        }
        Err(e) => println!("  [ERROR] Request failed: {}", e),
    }
    Ok(())
}

fn calculate_prizes() -> anyhow::Result<()> {
    let id = read_u64("Tournament ID")?;

    println!("\n[PRIZES] Fetching prize info for tournament {}...\n", id);

    match client()?
        .get(format!("{}/api/tournament/{}", vps_base()?, id))
        .send()
    {
        Ok(resp) if resp.status().is_success() => match resp.json::<TournamentDetail>() {
            Ok(t) => {
                let pool = t.usdc_prize_units;
                let share = |place: usize| t.prize_shares.get(place).copied().unwrap_or(0);

                println!("┌─────────────────────────────────────────────────────────────────┐");
                println!("│ PRIZE BREAKDOWN                                                │");
                println!("├─────────────────────────────────────────────────────────────────┤");

                if pool == 0 {
                    println!("│ This is a FREE practice tournament.                             │");
                    println!("│ No monetary prizes - play for fun and bragging rights!        │");
                    println!("├─────────────────────────────────────────────────────────────────┤");
                    println!("│ Places:                                                         │");
                    println!(
                        "│   1st: {}                                                       │",
                        t.winner.as_ref().map(|w| prefix(w, 58)).unwrap_or("TBD")
                    );
                    println!(
                        "│   2nd: {}                                                       │",
                        t.second_place
                            .as_ref()
                            .map(|w| prefix(w, 58))
                            .unwrap_or("TBD")
                    );
                    if t.third_place.is_some() {
                        println!(
                            "│   3rd: {}                                                       │",
                            t.third_place
                                .as_ref()
                                .map(|w| prefix(w, 58))
                                .unwrap_or("TBD")
                        );
                    }
                    if t.fourth_place.is_some() {
                        println!(
                            "│   4th: {}                                                       │",
                            t.fourth_place
                                .as_ref()
                                .map(|w| prefix(w, 58))
                                .unwrap_or("TBD")
                        );
                    }
                    println!("└─────────────────────────────────────────────────────────────────┘");
                    return Ok(());
                }

                println!("│ Total Prize Pool: {:<46}│", money::usdc(pool));
                println!("│ Distribution:     {:>4}.{:>02}% / {:>4}.{:>02}% / {:>4}.{:>02}% / {:>4}.{:>02}%          │",
                        share(0) / 100, share(0) % 100,
                        share(1) / 100, share(1) % 100,
                        share(2) / 100, share(2) % 100,
                        share(3) / 100, share(3) % 100,
                    );
                println!("├─────────────────────────────────────────────────────────────────┤");

                let prizes = [
                    ("1st Place", share(0), t.winner.as_ref()),
                    ("2nd Place", share(1), t.second_place.as_ref()),
                    ("3rd Place", share(2), t.third_place.as_ref()),
                    ("4th Place", share(3), t.fourth_place.as_ref()),
                ];

                for (place, share, winner) in prizes {
                    if share > 0 {
                        let amount = money::usdc((pool as u128 * share as u128 / 10000) as u64);
                        let recipient = winner
                            .map(|w| {
                                if w.len() > 44 {
                                    abbreviate(w, 44)
                                } else {
                                    w.to_string()
                                }
                            })
                            .unwrap_or_else(|| "TBD".to_string());

                        println!("│ {:<10} │ {:>13} │ {:<46}│", place, amount, recipient);
                    }
                }

                println!("└─────────────────────────────────────────────────────────────────┘");
            }
            Err(e) => println!("  [ERROR] Error parsing: {}", e),
        },
        Ok(resp) if resp.status() == 404 => println!("  [ERROR] Tournament not found."),
        Ok(resp) => println!("  [ERROR] HTTP error: {}", resp.status()),
        Err(e) => println!("  [ERROR] Request failed: {}", e),
    }
    Ok(())
}

fn cancel_tournament() -> anyhow::Result<()> {
    let id = read_u64("Tournament ID to cancel")?;

    println!("\n[WARNING] This will cancel the tournament and refund all entry fees!");

    if !confirm("Are you sure you want to cancel?")? {
        println!("  Cancelled.");
        return Ok(());
    }

    println!("\n[CANCEL] Cancelling tournament {}...", id);

    // Note: Cancel requires on-chain transaction with authority signature
    // This is a placeholder - actual implementation needs wallet integration
    println!("  [WARNING] Cancel requires on-chain authority signature.");
    println!("     Use the Solana CLI or game client with authority wallet:");
    println!(
        "     `solana program invoke --program-id <PROGRAM_ID> cancel_tournament <TOURNAMENT_ID>`"
    );
    Ok(())
}

fn main() -> anyhow::Result<()> {
    print_header()?;

    loop {
        print_menu()?;

        match read_line()?.as_str() {
            "1" => list_tournaments()?,
            "2" => create_tournament()?,
            "3" => view_tournament()?,
            "4" => view_matches()?,
            "5" => record_result()?,
            "6" => set_match_game_id()?,
            "7" => cancel_tournament()?,
            "8" => calculate_prizes()?,
            "0" | "q" | "quit" | "exit" => {
                println!("\nGoodbye!\n");
                break;
            }
            _ => println!("\n  Invalid choice. Please try again."),
        }

        println!();
    }
    Ok(())
}
