//! A queue belongs to the conversation across turns and runtime changes.
//! Only the waiting agent's backend can see both the queue and its holds.
use super::*;
use crate::{
    agent_conversation_outcome::{
        ChatRuntime, ConversationOutcome, OUTCOME_TAIL_ROWS, latest_turn_completed, read_tail,
    },
    agent_inbox::{Attempt, Away},
    agent_runtime_projection::{AgentRuntimeObservedV1 as Observed, read_unwaited},
    agent_runtime_transition_apply::deferred::require_wake_available,
    agent_spawn_parent_claim::{CurrentBinding, current_binding},
    limit_stop::{self, LimitRecovery},
};
use dure_app::{
    AgentClientMessageIdV1, AgentInputReceiptV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentQueuedInputPageV1, AgentQueuedTurnStateV1,
    AgentQueuedTurnStore, AgentRuntimeBindingAuthorityV1, AgentTimelineCursorV1,
    AgentTimelineEpochV1, AgentTimelinePageV1, AgentTimelineStore, DomainStoreErrorV1,
};
use dure_app_sqlite::ContextStep;
use sha2::{Digest, Sha256};
use std::time::Duration;

const LONG_WAIT: i64 = 2 * 60 * 60 * 1_000;

pub(super) struct Pile {
    session: AgentInteractionSessionIdV1,
    epoch: AgentTimelineEpochV1,
    through: i64,
}

impl Pile {
    fn prefix(&self, id: &AgentIdV1) -> String {
        let key = format!(
            "{}:{}:{}",
            id.as_str(),
            self.session.as_str(),
            self.epoch.as_str()
        );
        format!("queue-wait-{:x}-", Sha256::digest(key))
    }
}

impl Pending {
    // A changed recipient releases its subjects. The existing at-rest tick
    // only releases timed retries, never a stopped or blocked recipient.
    pub(super) fn retry_queue(&self, changed: Option<&AgentIdV1>) {
        let now = now_ms().ok();
        self.queue
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|id, wait| {
                let due = match changed {
                    Some(manager) => &wait.recipient == manager,
                    None => wait
                        .deferred
                        .zip(now)
                        .is_some_and(|(after, now)| after <= now),
                };
                if due {
                    self.mark(id, Change::Queue);
                }
                !due
            });
    }
}

impl Compactions {
    #[cfg(test)]
    pub(crate) fn queue_is_settled(&self, id: &AgentIdV1) -> bool {
        self.settled_queues.lock().unwrap().contains_key(id)
    }

    // A drain and refill may coalesce into one event. Only overlapping
    // inputs in the same timeline extend the pile we already reported.
    fn already_settled(&self, id: &AgentIdV1, pile: &Pile, oldest: i64) -> bool {
        let mut settled = self
            .settled_queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(prior) = settled.get_mut(id)
            && prior.session == pile.session
            && prior.epoch == pile.epoch
            && oldest <= prior.through
        {
            prior.through = prior.through.max(pile.through);
            return true;
        }
        settled.remove(id);
        false
    }

    pub(crate) fn queue_changed(&self, id: &AgentIdV1) {
        self.pending.mark(id, Change::Queue);
    }

    pub(super) fn forget_queue(&self, id: &AgentIdV1) {
        self.queue_deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        self.settled_queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        self.pending.queue.forget(id);
    }

    fn schedule_queue(&self, id: &AgentIdV1, deadline: i64, now: i64) {
        let mut deadlines = self
            .queue_deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if now >= deadline {
            deadlines.remove(id);
        } else if deadlines.insert(id.clone(), deadline) != Some(deadline) {
            self.pending.ready.notify_one();
        }
    }

    pub(super) async fn queue_deadline(&self) {
        let next = self
            .queue_deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .min()
            .copied();
        let Some(at) = next else {
            return std::future::pending().await;
        };
        // Compare wall time again after sleep, including laptop suspend.
        let delay = at
            .saturating_sub(now_ms().unwrap_or_default())
            .clamp(0, 60_000);
        tokio::time::sleep(Duration::from_millis(delay as u64)).await;
        let Ok(now) = now_ms() else { return };
        self.queue_deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|id, at| {
                if *at <= now {
                    self.queue_changed(id);
                }
                *at > now
            });
    }
}

pub(super) async fn seed(state: &ServiceState) {
    let service = &state.compactions;
    if let Ok(ids) = state.store.agents_with_queued_turns().await {
        for id in ids {
            service.queue_changed(&id);
        }
    }
    // A missed notification can also have emptied a queue.
    for id in service
        .queue_deadlines
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .keys()
    {
        service.queue_changed(id);
    }
    for id in service
        .settled_queues
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .keys()
    {
        service.queue_changed(id);
    }
    let mut waiting = service
        .pending
        .queue
        .waiting
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    for id in waiting.keys() {
        service.queue_changed(id);
    }
    waiting.clear();
}

async fn eligible(
    state: &ServiceState,
    page: &AgentTimelinePageV1,
    now: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let id = &page.binding.agent_id;
    if !page.pending_requests.is_empty()
        || ConversationOutcome::read(page, &state.agent_conversation_runtimes)
            .activity
            .person_wait
            .is_some()
        || page
            .recovery
            .as_ref()
            .is_some_and(|attempt| attempt.stopped.is_none())
        || state.store.wake_batch(id).await?.is_some()
        || !crate::interaction_wake::eligible_wake_digests(state, Some(id))
            .await?
            .is_empty()
        || state.store.context_action(id).await?.is_some_and(|job| {
            !matches!(
                job.step,
                ContextStep::Failed(_) | ContextStep::Uncertain(_) | ContextStep::Draining
            )
        })
    {
        return Ok(false);
    }
    // A nonempty queue itself counts as working, masking error attention.
    if page.active_turn.is_none()
        && page
            .latest_failure
            .as_ref()
            .is_some_and(|failure| limit_stop::is_limit(failure.reason))
        && !limit_stop::chat_reading(state, page, now)
            .await?
            .is_some_and(|reading| reading.stop.recovery == LimitRecovery::OnAnotherAccount)
    {
        return Ok(false);
    }
    Ok(!crate::agent_recovery::awaits_quota_reading(state, id, now)
        .await
        .unwrap_or(false))
}

fn runs_chat(
    authority: &AgentRuntimeBindingAuthorityV1,
    binding: &AgentInteractionBindingV1,
) -> bool {
    matches!(authority, AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current }
        if current.same_runtime_authority(binding))
}

async fn can_run(
    state: &ServiceState,
    observed: &Observed,
    binding: &AgentInteractionBindingV1,
) -> bool {
    match observed {
        Observed::Stable { authority, .. } => runs_chat(authority, binding),
        Observed::Transitioning { transition, .. }
            if transition.is_resting()
                && transition
                    .dormant_conversation()
                    .is_some_and(|chat| chat.same_runtime_authority(binding)) =>
        {
            let runtime = ChatRuntime::Dormant {
                binding: binding.clone(),
                resting_since_ms: observed.resting_since_ms(),
                after_failure: observed.resting_failure(),
            };
            !runtime.rests_at_limit() && require_wake_available(state, transition).await.is_ok()
        }
        _ => false,
    }
}

fn body(id: &AgentIdV1, count: i64, elapsed: i64, ended: bool) -> String {
    let age = notice::duration(elapsed / 1_000);
    let waiting = if count == 1 {
        format!("1 message has been waiting for this agent, for {age}.")
    } else {
        format!("{count} messages have been waiting for this agent, the oldest for {age}.")
    };
    let turn = if ended {
        "A turn has ended since it began waiting."
    } else {
        "No turn has ended since it began waiting."
    };
    format!(
        "{waiting} {turn}\n\nRun `dure inspect {id}` to check the waiting queue or `dure transcript {id}` to read the conversation. Dure won't tell you again until all waiting messages go through."
    )
}

// read_tail includes the first 64 queued inputs, independently of its row
// limit. Inspect subsequent pages of both the subject and manager queues.
async fn visit_queue(
    state: &ServiceState,
    first: &AgentQueuedInputPageV1,
    mut visit: impl FnMut(&dure_app::AgentQueuedInputV1),
) -> Result<(), DomainStoreErrorV1> {
    first.inputs.iter().for_each(&mut visit);
    let mut next = first.next_after;
    while let Some(after) = next {
        let page = state
            .store
            .read_queued_agent_turns(&first.interaction_session_id, after)
            .await?;
        page.inputs.iter().for_each(&mut visit);
        next = page.next_after;
    }
    Ok(())
}

async fn previous(
    state: &ServiceState,
    manager: &AgentIdV1,
    prefix: &str,
    oldest: i64,
) -> Result<bool, DomainStoreErrorV1> {
    if state
        .store
        .last_notice(&format!("message.{prefix}"))
        .await?
        .is_some_and(|(seq, _, _)| seq >= oldest)
    {
        return Ok(true);
    }
    let Some(binding) = state.store.agent_interaction_for_agent(manager).await? else {
        return Ok(false);
    };
    let session = &binding.interaction_session_id;
    let overlaps = |key: &str| {
        let mut key = key;
        while let Some(original) = dure_app::refused_steer_original_id(key) {
            key = original;
        }
        key.strip_prefix(prefix)
            .and_then(|seq| seq.parse::<i64>().ok())
            .is_some_and(|seq| seq >= oldest)
    };
    for key in state
        .store
        .latest_inputs_with_prefix(session, prefix)
        .await?
    {
        if overlaps(&key)
            && let Ok(input) = AgentClientMessageIdV1::new(key)
        {
            match state.agent_conversations.kept(session, &input).await {
                Ok(Some(AgentInputReceiptV1::Turn { receipt }))
                    if matches!(
                        Advice::from_receipt(&receipt),
                        Advice::Accepted | Advice::Unknown
                    ) =>
                {
                    return Ok(true);
                }
                Ok(Some(AgentInputReceiptV1::Queued { receipt }))
                    if receipt.state != AgentQueuedTurnStateV1::Canceled =>
                {
                    return Ok(true);
                }
                Err(error) => {
                    return Err(DomainStoreErrorV1::Unavailable {
                        entity: "agent_input",
                        id: input.to_string(),
                        reason: error.code().into(),
                    });
                }
                _ => {}
            }
        }
    }
    let queue = state.store.read_queued_agent_turns(session, 0).await?;
    let mut found = false;
    visit_queue(state, &queue, |input| {
        found |= overlaps(input.client_message_id.as_str())
    })
    .await?;
    Ok(found)
}

async fn alive(state: &ServiceState, binding: &AgentInteractionBindingV1) -> bool {
    match read_unwaited(state, &binding.agent_id).await {
        Ok((Observed::Transitioning { transition, .. }, _)) => transition
            .dormant_conversation()
            .is_some_and(|chat| chat.same_runtime_authority(binding)),
        Ok((Observed::Stable { authority, .. }, _)) if runs_chat(&authority, binding) => {
            read_tail(&state.store, binding, OUTCOME_TAIL_ROWS)
                .await
                .ok()
                .flatten()
                .is_some_and(|page| {
                    ConversationOutcome::from_page(&page)
                        .exit_to_report()
                        .is_none()
                })
        }
        _ => false,
    }
}

async fn send(state: &ServiceState, recipient: &AgentIdV1, message: InboxMessage) -> Advice {
    let target = ChildParent::Agent {
        agent_id: recipient.clone(),
        session: match current_binding(state, recipient).await {
            CurrentBinding::Terminal(session) => Some(session),
            _ => None,
        },
    };
    let inbox = match AgentInbox::waking(state, &target).await {
        Ok(Some(inbox)) => inbox,
        Ok(None) => return Advice::Wait,
        Err(error) if Away::of(&error) == Some(Away::Silent) => return Advice::RetryTerminal,
        Err(_) => return Advice::WaitForChange,
    };
    let typed = match &inbox {
        AgentInbox::Conversation(binding) if !alive(state, binding).await => {
            return Advice::WaitForChange;
        }
        // Typing leaves no durable receipt. A restart could wake it again.
        AgentInbox::Resting(resting) if !resting.has_inbox => return Advice::WaitForChange,
        AgentInbox::Terminal(session) => {
            let ready = state
                .compactions
                .terminals
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(recipient)
                .filter(|t| t.generation == session.terminal_epoch)
                .map(|t| t.ready || t.idle);
            let ready = match ready {
                Some(ready) => ready,
                None => {
                    let Ok(host) = crate::agent_inbox::prompt_host(state, session).await else {
                        return Advice::RetryTerminal;
                    };
                    host.agent_runtime_state.is_some_and(|runtime| {
                        crate::agent_inbox::accepts_advice(&runtime)
                            || runtime.ready_for_wake(&session.terminal_epoch)
                    })
                }
            };
            if !ready {
                return Advice::WaitForChange;
            }
            Some(message.ids.input_id.clone())
        }
        _ => None,
    };
    if inbox.deliver(state, message).await.is_err() {
        return Advice::RetryTerminal;
    }
    if typed.is_some_and(|key| state.typed_messages.attempt(&key) != Attempt::Accepted) {
        return Advice::Unknown;
    }
    Advice::Accepted
}

pub(crate) async fn check(state: &ServiceState, id: &AgentIdV1, now: i64) {
    if let Err(error) = inspect(state, id, now).await {
        tracing::warn!(agent_id=%id, %error, "could not check the waiting queue");
    }
}

async fn inspect(state: &ServiceState, id: &AgentIdV1, now: i64) -> Result<(), DomainStoreErrorV1> {
    let service = &state.compactions;
    let pending = &service.pending.queue;
    let Some(binding) = state.store.agent_interaction_for_agent(id).await? else {
        service.forget_queue(id);
        return Ok(());
    };
    let session = &binding.interaction_session_id;
    let Some(wait) = state
        .store
        .queued_input_waits(std::slice::from_ref(session))
        .await?
        .remove(session)
        .filter(|wait| wait.count > 0)
    else {
        service.forget_queue(id);
        return Ok(());
    };
    let Ok((observed, _)) = read_unwaited(state, id).await else {
        return Ok(());
    };
    if observed.is_removed() {
        service.forget_queue(id);
        return Ok(());
    }
    let deadline = wait.since_ms.saturating_add(LONG_WAIT);
    service.schedule_queue(id, deadline, now);
    if now < deadline {
        pending.forget(id);
        // A partial drain may leave only younger inputs. Keep tracking
        // overlap even when there is no notice to send yet.
        if !service
            .settled_queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(id)
        {
            return Ok(());
        }
    }
    let Some(page) = read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS).await? else {
        return Ok(());
    };
    let Some(first) = page.queued_inputs.inputs.first() else {
        return Ok(());
    };
    let mut max_seq = first.sequence;
    let mut count = 0;
    visit_queue(state, &page.queued_inputs, |input| {
        count += 1;
        max_seq = input.sequence;
    })
    .await?;
    if count != wait.count {
        // The queue changed between reads. Its notification will refresh it.
        return Ok(());
    }
    let Some(AgentInputReceiptV1::Queued { receipt }) = state
        .store
        .inspect_agent_input(session, &first.client_message_id)
        .await?
    else {
        return Ok(());
    };
    if receipt.state != AgentQueuedTurnStateV1::Queued {
        return Ok(());
    }
    // A handover can carry a waiting input into a different timeline.
    // Its queue position belongs to the epoch where it began waiting.
    let cursor = receipt.timeline_cursor;
    let pile = Pile {
        session: session.clone(),
        epoch: cursor.epoch.clone(),
        through: max_seq,
    };
    if service.already_settled(id, &pile, first.sequence) || now < deadline {
        return Ok(());
    }
    let Ok(Some(recipient)) = crate::agent_manager::manager_of(&state.store, id).await else {
        pending.forget(id);
        return Ok(());
    };
    if pending
        .waiting
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(id)
        .is_some_and(|target| target.recipient == recipient)
    {
        return Ok(());
    }
    pending.forget(id);
    if !can_run(state, &observed, &page.binding).await || !eligible(state, &page, now).await? {
        return Ok(());
    }
    let prefix = pile.prefix(id);
    if previous(state, &recipient, &prefix, first.sequence).await?
        || notify(
            state,
            &page,
            &cursor,
            &recipient,
            format!("{prefix}{max_seq}"),
            wait,
            now,
        )
        .await?
    {
        service
            .settled_queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.clone(), pile);
    }
    Ok(())
}

async fn notify(
    state: &ServiceState,
    page: &AgentTimelinePageV1,
    cursor: &AgentTimelineCursorV1,
    recipient: &AgentIdV1,
    input_id: String,
    wait: dure_app::AgentQueuedInputWaitV1,
    now: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let id = &page.binding.agent_id;
    let pending = &state.compactions.pending.queue;
    // A busy provider gives an input back at its original place, with a
    // newer receipt. A turn may have ended between those two rows.
    let first = &page.queued_inputs.inputs[0];
    let ended = latest_turn_completed(&state.store, &page.binding)
        .await?
        .is_some_and(|seq| {
            cursor.epoch != page.binding.timeline_epoch || seq > cursor.sequence.min(first.sequence)
        });
    let message = InboxMessage {
        ids: InboxMessageIds {
            interaction_id: format!("message.{input_id}"),
            input_id,
        },
        title: format!("Dure · {}", id.as_str()),
        markdown: body(id, wait.count, now.saturating_sub(wait.since_ms), ended),
        from: None,
        hearing: Hearing::NextStep,
        chat_notice: None,
    };
    pending.wait_for(id, recipient);
    match send(state, recipient, message).await {
        Advice::WaitForChange => Ok(false),
        Advice::RetryTerminal => {
            if let Some(target) = pending
                .waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_mut(id)
            {
                target.deferred = Some(now.saturating_add(300_000));
            }
            Ok(false)
        }
        result => {
            pending.forget(id);
            Ok(matches!(result, Advice::Accepted | Advice::Unknown))
        }
    }
}
