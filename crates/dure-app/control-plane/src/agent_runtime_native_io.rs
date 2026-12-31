//! Native input and final responses use the selected runtime, independently of a GUI.
use super::*;
use agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use dure_app::{AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1};
use dure_hub_protocol::conversation::ConversationRefusal;
use dure_phone_hub::conversation::{second_look_at_refusal, takes_a_second_look};
use dure_provider_profile::transcript;
use hmux_client::{
    LocalSessionCatalog, ProviderConversationIdentitySeed, SessionFence, SessionSelector,
    TerminalAgentPromptError, TerminalSurfaceAttachment,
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
    /// The sender reads `kept_in_inbox`. Without it, a text that would wait
    /// behind a handover is refused, and the sender still has it.
    #[serde(default)]
    keep_during_handover: bool,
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
    /// `agent_runtime.native.answer_questions`: one entry per question of the
    /// ask, each a text the person read or wrote and none a key.
    #[serde(default)]
    answers: Option<Vec<GivenAnswer>>,
}

/// The person's answer to one question.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GivenAnswer {
    question: String,
    labels: Vec<String>,
    #[serde(default)]
    own_words: Option<String>,
}

/// What a request to the native agent's terminal does.
#[derive(Clone, Copy)]
enum Operation {
    Read,
    Input,
    AnswerApproval,
    AnswerQuestion,
    AnswerQuestions,
}

impl Operation {
    fn of(name: &str) -> Option<Self> {
        match name {
            "agent_runtime.native.read" => Some(Self::Read),
            "agent_runtime.native.input" => Some(Self::Input),
            "agent_runtime.native.answer" => Some(Self::AnswerApproval),
            "agent_runtime.native.answer_question" => Some(Self::AnswerQuestion),
            "agent_runtime.native.answer_questions" => Some(Self::AnswerQuestions),
            _ => None,
        }
    }
}

/// Whether `name` is an operation [`dispatch`] answers.
pub(crate) fn takes(name: &str) -> bool {
    Operation::of(name).is_some()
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
            && body.text.is_none()
            && !body.keep_during_handover
            && body.after.is_none()
            && body.attention_id.is_none()
            && body.choice.is_none()
            && body.always_rule.is_none()
            && body.question.is_none()
            && body.option.is_none()
            && body.answers.is_none();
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
        && (!body.keep_during_handover || matches!(operation, Operation::Input))
        && body.answers.is_some() == matches!(operation, Operation::AnswerQuestions)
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
            Operation::AnswerQuestions => {
                // Whether they fit the question is the Host's to say, which holds it.
                answers(body.answers.as_ref().is_some_and(|given| !given.is_empty()))
                    && !picks_a_choice
                    && !picks_an_option
            }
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
pub(super) const ANSWER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) async fn dispatch(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    let body: Request = serde_json::from_value(request.body.clone())
        .map_err(|_| "agent_runtime_native_request_invalid")?;
    // Only serve_the_person passes a save request after verifying the app.
    // The ordinary operation list deliberately excludes this name.
    let remember = request.operation == resume_choice::ANSWER;
    let operation = Operation::of(&request.operation)
        .or(remember.then_some(Operation::AnswerQuestion))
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
        Operation::Input => match body.retry_schedule_notice_revision {
            Some(revision) => {
                agent_runtime_transition_apply::schedule_notice::retry(
                    state, &selection, &authority, revision,
                )
                .await
            }
            None => {
                let text = body.text.unwrap();
                if state
                    .store
                    .context_queues_input(&body.agent_id, &authority.binding.session_id)
                    .await
                    .map_err(|_| "agent_queue_store_failed")?
                {
                    if !body.keep_during_handover {
                        return Err(not_idle());
                    }
                    if let Some(kept) = crate::agent_compaction::handover::hold_input(
                        state, &selection, &authority, &text,
                    )
                    .await?
                    {
                        return Ok(kept);
                    }
                }
                send(state, &selection, &authority, &text, None).await
            }
        },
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
            let question = body.question.unwrap();
            let option = body.option.unwrap();
            let choice = hmux_client::ResumeChoice::from_answer(&question, &option);
            if remember != choice.is_some_and(|(_, keep)| keep) {
                return Err("agent_runtime_native_request_invalid".into());
            }
            let result = answer_question(
                state,
                &selection,
                &authority,
                body.attention_id.unwrap(),
                question,
                option,
                choice.map(|(choice, _)| choice),
            )
            .await?;
            if let Some((choice, true)) = choice {
                resume_choice::remember(state, choice)
                    .map_err(|_| "agent_runtime_native_answer_unconfirmed")?;
            }
            Ok(result)
        }
        Operation::AnswerQuestions => {
            answer_questions(
                state,
                &authority,
                body.attention_id.unwrap(),
                handed_over(body.answers.unwrap()),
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
            .map(|_| "written_to_pty")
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
    resume: Option<hmux_client::ResumeChoice>,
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
            if let Some(choice) = resume {
                TerminalSurfaceAttachment::answer_local_resume(
                    catalog,
                    fence,
                    attention_id,
                    choice,
                    ANSWER_TIMEOUT,
                    || true,
                )
            } else {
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
            }
            .map(|_| "written_to_pty")
        },
    )
    .await
}

/// Hands the person's answers to all questions of the pending ask to the Host,
/// for the provider's hook that waits for them: labels and own words, and no
/// key. The Host checks them against the question it holds and takes one set
/// per question, or refuses them with nothing sent. There is no retry.
async fn answer_questions(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    attention_id: String,
    answers: Vec<hmux_session_protocol::AgentQuestionAnswer>,
) -> Result<Value, BackendDispatchError> {
    write_answer(
        state,
        authority,
        attention_id,
        move |catalog, fence, attention_id| {
            TerminalSurfaceAttachment::hand_over_local_answers(
                catalog,
                fence,
                attention_id,
                &answers,
                ANSWER_TIMEOUT,
            )
            .map(|_| "handed_over")
        },
    )
    .await
}

fn handed_over(given: Vec<GivenAnswer>) -> Vec<hmux_session_protocol::AgentQuestionAnswer> {
    given
        .into_iter()
        .map(|answer| hmux_session_protocol::AgentQuestionAnswer {
            question: answer.question,
            labels: answer.labels,
            own_words: answer.own_words,
        })
        .collect()
}

/// Gives one answer to the attention `attention_id` names on the exact
/// terminal generation `authority` holds, with `write`, and says where it
/// went. Whatever the Host refuses is not written.
async fn write_answer(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    attention_id: String,
    write: impl FnOnce(
        &LocalSessionCatalog,
        &SessionFence,
        &str,
    ) -> Result<&'static str, hmux_client::ClientError>
    + Send
    + 'static,
) -> Result<Value, BackendDispatchError> {
    let fence = authority_fence(authority)?;
    let root = state.hmux_identity.discovery_root.clone();
    tokio::task::spawn_blocking(move || {
        write(&LocalSessionCatalog::new(root), &fence, &attention_id)
            .map_err(|error| answer_refusal(error.code()).into())
            .map(|answered| {
                json!({ "schemaVersion": 1, "receipt": {
                    "terminalEpoch": fence.terminal_epoch,
                    "attentionId": attention_id,
                    "state": answered,
                } })
            })
    })
    .await
    .map_err(|_| "agent_runtime_native_answer_unconfirmed")?
}

/// The Host's refusal `code` of an answer, as the card reads it.
fn answer_refusal(code: &str) -> &str {
    match code {
        "hmux_attention_response_changed" => "agent_runtime_native_answer_changed",
        "hmux_question_already_answered" => "agent_runtime_native_already_answered",
        "hmux_attention_response_unavailable" | "hmux_question_answers_not_taken" => {
            "agent_runtime_native_answer_unavailable"
        }
        "hmux_attention_response_not_admitted" => "agent_runtime_native_answer_unsupported",
        code => code,
    }
}

pub(crate) async fn send(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    text: &str,
    at_rest: Option<&str>,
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
    if at_rest.is_some_and(|id| id != conversation || !observed.is_agent_at_rest()) {
        return Err("agent_runtime_native_changed".into());
    }
    let expected =
        ProviderConversationIdentitySeed::new(selection.provider_id.as_str(), &conversation)
            .map_err(|_| "agent_runtime_native_conversation_missing")?;
    // A provider whose prompt takes typed input during a turn is sent to while
    // it works, as typing in its terminal would; the Host still refuses while
    // a question, an approval or the person's unsent input is open.
    let accepts_input_while_working = at_rest.is_none()
        && dure_provider_adapter::native_provider_accepts_input_while_working(
            &selection.provider_id,
        );
    let root = state.hmux_identity.discovery_root.clone();
    let text = text.to_owned();
    let result = tokio::task::spawn_blocking(move || {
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
    .map_err(|_| "agent_runtime_native_input_unconfirmed")??;
    state.resume_choices.sent(
        state,
        &authority.binding.agent_id,
        &authority.terminal_epoch,
    );
    Ok(result)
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
        Some(ConversationRefusal::NotIdle) => not_idle(),
        _ => code.into(),
    }
}

/// The agent takes no message now. The sender keeps the text.
pub(crate) fn not_idle() -> BackendDispatchError {
    BackendDispatchError::from("agent_runtime_native_not_idle")
        .with_message("The agent isn't taking messages right now. Send it again in a moment.")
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

pub(super) async fn native_transcript_roots(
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

/// Read the beginning, never a tail that could mistake a later prompt for
/// the first. Return its record offset so the turn reader can start at the
/// same prompt, past any commands that didn't start a turn.
pub(super) async fn native_initial_prompt(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> Option<(dure_app::AgentSpawnPromptDigestV1, u64)> {
    let roots = native_transcript_roots(state, selection).await.ok()?;
    let provider = selection.provider_id.clone();
    let conversation = conversation.to_owned();
    tokio::task::spawn_blocking(move || {
        let parse = transcript::turn_parser(provider.as_str())?;
        let path =
            transcript::newest_conversation_file(&roots, &[], provider.as_str(), &conversation)
                .ok()?;
        let prefix = transcript::bounded_prefix(&path, 512 * 1024)?;
        let mut asks_nothing = false;
        let mut offset = 0;
        for line in prefix.split_inclusive('\n') {
            let at = offset;
            offset += line.len() as u64;
            if line.trim().is_empty() {
                continue;
            }
            // An unreadable earlier record may itself have been the prompt.
            let record = serde_json::from_str(line).ok()?;
            asks_nothing |= transcript::claude_command_caveat(&record);
            if let Some((transcript::ConversationTurnRole::User, text)) = parse(&record) {
                // Such as `/model`: it starts no turn, so it isn't the first prompt.
                if std::mem::take(&mut asks_nothing) && text.starts_with('/') {
                    continue;
                }
                return Some((dure_app::AgentSpawnPromptDigestV1::sha256(text), at));
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

pub(super) async fn native_final_turns(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    conversation_id: &str,
    initial_prompt_at: Option<u64>,
    since: i64,
) -> Result<transcript::final_turn::ReplyHistory, BackendDispatchError> {
    let roots = native_transcript_roots(state, selection).await?;
    let provider = selection.provider_id.as_str().to_owned();
    let conversation = conversation_id.to_owned();
    // Antigravity's inputs keep their own reading (#1925): it can join
    // several typed messages into one, and only its latest turn is read.
    let typed = (provider != "antigravity")
        .then_some(dure_app::typed_work_message as transcript::final_turn::TypedMessage);
    tokio::task::spawn_blocking(move || {
        transcript::final_turn::read_since(
            &roots,
            &provider,
            &conversation,
            initial_prompt_at,
            typed,
            |at| {
                chrono::DateTime::parse_from_rfc3339(at)
                    .is_ok_and(|time| time.timestamp_millis() < since)
            },
        )
    })
    .await
    .map_err(|_| "agent_runtime_native_history_unavailable")?
    .map_err(|_| "agent_runtime_native_history_unavailable".into())
}

#[cfg(test)]
mod tests;
