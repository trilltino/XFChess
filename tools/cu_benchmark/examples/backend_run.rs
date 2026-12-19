use anyhow::{ensure, Result};
use clap::Parser;
use cu_benchmark::system::{actors::register_casual_actors, report, runner, scenario::Scenario};
use std::{path::PathBuf, time::Duration};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    scenario: PathBuf,
    #[arg(long)]
    export: PathBuf,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let mut scenario: Scenario = serde_json::from_slice(&std::fs::read(&args.scenario)?)?;
    scenario.validate()?;
    ensure!(
        !scenario.sends_transactions && scenario.chain.is_none(),
        "this example supports casual HTTP games only"
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(scenario.timeout_ms))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    register_casual_actors(&client, &mut scenario).await?;
    let observed = runner::execute(&scenario, false).await?;
    let report = report::build(&scenario, observed)?;
    std::fs::write(&args.export, serde_json::to_vec_pretty(&report)?)?;
    for stage in &report.stages {
        println!(
            "{}: {}/{} games, peak {}, p95 {:.1} ms, {:?}",
            stage.observed.name,
            stage.observed.completed_games,
            stage.observed.requested_games,
            stage.observed.peak_concurrency,
            stage.request_p95_ms.unwrap_or_default(),
            stage.capacity
        );
    }
    println!("Report: {}", args.export.display());
    Ok(())
}
