//! A terminal parent's requests. Replace keys group approval and input
//! together, but replacement leaves the old text readable. Only the
//! delivery pass knows when that text is out of date.
use std::collections::BTreeMap;

use agent_orchestration::contract::{DeliveryReceipt, DeliveryWakeState};
use agent_orchestration::domain::{InteractionRecord, InteractionSender, Revision, SenderAgentRef};
use dure_app::{AgentIdV1, ChildOutcomeV1, OperationIdV1};

use super::{LinkedChild, LinkedParent, Observation, interaction_id};
use crate::{BackendDispatchError, ServiceState, now_ms, orchestration_store_error};

const REQUEST: &str = "dure.child-request.";

pub(super) type Request = (InteractionRecord, DeliveryReceipt);

pub(super) async fn unread(
    state: &ServiceState,
) -> Result<BTreeMap<OperationIdV1, Request>, BackendDispatchError> {
    let requests = state
        .store
        .unread_child_requests()
        .await
        .map_err(orchestration_store_error)?;
    Ok(requests
        .into_iter()
        .filter_map(|request| {
            let common = request.0.common();
            if common.revision != Revision::INITIAL {
                return None;
            }
            let key = common.sender.as_ref()?.replace_key.as_deref()?;
            let run = OperationIdV1::new(key.strip_prefix(REQUEST)?).ok()?;
            Some((run, request))
        })
        .collect())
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
    if common
        .sender
        .as_ref()
        .and_then(|from| from.agent.as_ref())
        .map(SenderAgentRef::as_str)
        != Some(child.agent_id.as_str())
    {
        return Ok(None);
    }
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
) -> Result<Option<InteractionSender>, BackendDispatchError> {
    if !matches!(
        outcome,
        ChildOutcomeV1::InputRequired | ChildOutcomeV1::ApprovalRequired
    ) {
        return Ok(None);
    }
    Ok(Some(InteractionSender {
        agent: Some(
            SenderAgentRef::new(child.as_str())
                .map_err(|_| BackendDispatchError::from("child_result_sender_invalid"))?,
        ),
        replace_key: Some(format!("{REQUEST}{run}")),
        label: None,
        remote: None,
        origin: None,
    }))
}
