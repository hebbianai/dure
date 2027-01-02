//! What a Host reports of one agent, for the tests.

use crate::ObservedAgent;
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateDescriptor, AgentRuntimeStateSource, ProviderConversationIdentityDescriptor,
    ProviderConversationIdentitySource,
};

pub fn identity(
    terminal_epoch: &str,
    conversation_id: &str,
    source: ProviderConversationIdentitySource,
) -> ProviderConversationIdentityDescriptor {
    ProviderConversationIdentityDescriptor {
        session_id: "session-1".into(),
        workspace_id: "workspace-1".into(),
        runner_principal: "local-user".into(),
        runner_instance: "runner-1".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host-1".into(),
        terminal_epoch: terminal_epoch.into(),
        revision: "1".into(),
        observed_through_output_seq: "10".into(),
        provider_id: "claude".into(),
        conversation_id: conversation_id.into(),
        source,
    }
}

/// The conversation the provider itself reported, on `terminal_epoch`.
pub fn reported(terminal_epoch: &str) -> ProviderConversationIdentityDescriptor {
    identity(
        terminal_epoch,
        "conversation-1",
        ProviderConversationIdentitySource::ProviderEvent,
    )
}

pub fn runtime(
    terminal_epoch: &str,
    activity: AgentRuntimeActivity,
    attention: AgentRuntimeAttention,
) -> AgentRuntimeStateDescriptor {
    AgentRuntimeStateDescriptor {
        progress: None,
        terminal_epoch: terminal_epoch.into(),
        revision: "12".into(),
        observed_through_output_seq: "10".into(),
        lifecycle: AgentRuntimeLifecycle::Running,
        activity,
        attention,
        attention_since_unix_ms: None,
        compacting_since_unix_ms: None,
        quiet_since_unix_ms: None,
        attention_id: None,
        source: AgentRuntimeStateSource::ProviderEvent,
        turn_completed_count: "3".into(),
        last_turn_by_person: false,
        program_status: None,
        background_work: false,
        scheduled_only: false,
        approval_request: None,
        question_request: None,
        held_prompts: None,
        turn_failure: None,
        startup_gate: None,
        input_reason: None,
        fresh_prompt: None,
        limit_menu_since_unix_ms: None,
    }
}

pub fn agent(activity: AgentRuntimeActivity, attention: AgentRuntimeAttention) -> ObservedAgent {
    ObservedAgent::from_host(
        "terminal-1",
        Some(&reported("terminal-1")),
        Some(&runtime("terminal-1", activity, attention)),
    )
}

pub fn idle_agent() -> ObservedAgent {
    agent(AgentRuntimeActivity::Waiting, AgentRuntimeAttention::None)
}
