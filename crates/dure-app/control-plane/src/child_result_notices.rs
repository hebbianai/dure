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
//! before that step. The notice that waits gets its new words in its place.
//!
//! What the parent heard and what waits are durable per child
//! ([`ChildResultNoticeV1`]). A restarted control plane neither repeats an
//! outcome the parent heard nor forgets one that waits. A notice withdrawn
//! from the queue counts as heard and is not sent again: a person dropped
//! it, or the conversation it waited in was left behind. Each notice has an
//! ID of its own that no later notice takes, so one notice's fate is never
//! read as another's. A crash, or a turn that takes the waiting notice just
//! as a newer one is steered, can leave the parent one notice twice, but
//! never loses one.

use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    AgentCancelQueuedTurnV1, AgentClientMessageIdV1, AgentInteractionBindingV1,
    CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1, ChildOutcomeV1, ChildResultNoticeV1,
    ChildResultPendingNoticeV1, OperationIdV1,
};

use crate::agent_conversation_api::{
    AgentConversationApiErrorV1, InputState, refused_steer_requeue_id,
};
use crate::agent_inbox::input_intent;
use crate::{BackendDispatchError, ServiceState, now_ms};

/// How much of a notice the children's sections may take. One child's
/// section is about a kilobyte; past this, the rest are only named.
const SECTIONS_BYTES: usize = 64 * 1024;
/// How many children the notice's first line names.
const NAMED_CHILDREN: usize = 32;
const SECTION_BREAK: &str = "\n---\n\n";

/// A change to one child's part in its parent's notice.
pub(crate) struct NoticeUpdate {
    pub(crate) operation_id: OperationIdV1,
    /// The child's newest outcome its parent hears about, or `None` when
    /// there is nothing to report now: it works again, or its policy reports
    /// nothing it did.
    pub(crate) outcome: Option<NoticeOutcome>,
}

/// What the notice says about one outcome.
pub(crate) struct NoticeOutcome {
    pub(crate) marker: String,
    pub(crate) outcome: ChildOutcomeV1,
    pub(crate) name: String,
    pub(crate) markdown: String,
    /// The ID the outcome took alone, before notices were merged. An outcome
    /// an earlier backend delivered under it counts as heard.
    pub(crate) earlier_input_id: String,
}

/// Applies the changes to the children's parts in the notice of `binding`'s
/// conversation, after taking in what became of the notice that waited, and
/// returns every child's part there.
pub(crate) async fn update(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    updates: Vec<NoticeUpdate>,
) -> Result<Vec<ChildResultNoticeV1>, BackendDispatchError> {
    let mut notice = Notice::read(state, binding).await?;
    notice.settle().await?;
    for update in updates {
        notice.apply(update).await?;
    }
    notice.deliver().await?;
    notice.record().await?;
    // Only once no part points at them any more.
    for other in std::mem::take(&mut notice.others) {
        notice.withdraw(&other).await?;
    }
    Ok(notice.parts.into_values().collect())
}

/// One parent conversation's notice during a pass.
struct Notice<'a> {
    state: &'a ServiceState,
    binding: &'a AgentInteractionBindingV1,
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
    now: i64,
}

impl<'a> Notice<'a> {
    async fn read(
        state: &'a ServiceState,
        binding: &'a AgentInteractionBindingV1,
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
            recorded,
            waiting: None,
            others: Vec::new(),
            fresh: BTreeSet::new(),
            changed: false,
            next_id: new_notice_id()?,
            now: now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?,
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
                    (queued, state)
                }
                state => (id, state),
            };
            match state {
                InputState::Queued if self.waiting.is_none() => self.waiting = Some(id),
                InputState::Queued => {
                    self.others.push(id);
                    self.changed = true;
                }
                InputState::Taken | InputState::Canceled => self.hear(&id),
                // A notice recorded before a crash cut its delivery short.
                InputState::Undelivered | InputState::SteerRefused => self.changed = true,
            }
        }
        Ok(())
    }

    async fn apply(&mut self, update: NoticeUpdate) -> Result<(), BackendDispatchError> {
        let NoticeUpdate {
            operation_id,
            outcome,
        } = update;
        let known = self.parts.get(&operation_id);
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
            Some(outcome) => self.delivered_alone(&outcome.earlier_input_id).await?,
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
                heard_turn: None,
                pending: None,
                updated_at_ms: now,
            });
        let replaced = part.pending.take().is_some();
        self.changed |= replaced;
        let Some(outcome) = outcome else {
            return Ok(());
        };
        part.pending = Some(ChildResultPendingNoticeV1 {
            marker: outcome.marker,
            outcome: outcome.outcome,
            input_id: holder,
            name: outcome.name,
            markdown: outcome.markdown,
        });
        if delivered_alone {
            part.hear_pending();
        } else {
            self.fresh.insert(operation_id);
            self.changed = true;
        }
        Ok(())
    }

    /// Delivers what changed. What is new in this pass reaches a running
    /// turn that takes it at its next step; what already waited stays in the
    /// notice that waits, which gets its new words in its place, since a
    /// steer is lost when the person stops the turn before that step. With
    /// no notice waiting, all of it is delivered as a new one.
    async fn deliver(&mut self) -> Result<(), BackendDispatchError> {
        if !self.changed {
            return Ok(());
        }
        if self.waiting.is_some() {
            let fresh = std::mem::take(&mut self.fresh);
            self.steer(&fresh).await?;
        }
        while let Some(waiting) = self.waiting.take() {
            if self.revise(&waiting).await? {
                return Ok(());
            }
            // A turn took it, or it was withdrawn, just now: what it said is
            // heard. Another notice a crash left queued takes the rest in
            // its place, or a new one does.
            self.hear_said_by(&waiting);
            self.waiting = (!self.others.is_empty()).then(|| self.others.remove(0));
        }
        self.send_new().await
    }

    /// Steers a notice of these parts into the running turn, if one takes
    /// it now; they are heard then.
    async fn steer(&mut self, parts: &BTreeSet<OperationIdV1>) -> Result<(), BackendDispatchError> {
        let entries = self.entries(|operation_id| parts.contains(operation_id));
        if entries.is_empty() {
            return Ok(());
        }
        let intent = input_intent(
            self.binding,
            new_notice_id()?.to_string(),
            notice_text(&entries),
        )?;
        let steered = self
            .state
            .agent_conversations
            .steer_input(&intent)
            .await
            .map_err(failed)?;
        if steered == InputState::Taken {
            for operation_id in parts {
                if let Some(part) = self.parts.get_mut(operation_id) {
                    part.hear_pending();
                }
            }
        }
        Ok(())
    }

    /// Gives the notice that waits the words for every waiting part, or
    /// withdraws it, once recorded, when none waits. False when a turn took
    /// it, or it was withdrawn, before.
    async fn revise(
        &mut self,
        waiting: &AgentClientMessageIdV1,
    ) -> Result<bool, BackendDispatchError> {
        let entries = self.entries(|_| true);
        if entries.is_empty() {
            self.others.push(waiting.clone());
            return Ok(true);
        }
        let says_it = self.said_by(waiting, &self.recorded) == self.said_by(waiting, &self.parts)
            && self.parts.values().all(|part| {
                part.pending
                    .as_ref()
                    .is_none_or(|pending| &pending.input_id == waiting)
            });
        if !says_it {
            let revised = self
                .state
                .agent_conversations
                .revise_queued(
                    &self.binding.interaction_session_id,
                    waiting,
                    &notice_text(&entries),
                )
                .await
                .map_err(failed)?;
            if revised != InputState::Queued {
                return Ok(false);
            }
        }
        self.hold(waiting);
        self.waiting = Some(waiting.clone());
        Ok(true)
    }

    /// Delivers every waiting part as a new notice: into a running turn that
    /// takes it, or into the queue.
    async fn send_new(&mut self) -> Result<(), BackendDispatchError> {
        let entries = self.entries(|_| true);
        if entries.is_empty() {
            return Ok(());
        }
        let intent = input_intent(
            self.binding,
            self.next_id.to_string(),
            notice_text(&entries),
        )?;
        // Recorded first, so a crash before it reaches the conversation
        // leaves it to be delivered again under the same ID.
        self.hold(&intent.client_message_id);
        self.record().await?;
        let api = &self.state.agent_conversations;
        let steered = api.steer_input(&intent).await.map_err(failed)?;
        let held = api
            .queue_unsteered(&intent, steered)
            .await
            .map_err(failed)?;
        match held.state {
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

    /// Every part that still says what the store recorded in this notice is
    /// heard: the notice said it.
    fn hear_said_by(&mut self, notice: &AgentClientMessageIdV1) {
        let said = self.said_by(notice, &self.recorded);
        for part in self.parts.values_mut() {
            if part.pending.as_ref().is_some_and(|pending| {
                said.contains(&(part.operation_id.clone(), pending.marker.clone()))
            }) {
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
    /// all at once.
    async fn record(&mut self) -> Result<(), BackendDispatchError> {
        let mut changed = Vec::new();
        for part in self.parts.values_mut() {
            if self.recorded.get(&part.operation_id) != Some(part) {
                part.updated_at_ms = self.now;
                changed.push(part.clone());
            }
        }
        if changed.is_empty() {
            return Ok(());
        }
        self.state
            .store
            .put_child_result_notices(&changed)
            .await
            .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?;
        self.recorded = self.parts.clone();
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

    /// Whether an earlier backend delivered the outcome on its own.
    async fn delivered_alone(&self, earlier_input_id: &str) -> Result<bool, BackendDispatchError> {
        let Ok(id) = AgentClientMessageIdV1::new(earlier_input_id) else {
            return Ok(false);
        };
        Ok(self.input_state(&id).await? != InputState::Undelivered)
    }

    /// The waiting parts of the children `include` names, in the order the
    /// notice lists them.
    fn entries(
        &self,
        include: impl Fn(&OperationIdV1) -> bool,
    ) -> Vec<&ChildResultPendingNoticeV1> {
        let mut entries: Vec<_> = self
            .parts
            .values()
            .filter(|part| include(&part.operation_id))
            .filter_map(|part| part.pending.as_ref())
            .collect();
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        entries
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

/// What one notice says. A notice about one child says what that child's own
/// Message says. A notice about several first names them by what became of
/// each, then gives each one's section, as many as fit.
fn notice_text(entries: &[&ChildResultPendingNoticeV1]) -> String {
    if let [only] = entries {
        return only.markdown.clone();
    }
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for entry in entries.iter().take(NAMED_CHILDREN) {
        let phrase = entry.outcome.phrase();
        match groups.iter_mut().find(|(group, _)| *group == phrase) {
            Some((_, names)) => names.push(&entry.name),
            None => groups.push((phrase, vec![&entry.name])),
        }
    }
    let mut line: Vec<String> = groups
        .iter()
        .map(|(phrase, names)| format!("{} {phrase}", names.join(", ")))
        .collect();
    if entries.len() > NAMED_CHILDREN {
        line.push(format!("{} more", entries.len() - NAMED_CHILDREN));
    }
    let mut text = format!("{} runs need a look: {}\n", entries.len(), line.join(" · "));
    let mut left_out = 0;
    for entry in entries {
        if text.len() + SECTION_BREAK.len() + entry.markdown.len() > SECTIONS_BYTES {
            left_out += 1;
            continue;
        }
        text.push_str(SECTION_BREAK);
        text.push_str(&entry.markdown);
    }
    if left_out > 0 {
        text.push_str(SECTION_BREAK);
        text.push_str(&format!(
            "{left_out} more are left out for length. `dure wait --children any` says where each child stands.\n"
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, outcome: ChildOutcomeV1) -> ChildResultPendingNoticeV1 {
        ChildResultPendingNoticeV1 {
            marker: format!("marker-{name}"),
            outcome,
            input_id: AgentClientMessageIdV1::new("unused").unwrap(),
            name: name.into(),
            markdown: format!("Your child Run **{name}** {}.\n", outcome.phrase()),
        }
    }

    fn text(entries: &[ChildResultPendingNoticeV1]) -> String {
        notice_text(&entries.iter().collect::<Vec<_>>())
    }

    #[test]
    fn a_notice_about_one_child_says_what_its_own_message_says() {
        let only = entry("work-5", ChildOutcomeV1::TurnCompleted);
        assert_eq!(
            text(std::slice::from_ref(&only)),
            "Your child Run **work-5** finished a turn.\n"
        );
    }

    #[test]
    fn a_notice_about_several_children_names_them_by_what_became_of_each_first() {
        let entries = [
            entry("work-5", ChildOutcomeV1::TurnCompleted),
            entry("work-6", ChildOutcomeV1::TurnCompleted),
            entry("work-7", ChildOutcomeV1::InputRequired),
        ];
        assert_eq!(
            text(&entries),
            "3 runs need a look: work-5, work-6 finished a turn · work-7 needs input\n\
             \n---\n\nYour child Run **work-5** finished a turn.\n\
             \n---\n\nYour child Run **work-6** finished a turn.\n\
             \n---\n\nYour child Run **work-7** needs input.\n"
        );
    }

    #[test]
    fn a_long_notice_names_every_child_and_leaves_sections_out_past_its_budget() {
        let mut entries: Vec<_> = (0..40)
            .map(|index| entry(&format!("work-{index:02}"), ChildOutcomeV1::TurnCompleted))
            .collect();
        for entry in &mut entries {
            entry.markdown = format!("{}\n", "x".repeat(4 * 1024));
        }
        let text = text(&entries);
        let first = text.lines().next().unwrap();
        assert!(first.starts_with("40 runs need a look: work-00, work-01"));
        assert!(first.ends_with("work-31 finished a turn · 8 more"));
        assert!(text.len() <= SECTIONS_BYTES + 512);
        let shown = text.matches(SECTION_BREAK).count() - 1;
        assert!(shown > 10 && shown < 40, "{shown}");
        assert!(text.ends_with(&format!(
            "{} more are left out for length. `dure wait --children any` says where each child stands.\n",
            40 - shown
        )));
    }

    #[test]
    fn every_notice_takes_an_id_of_its_own() {
        let first = new_notice_id().unwrap();
        let second = new_notice_id().unwrap();
        assert!(first.as_str().starts_with("child-results-"));
        assert_eq!(first.as_str().len(), "child-results-".len() + 32);
        assert_ne!(first, second);
    }
}
