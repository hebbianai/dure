//! `hmux session retirement`: one standalone session's retirement policy, and
//! the sweep that applies it to one or every Ready standalone session.

use crate::session_resolution::{require_standalone, resolve_standalone};
use crate::{CATALOG_CENSUS_BUDGET, CliError};
use clap::{Args, Subcommand};
use hmux_client::{
    CatalogCensusWorker, LocalSession, LocalSessionCatalog, SESSION_RETIREMENT_CAPABILITY,
    SessionClass, SessionDescriptor, SessionLifecycle, SessionRetirementPolicy,
    SessionRetirementReceipt, SessionRetirementReceiptReason, SessionRetirementReceiptState,
    SessionSelector, list_local_sessions_isolated,
};

#[derive(Debug, Subcommand)]
pub(crate) enum SessionRetirementCommand {
    /// Show the durable policy projected by the current Host manifest.
    Show(RetirementTargetArgs),

    /// Opt into retirement after the last explicit graceful departure.
    Set {
        #[command(flatten)]
        target: RetirementTargetArgs,

        /// Grace period after the last explicit graceful departure.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1_000..=300_000))]
        grace_period_ms: u64,
    },

    /// Return to the compatibility default: retain until an explicit stop.
    Clear(RetirementTargetArgs),

    /// Preview eligibility, or apply it only with an explicit flag.
    Sweep(RetirementSweepArgs),
}

#[derive(Args, Debug)]
pub(crate) struct RetirementTargetArgs {
    /// Standalone session name, exact id, or unique printed id prefix.
    pub(crate) session: String,

    /// Disambiguate an exact session id by workspace id.
    #[arg(long)]
    pub(crate) workspace: Option<String>,
}

#[derive(Args, Debug)]
pub(crate) struct RetirementSweepArgs {
    /// One standalone session name, exact id, or unique printed id prefix.
    /// Omit to evaluate every Ready standalone session in this discovery root.
    pub(crate) session: Option<String>,

    /// Disambiguate an exact session id by workspace id.
    #[arg(long, requires = "session")]
    pub(crate) workspace: Option<String>,

    /// Apply eligible retirements. Without this flag every evaluation is read-only.
    #[arg(long)]
    pub(crate) apply: bool,
}

pub(crate) fn execute(
    command: SessionRetirementCommand,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        SessionRetirementCommand::Show(target) => {
            let session = resolve_retirement_target(catalog, &target)?;
            print_retirement_policy(json, session.descriptor())?;
        }
        SessionRetirementCommand::Set {
            target,
            grace_period_ms,
        } => {
            let session = resolve_retirement_target(catalog, &target)?;
            let receipt = session.configure_retirement_policy(Some(
                SessionRetirementPolicy::AfterGracefulLastClientDepartureV1 { grace_period_ms },
            ))?;
            print_retirement_receipt(json, "policy_set", session.descriptor(), &receipt)?;
        }
        SessionRetirementCommand::Clear(target) => {
            let session = resolve_retirement_target(catalog, &target)?;
            let receipt = session.configure_retirement_policy(None)?;
            print_retirement_receipt(json, "policy_cleared", session.descriptor(), &receipt)?;
        }
        SessionRetirementCommand::Sweep(args) => {
            if let Some(session) = args.session {
                let target = RetirementTargetArgs {
                    session,
                    workspace: args.workspace,
                };
                let session = resolve_retirement_target(catalog, &target)?;
                let receipt = if args.apply {
                    session.apply_retirement_sweep()
                } else {
                    session.preview_retirement_sweep()
                }?;
                print_retirement_receipt(
                    json,
                    if args.apply {
                        "sweep_applied"
                    } else {
                        "sweep_preview"
                    },
                    session.descriptor(),
                    &receipt,
                )?;
            } else {
                let summary = sweep_all_ready_standalone_sessions(catalog, args.apply)?;
                let has_failures = summary.has_failures();
                print_retirement_sweep_summary(json, &summary)?;
                if has_failures {
                    return Err(Box::new(CliError(format!(
                        "session retirement sweep completed with {} refusal(s) and {} error(s)",
                        summary.refused, summary.errors
                    ))));
                }
            }
        }
    }
    Ok(())
}

fn resolve_retirement_target(
    catalog: &LocalSessionCatalog,
    target: &RetirementTargetArgs,
) -> Result<LocalSession, Box<dyn std::error::Error>> {
    match target.workspace.as_ref() {
        Some(workspace) => require_standalone(catalog.open(&SessionSelector::new(
            target.session.clone(),
            Some(workspace.clone()),
        ))?),
        None => resolve_standalone(catalog, &target.session),
    }
}

#[derive(Debug)]
struct RetirementSweepSelection {
    candidates: Vec<SessionDescriptor>,
    skipped_managed: usize,
    skipped_exited: usize,
}

fn select_retirement_sweep_candidates(
    sessions: Vec<SessionDescriptor>,
) -> RetirementSweepSelection {
    let mut selection = RetirementSweepSelection {
        candidates: Vec::new(),
        skipped_managed: 0,
        skipped_exited: 0,
    };
    for session in sessions {
        if session.lifecycle == SessionLifecycle::Exited {
            selection.skipped_exited += 1;
        } else if session.session_class == SessionClass::Managed {
            selection.skipped_managed += 1;
        } else {
            selection.candidates.push(session);
        }
    }
    selection.candidates.sort_by(|left, right| {
        (&left.workspace_id, &left.session_id).cmp(&(&right.workspace_id, &right.session_id))
    });
    selection
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RetirementSweepResult {
    session_id: String,
    workspace_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_name: Option<String>,
    #[serde(flatten)]
    outcome: RetirementSweepOutcome,
}

#[derive(Debug, serde::Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum RetirementSweepOutcome {
    Receipt {
        request_id: String,
        state: SessionRetirementReceiptState,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<SessionRetirementReceiptReason>,
        #[serde(skip_serializing_if = "Option::is_none")]
        policy: Option<SessionRetirementPolicy>,
    },
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RetirementSweepSummary {
    schema_version: u16,
    mode: &'static str,
    evaluated: usize,
    accepted: usize,
    retirement_armed: usize,
    eligible: usize,
    preserved: usize,
    refused: usize,
    errors: usize,
    skipped_managed: usize,
    skipped_exited: usize,
    results: Vec<RetirementSweepResult>,
}

impl RetirementSweepSummary {
    fn new(apply: bool, skipped_managed: usize, skipped_exited: usize) -> Self {
        Self {
            schema_version: 1,
            mode: if apply { "apply" } else { "preview" },
            evaluated: 0,
            accepted: 0,
            retirement_armed: 0,
            eligible: 0,
            preserved: 0,
            refused: 0,
            errors: 0,
            skipped_managed,
            skipped_exited,
            results: Vec::new(),
        }
    }

    fn push_receipt(&mut self, descriptor: &SessionDescriptor, receipt: SessionRetirementReceipt) {
        self.evaluated += 1;
        match receipt.state {
            SessionRetirementReceiptState::PolicyUpdated => self.accepted += 1,
            SessionRetirementReceiptState::RetirementArmed => {
                self.accepted += 1;
                self.retirement_armed += 1;
            }
            SessionRetirementReceiptState::Eligible => {
                self.accepted += 1;
                self.eligible += 1;
            }
            SessionRetirementReceiptState::SessionPreserved => {
                self.accepted += 1;
                self.preserved += 1;
            }
            SessionRetirementReceiptState::Refused => self.refused += 1,
        }
        self.results.push(RetirementSweepResult {
            session_id: descriptor.session_id.clone(),
            workspace_id: descriptor.workspace_id.clone(),
            session_name: descriptor.session_name.clone(),
            outcome: RetirementSweepOutcome::Receipt {
                request_id: receipt.request_id,
                state: receipt.state,
                reason: receipt.reason,
                policy: receipt.policy,
            },
        });
    }

    fn push_error(
        &mut self,
        descriptor: &SessionDescriptor,
        code: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.evaluated += 1;
        self.errors += 1;
        self.results.push(RetirementSweepResult {
            session_id: descriptor.session_id.clone(),
            workspace_id: descriptor.workspace_id.clone(),
            session_name: descriptor.session_name.clone(),
            outcome: RetirementSweepOutcome::Error {
                code: code.into(),
                message: message.into(),
            },
        });
    }

    fn has_failures(&self) -> bool {
        self.refused != 0 || self.errors != 0
    }
}

fn sweep_all_ready_standalone_sessions(
    catalog: &LocalSessionCatalog,
    apply: bool,
) -> Result<RetirementSweepSummary, Box<dyn std::error::Error>> {
    let worker = CatalogCensusWorker::new(crate::current_hmux_executable()?);
    let sessions = list_local_sessions_isolated(catalog, &worker, CATALOG_CENSUS_BUDGET)?;
    let selection = select_retirement_sweep_candidates(sessions);
    let mut summary =
        RetirementSweepSummary::new(apply, selection.skipped_managed, selection.skipped_exited);

    for observed in selection.candidates {
        let selector = SessionSelector::new(
            observed.session_id.clone(),
            Some(observed.workspace_id.clone()),
        );
        let session = match catalog.open(&selector) {
            Ok(session) => session,
            Err(error) => {
                summary.push_error(&observed, error.code(), error.to_string());
                continue;
            }
        };
        let current = session.descriptor();
        if current.lifecycle == SessionLifecycle::Exited {
            summary.skipped_exited += 1;
            continue;
        }
        if current.session_class == SessionClass::Managed {
            summary.skipped_managed += 1;
            continue;
        }
        if !current.same_generation(&observed) {
            summary.push_error(
                &observed,
                "hmux_identity_mismatch",
                "session generation changed after catalog enumeration; replacement was not swept",
            );
            continue;
        }

        let receipt = if apply {
            session.apply_retirement_sweep()
        } else {
            session.preview_retirement_sweep()
        };
        match receipt {
            Ok(receipt) => summary.push_receipt(&observed, receipt),
            Err(error) => summary.push_error(&observed, error.code(), error.to_string()),
        }
    }

    Ok(summary)
}

fn retirement_policy_name(policy: Option<SessionRetirementPolicy>) -> String {
    match policy {
        Some(SessionRetirementPolicy::AfterGracefulLastClientDepartureV1 { grace_period_ms }) => {
            format!("after_graceful_last_client_departure_v1 ({grace_period_ms} ms)")
        }
        None => "retain_until_explicit_stop".into(),
    }
}

fn print_retirement_policy(
    json: bool,
    descriptor: &SessionDescriptor,
) -> Result<(), Box<dyn std::error::Error>> {
    let supported = descriptor
        .capabilities
        .iter()
        .any(|capability| capability == SESSION_RETIREMENT_CAPABILITY);
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schemaVersion": 1,
                "sessionId": descriptor.session_id,
                "workspaceId": descriptor.workspace_id,
                "supported": supported,
                "policy": descriptor.retirement_policy,
            }))?
        )?;
    } else {
        cli_println!(
            "Retirement policy: {}",
            retirement_policy_name(descriptor.retirement_policy)
        )?;
        cli_println!(
            "Host support: {}",
            if supported {
                "available"
            } else {
                "unsupported"
            }
        )?;
    }
    Ok(())
}

fn retirement_state_name(state: SessionRetirementReceiptState) -> &'static str {
    match state {
        SessionRetirementReceiptState::PolicyUpdated => "policy_updated",
        SessionRetirementReceiptState::RetirementArmed => "retirement_armed",
        SessionRetirementReceiptState::Eligible => "eligible",
        SessionRetirementReceiptState::SessionPreserved => "session_preserved",
        SessionRetirementReceiptState::Refused => "refused",
    }
}

fn retirement_reason_name(reason: SessionRetirementReceiptReason) -> &'static str {
    match reason {
        SessionRetirementReceiptReason::PolicyNotConfigured => "policy_not_configured",
        SessionRetirementReceiptReason::OtherClientsAttached => "other_clients_attached",
        SessionRetirementReceiptReason::ProviderBusy => "provider_busy",
        SessionRetirementReceiptReason::ProviderIdentityChanged => "provider_identity_changed",
        SessionRetirementReceiptReason::ProcessObservationUnavailable => {
            "process_observation_unavailable"
        }
        SessionRetirementReceiptReason::PersistenceUnavailable => "persistence_unavailable",
        SessionRetirementReceiptReason::SessionExited => "session_exited",
        SessionRetirementReceiptReason::GenerationChanged => "generation_changed",
        SessionRetirementReceiptReason::HostExiting => "host_exiting",
        SessionRetirementReceiptReason::ManagedSession => "managed_session",
        SessionRetirementReceiptReason::UnsupportedAction => "unsupported_action",
    }
}

fn print_retirement_sweep_summary(
    json: bool,
    summary: &RetirementSweepSummary,
) -> Result<(), Box<dyn std::error::Error>> {
    if json {
        cli_println!("{}", serde_json::to_string_pretty(summary)?)?;
        return Ok(());
    }

    for result in &summary.results {
        let label = result.session_name.as_deref().unwrap_or(&result.session_id);
        match &result.outcome {
            RetirementSweepOutcome::Receipt {
                request_id,
                state,
                reason,
                policy,
            } => {
                cli_println!(
                    "{} [{}/{}]: {}; policy={}; request={}",
                    label,
                    result.workspace_id,
                    result.session_id,
                    retirement_state_name(*state),
                    retirement_policy_name(*policy),
                    request_id
                )?;
                if let Some(reason) = reason {
                    cli_println!("  reason={}", retirement_reason_name(*reason))?;
                }
            }
            RetirementSweepOutcome::Error { code, message } => {
                cli_println!(
                    "{} [{}/{}]: error {}: {}",
                    label,
                    result.workspace_id,
                    result.session_id,
                    code,
                    message
                )?;
            }
        }
    }
    cli_println!(
        "Retirement sweep {}: {} evaluated, {} accepted, {} armed, {} eligible, {} preserved, {} refused, {} errors; {} managed and {} exited skipped.",
        summary.mode,
        summary.evaluated,
        summary.accepted,
        summary.retirement_armed,
        summary.eligible,
        summary.preserved,
        summary.refused,
        summary.errors,
        summary.skipped_managed,
        summary.skipped_exited
    )?;
    Ok(())
}

fn print_retirement_receipt(
    json: bool,
    operation: &str,
    descriptor: &SessionDescriptor,
    receipt: &SessionRetirementReceipt,
) -> Result<(), Box<dyn std::error::Error>> {
    let accepted = receipt.state != SessionRetirementReceiptState::Refused;
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schemaVersion": 1,
                "ok": accepted,
                "operation": operation,
                "sessionId": descriptor.session_id,
                "workspaceId": descriptor.workspace_id,
                "requestId": receipt.request_id,
                "state": receipt.state,
                "reason": receipt.reason,
                "policy": receipt.policy,
            }))?
        )?;
    } else {
        cli_println!(
            "Session retirement {operation}: {}",
            retirement_state_name(receipt.state)
        )?;
        cli_println!(
            "Retirement policy: {}",
            retirement_policy_name(receipt.policy)
        )?;
        if let Some(reason) = receipt.reason {
            let reason = serde_json::to_value(reason)?;
            cli_println!("Reason: {}", reason.as_str().unwrap_or("unknown"))?;
        }
    }
    if !accepted {
        return Err(Box::new(CliError(format!(
            "Hmux Host refused session retirement {operation}"
        ))));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command, SessionCommand};
    use clap::Parser;

    #[test]
    fn retirement_sweep_is_preview_unless_apply_is_explicit() {
        let preview =
            Cli::try_parse_from(["hmux", "session", "retirement", "sweep", "dev"]).unwrap();
        let Command::Session {
            command:
                SessionCommand::Retirement {
                    command: SessionRetirementCommand::Sweep(args),
                },
        } = preview.command
        else {
            panic!("retirement sweep must parse");
        };
        assert_eq!(args.session.as_deref(), Some("dev"));
        assert!(!args.apply);

        let apply = Cli::try_parse_from([
            "hmux",
            "session",
            "retirement",
            "sweep",
            "session-1",
            "--workspace",
            "workspace-1",
            "--apply",
        ])
        .unwrap();
        let Command::Session {
            command:
                SessionCommand::Retirement {
                    command: SessionRetirementCommand::Sweep(args),
                },
        } = apply.command
        else {
            panic!("retirement apply must parse");
        };
        assert_eq!(args.session.as_deref(), Some("session-1"));
        assert_eq!(args.workspace.as_deref(), Some("workspace-1"));
        assert!(args.apply);

        let all_preview = Cli::try_parse_from(["hmux", "session", "retirement", "sweep"]).unwrap();
        let Command::Session {
            command:
                SessionCommand::Retirement {
                    command: SessionRetirementCommand::Sweep(args),
                },
        } = all_preview.command
        else {
            panic!("all-session retirement preview must parse");
        };
        assert!(args.session.is_none());
        assert!(!args.apply);

        let all_apply =
            Cli::try_parse_from(["hmux", "session", "retirement", "sweep", "--apply"]).unwrap();
        let Command::Session {
            command:
                SessionCommand::Retirement {
                    command: SessionRetirementCommand::Sweep(args),
                },
        } = all_apply.command
        else {
            panic!("all-session retirement apply must parse");
        };
        assert!(args.session.is_none());
        assert!(args.apply);
        assert!(
            Cli::try_parse_from([
                "hmux",
                "session",
                "retirement",
                "sweep",
                "--workspace",
                "workspace-1",
            ])
            .is_err()
        );
    }

    #[test]
    fn retirement_policy_set_enforces_the_versioned_grace_bounds() {
        let set = Cli::try_parse_from([
            "hmux",
            "session",
            "retirement",
            "set",
            "dev",
            "--grace-period-ms",
            "2000",
        ])
        .unwrap();
        assert!(matches!(
            set.command,
            Command::Session {
                command: SessionCommand::Retirement {
                    command: SessionRetirementCommand::Set {
                        grace_period_ms: 2_000,
                        ..
                    }
                }
            }
        ));
        assert!(
            Cli::try_parse_from([
                "hmux",
                "session",
                "retirement",
                "set",
                "dev",
                "--grace-period-ms",
                "999",
            ])
            .is_err()
        );
    }

    use crate::test_support::descriptor;

    #[test]
    fn all_session_retirement_selects_ready_standalone_even_without_policy() {
        let ready_standalone = descriptor();
        assert!(ready_standalone.retirement_policy.is_none());

        let mut ready_managed = descriptor();
        ready_managed.session_id = "managed-1".into();
        ready_managed.session_class = SessionClass::Managed;

        let mut exited_standalone = descriptor();
        exited_standalone.session_id = "standalone-exited".into();
        exited_standalone.lifecycle = SessionLifecycle::Exited;

        let selection = select_retirement_sweep_candidates(vec![
            ready_managed,
            exited_standalone,
            ready_standalone.clone(),
        ]);
        assert_eq!(selection.candidates, vec![ready_standalone]);
        assert_eq!(selection.skipped_managed, 1);
        assert_eq!(selection.skipped_exited, 1);
    }

    #[test]
    fn all_session_retirement_summary_keeps_refusals_and_errors_typed() {
        let descriptor = descriptor();
        let mut summary = RetirementSweepSummary::new(true, 2, 3);
        summary.push_receipt(
            &descriptor,
            SessionRetirementReceipt {
                request_id: "request-1".into(),
                state: SessionRetirementReceiptState::Refused,
                reason: Some(SessionRetirementReceiptReason::ProviderBusy),
                policy: None,
            },
        );
        summary.push_error(&descriptor, "hmux_io_failed", "socket unavailable");

        assert!(summary.has_failures());
        assert_eq!(summary.evaluated, 2);
        assert_eq!(summary.refused, 1);
        assert_eq!(summary.errors, 1);
        let json = serde_json::to_value(&summary).unwrap();
        assert_eq!(json["mode"], "apply");
        assert_eq!(json["skippedManaged"], 2);
        assert_eq!(json["skippedExited"], 3);
        assert_eq!(json["results"][0]["outcome"], "receipt");
        assert_eq!(json["results"][0]["state"], "refused");
        assert_eq!(json["results"][1]["outcome"], "error");
        assert_eq!(json["results"][1]["code"], "hmux_io_failed");
    }
}
