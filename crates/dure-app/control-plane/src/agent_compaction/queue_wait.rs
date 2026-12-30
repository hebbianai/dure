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
    AgentInteractionSessionIdV1, AgentQueuedInputWaitV1, AgentQueuedTurnStateV1,
    AgentQueuedTurnStore, AgentRuntimeBindingAuthorityV1, AgentTimelineEpochV1,
    AgentTimelinePageV1, AgentTimelineStore, DomainStore, DomainStoreErrorV1,
};
use dure_app_sqlite::{ContextStep, QueuedInputPosition};
use sha2::{Digest, Sha256};
use std::time::Duration;

const LONG_WAIT: i64 = 2 * 60 * 60 * 1_000;

pub(super) struct Pile {
    session: AgentInteractionSessionIdV1,
    through: BTreeMap<AgentTimelineEpochV1, i64>,
}

struct Bounds {
    min: i64,
    max: i64,
}

// Handover keeps waiting inputs but restarts timeline numbering. Queue
// positions are comparable only within an epoch, and need not follow age.
struct Queue {
    bounds: BTreeMap<AgentTimelineEpochV1, Bounds>,
    oldest: QueuedInputPosition,
}

// A busy requeue keeps an earlier place than its receipt. A priority input
// after handover can instead inherit a high place from the previous epoch.
fn waiting_sequence(input: &QueuedInputPosition) -> i64 {
    input.cursor.sequence.min(input.queued_sequence)
}

impl Queue {
    fn from_positions(
        inputs: Vec<QueuedInputPosition>,
        wait: AgentQueuedInputWaitV1,
        current_epoch: &AgentTimelineEpochV1,
    ) -> Option<Self> {
        if inputs.len() as i64 != wait.count {
            return None;
        }
        let mut bounds = BTreeMap::new();
        for input in &inputs {
            let seq = waiting_sequence(input);
            let range = bounds
                .entry(input.cursor.epoch.clone())
                .or_insert(Bounds { min: seq, max: seq });
            range.min = range.min.min(seq);
            range.max = range.max.max(seq);
        }
        let oldest = inputs.into_iter().min_by_key(|input| {
            (
                input.requested_at_ms,
                &input.cursor.epoch == current_epoch,
                waiting_sequence(input),
            )
        })?;
        (oldest.requested_at_ms == wait.since_ms).then_some(Self { bounds, oldest })
    }

    fn input_id(&self, binding: &AgentInteractionBindingV1) -> String {
        let epoch = if self.bounds.contains_key(&binding.timeline_epoch) {
            &binding.timeline_epoch
        } else {
            &self.oldest.cursor.epoch
        };
        format!("{}{}", Pile::prefix(binding, epoch), self.bounds[epoch].max)
    }
}

impl Pile {
    fn prefix(binding: &AgentInteractionBindingV1, epoch: &AgentTimelineEpochV1) -> String {
        let key = format!(
            "{}\0{}\0{}",
            binding.agent_id.as_str(),
            binding.interaction_session_id.as_str(),
            epoch.as_str()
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

    // A drain and refill may coalesce into one event. Any overlapping
    // epoch connects the whole queue to the pile we already reported.
    fn already_settled(&self, binding: &AgentInteractionBindingV1, queue: &Queue) -> bool {
        let id = &binding.agent_id;
        let mut settled = self
            .settled_queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(prior) = settled.get_mut(id)
            && prior.session == binding.interaction_session_id
            && queue.bounds.iter().any(|(epoch, range)| {
                prior
                    .through
                    .get(epoch)
                    .is_some_and(|&seq| range.min <= seq)
            })
        {
            for (epoch, range) in &queue.bounds {
                prior
                    .through
                    .entry(epoch.clone())
                    .and_modify(|seq| *seq = (*seq).max(range.max))
                    .or_insert(range.max);
            }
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

fn clean_name(id: &AgentIdV1, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty() && !trimmed.chars().any(char::is_control) && trimmed != id.as_str())
        .then(|| trimmed.to_owned())
}

async fn display_name(
    state: &ServiceState,
    id: &AgentIdV1,
) -> Result<Option<String>, DomainStoreErrorV1> {
    if let Some(given) = state
        .store
        .given_agent_names(std::slice::from_ref(id))
        .await?
        .pop()
        .and_then(|(_, name)| name)
        .and_then(|name| clean_name(id, &name))
    {
        return Ok(Some(given));
    }
    Ok(state
        .store
        .agent(id)
        .await?
        .and_then(|agent| clean_name(id, &agent.display_name)))
}

fn title(id: &AgentIdV1, name: Option<&str>) -> String {
    format!("Dure · {}", name.unwrap_or(id.as_str()))
}

fn body(id: &AgentIdV1, name: Option<&str>, count: i64, elapsed: i64, ended: bool) -> String {
    let age = notice::duration(elapsed / 1_000);
    let subject = match name {
        Some(name) => format!("{name} ({id})"),
        None => id.to_string(),
    };
    let waiting = if count == 1 {
        format!("{subject} has had 1 message waiting for {age}.")
    } else {
        format!("{subject} has had {count} messages waiting, the oldest for {age}.")
    };
    let turn = if ended {
        "It has finished a turn since the oldest one arrived."
    } else {
        "It hasn't finished a turn since the oldest one arrived."
    };
    format!(
        "{waiting} {turn}\n\nDure tells you this once, until every waiting message has gone through. To look: `dure inspect {id}` shows the waiting messages, and `dure transcript {id}` the conversation."
    )
}

async fn previous(
    state: &ServiceState,
    manager: &AgentIdV1,
    binding: &AgentInteractionBindingV1,
    queue: &Queue,
) -> Result<bool, DomainStoreErrorV1> {
    // A carried input proves the queue has never emptied in this epoch.
    // Its notice still counts even if every input from this epoch drained.
    let current = &binding.timeline_epoch;
    let has_earlier = queue.bounds.keys().any(|epoch| epoch != current);
    for (epoch, range) in &queue.bounds {
        let prefix = Pile::prefix(binding, epoch);
        let oldest = if has_earlier && epoch == current {
            1
        } else {
            range.min
        };
        if previous_in_epoch(state, manager, &prefix, oldest).await? {
            return Ok(true);
        }
    }
    if has_earlier && !queue.bounds.contains_key(current) {
        return previous_in_epoch(state, manager, &Pile::prefix(binding, current), 1).await;
    }
    Ok(false)
}

async fn previous_in_epoch(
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
    let mut after = 0;
    loop {
        let page = state.store.read_queued_agent_turns(session, after).await?;
        if page
            .inputs
            .iter()
            .any(|input| overlaps(input.client_message_id.as_str()))
        {
            return Ok(true);
        }
        let Some(next) = page.next_after else {
            return Ok(false);
        };
        after = next;
    }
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
    let inputs = state.store.queued_input_positions(session).await?;
    let Some(queue) = Queue::from_positions(inputs, wait, &page.binding.timeline_epoch) else {
        // The queue changed between reads. Its notification will refresh it.
        return Ok(());
    };
    if service.already_settled(&page.binding, &queue) || now < deadline {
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
    if previous(state, &recipient, &page.binding, &queue).await?
        || notify(state, &page.binding, &queue, &recipient, wait, now).await?
    {
        let pile = Pile {
            session: session.clone(),
            through: queue
                .bounds
                .into_iter()
                .map(|(epoch, range)| (epoch, range.max))
                .collect(),
        };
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
    binding: &AgentInteractionBindingV1,
    queue: &Queue,
    recipient: &AgentIdV1,
    wait: AgentQueuedInputWaitV1,
    now: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let id = &binding.agent_id;
    let pending = &state.compactions.pending.queue;
    let oldest = &queue.oldest;
    let ended = latest_turn_completed(&state.store, binding)
        .await?
        .is_some_and(|seq| {
            oldest.cursor.epoch != binding.timeline_epoch || seq > waiting_sequence(oldest)
        });
    let name = display_name(state, id).await?;
    let input_id = queue.input_id(binding);
    let message = InboxMessage {
        ids: InboxMessageIds {
            interaction_id: format!("message.{input_id}"),
            input_id,
        },
        title: title(id, name.as_deref()),
        markdown: body(
            id,
            name.as_deref(),
            wait.count,
            now.saturating_sub(wait.since_ms),
            ended,
        ),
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
