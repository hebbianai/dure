use agent_orchestration::contract::{
    DeliveryReceipt, DeliveryWakeState, DeliveryWakeTransition, DispatchContextReceipt,
    InboxBacklog, TransitionDeliveryWakeReceipt, TransitionDeliveryWakeRequest, UNREAD_WAKE_REASON,
};
use agent_orchestration::domain::{CapabilityRef, SenderSelector, WakeEffectRef, WakeReasonCode};
use dure_app::{
    AccountRecoveryCauseV1, AgentRuntimeTransitionStore, HeldMessagesSenderV1, HeldMessagesV1,
    RuntimeKindIdV1, WorkflowLimitMenuDismissOutcomeV1, WorkflowPromptDeliveryIntentV1,
    WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};
use dure_app_sqlite::{
    QueuedOrchestrationWakeV1, SESSION_REBOUND_WAKE_REASON, WORK_REBOUND_WAKE_REASON,
};
use dure_provider_profile::transcript::inbox_wake::InboxWake;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use tokio::time::{Duration, MissedTickBehavior};

use super::{BackendDispatchError, ServiceState, now_ms, orchestration_service_error};
use crate::hmux_session_inspection::HmuxSessionInspection;

mod digest;
mod host_watch;
mod person;
mod unread;
pub(crate) mod unread_alert;
pub(crate) mod work;

pub(crate) use host_watch::{QueuedWakeWatch, SessionWatchKey};

pub(super) async fn wake_exact_session_delivery(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    context: &DispatchContextReceipt,
    deliveries: &mut [DeliveryReceipt],
    delivered_at_ms: i64,
    urgent: bool,
) -> Result<(), BackendDispatchError> {
    let Some(delivery_index) = deliveries
        .iter()
        .position(|delivery| addressed_to(delivery, context))
    else {
        return Err("orchestration_delivery_receipt_missing".into());
    };
    let requested_at_ms = now_ms()
        .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
        .max(delivered_at_ms);
    let requested = transition_wake(
        state,
        context,
        &deliveries[delivery_index],
        context.wake_capability.clone(),
        DeliveryWakeTransition::Request,
        requested_at_ms,
    )
    .await?;
    deliveries[delivery_index] = requested.delivery;
    let delivery = &deliveries[delivery_index];
    let wake = delivery
        .wake
        .as_ref()
        .ok_or_else(|| BackendDispatchError::from("orchestration_wake_receipt_missing"))?;
    if wake.state != DeliveryWakeState::Pending {
        return Ok(());
    }
    let wake_capability = context
        .wake_capability
        .clone()
        .ok_or_else(|| BackendDispatchError::from("orchestration_wake_capability_missing"))?;
    deliveries[delivery_index] = claim_and_deliver(
        state,
        session,
        context,
        delivery,
        wake_capability,
        if urgent {
            work::Order::Immediate
        } else {
            work::Order::Normal
        },
    )
    .await?;
    Ok(())
}

fn addressed_to(delivery: &DeliveryReceipt, context: &DispatchContextReceipt) -> bool {
    delivery.participant == context.participant
        && delivery.endpoint.as_ref().is_some_and(|endpoint| {
            endpoint.endpoint_ref == context.endpoint_fence.endpoint_ref
                && endpoint.session_identity == context.endpoint_fence.session_identity
                && endpoint.generation == context.endpoint_fence.generation
        })
}

/// Claims a pending or queued wake and types the inbox handoff once the exact
/// Session admits a prompt: one naming the message, or one digest of a
/// backlog (`digest`). A wake whose message an earlier unread wake's read
/// will return is queued behind it instead (`unread`). A refusal that proves
/// nothing was written queues the wake again; an uncertain write stays
/// uncertain and is never retried.
async fn claim_and_deliver(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    context: &DispatchContextReceipt,
    delivery: &DeliveryReceipt,
    wake_capability: CapabilityRef,
    order: work::Order,
) -> Result<DeliveryReceipt, BackendDispatchError> {
    let mut pace = state.wake_watch.inputs.acquire(session).await;
    let wake = delivery
        .wake
        .as_ref()
        .ok_or_else(|| BackendDispatchError::from("orchestration_wake_receipt_missing"))?;
    let claimed_at_ms = now_ms()
        .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
        .max(wake.updated_at_ms);
    let claim = transition_wake(
        state,
        context,
        delivery,
        Some(wake_capability.clone()),
        DeliveryWakeTransition::Claim,
        claimed_at_ms,
    )
    .await?;
    if !claim.applied {
        return Ok(claim.delivery);
    }
    let batch = matches!(order, work::Order::Batch);
    let check_record = matches!(order, work::Order::Resumed { .. });
    let reference = claim.delivery.receipt_id.as_str();
    let prepared = prepare_claim(state, session, context, &claim, claimed_at_ms, order).await;
    let PreparedClaim {
        request,
        digest,
        message,
    } = match prepared {
        Ok(prepared) => prepared,
        Err(reason) => {
            // A refusal before the conversation could be checked must
            // retain that obligation for every later attempt.
            return record_queued_wake(
                state,
                session,
                context,
                &claim.delivery,
                wake_capability,
                if batch {
                    agent_orchestration::contract::BATCH_WAKE_REASON
                } else if check_record {
                    WORK_REBOUND_WAKE_REASON
                } else {
                    reason
                },
                claimed_at_ms,
            )
            .await;
        }
    };
    let recorded = if let (Some(message), Some(pace)) = (message, pace.as_deref_mut()) {
        match work::recorded_on_resume(state, &request, &message, reference, order, pace).await {
            Ok(taken) => taken,
            Err(reason) => {
                return record_queued_wake(
                    state,
                    session,
                    context,
                    &claim.delivery,
                    wake_capability,
                    reason,
                    claimed_at_ms,
                )
                .await;
            }
        }
    } else {
        false
    };
    // A recorded prompt needs no second write. Leave the inbox event
    // unread until a real read even when the provider already took it.
    let effect_ref = if recorded {
        wake_effect_ref(["work-input", reference, request.handoff.as_str()])?
    } else {
        let result = state.workflow_prompt_deliverer.deliver(request).await;
        if let Some(pace) = pace.as_mut()
            && result
                .as_ref()
                .err()
                .is_none_or(|failure| failure.may_have_written)
        {
            pace.wrote();
        }
        match result {
            Ok(evidence) => wake_effect_ref(evidence.delivery_identity_parts())?,
            Err(failure) if !failure.may_have_written => {
                return record_queued_wake(
                    state,
                    session,
                    context,
                    &claim.delivery,
                    wake_capability,
                    if batch {
                        agent_orchestration::contract::BATCH_WAKE_REASON
                    } else {
                        &failure.code
                    },
                    claimed_at_ms,
                )
                .await;
            }
            Err(_) => return Ok(claim.delivery),
        }
    };
    let recorded_at_ms = now_ms()
        .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
        .max(claimed_at_ms);
    let transition = match digest {
        Some(through) if batch => DeliveryWakeTransition::TriggeredBatch {
            effect_ref,
            through,
        },
        Some(through) => DeliveryWakeTransition::TriggeredDigest {
            effect_ref,
            through,
        },
        None => DeliveryWakeTransition::Triggered { effect_ref },
    };
    transition_wake(
        state,
        context,
        &claim.delivery,
        Some(wake_capability),
        transition,
        recorded_at_ms,
    )
    .await
    .map(|outcome| outcome.delivery)
}

struct PreparedClaim {
    request: WorkflowPromptDeliveryRequestV1,
    digest: Option<agent_orchestration::domain::EventCursor>,
    message: Option<person::WorkMessage>,
}

/// A queued Work message needs a distinct provider input. Verify the
/// person's words before bypassing coalescing, and never jump past an
/// earlier message the terminal has not admitted.
async fn prepare_claim(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    context: &DispatchContextReceipt,
    claim: &TransitionDeliveryWakeReceipt,
    claimed_at_ms: i64,
    order: work::Order,
) -> Result<PreparedClaim, &'static str> {
    let reference = claim.delivery.receipt_id.as_str();
    let queued_input = work::queues(&session.provider_id);
    let single = if queued_input {
        Some(
            work::handoff(state, reference, queued_input)
                .await
                .map_err(|_| person::UNAVAILABLE)?,
        )
    } else {
        None
    };
    let (single, message) = single.map_or((None, None), |(text, message)| (Some(text), message));
    let separate = message.is_some();
    let batch = matches!(order, work::Order::Batch);
    if matches!(
        order,
        work::Order::BeforeReplay | work::Order::Resumed { .. }
    ) && !separate
    {
        return Err(person::UNAVAILABLE);
    }
    if let Some(backlog) = &claim.backlog {
        if separate
            && backlog.named != claim.delivery.receipt_id
            && !matches!(order, work::Order::BeforeReplay)
        {
            return Err("workflow_prompt_provider_busy");
        }
        if !separate
            && matches!(order, work::Order::Normal)
            && unread::waits_for_earlier_read(backlog, claimed_at_ms)
        {
            return Err(UNREAD_WAKE_REASON);
        }
    }
    let mut digest = None;
    if !separate
        && let Some(backlog) = claim.backlog.as_ref().filter(|backlog| {
            backlog.messages
                >= if batch {
                    2
                } else {
                    digest::DIGEST_WAKE_MIN_MESSAGES
                }
        })
    {
        let text = digest::handoff(backlog, digest::reads_by_selection(context));
        let (text, includes_work) = if batch {
            (text, None)
        } else {
            person::include(
                state,
                text,
                reference,
                Some(backlog.through.get()),
                queued_input,
            )
            .await
            .map_err(|_| person::UNAVAILABLE)?
        };
        if !queued_input || includes_work.is_none() {
            digest = Some((text, backlog.through));
        }
    }
    let (handoff, through) = match (digest, single) {
        (Some((text, through)), _) => (text, Some(through)),
        (None, Some(text)) => (text, None),
        (None, None) => (
            work::handoff(state, reference, queued_input)
                .await
                .map_err(|_| person::UNAVAILABLE)?
                .0,
            None,
        ),
    };
    let request = prepare_wake_request(
        state,
        session,
        format!("wake:{reference}"),
        handoff,
        claim.backlog.as_ref().and_then(held_messages),
        separate,
        Some(reference),
    )
    .await?;
    Ok(PreparedClaim {
        request,
        digest: through,
        message,
    })
}

async fn transition_wake(
    state: &ServiceState,
    context: &DispatchContextReceipt,
    delivery: &DeliveryReceipt,
    wake_capability: Option<CapabilityRef>,
    transition: DeliveryWakeTransition,
    transitioned_at_ms: i64,
) -> Result<TransitionDeliveryWakeReceipt, BackendDispatchError> {
    state
        .store
        .interaction_service()
        .transition_delivery_wake(TransitionDeliveryWakeRequest {
            schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
            authority: context.target.authority.clone(),
            receipt_id: delivery.receipt_id.clone(),
            endpoint_fence: context.endpoint_fence.clone(),
            wake_capability,
            transition,
            transitioned_at_ms,
        })
        .await
        .map_err(orchestration_service_error)
}

/// The Host's request to type `handoff` into the Session as another agent's
/// message, under `delivery_idempotency_key`; or why it waits.
pub(crate) async fn prepare_wake_request(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    delivery_idempotency_key: String,
    handoff: String,
    held_messages: Option<HeldMessagesV1>,
    work_message: bool,
    receipt: Option<&str>,
) -> Result<WorkflowPromptDeliveryRequestV1, &'static str> {
    if state
        .store
        .context_holds_terminal(&session.session_id, receipt)
        .await
        .map_err(|_| "provider_wake_authority_unavailable")?
    {
        return Err("workflow_prompt_provider_busy");
    }
    let run_authority = state
        .store
        .orchestration_run_authority_for_exact_session(session)
        .await
        .map_err(|_| "provider_wake_authority_unavailable")?;
    let runtime_kind_id = RuntimeKindIdV1::new(run_authority.runtime_ref.as_str())
        .map_err(|_| "provider_wake_runtime_unsupported")?;
    let observed = observe_session(state, session).await;
    // Nothing reaches a provider stopped at its sign-in, so the wake waits
    // with the reason its sender is told.
    if observed
        .as_ref()
        .is_some_and(HmuxSessionInspection::is_signed_out)
    {
        return Err(SIGNED_OUT_WAKE_REASON);
    }
    if let Some(observed) = observed
        .as_ref()
        .filter(|observed| observed.limit_menu_open())
    {
        let now = now_ms().map_err(|_| LIMIT_MENU_WAKE_REASON)?;
        match crate::limit_menu::status_for_session(state, &runtime_kind_id, session, observed, now)
            .await
        {
            crate::limit_menu::LimitMenuResetReading::Reset => {
                match state
                    .workflow_prompt_deliverer
                    .dismiss_limit_menu(session.clone())
                    .await
                {
                    Ok(WorkflowLimitMenuDismissOutcomeV1::Closed) => {}
                    _ => return Err(LIMIT_MENU_WAKE_REASON),
                }
            }
            crate::limit_menu::LimitMenuResetReading::Waiting { .. }
            | crate::limit_menu::LimitMenuResetReading::Unknown => {
                return Err(LIMIT_MENU_WAKE_REASON);
            }
        }
    }
    let limit_resets_at_ms = match &observed {
        Some(observed) => recorded_limit_reset(state, &runtime_kind_id, session, observed).await,
        None => None,
    };
    let provider_conversation_id = match observed
        .and_then(|observed| observed.provider_conversation_identity)
        .map(|identity| identity.conversation_id)
    {
        Some(current)
            if work_message
                && run_authority
                    .provider_conversation_id
                    .as_ref()
                    .is_some_and(|bound| bound != &current) =>
        {
            // Refusal harm (access): the Host names a different conversation that would receive the person's private message.
            return Err(RUNTIME_CHANGED_WAKE_REASON);
        }
        Some(current) => current,
        None => run_authority
            .provider_conversation_id
            .ok_or("provider_wake_conversation_identity_unavailable")?,
    };
    let request = WorkflowPromptDeliveryRequestV1 {
        runtime_kind_id,
        delivery_idempotency_key,
        session: session.clone(),
        intent: WorkflowPromptDeliveryIntentV1::AgentMessage {
            work_message,
            provider_conversation_id,
            limit_resets_at_ms,
            held_messages,
        },
        handoff,
        start_wait: None,
    };
    Ok(request)
}

/// The most senders a wake names to the Host; the rest are summed into the
/// count. The Host's own bound.
const HELD_MESSAGE_SENDERS: usize = 5;

/// The distinct messages waiting behind the worker's prompt, by sender, as
/// a wake tells the Host: the backlog's held Messages by sender and its held
/// answers to the worker's own Decisions, most first, the five most frequent
/// named and the rest summed into the count. Senders come from the inbox's
/// own records, never from a message's text.
fn held_messages(backlog: &InboxBacklog) -> Option<HeldMessagesV1> {
    let mut senders: Vec<HeldMessagesSenderV1> = backlog
        .held
        .iter()
        .map(|entry| {
            let (agent_id, label) = match &entry.sender {
                SenderSelector::Agent(agent) => (Some(agent.as_str().to_owned()), None),
                SenderSelector::Label(label) => (None, Some(label.clone())),
                SenderSelector::Unknown => (None, None),
            };
            HeldMessagesSenderV1 {
                agent_id,
                label,
                decision_answer: false,
                messages: entry.messages as u64,
            }
        })
        .collect();
    if backlog.held_answers > 0 {
        senders.push(HeldMessagesSenderV1 {
            agent_id: None,
            label: None,
            decision_answer: true,
            messages: backlog.held_answers as u64,
        });
    }
    // Stable: answers follow the senders of as many messages.
    senders.sort_by_key(|sender| std::cmp::Reverse(sender.messages));
    let count: u64 = senders.iter().map(|sender| sender.messages).sum();
    senders.truncate(HELD_MESSAGE_SENDERS);
    (count != 0).then_some(HeldMessagesV1 { count, senders })
}

/// When the limit the Session's provider stopped at resets, as this host's
/// usage readings record it for the login of the Agent bound to the Session.
/// The Host holds the wake until then. Only a typed limit the Host shows and
/// a reading that found the login's window used up count; anything else is
/// unknown, and the wake is written as any other prompt would be.
pub(crate) async fn recorded_limit_reset(
    state: &ServiceState,
    runtime_kind_id: &RuntimeKindIdV1,
    session: &WorkflowSessionGenerationV1,
    observed: &HmuxSessionInspection,
) -> Option<i64> {
    if observed.settled_turn_failure()?.account_recovery_cause()
        != Some(AccountRecoveryCauseV1::Limit)
    {
        return None;
    }
    let [owner] = <[_; 1]>::try_from(
        state
            .store
            .session_binding_authorities(
                runtime_kind_id,
                &session.session_id,
                Some(&session.workspace_id),
                2,
            )
            .await
            .ok()?,
    )
    .ok()?;
    let selection = state
        .store
        .agent_runtime_selection(&owner.binding.agent_id)
        .await
        .ok()??;
    let conversation =
        crate::agent_runtime_transition_apply::terminal_conversation(state, &selection).await;
    let model = crate::agent_runtime_transition_apply::running_model(
        state,
        &selection,
        conversation.as_deref(),
    )
    .await;
    state
        .credential_profiles
        .observe_launch_limit_reset(
            &selection.provider_id,
            &selection.execution_profile,
            model.as_deref(),
            now_ms().ok()?,
        )
        .await
}

/// A partial list cannot say which agents have nothing waiting.
pub(crate) async fn held_at_limit(
    state: &ServiceState,
    now: i64,
) -> Option<Vec<WorkflowSessionGenerationV1>> {
    let queued = state
        .store
        .queued_orchestration_wakes(
            &[HELD_AT_LIMIT_WAKE_REASON, LIMIT_MENU_WAKE_REASON],
            i64::MAX,
            now - WAKE_RETRY_WINDOW_MS,
            WAKE_RETRY_LIMIT,
        )
        .await
        .ok()?;
    if queued.len() >= WAKE_RETRY_LIMIT as usize {
        return None;
    }
    Some(
        eligible_wakes(state, queued)
            .await
            .into_iter()
            .map(|entry| entry.session)
            .collect(),
    )
}

/// The exact Session generation as its Host shows it now, for the
/// conversation it runs and whether its provider is signed out. Claude can
/// move to a new conversation id in the same process, by continuation or
/// /clear; the Host follows it and admits prompts only for that conversation,
/// while the Agent's binding keeps the id it was bound with. The inbox
/// belongs to the Session, so the wake follows the Host. Without a Host
/// observation the binding stays the target, and the Host still decides
/// admission.
async fn observe_session(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Option<HmuxSessionInspection> {
    super::query_hmux_with_lifecycle(
        &state.hmux_identity,
        &session.session_id,
        &session.workspace_id,
        &super::HmuxStopFence {
            runner_principal: session.runner_principal.clone(),
            runner_instance: session.runner_instance.clone(),
            channel_epoch: session.channel_epoch.clone(),
            host_instance_id: session.host_instance_id.clone(),
            terminal_epoch: session.terminal_epoch.clone(),
        },
        false,
    )
    .await
    .ok()
    .filter(|observed| observed.provider_id == session.provider_id.as_str())
}

/// A delivery's receipt ID: this prefix and a SHA-256 in lowercase hex.
const RECEIPT_PREFIX: &str = "delivery-";
/// How many characters of that digest a wake prompt names.
const WAKE_REFERENCE_LEN: usize = 12;

/// The short delivery reference a wake prompt names. Agents read the inbox
/// itself; Codex progress echoes this back, `dure wait --message` matches it
/// to the delivery's receipt, and a view reads the wake's messages by it.
pub(crate) fn wake_reference(receipt_id: &str) -> &str {
    let digest = receipt_id
        .strip_prefix(RECEIPT_PREFIX)
        .unwrap_or(receipt_id);
    digest.get(..WAKE_REFERENCE_LEN).unwrap_or(digest)
}

/// Whether `reference` is one a wake prompt names: what `wake_reference`
/// writes, or the whole receipt ID that wakes from older builds named.
/// Nothing shorter names one delivery.
pub(crate) fn names_one_delivery(reference: &str) -> bool {
    let lower_hex = |text: &str, len: usize| {
        text.len() == len
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    lower_hex(reference, WAKE_REFERENCE_LEN)
        || reference
            .strip_prefix(RECEIPT_PREFIX)
            .is_some_and(|digest| lower_hex(digest, 64))
}

fn wake_effect_ref<'a>(
    identity_parts: impl IntoIterator<Item = &'a str>,
) -> Result<WakeEffectRef, BackendDispatchError> {
    let mut digest = Sha256::new();
    for value in identity_parts {
        digest.update(value.as_bytes());
        digest.update([0]);
    }
    WakeEffectRef::new(format!("wake-effect-{:x}", digest.finalize()))
        .map_err(|_| BackendDispatchError::from("orchestration_wake_receipt_invalid"))
}

async fn record_queued_wake(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    context: &DispatchContextReceipt,
    delivery: &DeliveryReceipt,
    wake_capability: CapabilityRef,
    reason_code: &str,
    claimed_at_ms: i64,
) -> Result<DeliveryReceipt, BackendDispatchError> {
    let held_at_limit =
        reason_code == HELD_AT_LIMIT_WAKE_REASON || reason_code == LIMIT_MENU_WAKE_REASON;
    let watch_for_ready = IMMEDIATE_FLUSH_WAKE_REASONS.contains(&reason_code);
    let reason_code = WakeReasonCode::new(reason_code)
        .map_err(|_| BackendDispatchError::from("orchestration_wake_receipt_invalid"))?;
    let recorded_at_ms = now_ms()
        .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
        .max(claimed_at_ms);
    let queued = transition_wake(
        state,
        context,
        delivery,
        Some(wake_capability),
        DeliveryWakeTransition::QueuedUntilNextTurn { reason_code },
        recorded_at_ms,
    )
    .await?;
    // Time held at a limit does not count against the retry window: it
    // reopens at each hold, so the wake still has its full window once the
    // limit resets or the conversation continues. The wake is already
    // queued; a record that fails only leaves the window where it was, and
    // the next hold records it again.
    if held_at_limit {
        let _ = state
            .store
            .record_held_orchestration_wake(
                &context.target.authority,
                queued.delivery.receipt_id.as_str(),
                recorded_at_ms,
            )
            .await;
    }
    if watch_for_ready && state.wake_watch.watch_session(session) {
        state.phone_hub.nudges().nudge(&session.session_id);
    }
    Ok(queued.delivery)
}

/// The provider is stopped at its sign-in: the wake waits until a person
/// signs in or recovery moves the conversation to another account.
const SIGNED_OUT_WAKE_REASON: &str = "provider_wake_signed_out";

/// Why a backend of 0.3.68 or older queued a wake to an agent that had not run
/// a turn since it started. Now the Host is asked, as for any other agent.
/// Such wakes are retried for their last day, so this goes with the release
/// after the next.
const OLD_FIRST_TURN_WAKE_REASON: &str = "provider_wake_awaits_first_turn";

/// Whether a message may start a `provider_id` agent that sleeps. The Host has
/// to see that the new process rests at its prompt before it types there, and
/// Cursor reports only which conversation it is on until its first turn: one
/// would be started for nothing, so its message waits for the person.
pub(crate) fn reaches_a_fresh_process(provider_id: &str) -> bool {
    provider_id != "cursor"
}

/// The same refusal whether we observe the changed conversation before
/// sending the prompt or the Host catches the change during admission.
const RUNTIME_CHANGED_WAKE_REASON: &str = "hmux_agent_prompt_runtime_changed";

/// The Host held the wake: the provider is stopped at a usage or rate limit
/// that has not reset (`recorded_limit_reset`), and nobody has typed into
/// its terminal since.
const HELD_AT_LIMIT_WAKE_REASON: &str = "hmux_input_held_at_limit";

/// Antigravity's usage-limit menu is open below its prompt: nothing is typed
/// into it, and Dure closes it with bare Escape only once Dure's own reading
/// says the limit has reset and nobody typed into the menu within 60 s (#5049).
pub(crate) const LIMIT_MENU_WAKE_REASON: &str = "hmux_input_limit_menu";

/// Reasons a wake was queued with nothing written that waiting can end: the
/// exact Session was not ready for a prompt yet, moved to a new Session
/// (#2429), or an earlier wake to its inbox was not read yet. Other reasons
/// cannot change by waiting.
pub(crate) const RETRYABLE_WAKE_REASONS: &[&str] = &[
    UNREAD_WAKE_REASON,
    WORK_REBOUND_WAKE_REASON,
    work::CHECK_AT_REST,
    SESSION_REBOUND_WAKE_REASON,
    person::UNAVAILABLE,
    OLD_FIRST_TURN_WAKE_REASON,
    RUNTIME_CHANGED_WAKE_REASON,
    "hmux_input_draft_pending",
    HELD_AT_LIMIT_WAKE_REASON,
    LIMIT_MENU_WAKE_REASON,
    "workflow_prompt_provider_busy",
    SIGNED_OUT_WAKE_REASON,
];

/// Retryable wake reasons that are flushed immediately when the Host pass
/// reports the Session ready to take a prompt (#2410), bypassing the
/// 30 s–5 min retry interval. `UNREAD_WAKE_REASON` stays on its own two-minute
/// earlier-wake window (`unread::UNREAD_WAKE_WINDOW_MS`).
const IMMEDIATE_FLUSH_WAKE_REASONS: &[&str] = &[
    WORK_REBOUND_WAKE_REASON,
    work::CHECK_AT_REST,
    SESSION_REBOUND_WAKE_REASON,
    person::UNAVAILABLE,
    OLD_FIRST_TURN_WAKE_REASON,
    RUNTIME_CHANGED_WAKE_REASON,
    "hmux_input_draft_pending",
    HELD_AT_LIMIT_WAKE_REASON,
    LIMIT_MENU_WAKE_REASON,
    "workflow_prompt_provider_busy",
    SIGNED_OUT_WAKE_REASON,
];
const WAKE_RETRY_TICK: Duration = Duration::from_secs(15);
const WAKE_RETRY_MIN_INTERVAL_MS: i64 = 30_000;
const WAKE_RETRY_MAX_INTERVAL_MS: i64 = 5 * 60_000;
pub(crate) const WAKE_RETRY_WINDOW_MS: i64 = 24 * 60 * 60_000;
const WAKE_RETRY_LIMIT: u32 = 256;
const WAKE_RETRY_ATTEMPTS_PER_TICK: usize = 8;

/// The wait between attempts grows with the message's age, so a Session that
/// stays busy is probed less often while a fresh message is not left waiting.
fn retry_interval_ms(age_ms: i64) -> i64 {
    (age_ms / 10).clamp(WAKE_RETRY_MIN_INTERVAL_MS, WAKE_RETRY_MAX_INTERVAL_MS)
}

/// A queued wake used to wait for the worker's next turn, but nothing starts
/// that turn for an idle worker. Flush a Session's queued wakes immediately
/// when the Host pass sees its turn end, its prompt ready, its provider
/// first report, or its inbox move to a new Session (#2410, #2429); keep the
/// 15 s poll as a fallback until the retry window closes (24 hours from the
/// message's opening, or from the Host's last hold at a limit / rebind).
pub(crate) async fn retry_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(WAKE_RETRY_TICK);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut runtime_changes = state
        .agent_runtime_changes
        .feed_with_coalesce(Duration::ZERO);
    let mut attempted = HashMap::new();
    let mut unread_alerts = unread_alert::UnreadAlertTracker::default();
    let mut synced_startup = false;
    let mut deadline = None;
    loop {
        if !synced_startup && state.is_mutation_authority() {
            if let Ok(now) = now_ms() {
                sync_watched_sessions(&state, now, false).await;
            }
            synced_startup = true;
        }
        enum WakeTrigger {
            Poll,
            Flush,
            RuntimeChanged,
            Digest,
        }
        let trigger = tokio::select! {
            _ = interval.tick() => WakeTrigger::Poll,
            _ = async {
                match deadline {
                    Some(at)=>tokio::time::sleep_until(at).await,
                    None=>std::future::pending().await,
                }
            } => WakeTrigger::Digest,
            () = state.wake_watch.flush_notified() => WakeTrigger::Flush,
            Ok(_) = runtime_changes.next() => WakeTrigger::RuntimeChanged,
        };
        if !state.is_mutation_authority() {
            deadline = None;
            continue;
        }
        let Ok(now) = now_ms() else { continue };
        match trigger {
            WakeTrigger::Digest => flush_digests(&state, now, None).await,
            WakeTrigger::Poll => {
                retry_queued_wakes(&state, now, &mut attempted).await;
                sync_watched_sessions(&state, now, false).await;
                unread_alert::maybe_check(&state, now, &mut unread_alerts).await;
            }
            WakeTrigger::Flush => {
                let sessions = state.wake_watch.take_flush_due();
                flush_session_wakes(&state, now, &sessions, &mut attempted).await;
                sync_watched_sessions(&state, now, false).await;
            }
            WakeTrigger::RuntimeChanged => {
                sync_watched_sessions(&state, now, true).await;
            }
        }
        // A hold announces a runtime change. Recompute from the Events,
        // including at startup. A refused prompt waits for the next poll.
        deadline = eligible_wake_digests(&state, None)
            .await
            .ok()
            .and_then(|digests| {
                let now = now_ms().ok()?;
                digests
                    .into_iter()
                    .map(|d| d.due_at_ms)
                    .filter(|&at| at > now)
                    .min()
                    .map(|at| {
                        tokio::time::Instant::now() + Duration::from_millis((at - now) as u64)
                    })
            });
    }
}

/// Synchronizes `state.wake_watch` with the Sessions that currently hold
/// immediate-flush queued wakes in SQLite. When `flush_rebound` is `true`
/// (after a runtime change such as restart, account switch, or resume),
/// newly rebound Sessions are also flushed at once (#2429).
async fn sync_watched_sessions(state: &ServiceState, now: i64, flush_rebound: bool) {
    let Ok(queued) = state
        .store
        .queued_orchestration_wakes(
            IMMEDIATE_FLUSH_WAKE_REASONS,
            i64::MAX,
            now - WAKE_RETRY_WINDOW_MS,
            WAKE_RETRY_LIMIT,
        )
        .await
    else {
        return;
    };
    let sessions: Vec<&WorkflowSessionGenerationV1> =
        queued.iter().map(|entry| &entry.session).collect();
    state.wake_watch.sync_sessions(&sessions);
    if flush_rebound {
        for entry in &queued {
            if entry
                .delivery
                .wake
                .as_ref()
                .and_then(|wake| wake.reason_code.as_ref())
                .is_some_and(|reason| {
                    matches!(
                        reason.as_str(),
                        SESSION_REBOUND_WAKE_REASON | WORK_REBOUND_WAKE_REASON
                    )
                })
            {
                state.wake_watch.request_flush_session(&entry.session);
            }
        }
    }
}

/// Immediately flushes queued wakes belonging to `sessions`, bypassing the
/// 30 s–5 min retry interval (#2410).
pub(crate) async fn flush_session_wakes(
    state: &ServiceState,
    now: i64,
    sessions: &BTreeSet<SessionWatchKey>,
    attempted: &mut HashMap<String, i64>,
) {
    if sessions.is_empty() {
        return;
    }
    let Ok(queued) = state
        .store
        .queued_orchestration_wakes(
            IMMEDIATE_FLUSH_WAKE_REASONS,
            i64::MAX,
            now - WAKE_RETRY_WINDOW_MS,
            WAKE_RETRY_LIMIT,
        )
        .await
    else {
        return;
    };
    let queued = eligible_wakes(state, queued).await;
    let due: Vec<_> = queued
        .iter()
        .filter(|entry| sessions.contains(&SessionWatchKey::of_session(&entry.session)))
        .filter(|entry| !checking_at_rest(entry, now))
        .collect();
    retry_round(state, now, attempted, due).await;
}

/// `attempted` remembers attempts that left no wake transition, such as a
/// Session that could not be observed. Losing it on restart only makes the
/// next attempt sooner.
pub(crate) async fn retry_queued_wakes(
    state: &ServiceState,
    now: i64,
    attempted: &mut HashMap<String, i64>,
) {
    flush_digests(state, now, None).await;
    let Ok(queued) = state
        .store
        .queued_orchestration_wakes(
            RETRYABLE_WAKE_REASONS,
            now - WAKE_RETRY_MIN_INTERVAL_MS,
            now - WAKE_RETRY_WINDOW_MS,
            WAKE_RETRY_LIMIT,
        )
        .await
    else {
        return;
    };
    let queued = eligible_wakes(state, queued).await;
    attempted.retain(|receipt_id, _| {
        queued
            .iter()
            .any(|queued| queued.delivery.receipt_id.as_str() == receipt_id)
    });
    let due = queued.iter().filter(|queued| {
        let last_attempt = queued
            .delivery
            .wake
            .as_ref()
            .map_or(0, |wake| wake.updated_at_ms)
            .max(
                attempted
                    .get(queued.delivery.receipt_id.as_str())
                    .copied()
                    .unwrap_or(0),
            );
        now - last_attempt >= retry_interval_ms(now - queued.opened_at_ms)
    });
    let due: Vec<_> = due.filter(|entry| !checking_at_rest(entry, now)).collect();
    retry_round(state, now, attempted, due).await;
}

/// Returns one pending digest per inbox using the oldest batched message that
/// is still allowed to wake the agent (skipping messages from stopped remote
/// links so they neither wake on their own nor hold back later messages).
pub(crate) async fn eligible_wake_digests(
    state: &ServiceState,
    only: Option<&dure_app::AgentIdV1>,
) -> Result<Vec<dure_app_sqlite::WakeDigest>, dure_app::DomainStoreErrorV1> {
    let digests = state.store.wake_digests(only).await?;
    if digests.iter().all(|d| remote_profile(&d.first).is_none()) {
        return Ok(digests);
    }
    let reaching = crate::client_link::reaching_profile_tags(state).await;
    state
        .store
        .wake_digests_where(only, |interaction_id| {
            interaction_id
                .and_then(crate::client_link::remote_message_profile_tag)
                .is_none_or(|profile| {
                    reaching
                        .as_ref()
                        .is_some_and(|reaching| reaching.contains(profile))
                })
        })
        .await
}

/// A digest has no retry horizon. It stays due until a prompt is
/// written, its outcome becomes uncertain, or the inbox is read.
pub(super) async fn flush_digests(
    state: &ServiceState,
    now: i64,
    only: Option<&dure_app::AgentIdV1>,
) {
    use crate::agent_runtime_transition_apply::deferred;
    let Ok(digests) = eligible_wake_digests(state, only).await else {
        return;
    };
    for digest in digests.into_iter().filter(|d| d.due_at_ms <= now) {
        let agent = &digest.agent_id;
        let mut first = digest.first;
        if let Some(rest) = deferred::rests_for_a_message(state, agent).await {
            if rest.session != first.session
                || !matches!(
                    deferred::wake_for_kept_message(
                        state,
                        agent,
                        dure_app::AgentStartCauseV1::Message
                    )
                    .await,
                    Ok(true)
                )
            {
                continue;
            }
            // The new Session has a new endpoint fence.
            let Ok(fresh) = eligible_wake_digests(state, Some(agent)).await else {
                continue;
            };
            let Some(moved) = fresh.into_iter().find(|d| d.due_at_ms <= now) else {
                continue;
            };
            first = moved.first;
        }
        let _ = retry_queued_wake(state, &first).await;
        state.agent_runtime_changes.announce(agent);
        state.compactions.queue_changed(agent);
    }
}

/// An exact exit leaves every receipt on that generation waiting for the
/// next session move. Remember the interval, but reserve the eight attempts
/// for other sessions. An unreachable Host alone never proves exit.
async fn retry_round(
    state: &ServiceState,
    now: i64,
    attempted: &mut HashMap<String, i64>,
    due: Vec<&QueuedOrchestrationWakeV1>,
) {
    let mut exited = BTreeSet::new();
    let mut limit_menu_held = BTreeMap::new();
    let mut remaining = WAKE_RETRY_ATTEMPTS_PER_TICK;
    for queued in due {
        if crate::child_result_delivery::awaiting_first_pass(state, queued).await {
            continue;
        }
        attempted.insert(queued.delivery.receipt_id.to_string(), now);
        let session = SessionWatchKey::of_session(&queued.session);
        if exited.contains(&session) {
            continue;
        }
        if let Some(authority) = limit_menu_held.get(&session) {
            if queued
                .delivery
                .wake
                .as_ref()
                .and_then(|wake| wake.reason_code.as_ref())
                .is_some_and(|code| code.as_str() == LIMIT_MENU_WAKE_REASON)
            {
                let _ = state
                    .store
                    .record_held_orchestration_wake(
                        authority,
                        queued.delivery.receipt_id.as_str(),
                        now,
                    )
                    .await;
            }
            continue;
        }
        match retry_queued_wake(state, queued).await {
            Ok(Some(authority)) => {
                limit_menu_held.insert(session, authority);
            }
            Ok(None) => {}
            Err(error)
                if error.code == "orchestration_generation_conflict"
                    && error
                        .details
                        .as_ref()
                        .is_some_and(|details| details["reasonCode"] == "hmux_session_exited") =>
            {
                exited.insert(session);
                continue;
            }
            Err(_) => {}
        }
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
}

async fn eligible_wakes(
    state: &ServiceState,
    queued: Vec<QueuedOrchestrationWakeV1>,
) -> Vec<QueuedOrchestrationWakeV1> {
    // A remote backend's message wakes its agent only while the consent it
    // came under holds: once it stops, the message waits in the inbox
    // without starting a turn (#1799).
    let reaching = if queued.iter().any(|queued| remote_profile(queued).is_some()) {
        crate::client_link::reaching_profile_tags(state).await
    } else {
        None
    };
    queued
        .into_iter()
        .filter(|queued| {
            remote_profile(queued).is_none_or(|profile| {
                reaching
                    .as_ref()
                    .is_some_and(|reaching| reaching.contains(profile))
            })
        })
        .collect()
}

/// The profile tag of the remote backend whose message `queued` is a wake
/// of, if it is one.
fn remote_profile(queued: &QueuedOrchestrationWakeV1) -> Option<&str> {
    crate::client_link::remote_message_profile_tag(queued.interaction_id.as_deref()?)
}

fn checking_at_rest(queued: &QueuedOrchestrationWakeV1, now: i64) -> bool {
    queued.delivery.wake.as_ref().is_some_and(|wake| {
        wake.reason_code
            .as_ref()
            .is_some_and(|reason| reason.as_str() == work::CHECK_AT_REST)
            && now - wake.updated_at_ms < work::CHECK_WINDOW_MS
    })
}

async fn retry_queued_wake(
    state: &ServiceState,
    queued: &QueuedOrchestrationWakeV1,
) -> Result<Option<agent_orchestration::domain::AuthorityScope>, BackendDispatchError> {
    // At rest the change its Agent keeps goes first (#3902). A prompt held
    // for the session that change ends follows the Agent to its new one.
    if !crate::agent_runtime_at_rest::before_prompt(state, &queued.session).await {
        return Ok(None);
    }
    let context = super::exact_orchestration_context(state, &queued.session).await?;
    // A rebound Dispatch addresses a successor endpoint; its own deliveries
    // carry their own wakes.
    if !addressed_to(&queued.delivery, &context) {
        return Ok(None);
    }
    let wake_capability = context
        .wake_capability
        .clone()
        .ok_or_else(|| BackendDispatchError::from("orchestration_wake_capability_missing"))?;
    let reason = queued
        .delivery
        .wake
        .as_ref()
        .and_then(|wake| wake.reason_code.as_ref())
        .map(|code| code.as_str());
    let order = if reason == Some(agent_orchestration::contract::BATCH_WAKE_REASON) {
        work::Order::Batch
    } else if matches!(reason, Some(WORK_REBOUND_WAKE_REASON | work::CHECK_AT_REST)) {
        if let Some(first) = work::first_waiting(state, &queued.session).await
            && addressed_to(&first, &context)
        {
            let submitted = claim_and_deliver(
                state,
                &queued.session,
                &context,
                &first,
                wake_capability.clone(),
                work::Order::BeforeReplay,
            )
            .await?;
            if !submitted
                .wake
                .as_ref()
                .is_some_and(|wake| wake.state == DeliveryWakeState::Triggered)
            {
                return Ok(None);
            }
        }
        work::Order::Resumed {
            moved_at: queued.held_at_ms.unwrap_or(i64::MAX),
            expired: reason == Some(work::CHECK_AT_REST),
        }
    } else {
        work::Order::Normal
    };
    let delivery = claim_and_deliver(
        state,
        &queued.session,
        &context,
        &queued.delivery,
        wake_capability,
        order,
    )
    .await?;
    let still_at_limit_menu = delivery.wake.as_ref().is_some_and(|wake| {
        wake.state == DeliveryWakeState::QueuedUntilNextTurn
            && wake
                .reason_code
                .as_ref()
                .is_some_and(|code| code.as_str() == LIMIT_MENU_WAKE_REASON)
    });
    Ok(still_at_limit_menu.then_some(context.target.authority))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_orchestration::contract::SenderBacklog;
    use agent_orchestration::domain::{DeliveryReceiptId, EventCursor, SenderAgentRef};

    fn backlog(held: Vec<(SenderSelector, usize)>) -> InboxBacklog {
        InboxBacklog {
            messages: 40,
            oldest_recorded_at_ms: 1_000,
            through: EventCursor::new(40),
            senders: Vec::new(),
            named: DeliveryReceiptId::new("delivery-0123456789abcdef").unwrap(),
            held: held
                .into_iter()
                .map(|(sender, messages)| SenderBacklog { sender, messages })
                .collect(),
            held_answers: 0,
            unread_wake_at_ms: None,
        }
    }

    fn agent(id: &str) -> SenderSelector {
        SenderSelector::Agent(SenderAgentRef::new(id).unwrap())
    }

    fn sender(
        agent_id: Option<&str>,
        label: Option<&str>,
        decision_answer: bool,
        messages: u64,
    ) -> HeldMessagesSenderV1 {
        HeldMessagesSenderV1 {
            agent_id: agent_id.map(str::to_owned),
            label: label.map(str::to_owned),
            decision_answer,
            messages,
        }
    }

    #[test]
    fn a_message_starts_no_agent_whose_rest_shows_only_after_a_turn() {
        assert!(!reaches_a_fresh_process("cursor"));
        for provider in ["antigravity", "claude", "codex"] {
            assert!(reaches_a_fresh_process(provider));
        }
    }

    #[test]
    fn a_wake_an_older_backend_queued_until_the_first_turn_is_still_retried() {
        for reasons in [RETRYABLE_WAKE_REASONS, IMMEDIATE_FLUSH_WAKE_REASONS] {
            assert!(reasons.contains(&OLD_FIRST_TURN_WAKE_REASON));
        }
    }

    #[test]
    fn a_wake_reference_is_what_a_prompt_names_and_nothing_shorter() {
        let receipt = format!("delivery-{}", "0a".repeat(32));
        assert!(names_one_delivery(wake_reference(&receipt)));
        assert!(names_one_delivery(&receipt));
        for other in [
            "a",
            "0a0a0a0a0a0",
            "0A0A0A0A0A0A",
            "0a0a0a0a0a0g",
            "0a0a0a0a0a0a0",
            "delivery-0a0a0a0a0a0a",
        ] {
            assert!(!names_one_delivery(other), "{other}");
        }
    }

    #[test]
    fn a_wake_tells_the_host_the_distinct_held_messages_and_the_five_most_frequent_senders() {
        let mut held = backlog(vec![
            (agent("agent-lead"), 8),
            (SenderSelector::Label("nightly".into()), 3),
            (SenderSelector::Unknown, 2),
            (agent("agent-a"), 1),
            (agent("agent-b"), 1),
        ]);
        held.held_answers = 2;
        let held = held_messages(&held).unwrap();
        assert_eq!(
            held.count, 17,
            "every held message and answer, the unnamed senders' too"
        );
        assert_eq!(
            held.senders,
            vec![
                sender(Some("agent-lead"), None, false, 8),
                sender(None, Some("nightly"), false, 3),
                sender(None, None, false, 2),
                sender(None, None, true, 2),
                sender(Some("agent-a"), None, false, 1),
            ],
            "answers are their own kind, after the senders of as many"
        );

        let mut answers_only = backlog(Vec::new());
        answers_only.held_answers = 1;
        assert_eq!(
            held_messages(&answers_only).map(|held| held.senders),
            Some(vec![sender(None, None, true, 1)])
        );
        assert_eq!(
            held_messages(&backlog(Vec::new())),
            None,
            "a backlog with nothing held says nothing"
        );
    }
}
