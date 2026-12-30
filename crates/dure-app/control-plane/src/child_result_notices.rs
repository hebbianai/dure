//! A Chat parent's notice of its children's outcomes (#1795).
//!
//! A Chat parent hears a child's outcome at its next step: a running turn
//! takes it at the provider's next tool step. While nothing can take it (no
//! turn runs and a question waits, the runtime is down or asleep, or the
//! provider takes nothing mid-turn) it waits in the parent's queue. What
//! waits there is one notice for every child, and each child is in it once.
//! A child's newer outcome replaces its older one, and a child that works
//! again, or is back at what its parent heard, leaves it. What is new
//! reaches a running turn that takes it at its next step; what already
//! waited stays queued, since a steer is lost when the person stops the turn
//! before that step. The notice that waits says what its children's records
//! hold whenever it is read or taken, so it keeps its place while they
//! change.
//!
//! What the parent heard and what waits are durable per child
//! ([`ChildResultNoticeV1`]). A restarted control plane neither repeats an
//! outcome the parent heard nor forgets one that waits. A notice withdrawn
//! from the queue counts as heard and is not sent again: a person dropped
//! it, or the conversation it waited in was left behind. Each notice has an
//! ID of its own that no later notice takes, so one notice's fate is never
//! read as another's. A crash, a turn that takes the waiting notice just as a
//! newer one is steered, or a Stop where the agent keeps what it hadn't read,
//! as agy does, can leave the parent one notice twice, but never loses one.

use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    AgentCancelQueuedTurnV1, AgentClientMessageIdV1, AgentIdV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentTurnFailureReasonV1, CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1,
    ChildOutcomeV1, ChildResultNoticeV1, ChildResultPendingNoticeV1, OperationIdV1,
    child_results_notice,
};

use crate::agent_conversation_api::{
    AgentConversationApiErrorV1, INTERRUPT_TURN_OPERATION, InputState, ReadForm,
    refused_steer_requeue_id,
};
use crate::agent_inbox::input_intent;
use crate::{BackendDispatchError, ServiceState, now_ms};

/// Only the retry budget is local. A restart finds the unread parts in the store.
pub(crate) type Retries = std::sync::Mutex<BTreeMap<AgentInteractionSessionIdV1, Retry>>;

#[derive(Default)]
pub(crate) struct Retry {
    /// The notice's last start, and how many it had.
    pub(crate) start: Option<(AgentClientMessageIdV1, u32)>,
    /// Putting the notice back failed. It may already have a new ID that
    /// never reached the queue, which the refused start no longer names.
    pub(crate) unfinished: bool,
    /// Failures in a row, and when to look again.
    pub(crate) failed: Option<(u32, i64)>,
}

/// The first start counts. Notifications and periodic delivery passes for
/// the same refusal must neither spend another try nor bypass its delay.
const START_TRIES: u32 = 3;

/// When to look again at a refused start of `binding`'s conversation. A
/// failure waits longer each time, is logged once in a row, and holds up
/// nothing else the conversation owes.
pub(crate) async fn retry(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    now: i64,
) -> Option<i64> {
    use crate::backend_log::event::{AgentId, ChatStep, Reason, chat_step_failed};
    let session = &binding.interaction_session_id;
    let retries = &state.child_result_retries;
    let failed = retries.lock().unwrap().get(session).and_then(|r| r.failed);
    if let Some((_, at)) = failed
        && now < at
    {
        return Some(at);
    }
    let looked = look(state, binding, now).await;
    let mut retries = retries.lock().unwrap();
    match looked {
        Ok(at) => {
            if let Some(last) = retries.get_mut(session) {
                last.failed = None;
            }
            at
        }
        Err(code) => {
            let failures = failed.map_or(1, |(failures, _)| failures.saturating_add(1));
            let at = now.saturating_add(crate::agent_conversation::continuation::retry_delay_ms(
                failures,
            ));
            retries.entry(session.clone()).or_default().failed = Some((failures, at));
            if failures == 1 {
                crate::backend_log::record(chat_step_failed(
                    AgentId::of(&binding.agent_id),
                    ChatStep::Continue,
                    Reason::of(code),
                    true,
                ));
            }
            Some(at)
        }
    }
}

async fn look(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    now: i64,
) -> Result<Option<i64>, &'static str> {
    let session = &binding.interaction_session_id;
    let runtimes = &state.agent_conversation_runtimes;
    let connected = runtimes.reattach_failure(binding).is_none()
        && runtimes
            .resolve(binding)
            .is_ok_and(|provider| provider.connection_open());
    let unfinished = {
        let retries = state.child_result_retries.lock().unwrap();
        retries
            .get(session)
            .filter(|last| last.unfinished && connected)
            .and_then(|last| last.start.clone())
    };
    let Some(refused) = state
        .store
        .refused_child_result_start(session)
        .await
        .map_err(|_| "child_result_notice_store_failed")?
    else {
        return match unfinished {
            Some((input, tries)) => put_back(state, binding, input, tries).await.map(|()| None),
            None => Ok(None),
        };
    };
    let Some(page) = crate::agent_conversation_outcome::read_tail(&state.store, binding, 1)
        .await
        .map_err(|_| "agent_conversation_store_failed")?
    else {
        return Ok(None);
    };
    if !connected
        || !binding.history_complete
        || !page.pending_requests.is_empty()
        || page.latest_failure.as_ref().is_some_and(|failure| {
            failure.reason != AgentTurnFailureReasonV1::ProviderError
                || failure.held_until_ms.is_some_and(|until| until > now)
        })
    {
        return Ok(None);
    }
    let mut tries = 0;
    if page.active_turn.is_none() && refused.intent.runtime == binding.runtime {
        if refused
            .provider_receipt
            .as_ref()
            .and_then(|v| v["errorCode"].as_str())
            .is_some_and(|code| {
                AgentTurnFailureReasonV1::from_token(code)
                    .is_some_and(|reason| reason != AgentTurnFailureReasonV1::ProviderError)
                    || crate::runtime_login_failures::login_words(code, None).is_some()
            })
        {
            return Ok(None);
        }
        tries = state
            .child_result_retries
            .lock()
            .unwrap()
            .get(session)
            .and_then(|last| last.start.as_ref())
            .filter(|(input, _)| input == &refused.intent.client_message_id)
            .map_or(1, |(_, tries)| *tries);
    }
    if tries >= START_TRIES {
        return Ok(None);
    }
    let at = refused.updated_at_ms.saturating_add(
        crate::agent_conversation::continuation::retry_delay_ms(tries),
    );
    if tries > 0 && now < at {
        return Ok(Some(at));
    }
    put_back(state, binding, refused.intent.client_message_id, tries)
        .await
        .map(|()| None)
}

async fn put_back(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    input: AgentClientMessageIdV1,
    tries: u32,
) -> Result<(), &'static str> {
    let _delivery = state.agent_manager_lock.read().await;
    let next = requeue_dropped(state, binding).await;
    let mut retries = state.child_result_retries.lock().unwrap();
    let session = &binding.interaction_session_id;
    let start = match &next {
        Ok(Some(next)) => (next.clone(), tries + 1),
        Ok(None) => {
            retries.remove(session);
            return Ok(());
        }
        Err(_) => (input, tries),
    };
    let last = retries.entry(session.clone()).or_default();
    last.start = Some(start);
    last.unfinished = next.is_err();
    next.map(drop)
        .map_err(|_| "child_result_notice_store_failed")
}

/// A change to one child's part in its parent's notice.
pub(crate) struct NoticeUpdate {
    pub(crate) operation_id: OperationIdV1,
    /// The finished turn the parent already heard before this Chat notice
    /// part existed (for example, while the parent ran in a terminal), so a
    /// dialog opened over that same turn keeps the turn heard (#2425).
    pub(crate) heard_turn: Option<String>,
    /// The child's newest outcome its parent hears about, or `None` when
    /// there is nothing to report now: it works again, or its policy reports
    /// nothing it did.
    pub(crate) outcome: Option<NoticeOutcome>,
}

/// What the notice says about one outcome.
pub(crate) struct NoticeOutcome {
    pub(crate) marker: String,
    pub(crate) outcome: ChildOutcomeV1,
    pub(crate) agent_id: AgentIdV1,
    pub(crate) name: String,
    pub(crate) markdown: String,
    /// The ID the outcome took alone, before notices were merged. An outcome
    /// an earlier backend delivered under it counts as heard.
    pub(crate) earlier_input_id: String,
    /// The ID its Message took in the terminal the parent ran in before. One
    /// the parent read there counts as heard.
    pub(crate) terminal_message_id: String,
    /// Its parent isn't told, and it counts as heard.
    pub(crate) old_news: bool,
}

/// Applies the changes to the children's parts in the notice of `binding`'s
/// conversation, after taking in what became of the notice that waited, and
/// returns every child's part there.
pub(crate) async fn update(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    updates: Vec<NoticeUpdate>,
) -> Result<Vec<ChildResultNoticeV1>, BackendDispatchError> {
    let notice = pass(state, binding, updates, Steering::AtNextStep).await?;
    Ok(notice.recorded.into_values().collect())
}

/// Whether a pass may give a running turn what it delivers.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Steering {
    AtNextStep,
    /// Dure is putting back unread input. Let the queue decide which turn takes it.
    QueueOnly,
}

async fn pass<'a>(
    state: &'a ServiceState,
    binding: &'a AgentInteractionBindingV1,
    updates: Vec<NoticeUpdate>,
    steering: Steering,
) -> Result<Notice<'a>, BackendDispatchError> {
    let mut notice = Notice::read(state, binding, steering).await?;
    notice.settle().await?;
    for update in updates {
        notice.apply(update).await?;
    }
    notice.deliver().await?;
    notice.record().await?;
    if notice.revised {
        state
            .agent_conversations
            .announce_queue_change(&binding.interaction_session_id)
            .await;
    }
    // Only once no part points at them any more.
    for other in std::mem::take(&mut notice.others) {
        notice.withdraw(&other).await?;
    }
    Ok(notice)
}

/// Serves one agent conversation operation for a client, a read in `form`
/// and turn input from the route `origin` names. Whichever client stopped a
/// turn, what Dure's notices it dropped gave the parent waits again
/// ([`requeue_dropped`]).
pub(crate) async fn serve(
    state: &ServiceState,
    operation: &str,
    body: &serde_json::Value,
    form: ReadForm,
    origin: Option<dure_app::AgentInputOriginV1>,
) -> Option<Result<serde_json::Value, AgentConversationApiErrorV1>> {
    let mut result = state
        .agent_conversations
        .dispatch_as(operation, body, form, origin)
        .await?;
    // Both desktop and phone change Work deliveries here, including when
    // there was no queue for the workspace watch to follow.
    if result.is_ok()
        && matches!(
            operation,
            crate::agent_conversation_api::CANCEL_QUEUED_TURN_OPERATION
                | crate::agent_conversation_api::DELIVER_INPUT_OPERATION
        )
        && body["clientMessageId"]
            .as_str()
            .is_some_and(|id| id.starts_with(crate::phone_hub::personal_route::WORK_INPUT_PREFIX))
    {
        state.phone_hub.personal_progress.invalidate();
    }
    if operation == INTERRUPT_TURN_OPERATION
        && let Ok(interrupted) = &result
    {
        requeue_interrupted(state, interrupted).await;
    }
    if operation == crate::agent_conversation_api::READ_OPERATION
        && let Ok(read) = &mut result
        && let Err(error) =
            crate::agent_conversation_api::project_hints(state, read, form.selection).await
    {
        return Some(Err(error));
    }
    Some(result)
}

/// How many times a pass that puts back a dropped notice is tried: each
/// try reads the notice again, after a pass that ran meanwhile or a turn
/// that took the waiting notice.
const REQUEUE_TRIES: usize = 3;

/// The person stopped a turn (`interrupt`, its answer), and its provider
/// dropped the steers it had not read yet. What a notice of Dure's among them
/// gave the parent waits again, and is queued at once for the next turn: the
/// stopped one may read as running until its provider reports it ended, and
/// would drop it again. The turn's own prompt is not sent again: the person
/// stopped the turn it began. Best effort: the turn is stopped either way,
/// and what waits again is recorded, so a later pass or a restart queues it
/// if these tries don't.
async fn requeue_interrupted(state: &ServiceState, interrupt: &serde_json::Value) {
    let receipt = &interrupt["receipt"];
    let own = receipt["request"]["clientMessageId"].as_str();
    let dropped: Vec<_> = receipt["providerReceipt"]["cancelledClientMessageIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str())
        .filter(|id| Some(*id) != own)
        .filter_map(|id| AgentClientMessageIdV1::new(id).ok())
        .collect();
    let Some(conversation) = receipt["request"]["interactionSessionId"]
        .as_str()
        .and_then(|id| dure_app::AgentInteractionSessionIdV1::new(id).ok())
    else {
        return;
    };
    if dropped.is_empty() {
        return;
    }
    let requeued = async {
        let _delivery = state.agent_manager_lock.read().await;
        let waiting = state
            .store
            .unhear_child_result_notices(&conversation, &dropped)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?;
        if waiting.is_empty() {
            return Ok(());
        }
        let binding = state
            .agent_conversations
            .binding(&conversation)
            .await
            .map_err(failed)?
            .ok_or_else(|| BackendDispatchError::from("agent_conversation_not_found"))?;
        requeue_dropped(state, &binding).await.map(drop)
    };
    if requeued.await.is_err() {
        crate::backend_log::record(crate::backend_log::event::notice_not_requeued(
            crate::backend_log::event::ConversationId::of(&conversation),
        ));
    }
}

async fn requeue_dropped(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<AgentClientMessageIdV1>, BackendDispatchError> {
    let mut tries = 1;
    loop {
        match pass(state, binding, Vec::new(), Steering::QueueOnly).await {
            Err(_) if tries < REQUEUE_TRIES => tries += 1,
            result => {
                let notice = result?;
                return Ok(notice
                    .parts
                    .into_values()
                    .find_map(|part| Some(part.pending?.input_id)));
            }
        }
    }
}

/// One parent conversation's notice during a pass.
struct Notice<'a> {
    state: &'a ServiceState,
    binding: &'a AgentInteractionBindingV1,
    /// Every child's part as the pass read it, which the notice that waits
    /// says.
    read: BTreeMap<OperationIdV1, ChildResultNoticeV1>,
    /// Every child's part as the store has it.
    recorded: BTreeMap<OperationIdV1, ChildResultNoticeV1>,
    /// Every child's part as it is now.
    parts: BTreeMap<OperationIdV1, ChildResultNoticeV1>,
    /// The notice that waits in the queue.
    waiting: Option<AgentClientMessageIdV1>,
    /// Other notices a crash left queued, whose parts join the one that
    /// waits.
    others: Vec<AgentClientMessageIdV1>,
    /// The parts whose outcome changed in this pass.
    fresh: BTreeSet<OperationIdV1>,
    /// Whether what waits differs from what the waiting notice says.
    changed: bool,
    /// The ID a new notice that waits takes in this pass.
    next_id: AgentClientMessageIdV1,
    /// A part may have reached the parent already. All that waits goes under
    /// `next_id`, which keeps that known, and through the queue, which says it.
    unconfirmed: bool,
    steering: Steering,
    now: i64,
    /// The notice that waits says something new once recorded: its readers
    /// are told.
    revised: bool,
}

impl<'a> Notice<'a> {
    async fn read(
        state: &'a ServiceState,
        binding: &'a AgentInteractionBindingV1,
        steering: Steering,
    ) -> Result<Self, BackendDispatchError> {
        let recorded: BTreeMap<_, _> = state
            .store
            .child_result_notices(&binding.interaction_session_id)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?
            .into_iter()
            .map(|part| (part.operation_id.clone(), part))
            .collect();
        Ok(Self {
            state,
            binding,
            parts: recorded.clone(),
            read: recorded.clone(),
            recorded,
            waiting: None,
            others: Vec::new(),
            fresh: BTreeSet::new(),
            changed: false,
            next_id: new_notice_id()?,
            unconfirmed: false,
            steering,
            now: now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?,
            revised: false,
        })
    }

    /// Takes in what became of the notices the parts wait in: a turn took
    /// one, or it was withdrawn, and its outcomes are heard.
    async fn settle(&mut self) -> Result<(), BackendDispatchError> {
        let ids: BTreeSet<_> = self
            .parts
            .values()
            .filter_map(|part| {
                part.pending
                    .as_ref()
                    .map(|pending| pending.input_id.clone())
            })
            .collect();
        for id in ids {
            let (id, state) = match self.input_state(&id).await? {
                // A steer its provider refused, which a crash kept from being
                // recorded under the ID it was queued under then.
                InputState::SteerRefused => {
                    let queued = refused_steer_requeue_id(&id).map_err(failed)?;
                    let state = self.input_state(&queued).await?;
                    self.repoint(&id, &queued);
                    // Its copy in the queue reads as Dure's notice from now.
                    self.revised = true;
                    (queued, state)
                }
                state => (id, state),
            };
            if state == InputState::Undelivered
                && let Some(next) = self
                    .state
                    .store
                    .unconfirmed_child_result_id(self.binding, &id)
                    .await
                    .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?
                && self.input_state(&next).await? == InputState::Undelivered
            {
                self.next_id = next;
                self.unconfirmed = true;
            }
            match state {
                InputState::Awaiting => self.leave_open(&id),
                InputState::Queued if self.waiting.is_none() => self.waiting = Some(id),
                InputState::Queued => {
                    self.others.push(id);
                    self.changed = true;
                }
                InputState::Taken | InputState::Canceled => self.hear(&id),
                // The continuation loop owns the pause after a refused start.
                InputState::Undelivered
                    if self.steering == Steering::AtNextStep
                        && self
                            .state
                            .store
                            .refused_child_result_start(&self.binding.interaction_session_id)
                            .await
                            .map_err(|_| {
                                BackendDispatchError::from("child_result_notice_store_failed")
                            })?
                            .is_some() => {}
                // A notice recorded before a crash cut its delivery short.
                InputState::Undelivered | InputState::SteerRefused => self.changed = true,
            }
        }
        Ok(())
    }

    // Keep an open steer in the store, out of the notice this pass can
    // revise or send. Other children can still report their results.
    fn leave_open(&mut self, id: &AgentClientMessageIdV1) {
        self.parts
            .retain(|_, part| part.pending.as_ref().is_none_or(|p| &p.input_id != id));
    }

    async fn apply(&mut self, update: NoticeUpdate) -> Result<(), BackendDispatchError> {
        let NoticeUpdate {
            operation_id,
            heard_turn,
            outcome,
        } = update;
        // A move detached this Run from another conversation. Adopt its
        // heard history under the same compare-and-swap as a queued update.
        if !self.recorded.contains_key(&operation_id)
            && let Some(old) = self
                .state
                .store
                .child_result_notice(&operation_id)
                .await
                .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?
        {
            if old.pending.is_some()
                || old.interaction_session_id == self.binding.interaction_session_id
            {
                return Err("child_result_notice_moved_on".into());
            }
            self.recorded.insert(operation_id.clone(), old.clone());
            self.parts.insert(
                operation_id.clone(),
                ChildResultNoticeV1 {
                    interaction_session_id: self.binding.interaction_session_id.clone(),
                    ..old
                },
            );
        }
        let known = self.parts.get(&operation_id);
        if known.is_none() && self.recorded.contains_key(&operation_id) {
            return Ok(());
        }
        // Nothing to report, or back at what its parent heard: nothing of it
        // waits.
        let outcome =
            outcome.filter(|outcome| !known.is_some_and(|part| heard(part, &outcome.marker)));
        let waiting = known.and_then(|part| part.pending.as_ref());
        if let (Some(outcome), Some(waiting)) = (&outcome, waiting)
            && waiting.marker == outcome.marker
        {
            return Ok(());
        }
        let delivered_alone = match &outcome {
            Some(outcome) => outcome.old_news || self.delivered_alone(outcome).await?,
            None => false,
        };
        let holder = self.waiting.clone().unwrap_or_else(|| self.next_id.clone());
        let conversation = &self.binding.interaction_session_id;
        let now = self.now;
        let part = self
            .parts
            .entry(operation_id.clone())
            .or_insert_with(|| ChildResultNoticeV1 {
                schema_version: CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1,
                operation_id: operation_id.clone(),
                interaction_session_id: conversation.clone(),
                heard: None,
                heard_turn,
                pending: None,
                heard_part: None,
                updated_at_ms: now,
            });
        let replaced = part.pending.take().is_some();
        self.changed |= replaced;
        let Some(outcome) = outcome else {
            return Ok(());
        };
        if delivered_alone {
            part.hear_without_notice(outcome.marker, outcome.outcome);
        } else {
            part.pending = Some(ChildResultPendingNoticeV1 {
                marker: outcome.marker,
                outcome: outcome.outcome,
                input_id: holder,
                agent_id: Some(outcome.agent_id),
                name: outcome.name,
                markdown: outcome.markdown,
            });
            self.fresh.insert(operation_id);
            self.changed = true;
        }
        Ok(())
    }

    /// Delivers what changed. What is new in this pass reaches a running
    /// turn that takes it at its next step; what already waited stays in the
    /// notice that waits, since a steer is lost when the person stops the
    /// turn before that step. With no notice waiting, all of it is delivered
    /// as a new one.
    async fn deliver(&mut self) -> Result<(), BackendDispatchError> {
        if !self.changed {
            return Ok(());
        }
        if self.unconfirmed {
            self.others.extend(self.waiting.take());
        }
        if self.waiting.is_some() && self.steering == Steering::AtNextStep {
            let fresh = std::mem::take(&mut self.fresh);
            self.steer(&fresh).await?;
        }
        if let Some(waiting) = self.waiting.clone() {
            self.revise(&waiting);
            return Ok(());
        }
        self.send_new().await
    }

    /// Steers a notice of these parts into the running turn, if one takes
    /// it now; they are heard then. They are recorded at that notice first,
    /// so its row is Dure's notice, and a Stop that drops it finds them.
    async fn steer(&mut self, parts: &BTreeSet<OperationIdV1>) -> Result<(), BackendDispatchError> {
        let Some(text) = self.text(|operation_id| parts.contains(operation_id)) else {
            return Ok(());
        };
        let intent = input_intent(self.binding, new_notice_id()?.to_string(), text)?;
        let held_before: Vec<_> = parts
            .iter()
            .filter_map(|operation_id| {
                let pending = self.parts.get_mut(operation_id)?.pending.as_mut()?;
                let before = pending.input_id.clone();
                pending.input_id = intent.client_message_id.clone();
                Some((operation_id.clone(), before))
            })
            .collect();
        self.record().await?;
        let steered = self
            .state
            .agent_conversations
            .steer_background_input(&intent)
            .await
            .map_err(failed)?;
        // A detached steer can already have queued its own copy. Settle
        // that ID on the next pass instead of also revising it into this one.
        if steered == InputState::Awaiting
            || (steered == InputState::SteerRefused
                && self
                    .input_state(
                        &refused_steer_requeue_id(&intent.client_message_id).map_err(failed)?,
                    )
                    .await?
                    != InputState::Undelivered)
        {
            self.leave_open(&intent.client_message_id);
            return Ok(());
        }
        for (operation_id, before) in held_before {
            let Some(part) = self.parts.get_mut(&operation_id) else {
                continue;
            };
            if steered == InputState::Taken {
                part.hear_pending();
            } else if let Some(pending) = &mut part.pending {
                // Not taken: it waits in the notice in the queue instead.
                pending.input_id = before;
            }
        }
        Ok(())
    }

    /// Puts every waiting part in the notice that waits, or withdraws it,
    /// once recorded, when none waits. A turn that takes it, or a person who
    /// withdraws it, before the parts are recorded leaves them unrecorded
    /// (`replace_child_result_notices`), and the next pass reads again.
    fn revise(&mut self, waiting: &AgentClientMessageIdV1) {
        if self.text(|_| true).is_none() {
            self.others.push(waiting.clone());
            return;
        }
        self.hold(waiting);
        self.revised |= self.said_by(waiting, &self.read) != self.said_by(waiting, &self.parts);
    }

    /// Delivers every waiting part as a new notice: into a running turn that
    /// takes it, or into the queue.
    async fn send_new(&mut self) -> Result<(), BackendDispatchError> {
        let Some(text) = self.text(|_| true) else {
            return Ok(());
        };
        let intent = input_intent(self.binding, self.next_id.to_string(), text)?;
        // Recorded first, so its row is Dure's notice, and a crash before it
        // reaches the conversation leaves it to be delivered again under the
        // same ID.
        self.hold(&intent.client_message_id);
        self.record().await?;
        let api = &self.state.agent_conversations;
        let steered = match self.steering {
            Steering::AtNextStep if !self.unconfirmed => {
                api.steer_background_input(&intent).await.map_err(failed)?
            }
            _ => InputState::Undelivered,
        };
        let held = api
            .queue_unsteered(
                &intent,
                steered,
                None,
                dure_app::AgentQueuedInputRouteV1::Backend(None),
            )
            .await
            .map_err(failed)?;
        match held.state {
            InputState::Awaiting => (),
            InputState::Queued => self.hold(&held.client_message_id),
            InputState::Taken | InputState::Canceled => self.hear(&intent.client_message_id),
            InputState::Undelivered | InputState::SteerRefused => {
                return Err("child_result_notice_undelivered".into());
            }
        }
        Ok(())
    }

    /// Every part that waits in this notice is heard.
    fn hear(&mut self, notice: &AgentClientMessageIdV1) {
        for part in self.parts.values_mut() {
            if part.pending.as_ref().map(|pending| &pending.input_id) == Some(notice) {
                part.hear_pending();
            }
        }
    }

    /// The outcomes these parts hold in this notice.
    fn said_by(
        &self,
        notice: &AgentClientMessageIdV1,
        parts: &BTreeMap<OperationIdV1, ChildResultNoticeV1>,
    ) -> BTreeSet<(OperationIdV1, String)> {
        parts
            .values()
            .filter_map(|part| {
                let pending = part.pending.as_ref()?;
                (&pending.input_id == notice)
                    .then(|| (part.operation_id.clone(), pending.marker.clone()))
            })
            .collect()
    }

    /// Points the parts held by one notice at another.
    fn repoint(&mut self, from: &AgentClientMessageIdV1, to: &AgentClientMessageIdV1) {
        for pending in self
            .parts
            .values_mut()
            .filter_map(|part| part.pending.as_mut())
        {
            if &pending.input_id == from {
                pending.input_id = to.clone();
            }
        }
    }

    /// Points every waiting part at the notice that holds it.
    fn hold(&mut self, notice: &AgentClientMessageIdV1) {
        for pending in self
            .parts
            .values_mut()
            .filter_map(|part| part.pending.as_mut())
        {
            pending.input_id = notice.clone();
        }
    }

    /// Records the parts that changed since they were read or last recorded,
    /// all at once, while each is still as it was read: a turn that took the
    /// queued notice since, or a person who withdrew it, heard what it held,
    /// and this pass is read again next time.
    async fn record(&mut self) -> Result<(), BackendDispatchError> {
        let mut changes = Vec::new();
        for part in self.parts.values_mut() {
            let read = self.recorded.get(&part.operation_id);
            if read != Some(part) {
                part.updated_at_ms = self.now;
                changes.push((read.cloned(), part.clone()));
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        self.state
            .store
            .replace_child_result_notices(&changes)
            .await
            .map_err(|error| {
                BackendDispatchError::from(match error {
                    // A turn took the notice, a person withdrew it, or
                    // another pass wrote first: the next pass reads again.
                    dure_app::DomainStoreErrorV1::IdentityConflict { .. } => {
                        "child_result_notice_moved_on"
                    }
                    _ => "child_result_notice_store_failed",
                })
            })?;
        self.recorded.extend(self.parts.clone());
        Ok(())
    }

    /// Withdraws a notice from the queue. One a turn took just now was heard
    /// with what it said, so the parent may hear those outcomes twice.
    async fn withdraw(&self, notice: &AgentClientMessageIdV1) -> Result<(), BackendDispatchError> {
        let withdrawn = self
            .state
            .agent_conversations
            .cancel_queued(&AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                client_message_id: notice.clone(),
                // Only once no part waits in it any more.
                notice_revision: None,
            })
            .await;
        match withdrawn {
            Ok(())
            | Err(AgentConversationApiErrorV1::Conflict | AgentConversationApiErrorV1::NotFound) => {
                Ok(())
            }
            Err(error) => Err(failed(error)),
        }
    }

    async fn input_state(
        &self,
        id: &AgentClientMessageIdV1,
    ) -> Result<InputState, BackendDispatchError> {
        self.state
            .agent_conversations
            .input_state(&self.binding.interaction_session_id, id)
            .await
            .map_err(failed)
    }

    /// Whether the parent heard the outcome on its own: from an earlier
    /// backend, or in its terminal before it moved into Chat. What it left
    /// unread there it hears here.
    async fn delivered_alone(&self, outcome: &NoticeOutcome) -> Result<bool, BackendDispatchError> {
        if matches!(
            outcome.outcome,
            dure_app::ChildOutcomeV1::InputRequired | dure_app::ChildOutcomeV1::ApprovalRequired
        ) && self
            .state
            .store
            .question_heard(&outcome.agent_id, &self.binding.agent_id, &outcome.marker)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?
        {
            return Ok(true);
        }
        if let Ok(id) = AgentClientMessageIdV1::new(&outcome.earlier_input_id)
            && self.input_state(&id).await? != InputState::Undelivered
        {
            return Ok(true);
        }
        self.state
            .store
            .terminal_child_outcome_read(&outcome.terminal_message_id)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_message_unavailable"))
    }

    /// What a notice of the waiting parts of the children `include` names
    /// says, or `None` when none of them waits.
    fn text(&self, include: impl Fn(&OperationIdV1) -> bool) -> Option<String> {
        let parts: Vec<_> = self
            .parts
            .values()
            .filter(|part| include(&part.operation_id))
            .collect();
        child_results_notice(&parts).map(|(_, text)| text)
    }
}

/// Whether the parent heard this outcome: the newest one it heard, or the
/// turn it heard last, which a child that left a later wait is back at.
fn heard(part: &ChildResultNoticeV1, marker: &str) -> bool {
    part.heard.as_deref() == Some(marker) || part.heard_turn.as_deref() == Some(marker)
}

fn failed(error: AgentConversationApiErrorV1) -> BackendDispatchError {
    BackendDispatchError::from(error.code())
}

/// A notice's own ID, which no other notice takes.
fn new_notice_id() -> Result<AgentClientMessageIdV1, BackendDispatchError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| BackendDispatchError::from("backend_random_unavailable"))?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    AgentClientMessageIdV1::new(format!("child-results-{hex}"))
        .map_err(|_| BackendDispatchError::from("child_result_notice_invalid"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_notice_takes_an_id_of_its_own() {
        let first = new_notice_id().unwrap();
        let second = new_notice_id().unwrap();
        assert!(first.as_str().starts_with("child-results-"));
        assert_eq!(first.as_str().len(), "child-results-".len() + 32);
        assert_ne!(first, second);
    }
}
