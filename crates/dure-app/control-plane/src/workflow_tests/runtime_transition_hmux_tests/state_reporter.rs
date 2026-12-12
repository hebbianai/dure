use super::*;

pub(super) fn report(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    activity: hmux_client::AgentRuntimeActivity,
    attention: hmux_client::AgentRuntimeAttention,
    completed: bool,
) {
    report_conversation(hmux, source, activity, attention, completed, None);
}

/// Report state with the conversation identity a real provider tells its Host.
pub(super) fn report_conversation(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    activity: hmux_client::AgentRuntimeActivity,
    attention: hmux_client::AgentRuntimeAttention,
    completed: bool,
    conversation: Option<&str>,
) {
    report_state(
        hmux,
        source,
        activity,
        attention,
        completed,
        conversation,
        Detail::default(),
    );
}

/// Report what a provider's hook reports when its turn ended on an API
/// error: waiting on that error, with why it failed when the hook knows.
pub(super) fn report_turn_failure(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    turn_failure: Option<hmux_client::AgentTurnFailure>,
) {
    report_state(
        hmux,
        source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::Error,
        false,
        None,
        Detail {
            turn_failure,
            ..Detail::default()
        },
    );
}

/// Report what the managed Claude hook reports when a turn failed because
/// the account's sign-in expired: waiting for a person at the sign-in gate.
pub(super) fn report_sign_in_gate(hmux: &RealHmux, source: &WorkflowSessionGenerationV1) {
    report_state(
        hmux,
        source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::InputRequired,
        false,
        None,
        Detail {
            startup_gate: Some(hmux_client::AgentStartupGate::Login),
            ..Detail::default()
        },
    );
}

/// Report what the managed Claude hook reports at a permission prompt in
/// `conversation`: waiting for a person to answer `request`.
pub(super) fn report_approval(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    conversation: &str,
    request: hmux_client::AgentApprovalRequest,
) {
    report_state(
        hmux,
        source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::ApprovalRequired,
        false,
        Some(conversation),
        Detail {
            approval_request: Some(request),
            ..Detail::default()
        },
    );
}

/// Report what the managed Claude hook reports for background work alone:
/// a subagent's tool call (`working`), or a stop that leaves tasks running
/// (`waiting`).
pub(super) fn report_background_work(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    activity: hmux_client::AgentRuntimeActivity,
) {
    report_state(
        hmux,
        source,
        activity,
        hmux_client::AgentRuntimeAttention::None,
        false,
        None,
        Detail {
            background_work: true,
            ..Detail::default()
        },
    );
}

/// What a report says beyond activity and attention.
#[derive(Default)]
struct Detail {
    turn_failure: Option<hmux_client::AgentTurnFailure>,
    startup_gate: Option<hmux_client::AgentStartupGate>,
    approval_request: Option<hmux_client::AgentApprovalRequest>,
    background_work: bool,
}

fn report_state(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    activity: hmux_client::AgentRuntimeActivity,
    attention: hmux_client::AgentRuntimeAttention,
    completed: bool,
    conversation: Option<&str>,
    Detail {
        turn_failure,
        startup_gate,
        approval_request,
        background_work,
    }: Detail,
) {
    let fence = hmux_client::SessionFence {
        workspace_id: source.workspace_id.clone(),
        session_id: source.session_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: source.runner_instance.clone(),
        channel_epoch: source.channel_epoch.parse().unwrap(),
        host_instance_id: source.host_instance_id.clone(),
        terminal_epoch: source.terminal_epoch.clone(),
    };
    hmux_client::ManagedAgentStateReporter::new(
        PathBuf::from(std::env::var_os("DURE_QA_HMUX_RUNTIME").unwrap()),
        &hmux.root,
    )
    .with_discovery_root(&hmux.discovery)
    .report_agent_state_for_fence(
        hmux_client::ManagedAttachRequest::new(&source.session_id, &source.workspace_id).unwrap(),
        hmux_client::AgentStateReport {
            approval_request,
            progress: None,
            identity_only: false,
            activity,
            attention,
            turn_completed: completed,
            turn_completion_id: None,
            causality: None,
            working_ttl_ms: Some(60_000),
            conversation_identity: conversation.map(|id| {
                hmux_client::ProviderConversationIdentity {
                    provider_id: source.provider_id.as_str().into(),
                    conversation_id: id.into(),
                    previous_conversation_id: None,
                    expected_fence: Some(fence.clone()),
                }
            }),
            expected_observation: None,
            background_work,
            startup_gate,
            turn_failure,
            resolved_startup_gate: None,
        },
        fence,
    )
    .unwrap();
}
