//! What a Session listing says about a row a Chat runtime runs in. A Chat
//! runtime's provider runs inside a managed Hmux Session, but the Host of
//! that Session is never told when a turn starts or ends: the runtime's
//! committed conversation is the one authority for what its Agent is doing
//! (`agent_conversation_outcome`). So `sessions.list` and `sessions.show` add
//! to each live row a Chat runtime runs in that runtime's Agent, the name this
//! backend records for it, the account it runs on, and its state as the app
//! reads it (`agent_conversation_activity`), with the background work its
//! provider reports, as a Host reports it (`AgentActivityV1::add_background_work`).
//! Clients that predate the field ignore it.

use std::sync::{Arc, Mutex};

use dure_app::{
    AgentClientMessageIdV1, AgentExecutionProfileV1, AgentInteractionBindingV1,
    AgentQueuedInputWaitV1, AgentQueuedTurnStore as _, DomainStore as _, ProviderIdV1,
    WorkflowSessionGenerationV1,
};
use serde::Serialize;
use serde_json::Value;

use tokio::time::Instant;

use crate::agent_conversation_activity::{AgentActivityV1, observe_with};
use crate::agent_conversation_outcome::{ConversationAttention, read_tail};
use crate::limit_stop::chat_reading;
use crate::runtime_login_failures::wire_reason_code;
use crate::structured_provider_runtime::BACKGROUND_WORK_READ;
use crate::{ServiceState, now_ms};

/// The row field that carries it.
const FIELD: &str = "chatRuntime";
/// What the rows of one answer may add in all, so a page Hmux filled to the
/// catalog bound still fits what clients read of a listing (that bound and
/// 128 KiB more). A row adds a few hundred bytes; rows past it carry none.
const MAX_ADDED_BYTES: usize = 96 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QueuedInputs {
    #[serde(flatten)]
    wait: AgentQueuedInputWaitV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    turn_completed_while_waiting: Option<bool>,
}

/// Private to one runtime registration. The queue position and request
/// time can both be reused, so compare the actual first eligible input.
#[derive(Default)]
pub(crate) struct QueueWait(Mutex<Option<Observation>>);

struct Observation {
    session: WorkflowSessionGenerationV1,
    first: AgentClientMessageIdV1,
    since_ms: i64,
    through: i64,
    completed: i64,
    finished: bool,
}

impl QueueWait {
    fn update(&self, current: Option<Observation>, now: i64) -> bool {
        let Ok(mut last) = self.0.lock() else {
            return false;
        };
        let Some(mut current) = current.filter(|o| {
            o.since_ms > 0 && o.since_ms <= now && (0..=o.through).contains(&o.completed)
        }) else {
            *last = None;
            return false;
        };
        if let Some(previous) = last.as_ref() {
            // Concurrent listings can finish out of order.
            if current.through < previous.through || current.completed < previous.completed {
                return false;
            }
            if current.session == previous.session
                && current.first == previous.first
                && current.since_ms == previous.since_ms
            {
                // A later completion must also be beyond the earlier queue snapshot.
                current.finished = previous.finished || current.completed > previous.through;
            }
        }
        let show = current.finished && now - current.since_ms >= 15 * 60_000;
        *last = Some(current);
        show
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionChatRuntimeV1 {
    #[serde(skip_serializing_if = "Option::is_none")]
    compacting_since_ms: Option<u64>,
    #[serde(flatten)]
    activity: AgentActivityV1,
    /// The Agent's name as this backend records it: its Run's name, or the
    /// one the app registered. A listing names the Agent by it, as it names
    /// a terminal Run (#2003). Absent when the record cannot be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// The account the runtime was started on.
    execution_profile: AgentExecutionProfileV1,
    /// The messages that wait in its conversation's queue. Absent when none
    /// does, and when the store cannot say (#4189).
    #[serde(skip_serializing_if = "Option::is_none")]
    queued_inputs: Option<QueuedInputs>,
    /// Why its last turn failed, while it waits on that error, as a terminal
    /// row's Host names it (#2672).
    #[serde(skip_serializing_if = "Option::is_none")]
    turn_failure: Option<&'static str>,
    /// When the limit that failure stopped at resets, if anything says and
    /// recovery is not about to continue the Agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    limit_resets_at_ms: Option<i64>,
    /// Beside that reset, the model or group of models whose limit it is, as
    /// the provider names it (#4621). Absent for a limit of every model, and
    /// when that name can't be shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    limit_models: Option<String>,
    /// The runtime's code for the own login its runtime could not be
    /// reattached on, while it waits on that error (#2662): one of the codes
    /// a Resume refused for that login names as its `reasonCode`. A reader
    /// that doesn't know it, or the code, reads the error as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason_code: Option<String>,
    /// Beside that code, the check of the account's folder the login failed,
    /// if one did: one of a closed list the clients word, so a listing says
    /// what to fix rather than that the folder is missing. A reader that
    /// doesn't know it reads the code as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason_check: Option<&'static str>,
}

/// Adds the Chat runtime that runs in each row, where one does: also one
/// this backend has not attached yet, as after a restart
/// (`StructuredProviderRuntimeRegistry::hosted_bindings`).
pub(crate) async fn attach(state: &ServiceState, rows: &mut [Value]) {
    let (indices, sessions): (Vec<usize>, Vec<WorkflowSessionGenerationV1>) = rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| Some((index, live_generation(row)?)))
        .unzip();
    let bindings = state
        .structured_runtimes
        .hosted_bindings(&state.store, &sessions)
        .await;
    // Read at once for all the rows.
    let conversations: Vec<_> = bindings
        .iter()
        .flatten()
        .map(|binding| binding.interaction_session_id.clone())
        .collect();
    let mut waits = state
        .store
        .queued_input_waits(&conversations)
        .await
        .unwrap_or_default();
    let mut added = 0;
    // One answer waits on its rows' providers for one read's time in all; a
    // row whose provider hasn't answered by then leaves the fact out.
    let deadline = Instant::now() + BACKGROUND_WORK_READ;
    for ((index, session), binding) in indices.into_iter().zip(sessions).zip(bindings) {
        let Some(binding) = binding else {
            continue;
        };
        let queued = waits.remove(&binding.interaction_session_id);
        let Some(chat) = chat_runtime(state, session, binding, queued, deadline).await else {
            continue;
        };
        added += chat.to_string().len();
        if added > MAX_ADDED_BYTES {
            return;
        }
        rows[index][FIELD] = chat;
    }
}

async fn chat_runtime(
    state: &ServiceState,
    session: WorkflowSessionGenerationV1,
    binding: AgentInteractionBindingV1,
    queued_inputs: Option<AgentQueuedInputWaitV1>,
    deadline: Instant,
) -> Option<Value> {
    let runtimes = &state.agent_conversation_runtimes;
    let prior = runtimes.queue_wait(&binding);
    let mut head = None;
    let observed = observe_with(&state.store, runtimes, &binding.agent_id, false, |page| {
        // The listing batch and activity page are separate reads. Require
        // agreement on the binding and as much of the count as the page shows.
        let inputs = &page.queued_inputs;
        let len = inputs.inputs.len() as i64;
        if page.binding.same_runtime_authority(&binding)
            && page.recovery.is_none()
            && page.latest_failure.is_none()
            && let Some(wait) = queued_inputs
            && let Some(first) = inputs.inputs.first()
            && (wait.count == len && inputs.next_after.is_none()
                || wait.count > len && inputs.next_after.is_some())
        {
            head = Some((
                first.client_message_id.clone(),
                page.final_cursor.sequence,
                wait.since_ms,
            ));
        }
    })
    .await
    .ok()
    .flatten();
    let current = head.and_then(|(first, through, since_ms)| {
        let activity = observed.as_ref()?;
        if activity.activity != "working" || activity.attention != "none" {
            return None;
        }
        Some(Observation {
            session,
            first,
            since_ms,
            through,
            completed: activity.turn_completed_sequence.parse().ok()?,
            finished: false,
        })
    });
    // A reconnect during the read invalidates even a matching generation.
    let finished = match (prior, runtimes.queue_wait(&binding)) {
        (Some(before), Some(after)) if Arc::ptr_eq(&before, &after) => {
            before.update(current, now_ms().unwrap_or_default())
        }
        _ => false,
    };
    let mut activity = observed?;
    // The Agent's chat runtime has moved on from this Session's conversation.
    if activity.interaction_session_id != binding.interaction_session_id {
        return None;
    }
    activity
        .add_background_work(&state.structured_runtimes, &binding, deadline)
        .await;
    // An error that is the runtime's own login, or a park for a Resume, is
    // no failed turn's. Only a login's code goes on the wire.
    let failed = if activity.attention == ConversationAttention::Error.as_str()
        && activity.reason_code.is_none()
    {
        read_tail(&state.store, &binding, 1).await.ok().flatten()
    } else {
        None
    };
    let failure = failed
        .as_ref()
        .and_then(|page| page.latest_failure.as_ref());
    let limit = match (&failed, failure) {
        (Some(page), Some(failure)) => {
            let now = now_ms().ok()?;
            chat_reading(state, page, now)
                .await
                .ok()
                .flatten()
                .filter(|reading| !reading.stop.is_settling(failure.created_at_ms, now))
        }
        _ => None,
    };
    let name = state.store.agent(&binding.agent_id).await.ok().flatten();
    let reason_code = activity
        .reason_code
        .clone()
        .filter(|code| wire_reason_code(code));
    let reason_check = activity.reason_check.filter(|_| reason_code.is_some());
    serde_json::to_value(SessionChatRuntimeV1 {
        compacting_since_ms: activity.compacting_since_ms,
        activity,
        name: name.map(|agent| agent.display_name),
        execution_profile: binding.execution_profile,
        queued_inputs: queued_inputs.map(|wait| QueuedInputs {
            wait,
            turn_completed_while_waiting: finished.then_some(true),
        }),
        turn_failure: failure.map(|failure| failure.reason.as_token()),
        limit_resets_at_ms: limit.as_ref().and_then(|limit| limit.stop.resets_at_ms),
        limit_models: limit.and_then(|limit| limit.window?.models()),
        reason_code,
        reason_check,
    })
    .ok()
}

/// The exact generation of a row Hmux observed live.
fn live_generation(row: &Value) -> Option<WorkflowSessionGenerationV1> {
    if row.get("health")?.as_str()? != "healthy" {
        return None;
    }
    let field = |name: &str| row.get(name)?.as_str().map(str::to_owned);
    Some(WorkflowSessionGenerationV1 {
        session_id: field("session_id")?,
        workspace_id: field("workspace_id")?,
        provider_id: ProviderIdV1::new(field("provider_id")?).ok()?,
        runner_principal: field("runner_principal")?,
        runner_instance: field("runner_instance")?,
        channel_epoch: field("channel_epoch")?,
        host_instance_id: field("host_instance_id")?,
        terminal_epoch: field("terminal_epoch")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow_tests::agent_conversation_activity_tests::{
        UnansweredCommands, chat_turn_event, hosted_chat, listed_chat_runtime,
    };
    use serde_json::json;

    #[tokio::test]
    async fn a_chat_row_marks_a_turn_finished_while_the_same_input_waits() {
        use dure_app::AgentTimelineLifecycleStateV1::{TurnCompleted, TurnStarted};
        use dure_app::{
            AgentCancelQueuedTurnV1, AgentQueuedTurnStore as _, AgentStartTurnIntentV1,
        };

        let (_root, state, binding, relay) = hosted_chat().await;
        let register = || {
            state
                .agent_conversation_runtimes
                .register(binding.clone(), Arc::new(UnansweredCommands))
                .unwrap()
        };
        register();
        chat_turn_event(&state, &binding, 1, "started", TurnStarted).await;
        let since = crate::now_ms().unwrap() - 20 * 60_000;
        let enqueue = async |id: &str| {
            let intent = AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: dure_app::AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new(id).unwrap(),
                input: "private input".into(),
                requested_at_ms: since,
            };
            state.store.enqueue_agent_turn(&intent, None).await.unwrap();
            intent.client_message_id
        };
        let first = enqueue("first").await;
        enqueue("second").await;
        let wait = async || listed_chat_runtime(&state, &relay).await["queuedInputs"].take();
        let ordinary = json!({"count": 2, "sinceMs": since});
        let marked = json!({"count": 2, "sinceMs": since, "turnCompletedWhileWaiting": true});
        // A long working turn and repeated reads alone say nothing.
        assert_eq!(wait().await, ordinary);
        assert_eq!(wait().await, ordinary);
        chat_turn_event(&state, &binding, 2, "finished", TurnCompleted).await;
        assert_eq!(wait().await, marked);
        assert_eq!(wait().await, marked);

        // The next head was already waiting, with the same timestamp and count.
        state
            .store
            .cancel_queued_agent_turn(
                &AgentCancelQueuedTurnV1 {
                    schema_version: 1,
                    interaction_session_id: binding.interaction_session_id.clone(),
                    client_message_id: first,
                    notice_revision: None,
                },
                since + 1,
            )
            .await
            .unwrap();
        enqueue("third").await;
        assert_eq!(wait().await, ordinary);
        chat_turn_event(&state, &binding, 3, "next", TurnCompleted).await;
        assert_eq!(wait().await, marked);
        // Recovery reattaches even when the binding is unchanged.
        register();
        assert_eq!(wait().await, ordinary);
        chat_turn_event(&state, &binding, 4, "again", TurnCompleted).await;
        assert_eq!(wait().await, marked);
        // A disconnected provider may still have a listed conversation.
        state
            .agent_conversation_runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap();
        assert_eq!(wait().await, ordinary);
    }

    #[test]
    fn a_wait_needs_comparable_observations_and_fifteen_minutes() {
        let wait = QueueWait::default();
        let floor = 1 + 15 * 60_000;
        let sample = |epoch: &str, through, completed| {
            Some(Observation {
                session: WorkflowSessionGenerationV1 {
                    session_id: "session".into(),
                    workspace_id: "workspace".into(),
                    provider_id: ProviderIdV1::new("codex").unwrap(),
                    runner_principal: "principal".into(),
                    runner_instance: "runner".into(),
                    channel_epoch: "1".into(),
                    host_instance_id: "host".into(),
                    terminal_epoch: epoch.into(),
                },
                first: AgentClientMessageIdV1::new("first").unwrap(),
                since_ms: 1,
                through,
                completed,
                finished: false,
            })
        };
        assert!(!wait.update(sample("a", 5, 0), floor - 2));
        assert!(!wait.update(sample("a", 6, 6), floor - 1));
        assert!(wait.update(sample("a", 6, 6), floor));
        assert!(!wait.update(sample("b", 7, 7), floor));
        assert!(!wait.update(sample("b", 5, 0), floor));
        assert!(!wait.update(sample("b", 7, 7), floor));
        // A completion committed after the page was read cannot be compared.
        assert!(!wait.update(sample("b", 7, 8), floor));
        assert!(!wait.update(sample("b", 8, 8), floor));
        assert!(!wait.update(None, floor));
        assert!(!wait.update(sample("b", 9, 9), floor));
        assert!(wait.update(sample("b", 10, 10), floor));
        assert!(!wait.update(sample("c", 15, 10), floor));
        assert!(!wait.update(sample("c", 16, 12), floor));
    }
}
