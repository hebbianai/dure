//! A context request has one queue position, one exact writing turn, and
//! one restart journal. Only the persisted answer authorizes that restart.
use super::*;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1 as Observed, read_locked};
use crate::{agent_runtime_native_io as native, agent_runtime_transition_apply as transition};
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentInteractionBindingV1,
    AgentRuntimeBindingAuthorityV1 as Authority, AgentRuntimeSelectionV1 as Selection,
    AgentRuntimeTransitionStateV1 as Stage, AgentRuntimeTransitionStore, AgentTurnEffectStateV1,
    WorkflowSessionGenerationV1,
};
use dure_app_sqlite::{ContextAction as Action, ContextStep as Step};

pub(crate) const OPERATION: &str = "agent_runtime.reduce_context.v1";
const REQUEST: &str = "Write a concise handover for your next conversation. Include your goal, what is done, what is still open and what you changed. Include no secrets. Reply with only the handover, not a file. Do not ask questions.";
const STORE: &str = "agent_queue_store_failed";
type Result<T> = std::result::Result<T, BackendDispatchError>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ask {
    schema_version: u16,
    agent_id: AgentIdV1,
    action: String,
}

fn unsupported() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_context_unsupported")
        .with_message("This command needs a running Claude agent on this computer.")
}

fn key(prefix: &str) -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "backend_entropy_unavailable")?;
    Ok(format!("{prefix}-{:032x}", u128::from_le_bytes(bytes)))
}

fn status(action: &Action) -> Value {
    match &action.step {
        Step::Waiting => json!({"state":"waiting"}),
        Step::Failed(reason) => json!({"state":"failed","reason":reason}),
        _ if action.compact => json!({"state":"compacting"}),
        _ => json!({"state":"writing"}),
    }
}

pub(crate) async fn ask(state: &ServiceState, body: &Value) -> Result<Value> {
    let Some(Ask {
        agent_id: id,
        action,
        ..
    }) = serde_json::from_value(body.clone()).ok().filter(|a: &Ask| {
        a.schema_version == 1 && matches!(a.action.as_str(), "handover" | "compact")
    })
    else {
        return Err(BackendDispatchError::terminal(
            "agent_runtime_transition_request_invalid",
        ));
    };
    let compact = action == "compact";
    let _guard = state.agent_operations.acquire(&id).await;
    if !state.is_mutation_authority() {
        return Err("agent_runtime_transition_conflict".into());
    }
    let kept = state.store.context_action(&id).await.map_err(|_| STORE)?;
    let job = if let Some(job) = kept.filter(|a| !matches!(a.step, Step::Failed(_))) {
        if job.compact != compact {
            return Err(BackendDispatchError::terminal("agent_context_busy"));
        }
        job
    } else {
        let Observed::Stable {
            selection,
            authority,
        } = read_locked(state, &id).await?
        else {
            return Err(unsupported());
        };
        if selection.provider_id.as_str() != "claude"
            || state
                .store
                .agent_runs_in_cloud(&id)
                .await
                .map_err(|_| STORE)?
        {
            return Err(unsupported());
        }
        let mut job = Action {
            agent: id.clone(),
            revision: selection.revision,
            conversation: String::new(),
            chat: None,
            terminal: None,
            key: key(&action)?,
            compact,
            earlier: Default::default(),
            step: Step::Waiting,
        };
        let input = match *authority {
            Authority::StructuredProtocol { binding } => {
                job.conversation = binding
                    .provider_conversation_ref
                    .clone()
                    .ok_or_else(unsupported)?;
                job.chat = Some(binding.interaction_session_id.clone());
                Some(crate::agent_inbox::input_intent(
                    &binding,
                    job.key.clone(),
                    prompt(&job),
                )?)
            }
            Authority::NativeCli { authority } => {
                let inspection =
                    crate::agent_final_response::inspect_terminal(state, &selection, &authority)
                        .await?
                        .filter(|i| !i.is_exited_exact())
                        .ok_or_else(unsupported)?;
                job.terminal = Some(authority.binding.session_id.clone());
                job.conversation = transition::native_source_conversation(&authority, &inspection)
                    .ok_or_else(unsupported)?;
                None
            }
        };
        state
            .store
            .keep_context_action(&job, input.as_ref())
            .await
            .map_err(|_| STORE)?;
        changed(state, &job).await;
        job
    };
    state.compactions.watch_action(&id, true);
    let mut value = status(&job);
    value["schemaVersion"] = json!(1);
    value["agentId"] = json!(id);
    value["action"] = json!(action);
    Ok(value)
}

pub(crate) fn prompt(action: &Action) -> String {
    if action.compact {
        COMMAND.into()
    } else {
        format!("{REQUEST} Request ID {}.", action.key)
    }
}

pub(super) async fn load(
    state: &ServiceState,
    id: &AgentIdV1,
    hide: Option<&str>,
) -> Result<Option<Value>> {
    let Some(job) = state.store.context_action(id).await.map_err(|_| STORE)? else {
        return Ok(None);
    };
    if job.compact {
        return Ok(None);
    }
    if matches!(job.step, Step::Failed(_)) && hide == Some(&job.key) {
        let _guard = state.agent_operations.acquire(id).await;
        if state.store.context_action(id).await.map_err(|_| STORE)? == Some(job) {
            state
                .store
                .finish_context_action(id)
                .await
                .map_err(|_| STORE)?;
            state.agent_runtime_changes.announce(id);
        }
        return Ok(None);
    }
    Ok(Some(
        json!({"episode":job.key,"handover":status(&job),"heldUpSeconds":0,
        "todayCompactionCount":0,"todayHeldUpSeconds":0,"untilMs":0}),
    ))
}

async fn changed(state: &ServiceState, job: &Action) {
    state.agent_runtime_changes.announce(&job.agent);
    if let Some(session) = &job.chat {
        state
            .agent_conversations
            .announce_queue_change(session)
            .await;
    }
}

async fn finish(state: &ServiceState, job: &mut Action, failure: Option<&str>) -> Result<()> {
    if let Some(reason) = failure.filter(|_| !job.compact) {
        job.step = Step::Failed(reason.to_owned());
        state
            .store
            .keep_context_action(job, None)
            .await
            .map_err(|_| STORE)?;
    } else {
        state
            .store
            .finish_context_action(&job.agent)
            .await
            .map_err(|_| STORE)?;
    }
    state.compactions.watch_action(&job.agent, false);
    changed(state, job).await;
    Ok(())
}

pub(crate) async fn advance(state: &ServiceState, id: &AgentIdV1) -> Result<()> {
    let _guard = state.agent_operations.acquire(id).await;
    let Some(mut job) = state.store.context_action(id).await.map_err(|_| STORE)? else {
        state.compactions.watch_action(id, false);
        return Ok(());
    };
    if matches!(job.step, Step::Failed(_)) {
        state.compactions.watch_action(id, false);
        return Ok(());
    }
    if matches!(job.step, Step::Ready(_) | Step::Starting) {
        return successor(state, &mut job).await;
    }
    let Observed::Stable {
        selection,
        authority,
    } = read_locked(state, id).await?
    else {
        return finish(state, &mut job, Some("changed")).await;
    };
    if selection.revision != job.revision || selection.provider_id.as_str() != "claude" {
        return finish(state, &mut job, Some("changed")).await;
    }
    let answer = match *authority {
        Authority::StructuredProtocol { binding }
            if Some(&binding.interaction_session_id) == job.chat.as_ref()
                && binding.provider_conversation_ref.as_deref() == Some(&job.conversation) =>
        {
            chat(state, &mut job, &binding).await?
        }
        Authority::NativeCli { authority }
            if Some(&authority.binding.session_id) == job.terminal.as_ref() =>
        {
            terminal(state, &mut job, &selection, &authority).await?
        }
        _ => Outcome::Failed("changed"),
    };
    match answer {
        Outcome::Wait => Ok(()),
        Outcome::Failed(reason) => finish(state, &mut job, Some(reason)).await,
        Outcome::Compact => finish(state, &mut job, None).await,
        Outcome::Answer(text) => {
            job.step = Step::Ready(format!("{INTRO}{text}"));
            state
                .store
                .keep_context_action(&job, None)
                .await
                .map_err(|_| STORE)?;
            successor(state, &mut job).await
        }
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Wait,
    Failed(&'static str),
    Compact,
    Answer(String),
}

const INTRO: &str = "This is the handover you wrote in your previous conversation.\n\n";

fn answer(text: Option<String>) -> Outcome {
    match text {
        None => Outcome::Failed("empty"),
        Some(s) if s.trim().is_empty() => Outcome::Failed("empty"),
        Some(s)
            if s.lines()
                .any(|line| line.trim_end().ends_with(['?', '？', '؟'])) =>
        {
            Outcome::Failed("question")
        }
        // Check the stricter terminal handoff bound, including the opener,
        // before either kind of agent may leave its source conversation.
        Some(s)
            if s.len() + INTRO.len() > 32 * 1024
                || s.chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t')) =>
        {
            Outcome::Failed("unconfirmed")
        }
        Some(s) => Outcome::Answer(s),
    }
}

async fn chat(
    state: &ServiceState,
    job: &mut Action,
    binding: &AgentInteractionBindingV1,
) -> Result<Outcome> {
    let input = crate::agent_inbox::input_intent(binding, job.key.clone(), prompt(job))?;
    let Some(effect) = state
        .store
        .agent_input_effect(&input.interaction_session_id, &input.client_message_id)
        .await
        .map_err(|_| STORE)?
    else {
        return Ok(
            if state
                .store
                .agent_input_withdrawn(&job.agent, &input.client_message_id)
                .await
                .map_err(|_| STORE)?
            {
                Outcome::Failed("interrupted")
            } else {
                Outcome::Wait
            },
        );
    };
    if effect.intent.turn_id != input.turn_id || effect.intent.input != input.input {
        return Ok(Outcome::Failed("unconfirmed"));
    }
    match effect.state {
        AgentTurnEffectStateV1::Prepared => return Ok(Outcome::Wait),
        AgentTurnEffectStateV1::Accepted => {}
        _ => return Ok(Outcome::Failed("interrupted")),
    }
    if job.compact {
        return Ok(Outcome::Compact);
    }
    let Some(page) = crate::agent_conversation_outcome::read_tail(&state.store, binding, 8)
        .await
        .map_err(|_| STORE)?
    else {
        return Ok(Outcome::Failed("changed"));
    };
    if !page.pending_requests.is_empty() {
        return Ok(Outcome::Failed("question"));
    }
    if page.active_turn.is_some() {
        if job.step == Step::Waiting {
            job.step = Step::Writing {
                turns: 0,
                offset: 0,
            };
            state
                .store
                .keep_context_action(job, None)
                .await
                .map_err(|_| STORE)?;
            state.agent_runtime_changes.announce(&job.agent);
        }
        return Ok(Outcome::Wait);
    }
    if page.latest_failure.is_some() {
        return Ok(Outcome::Failed("interrupted"));
    }
    let source = crate::agent_final_response::turn::Source::Chat(Box::new(binding.clone()));
    let completed = source.read(state, None, i64::MAX).await?.turns.pop();
    let Some(turn) = completed.filter(|t| {
        t.chat_turn_id.as_ref() == Some(&input.turn_id)
            && t.inputs_complete
            && t.inputs.len() == 1
            && t.inputs[0].taken
            && t.inputs[0].client_message_id.as_deref() == Some(&job.key)
    }) else {
        return Ok(Outcome::Failed("interrupted"));
    };
    Ok(answer(turn.response))
}

async fn terminal(
    state: &ServiceState,
    job: &mut Action,
    selection: &Selection,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<Outcome> {
    let Some(host) =
        crate::agent_final_response::inspect_terminal(state, selection, authority).await?
    else {
        return Ok(Outcome::Failed("changed"));
    };
    if host.is_exited_exact()
        || transition::native_source_conversation(authority, &host).as_ref()
            != Some(&job.conversation)
    {
        return Ok(Outcome::Failed("changed"));
    }
    let waiting = job.step == Step::Waiting;
    if !waiting {
        if host.awaits_person() {
            return Ok(Outcome::Failed("question"));
        }
        if host.last_turn_failure().is_some() {
            return Ok(Outcome::Failed("interrupted"));
        }
    }
    if !host.is_agent_at_rest() {
        return Ok(Outcome::Wait);
    }
    let Some(count) = host.turn_completed_count() else {
        return Ok(Outcome::Failed("unconfirmed"));
    };
    let roots = native::native_transcript_roots(state, selection).await?;
    let conversation = job.conversation.clone();
    let text = prompt(job);
    let path = tokio::task::spawn_blocking(move || {
        newest_conversation_file(&roots, &[], "claude", &conversation)
    })
    .await;
    let Ok(Ok(path)) = path else {
        return Ok(Outcome::Failed("unconfirmed"));
    };
    if waiting {
        if !job.earlier.is_empty()
            && state
                .store
                .context_has_earlier(&authority.binding.session_id, &job.earlier)
                .await
                .map_err(|_| STORE)?
        {
            return Ok(Outcome::Wait);
        }
        job.earlier.clear();
        let Ok(meta) = tokio::fs::metadata(path).await else {
            return Ok(Outcome::Failed("unconfirmed"));
        };
        // Persist before the non-transactional PTY write. Never retype an
        // uncertain request or accept an earlier answer after a crash.
        job.step = Step::Writing {
            turns: count,
            offset: meta.len(),
        };
        state
            .store
            .keep_context_action(job, None)
            .await
            .map_err(|_| STORE)?;
        state.agent_runtime_changes.announce(&job.agent);
        if native::send(state, selection, authority, &text, Some(&job.conversation))
            .await
            .is_err()
        {
            return Ok(Outcome::Failed("unconfirmed"));
        }
        state
            .compactions
            .writes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(job.agent.clone(), job.key.clone());
        return Ok(if job.compact {
            Outcome::Compact
        } else {
            Outcome::Wait
        });
    }
    let Step::Writing { turns, offset } = job.step else {
        return Ok(Outcome::Wait);
    };
    if count == turns {
        return Ok(
            if state
                .compactions
                .writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&job.agent)
                == Some(&job.key)
            {
                Outcome::Wait
            } else {
                Outcome::Failed("interrupted")
            },
        );
    }
    if count != turns + 1 {
        return Ok(Outcome::Failed("interrupted"));
    }
    let Ok(Some(turn)) = tokio::task::spawn_blocking(move || {
        dure_provider_profile::transcript::final_turn::claude_reply_after(&path, offset, &text)
    })
    .await
    else {
        return Ok(Outcome::Failed("unconfirmed"));
    };
    Ok(answer(turn.response))
}

async fn successor(state: &ServiceState, job: &mut Action) -> Result<()> {
    let journal = state
        .store
        .agent_runtime_transition_by_idempotency_key(&job.key)
        .await
        .map_err(|_| STORE)?;
    let Some(journal) = journal else {
        // The existing restart owner rechecks the exact source and takes
        // its idle-only stop. Its journal owns every effect from admission.
        let attempt = Box::pin(transition::deferred::handover_locked(state, job)).await;
        if attempt.is_err()
            && state
                .store
                .agent_runtime_transition_by_idempotency_key(&job.key)
                .await
                .map_err(|_| STORE)?
                .is_none()
        {
            return finish(state, job, Some("unconfirmed")).await;
        }
        state.compactions.runtime_changed(&job.agent);
        return Ok(());
    };
    match journal.state {
        Stage::SourceRetained | Stage::Superseded => {
            return finish(state, job, Some("changed")).await;
        }
        Stage::Committed => {}
        _ => return Ok(()),
    }
    let Observed::Stable {
        selection,
        authority,
    } = read_locked(state, &job.agent).await?
    else {
        return Ok(());
    };
    if selection.selected_by_operation_id.as_ref() != Some(&journal.intent.operation_id)
        || selection.revision != job.revision + 1
        || !journal.intent.keeps_source_login()
    {
        return finish(state, job, Some("changed")).await;
    }
    match *authority {
        Authority::StructuredProtocol { binding } => {
            if job.chat.as_ref() != Some(&binding.interaction_session_id) {
                return Ok(());
            }
            if let Step::Ready(message) = &job.step {
                let first = crate::agent_inbox::input_intent(
                    &binding,
                    format!("{}-first", job.key),
                    message.clone(),
                )?;
                job.step = Step::Starting;
                state
                    .store
                    .keep_context_action(job, Some(&first))
                    .await
                    .map_err(|_| STORE)?;
                changed(state, job).await;
                return Ok(());
            }
            let id = dure_app::AgentClientMessageIdV1::new(format!("{}-first", job.key))
                .map_err(|_| STORE)?;
            if !state
                .store
                .agent_input_effect(&binding.interaction_session_id, &id)
                .await
                .map_err(|_| STORE)?
                .is_some_and(|effect| effect.state == AgentTurnEffectStateV1::Accepted)
            {
                return Ok(());
            }
        }
        Authority::NativeCli { authority } => {
            use crate::first_prompt::FirstPrompt;
            let Some(host) =
                crate::agent_final_response::inspect_terminal(state, &selection, &authority)
                    .await?
            else {
                return Ok(());
            };
            let Step::Ready(message) = &job.step else {
                return Ok(());
            };
            match host.first_prompt(&authority.terminal_epoch) {
                FirstPrompt::Written => {}
                FirstPrompt::Held | FirstPrompt::Unknown => return Ok(()),
                FirstPrompt::NotSaid | FirstPrompt::LetGo(_) => {
                    let request = dure_app::WorkflowPromptDeliveryRequestV1 {
                        runtime_kind_id: authority.binding.runtime_kind_id.clone(),
                        delivery_idempotency_key: format!(
                            "transition-prompt:{}",
                            journal.intent.operation_id
                        ),
                        session: WorkflowSessionGenerationV1::from_checkpoint_authority(
                            &authority,
                            &selection.provider_id,
                        ),
                        intent: dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent,
                        handoff: message.clone(),
                        start_wait: None,
                    };
                    if state
                        .workflow_prompt_deliverer
                        .deliver(request)
                        .await
                        .is_err()
                    {
                        return Ok(());
                    }
                }
            }
        }
    }
    finish(state, job, None).await
}

/// Direct terminal input takes the same durable inbox route as a Work
/// message. Its wake follows the transition's session rebind.
pub(crate) async fn hold_input(
    state: &ServiceState,
    selection: &Selection,
    authority: &AgentCheckpointBindingAuthorityV1,
    text: String,
) -> Result<Value> {
    let session =
        WorkflowSessionGenerationV1::from_checkpoint_authority(authority, &selection.provider_id);
    let id = key("message")?;
    AgentInbox::Session(session)
        .deliver(
            state,
            InboxMessage {
                ids: InboxMessageIds {
                    interaction_id: format!("message.{id}"),
                    input_id: id,
                },
                title: "Message from the person".into(),
                markdown: text,
                from: None,
                hearing: Hearing::PersonsTurn,
                chat_notice: None,
            },
        )
        .await?;
    Ok(
        json!({"schemaVersion":1,"receipt":{"terminalEpoch":authority.terminal_epoch,"state":"kept_in_inbox"}}),
    )
}

#[test]
fn handover_must_fit_the_first_prompt_before_the_source_can_stop() {
    for text in ["a".repeat(32 * 1024), "bad\u{1b}command".into()] {
        assert!(matches!(answer(Some(text)), Outcome::Failed("unconfirmed")));
    }
    assert_eq!(
        answer(Some("Should I continue?\nPlease reply.".into())),
        Outcome::Failed("question")
    );
}
