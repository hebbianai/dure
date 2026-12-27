//! Machine adapter for bounded liveness probes over exact local identities.
//!
//! Parsing and receipt projection live outside the CLI dispatcher so the
//! provider-neutral batching contract stays reviewable as one small surface.

use crate::{CliError, SESSION_INSPECTION_WORKERS};
use clap::Args;
use hmux_client::{
    AgentRuntimeStateDescriptor, ExactDiscoveryWorker, ExactSessionProbeResult,
    LocalSessionCatalog, MAX_EXACT_SESSION_PROBE_TARGETS, ProcessLoadDescriptor,
    ProviderConversationIdentityDescriptor, SessionHealth, SessionSelector,
    WorkingDirectoryDescriptor, inspect_local_sessions_exact_isolated,
};
use std::time::Duration;

pub(crate) const RUNTIME_STATE_CAPABILITY: &str = "exact_session_probe_runtime_state_v1";
pub(crate) const WORKING_DIRECTORY_CAPABILITY: &str = "exact_session_probe_working_directory_v1";
pub(crate) const SEMANTIC_IDLE_CAPABILITY: &str = "exact_session_probe_semantic_idle_v1";
pub(crate) const PROCESS_LOAD_CAPABILITY: &str = "exact_session_probe_process_load_v1";
pub(crate) const PROVIDER_CONVERSATION_IDENTITY_CAPABILITY: &str =
    "exact_session_probe_provider_conversation_identity_v1";

#[derive(Args, Debug)]
pub(crate) struct SessionProbeBatchArgs {
    /// JSON array of {"sessionId":"...","workspaceId":"..."} exact targets.
    ///
    /// Both fields are required. Duplicate targets and batches larger than 128
    /// are refused before discovery starts.
    #[arg(long, value_name = "JSON")]
    pub(crate) targets_json: String,

    /// Total wall-clock budget shared by exact discovery and at most 8 probes.
    /// Targets not reached inside it remain unknown, never dead.
    #[arg(long, default_value_t = 1_000, value_parser = clap::value_parser!(u64).range(0..=60_000))]
    pub(crate) probe_budget_ms: u64,

    /// Include Host runtime state and its observed output sequence for healthy
    /// exact generations. Requires exact_session_probe_runtime_state_v1.
    #[arg(long)]
    pub(crate) include_runtime_state: bool,

    /// Include the Host working directory and its observed output sequence
    /// for healthy exact generations. Requires
    /// exact_session_probe_working_directory_v1. A separate flag, because
    /// older receipt readers refuse keys they did not request.
    #[arg(long)]
    pub(crate) include_working_directory: bool,

    /// Include how long a healthy exact generation has been semantically
    /// idle: the provider reported a quiet prompt and no input is pending.
    /// Requires exact_session_probe_semantic_idle_v1. A separate flag for
    /// the same reason as --include-working-directory.
    #[arg(long)]
    pub(crate) include_semantic_idle: bool,

    /// Include the CPU share and process count the Host last measured for
    /// a healthy exact generation's provider process tree. Requires
    /// exact_session_probe_process_load_v1. A separate flag for the same
    /// reason as --include-working-directory.
    #[arg(long)]
    pub(crate) include_process_load: bool,

    /// Include the exact Host generation's current provider conversation
    /// identity for healthy exact generations. Requires
    /// exact_session_probe_provider_conversation_identity_v1. A separate flag
    /// for the same reason as --include-working-directory.
    #[arg(long)]
    pub(crate) include_provider_conversation_identity: bool,
}

/// Optional Host observations a probe batch receipt carries.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ReceiptProjections {
    pub(crate) runtime_state: bool,
    pub(crate) working_directory: bool,
    pub(crate) semantic_idle: bool,
    pub(crate) process_load: bool,
    pub(crate) provider_conversation_identity: bool,
}

impl From<&SessionProbeBatchArgs> for ReceiptProjections {
    fn from(args: &SessionProbeBatchArgs) -> Self {
        Self {
            runtime_state: args.include_runtime_state,
            working_directory: args.include_working_directory,
            semantic_idle: args.include_semantic_idle,
            process_load: args.include_process_load,
            provider_conversation_identity: args.include_provider_conversation_identity,
        }
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionProbeBatchTarget {
    session_id: String,
    workspace_id: String,
}

pub(crate) fn execute(
    args: SessionProbeBatchArgs,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let selectors = parse_selectors(&args)?;
    // The helper is this same executable, so it knows what it is asked for.
    let worker = ExactDiscoveryWorker::new(crate::current_hmux_executable()?)
        .with_provider_conversation_identity(args.include_provider_conversation_identity);
    let results = inspect_local_sessions_exact_isolated(
        catalog,
        &worker,
        selectors,
        SESSION_INSPECTION_WORKERS,
        Duration::from_millis(args.probe_budget_ms),
    )?;
    cli_print!("{}", render(results, json, (&args).into())?)?;
    Ok(())
}

pub(crate) fn parse_selectors(
    args: &SessionProbeBatchArgs,
) -> Result<Vec<SessionSelector>, CliError> {
    let targets: Vec<SessionProbeBatchTarget> =
        serde_json::from_str(&args.targets_json).map_err(|error| {
            CliError(format!(
                "--targets-json must be an array of exact sessionId/workspaceId objects: {error}"
            ))
        })?;
    if targets.len() > MAX_EXACT_SESSION_PROBE_TARGETS {
        return Err(CliError(format!(
            "--targets-json has {} targets; maximum is {MAX_EXACT_SESSION_PROBE_TARGETS}",
            targets.len()
        )));
    }
    Ok(targets
        .into_iter()
        .map(|target| SessionSelector::new(target.session_id, Some(target.workspace_id)))
        .collect())
}

pub(crate) fn render(
    results: Vec<ExactSessionProbeResult>,
    json: bool,
    projections: ReceiptProjections,
) -> Result<String, serde_json::Error> {
    let receipt = batch_receipt(results, projections);
    if json {
        return serde_json::to_string_pretty(&receipt).map(|payload| format!("{payload}\n"));
    }
    if receipt.results.is_empty() {
        return Ok("No exact Hmux session targets were requested.\n".into());
    }
    Ok(receipt
        .results
        .iter()
        .map(|result| {
            format!(
                "{}\t{}\t{}\t{}\n",
                result.liveness, result.status, result.workspace_id, result.session_id
            )
        })
        .collect::<Vec<_>>()
        .concat())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ExactSessionProbeBatchReceipt {
    schema_version: u8,
    complete: bool,
    results: Vec<ExactSessionProbeReceipt>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ExactSessionProbeReceipt {
    session_id: String,
    workspace_id: String,
    liveness: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runner_principal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runner_instance: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel_epoch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_instance_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    terminal_epoch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_sequence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_runtime_state: Option<AgentRuntimeStateDescriptor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    working_directory: Option<WorkingDirectoryDescriptor>,
    /// Age, at this observation, of the Host's current semantic idle
    /// revision. Absent while the agent works or needs input, or is unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    semantic_idle_ms: Option<String>,
    /// The Host's latest reading of the provider's process tree. Absent
    /// before its first measuring window ends, or when unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    process_load: Option<ProcessLoadDescriptor>,
    /// The Host's current provider conversation identity for this exact
    /// generation. Absent while the Host names none.
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_conversation_identity: Option<Box<ProviderConversationIdentityDescriptor>>,
}

fn batch_receipt(
    results: Vec<ExactSessionProbeResult>,
    projections: ReceiptProjections,
) -> ExactSessionProbeBatchReceipt {
    let results = results
        .into_iter()
        .map(|result| match result {
            ExactSessionProbeResult::Inspection(inspection) => {
                let (liveness, status) = probe_health(inspection.health);
                // A discovered descriptor whose handshake exhausted the budget
                // is still unobserved. Keep the same receipt as an unreached
                // target so one slow Host does not invalidate the whole batch.
                if inspection.health == SessionHealth::Unprobed {
                    return receipt_without_generation(
                        SessionSelector::new(
                            inspection.session_id.clone(),
                            Some(inspection.workspace_id.clone()),
                        ),
                        liveness,
                        status,
                        None,
                    );
                }
                // Each projection is fenced by the output sequence of the
                // same exact Host observation, so either one carries it.
                let healthy = inspection.health == SessionHealth::Healthy;
                let include_runtime_state = projections.runtime_state && healthy;
                let include_working_directory = projections.working_directory && healthy;
                let include_semantic_idle = projections.semantic_idle && healthy;
                let include_process_load = projections.process_load && healthy;
                let include_provider_conversation_identity =
                    projections.provider_conversation_identity && healthy;
                ExactSessionProbeReceipt {
                    session_id: inspection.session_id.clone(),
                    workspace_id: inspection.workspace_id.clone(),
                    liveness,
                    status,
                    error_code: None,
                    runner_principal: Some(inspection.runner_principal.clone()),
                    runner_instance: Some(inspection.runner_instance.clone()),
                    channel_epoch: Some(inspection.channel_epoch.clone()),
                    host_instance_id: Some(inspection.host_instance_id.clone()),
                    terminal_epoch: Some(inspection.terminal_epoch.clone()),
                    output_sequence: (include_runtime_state || include_working_directory)
                        .then(|| inspection.output_seq.clone()),
                    agent_runtime_state: include_runtime_state
                        .then(|| inspection.agent_runtime_state.clone())
                        .flatten(),
                    working_directory: include_working_directory
                        .then(|| inspection.working_directory.clone())
                        .flatten(),
                    semantic_idle_ms: include_semantic_idle
                        .then(|| inspection.semantic_idle_ms.clone())
                        .flatten(),
                    process_load: include_process_load
                        .then_some(inspection.process_load)
                        .flatten(),
                    provider_conversation_identity: include_provider_conversation_identity
                        .then(|| inspection.provider_conversation_identity.clone())
                        .flatten(),
                }
            }
            ExactSessionProbeResult::NotFound(selector) => {
                receipt_without_generation(selector, "dead", "not_found", None)
            }
            ExactSessionProbeResult::LookupFailed {
                selector,
                error_code,
            } => receipt_without_generation(selector, "unknown", "lookup_failed", Some(error_code)),
            ExactSessionProbeResult::Unprobed(selector) => {
                receipt_without_generation(selector, "unknown", "unprobed", None)
            }
        })
        .collect::<Vec<_>>();
    ExactSessionProbeBatchReceipt {
        schema_version: 1,
        complete: results.iter().all(|result| result.liveness != "unknown"),
        results,
    }
}

fn receipt_without_generation(
    selector: SessionSelector,
    liveness: &'static str,
    status: &'static str,
    error_code: Option<String>,
) -> ExactSessionProbeReceipt {
    ExactSessionProbeReceipt {
        session_id: selector.session_id,
        workspace_id: selector.workspace_id.unwrap_or_default(),
        liveness,
        status,
        error_code,
        runner_principal: None,
        runner_instance: None,
        channel_epoch: None,
        host_instance_id: None,
        terminal_epoch: None,
        output_sequence: None,
        agent_runtime_state: None,
        working_directory: None,
        semantic_idle_ms: None,
        process_load: None,
        provider_conversation_identity: None,
    }
}

fn probe_health(health: SessionHealth) -> (&'static str, &'static str) {
    match health {
        SessionHealth::Healthy => ("alive", "healthy"),
        SessionHealth::StaleTransport => ("dead", "stale_transport"),
        SessionHealth::IncompatibleProtocol => ("dead", "incompatible_protocol"),
        SessionHealth::Exited => ("dead", "exited"),
        // A replacement raced the descriptor read. The old generation is no
        // longer valid, but this probe did not establish the replacement's
        // health, so adapters must not convert the race into a dead verdict.
        SessionHealth::GenerationChanged => ("unknown", "generation_changed"),
        SessionHealth::Unprobed => ("unknown", "unprobed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::descriptor;
    use hmux_client::SessionInspection;

    #[test]
    fn exact_probe_projections_are_opt_in_and_fenced_by_health() {
        let mut inspection = SessionInspection::unprobed(descriptor());
        inspection.health = SessionHealth::Healthy;
        inspection.agent_runtime_state = Some(
            serde_json::from_value(serde_json::json!({
                "terminal_epoch": "terminal-1", "revision": "3",
                "observed_through_output_seq": "8", "lifecycle": "running",
                "activity": "working", "attention": "none", "attention_id": null,
                "source": "provider_event", "turn_completed_count": "0",
                "progress": {
                    "report": { "source_id": "native", "sequence": "1", "phase": "thinking",
                        "turn_id": "turn-1", "message_turns": [] },
                    "last_activity_unix_ms": "1000", "quiet_threshold_ms": "300000",
                    "progress_unconfirmed": false,
                },
            }))
            .unwrap(),
        );
        inspection.working_directory = Some(hmux_client::WorkingDirectoryDescriptor {
            terminal_epoch: "terminal-1".into(),
            observed_through_output_seq: "8".into(),
            path: "/repo/worktree".into(),
            source: hmux_client::WorkingDirectorySource::ProcessInspection,
        });
        inspection.semantic_idle_ms = Some("125000".into());
        inspection.process_load = Some(hmux_client::ProcessLoadDescriptor {
            cpu_percent: 230,
            process_count: 12,
            window_ms: 3_250,
        });
        inspection.provider_conversation_identity =
            Some(Box::new(ProviderConversationIdentityDescriptor {
                session_id: inspection.session_id.clone(),
                workspace_id: inspection.workspace_id.clone(),
                runner_principal: inspection.runner_principal.clone(),
                runner_instance: inspection.runner_instance.clone(),
                channel_epoch: inspection.channel_epoch.clone(),
                host_instance_id: inspection.host_instance_id.clone(),
                terminal_epoch: inspection.terminal_epoch.clone(),
                revision: "4".into(),
                observed_through_output_seq: "8".into(),
                provider_id: inspection.provider_id.clone(),
                conversation_id: "conversation-after-clear".into(),
                source: hmux_client::ProviderConversationIdentitySource::ProviderEvent,
            }));
        let projections = |runtime_state, working_directory| ReceiptProjections {
            runtime_state,
            working_directory,
            semantic_idle: false,
            process_load: false,
            provider_conversation_identity: false,
        };
        let render = |inspection: SessionInspection, include| {
            serde_json::from_str::<serde_json::Value>(
                &render(
                    vec![hmux_client::ExactSessionProbeResult::Inspection(Box::new(
                        inspection,
                    ))],
                    true,
                    include,
                )
                .unwrap(),
            )
            .unwrap()["results"][0]
                .clone()
        };
        let current = render(inspection.clone(), projections(true, false));
        assert_eq!(current["outputSequence"], "8");
        assert_eq!(
            current["agentRuntimeState"]["progress"]["report"]["phase"],
            "thinking"
        );
        // Readers through 0.2.52 refuse unrequested keys, so the runtime
        // state flag alone never adds the working directory.
        assert!(current.get("workingDirectory").is_none());
        let directory = render(inspection.clone(), projections(false, true));
        assert_eq!(directory["outputSequence"], "8");
        assert_eq!(
            directory["workingDirectory"],
            serde_json::json!({
                "terminal_epoch": "terminal-1", "observed_through_output_seq": "8",
                "path": "/repo/worktree", "source": "process_inspection",
            })
        );
        assert!(directory.get("agentRuntimeState").is_none());
        let both = render(inspection.clone(), projections(true, true));
        assert_eq!(both["workingDirectory"]["path"], "/repo/worktree");
        assert_eq!(both["agentRuntimeState"]["activity"], "working");
        // Readers through 0.2.62 refuse unrequested keys, so neither earlier
        // flag adds the idle age.
        assert!(both.get("semanticIdleMs").is_none());
        let idle = render(
            inspection.clone(),
            ReceiptProjections {
                semantic_idle: true,
                ..projections(true, false)
            },
        );
        assert_eq!(idle["semanticIdleMs"], "125000");
        assert_eq!(idle["agentRuntimeState"]["revision"], "3");
        // Readers through 0.2.77 refuse unrequested keys, so no earlier flag
        // adds the process load either.
        assert!(idle.get("processLoad").is_none());
        let load = render(
            inspection.clone(),
            ReceiptProjections {
                process_load: true,
                ..projections(false, false)
            },
        );
        assert_eq!(
            load["processLoad"],
            serde_json::json!({ "cpu_percent": 230, "process_count": 12, "window_ms": 3250 })
        );
        assert!(load.get("outputSequence").is_none());
        // Older receipt readers refuse unrequested keys, so no earlier flag
        // adds the provider conversation identity either.
        assert!(load.get("providerConversationIdentity").is_none());
        let conversation = render(
            inspection.clone(),
            ReceiptProjections {
                provider_conversation_identity: true,
                ..projections(false, false)
            },
        );
        assert_eq!(
            conversation["providerConversationIdentity"]["conversation_id"],
            "conversation-after-clear"
        );
        assert_eq!(
            conversation["providerConversationIdentity"]["terminal_epoch"],
            inspection.terminal_epoch
        );
        assert!(conversation.get("outputSequence").is_none());
        let legacy = render(inspection.clone(), projections(false, false));
        assert!(legacy.get("agentRuntimeState").is_none());
        assert!(legacy.get("outputSequence").is_none());
        assert!(legacy.get("workingDirectory").is_none());
        assert!(legacy.get("providerConversationIdentity").is_none());
        assert_eq!(legacy["liveness"], "alive");
        for health in [
            SessionHealth::GenerationChanged,
            SessionHealth::Unprobed,
            SessionHealth::StaleTransport,
            SessionHealth::IncompatibleProtocol,
            SessionHealth::Exited,
        ] {
            inspection.health = health;
            let unavailable = render(
                inspection.clone(),
                ReceiptProjections {
                    semantic_idle: true,
                    process_load: true,
                    provider_conversation_identity: true,
                    ..projections(true, true)
                },
            );
            assert!(unavailable.get("agentRuntimeState").is_none());
            assert!(unavailable.get("semanticIdleMs").is_none());
            assert!(unavailable.get("processLoad").is_none());
            assert!(unavailable.get("workingDirectory").is_none());
            assert!(unavailable.get("providerConversationIdentity").is_none());
            assert!(unavailable.get("outputSequence").is_none());
            if health == SessionHealth::Unprobed {
                assert!(unavailable.get("terminalEpoch").is_none());
                assert_eq!(unavailable["status"], "unprobed");
            }
        }
    }
}
