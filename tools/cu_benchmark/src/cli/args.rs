use clap::{Parser, ValueEnum};
use solana_sdk::pubkey::Pubkey;

#[derive(Parser, Debug, Clone)]
#[command(name = "cu_benchmark")]
#[command(about = "Estimate game costs or measure XFChess devnet transactions")]
#[command(version)]
pub(super) struct Cli {
    #[arg(long, conflicts_with_all = ["estimate", "live", "init"])]
    pub(super) scenario: Option<std::path::PathBuf>,

    #[arg(long, requires = "scenario", conflicts_with = "observations")]
    pub(super) execute: bool,

    #[arg(long, requires = "execute")]
    pub(super) allow_transactions: bool,

    #[arg(long, requires = "scenario")]
    pub(super) observations: Option<std::path::PathBuf>,

    #[arg(long, conflicts_with_all = ["live", "init"])]
    pub(super) estimate: Option<std::path::PathBuf>,

    #[arg(long, requires = "estimate")]
    pub(super) quote_rent: bool,

    #[arg(long, requires = "estimate", value_parser = clap::value_parser!(u16).range(1..=10_000))]
    pub(super) priority_percentile: Option<u16>,

    #[arg(long, requires = "priority_percentile")]
    pub(super) writable_account: Vec<Pubkey>,

    #[arg(long, conflicts_with = "init")]
    pub(super) live: bool,

    #[arg(short, long, value_enum, default_value = "1v1")]
    pub(super) mode: TestMode,

    /// Synthetic results exercise accounting; full-games plays every paired match.
    #[arg(long, value_enum, default_value = "synthetic", requires = "live")]
    pub(super) tournament_workload: TournamentWorkloadMode,

    #[arg(short, long, default_value = "16")]
    pub(super) size: u16,

    #[arg(long)]
    pub(super) all: bool,

    #[arg(long)]
    pub(super) skip_funding: bool,

    #[arg(long)]
    pub(super) skip_reclaim: bool,

    #[arg(long)]
    pub(super) export: Option<String>,

    #[arg(long)]
    pub(super) init: bool,
}

#[derive(ValueEnum, Clone, Debug)]
pub(super) enum TestMode {
    #[value(name = "1v1")]
    OneVOne,
    GlobalSession,
    Swiss,
    SingleElim,
    All,
    CrankDrill,
    RecoveryDrill,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TournamentWorkloadMode {
    Synthetic,
    FullGames,
}

impl From<TournamentWorkloadMode> for cu_benchmark::chain::flows::TournamentWorkload {
    fn from(mode: TournamentWorkloadMode) -> Self {
        match mode {
            TournamentWorkloadMode::Synthetic => Self::SyntheticResults,
            TournamentWorkloadMode::FullGames => Self::FullGames,
        }
    }
}

impl Cli {
    pub(super) fn validate_workload(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.tournament_workload != TournamentWorkloadMode::FullGames
                || matches!(
                    self.mode,
                    TestMode::Swiss | TestMode::SingleElim | TestMode::All
                ),
            "--tournament-workload full-games requires --mode swiss, single-elim, or all"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tournament_gameplay_requires_an_explicit_live_tournament() -> anyhow::Result<()> {
        assert!(
            Cli::try_parse_from(["cu_benchmark", "--tournament-workload", "full-games"]).is_err()
        );
        let invalid = Cli::try_parse_from([
            "cu_benchmark",
            "--live",
            "--mode",
            "1v1",
            "--tournament-workload",
            "full-games",
        ])?;
        assert!(invalid.validate_workload().is_err());
        for mode in ["swiss", "single-elim", "all"] {
            let cli = Cli::try_parse_from([
                "cu_benchmark",
                "--live",
                "--mode",
                mode,
                "--tournament-workload",
                "full-games",
            ])?;
            cli.validate_workload()?;
            assert_eq!(cli.tournament_workload, TournamentWorkloadMode::FullGames);
        }
        let offline = Cli::try_parse_from(["cu_benchmark", "--estimate", "games.json"])?;
        offline.validate_workload()?;
        assert_eq!(
            offline.tournament_workload,
            TournamentWorkloadMode::Synthetic
        );
        Ok(())
    }
}
