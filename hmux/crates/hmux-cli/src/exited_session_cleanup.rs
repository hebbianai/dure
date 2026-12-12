//! `hmux session cleanup-exited`: generation-fenced archival of exited
//! sessions, read-only unless `--apply` carries each previewed generation.

use crate::CliError;
use crate::session_resolution::EXPECTED_FENCE_JSON_MAX_BYTES;
use clap::Args;
use hmux_client::{
    ExitedSessionRetirementCandidates, ExitedSessionRetirementCursor,
    ExitedSessionRetirementGeneration, ExitedSessionRetirementMode, ExitedSessionRetirementOutcome,
    ExitedSessionRetirementReason, ExitedSessionRetirementReport, ExitedSessionRetirementTarget,
    LocalSessionCatalog, MAX_EXITED_SESSION_RETIREMENT_TARGETS, SessionSelector,
};

#[derive(Args, Debug)]
pub(crate) struct CleanupExitedArgs {
    /// One exact session id. Omit to inspect every exited session.
    pub(crate) session: Option<String>,

    /// Exact workspace for the positional session id; generation JSON can supply it.
    #[arg(long, requires = "session")]
    pub(crate) workspace: Option<String>,

    /// Refuse if the current terminal epoch differs from this observed value.
    #[arg(long, requires = "session")]
    pub(crate) expected_terminal_epoch: Option<String>,

    /// Complete generation object returned by JSON preview. Repeat for a batch apply.
    #[arg(long, value_name = "JSON")]
    pub(crate) expected_generation_json: Vec<String>,

    /// Versioned cursor returned by a truncated JSON preview.
    #[arg(
        long,
        value_name = "JSON",
        conflicts_with_all = ["session", "expected_generation_json"]
    )]
    pub(crate) after_cursor_json: Option<String>,

    /// Archive eligible active pointers. Without this flag the command is read-only.
    #[arg(long)]
    pub(crate) apply: bool,
}

pub(crate) fn execute(
    args: CleanupExitedArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let candidates = cleanup_exited_targets(catalog, &args)?;
    let mut report = catalog.retire_exited_sessions(
        candidates.targets,
        if args.apply {
            ExitedSessionRetirementMode::Apply
        } else {
            ExitedSessionRetirementMode::Preview
        },
    )?;
    report.has_more = candidates.has_more;
    report.next_cursor = candidates.next_cursor;
    if json {
        cli_println!("{}", serde_json::to_string_pretty(&report)?)?;
    } else {
        for line in cleanup_exited_human_lines(&report) {
            cli_println!("{line}")?;
        }
    }
    Ok(())
}

fn cleanup_exited_targets(
    catalog: &LocalSessionCatalog,
    args: &CleanupExitedArgs,
) -> Result<ExitedSessionRetirementCandidates, Box<dyn std::error::Error>> {
    if args.expected_generation_json.len() > MAX_EXITED_SESSION_RETIREMENT_TARGETS {
        return Err(CliError(format!(
            "cleanup apply has {} generations; maximum is {}",
            args.expected_generation_json.len(),
            MAX_EXITED_SESSION_RETIREMENT_TARGETS
        ))
        .into());
    }
    if !args.expected_generation_json.is_empty() {
        if !args.apply {
            return Err(CliError(
                "--expected-generation-json is apply authority and requires --apply".into(),
            )
            .into());
        }
        if args.session.is_some() && args.expected_generation_json.len() != 1 {
            return Err(CliError(
                "a positional session id accepts exactly one expected generation".into(),
            )
            .into());
        }
        let mut targets = Vec::with_capacity(args.expected_generation_json.len());
        for encoded in &args.expected_generation_json {
            let generation = parse_cleanup_generation(encoded)?;
            let identifier = args
                .session
                .clone()
                .unwrap_or_else(|| generation.fence.session_id.clone());
            if identifier != generation.fence.session_id {
                return Err(CliError(
                    "the positional session id must match --expected-generation-json".into(),
                )
                .into());
            }
            let workspace = args
                .workspace
                .clone()
                .unwrap_or_else(|| generation.fence.workspace_id.clone());
            targets.push(
                ExitedSessionRetirementTarget::new(
                    workspace,
                    identifier,
                    args.expected_terminal_epoch.clone(),
                )
                .with_generation(generation),
            );
        }
        return Ok(ExitedSessionRetirementCandidates {
            targets,
            has_more: false,
            next_cursor: None,
        });
    }
    if args.apply {
        return Err(CliError(
            "--apply requires at least one --expected-generation-json from preview".into(),
        )
        .into());
    }
    if let Some(identifier) = &args.session {
        let workspace = args.workspace.as_ref().ok_or_else(|| {
            CliError(
                "an exact cleanup target requires --workspace; use JSON preview to obtain it"
                    .into(),
            )
        })?;
        let session = catalog.open(&SessionSelector::new(
            identifier.clone(),
            Some(workspace.clone()),
        ))?;
        let descriptor = session.descriptor();
        let generation = ExitedSessionRetirementGeneration::from_descriptor(descriptor)?;
        return Ok(ExitedSessionRetirementCandidates {
            targets: vec![
                ExitedSessionRetirementTarget::new(
                    descriptor.workspace_id.clone(),
                    descriptor.session_id.clone(),
                    args.expected_terminal_epoch
                        .clone()
                        .or_else(|| Some(descriptor.terminal_epoch.clone())),
                )
                .with_generation(generation),
            ],
            has_more: false,
            next_cursor: None,
        });
    }

    let cursor = args
        .after_cursor_json
        .as_deref()
        .map(parse_cleanup_cursor)
        .transpose()?;
    catalog
        .exited_retirement_candidates_after(cursor.as_ref())
        .map_err(Into::into)
}

fn cleanup_exited_human_lines(report: &ExitedSessionRetirementReport) -> Vec<String> {
    let mut lines = vec![match report.mode {
        ExitedSessionRetirementMode::Preview => format!(
            "{} exited session(s) evaluated; {} eligible; {} protected.",
            report.evaluated, report.retirable, report.skipped
        ),
        ExitedSessionRetirementMode::Apply => format!(
            "{} exited session(s) evaluated; {} archived; {} already archived; {} protected.",
            report.evaluated, report.retired, report.already_retired, report.skipped
        ),
    }];
    for result in &report.results {
        let outcome = match result.outcome {
            ExitedSessionRetirementOutcome::Retirable => "retirable",
            ExitedSessionRetirementOutcome::Retired => "retired",
            ExitedSessionRetirementOutcome::AlreadyRetired => "already_retired",
            ExitedSessionRetirementOutcome::Skipped => "skipped",
        };
        let reason = result
            .reason
            .map(cleanup_exited_reason_name)
            .map(|reason| format!(" ({reason})"))
            .unwrap_or_default();
        let message = result
            .message
            .as_ref()
            .map(|message| format!(": {message}"))
            .unwrap_or_default();
        lines.push(format!(
            "{}/{}: {outcome}{reason}{message}",
            result.workspace_id, result.session_id
        ));
    }
    if report.mode == ExitedSessionRetirementMode::Preview {
        lines.push(
            "Preview only; apply requires each JSON result.generation via \
             `--expected-generation-json`."
                .into(),
        );
    }
    if report.has_more {
        lines.push("More exited sessions remain; continue with the JSON nextCursor.".into());
        if let Some(cursor) = &report.next_cursor {
            if let Ok(encoded) = serde_json::to_string(cursor) {
                lines.push(format!("nextCursor={encoded}"));
            }
        }
    }
    lines
}

fn cleanup_exited_reason_name(reason: ExitedSessionRetirementReason) -> &'static str {
    match reason {
        ExitedSessionRetirementReason::NotFound => "not_found",
        ExitedSessionRetirementReason::NotExited => "not_exited",
        ExitedSessionRetirementReason::NotStale => "not_stale",
        ExitedSessionRetirementReason::RecoveryPending => "recovery_pending",
        ExitedSessionRetirementReason::EpochChanged => "epoch_changed",
        ExitedSessionRetirementReason::GenerationChanged => "generation_changed",
        ExitedSessionRetirementReason::GenerationRequired => "generation_required",
        ExitedSessionRetirementReason::LifetimeBusy => "lifetime_busy",
        ExitedSessionRetirementReason::JournalUnavailable => "journal_unavailable",
        ExitedSessionRetirementReason::ArchiveCapacity => "archive_capacity",
        ExitedSessionRetirementReason::InvalidTarget => "invalid_target",
        ExitedSessionRetirementReason::Error => "error",
    }
}

fn parse_cleanup_generation(raw: &str) -> Result<ExitedSessionRetirementGeneration, CliError> {
    if raw.len() > EXPECTED_FENCE_JSON_MAX_BYTES {
        return Err(CliError(
            "hmux_expected_generation_invalid: cleanup generation exceeds 4096 bytes".into(),
        ));
    }
    serde_json::from_str(raw).map_err(|error| {
        CliError(format!(
            "hmux_expected_generation_invalid: cleanup generation is not valid JSON ({error})"
        ))
    })
}

fn parse_cleanup_cursor(raw: &str) -> Result<ExitedSessionRetirementCursor, CliError> {
    if raw.len() > EXPECTED_FENCE_JSON_MAX_BYTES {
        return Err(CliError(
            "hmux_exited_retirement_cursor_invalid: cursor exceeds 4096 bytes".into(),
        ));
    }
    serde_json::from_str(raw).map_err(|error| {
        CliError(format!(
            "hmux_exited_retirement_cursor_invalid: cursor is not valid JSON ({error})"
        ))
    })
}

#[cfg(test)]
mod tests {
    use crate::{Cli, Command, SessionCommand};
    use clap::Parser;

    #[test]
    fn cleanup_exited_is_preview_by_default_and_exact_apply_is_explicit() {
        let preview = Cli::try_parse_from(["hmux", "session", "cleanup-exited", "--json"]).unwrap();
        assert!(preview.json);
        let Command::Session {
            command: SessionCommand::CleanupExited(preview),
        } = preview.command
        else {
            panic!("cleanup-exited command must parse");
        };
        assert!(!preview.apply);
        assert!(preview.session.is_none());

        let apply = Cli::try_parse_from([
            "hmux",
            "session",
            "cleanup-exited",
            "session-1",
            "--workspace",
            "workspace-1",
            "--expected-terminal-epoch",
            "terminal-1",
            "--expected-generation-json",
            r#"{"fence":{"workspaceId":"workspace-1","sessionId":"session-1","runnerPrincipal":"runner","runnerInstance":"runner-1","channelEpoch":"1","hostInstanceId":"host-1","terminalEpoch":"terminal-1"},"hostProcess":{"processId":1,"startMarker":"start-1"}}"#,
            "--apply",
        ])
        .unwrap();
        let Command::Session {
            command: SessionCommand::CleanupExited(apply),
        } = apply.command
        else {
            panic!("cleanup-exited command must parse");
        };
        assert!(apply.apply);
        assert_eq!(apply.session.as_deref(), Some("session-1"));
        assert_eq!(apply.workspace.as_deref(), Some("workspace-1"));
        assert_eq!(apply.expected_terminal_epoch.as_deref(), Some("terminal-1"));
        assert_eq!(apply.expected_generation_json.len(), 1);

        assert!(
            Cli::try_parse_from([
                "hmux",
                "session",
                "cleanup-exited",
                "--workspace",
                "workspace-1",
            ])
            .is_err()
        );
    }
}
