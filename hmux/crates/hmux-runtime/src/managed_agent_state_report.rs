use hmux_client::{
    AgentStateReport as ClientReport, AgentStateReportObservationFence,
    AgentStateReportOutcome as ClientOutcome, ClientError, HOST_START_TIMEOUT,
    LocalProcessGenerationStatus, LocalSession, LocalSessionCatalog, ManagedAttachRequest,
    ProcessDescriptor, ProviderConversationIdentity, SessionDescriptor, inspect_local_session,
    prepare_managed_attach_receipt_before, probe_local_process_generation,
};
use hmux_host::local_protocol::{AgentStateReport, AgentStateReportOutcome};
use hmux_runtime_contract::{
    ClaudeHookObservation, ManagedAgentStateObservation, ManagedAgentStateReportBrokerResponse,
    ManagedAgentStateReportFailure, ManagedAgentStateReportRequest,
    read_managed_agent_state_report_request, validate_managed_agent_state_report,
    write_managed_agent_state_report_response,
};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// Between two attempts at a Host that did not answer.
const RESEND_PAUSE: Duration = Duration::from_millis(200);
/// Per-attempt budget for delivering a report once the Host is ready, matching
/// `hmux-client`'s receipt timeout so ordered reports can retry missed receipts
/// within the overall `HOST_START_TIMEOUT` window.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(3);
/// Minimum combined budget (grant + report) guaranteed after `wait_for_host_start`
/// succeeds near the end of `HOST_START_TIMEOUT`.
const POST_START_FLOOR: Duration = Duration::from_secs(6);
/// Hard wall-clock ceiling for the whole broker process (including stdin read,
/// host-start wait, and delivery retries) so a fire-and-forget PreCompact or a
/// SIGKILLed caller can never leave `hmux-runtime` running indefinitely (#4912).
const BROKER_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(HOST_START_TIMEOUT.as_secs() + 10);

/// Private runtime ingress for provider lifecycle adapters. It resolves one
/// exact managed generation, mints the one-use Host authorization grant, and
/// delivers the neutral report, as the adapter decided it or as the broker
/// decides it from a Claude hook event, without routing through the desktop
/// backend.
pub(crate) fn broker() -> crate::Result<()> {
    let _ = thread::Builder::new()
        .name("state-report-watchdog".into())
        .spawn(|| {
            thread::sleep(BROKER_WATCHDOG_TIMEOUT);
            std::process::exit(1);
        });
    let response = match read_managed_agent_state_report_request(&mut io::stdin()) {
        Ok(request) => match deliver(request) {
            Ok((outcome, reported_conversation_id)) => {
                ManagedAgentStateReportBrokerResponse::completed(outcome, reported_conversation_id)
            }
            Err(failure) => ManagedAgentStateReportBrokerResponse::refusal(failure),
        },
        Err(error) => ManagedAgentStateReportBrokerResponse::refused(
            "hmux_managed_agent_state_report_request_invalid",
            error.to_string(),
        ),
    };
    write_managed_agent_state_report_response(&mut io::stdout(), &response)?;
    Ok(())
}

/// Delivers the report, and answers which conversation it named.
fn deliver(
    request: ManagedAgentStateReportRequest,
) -> Result<(AgentStateReportOutcome, Option<String>), ManagedAgentStateReportFailure> {
    let (expected_fence, observation, announced_by_process) = request.into_parts();
    let (report, announced_by_process, transcript) = match observation {
        ManagedAgentStateObservation::Report(report) => (*report, announced_by_process, None),
        ManagedAgentStateObservation::ClaudeHook(hook) => {
            match decide_claude_hook(hook, announced_by_process)? {
                Some(decided) => decided,
                // An event without activity authority changes nothing.
                None => return Ok((AgentStateReportOutcome::NoOp, None)),
            }
        }
    };
    let reported_conversation_id = report
        .conversation_identity
        .as_ref()
        .map(|identity| identity.conversation_id.clone());
    let catalog = LocalSessionCatalog::from_environment().map_err(client_failure)?;
    let attach =
        ManagedAttachRequest::new(&expected_fence.session_id, &expected_fence.workspace_id)
            .map_err(|error| request_failure(error.to_string()))?;
    let deadline = Instant::now() + HOST_START_TIMEOUT;
    catalog
        .wait_for_host_start(&expected_fence)
        .map_err(client_failure)?;
    // A Host that took almost all of HOST_START_TIMEOUT to become ready still
    // gets a full grant + report attempt before the overall watchdog ceiling.
    let deadline = deadline.max(Instant::now() + POST_START_FLOOR);
    // The Host drops an ordered report it already has, so one it did not
    // answer in time is sent again: Claude does not repeat its session start,
    // and a resumed conversation takes no prompt before it (#3458).
    let ordered = report.causality.is_some();
    loop {
        match deliver_once(
            &catalog,
            &attach,
            &expected_fence,
            announced_by_process,
            transcript.as_deref(),
            report.clone(),
            deadline,
        ) {
            Err(error) if ordered && error.host_did_not_answer() && Instant::now() < deadline => {
                thread::sleep(RESEND_PAUSE);
            }
            delivered => {
                return delivered
                    .map(|outcome| (outcome, reported_conversation_id))
                    .map_err(client_failure);
            }
        }
    }
}

/// One attempt, with its own one-use grant and its own look at the generation
/// and the conversation it runs.
fn deliver_once(
    catalog: &LocalSessionCatalog,
    attach: &ManagedAttachRequest,
    expected_fence: &hmux_host::local_protocol::SessionFence,
    announced_by_process: Option<u32>,
    transcript: Option<&Path>,
    mut report: AgentStateReport,
    deadline: Instant,
) -> Result<AgentStateReportOutcome, ClientError> {
    let receipt = prepare_managed_attach_receipt_before(catalog, attach, deadline)?;
    let authorization_proof_reference = receipt.authorization_proof_reference().to_string();
    let session = LocalSession::from_manifest(receipt.manifest().clone())?;
    if !session.descriptor().matches_fence(expected_fence) {
        return Err(ClientError::Transport {
            code: "hmux_agent_state_report_source_mismatch",
            message: "managed agent state report source generation changed".to_string(),
        });
    }
    if Instant::now() < deadline {
        continue_conversation(
            catalog,
            session.descriptor(),
            announced_by_process,
            transcript,
            &mut report,
        );
    }

    let report = into_client_report(report, expected_fence);
    let attempt_deadline = deadline.min(Instant::now() + ATTEMPT_TIMEOUT);
    session
        .report_agent_state_before(
            report,
            Some(authorization_proof_reference),
            attempt_deadline,
        )
        .map(map_outcome)
}

/// Decides a Claude hook event with the provider-owned rules, or `None` when
/// the event reports nothing. The process that announced a conversation goes
/// only with a report that names one; the hook keeps the announcement until
/// such a report reaches the Host. The transcript the event names goes with
/// it, as the evidence of a continuation Claude wrote down.
#[allow(clippy::type_complexity)]
fn decide_claude_hook(
    hook: ClaudeHookObservation,
    announced_by_process: Option<u32>,
) -> Result<Option<(AgentStateReport, Option<u32>, Option<PathBuf>)>, ManagedAgentStateReportFailure>
{
    let Some(decided) =
        dure_provider_hooks::claude::claude_hook_report(&hook.event, Some(hook.source_sequence))
            .map_err(|error| request_failure(error.to_string()))?
    else {
        return Ok(None);
    };
    let report = decided.report;
    let announced_by_process =
        announced_by_process.filter(|_| report.conversation_identity.is_some());
    validate_managed_agent_state_report(&report, announced_by_process)
        .map_err(|error| request_failure(error.to_string()))?;
    let transcript = decided
        .transcript_path
        .filter(|_| report.causality.is_some());
    Ok(Some((report, announced_by_process, transcript)))
}

/// Whether the reported conversation continues the one the Host runs now,
/// on one of two pieces of evidence:
///
/// - **Announced.** A provider can move its own process to another
///   conversation in place, as Claude does for `/clear`, `/resume` and
///   `/branch` and agy for `/new`, `/resume` and `/fork`, and write no link a
///   reader could follow. That process
///   announcing the move is the evidence. Another process that inherited the
///   provider's environment and fence, such as a background copy of the
///   provider, is not the Host's provider process, and a gone generation's
///   process id may name a later process, so neither continues anything.
/// - **Written down.** Claude continues a conversation in another transcript
///   and writes a forward link in the current one's
///   (`claude_transcript_continues`). An unrelated conversation using the same
///   hook environment has no such link.
///
/// The Host still accepts the continuation only from the exact conversation
/// it runs.
fn continue_conversation(
    catalog: &LocalSessionCatalog,
    descriptor: &SessionDescriptor,
    announced_by_process: Option<u32>,
    transcript: Option<&Path>,
    report: &mut AgentStateReport,
) {
    let Some(identity) = report.conversation_identity.as_mut() else {
        return;
    };
    let announced = announced_by_process.is_some_and(|process_id| {
        if descriptor.names_live_provider_process(process_id, provider_generation_is_live) {
            return true;
        }
        #[cfg(unix)]
        if descriptor.provider_id == identity.provider_id
            && qwen_restart_child(
                &identity.provider_id,
                &descriptor.provider_process,
                process_id,
            )
        {
            return true;
        }
        false
    });
    if !announced && transcript.is_none() {
        return;
    }
    let observed = inspect_local_session(catalog, descriptor.clone());
    if !observed.descriptor.same_generation(descriptor) {
        return;
    }
    let Some(current) = observed.provider_conversation_identity.filter(|current| {
        current.provider_id == identity.provider_id
            && current.conversation_id != identity.conversation_id
    }) else {
        return;
    };
    let written_down = transcript.is_some_and(|transcript| {
        dure_provider_hooks::claude_continuation::claude_transcript_continues(
            transcript,
            &current.conversation_id,
            &identity.conversation_id,
        )
    });
    if announced || written_down {
        identity.previous_conversation_id = Some(current.conversation_id);
    }
}

/// Qwen can keep a supervisor on the PTY and restart its editor as a
/// child. Only the registered editor announces a clean restart. Verify the
/// one direct parent against the exact live launch, never walk up a shell's
/// ancestry to find a matching process.
#[cfg(unix)]
fn qwen_restart_child(provider: &str, supervisor: &ProcessDescriptor, reporter: u32) -> bool {
    use hmux_client::{exact_local_process_generation, exact_local_process_parent};

    if provider != "qwen-code" {
        return false;
    }
    let Ok(child) = exact_local_process_generation(reporter) else {
        return false;
    };
    provider_generation_is_live(&child)
        && exact_local_process_parent(&child)
            .is_ok_and(|parent| parent.as_ref() == Some(supervisor))
        && provider_generation_is_live(supervisor)
}

fn provider_generation_is_live(process: &ProcessDescriptor) -> bool {
    probe_local_process_generation(process)
        .is_ok_and(|status| status == LocalProcessGenerationStatus::Live)
}

fn into_client_report(
    report: AgentStateReport,
    expected_fence: &hmux_host::local_protocol::SessionFence,
) -> ClientReport {
    ClientReport {
        progress: report.progress,
        identity_only: report.identity_only,
        activity: report.activity,
        attention: report.attention,
        turn_completed: report.turn_completed,
        turn_completion_id: report.turn_completion_id,
        causality: report.causality,
        working_ttl_ms: report.working_ttl_ms,
        conversation_identity: report.conversation_identity.map(|identity| {
            ProviderConversationIdentity {
                provider_id: identity.provider_id,
                conversation_id: identity.conversation_id,
                previous_conversation_id: identity.previous_conversation_id,
                expected_fence: Some(expected_fence.clone()),
            }
        }),
        expected_observation: report.expected_observation.map(|expected| {
            AgentStateReportObservationFence {
                terminal_epoch: expected.terminal_epoch,
                runtime_revision: expected.runtime_revision,
                output_sequence: expected.output_sequence,
            }
        }),
        // The reporter replaces it with the plain working report for a Host
        // that does not negotiate background work.
        background_work: report.background_work,
        scheduled_only: report.scheduled_only,
        // The reporter drops it for a Host that does not negotiate it.
        startup_gate: report.startup_gate,
        // The reporter drops it for a Host that does not negotiate it.
        approval_request: report.approval_request,
        // The reporter drops it for a Host that does not negotiate it.
        question_request: report.question_request,
        // The reporter drops it for a Host that does not negotiate it.
        turn_failure: report.turn_failure,
        // The reporter drops it for a Host that does not negotiate it.
        resolved_startup_gate: report.resolved_startup_gate,
        compaction: report.compaction,
    }
}

fn map_outcome(outcome: ClientOutcome) -> AgentStateReportOutcome {
    match outcome {
        ClientOutcome::Applied => AgentStateReportOutcome::Applied,
        ClientOutcome::DroppedExited => AgentStateReportOutcome::DroppedExited,
        ClientOutcome::NoOp => AgentStateReportOutcome::NoOp,
    }
}

fn client_failure(error: ClientError) -> ManagedAgentStateReportFailure {
    ManagedAgentStateReportFailure {
        code: error.code().to_string(),
        message: error.to_string(),
    }
}

fn request_failure(message: String) -> ManagedAgentStateReportFailure {
    ManagedAgentStateReportFailure {
        code: "hmux_managed_agent_state_report_request_invalid".to_string(),
        message,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use hmux_client::exact_local_process_generation;

    #[test]
    fn only_a_direct_child_of_the_same_live_qwen_supervisor_can_report_a_restart() {
        let supervisor =
            exact_local_process_generation(std::os::unix::process::parent_id()).unwrap();
        let reporter = std::process::id();
        assert!(qwen_restart_child("qwen-code", &supervisor, reporter));
        assert!(!qwen_restart_child("claude", &supervisor, reporter));
        assert!(!qwen_restart_child("antigravity", &supervisor, reporter));
        if let Some(ancestor) = hmux_client::exact_local_process_parent(&supervisor).unwrap() {
            assert!(!qwen_restart_child("qwen-code", &ancestor, reporter));
        }
        let mut other = supervisor;
        other.start_marker.push('0');
        assert!(!qwen_restart_child("qwen-code", &other, reporter));
    }
}
