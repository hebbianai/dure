//! A terminal lead reads the child's request as it stands at the read,
//! even if the child moved on between delivery passes. The open receipt
//! ties one outcome to one revision of the unread inbox Message.
use agent_orchestration::contract::{DispatchContextReceipt, GetInteractionRequest};
use agent_orchestration::domain::{
    INTERACTION_SCHEMA_VERSION, InteractionId, InteractionRecord, InteractionSender, SenderAgentRef,
};
use dure_app::{AgentIdV1, AgentSpawnJournalStore, ChildOutcomeV1, OperationIdV1};

use super::{ChildParent, interaction_id, read_settlement, settlement_timeout};
use crate::{
    BackendDispatchError, ServiceState, interaction_read_error, orchestration_store_error,
};

const REQUEST: &str = "dure.child-request.";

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

/// Returns whether the Message still calls for a wake. Only the copy
/// returned to the reader changes. A later request can use the same Event.
pub(crate) async fn refresh(
    state: &ServiceState,
    record: &mut InteractionRecord,
) -> Result<bool, BackendDispatchError> {
    let InteractionRecord::Message { common, .. } = record else {
        return Ok(true);
    };
    let Some(from) = &common.sender else {
        return Ok(true);
    };
    let Some(run) = from
        .replace_key
        .as_deref()
        .and_then(|key| key.strip_prefix(REQUEST))
        .and_then(|id| OperationIdV1::new(id).ok())
    else {
        return Ok(true);
    };
    if !common.id.as_str().starts_with("message.child-result.")
        || state
            .store
            .orchestration_message_open(common.id.as_str())
            .await
            .map_err(orchestration_store_error)?
            .is_none_or(|open| {
                open.interaction.common().sender != common.sender
                    || open.interaction.common().target != common.target
            })
    {
        return Ok(true);
    }
    let Some(receipt) = state
        .store
        .agent_spawn_receipt(&run)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_run_unavailable"))?
    else {
        return Ok(true);
    };
    let child = &receipt.plan.agent_id;
    let request = &receipt.plan.request;
    let Some(parent) = ChildParent::of(request) else {
        return Ok(true);
    };
    if from.agent.as_ref().map(SenderAgentRef::as_str) != Some(child.as_str()) {
        return Ok(true);
    }
    let (reading, marker) =
        tokio::time::timeout(settlement_timeout(), read_settlement(state, child))
            .await
            .map_err(|_| BackendDispatchError::from("child_settlement_timeout"))??;
    if reading["state"] == "unobservable" {
        return Err("child_result_unobservable".into());
    }
    if let Some(marker) = marker {
        let key = interaction_id(&run, &parent, &marker);
        if let Some(open) = state
            .store
            .orchestration_message_open(&key)
            .await
            .map_err(orchestration_store_error)?
            && open.interaction.common().target == common.target
            && open.interaction.common().id == common.id
            && open.interaction.common().revision == common.revision
        {
            return Ok(true);
        }
    }
    let name = &request.agent_name;
    common.title = format!("{name} request answered");
    common.description_markdown = format!(
        "The request from your child Run **{name}** is no longer pending.\n\nAgent `{child}` · Run `{run}`.\n"
    );
    Ok(false)
}

/// A held wake can outlive the question, including across a restart.
pub(crate) async fn still_needed(
    state: &ServiceState,
    context: &DispatchContextReceipt,
    id: &str,
) -> Result<bool, BackendDispatchError> {
    if !id.starts_with("message.child-result.") {
        return Ok(true);
    }
    let mut record = state
        .store
        .interaction_service()
        .get(GetInteractionRequest {
            schema_version: INTERACTION_SCHEMA_VERSION,
            authority: context.target.authority.clone(),
            interaction_id: InteractionId::new(id)
                .map_err(|_| BackendDispatchError::from("child_result_message_invalid"))?,
            participant: context.participant.clone(),
            read_capability: context.delivery_capability.clone(),
            endpoint_fence: Some(context.endpoint_fence.clone()),
        })
        .await
        .map_err(interaction_read_error)?;
    refresh(state, &mut record).await
}
