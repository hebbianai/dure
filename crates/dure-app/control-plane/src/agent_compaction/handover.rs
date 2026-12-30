//! A context request has one queue position, one exact writing turn, and
//! one restart journal. Only the persisted answer authorizes that restart.
use super::*;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1 as Observed, read_locked};
use crate::first_prompt::FirstPrompt;
use crate::{agent_runtime_native_io as native, agent_runtime_transition_apply as transition};
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentInteractionBindingV1, AgentQueuedTurnStore,
    AgentRuntimeBindingAuthorityV1 as Authority, AgentRuntimeSelectionV1 as Selection,
    AgentRuntimeTransitionStateV1 as Stage, AgentRuntimeTransitionStore, AgentTurnEffectStateV1,
    WorkflowSessionGenerationV1,
};
use dure_app_sqlite::{ContextAction as Action, ContextStep as Step, UnconfirmedMessage};

pub(crate) const OPERATION: &str = "agent_runtime.reduce_context.v1";
const REQUEST: &str = "Write a concise handover for your next conversation. Include your goal, what is done, what is still open, what you changed and any script that still runs in the background. Include no secrets. Reply with only the handover, not a file. Do not ask questions.";
const STORE: &str = "agent_queue_store_failed";
type Result<T> = std::result::Result<T, BackendDispatchError>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ask {
    schema_version: u16,
    agent_id: AgentIdV1,
    action: String,
    episode: Option<String>,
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

#[cfg(test)]
tokio::task_local! {
    pub(crate) static TEST_CLOCK: i64;
}

fn clock() -> Result<i64> {
    #[cfg(test)]
    if let Ok(now) = TEST_CLOCK.try_with(|now| *now) {
        return Ok(now);
    }
    now_ms().map_err(|_| "backend_clock_invalid".into())
}

pub(super) fn episode(job: &Action) -> String {
    if matches!(job.step, Step::Uncertain(_)) {
        format!("{}-first", job.key)
    } else {
        job.key.clone()
    }
}

pub(super) fn phase(action: &Action) -> &'static str {
    match &action.step {
        Step::Waiting if !action.compact || action.waiting => "waiting",
        // The Host may hold the handover behind a question the new agent asks
        // at its start, for as long as nobody answers it.
        Step::Starting(_) if action.terminal.is_some() => "starting",
        Step::Uncertain(_) => "uncertain",
        Step::Failed(_) => "failed",
        _ if action.compact => "compacting",
        _ => "writing",
    }
}

fn status(action: &Action) -> Value {
    let mut value = json!({"state":phase(action)});
    if let Step::Failed(reason) = &action.step {
        value["reason"] = json!(reason);
    }
    value
}

pub(crate) async fn ask(state: &ServiceState, body: &Value) -> Result<Value> {
    request(state, body)
        .await
        .map_err(|error| match error.code.as_str() {
            STORE => error.with_message("Dure could not save the request. Try again."),
            "agent_runtime_transition_conflict" => {
                error.with_message("The agent is changing. Try again when it is ready.")
            }
            _ => error,
        })
}

async fn request(state: &ServiceState, body: &Value) -> Result<Value> {
    let Some(Ask {
        agent_id: id,
        action,
        episode: resend,
        ..
    }) = serde_json::from_value(body.clone()).ok().filter(|a: &Ask| {
        a.schema_version == 1
            && match a.action.as_str() {
                "handover" | "compact" => a.episode.is_none(),
                "resend" => a.episode.is_some(),
                _ => false,
            }
    })
    else {
        return Err(BackendDispatchError::terminal(
            "agent_runtime_transition_request_invalid",
        ));
    };
    let _guard = state.agent_operations.acquire(&id).await;
    request_locked(state, id, action, resend, None).await
}

pub(super) async fn request_locked(
    state: &ServiceState,
    id: AgentIdV1,
    action: String,
    resend: Option<String>,
    press: Option<String>,
) -> Result<Value> {
    let compact = action == "compact";
    if !state.is_mutation_authority() {
        return Err("agent_runtime_transition_conflict".into());
    }
    let mut kept = state.store.context_action(&id).await.map_err(|_| STORE)?;
    if let (Some(token), Some(job)) = (&resend, &mut kept)
        && let Some(at) = job.earlier.unconfirmed.iter().position(|m| &m.id == token)
    {
        send_again(state, job, at).await?;
        return Ok(json!({"schemaVersion":1,"agentId":id,"action":action,"state":"queued"}));
    }
    if kept.as_ref().is_some_and(|job| {
        !job.messages.is_empty() && matches!(job.step, Step::Draining | Step::Failed(_))
    }) {
        return Err("agent_runtime_transition_conflict".into());
    }
    if let Some(token) = resend {
        let Some(mut job) =
            kept.filter(|job| matches!(job.step, Step::Uncertain(_)) && episode(job) == token)
        else {
            return Err("agent_runtime_transition_conflict".into());
        };
        let queued = json!({"schemaVersion":1,"agentId":id,"action":action,"state":"queued"});
        if reconcile_prompt(state, &mut job).await? {
            return Ok(queued);
        }
        let Step::Uncertain(message) = &job.step else {
            // The Host already holds the only copy.
            return Ok(queued);
        };
        let Observed::Stable {
            selection,
            authority,
        } = read_locked(state, &id).await?
        else {
            return Err(unsupported());
        };
        let retry = format!("{}-resend", job.key);
        match *authority {
            Authority::StructuredProtocol { binding } => {
                let input = crate::agent_inbox::input_intent(&binding, retry, message.clone())?;
                state
                    .store
                    .enqueue_agent_turn(&input, None)
                    .await
                    .map_err(|_| STORE)?;
                state
                    .agent_conversations
                    .announce_queue_change(&binding.interaction_session_id)
                    .await;
            }
            Authority::NativeCli { authority } => {
                let now = terminal_place(state, &selection, &authority).await?;
                let mut sent = job.clone();
                sent.step = Step::Draining;
                // If its answer is lost too, it stays as a message that may
                // not have arrived.
                job = deliver(state, now, retry, message.clone(), None, &job, sent).await?;
            }
        }
        finish(state, &mut job, None).await?;
        return Ok(queued);
    }
    // The new request takes the row. What only the person may send stays in it.
    let unconfirmed = kept
        .as_mut()
        .filter(|a| matches!(a.step, Step::Failed(_) | Step::Draining))
        .map(|a| std::mem::take(&mut a.earlier.unconfirmed))
        .unwrap_or_default();
    let job = if let Some(job) =
        kept.filter(|a| !matches!(a.step, Step::Failed(_) | Step::Draining))
    {
        if job.compact != compact {
            return Err(
                BackendDispatchError::terminal("agent_context_busy").with_message(if job.compact {
                    "This agent is already compacting its conversation."
                } else if matches!(job.step, Step::Uncertain(_)) {
                    "Send or dismiss the saved handover first."
                } else {
                    "This agent is already writing a handover."
                }),
            );
        }
        job
    } else {
        // A phone's message on its way to the terminal arrives first.
        let _start = state.compactions.starts.acquire(&id).await;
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
        let now = clock()?;
        let mut job = Action {
            asked_at_ms: now,
            progress_at_ms: now,
            attempts: 0,
            waiting: false,
            agent: id.clone(),
            revision: selection.revision,
            conversation: String::new(),
            chat: None,
            terminal: None,
            key: match press {
                Some(key) => key,
                None => key(&action)?,
            },
            compact,
            earlier: dure_app_sqlite::ContextAside {
                unconfirmed,
                ..Default::default()
            },
            messages: Default::default(),
            step: Step::Waiting,
        };
        let input = match *authority {
            Authority::StructuredProtocol { binding } => {
                job.conversation = binding
                    .provider_conversation_ref
                    .clone()
                    .ok_or_else(unsupported)?;
                job.waiting = state
                    .structured_runtimes
                    .source_activity(&binding)
                    .await
                    .is_some_and(|a| a.busy_reason().is_some());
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
                job.waiting = !inspection.is_agent_at_rest();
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
        // Before the announcement, whose reads could outlast the asker.
        state.compactions.watch_action(&id, true);
        changed(state, &job).await;
        job
    };
    if !matches!(job.step, Step::Uncertain(_)) {
        state.compactions.watch_action(&id, true);
    }
    let mut value = status(&job);
    value["schemaVersion"] = json!(1);
    value["agentId"] = json!(id);
    value["episode"] = json!(episode(&job));
    value["action"] = json!(action);
    Ok(value)
}

pub(crate) fn prompt(action: &Action) -> String {
    if action.compact {
        COMMAND.into()
    } else {
        REQUEST.into()
    }
}

/// What the line above the message box says of an agent's row.
#[derive(Default)]
pub(super) struct Shown {
    pub(super) handover: Option<Value>,
    pub(super) messages: Option<Value>,
}

/// The messages this row still has: how many wait for their turn, and the
/// first of those that only the person may send again, with its text so that
/// they see which one it is. One being typed right now still waits.
fn messages(state: &ServiceState, job: &Action) -> Option<Value> {
    use crate::agent_inbox::Attempt;
    let mut waiting = job.messages.len();
    let mut unconfirmed = Vec::new();
    for message in &job.earlier.unconfirmed {
        match state.typed_messages.attempt(&message.id) {
            Attempt::Typing => waiting += 1,
            Attempt::Accepted => {}
            _ => unconfirmed.push(message),
        }
    }
    let mut shown = serde_json::Map::new();
    if waiting > 0 {
        shown.insert("waiting".into(), json!(waiting));
    }
    if let Some(first) = unconfirmed.first() {
        let reason = if first.elsewhere {
            "other_conversation"
        } else {
            "uncertain"
        };
        shown.insert(
            "unconfirmed".into(),
            json!({"count":unconfirmed.len(),"episode":first.id,"state":reason,"text":first.text}),
        );
    }
    (!shown.is_empty()).then(|| shown.into())
}

pub(super) async fn load(
    state: &ServiceState,
    id: &AgentIdV1,
    hide: Option<&str>,
) -> Result<Shown> {
    let Some(mut job) = state.store.context_action(id).await.map_err(|_| STORE)? else {
        return Ok(Shown::default());
    };
    let shows = |job: &Action| !job.compact && job.step != Step::Draining;
    let dismissed = |job: &Action| {
        job.earlier
            .unconfirmed
            .iter()
            .position(|m| Some(m.id.as_str()) == hide)
    };
    let mut ended = false;
    if dismissed(&job).is_some()
        || (shows(&job)
            && (hide == Some(episode(&job).as_str()) || matches!(job.step, Step::Uncertain(_))))
    {
        let _guard = state.agent_operations.acquire(id).await;
        let Some(current) = state.store.context_action(id).await.map_err(|_| STORE)? else {
            return Ok(Shown::default());
        };
        job = current;
        if let Some(at) = dismissed(&job) {
            job.earlier.unconfirmed.remove(at);
            if job.step == Step::Draining && !job.keeps_messages() {
                finish(state, &mut job, None).await?;
            } else {
                keep(state, &job).await?;
            }
        }
        if shows(&job) {
            if reconcile_prompt(state, &mut job).await? {
                ended = true;
            } else if hide == Some(episode(&job).as_str()) {
                ended = dismiss_locked(state, &mut job).await?;
            }
        }
    }
    // An app that shows no handover hides its line by `load.episode`, so
    // that one stays the measurement's.
    let handover = (!ended && shows(&job)).then(|| {
        let mut handover = status(&job);
        handover["episode"] = json!(episode(&job));
        handover
    });
    Ok(Shown {
        handover,
        messages: messages(state, &job),
    })
}

pub(super) async fn dismiss_locked(state: &ServiceState, job: &mut Action) -> Result<bool> {
    match job.step {
        Step::Waiting if job.chat.is_some() => {
            if !state
                .store
                .cancel_waiting_context_action(job)
                .await
                .map_err(|_| STORE)?
            {
                return Ok(false);
            }
            state
                .compactions
                .watch_action(&job.agent, !job.messages.is_empty());
            changed(state, job).await;
        }
        Step::Waiting | Step::Failed(_) | Step::Uncertain(_) => finish(state, job, None).await?,
        _ => return Ok(false),
    }
    Ok(true)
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
    // The conversation goes on, and the messages kept meanwhile are for it.
    // After a handover they are for the new one, which `drain` learns.
    if !job.messages.is_empty()
        && job.earlier.meant_for.is_none()
        && (failure.is_some()
            || job.compact
            || matches!(
                job.step,
                Step::Waiting | Step::Writing { .. } | Step::Failed(_)
            ))
    {
        job.earlier.meant_for = Some(job.conversation.clone());
    }
    if let Some(reason) = failure {
        job.step = Step::Failed(reason.to_owned());
        state
            .store
            .keep_context_action(job, None)
            .await
            .map_err(|_| STORE)?;
    }
    // The desktop does not display a compact result. Keep a failed phone
    // compact until dismissed, on the same inactive row as any failure.
    let clear = failure.is_none() || (job.compact && !job.key.starts_with("compact-phone-"));
    if job.keeps_messages() {
        if clear {
            job.step = Step::Draining;
            save(state, job).await?;
        } else {
            changed(state, job).await;
        }
        state
            .compactions
            .watch_action(&job.agent, !job.messages.is_empty());
        return Ok(());
    }
    if clear {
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

const IDLE_LIMIT_MS: i64 = 10 * 60_000;

async fn save(state: &ServiceState, job: &mut Action) -> Result<()> {
    job.progress_at_ms = clock()?;
    keep(state, job).await
}

/// A change of the messages alone, which must not reset the idle deadline.
async fn keep(state: &ServiceState, job: &Action) -> Result<()> {
    state
        .store
        .keep_context_action(job, None)
        .await
        .map_err(|_| STORE)?;
    changed(state, job).await;
    Ok(())
}

async fn uncertain(state: &ServiceState, job: &mut Action) -> Result<()> {
    let (Step::Starting(text) | Step::Ready(text)) = &job.step else {
        return Err("agent_runtime_transition_conflict".into());
    };
    job.step = Step::Uncertain(text.clone());
    save(state, job).await?;
    state.compactions.watch_action(
        &job.agent,
        job.terminal.is_some() && job.attempts > 0 || !job.messages.is_empty(),
    );
    Ok(())
}

// The Host can settle a first prompt after an earlier backend timed out
// or lost the receipt. Only the terminal we actually sent it to can say.
async fn reconcile_prompt(state: &ServiceState, job: &mut Action) -> Result<bool> {
    let Step::Uncertain(message) = &job.step else {
        return Ok(false);
    };
    if job.terminal.is_none() || job.attempts == 0 {
        return Ok(false);
    }
    let Ok(Observed::Stable {
        selection,
        authority,
    }) = read_locked(state, &job.agent).await
    else {
        return Ok(false);
    };
    let Authority::NativeCli { authority } = *authority else {
        return Ok(false);
    };
    if Some(&authority.binding.session_id) != job.terminal.as_ref() {
        return Ok(false);
    }
    let host = crate::agent_final_response::inspect_terminal(state, &selection, &authority)
        .await
        .ok()
        .flatten();
    match state
        .first_prompts
        .standing(&authority.terminal_epoch, host.as_ref())
    {
        FirstPrompt::Written => {
            finish(state, job, None).await?;
            return Ok(true);
        }
        FirstPrompt::Held => {
            job.step = Step::Starting(message.clone());
            job.waiting = true;
            save(state, job).await?;
            state.compactions.watch_action(&job.agent, true);
        }
        _ => {}
    }
    Ok(false)
}

// The regular at-rest tick observes running turns. Start a fresh idle
// interval when one ends, without writing a timestamp on every tick.
async fn waiting(state: &ServiceState, job: &mut Action, running: bool) -> Result<()> {
    if job.waiting != running {
        job.waiting = running;
        return save(state, job).await;
    }
    if running || clock()?.saturating_sub(job.progress_at_ms) < IDLE_LIMIT_MS {
        return Ok(());
    }
    if matches!(job.step, Step::Ready(_) | Step::Starting(_)) {
        return uncertain(state, job).await;
    }
    finish(state, job, Some("unconfirmed")).await
}

pub(crate) async fn advance(state: &ServiceState, id: &AgentIdV1) -> Result<()> {
    let _guard = state.agent_operations.acquire(id).await;
    let Some(mut job) = state.store.context_action(id).await.map_err(|_| STORE)? else {
        state.compactions.watch_action(id, false);
        return Ok(());
    };
    if matches!(job.step, Step::Uncertain(_)) && reconcile_prompt(state, &mut job).await? {
        return Ok(());
    }
    if matches!(
        job.step,
        Step::Draining | Step::Failed(_) | Step::Uncertain(_)
    ) {
        return drain(state, &mut job).await;
    }
    if matches!(job.step, Step::Ready(_) | Step::Starting(_)) {
        return successor(state, &mut job).await;
    }
    let Ok(observed) = read_locked(state, id).await else {
        return waiting(state, &mut job, false).await;
    };
    let Observed::Stable {
        selection,
        authority,
    } = observed
    else {
        return finish(state, &mut job, Some("changed")).await;
    };
    if selection.revision != job.revision || selection.provider_id.as_str() != "claude" {
        return finish(state, &mut job, Some("changed")).await;
    }
    let mut running = false;
    let answer = match *authority {
        Authority::StructuredProtocol { binding }
            if Some(&binding.interaction_session_id) == job.chat.as_ref()
                && binding.provider_conversation_ref.as_deref() == Some(&job.conversation) =>
        {
            let outcome = chat(state, &mut job, &binding)
                .await
                .unwrap_or(Outcome::Wait);
            if matches!(outcome, Outcome::Wait | Outcome::Answer(_)) {
                running = state
                    .structured_runtimes
                    .source_activity(&binding)
                    .await
                    .is_some_and(|a| a.busy_reason().is_some());
            }
            if running { Outcome::Wait } else { outcome }
        }
        Authority::NativeCli { authority }
            if Some(&authority.binding.session_id) == job.terminal.as_ref() =>
        {
            terminal(state, &mut job, &selection, &authority, &mut running)
                .await
                .unwrap_or(Outcome::Wait)
        }
        _ => Outcome::Failed("changed"),
    };
    match answer {
        Outcome::Wait => waiting(state, &mut job, running).await,
        Outcome::Failed(reason) => finish(state, &mut job, Some(reason)).await,
        Outcome::Compact => finish(state, &mut job, None).await,
        Outcome::Answer(text) => {
            job.step = Step::Ready(format!("{INTRO}{text}"));
            job.waiting = false;
            save(state, &mut job).await?;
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
/// What a terminal takes as one message.
const TYPED_LIMIT: usize = 32 * 1024;
const PERSON: &str = "Message from the person";
/// The handover with its opener, and once more under the title that
/// "Send it again" gives it.
const HANDOVER_LIMIT: usize = TYPED_LIMIT - INTRO.len() - PERSON.len() - 2;
/// Messages kept for a terminal without an inbox while a handover runs.
const KEPT_MESSAGES: usize = 20;

fn ends_in_question(text: &str) -> bool {
    let Some(last) = text.lines().rev().map(str::trim).find(|s| !s.is_empty()) else {
        return false;
    };
    let marker = last.split_whitespace().next().unwrap_or_default();
    let list = matches!(marker, "-" | "+" | "*" | "•")
        || marker
            .strip_suffix(['.', ')'])
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    !list && last.ends_with(['?', '？', '؟'])
}

fn answer(text: Option<String>) -> Outcome {
    match text {
        None => Outcome::Failed("empty"),
        Some(s) if s.trim().is_empty() => Outcome::Failed("empty"),
        // Checked before either kind of agent may leave its source conversation.
        Some(s) if s.len() > HANDOVER_LIMIT => Outcome::Failed("too_long"),
        Some(s) if ends_in_question(&s) => Outcome::Failed("question"),
        Some(s)
            if s.chars()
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
            save(state, job).await?;
        }
        return Ok(Outcome::Wait);
    }
    if page.latest_failure.is_some() {
        return Ok(Outcome::Failed("interrupted"));
    }
    let source = crate::agent_final_response::turn::Source::Chat(Box::new(binding.clone()));
    let completed = source.read(state, None, i64::MAX).await?.turns.pop();
    if completed.as_ref().is_some_and(|t| {
        t.inputs.len() > 1
            && t.inputs
                .iter()
                .any(|i| i.client_message_id.as_deref() == Some(&job.key))
    }) {
        return Ok(Outcome::Failed("interleaved"));
    }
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
    running: &mut bool,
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
        *running = host.agent_runtime_state.is_some();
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
        if !job.earlier.receipts.is_empty()
            && state
                .store
                .context_has_earlier(
                    &authority.binding.session_id,
                    &job.earlier,
                    crate::interaction_wake::RETRYABLE_WAKE_REASONS,
                    clock()? - crate::interaction_wake::WAKE_RETRY_WINDOW_MS,
                )
                .await
                .map_err(|_| STORE)?
        {
            return Ok(Outcome::Wait);
        }
        job.earlier.receipts.clear();
        let Ok(meta) = tokio::fs::metadata(path).await else {
            return Ok(Outcome::Failed("unconfirmed"));
        };
        // Persist before the non-transactional PTY write. Never retype an
        // uncertain request or accept an earlier answer after a crash.
        job.step = Step::Writing {
            turns: count,
            offset: meta.len(),
        };
        job.waiting = false;
        save(state, job).await?;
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
        return Ok(Outcome::Failed("interleaved"));
    }
    use dure_provider_profile::transcript::final_turn::{ClaudeReplyError, claude_reply_after};
    Ok(
        match tokio::task::spawn_blocking(move || claude_reply_after(&path, offset, &text)).await {
            Ok(Ok(turn)) => answer(turn.response),
            Ok(Err(ClaudeReplyError::Interleaved)) => Outcome::Failed("interleaved"),
            Ok(Err(ClaudeReplyError::Interrupted)) => Outcome::Failed("interrupted"),
            _ => Outcome::Failed("unconfirmed"),
        },
    )
}

async fn successor(state: &ServiceState, job: &mut Action) -> Result<()> {
    let journal = state
        .store
        .agent_runtime_transition_by_idempotency_key(&job.key)
        .await
        .map_err(|_| STORE)?;
    let Some(journal) = journal else {
        if matches!(job.step, Step::Starting(_)) {
            return uncertain(state, job).await;
        }
        // No admission means the source has not been stopped, even if
        // its selection cannot be read.
        if clock()?.saturating_sub(job.progress_at_ms) >= IDLE_LIMIT_MS {
            return finish(state, job, Some("unconfirmed")).await;
        }
        let current = read_locked(state, &job.agent).await?;
        if !matches!(current, Observed::Stable { selection, .. } if selection.revision == job.revision)
        {
            return finish(state, job, Some("changed")).await;
        }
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
    if !matches!(job.step, Step::Starting(_)) {
        job.progress_at_ms = job.progress_at_ms.max(journal.updated_at_ms);
    }
    match journal.state {
        Stage::SourceRetained => return finish(state, job, Some("changed")).await,
        Stage::Superseded if journal.target_failure.is_none() => {
            return finish(state, job, Some("changed")).await;
        }
        Stage::Superseded => return uncertain(state, job).await,
        Stage::Admitted => {
            if job.waiting || clock()?.saturating_sub(job.progress_at_ms) >= IDLE_LIMIT_MS {
                // A crash can separate the stop from SourceStopped. Only a
                // live source may be retained. Recovery owns every other case.
                let busy = match &journal.intent.source_authority {
                    Authority::StructuredProtocol { binding } => {
                        let Some(runtime) = state.structured_runtimes.resolve(&binding.provider_id)
                        else {
                            return Ok(());
                        };
                        if !matches!(
                            runtime.source_driver(binding).await,
                            Ok(crate::structured_provider_runtime::SourceDriver::Running)
                        ) {
                            return Ok(());
                        }
                        state
                            .structured_runtimes
                            .source_activity(binding)
                            .await
                            .map(|a| a.busy_reason().is_some())
                    }
                    Authority::NativeCli { authority } => {
                        crate::agent_final_response::inspect_terminal(
                            state,
                            &journal.intent.source,
                            authority,
                        )
                        .await
                        .ok()
                        .flatten()
                        .filter(|host| !host.is_exited_exact())
                        .map(|host| !host.is_agent_at_rest())
                    }
                };
                let Some(running) = busy else { return Ok(()) };
                if running || job.waiting {
                    return waiting(state, job, running).await;
                }
                // Retire the journal as well: it must never stop the source
                // on a later recovery pass after the answer was discarded.
                state
                    .store
                    .advance_agent_runtime_transition(
                        &dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
                            schema_version: 1,
                            operation_id: journal.intent.operation_id,
                            expected_journal_revision: journal.journal_revision,
                            advance: dure_app::AgentRuntimeTransitionAdvanceV1::source_retained(
                                None,
                            ),
                            advanced_at_ms: clock()?,
                        },
                    )
                    .await
                    .map_err(|_| STORE)?;
                return finish(state, job, Some("unconfirmed")).await;
            }
            return Ok(());
        }
        Stage::Committed => {}
        Stage::RepairRequired | Stage::SourceStopped | Stage::TargetStarted => {
            return waiting(state, job, false).await;
        }
    }
    // The first effect belongs to the agent. Another change may already
    // have replaced the committed runtime, including one kept for rest.
    let Ok(Observed::Stable {
        selection,
        authority,
    }) = read_locked(state, &job.agent).await
    else {
        return waiting(state, job, false).await;
    };
    match *authority {
        Authority::StructuredProtocol { binding } => start_chat(state, job, &binding).await,
        Authority::NativeCli { authority } => {
            start_terminal(
                state,
                job,
                &selection,
                &authority,
                &journal.intent.operation_id,
            )
            .await
        }
    }
}

async fn start_chat(
    state: &ServiceState,
    job: &mut Action,
    binding: &AgentInteractionBindingV1,
) -> Result<()> {
    if binding.provider_conversation_ref.as_ref() == Some(&job.conversation) {
        return finish(state, job, Some("changed")).await;
    }
    if job.chat.as_ref() != Some(&binding.interaction_session_id) {
        return uncertain(state, job).await;
    }
    let first_id = format!("{}-first", job.key);
    if let Step::Ready(message) = &job.step {
        let first = crate::agent_inbox::input_intent(binding, first_id, message.clone())?;
        job.step = Step::Starting(message.clone());
        job.progress_at_ms = clock()?;
        state
            .store
            .keep_context_action(job, Some(&first))
            .await
            .map_err(|_| STORE)?;
        changed(state, job).await;
        return Ok(());
    }
    let id = dure_app::AgentClientMessageIdV1::new(first_id).map_err(|_| STORE)?;
    match state
        .store
        .agent_input_effect(&binding.interaction_session_id, &id)
        .await
        .map_err(|_| STORE)?
        .map(|e| e.state)
    {
        Some(AgentTurnEffectStateV1::Accepted) => {}
        None | Some(AgentTurnEffectStateV1::Prepared) => {
            let running = state
                .structured_runtimes
                .source_activity(binding)
                .await
                .is_some_and(|a| a.busy_reason().is_some());
            return waiting(state, job, running).await;
        }
        // Even Failed can be a previous backend's unacknowledged
        // drain. Only the person may authorize another copy.
        _ => return uncertain(state, job).await,
    }

    finish(state, job, None).await
}

async fn start_terminal(
    state: &ServiceState,
    job: &mut Action,
    selection: &Selection,
    authority: &AgentCheckpointBindingAuthorityV1,
    operation: &dure_app::OperationIdV1,
) -> Result<()> {
    let Ok(Some(host)) =
        crate::agent_final_response::inspect_terminal(state, selection, authority).await
    else {
        return waiting(state, job, false).await;
    };
    // An older backend may have recovered the restart by resuming the source.
    if transition::native_source_conversation(authority, &host).as_ref() == Some(&job.conversation)
    {
        return finish(state, job, Some("changed")).await;
    }
    let started = matches!(job.step, Step::Starting(_));
    match host.first_prompt(&authority.terminal_epoch) {
        FirstPrompt::Written if started => {}
        _ if host.is_exited_exact() => return uncertain(state, job).await,
        // A startup dialog can stay open indefinitely. The Host still
        // owns the prompt, so later messages wait behind it.
        FirstPrompt::Held => return waiting(state, job, true).await,
        FirstPrompt::NotSaid if !started => {
            let Step::Ready(message) = &job.step else {
                return uncertain(state, job).await;
            };
            if job.attempts >= 3 {
                return uncertain(state, job).await;
            }
            let request = dure_app::WorkflowPromptDeliveryRequestV1 {
                runtime_kind_id: authority.binding.runtime_kind_id.clone(),
                delivery_idempotency_key: format!("transition-prompt:{operation}"),
                session: WorkflowSessionGenerationV1::from_checkpoint_authority(
                    authority,
                    &selection.provider_id,
                ),
                intent: dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent,
                handoff: message.clone(),
                start_wait: None,
            };
            // Journal the attempt before crossing the PTY boundary.
            // A restart without a receipt must never retype it.
            job.step = Step::Starting(message.clone());
            job.attempts += 1;
            save(state, job).await?;
            if let Err(failure) = state.workflow_prompt_deliverer.deliver(request).await {
                if failure.code == crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START {
                    return Ok(());
                }
                if failure.may_have_written || job.attempts >= 3 {
                    return uncertain(state, job).await;
                }
                if let Step::Starting(text) = &job.step {
                    job.step = Step::Ready(text.clone());
                }
                return save(state, job).await;
            }
        }
        _ => return uncertain(state, job).await,
    }
    finish(state, job, None).await
}

async fn terminal_inbox(
    state: &ServiceState,
    selection: &Selection,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> AgentInbox {
    let session =
        WorkflowSessionGenerationV1::from_checkpoint_authority(authority, &selection.provider_id);
    crate::agent_inbox::terminal_inbox(state, session).await
}

fn person_message(id: String, text: String) -> InboxMessage {
    InboxMessage {
        ids: InboxMessageIds {
            interaction_id: format!("message.{id}"),
            input_id: id,
        },
        title: PERSON.into(),
        markdown: text,
        from: None,
        hearing: Hearing::PersonsTurn,
        chat_notice: None,
    }
}

/// While these are held no action starts for the agents, and none of the
/// messages that waited is typed.
pub(crate) async fn hold_starts(
    state: &ServiceState,
    agents: &[AgentIdV1],
) -> Vec<tokio::sync::OwnedMutexGuard<()>> {
    state.compactions.starts.acquire_all(agents.to_vec()).await
}

/// Where an agent takes a message now.
struct Place {
    inbox: AgentInbox,
    /// The terminal or Chat, as the row names it.
    session: String,
    conversation: Option<String>,
    /// Whether it still runs the provider that handovers are for.
    same_provider: bool,
}

async fn terminal_place(
    state: &ServiceState,
    selection: &Selection,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<Place> {
    let host = crate::agent_final_response::inspect_terminal(state, selection, authority)
        .await
        .ok()
        .flatten();
    Ok(Place {
        inbox: terminal_inbox(state, selection, authority).await,
        session: authority.binding.session_id.clone(),
        conversation: host
            .and_then(|host| transition::native_source_conversation(authority, &host)),
        same_provider: selection.provider_id.as_str() == "claude",
    })
}

async fn place(state: &ServiceState, id: &AgentIdV1) -> Result<Option<Place>> {
    let Observed::Stable {
        selection,
        authority,
    } = read_locked(state, id).await?
    else {
        return Ok(None);
    };
    Ok(Some(match *authority {
        Authority::NativeCli { authority } => terminal_place(state, &selection, &authority).await?,
        Authority::StructuredProtocol { binding } => Place {
            session: binding.interaction_session_id.as_str().to_owned(),
            conversation: binding.provider_conversation_ref.clone(),
            same_provider: selection.provider_id.as_str() == "claude",
            inbox: AgentInbox::Conversation(binding),
        },
    }))
}

/// Whether messages for the conversation `meant` would reach another one in
/// the agent's place, which runs `runs`. `None` while nobody can say. A
/// conversation the person chose wins over the provider: they may send a
/// message to the one the agent goes on in after a move.
fn runs_elsewhere(
    meant: Option<&str>,
    runs: Option<&str>,
    same_provider: bool,
    got_handover: bool,
) -> Option<bool> {
    match (meant, runs) {
        (Some(meant), Some(runs)) if meant == runs => Some(false),
        _ if !same_provider => Some(true),
        (_, None) => None,
        (Some(_), Some(_)) => Some(true),
        // Nobody has seen the conversation yet. The terminal that got the
        // handover runs it, and no other one can be taken for it.
        (None, Some(_)) => Some(!got_handover),
    }
}

/// Lets the waiting messages go on only in the conversation they are for.
/// Answers whether that one runs here; `false` also while nobody can say.
/// Those for another conversation are set aside together, for the person to
/// send here or to dismiss (#4782).
fn settle_place(job: &mut Action, now: &Place) -> bool {
    let got_handover = Some(now.session.as_str())
        == job
            .terminal
            .as_deref()
            .or(job.chat.as_ref().map(|chat| chat.as_str()));
    let Some(elsewhere) = runs_elsewhere(
        job.meant_for(),
        now.conversation.as_deref(),
        now.same_provider,
        got_handover,
    ) else {
        return false;
    };
    if !elsewhere {
        job.earlier.meant_for.clone_from(&now.conversation);
        return true;
    }
    let conversation = job.meant_for().map(str::to_owned);
    for (id, text) in std::mem::take(&mut job.messages) {
        job.earlier.unconfirmed.push(UnconfirmedMessage {
            id,
            text,
            conversation: conversation.clone(),
            elsewhere: true,
        });
    }
    job.earlier.meant_for = None;
    false
}

const SENT_AGAIN: &str = "message-again";

/// The person sends one message again, into the conversation that runs now.
/// It goes before those that still wait, as they wrote it first, and after
/// others they sent again. The caller
/// holds the agent operation lock, so nothing types it now.
async fn send_again(state: &ServiceState, job: &mut Action, at: usize) -> Result<()> {
    let runs = matches!(
        job.step,
        Step::Waiting | Step::Writing { .. } | Step::Ready(_) | Step::Starting(_)
    );
    // During a handover it follows the handover, like any other message.
    if !runs {
        let now = place(state, &job.agent).await?.ok_or_else(unsupported)?;
        let Some(conversation) = now.conversation.clone() else {
            return Err("agent_runtime_transition_conflict".into());
        };
        let message = &mut job.earlier.unconfirmed[at];
        if !message.elsewhere
            && message
                .conversation
                .as_ref()
                .is_some_and(|c| *c != conversation)
        {
            // The line didn't say yet that another conversation would get it.
            message.elsewhere = true;
            keep(state, job).await?;
            return Err("agent_runtime_transition_conflict".into());
        }
        if !job.messages.is_empty() {
            settle_place(job, &now);
        }
        job.earlier.meant_for = Some(conversation);
    }
    let message = job.earlier.unconfirmed.remove(at);
    let after = job
        .messages
        .iter()
        .take_while(|(id, _)| id.starts_with(SENT_AGAIN))
        .count();
    // The old ID stands for the attempt that may have arrived.
    job.messages.insert(after, (key(SENT_AGAIN)?, message.text));
    keep(state, job).await?;
    state.compactions.watch_action(&job.agent, true);
    Ok(())
}

/// A Dispatch can accept the message now and rebind its wake. Without
/// one, keep the typed input in the same durable action, under the same
/// agent lock. `None` when nothing holds it back after all: those that waited
/// are for another conversation.
pub(crate) async fn hold_input(
    state: &ServiceState,
    selection: &Selection,
    authority: &AgentCheckpointBindingAuthorityV1,
    text: &str,
) -> Result<Option<Value>> {
    let mut job = state
        .store
        .context_action(&selection.agent_id)
        .await
        .map_err(|_| STORE)?
        .ok_or(STORE)?;
    let id = key("message")?;
    if !job.messages.is_empty()
        && matches!(
            job.step,
            Step::Draining | Step::Failed(_) | Step::Uncertain(_)
        )
    {
        let now = terminal_place(state, selection, authority).await?;
        settle_place(&mut job, &now);
        if job.messages.is_empty() {
            keep(state, &job).await?;
            return Ok(None);
        }
    }
    let inbox = terminal_inbox(state, selection, authority).await;
    // An inbox the agent got meanwhile must not take it past those that wait.
    if !job.messages.is_empty() || matches!(inbox, AgentInbox::Terminal(_)) {
        // One that can't be typed later would stop all those behind it.
        if job.messages.len() + job.earlier.unconfirmed.len() >= KEPT_MESSAGES
            || person_message(id.clone(), text.to_owned()).typed().len() > TYPED_LIMIT
        {
            return Err(native::not_idle());
        }
        job.messages.push_back((id, text.to_owned()));
        keep(state, &job).await?;
    } else {
        inbox
            .deliver(state, person_message(id, text.to_owned()))
            .await?;
    }
    Ok(Some(
        json!({"schemaVersion":1,"receipt":{"terminalEpoch":authority.terminal_epoch,"state":"kept_in_inbox"}}),
    ))
}

/// Hands one message to the agent and answers the row afterwards, which the
/// caller stores: `sent`, and beside it the message itself while nobody knows
/// that it arrived. The row says so before the first byte is typed, so a
/// backend that stops there leaves the message to the person. An inbox and a
/// Chat take a message once by its ID and need no such note.
async fn deliver(
    state: &ServiceState,
    now: Place,
    id: String,
    text: String,
    only: Option<&str>,
    before: &Action,
    sent: Action,
) -> Result<Action> {
    // From here the row counts it as sent, so another message to the terminal
    // that doesn't take the agent's own lock has to wait for this one.
    let _typing = state.compactions.starts.acquire(&before.agent).await;
    let mut unsure = sent.clone();
    let typed = matches!(now.inbox, AgentInbox::Terminal(_));
    if typed {
        unsure.earlier.unconfirmed.push(UnconfirmedMessage {
            id: id.clone(),
            text: text.clone(),
            conversation: now.conversation,
            elsewhere: false,
        });
    }
    let claim = crate::agent_inbox::Typing::Context {
        before,
        after: &unsure,
        conversation: only,
    };
    now.inbox
        .deliver_with(
            state,
            person_message(id.clone(), text),
            false,
            Some(claim),
            None,
        )
        .await?;
    let arrived = !typed || arrived(state, &id);
    Ok(if arrived { sent } else { unsure })
}

fn arrived(state: &ServiceState, id: &str) -> bool {
    state.typed_messages.attempt(id) == crate::agent_inbox::Attempt::Accepted
}

/// Drain in order only after releasing the fence. The existing at-rest
/// worker retries a refused head, including after a backend restart. One that
/// may have arrived holds back none of those behind it, as a handover doesn't
/// either: nobody may be there to answer, and most lost answers are of
/// messages that did arrive.
async fn drain(state: &ServiceState, job: &mut Action) -> Result<()> {
    // The store may have refused the row after the Host's answer.
    let before = job.earlier.unconfirmed.len();
    job.earlier.unconfirmed.retain(|m| !arrived(state, &m.id));
    let mut settled = job.earlier.unconfirmed.len() != before;
    if !job.messages.is_empty() {
        let Some(now) = place(state, &job.agent).await? else {
            return Ok(());
        };
        let known = job.earlier.meant_for.clone();
        if settle_place(job, &now) {
            // Remember the conversation even if the agent takes nothing yet.
            if known != job.earlier.meant_for {
                keep(state, job).await?;
            }
            let mut sent = job.clone();
            let (id, text) = sent.messages.pop_front().expect("nonempty queue");
            let only = job.earlier.meant_for.clone();
            *job = deliver(state, now, id, text, only.as_deref(), job, sent).await?;
        } else if !job.messages.is_empty() {
            return Ok(());
        }
        settled = true;
    }
    if job.step == Step::Draining && !job.keeps_messages() {
        return finish(state, job, None).await;
    }
    if settled {
        keep(state, job).await?;
    }
    if !job.messages.is_empty() {
        state.compactions.check_action(&job.agent);
        return Ok(());
    }
    if !matches!(job.step, Step::Uncertain(_)) || job.attempts == 0 {
        state.compactions.watch_action(&job.agent, false);
    }
    Ok(())
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn a_message_goes_only_where_it_is_meant_for_or_the_person_sends_it() {
    for (meant, runs, same_provider, got_handover, elsewhere) in [
        (Some("a"), Some("a"), true, false, Some(false)),
        (Some("a"), Some("b"), true, true, Some(true)),
        (Some("a"), None, true, true, None),
        (None, Some("a"), true, true, Some(false)),
        (None, Some("a"), true, false, Some(true)),
        // The agent moved to another provider, and the person then sent the
        // message into the conversation there.
        (Some("a"), Some("b"), false, true, Some(true)),
        (None, None, false, true, Some(true)),
        (Some("b"), Some("b"), false, false, Some(false)),
    ] {
        assert_eq!(
            runs_elsewhere(meant, runs, same_provider, got_handover),
            elsewhere,
            "{meant:?} {runs:?} {same_provider} {got_handover}"
        );
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn handover_must_fit_the_first_prompt_before_the_source_can_stop() {
    let fits = "a".repeat(HANDOVER_LIMIT);
    let again = person_message("again".into(), format!("{INTRO}{fits}"));
    assert_eq!(again.typed().len(), TYPED_LIMIT);
    assert_eq!(answer(Some(fits.clone())), Outcome::Answer(fits.clone()));
    assert_eq!(
        answer(Some(format!("{fits}x"))),
        Outcome::Failed("too_long")
    );
    assert_eq!(
        answer(Some("bad\u{1b}command".into())),
        Outcome::Failed("unconfirmed")
    );
    for text in [
        "Should I continue?\nPlease reply.",
        "Open tasks\n- Should X stay?",
        "1. What next？",
    ] {
        assert_eq!(answer(Some(text.into())), Outcome::Answer(text.into()));
    }
    assert_eq!(
        answer(Some("What next?\n ".into())),
        Outcome::Failed("question")
    );
}
