use crate::types::AcReport;

pub fn render(report: &AcReport) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 3,
        "game_id": report.game_id,
        "context": report.context,
        "result": report.result,
        "engine": {
            "name": report.engine_version,
            "nodes": report.analysis_nodes,
        },
        "analysed_at_ms": report.analysed_at_ms,
        "white": side_json(&report.white),
        "black": side_json(&report.black),
    })
}

fn side_json(side: &crate::types::SideAnalysis) -> serde_json::Value {
    serde_json::json!({
        "pubkey": side.pubkey,
        "elo": side.elo,
        "verdict": side.verdict.as_str(),
        "score": side.score,
        "signals": side.signals,
        "ply_evals": side.ply_evals,
    })
}
