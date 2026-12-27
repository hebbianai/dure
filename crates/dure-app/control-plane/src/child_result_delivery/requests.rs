//! A terminal parent's requests. Replace keys group approval and input
//! together, but replacement leaves the old text readable. Only the
//! delivery pass knows when that text is out of date.
use agent_orchestration::contract::{DeliveryReceipt, DeliveryWakeState};
use agent_orchestration::domain::{InteractionRecord, InteractionSender, SenderAgentRef};
use dure_app::{AgentIdV1, ChildOutcomeV1, OperationIdV1};

use super::{LinkedChild, LinkedParent, Observation, interaction_id};
use crate::{BackendDispatchError, ServiceState, now_ms, orchestration_store_error};

const REQUEST: &str = "dure.child-request.";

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

pub(super) async fn unread(
    state: &ServiceState,
    run: &OperationIdV1,
    child: &LinkedChild,
) -> Result<Vec<Request>, BackendDispatchError> {
    if !child.check_requests || !matches!(child.parent, LinkedParent::Here(_)) {
        return Ok(Vec::new());
    }
    state
        .store
        .unread_child_requests(&child.agent_id, &format!("{REQUEST}{run}"))
        .await
        .map_err(orchestration_store_error)
}

/// Return only a wake the backend can have missed between committing
/// the Message and claiming its delivery. Held wakes have their own retry.
pub(super) async fn settle(
    state: &ServiceState,
    run: &OperationIdV1,
    child: &LinkedChild,
    (record, delivery): &Request,
    observation: &Observation,
) -> Result<Option<DeliveryReceipt>, BackendDispatchError> {
    let LinkedParent::Here(parent) = &child.parent else {
        return Ok(None);
    };
    let common = record.common();
    if let Observation::Outcome(current) = observation
        && common.id.as_str() == interaction_id(run, parent, &current.marker)
    {
        return Ok(delivery
            .wake
            .as_ref()
            .is_none_or(|wake| wake.state == DeliveryWakeState::Pending)
            .then(|| delivery.clone()));
    }
    let name = &child.name;
    let title = format!("{name} request answered");
    let body = format!(
        "The request from your child Run **{name}** is no longer pending.\n\nAgent `{}` · Run `{run}`.\n",
        child.agent_id
    );
    let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    state
        .store
        .settle_child_request(record, delivery, title, body, now)
        .await
        .map_err(orchestration_store_error)?;
    Ok(None)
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
