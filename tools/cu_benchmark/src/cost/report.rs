use crate::cost::measurements::{ExecutionLayer, Measurement, MeasurementLog};
use serde::Serialize;
use std::collections::BTreeMap;

/// The workload actually executed, supplied by its caller rather than inferred
/// from the human-readable scenario name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadScope {
    GameLifecycle,
    SyntheticTournamentResults,
    TournamentGameLifecycles,
}

impl WorkloadScope {
    fn description(self) -> &'static str {
        match self {
            Self::GameLifecycle => "scripted game lifecycle",
            Self::SyntheticTournamentResults => {
                "tournament lifecycle with synthetic results; match gameplay is excluded"
            }
            Self::TournamentGameLifecycles => {
                "tournament lifecycle with scripted games for every played pairing"
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ReportScope {
    pub workload: WorkloadScope,
    pub fee_basis: &'static str,
    pub excluded_operations: [&'static str; 3],
}

/// Coverage is counted separately because landed transactions can expose fees
/// without compute units or complete payer balances.
#[derive(Debug, Default, Serialize)]
pub struct MetadataCoverage {
    pub recorded_transactions: usize,
    pub fee_transactions: usize,
    pub compute_unit_transactions: usize,
    pub payer_cashflow_transactions: usize,
}

#[derive(Debug, Serialize)]
pub struct CostReport {
    pub kind: &'static str,
    pub scenario: String,
    pub scope: ReportScope,
    pub metadata_coverage: MetadataCoverage,
    pub submitted_transactions: usize,
    pub skipped_operations: usize,
    pub measured_transactions: usize,
    pub failed_transactions: usize,
    pub measured_cu: u64,
    pub solana_transaction_fees_lamports: u64,
    pub er_transaction_fees_lamports: u64,
    pub per_payer_net_outflow_lamports: BTreeMap<String, i128>,
    pub warnings: Vec<String>,
    pub transactions: Vec<Measurement>,
}

pub fn generate_cost_report(
    logger: &MeasurementLog,
    scenario: &str,
    workload: WorkloadScope,
) -> CostReport {
    let mut report = CostReport {
        kind: "live_measurement",
        scenario: scenario.into(),
        scope: ReportScope {
            workload,
            fee_basis: "recorded_transactions_only",
            excluded_operations: [
                "wallet_funding",
                "wallet_reclamation",
                "unrecorded_setup_and_failures",
            ],
        },
        metadata_coverage: MetadataCoverage::default(),
        submitted_transactions: 0,
        skipped_operations: 0,
        measured_transactions: 0,
        failed_transactions: 0,
        measured_cu: 0,
        solana_transaction_fees_lamports: 0,
        er_transaction_fees_lamports: 0,
        per_payer_net_outflow_lamports: BTreeMap::new(),
        warnings: vec![
            "Fees cover recorded transactions only; wallet funding, reclamation and unrecorded setup are excluded.".into(),
            "Delegation deposit charges, rent and wagers are not transaction fees; use an explicit workload to estimate them.".into(),
            "Payer cashflow includes transfers and storage and must not be interpreted as a game fee.".into(),
        ],
        transactions: logger.entries().to_vec(),
    };
    for entry in logger.entries() {
        if entry.signature.is_none() {
            report.skipped_operations += 1;
            continue;
        }
        report.submitted_transactions += 1;
        report.metadata_coverage.recorded_transactions += 1;
        if let Some(cu) = entry.cu_consumed {
            report.measured_cu += cu;
            report.metadata_coverage.compute_unit_transactions += 1;
        }
        if let Some(fee) = entry.fee_lamports {
            report.measured_transactions += 1;
            report.metadata_coverage.fee_transactions += 1;
            report.failed_transactions += usize::from(!entry.success);
            match entry.layer {
                ExecutionLayer::Solana => report.solana_transaction_fees_lamports += fee,
                ExecutionLayer::Er => report.er_transaction_fees_lamports += fee,
            }
        }
        if let (Some(payer), Some(pre), Some(post)) = (
            &entry.fee_payer,
            entry.pre_balance_lamports,
            entry.post_balance_lamports,
        ) {
            report.metadata_coverage.payer_cashflow_transactions += 1;
            *report
                .per_payer_net_outflow_lamports
                .entry(payer.clone())
                .or_default() += i128::from(pre) - i128::from(post);
        }
    }
    if report.measured_transactions < report.submitted_transactions {
        report
            .warnings
            .push("Transaction metadata coverage is incomplete; fee totals are partial.".into());
    }
    if report.metadata_coverage.compute_unit_transactions < report.submitted_transactions {
        report
            .warnings
            .push("Compute-unit metadata coverage is incomplete; CU totals are partial.".into());
    }
    if report.metadata_coverage.payer_cashflow_transactions < report.submitted_transactions {
        report.warnings.push(
            "Payer balance metadata coverage is incomplete; cashflow totals are partial.".into(),
        );
    }
    if workload == WorkloadScope::SyntheticTournamentResults {
        report.warnings.push(
            "Synthetic tournament results exclude per-pairing game execution; totals are not a full tournament gameplay cost.".into(),
        );
    }
    report
}

pub fn print_cost_report(report: &CostReport) {
    println!("\nWorkload scope: {}", report.scope.workload.description());
    println!(
        "{}: {}/{} transactions measured, {} skipped operations",
        report.scenario,
        report.measured_transactions,
        report.submitted_transactions,
        report.skipped_operations
    );
    println!(
        "Metadata coverage (recorded transactions): fees {}/{}, CU {}/{}, payer balances {}/{}",
        report.metadata_coverage.fee_transactions,
        report.metadata_coverage.recorded_transactions,
        report.metadata_coverage.compute_unit_transactions,
        report.metadata_coverage.recorded_transactions,
        report.metadata_coverage.payer_cashflow_transactions,
        report.metadata_coverage.recorded_transactions,
    );
    println!(
        "Measured Solana fees: {} lamports; ER transaction fees: {} lamports",
        report.solana_transaction_fees_lamports, report.er_transaction_fees_lamports
    );
    for warning in &report.warnings {
        println!("  {warning}");
    }
}

pub fn export_json(report: &CostReport) -> serde_json::Result<String> {
    serde_json::to_string_pretty(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn unknown_metadata_is_partial_and_skips_are_not_paid_transactions() {
        let mut logger = MeasurementLog::new();
        logger.log(ExecutionLayer::Solana, "setup", "profile", true, None);
        logger.log(
            ExecutionLayer::Er,
            "moves",
            "move",
            true,
            Some("signature".into()),
        );
        let report = generate_cost_report(&logger, "test", WorkloadScope::GameLifecycle);
        assert_eq!(report.submitted_transactions, 1);
        assert_eq!(report.skipped_operations, 1);
        assert_eq!(report.measured_cu, 0);
        assert_eq!(report.measured_transactions, 0);
        assert!(report.warnings.iter().any(|s| s.contains("partial")));
    }

    #[test]
    fn includes_failed_fees_and_keeps_cashflow_separate() -> anyhow::Result<()> {
        let entries: Vec<Measurement> = serde_json::from_value(serde_json::json!([
            {"group":"setup", "instruction":"failed", "layer":"solana",
             "cu_consumed":123, "cu_limit":200000, "cu_price_micro_lamports":10000,
             "fee_lamports":12000, "success":false, "signature":"base",
             "fee_payer":"alice", "pre_balance_lamports":1000000, "post_balance_lamports":988000},
            {"group":"moves", "instruction":"record", "layer":"er",
             "cu_consumed":40000, "cu_limit":80000, "cu_price_micro_lamports":0,
             "fee_lamports":0, "success":true, "signature":"er",
             "fee_payer":"alice", "pre_balance_lamports":988000, "post_balance_lamports":1008000}
        ]))
        .context(concat!(file!(), ":", line!()))?;
        let log = MeasurementLog::from(entries);
        let report = generate_cost_report(&log, "test", WorkloadScope::GameLifecycle);
        assert_eq!(report.measured_transactions, 2);
        assert_eq!(report.failed_transactions, 1);
        assert_eq!(report.solana_transaction_fees_lamports, 12000);
        assert_eq!(report.er_transaction_fees_lamports, 0);
        assert_eq!(report.per_payer_net_outflow_lamports["alice"], -8000);
        assert_eq!(report.measured_cu, 40123);
        assert_eq!(report.metadata_coverage.recorded_transactions, 2);
        assert_eq!(report.metadata_coverage.fee_transactions, 2);
        assert_eq!(report.metadata_coverage.compute_unit_transactions, 2);
        assert_eq!(report.metadata_coverage.payer_cashflow_transactions, 2);
        Ok(())
    }

    #[test]
    fn complete_fee_coverage_does_not_imply_complete_cu_or_cashflow() -> anyhow::Result<()> {
        let entries: Vec<Measurement> = serde_json::from_value(serde_json::json!([
            {"group":"setup", "instruction":"fund", "layer":"solana",
             "fee_lamports":5000, "success":true, "signature":"fee-only"},
            {"group":"moves", "instruction":"move", "layer":"er",
             "cu_consumed":40000, "fee_lamports":0, "success":true, "signature":"with-cu",
             "fee_payer":"alice", "pre_balance_lamports":1000000, "post_balance_lamports":1000000},
            {"group":"setup", "instruction":"existing-profile", "layer":"solana",
             "success":true, "signature":null}
        ]))?;
        let report = generate_cost_report(
            &MeasurementLog::from(entries),
            "test",
            WorkloadScope::GameLifecycle,
        );
        assert_eq!(report.skipped_operations, 1);
        assert_eq!(report.metadata_coverage.recorded_transactions, 2);
        assert_eq!(report.metadata_coverage.fee_transactions, 2);
        assert_eq!(report.metadata_coverage.compute_unit_transactions, 1);
        assert_eq!(report.metadata_coverage.payer_cashflow_transactions, 1);
        assert_eq!(report.measured_cu, 40000);
        assert_eq!(report.solana_transaction_fees_lamports, 5000);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("CU totals are partial")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("cashflow totals are partial")));
        assert!(!report
            .warnings
            .iter()
            .any(|warning| warning.contains("fee totals are partial")));
        Ok(())
    }

    #[test]
    fn exported_scope_uses_explicit_workload_not_scenario_name() -> anyhow::Result<()> {
        let log = MeasurementLog::new();
        for (workload, expected) in [
            (WorkloadScope::GameLifecycle, "game_lifecycle"),
            (
                WorkloadScope::SyntheticTournamentResults,
                "synthetic_tournament_results",
            ),
            (
                WorkloadScope::TournamentGameLifecycles,
                "tournament_game_lifecycles",
            ),
        ] {
            let report = generate_cost_report(&log, "arbitrary_custom_name", workload);
            let json: serde_json::Value = serde_json::from_str(&export_json(&report)?)?;
            assert_eq!(json["kind"], "live_measurement");
            assert_eq!(json["scope"]["workload"], expected);
            assert_eq!(json["scope"]["fee_basis"], "recorded_transactions_only");
            assert_eq!(json["metadata_coverage"]["recorded_transactions"], 0);
            assert_eq!(
                report
                    .warnings
                    .iter()
                    .any(|warning| warning.contains("Synthetic tournament results")),
                workload == WorkloadScope::SyntheticTournamentResults,
            );
        }
        Ok(())
    }
}
