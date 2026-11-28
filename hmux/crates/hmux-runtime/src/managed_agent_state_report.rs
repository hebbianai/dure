use hmux_client::{
    AgentRuntimeActivity as ClientActivity, AgentRuntimeAttention as ClientAttention,
    AgentStateReport as ClientReport, AgentStateReportObservationFence,
    AgentStateReportOutcome as ClientOutcome, ClientError, LocalProcessGenerationStatus,
    LocalSession, LocalSessionCatalog, ManagedAttachRequest, ProcessDescriptor,
    ProviderConversationIdentity, SessionDescriptor, inspect_local_session,
    prepare_managed_attach_receipt, probe_local_process_generation,
};
use hmux_host::local_protocol::{
    AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY, AgentRuntimeActivity, AgentRuntimeAttention,
    AgentStateReport, AgentStateReportOutcome,
};
use hmux_runtime_contract::{
    ManagedAgentStateReportBrokerResponse, ManagedAgentStateReportFailure,
    ManagedAgentStateReportRequest, read_managed_agent_state_report_request,
    write_managed_agent_state_report_response,
};
use std::io;

/// Private runtime ingress for provider lifecycle adapters. It resolves one
/// exact managed generation, mints the one-use Host authorization grant, and
/// delivers the neutral report without routing through the desktop backend.
pub(crate) fn broker() -> crate::Result<()> {
    let response = match read_managed_agent_state_report_request(&mut io::stdin()) {
        Ok(request) => match deliver(request) {
            Ok(outcome) => ManagedAgentStateReportBrokerResponse::completed(outcome),
            Err(failure) => ManagedAgentStateReportBrokerResponse::Refused(failure),
        },
        Err(error) => ManagedAgentStateReportBrokerResponse::refused(
            "hmux_managed_agent_state_report_request_invalid",
            error.to_string(),
        ),
    };
    write_managed_agent_state_report_response(&mut io::stdout(), &response)?;
    Ok(())
}

fn deliver(
    request: ManagedAgentStateReportRequest,
) -> Result<AgentStateReportOutcome, ManagedAgentStateReportFailure> {
    let (expected_fence, mut report, announced_by_process) = request.into_parts();
    let catalog = LocalSessionCatalog::from_environment().map_err(client_failure)?;
    let attach = ManagedAttachRequest::new(
        &expected_fence.session_id,
        &expected_fence.workspace_id,
    )
        .map_err(|error| request_failure(error.to_string()))?;
    let receipt = prepare_managed_attach_receipt(&catalog, &attach).map_err(client_failure)?;
    let authorization_proof_reference = receipt.authorization_proof_reference().to_string();
    let session = LocalSession::from_manifest(receipt.manifest().clone()).map_err(client_failure)?;
    if !session.descriptor().matches_fence(&expected_fence) {
        return Err(ManagedAgentStateReportFailure {
            code: "hmux_agent_state_report_source_mismatch".to_string(),
            message: "managed agent state report source generation changed".to_string(),
        });
    }
    if let Some(process_id) = announced_by_process {
        continue_announced_conversation(&catalog, session.descriptor(), process_id, &mut report);
    }

    // Preserve the pre-capability behavior for an already-running older Host:
    // completion still converges, while a current Host keeps source-id
    // idempotency across adapter retries and app restarts.
    if report.turn_completion_id.is_some()
        && !session
            .descriptor()
            .capabilities
            .iter()
            .any(|capability| capability == AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY)
    {
        report.turn_completion_id = None;
    }
    let report = into_client_report(report, &expected_fence);
    session
        .report_agent_state(report, Some(authorization_proof_reference))
        .map(map_outcome)
        .map_err(client_failure)
}

/// A provider can move its own process to another conversation in place,
/// as Claude does for `/clear`, `/resume` and `/branch`, and write no link
/// from the old conversation that a reader could follow. That process
/// announcing the move is the evidence: the reported conversation continues
/// the one the Host runs now. Another process that inherited the provider's
/// environment and fence, such as a background copy of the provider, is not
/// the Host's provider process, and a gone generation's process id may name a
/// later process, so neither continues anything. The Host still accepts the
/// continuation only from the exact conversation it runs.
fn continue_announced_conversation(
    catalog: &LocalSessionCatalog,
    descriptor: &SessionDescriptor,
    process_id: u32,
    report: &mut AgentStateReport,
) {
    let Some(identity) = report.conversation_identity.as_mut() else {
        return;
    };
    if !descriptor.names_live_provider_process(process_id, provider_generation_is_live) {
        return;
    }
    let observed = inspect_local_session(catalog, descriptor.clone());
    if !observed.descriptor.same_generation(descriptor) {
        return;
    }
    if let Some(current) = observed.provider_conversation_identity.filter(|current| {
        current.provider_id == identity.provider_id
            && current.conversation_id != identity.conversation_id
    }) {
        identity.previous_conversation_id = Some(current.conversation_id);
    }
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
        activity: match report.activity {
            AgentRuntimeActivity::Working => ClientActivity::Working,
            AgentRuntimeActivity::Waiting => ClientActivity::Waiting,
        },
        attention: match report.attention {
            AgentRuntimeAttention::None => ClientAttention::None,
            AgentRuntimeAttention::InputRequired => ClientAttention::InputRequired,
            AgentRuntimeAttention::ApprovalRequired => ClientAttention::ApprovalRequired,
            AgentRuntimeAttention::Error => ClientAttention::Error,
        },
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
        // The reporter drops it for a Host that does not negotiate it.
        startup_gate: report.startup_gate,
        // The reporter drops it for a Host that does not negotiate it.
        approval_request: report.approval_request,
        // The reporter drops it for a Host that does not negotiate it.
        turn_failure: report.turn_failure,
        // The reporter drops it for a Host that does not negotiate it.
        resolved_startup_gate: report.resolved_startup_gate,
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
