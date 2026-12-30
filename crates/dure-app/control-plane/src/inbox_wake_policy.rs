//! The agent owns its inbox policy across changes of Session. The
//! starter can set it only as part of preparing a new spawn.
use super::*;
use crate::agent_runtime_transition_apply::deferred::rests_for_a_message;
use crate::caller_agent_claim::CallerAgentClaimV1;
use agent_orchestration::contract::{BATCH_WAKE_REASON, QUIET_WAKE_REASON};
use agent_orchestration::domain::{CHILD_REQUEST_KEY_PREFIX, SenderOrigin, WakeReasonCode};

pub(crate) const GET: &str = "agent_runtime.inbox_wake_policy.get";
pub(crate) const PUT: &str = "agent_runtime.inbox_wake_policy.put";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    schema_version: u16,
    agent_id: AgentIdV1,
    batch_ms: Option<i64>,
    caller: Option<CallerAgentClaimV1>,
}

pub(super) fn valid(ms: i64) -> bool {
    (30_000..=7_200_000).contains(&ms) && ms % 1000 == 0
}

fn unavailable(_: DomainStoreErrorV1) -> BackendDispatchError {
    "agent_runtime_store_failed".into()
}

pub(crate) async fn digest(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Result<Option<Value>, BackendDispatchError> {
    Ok(interaction_wake::eligible_wake_digests(state, Some(agent))
        .await
        .map_err(unavailable)?
        .into_iter()
        .map(|d| (d.count, d.due_at_ms))
        .reduce(|(n, a), (m, b)| (n + m, a.min(b)))
        .map(|(count, due)| json!({"count":count,"dueAtMs":due})))
}

pub(crate) async fn invoke(
    state: &ServiceState,
    op: &str,
    value: &Value,
    peer: Option<&agent_process::Peer>,
) -> Result<Value, BackendDispatchError> {
    let invalid = || BackendDispatchError::terminal("agent_runtime_inspect_request_invalid");
    let body: Body = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    let id = &body.agent_id;
    if body.schema_version != 1
        || (op == PUT) != value.get("batchMs").is_some()
        || body.batch_ms.is_some_and(|ms| !valid(ms))
    {
        return Err(invalid());
    }
    if op == PUT {
        let refused = || {
            BackendDispatchError::terminal("not_the_agent")
                .with_message("Only the recipient or the person can change its digest setting.")
        };
        // A process Dure launched is still an agent if it omits its
        // environment or supplies someone else's Session.
        if let Some(peer) = peer
            && let Some(caller) = agent_process::checked_caller(state, peer)
                .await
                .map_err(|_| refused())?
            && caller != *id
        {
            return Err(refused());
        }
        if let Some(claim) = body.caller
            && (claim.agent(state).await.as_ref() != Some(id)
                || claim.agent_id.is_some() && claim.session.is_some())
        {
            return Err(refused());
        }
        if body.batch_ms.is_some() {
            // App-started agents can own a checkpoint and an inbox without
            // a Run or a managed runtime selection.
            use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
            let session = match current_binding(state, id).await {
                CurrentBinding::Terminal(session) => Some(session),
                _ => None,
            };
            let recipient = child_result_delivery::ChildParent::Agent {
                agent_id: id.clone(),
                session,
            };
            match agent_inbox::AgentInbox::waking(state, &recipient).await? {
                Some(agent_inbox::AgentInbox::Session(_))
                | Some(agent_inbox::AgentInbox::Resting(agent_inbox::Resting {
                    has_inbox: true,
                    ..
                })) => {}
                Some(agent_inbox::AgentInbox::Conversation(_)) => {
                    return Err(
                        BackendDispatchError::terminal("agent_runtime_wake_without_inbox")
                            .with_message(
                                "--batch needs a durable inbox and this agent uses Chat.",
                            ),
                    );
                }
                _ => return Err(BackendDispatchError::terminal(
                    "agent_runtime_wake_without_inbox",
                )
                .with_message(
                    "--batch needs a durable inbox because Dure can only type into this terminal.",
                )),
            }
        }
        state
            .store
            .put_wake_batch(id, body.batch_ms)
            .await
            .map_err(unavailable)?;
        interaction_wake::flush_digests(
            state,
            now_ms().map_err(|_| "backend_clock_invalid")?,
            Some(id),
        )
        .await;
        state.agent_runtime_changes.announce(id);
        state.compactions.queue_changed(id);
    }
    let batch = state.store.wake_batch(id).await.map_err(unavailable)?;
    let mut answer =
        json!({"schemaVersion":1,"agentId":id,"batchMs":batch,"digest":digest(state,id).await?});
    if let Some(resting) = rests_for_a_message(state, id).await.filter(|r| r.has_inbox) {
        answer["restingSession"] = json!(resting.session);
    }
    Ok(answer)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Urgency {
    Quiet,
    Urgent,
}

pub(super) fn attention(sender: Option<&InteractionSender>) -> bool {
    sender.is_some_and(|s| {
        matches!(&s.origin,Some(SenderOrigin::Channel(origin)) if origin.by_owner)
            || s.replace_key
                .as_deref()
                .is_some_and(|key| key.starts_with(CHILD_REQUEST_KEY_PREFIX))
    })
}

pub(super) struct MessageWake {
    pub hold: Option<WakeReasonCode>,
    pub immediate: bool,
}

/// Keep the normal unread-wake coalescing for agents that don't batch.
/// An urgent send always asks for its own wake.
pub(super) async fn message_wake(
    state: &ServiceState,
    agent: Option<&AgentIdV1>,
    sender: Option<&InteractionSender>,
    urgency: Option<Urgency>,
) -> Result<MessageWake, BackendDispatchError> {
    if urgency == Some(Urgency::Urgent) {
        return Ok(MessageWake {
            hold: None,
            immediate: true,
        });
    }
    let batching = match agent {
        Some(agent) => state
            .store
            .wake_batch(agent)
            .await
            .map_err(unavailable)?
            .is_some(),
        None => false,
    };
    if attention(sender) {
        return Ok(MessageWake {
            hold: None,
            immediate: batching,
        });
    }
    let reason = if urgency == Some(Urgency::Quiet) {
        Some(QUIET_WAKE_REASON)
    } else if batching {
        Some(BATCH_WAKE_REASON)
    } else {
        None
    };
    Ok(MessageWake {
        hold: reason.map(|code| WakeReasonCode::new(code).expect("static wake reason")),
        immediate: false,
    })
}

/// Only the exact Session a resting Agent will rebind can take a held
/// message without the usual check of a live Host.
pub(super) async fn context(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    resting: Option<&AgentIdV1>,
) -> Result<DispatchContextReceipt, BackendDispatchError> {
    if let Some(id) = resting {
        if !rests_for_a_message(state, id)
            .await
            .is_some_and(|r| r.has_inbox && r.session == *session)
        {
            return Err(agent_inbox::RECIPIENT_UNAVAILABLE.into());
        }
        stored_orchestration_context(state, session).await
    } else {
        exact_orchestration_context(state, session).await
    }
}

/// Only a sender with a batched receipt needs the duration. Look it up
/// again on progress so a change is visible to an existing tracking file.
pub(super) async fn describe(state: &ServiceState, receipt: &mut Value) {
    let Some(deliveries) = receipt["deliveries"].as_array() else {
        return;
    };
    if !deliveries
        .iter()
        .any(|d| d.get("delivery").unwrap_or(d)["wake"]["reasonCode"] == BATCH_WAKE_REASON)
    {
        return;
    }
    let value = receipt
        .get("target")
        .unwrap_or(&receipt["interaction"]["common"]["target"]);
    let Ok(target) = serde_json::from_value::<InteractionTarget>(value.clone()) else {
        return;
    };
    if let Some((_, _, ms)) = batch_for_target(state, &target).await {
        receipt["batchMs"] = json!(ms);
    }
}

async fn batch_for_target(
    state: &ServiceState,
    target: &InteractionTarget,
) -> Option<(WorkflowSessionGenerationV1, AgentIdV1, i64)> {
    let task = TaskIdV1::new(target.task_id.as_str()).ok()?;
    let dispatch = DispatchIdV1::new(target.dispatch_id.as_str()).ok()?;
    let generation = i64::try_from(target.generation.get()).ok()?;
    let session = state
        .store
        .orchestration_session_for_dispatch_target(&task, &dispatch, generation)
        .await
        .ok()?;
    let agent = agent_runtime_session_lookup::session_agent(
        state,
        &session.session_id,
        &session.workspace_id,
    )
    .await?;
    let ms = state.store.wake_batch(&agent).await.ok()??;
    Some((session, agent, ms))
}

/// A Decision can address a coordinator (no terminal endpoint) or the
/// worker itself. Only a delivery bound to the exact worker may wake it.
/// Because the decision or answer is already committed in SQLite, wake
/// errors are best-effort and never fail the committed RPC.
pub(super) async fn wake_decision(
    state: &ServiceState,
    target: &InteractionTarget,
    deliveries: &mut [agent_orchestration::contract::DeliveryReceipt],
    at: i64,
) {
    if deliveries
        .iter()
        .all(|delivery| delivery.endpoint.is_none())
    {
        return;
    }
    let Some((mut session, agent, _)) = batch_for_target(state, target).await else {
        return;
    };
    if let Some(rest) = rests_for_a_message(state, &agent).await
        && rest.session == session
    {
        let _ = crate::agent_runtime_transition_apply::deferred::wake_for_kept_message(
            state,
            &agent,
            dure_app::AgentStartCauseV1::Message,
        )
        .await;
        if let Some((fresh, _, _)) = batch_for_target(state, target).await {
            session = fresh;
        }
    }
    let Ok(context) = exact_orchestration_context(state, &session).await else {
        return;
    };
    if context.target == *target {
        let _ = interaction_wake::wake_exact_session_delivery(
            state, &session, &context, deliveries, at, true,
        )
        .await;
    }
}
