//! `hmux gc`: bounded cleanup of retired or abandoned local state, previewed
//! unless `--apply` is explicit.

use clap::Args;
use hmux_client::{
    LocalSessionCatalog, LocalStateGcPolicy, LocalStateGcReport, collect_local_state,
};
use hmux_host::local_discovery::{DiscoveryGcMode, DiscoveryGcSelection};

#[derive(Args, Debug)]
pub(crate) struct GcArgs {
    /// Apply the reported cleanup. Without this flag, no session state is removed.
    #[arg(long)]
    pub(crate) apply: bool,

    /// Select every otherwise-eligible session instead of only state required by retention budgets.
    #[arg(long)]
    pub(crate) all_eligible: bool,
}

pub(crate) fn execute(
    args: GcArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mode = if args.apply {
        DiscoveryGcMode::Apply
    } else {
        DiscoveryGcMode::Preview
    };
    let policy = gc_policy(args.all_eligible);
    let report = collect_local_state(catalog.discovery_root(), mode, &policy)?;
    if json {
        cli_println!("{}", serde_json::to_string_pretty(&report)?)?;
    } else {
        for line in gc_human_lines(report, args.apply, true) {
            cli_println!("{line}")?;
        }
    }
    Ok(())
}

/// Retention budgets select state by default; `all_eligible` selects every
/// age-qualified retired session entry.
pub(crate) fn gc_policy(all_eligible: bool) -> LocalStateGcPolicy {
    let mut policy = LocalStateGcPolicy::default();
    if all_eligible {
        policy.discovery.selection = DiscoveryGcSelection::AllEligible;
    }
    policy
}

pub(crate) fn gc_human_lines(
    report: LocalStateGcReport,
    apply: bool,
    offer_apply: bool,
) -> Vec<String> {
    if !report.discovery_root_present {
        return vec!["No Hmux discovery state exists.".into()];
    }
    let mut lines = Vec::new();
    if report.recovery_source_busy {
        lines.push(if apply {
            "Cleanup skipped: a recovery operation currently owns source state.".into()
        } else {
            "Discovery cleanup preview skipped because recovery source-lock state is present; apply will recheck ownership.".into()
        });
    } else if report.recovery_source_locks.present_source_locks > 0 {
        lines.push(format!(
            "Recovery source locks: {} idle, 0 busy; idle lock files do not hide cleanup planning.",
            report.recovery_source_locks.idle_source_locks
        ));
    }
    if let Some(discovery) = report.discovery {
        lines.push(format!(
            "{} eligible retired or abandoned session entries; {} selected; {} protected.",
            discovery.eligible_sessions, discovery.planned_sessions, discovery.protected_sessions
        ));
        if apply {
            lines.push(format!(
                "Removed {} retired or abandoned session entries ({} bytes); {} protected.",
                discovery.removed_sessions, discovery.removed_bytes, discovery.protected_sessions
            ));
        } else {
            lines.push(format!(
                "Would remove {} retired or abandoned session entries; {} protected.",
                discovery.planned_sessions, discovery.protected_sessions
            ));
        }
        if report.discovery_selection == "retention"
            && discovery.eligible_sessions > discovery.planned_sessions
        {
            lines.push(
                "Use --all-eligible to select every age-qualified retired session entry.".into(),
            );
        }
        if discovery.budget_unmet {
            lines.push(
                "Some selected state remains because it could not be proven safe to remove.".into(),
            );
        }
        if discovery.remaining_state_incomplete || !discovery.diagnostics.is_empty() {
            lines.push(
                "Cleanup was incomplete; rerun with --json to inspect bounded diagnostics, quiesce active writers, then retry and require a zero-removal convergence pass.".into(),
            );
        }
    }
    if let Some(journal) = report.recovery_gc {
        if apply {
            lines.push(format!(
                "Removed {} completed recovery records and {} inactive lock/temp files.",
                journal.removed_completed_records,
                journal.removed_source_locks
                    + journal.removed_orphan_operation_locks
                    + journal.removed_temporary_files
            ));
        } else {
            lines.push(format!(
                "Would remove {} completed recovery records and {} inactive lock/temp files.",
                journal.planned_completed_records,
                journal.planned_source_locks
                    + journal.planned_orphan_operation_locks
                    + journal.planned_temporary_files
            ));
        }
    }
    if !apply && offer_apply {
        lines.push(
            "Run the same command again with `--apply`, preserving all global options.".into(),
        );
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    #[test]
    fn parses_gc_as_preview_unless_apply_is_explicit() {
        let preview = Cli::try_parse_from(["hmux", "--json", "gc"]).unwrap();
        assert!(preview.json);
        let Command::Gc(preview) = preview.command else {
            panic!("gc command must parse");
        };
        assert!(!preview.apply);
        assert!(!preview.all_eligible);

        let all_eligible_preview = Cli::try_parse_from(["hmux", "gc", "--all-eligible"]).unwrap();
        let Command::Gc(all_eligible_preview) = all_eligible_preview.command else {
            panic!("gc command must parse");
        };
        assert!(!all_eligible_preview.apply);
        assert!(all_eligible_preview.all_eligible);
        assert_eq!(
            gc_policy(all_eligible_preview.all_eligible)
                .discovery
                .selection,
            DiscoveryGcSelection::AllEligible
        );

        let apply =
            Cli::try_parse_from(["hmux", "gc", "--apply", "--all-eligible", "--json"]).unwrap();
        assert!(apply.json);
        let Command::Gc(apply) = apply.command else {
            panic!("gc command must parse");
        };
        assert!(apply.apply);
        assert!(apply.all_eligible);
        assert_eq!(
            gc_policy(apply.all_eligible).discovery.selection,
            DiscoveryGcSelection::AllEligible
        );
        assert_eq!(
            gc_policy(false).discovery.selection,
            DiscoveryGcSelection::Retention
        );
    }

    #[test]
    fn gc_human_and_json_reports_distinguish_planned_from_removed_journal_state() {
        use hmux_client::recovery_journal::RecoveryJournalGcReport;
        use hmux_host::local_discovery::{DiscoveryGcDiagnostic, DiscoveryGcReport};

        let preview_report = LocalStateGcReport {
            schema_version: 1,
            mode: "preview",
            discovery_selection: "retention",
            discovery_root_present: true,
            recovery_source_busy: false,
            recovery_source_locks: Default::default(),
            discovery: Some(DiscoveryGcReport::default()),
            recovery_before: None,
            recovery_gc: Some(RecoveryJournalGcReport {
                planned_completed_records: 2,
                planned_source_locks: 1,
                planned_orphan_operation_locks: 2,
                planned_temporary_files: 3,
                ..RecoveryJournalGcReport::default()
            }),
        };
        let json = serde_json::to_value(&preview_report).unwrap();
        assert_eq!(json["discoverySelection"].as_str(), Some("retention"));
        assert_eq!(
            json["recoveryGc"]["plannedCompletedRecords"].as_u64(),
            Some(2)
        );
        assert_eq!(
            json["recoveryGc"]["removedCompletedRecords"].as_u64(),
            Some(0)
        );
        let preview_lines = gc_human_lines(preview_report, false, true);
        assert!(preview_lines.iter().any(|line| {
            line == "Would remove 2 completed recovery records and 6 inactive lock/temp files."
        }));

        let apply_lines = gc_human_lines(
            LocalStateGcReport {
                schema_version: 1,
                mode: "apply",
                discovery_selection: "all_eligible",
                discovery_root_present: true,
                recovery_source_busy: false,
                recovery_source_locks: Default::default(),
                discovery: Some(DiscoveryGcReport::default()),
                recovery_before: None,
                recovery_gc: Some(RecoveryJournalGcReport {
                    removed_completed_records: 2,
                    removed_source_locks: 1,
                    removed_orphan_operation_locks: 2,
                    removed_temporary_files: 3,
                    ..RecoveryJournalGcReport::default()
                }),
            },
            true,
            true,
        );
        assert!(apply_lines.iter().any(|line| {
            line == "Removed 2 completed recovery records and 6 inactive lock/temp files."
        }));

        let incomplete_lines = gc_human_lines(
            LocalStateGcReport {
                schema_version: 1,
                mode: "apply",
                discovery_selection: "all_eligible",
                discovery_root_present: true,
                recovery_source_busy: false,
                recovery_source_locks: Default::default(),
                discovery: Some(DiscoveryGcReport {
                    remaining_state_incomplete: true,
                    budget_unmet: true,
                    diagnostics: vec![DiscoveryGcDiagnostic {
                        relative_path: "w_fixture/s_fixture".into(),
                        reason: "candidate changed or became locked before quarantine".into(),
                    }],
                    ..DiscoveryGcReport::default()
                }),
                recovery_before: None,
                recovery_gc: None,
            },
            true,
            true,
        );
        assert!(incomplete_lines.iter().any(|line| {
            line.contains("rerun with --json")
                && line.contains("retry")
                && line.contains("zero-removal convergence pass")
        }));
    }
}
