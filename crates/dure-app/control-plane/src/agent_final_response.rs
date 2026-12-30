//! The newest answer an Agent gave, on the interface it runs on now. A
//! terminal Agent's answer is read from its provider's own history; a chat
//! Agent's from its committed conversation. The Message that tells a parent
//! what its child did and `agent_runtime.final_response.read`, which prints
//! the child's whole answer, both read it here, so they show the same answer.
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeSelectionV1, MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_conversation_outcome::{ConversationOutcome, completed_turn_behind};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::hmux_session_inspection::HmuxSessionInspection;
use crate::{
    BackendDispatchError, ServiceState, authority_stop_fence, query_hmux_for_runtime_transition,
};

pub(crate) mod turn;

pub(crate) const READ_OPERATION: &str = "agent_runtime.final_response.read";
/// The longest answer one read returns; the Agent's own record keeps the rest.
const MAX_READ_BYTES: usize = 192 * 1024;

/// Which interface an Agent runs on, which decides where its answers are kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AgentInterface {
    Terminal,
    Chat,
}

impl AgentInterface {
    pub(crate) fn of(authority: &AgentRuntimeBindingAuthorityV1) -> Self {
        match authority {
            AgentRuntimeBindingAuthorityV1::NativeCli { .. } => Self::Terminal,
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. } => Self::Chat,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Chat => "chat",
        }
    }
}

/// Where an answer is kept.
#[derive(Clone)]
pub(crate) enum AnswerSource {
    /// The newest answer in a terminal provider's own history of this
    /// conversation, read under the Agent's credential profile.
    Native {
        selection: Box<AgentRuntimeSelectionV1>,
        conversation: String,
    },
    /// An answer already read from a chat conversation.
    Timeline(String),
}

impl AnswerSource {
    /// The answer. History is a convenience: one that can't be read gives
    /// no answer rather than a failure.
    pub(crate) async fn read(&self, state: &ServiceState) -> Option<String> {
        match self {
            Self::Native {
                selection,
                conversation,
            } => crate::agent_runtime_native_io::native_final_response(
                state,
                selection,
                conversation,
            )
            .await
            .unwrap_or(None),
            Self::Timeline(answer) => Some(answer.clone()),
        }
    }
}

/// The Host's reading of a terminal Agent's exact Session, or `None` when
/// another provider runs in it now.
pub(crate) async fn inspect_terminal(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<Option<HmuxSessionInspection>, BackendDispatchError> {
    let inspection = query_hmux_for_runtime_transition(
        &state.hmux_identity,
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
        &authority_stop_fence(authority),
    )
    .await
    .map_err(|failure| BackendDispatchError::from(failure.code()))?;
    Ok((inspection.provider_id == selection.provider_id.as_str()).then_some(inspection))
}

/// Where a terminal Agent keeps its answers: its provider's history of the
/// conversation the Host says the Session runs, or of the one it was bound
/// to when the Host can't say.
pub(crate) fn terminal_source(
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    inspection: Option<&HmuxSessionInspection>,
) -> Option<AnswerSource> {
    let conversation = match inspection {
        Some(inspection) => {
            crate::agent_runtime_transition_apply::native_source_conversation(authority, inspection)
        }
        None => authority.binding.provider_conversation_id.clone(),
    }?;
    Some(AnswerSource::Native {
        selection: Box::new(selection.clone()),
        conversation,
    })
}

/// The newest finished turn's answer in a chat conversation's tail.
pub(crate) fn chat_answer(outcome: &ConversationOutcome) -> Option<AnswerSource> {
    outcome
        .turn_completed
        .as_ref()?
        .final_response
        .clone()
        .map(AnswerSource::Timeline)
}

/// At most `max_bytes` of `text`, cut on a character boundary, and whether
/// anything was cut.
pub(crate) fn cut(text: &str, max_bytes: usize) -> (&str, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadBody {
    schema_version: u16,
    agent_id: AgentIdV1,
}

/// `agent_runtime.final_response.read`: the Agent's newest answer, on a
/// running or a stopped runtime.
pub(crate) async fn read(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: ReadBody = serde_json::from_value(body.clone())
        .map_err(|_| BackendDispatchError::terminal("agent_final_response_request_invalid"))?;
    if body.schema_version != 1 {
        return Err(BackendDispatchError::terminal(
            "agent_final_response_request_invalid",
        ));
    }
    let observed = {
        let _guard = state.agent_operations.acquire(&body.agent_id).await;
        read_locked(state, &body.agent_id).await?
    };
    let (selection, authority, running) = match observed {
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => (*selection, *authority, true),
        AgentRuntimeObservedV1::Closed { close, .. } => {
            (close.intent.source, close.intent.source_authority, false)
        }
        AgentRuntimeObservedV1::Transitioning { .. } => {
            return Err("agent_final_response_runtime_changing".into());
        }
        AgentRuntimeObservedV1::Unmanaged => {
            return Err(BackendDispatchError::terminal(
                "agent_final_response_agent_not_found",
            ));
        }
    };
    let interface = AgentInterface::of(&authority);
    let source = match &authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            // A Session the Host no longer runs still has its history.
            let inspection = if running {
                inspect_terminal(state, &selection, authority)
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };
            terminal_source(&selection, authority, inspection.as_ref())
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            // A running turn can fill the entire tail with progress since the last answer.
            completed_turn_behind(&state.store, binding, MAX_AGENT_TIMELINE_PAGE_ITEMS_V1)
                .await
                .map_err(|_| BackendDispatchError::from("agent_final_response_unavailable"))?
                .and_then(|turn| turn.final_response)
                .map(AnswerSource::Timeline)
        }
    };
    let answer = match source {
        Some(source) => source.read(state).await,
        None => None,
    };
    let answer = answer.as_deref().map(|text| cut(text, MAX_READ_BYTES));
    Ok(json!({
        "schemaVersion": 1,
        "agentId": body.agent_id.as_str(),
        "interface": interface.as_str(),
        "response": answer.map(|(shown, _)| shown),
        "truncated": answer.is_some_and(|(_, truncated)| truncated),
    }))
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_stays_on_a_character_boundary() {
        assert_eq!(cut("Done.", 16), ("Done.", false));
        let text = "é".repeat(4);
        assert_eq!(cut(&text, 8), (text.as_str(), false));
        assert_eq!(cut(&text, 7), ("ééé", true));
        assert_eq!(cut(&text, 1), ("", true));
    }
}
