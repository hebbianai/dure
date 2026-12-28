//! A missed notice is an unfinished delivery, independent of the committed
//! move: the handoff of schedules, or the word to continue a stopped turn
//! (#4621). Its operation receipt holds only delivery state. The transition
//! still owns what it tells and the exact intended recipient.
use super::*;
use dure_app::{
    AgentCheckpointBindingAuthorityV1, OperationEventBodyV1 as Event, OperationEventIdV1,
    OperationEventV1, OperationReceiptStateV1, WorkflowPromptDeliveryEvidenceV1,
    WorkflowPromptDeliveryIntentV1, WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};
use serde_json::{Value, json};

const CHANGED: &str = "agent_runtime_native_changed";
const UNCONFIRMED: &str = "agent_runtime_native_input_unconfirmed";

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(super) struct ScheduleNotice {
    state: Delivery,
    revision: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Delivery {
    Failed,
    Uncertain,
}

fn delivery_id(attempt: &OperationIdV1) -> OperationIdV1 {
    OperationIdV1::new(successor_prompt::inbox_message_ids(attempt).input_id)
        .expect("bounded transition prompt id")
}

async fn record(
    state: &ServiceState,
    id: &OperationIdV1,
    sequence: i64,
    body: Event,
) -> Result<(), &'static str> {
    // Distinct claims for the same sequence must conflict even in the
    // same millisecond. The store admits just one event at that position.
    let event_id = crate::random_opaque_reference("schedule-notice").map_err(|_| UNCONFIRMED)?;
    state
        .store
        .append_operation_event(&OperationEventV1 {
            operation_id: id.clone(),
            event_id: OperationEventIdV1::new(event_id).expect("bounded event id"),
            sequence,
            body,
            created_at_ms: now_ms().map_err(|_| UNCONFIRMED)?,
        })
        .await
        .map_err(|_| UNCONFIRMED)?;
    Ok(())
}

pub(super) async fn missed(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    attempt: &OperationIdV1,
    uncertain: bool,
) -> Result<(), &'static str> {
    let id = delivery_id(attempt);
    record(
        state,
        &id,
        1,
        Event::Started {
            idempotency_key: id.as_str().into(),
            operation_kind: "schedule_notice".into(),
        },
    )
    .await?;
    if !uncertain {
        record(
            state,
            &id,
            2,
            Event::Progressed {
                stage: "failed".into(),
            },
        )
        .await?;
    }
    crate::agent_runtime_changes::announce(state, agent_id).await;
    Ok(())
}

pub(super) async fn pending(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    authority: &AgentRuntimeBindingAuthorityV1,
) -> Result<Option<ScheduleNotice>, String> {
    let intent = &transition.intent;
    if (intent.pending_scheduled_prompts.is_none() && intent.continues_turn_stopped_by.is_none())
        || transition.state != AgentRuntimeTransitionStateV1::Committed
        || transition.target_authority.as_ref() != Some(authority)
        || !matches!(authority, AgentRuntimeBindingAuthorityV1::NativeCli { .. })
    {
        return Ok(None);
    }
    let id = delivery_id(native::target_attempt_operation_id(transition));
    let Some(receipt) = state
        .store
        .operation_receipt(&id)
        .await
        .map_err(store_error)?
    else {
        return Ok(None);
    };
    Ok(
        (receipt.state == OperationReceiptStateV1::Running).then_some(ScheduleNotice {
            revision: receipt.last_sequence,
            state: match receipt.current_stage.as_deref() {
                Some("failed") => Delivery::Failed,
                _ => Delivery::Uncertain,
            },
        }),
    )
}

/// Called under the native input lock after checking the person's selection
/// and terminal epoch. Never replay the stopped turn beside a schedule, or
/// launch another session.
pub(crate) async fn retry(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    revision: i64,
) -> Result<Value, crate::BackendDispatchError> {
    let operation = selection.selected_by_operation_id.as_ref().ok_or(CHANGED)?;
    let transition = state
        .store
        .agent_runtime_transition(operation)
        .await
        .map_err(store_error)?
        .ok_or(CHANGED)?;
    let binding = AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: authority.clone(),
    };
    let notice = pending(state, &transition, &binding)
        .await?
        .filter(|notice| notice.revision == revision)
        .ok_or(CHANGED)?;
    let conversation = authority
        .binding
        .provider_conversation_id
        .as_ref()
        .ok_or(CHANGED)?;
    let intent = &transition.intent;
    let gap = source_background_work::RestartGap::of(state, &transition).await;
    let text = match intent.pending_scheduled_prompts.as_deref() {
        // The resumed transcript may already describe a later wakeup.
        // Use only the move's schedule list and the generic wakeup guidance.
        Some(prompts) => {
            source_background_work::scheduled_prompts_notice(prompts, gap, None, &[], 0)
        }
        None => successor_prompt::stopped_turn_again(state, &transition, gap)
            .await
            .ok_or(CHANGED)?,
    };
    let id = delivery_id(native::target_attempt_operation_id(&transition));
    // What runs now, not what ran when the notice was first sent (#4681).
    let left_work = left_work::look_again(state, &transition).await;
    let request = WorkflowPromptDeliveryRequestV1 {
        runtime_kind_id: authority.binding.runtime_kind_id.clone(),
        delivery_idempotency_key: format!("{}-{revision}", id.as_str()),
        session: WorkflowSessionGenerationV1::from_checkpoint_authority(
            authority,
            &selection.provider_id,
        ),
        intent: WorkflowPromptDeliveryIntentV1::ExistingConversation {
            provider_conversation_id: conversation.clone(),
        },
        handoff: text + &left_work.text(),
        start_wait: None,
    };
    // Consume the revision before the write. A lost response, even across
    // a backend restart, cannot make the same request send twice.
    record(
        state,
        &id,
        revision + 1,
        Event::Progressed {
            stage: "uncertain".into(),
        },
    )
    .await?;
    let (outcome, result) = match state.workflow_prompt_deliverer.deliver(request).await {
        Ok(WorkflowPromptDeliveryEvidenceV1::AgentPrompt(proof)) => (
            Some(Event::Succeeded { result_code: None }),
            Ok(json!({"schemaVersion":1, "receipt": {
                "state":"written_to_pty", "terminalEpoch":proof.terminal_epoch,
                "recordId":proof.record_id, "admittedRevision":proof.admitted_agent_runtime_revision
            }})),
        ),
        Err(error) if !error.may_have_written => (
            (notice.state == Delivery::Failed).then(|| Event::Progressed {
                stage: "failed".into(),
            }),
            Err(error.code.into()),
        ),
        _ => (None, Err(UNCONFIRMED.into())),
    };
    // Even if recording the outcome fails, the consumed revision changed.
    let saved = match outcome {
        Some(event) => record(state, &id, revision + 2, event).await,
        None => Ok(()),
    };
    crate::agent_runtime_changes::announce(state, &selection.agent_id).await;
    saved?;
    result
}
