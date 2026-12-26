//! Native input and final responses use the selected runtime, independently of a GUI.
use super::*;
use agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use dure_app::{AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1};
use dure_hub_protocol::conversation::ConversationRefusal;
use dure_phone_hub::conversation::{second_look_at_refusal, takes_a_second_look};
use dure_provider_profile::transcript;
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateDescriptor, LocalSessionCatalog, ProgramStatusState,
    ProviderConversationIdentitySeed, SessionFence, SessionSelector, TerminalAgentPromptError,
    TerminalSurfaceAttachment,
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
    /// Sends the provider's queued-input immediate-delivery key (for example
    /// Antigravity's `Alt+M`) as one draft-guarded Host transaction while the
    /// agent is actively working.
    #[serde(default)]
    flush_queued_input: bool,
    retry_schedule_notice_revision: Option<i64>,
    /// An answer: the Host attention identity of the approval or question
    /// being answered.
    #[serde(default)]
    attention_id: Option<String>,
    /// `agent_runtime.native.answer`: the offered choice that answers the
    /// approval.
    #[serde(default)]
    choice: Option<String>,
    /// With `approve_always`, the rule the card showed it saves: the Host's
    /// `AgentApprovalRequest::always`, which the answer must still have.
    #[serde(default)]
    always_rule: Option<String>,
    /// `agent_runtime.native.answer_question`: the question the card showed,
    /// and the label of the option the person picked there.
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    option: Option<String>,
}

/// What a request to the native agent's terminal does.
#[derive(Clone, Copy)]
enum Operation {
    Read,
    Input,
    AnswerApproval,
    AnswerQuestion,
}

impl Operation {
    fn of(name: &str) -> Option<Self> {
        match name {
            "agent_runtime.native.read" => Some(Self::Read),
            "agent_runtime.native.input" => Some(Self::Input),
            "agent_runtime.native.answer" => Some(Self::AnswerApproval),
            "agent_runtime.native.answer_question" => Some(Self::AnswerQuestion),
            _ => None,
        }
    }
}

/// Whether `body` is well formed for `operation`: fenced to one selection
/// and terminal generation, with the fields that operation takes and none of
/// another's.
fn is_valid_request(operation: Operation, body: &Request) -> bool {
    let fenced = body.schema_version == 1
        && body.expected_selection_revision >= 1
        && valid_token(&body.expected_terminal_epoch);
    if let Some(revision) = body.retry_schedule_notice_revision {
        return fenced
            && revision > 0
            && matches!(operation, Operation::Input)
            && !body.flush_queued_input
            && body.text.is_none()
            && body.after.is_none()
            && body.attention_id.is_none()
            && body.choice.is_none()
            && body.always_rule.is_none()
            && body.question.is_none()
            && body.option.is_none();
    }
    if body.flush_queued_input {
        return fenced
            && matches!(operation, Operation::Input)
            && body.text.is_none()
            && body.after.is_none()
            && body.attention_id.is_none()
            && body.choice.is_none()
            && body.always_rule.is_none()
            && body.question.is_none()
            && body.option.is_none();
    }
    let picks_a_choice = body.choice.is_some() || body.always_rule.is_some();
    let picks_an_option = body.question.is_some() || body.option.is_some();
    let answers = |picks: bool| {
        body.after.is_none()
            && body.text.is_none()
            && body.attention_id.as_deref().is_some_and(is_attention_id)
            && picks
    };
    fenced
        && match operation {
            Operation::Read => {
                body.text.is_none()
                    && body.attention_id.is_none()
                    && !picks_a_choice
                    && !picks_an_option
            }
            Operation::Input => {
                body.after.is_none()
                    && body.text.as_ref().is_some_and(|text| {
                        !text.is_empty() && text.len() <= 64 * 1024 && !text.contains('\0')
                    })
                    && body.attention_id.is_none()
                    && !picks_a_choice
                    && !picks_an_option
            }
            Operation::AnswerApproval => answers(names_a_choice(body)) && !picks_an_option,
            Operation::AnswerQuestion => answers(names_an_option(body)) && !picks_a_choice,
        }
}

fn is_attention_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ATTENTION_ID_BYTES
        && id.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Whether an approval's answer names a choice, and "Always allow" the rule
/// it saves, as no other choice does.
fn names_a_choice(body: &Request) -> bool {
    let rule = body.always_rule.as_ref().map(|rule| {
        !rule.is_empty()
            && rule.len() <= hmux_session_protocol::AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES
    });
    match body
        .choice
        .as_deref()
        .and_then(hmux_client::AgentApprovalChoice::parse)
    {
        Some(hmux_client::AgentApprovalChoice::ApproveAlways) => rule == Some(true),
        Some(_) => rule.is_none(),
        None => false,
    }
}

/// Whether a question's answer names the question and the option, each a
/// text a question can have.
fn names_an_option(body: &Request) -> bool {
    [&body.question, &body.option].into_iter().all(|text| {
        text.as_deref().is_some_and(|text| {
            !text.trim().is_empty()
                && text.len() <= hmux_session_protocol::AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES
        })
    })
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
    let operation = Operation::of(&request.operation)
        .filter(|operation| is_valid_request(*operation, &body))
        .ok_or("agent_runtime_native_request_invalid")?;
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
    match operation {
        Operation::Read => read(state, &selection, &authority, body.after.as_ref()).await,
        Operation::Input => {
            if let Some(revision) = body.retry_schedule_notice_revision {
                agent_runtime_transition_apply::schedule_notice::retry(
                    state, &selection, &authority, revision,
                )
                .await
            } else if body.flush_queued_input {
                flush_queued_input(state, &selection, &authority).await
            } else {
                send(state, &selection, &authority, &body.text.unwrap()).await
            }
        }
        Operation::AnswerApproval => {
            answer_approval(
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
            .await
        }
        Operation::AnswerQuestion => {
            answer_question(
                state,
                &selection,
                &authority,
                body.attention_id.unwrap(),
                body.question.unwrap(),
                body.option.unwrap(),
            )
            .await
        }
    }
}

pub(crate) fn authority_fence(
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
    write_answer(
        state,
        authority,
        attention_id,
        move |catalog, fence, attention_id| {
            TerminalSurfaceAttachment::answer_local_approval(
                catalog,
                fence,
                attention_id,
                choice,
                always_rule.as_deref(),
                keys,
                ANSWER_TIMEOUT,
                // The desktop's own card, of this build, which shows the rule.
                |_| true,
            )
            .map(drop)
        },
    )
    .await
}

/// Answers the native agent's pending question by picking its option
/// `option`, as the card showed it under `question`. The Host writes that
/// option's key only while that exact question is pending, its dialog stands
/// whole and untouched on the terminal, and no one has typed into the
/// terminal since it was raised. There is no retry.
async fn answer_question(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    attention_id: String,
    question: String,
    option: String,
) -> Result<Value, BackendDispatchError> {
    let keys = dure_provider_hooks::native_question::native_question_option_keys(
        selection.provider_id.as_str(),
    )
    .ok_or("agent_runtime_native_answer_unsupported")?;
    write_answer(
        state,
        authority,
        attention_id,
        move |catalog, fence, attention_id| {
            TerminalSurfaceAttachment::answer_local_question(
                catalog,
                fence,
                attention_id,
                &question,
                &option,
                keys,
                ANSWER_TIMEOUT,
                // The desktop's own card.
                || true,
            )
            .map(drop)
        },
    )
    .await
}

/// Writes one answer to the attention `attention_id` names on the exact
/// terminal generation `authority` holds, with `write`, and says it reached
/// the terminal. Whatever the Host refuses is not written.
async fn write_answer(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    attention_id: String,
    write: impl FnOnce(
        &LocalSessionCatalog,
        &SessionFence,
        &str,
    ) -> Result<(), hmux_client::ClientError>
    + Send
    + 'static,
) -> Result<Value, BackendDispatchError> {
    let fence = authority_fence(authority)?;
    let root = state.hmux_identity.discovery_root.clone();
    tokio::task::spawn_blocking(move || {
        write(&LocalSessionCatalog::new(root), &fence, &attention_id)
            .map_err(|error| {
                BackendDispatchError::from(match error.code() {
                    "hmux_attention_response_changed" => "agent_runtime_native_answer_changed",
                    "hmux_attention_response_unavailable" => {
                        "agent_runtime_native_answer_unavailable"
                    }
                    "hmux_attention_response_not_admitted" => {
                        "agent_runtime_native_answer_unsupported"
                    }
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

/// Key binding that flushes a provider's queued mid-turn prompt into the
/// running turn immediately (protocol modifier bits: shift=1, alt=2, ctrl=4).
fn provider_flush_queued_input_key(provider_id: &str) -> Option<(&'static str, &'static str, u32)> {
    match provider_id {
        // Antigravity CLI (`agy`): Alt+M (`prompt.submit_alternate`) sends queued
        // mid-turn messages immediately instead of waiting for the turn to end.
        "antigravity" => Some(("m", "KeyM", 2)),
        _ => None,
    }
}

/// Only flush queued input while the Host attach seed proves the provider is
/// actively working with no attention or blocked program dialog open.
fn can_flush_queued_input_runtime(runtime: Option<&AgentRuntimeStateDescriptor>) -> bool {
    let Some(runtime) = runtime else {
        return false;
    };
    runtime.lifecycle == AgentRuntimeLifecycle::Running
        && runtime.activity == AgentRuntimeActivity::Working
        && runtime.attention == AgentRuntimeAttention::None
        && runtime
            .program_status
            .as_ref()
            .is_some_and(|status| status.state == ProgramStatusState::Working)
}

async fn flush_queued_input(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<Value, BackendDispatchError> {
    let Some((key, code, modifiers)) =
        provider_flush_queued_input_key(selection.provider_id.as_str())
    else {
        return Err("agent_runtime_native_flush_unsupported".into());
    };
    let fence = authority_fence(authority)?;
    let root = state.hmux_identity.discovery_root.clone();
    tokio::task::spawn_blocking(move || {
        let catalog = LocalSessionCatalog::new(root);
        let receipt = TerminalSurfaceAttachment::send_local_managed_guarded_key(
            &catalog,
            &fence,
            key,
            code,
            modifiers,
            std::time::Duration::from_secs(2),
            ANSWER_TIMEOUT,
            can_flush_queued_input_runtime,
        )
        .map_err(|error| {
            BackendDispatchError::from(match error.code() {
                "hmux_managed_key_not_admitted" => "agent_runtime_native_not_working",
                code => code,
            })
        })?;
        Ok(json!({ "schemaVersion": 1, "receipt": {
            "terminalEpoch": fence.terminal_epoch,
            "state": "written_to_pty",
            "recordId": receipt.in_reply_to_record_id.to_string(),
        } }))
    })
    .await
    .map_err(|_| "agent_runtime_native_input_unconfirmed")?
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
        let timeout = std::time::Duration::from_secs(30);
        let delivery = surface
            .send_existing_agent_prompt_confirmed(
                text.clone(),
                &expected,
                accepts_input_while_working,
                timeout,
            )
            .or_else(|refused| {
                TerminalSurfaceAttachment::send_local_agent_prompt_before_first_report(
                    &catalog, &fence, &expected, &text, refused, timeout,
                )
            });
        let result = delivery.map(|receipt| {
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
        result.map_err(|error| input_refusal(&catalog, &fence, &expected, &error))
    })
    .await
    .map_err(|_| "agent_runtime_native_input_unconfirmed")?
}

/// Why a send did not go through, as Chat says it. A write whose outcome is
/// unknown may have reached the terminal: the composer then holds it like a
/// sent prompt instead of offering to send it again. A refusal whose reason
/// the Host does not name is read from the session as it is after the
/// refusal, as the phone's prompts are (`second_look_at_refusal`).
fn input_refusal(
    catalog: &LocalSessionCatalog,
    fence: &SessionFence,
    expected: &ProviderConversationIdentitySeed,
    error: &TerminalAgentPromptError,
) -> BackendDispatchError {
    if error.delivery_state() == "unknown" {
        return "agent_runtime_native_input_unconfirmed".into();
    }
    if !takes_a_second_look(error) {
        return error.code().into();
    }
    let found = catalog
        .find(&SessionSelector::new(
            fence.session_id.as_str(),
            Some(fence.workspace_id.clone()),
        ))
        .ok()
        .and_then(|descriptor| {
            second_look_at_refusal(
                catalog,
                descriptor,
                error.code(),
                &fence.terminal_epoch,
                expected,
            )
            .code
        });
    refusal_found(error.code(), found)
}

/// The refusal `code` as Chat names it once its second look found `found`:
/// the agent's terminal or conversation changed, a question or an approval of
/// the agent's waits for the person, or neither. Anything else the look found
/// leaves the Host's own code. The sentence goes along for a window that
/// predates these codes.
fn refusal_found(code: &str, found: Option<ConversationRefusal>) -> BackendDispatchError {
    match found {
        Some(ConversationRefusal::IdentityChanged) => "agent_runtime_native_changed".into(),
        Some(ConversationRefusal::AttentionPending) => {
            BackendDispatchError::from("agent_runtime_native_attention_pending").with_message(
                "The agent is waiting for your answer to its request. Answer it, then send again.",
            )
        }
        Some(ConversationRefusal::NotIdle) => BackendDispatchError::from(
            "agent_runtime_native_not_idle",
        )
        .with_message("The agent isn't taking messages right now. Send it again in a moment."),
        _ => code.into(),
    }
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
    let roots = native_transcript_roots(state, selection).await?;
    let provider = selection.provider_id.as_str().to_owned();
    let conversation = conversation_id.to_owned();
    tokio::task::spawn_blocking(move || {
        transcript::read_roots(&roots, &provider, &conversation)
            .map(|transcript| transcript.final_response)
    })
    .await
    .map_err(|_| "agent_runtime_native_history_unavailable")?
    .map_err(|_| "agent_runtime_native_history_unavailable".into())
}

async fn native_transcript_roots(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
) -> Result<transcript::TranscriptRoots, BackendDispatchError> {
    // The Agent's own account, also after the person forgot it.
    let resolved = state
        .credential_profiles
        .resolve_bound(&selection.provider_id, &selection.execution_profile)
        .await
        .map_err(|error| error.code())?;
    let home = provider_credential_profile::provider_state_directory(
        &selection.provider_id,
        resolved.as_ref(),
    )
    .ok_or("agent_runtime_native_history_unavailable")?;
    Ok(transcript::TranscriptRoots::in_state_directory(&home))
}

pub(super) async fn native_final_turn(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    conversation_id: &str,
) -> Result<Option<transcript::final_turn::FinalTurn>, BackendDispatchError> {
    let roots = native_transcript_roots(state, selection).await?;
    let provider = selection.provider_id.as_str().to_owned();
    let conversation = conversation_id.to_owned();
    tokio::task::spawn_blocking(move || {
        transcript::final_turn::read(&roots, &provider, &conversation)
    })
    .await
    .map_err(|_| "agent_runtime_native_history_unavailable")?
    .map_err(|_| "agent_runtime_native_history_unavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a request with `fields` beside its fence is valid for
    /// `operation`.
    fn valid(operation: Operation, fields: Value) -> bool {
        let mut body = serde_json::json!({
            "schemaVersion": 1,
            "agentId": "agent-1",
            "expectedSelectionRevision": 1,
            "expectedTerminalEpoch": "epoch-1",
        });
        body.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        is_valid_request(operation, &serde_json::from_value(body).unwrap())
    }

    fn answer(choice: &str, always_rule: Option<&str>) -> bool {
        valid(
            Operation::AnswerApproval,
            serde_json::json!({
                "attentionId": "attention-1",
                "choice": choice,
                "alwaysRule": always_rule,
            }),
        )
    }

    #[test]
    fn always_allow_names_the_rule_it_saves_and_no_other_answer_does() {
        assert!(answer("approve", None));
        assert!(answer("deny", None));
        assert!(answer("approve_always", Some("Bash(npm run *)")));
        assert!(!answer("approve_always", None));
        assert!(!answer("approve_always", Some("")));
        assert!(!answer("approve", Some("Bash(npm run *)")));
        assert!(!answer("maybe", None));
        let long = "x".repeat(hmux_session_protocol::AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES + 1);
        assert!(!answer("approve_always", Some(&long)));
    }

    #[test]
    fn a_question_is_answered_with_its_text_and_one_option_and_nothing_else() {
        let pick = |fields: Value| valid(Operation::AnswerQuestion, fields);
        let picked = serde_json::json!({
            "attentionId": "attention-1",
            "question": "Which database?",
            "option": "SQLite",
        });
        assert!(pick(picked.clone()));
        let with = |field: &str, value: Value| {
            let mut fields = picked.clone();
            fields[field] = value;
            fields
        };
        let long = "x".repeat(hmux_session_protocol::AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES + 1);
        for fields in [
            with("option", Value::Null),
            with("option", " ".into()),
            with("question", "".into()),
            with("question", long.into()),
            with("attentionId", Value::Null),
            with("attentionId", "attention 1".into()),
            with("choice", "approve".into()),
            with("text", "SQLite".into()),
        ] {
            assert!(!pick(fields.clone()), "{fields}");
        }
        // Each operation takes its own fields alone.
        let approval = serde_json::json!({ "attentionId": "attention-1", "choice": "approve" });
        assert!(valid(Operation::AnswerApproval, approval.clone()));
        let mut both = approval;
        both["option"] = "SQLite".into();
        assert!(!valid(Operation::AnswerApproval, both));
        assert!(valid(Operation::Read, serde_json::json!({})));
        assert!(!valid(
            Operation::Read,
            serde_json::json!({ "question": "Which?" })
        ));
        assert!(valid(Operation::Input, serde_json::json!({ "text": "hi" })));
        assert!(!valid(
            Operation::Input,
            serde_json::json!({ "text": "hi", "option": "SQLite" })
        ));
        assert!(valid(
            Operation::Input,
            serde_json::json!({ "flushQueuedInput": true })
        ));
        for bad_flush in [
            serde_json::json!({ "flushQueuedInput": true, "text": "hi" }),
            serde_json::json!({ "flushQueuedInput": true, "retryScheduleNoticeRevision": 1 }),
            serde_json::json!({ "flushQueuedInput": true, "attentionId": "att-1" }),
        ] {
            assert!(!valid(Operation::Input, bad_flush.clone()), "{bad_flush}");
        }
        assert!(!valid(
            Operation::Read,
            serde_json::json!({ "flushQueuedInput": true })
        ));
    }

    #[test]
    fn flush_queued_input_matches_provider_key_and_requires_working_runtime() {
        assert_eq!(
            provider_flush_queued_input_key("antigravity"),
            Some(("m", "KeyM", 2))
        );
        assert_eq!(provider_flush_queued_input_key("claude"), None);
        assert_eq!(provider_flush_queued_input_key("codex"), None);

        let mut runtime = AgentRuntimeStateDescriptor {
            terminal_epoch: "epoch-1".into(),
            revision: "1".into(),
            observed_through_output_seq: "1".into(),
            turn_completed_count: "0".into(),
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            attention_id: None,
            source: hmux_client::AgentRuntimeStateSource::ProviderEvent,
            input_reason: None,
            background_work: false,
            scheduled_only: false,
            program_status: Some(Box::new(hmux_client::ProgramStatusProjection {
                state: ProgramStatusState::Working,
                blocked_kind: None,
                app: Some("antigravity".into()),
                message: None,
            })),
            approval_request: None,
            question_request: None,
            held_prompts: None,
            turn_failure: None,
            progress: None,
            startup_gate: None,
        };
        assert!(can_flush_queued_input_runtime(Some(&runtime)));
        assert!(!can_flush_queued_input_runtime(None));

        runtime.activity = AgentRuntimeActivity::Waiting;
        assert!(!can_flush_queued_input_runtime(Some(&runtime)));
        runtime.activity = AgentRuntimeActivity::Working;

        runtime.attention = AgentRuntimeAttention::ApprovalRequired;
        assert!(!can_flush_queued_input_runtime(Some(&runtime)));
        runtime.attention = AgentRuntimeAttention::None;

        runtime.program_status.as_mut().unwrap().state = ProgramStatusState::Blocked;
        assert!(!can_flush_queued_input_runtime(Some(&runtime)));
        runtime.program_status = None;
        assert!(!can_flush_queued_input_runtime(Some(&runtime)));
    }

    /// After a refusal the Host names no reason for, Chat names what its
    /// second look found: a changed terminal or conversation as before, a
    /// question or an approval waiting for the person, or neither. A window
    /// that predates the two new codes shows their sentence.
    #[test]
    fn a_refusal_is_named_by_what_the_second_look_found() {
        let named = |code: &str, found| {
            let error = refusal_found(code, found);
            (error.code, error.message)
        };
        let changed = "hmux_agent_prompt_runtime_changed";
        assert_eq!(
            named(changed, Some(ConversationRefusal::IdentityChanged)).0,
            "agent_runtime_native_changed"
        );
        assert_eq!(
            named(
                "hmux_agent_prompt_refused",
                Some(ConversationRefusal::IdentityChanged)
            )
            .0,
            "agent_runtime_native_changed"
        );
        assert_eq!(
            named(changed, Some(ConversationRefusal::AttentionPending)),
            (
                "agent_runtime_native_attention_pending".to_string(),
                "The agent is waiting for your answer to its request. Answer it, then send again."
                    .to_string()
            )
        );
        assert_eq!(
            named(changed, Some(ConversationRefusal::NotIdle)),
            (
                "agent_runtime_native_not_idle".to_string(),
                "The agent isn't taking messages right now. Send it again in a moment.".to_string()
            )
        );
        // A Host the look could not observe, or one that exited, leaves the
        // Host's own code.
        for found in [
            None,
            Some(ConversationRefusal::ProbeTimeout),
            Some(ConversationRefusal::Unavailable),
        ] {
            assert_eq!(named(changed, found).0, changed, "{found:?}");
        }
    }
}
