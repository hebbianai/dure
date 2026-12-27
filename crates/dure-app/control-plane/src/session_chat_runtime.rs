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

use dure_app::{
    AgentExecutionProfileV1, AgentInteractionBindingV1, AgentQueuedInputWaitV1,
    AgentQueuedTurnStore as _, DomainStore as _, ProviderIdV1, WorkflowSessionGenerationV1,
};
use serde::Serialize;
use serde_json::Value;

use tokio::time::Instant;

use crate::agent_conversation_activity::{AgentActivityV1, observe};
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
    queued_inputs: Option<AgentQueuedInputWaitV1>,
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
    for (index, binding) in indices.into_iter().zip(bindings) {
        let Some(binding) = binding else {
            continue;
        };
        let queued = waits.remove(&binding.interaction_session_id);
        let Some(chat) = chat_runtime(state, binding, queued, deadline).await else {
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
    binding: AgentInteractionBindingV1,
    queued_inputs: Option<AgentQueuedInputWaitV1>,
    deadline: Instant,
) -> Option<Value> {
    let mut activity = observe(
        &state.store,
        &state.agent_conversation_runtimes,
        &binding.agent_id,
    )
    .await
    .ok()??;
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
        queued_inputs,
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
