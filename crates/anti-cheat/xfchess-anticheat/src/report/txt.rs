use crate::types::{AcReport, GameContext, GameResult, SideAnalysis};

pub fn render(report: &AcReport) -> String {
    let mut out = String::new();
    let sep = "═".repeat(70);
    let thin = "─".repeat(70);

    out.push_str(&format!("{sep}\nXFCHESS ANTI-CHEAT REPORT\n{sep}\n"));
    out.push_str(&format!("Game ID   : {}\n", report.game_id));

    let ctx = match &report.context {
        GameContext::Pvp { stake_units } => {
            let cents = stake_units / 10_000;
            format!("PvP (stake: {}.{:02} USDC)", cents / 100, cents % 100)
        }
        GameContext::Tournament {
            tournament_id,
            round,
        } => format!("Tournament #{tournament_id} — Round {round}"),
    };
    out.push_str(&format!("Context   : {ctx}\n"));

    let result_str = match report.result {
        GameResult::WhiteWin => "1-0",
        GameResult::BlackWin => "0-1",
        GameResult::Draw => "½-½",
    };
    out.push_str(&format!("Result    : {result_str}\n"));
    out.push_str(&format!("Engine    : {}\n", report.engine_version));
    out.push_str(&format!("{thin}\n"));

    for (label, side) in [("WHITE", &report.white), ("BLACK", &report.black)] {
        render_side(&mut out, label, side, &thin);
    }

    out.push_str(&format!("{sep}\n"));
    out.push_str("NOTE: This is a server-generated statistical analysis.\n");
    out.push_str("      A human reviewer makes all final determinations.\n");
    out.push_str("      No automated action has been taken.\n");
    out.push_str(&format!("{sep}\n"));
    out
}

fn render_side(out: &mut String, label: &str, side: &SideAnalysis, thin: &str) {
    out.push_str(&format!(
        "{label:5} : {}  ELO: {}\n",
        &side.pubkey[..12.min(side.pubkey.len())],
        side.elo
    ));
    out.push_str(&format!(
        "VERDICT   : {}  (score: {:.2})\n",
        side.verdict.as_str(),
        side.score
    ));
    out.push_str(&format!("{thin}\n"));
    for line in &side.summary {
        out.push_str(&format!("  {line}\n"));
    }
    out.push_str(&format!("{thin}\n"));

    // Per-ply table header
    out.push_str(&format!(
        "{:>4}  {:<6}  {:>8}  {:>7}  {:>5}  {:<3}  {:>8}  {}\n",
        "PLY", "MOVE", "PLAYED_CP", "TOP1_CP", "CPL", "T1?", "TIME(ms)", "NOTES"
    ));

    for (index, eval) in side.ply_evals.iter().enumerate() {
        let t1 = if eval.is_t1 { "YES" } else { "NO " };
        let played_cp = eval.top1_cp - eval.cpl;
        out.push_str(&format!(
            "{:>4}  {:<6}  {:>8}  {:>7}  {:>5}  {}  {:>8}  {}\n",
            eval.ply,
            eval.move_uci,
            played_cp,
            eval.top1_cp,
            eval.cpl,
            t1,
            eval.latency_ms,
            side.ply_notes.get(index).map_or("", String::as_str),
        ));
    }
    out.push_str(&format!("{thin}\n"));
}
