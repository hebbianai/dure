use std::sync::Arc;

use dure_app::{AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentStartTurnIntentV1};
use dure_app_sqlite::SqliteDomainStore;

use crate::agent_conversation_api::AgentConversationApi;
use crate::agent_spawn_apply::{
    StructuredAgentLaunchFailure, StructuredAgentLaunchRequest, StructuredAgentPromptRequest,
    StructuredAgentSessionLauncher, StructuredLaunchFuture, StructuredPromptFuture,
};
use crate::managed_structured_runtime::cloud;
use crate::structured_provider_runtime::{
    StructuredProviderOpenRequestV1, StructuredProviderRuntime,
};
use crate::workspace_git::bounded_detail;

/// Composition between the provider-neutral spawn journal and one registered
/// structured provider runtime.
pub(crate) struct RegisteredStructuredAgentSessionLauncher {
    runtime: Arc<dyn StructuredProviderRuntime>,
    conversations: Arc<AgentConversationApi<SqliteDomainStore>>,
}

impl RegisteredStructuredAgentSessionLauncher {
    pub(crate) fn new(
        runtime: Arc<dyn StructuredProviderRuntime>,
        conversations: Arc<AgentConversationApi<SqliteDomainStore>>,
    ) -> Self {
        Self {
            runtime,
            conversations,
        }
    }
}

impl StructuredAgentSessionLauncher for RegisteredStructuredAgentSessionLauncher {
    fn launch(&self, request: StructuredAgentLaunchRequest) -> StructuredLaunchFuture<'_> {
        Box::pin(async move {
            self.runtime
                .open(StructuredProviderOpenRequestV1 {
                    agent_id: request.agent_id,
                    execution_profile: request.execution_profile,
                    permission_mode: request.permission_mode,
                    model: request.model,
                    effort: request.effort,
                    provider_conversation_ref: request
                        .provider_conversation_ref
                        .as_option()
                        .map(str::to_string),
                })
                .await
                .map_err(|error| failure_with_detail(error.code, error.detail))
        })
    }

    fn start_turn(&self, request: StructuredAgentPromptRequest) -> StructuredPromptFuture<'_> {
        Box::pin(async move {
            self.conversations
                .start_turn_intent(
                    &AgentStartTurnIntentV1 {
                        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                        interaction_session_id: request.binding.interaction_session_id,
                        runtime: request.binding.runtime,
                        turn_id: request.turn_id,
                        client_message_id: request.client_message_id,
                        input: request.input,
                        requested_at_ms: request.requested_at_ms,
                    },
                    None,
                )
                .await
                .map_err(|error| match error {
                    crate::agent_conversation_api::AgentConversationApiErrorV1::ProviderFailed(
                        error,
                    ) if error.never_sent
                        || error.code.starts_with("cloud_")
                        || error.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
                    {
                        StructuredAgentLaunchFailure {
                            never_sent: error.never_sent,
                            ..failure_with_detail(cloud::named(&error.code), Some(error.detail))
                        }
                    }
                    _ => failure(error.code()),
                })
        })
    }
}

fn failure(code: impl Into<String>) -> StructuredAgentLaunchFailure {
    StructuredAgentLaunchFailure {
        code: code.into(),
        detail: None,
        never_sent: false,
    }
}

/// Provider evidence (a host's stderr tail may carry terminal escapes) is
/// reduced to the one bounded line a spawn receipt accepts.
fn failure_with_detail(
    code: impl Into<String>,
    detail: Option<String>,
) -> StructuredAgentLaunchFailure {
    let code = code.into();
    // Diagnostics already cleaned and bounded the line that the client quotes.
    let detail = if code == "cloud_start_refused" {
        detail.filter(|line| !line.is_empty())
    } else {
        detail.as_deref().and_then(bounded_detail)
    };
    StructuredAgentLaunchFailure {
        code,
        detail,
        never_sent: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_evidence_becomes_one_receipt_line() {
        let failure = failure_with_detail(
            "claude_conversation_host_attach_failed",
            Some(format!(
                "\u{1b}[31mboom\u{1b}[0m\nnext\u{2028}{}",
                "\u{fffd}".repeat(600)
            )),
        );
        let detail = failure.detail.unwrap();
        assert!(detail.starts_with("[31mboom [0m next "), "{detail}");
        assert!(detail.len() <= 1024);
        assert!(!detail.chars().any(char::is_control));
        assert_eq!(
            failure_with_detail("code", Some(" \n ".into())).detail,
            None
        );
    }
}
