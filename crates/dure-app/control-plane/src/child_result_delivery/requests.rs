//! A terminal parent's requests. Replace keys group approval and input
//! together, but replacement leaves the old text readable. Only the
//! delivery pass knows when that text is out of date.
use agent_orchestration::contract::{DeliveryReceipt, DeliveryWakeState};
use agent_orchestration::domain::CHILD_REQUEST_KEY_PREFIX as REQUEST;
use agent_orchestration::domain::{InteractionRecord, InteractionSender, SenderAgentRef};
use dure_app::{AgentIdV1, ChildOutcomeV1, OperationIdV1};
use std::collections::BTreeMap;

use super::{LinkedChild, LinkedParent, Observation, interaction_id};
use crate::{BackendDispatchError, ServiceState, now_ms, orchestration_store_error};

/// The retry task can start before delivery after a crash. Give delivery
/// one chance to settle old requests first, without charging a retry or
/// holding any other kind of notice. A failed lookup permits the attempt.
pub(crate) async fn awaiting_first_pass(
    state: &ServiceState,
    queued: &dure_app_sqlite::QueuedOrchestrationWakeV1,
) -> bool {
    if !state.run_links.awaiting_first_delivery_pass()
        || !queued
            .interaction_id
            .as_deref()
            .is_some_and(|id| id.starts_with("message.child-result."))
    {
        return false;
    }
    let reference = queued.delivery.receipt_id.as_str();
    let Ok(messages) = state.store.orchestration_wake_messages(reference).await else {
        return false;
    };
    messages.iter().any(|message| {
        let sender = message.interaction.common().sender.as_ref();
        sender
            .and_then(|from| from.replace_key.as_deref())
            .is_some_and(|key| key.starts_with(REQUEST))
    })
}

pub(super) type Request = (InteractionRecord, DeliveryReceipt);

#[cfg(test)]
tokio::task_local! {
    pub(crate) static REQUEST_READS: std::cell::Cell<usize>;
    pub(crate) static FAIL_REQUEST_READ: ();
}

pub(super) async fn unread(
    state: &ServiceState,
) -> Result<BTreeMap<String, Vec<Request>>, BackendDispatchError> {
    #[cfg(test)]
    let _ = REQUEST_READS.try_with(|n| n.set(n.get() + 1));
    #[cfg(test)]
    if FAIL_REQUEST_READ.try_with(|_| ()).is_ok() {
        return Err("request_read_failed".into());
    }
    let mut batch = BTreeMap::<String, Vec<Request>>::new();
    for request in state
        .store
        .unread_child_requests()
        .await
        .map_err(orchestration_store_error)?
    {
        if let Some(run) = request
            .0
            .common()
            .sender
            .as_ref()
            .and_then(|from| from.replace_key.as_deref())
            .and_then(|key| key.strip_prefix(REQUEST))
        {
            batch.entry(run.to_owned()).or_default().push(request);
        }
    }
    Ok(batch)
}

/// True if the current request needs its original wake resumed or reopened.
pub(super) async fn settle(
    state: &ServiceState,
    run: &OperationIdV1,
    child: &mut LinkedChild,
    (record, delivery): &Request,
    observation: &Observation,
) -> Result<bool, BackendDispatchError> {
    let LinkedParent::Here(parent) = &child.parent else {
        return Ok(false);
    };
    let common = record.common();
    if common
        .sender
        .as_ref()
        .and_then(|from| from.agent.as_ref())
        .is_none_or(|agent| agent.as_str() != child.agent_id.as_str())
    {
        return Ok(false);
    }
    let id = common.id.as_str();
    let matches = |marker: &str| id.starts_with(&interaction_id(run, parent, marker));
    if let Observation::Outcome(current) = observation {
        if matches(&current.marker) {
            return Ok(record.is_settled_message()
                || delivery
                    .wake
                    .as_ref()
                    .is_none_or(|wake| wake.state == DeliveryWakeState::Pending));
        }
        if current.open_requests.iter().any(|marker| matches(marker)) {
            return Ok(false);
        }
    }
    if record.is_settled_message() {
        return Ok(false);
    }
    let name = &child.name;
    let title = format!("{name} no longer waits for an answer");
    let body = format!(
        "The request from your child Run **{name}** is no longer pending.\n\nAgent `{}` · Run `{run}`.\n",
        child.agent_id
    );
    let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    if state
        .store
        .revise_child_request(record, delivery, title, body, Some(now))
        .await
        .map_err(orchestration_store_error)?
        && child.delivered.as_deref().is_some_and(matches)
    {
        child.delivered = None;
    }
    Ok(false)
}

pub(super) fn sender(
    child: &AgentIdV1,
    run: &OperationIdV1,
    outcome: ChildOutcomeV1,
) -> Option<InteractionSender> {
    if !matches!(
        outcome,
        ChildOutcomeV1::InputRequired | ChildOutcomeV1::ApprovalRequired
    ) {
        return None;
    }
    // If attribution cannot be represented, send the ordinary notice.
    let sender = InteractionSender {
        agent: Some(SenderAgentRef::new(child.as_str()).ok()?),
        replace_key: Some(format!("{REQUEST}{run}")),
        label: None,
        remote: None,
        origin: None,
    };
    sender.validate().ok()?;
    Some(sender)
}
