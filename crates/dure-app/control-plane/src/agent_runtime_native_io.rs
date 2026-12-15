//! Native input and final responses use the selected runtime, independently of a GUI.
use super::*;
use agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use dure_app::{AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1};
use dure_provider_profile::transcript;
use hmux_client::{
    LocalSessionCatalog, ProviderConversationIdentitySeed, SessionFence, TerminalSurfaceAttachment,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    agent_id: AgentIdV1,
    expected_selection_revision: i64,
    expected_terminal_epoch: String,
    #[serde(default)]
    after: Option<Value>,
    #[serde(default)]
    text: Option<String>,
    /// `agent_runtime.native.answer`: the Host attention identity of the
    /// approval being answered, and the offered choice that answers it.
    #[serde(default)]
    attention_id: Option<String>,
    #[serde(default)]
    choice: Option<String>,
    /// With `approve_always`, the rule the card showed it saves: the Host's
    /// `AgentApprovalRequest::always`, which the answer must still have.
    #[serde(default)]
    always_rule: Option<String>,
}

/// Whether an answer names an attention and a choice, and "Always allow"
/// the rule it saves, as no other choice does.
fn names_an_answer(body: &Request) -> bool {
    let rule = body.always_rule.as_ref().map(|rule| {
        !rule.is_empty()
            && rule.len() <= hmux_session_protocol::AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES
    });
    body.attention_id.as_deref().is_some_and(|id| {
        !id.is_empty()
            && id.len() <= MAX_ATTENTION_ID_BYTES
            && id.bytes().all(|byte| byte.is_ascii_graphic())
    }) && match body
        .choice
        .as_deref()
        .and_then(hmux_client::AgentApprovalChoice::parse)
    {
        Some(hmux_client::AgentApprovalChoice::ApproveAlways) => rule == Some(true),
        Some(_) => rule.is_none(),
        None => false,
    }
}

/// The longest Host attention identity an answer may name.
const MAX_ATTENTION_ID_BYTES: usize = 256;
/// How long one answer may wait for the Host's receipt.
const ANSWER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) async fn dispatch(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    let body: Request = serde_json::from_value(request.body.clone())
        .map_err(|_| "agent_runtime_native_request_invalid")?;
    let input = request.operation == "agent_runtime.native.input";
    let answer = request.operation == "agent_runtime.native.answer";
    if body.schema_version != 1
        || body.expected_selection_revision < 1
        || !valid_token(&body.expected_terminal_epoch)
        || (input
            && (body.after.is_some()
                || body.text.as_ref().is_none_or(|text| {
                    text.is_empty() || text.len() > 64 * 1024 || text.contains('\0')
                })))
        || (!input && body.text.is_some())
        || (answer && (body.after.is_some() || !names_an_answer(&body)))
        || (!answer
            && (body.attention_id.is_some() || body.choice.is_some() || body.always_rule.is_some()))
    {
        return Err("agent_runtime_native_request_invalid".into());
    }
    let _guard = state.agent_operations.acquire(&body.agent_id).await;
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = read_locked(state, &body.agent_id).await?
    else {
        return Err("agent_runtime_native_changed".into());
    };
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = *authority else {
        return Err("agent_runtime_native_changed".into());
    };
    if selection.revision != body.expected_selection_revision
        || authority.terminal_epoch != body.expected_terminal_epoch
        || authority.binding.agent_id != body.agent_id
    {
        return Err("agent_runtime_native_changed".into());
    }
    if input {
        return send(state, &selection, &authority, body.text.as_deref().unwrap()).await;
    }
    if answer {
        return answer_approval(
            state,
            &selection,
            &authority,
            body.attention_id.unwrap(),
            body.choice
                .as_deref()
                .and_then(hmux_client::AgentApprovalChoice::parse)
                .unwrap(),
            body.always_rule,
        )
        .await;
    }
    read(state, &selection, &authority, body.after.as_ref()).await
}

fn authority_fence(
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<SessionFence, BackendDispatchError> {
    Ok(SessionFence {
        workspace_id: authority.runtime_workspace_id.clone(),
        session_id: authority.binding.session_id.clone(),
        runner_principal: authority.runner_principal.clone(),
        runner_instance: authority.runner_instance.clone(),
        channel_epoch: authority
            .channel_epoch
            .parse()
            .map_err(|_| "agent_runtime_native_changed")?,
        host_instance_id: authority.host_instance_id.clone(),
        terminal_epoch: authority.terminal_epoch.clone(),
    })
}

/// Answers the native agent's pending approval with one offered choice. The
/// Host writes the provider's keys only while that exact approval is pending
/// and no one has typed into the terminal since it was raised, so a card that
/// is already stale can never type into the provider. There is no retry.
/// "Always allow" goes only with the rule the card showed (`always_rule`),
/// which the Host keeps for the approval and checks on its screen.
async fn answer_approval(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    attention_id: String,
    choice: hmux_client::AgentApprovalChoice,
    always_rule: Option<String>,
) -> Result<Value, BackendDispatchError> {
    let keys = dure_provider_hooks::native_approval::native_approval_answer_keys(
        selection.provider_id.as_str(),
        choice.as_str(),
    )
    .ok_or("agent_runtime_native_answer_unsupported")?;
    let fence = authority_fence(authority)?;
    let root = state.hmux_identity.discovery_root.clone();
    tokio::task::spawn_blocking(move || {
        TerminalSurfaceAttachment::answer_local_approval(
            &LocalSessionCatalog::new(root),
            &fence,
            &attention_id,
            choice,
            always_rule.as_deref(),
            keys,
            ANSWER_TIMEOUT,
            // The desktop's own card, of this build, which shows the rule.
            |_| true,
        )
        .map_err(|error| {
            BackendDispatchError::from(match error.code() {
                "hmux_attention_response_changed" => "agent_runtime_native_answer_changed",
                "hmux_attention_response_unavailable" => "agent_runtime_native_answer_unavailable",
                code => code,
            })
        })
        .map(|_| {
            json!({ "schemaVersion": 1, "receipt": {
                "terminalEpoch": fence.terminal_epoch,
                "attentionId": attention_id,
                "state": "written_to_pty",
            } })
        })
    })
    .await
    .map_err(|_| "agent_runtime_native_answer_unconfirmed")?
}

async fn send(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    text: &str,
) -> Result<Value, BackendDispatchError> {
    let fence = authority_fence(authority)?;
    // The conversation this exact generation runs now: the Host's verified
    // identity (a first turn's, or a successor after Claude's `/clear`), or
    // the binding's while the Host reports none.
    let observed = query_hmux_for_runtime_transition(
        &state.hmux_identity,
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
        &authority_stop_fence(authority),
    )
    .await
    .map_err(|error| error.code())?;
    if observed.provider_id != selection.provider_id.as_str() {
        return Err("agent_runtime_native_changed".into());
    }
    let conversation =
        crate::agent_runtime_transition_apply::native_source_conversation(authority, &observed)
            .ok_or("agent_runtime_native_conversation_missing")?;
    let expected =
        ProviderConversationIdentitySeed::new(selection.provider_id.as_str(), &conversation)
            .map_err(|_| "agent_runtime_native_conversation_missing")?;
    // A provider whose prompt takes typed input during a turn is sent to while
    // it works, as typing in its terminal would; the Host still refuses while
    // a question, an approval or the person's unsent input is open.
    let accepts_input_while_working =
        dure_provider_adapter::native_provider_accepts_input_while_working(&selection.provider_id);
    let root = state.hmux_identity.discovery_root.clone();
    let text = text.to_owned();
    tokio::task::spawn_blocking(move || {
        let catalog = LocalSessionCatalog::new(root);
        let mut surface = TerminalSurfaceAttachment::connect_local_agent_prompt(&catalog, &fence)
            .map_err(|error| BackendDispatchError::from(error.code()))?;
        // Host admission and the single body+submit write share one transaction.
        // Raw PTY writes can be lost while a provider initializes its terminal.
        let delivery = surface.send_existing_agent_prompt_confirmed(
            text,
            &expected,
            accepts_input_while_working,
            std::time::Duration::from_secs(30),
        );
        // A write whose outcome is unknown may have reached the terminal:
        // the composer then holds it like a sent prompt instead of offering
        // to send it again.
        let result = delivery
            .map_err(|error| {
                BackendDispatchError::from(if error.delivery_state() == "unknown" {
                    "agent_runtime_native_input_unconfirmed"
                } else {
                    error.code()
                })
            })
            .map(|receipt| {
                json!({ "schemaVersion": 1, "receipt": {
                "terminalEpoch": receipt.terminal_epoch(),
                "state": "written_to_pty",
                "recordId": receipt.input().in_reply_to_record_id.to_string(),
                "admittedRevision": receipt
                    .admitted_agent_runtime_revision()
                    .map(|revision| revision.to_string()),
            } })
            });
        let _ = surface.detach();
        result
    })
    .await
    .map_err(|_| "agent_runtime_native_input_unconfirmed")?
}

async fn read(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    after: Option<&Value>,
) -> Result<Value, BackendDispatchError> {
    let observed = query_hmux_for_runtime_transition(
        &state.hmux_identity,
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
        &authority_stop_fence(authority),
    )
    .await
    .map_err(|error| error.code())?;
    if observed.provider_id != selection.provider_id.as_str() {
        return Err("agent_runtime_native_changed".into());
    }
    let conversation = observed
        .provider_conversation_identity
        .as_ref()
        .map(|identity| identity.conversation_id.as_str());
    let count = observed.turn_completed_count().unwrap_or(0);
    let cursor = json!({ "terminalEpoch": authority.terminal_epoch,
        "turnCompletedCount": count.to_string(), "conversationId": conversation });
    let mut final_response = None;
    // Read provider history only for a newly completed native turn. In
    // particular, switching from chat must not republish an older answer.
    if count > 0 && after != Some(&cursor) && observed.is_agent_quiescent() {
        if let Some(conversation) = conversation {
            final_response = native_final_response(state, selection, conversation).await?;
        }
    }
    Ok(json!({ "schemaVersion": 1, "cursor": cursor,
        "waiting": observed.is_agent_quiescent(), "exited": observed.is_exited_exact(),
        "finalResponse": final_response }))
}

/// The final response of a native conversation's newest completed turn, read
/// from the provider's own history under the Agent's credential profile.
pub(super) async fn native_final_response(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    conversation_id: &str,
) -> Result<Option<String>, BackendDispatchError> {
    let resolved = state
        .credential_profiles
        .resolve(&selection.provider_id, &selection.execution_profile)
        .await
        .map_err(|error| error.code())?;
    let provider = selection.provider_id.as_str().to_owned();
    let home = provider_credential_profile::provider_state_directory(
        &selection.provider_id,
        resolved.as_ref(),
    )
    .ok_or("agent_runtime_native_history_unavailable")?;
    let conversation = conversation_id.to_owned();
    tokio::task::spawn_blocking(move || {
        transcript::read_roots(
            &transcript::TranscriptRoots::in_state_directory(&home),
            &provider,
            &conversation,
        )
        .map(|transcript| transcript.final_response)
    })
    .await
    .map_err(|_| "agent_runtime_native_history_unavailable")?
    .map_err(|_| "agent_runtime_native_history_unavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(choice: &str, always_rule: Option<&str>) -> Request {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1,
            "agentId": "agent-1",
            "expectedSelectionRevision": 1,
            "expectedTerminalEpoch": "epoch-1",
            "attentionId": "attention-1",
            "choice": choice,
            "alwaysRule": always_rule,
        }))
        .unwrap()
    }

    #[test]
    fn always_allow_names_the_rule_it_saves_and_no_other_answer_does() {
        assert!(names_an_answer(&answer("approve", None)));
        assert!(names_an_answer(&answer("deny", None)));
        assert!(names_an_answer(&answer(
            "approve_always",
            Some("Bash(npm run *)")
        )));
        assert!(!names_an_answer(&answer("approve_always", None)));
        assert!(!names_an_answer(&answer("approve_always", Some(""))));
        assert!(!names_an_answer(&answer(
            "approve",
            Some("Bash(npm run *)")
        )));
        assert!(!names_an_answer(&answer("maybe", None)));
        let long = "x".repeat(hmux_session_protocol::AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES + 1);
        assert!(!names_an_answer(&answer("approve_always", Some(&long))));
    }
}
