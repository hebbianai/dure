//! A Chat parent's notice of its children's outcomes (#1795).
//!
//! A Chat parent hears a child's outcome at its next step: a running turn
//! takes it at the provider's next tool step. While nothing can take it (no
//! turn runs and a question waits, the runtime is down or asleep, or the
//! provider takes nothing mid-turn) it waits in the parent's queue. What
//! waits there is one notice for every child, and each child is in it once.
//! A child's newer outcome replaces its older one, and a child that works
//! again, or is back at what its parent heard, leaves it. When a part
//! changes, a running turn that can take the whole notice takes it now;
//! otherwise the notice that waits gets the new words in its place.
//!
//! What the parent heard and what waits are durable per child
//! ([`ChildResultNoticeV1`]). A restarted control plane neither repeats an
//! outcome the parent heard nor forgets one that waits. A notice a person
//! withdrew from the queue counts as heard, and is not sent again. Each
//! notice has an ID of its own that no later notice takes, so one notice's
//! fate is never read as another's. A crash between steering a notice and
//! recording it can leave the parent one notice twice, but never loses one.

use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    AgentCancelQueuedTurnV1, AgentClientMessageIdV1, AgentInteractionBindingV1,
    CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1, ChildOutcomeV1, ChildResultNoticeV1,
    ChildResultPendingNoticeV1, OperationIdV1,
};

use crate::agent_conversation_api::{AgentConversationApiErrorV1, HeldInput, InputState};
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
    /// Whether what waits differs from what the waiting notice says.
    changed: bool,
    /// The ID a new notice takes in this pass.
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
            changed: false,
            next_id: new_notice_id()?,
            now: now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?,
        })
    }

    /// Takes in what became of the notices the parts wait in: a turn took
    /// one, or a person withdrew it, and its outcomes are heard. At most one
    /// notice waits after this.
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
        let mut queued = Vec::new();
        for id in ids {
            match self.input_state(&id).await? {
                InputState::Queued => queued.push(id),
                InputState::Taken | InputState::Canceled => {
                    for part in self.parts.values_mut() {
                        if part.pending.as_ref().map(|pending| &pending.input_id) == Some(&id) {
                            part.hear_pending();
                        }
                    }
                }
                // A notice recorded before a crash cut its delivery short.
                InputState::Undelivered | InputState::SteerRefused => self.changed = true,
            }
        }
        let mut queued = queued.into_iter();
        self.waiting = queued.next();
        // Any other joins the one that waits.
        for other in queued {
            self.withdraw(&other).await?;
            self.changed = true;
        }
        Ok(())
    }

    async fn apply(&mut self, update: NoticeUpdate) -> Result<(), BackendDispatchError> {
        let delivered_alone = match &update.outcome {
            Some(outcome) if !self.parts.contains_key(&update.operation_id) => {
                self.delivered_alone(&outcome.earlier_input_id).await?
            }
            _ => false,
        };
        let holder = self.waiting.clone().unwrap_or_else(|| self.next_id.clone());
        let conversation = &self.binding.interaction_session_id;
        let now = self.now;
        let part = self
            .parts
            .entry(update.operation_id.clone())
            .or_insert_with(|| ChildResultNoticeV1 {
                schema_version: CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1,
                operation_id: update.operation_id,
                interaction_session_id: conversation.clone(),
                heard: None,
                heard_turn: None,
                pending: None,
                updated_at_ms: now,
            });
        part.interaction_session_id = conversation.clone();
        let Some(outcome) = update
            .outcome
            .filter(|outcome| part.heard.as_deref() != Some(outcome.marker.as_str()))
        else {
            // Nothing to report, or back at what its parent heard: nothing
            // of it waits.
            self.changed |= part.pending.take().is_some();
            return Ok(());
        };
        if part
            .pending
            .as_ref()
            .is_some_and(|pending| pending.marker == outcome.marker)
        {
            return Ok(());
        }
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
            self.changed = true;
        }
        Ok(())
    }

    /// Delivers what waits when the notice that waits doesn't say it: into
    /// a running turn that takes it at its next step, or into the queue, in
    /// the place of the notice that waits there.
    async fn deliver(&mut self) -> Result<(), BackendDispatchError> {
        let entries = self.entries();
        if entries.is_empty() {
            if let Some(waiting) = self.waiting.take() {
                self.withdraw(&waiting).await?;
            }
            return Ok(());
        }
        if self.waiting.is_some() && !self.changed {
            return Ok(());
        }
        let intent = input_intent(
            self.binding,
            self.next_id.to_string(),
            notice_text(&entries),
        )?;
        if self.waiting.is_none() {
            // Recorded first, so a crash before it reaches the conversation
            // leaves it to be delivered again under the same ID.
            self.hold(&intent.client_message_id);
            self.record().await?;
        }
        let api = &self.state.agent_conversations;
        let failed = |error: AgentConversationApiErrorV1| BackendDispatchError::from(error.code());
        let steered = api.steer_input(&intent).await.map_err(failed)?;
        let held = match self.waiting.clone() {
            Some(waiting) if steered == InputState::Taken => {
                self.withdraw(&waiting).await?;
                held(&intent.client_message_id, steered)
            }
            Some(waiting) => match api
                .revise_queued(
                    &self.binding.interaction_session_id,
                    &waiting,
                    &intent.input,
                )
                .await
                .map_err(failed)?
            {
                InputState::Queued => held(&waiting, InputState::Queued),
                // A turn took it, or a person withdrew it, just now. The next
                // pass hears what it said and delivers the rest.
                _ => return Err("child_result_notice_moved_on".into()),
            },
            None => api
                .queue_unsteered(&intent, steered)
                .await
                .map_err(failed)?,
        };
        match held.state {
            InputState::Queued => self.hold(&held.client_message_id),
            InputState::Taken | InputState::Canceled => {
                for part in self.parts.values_mut() {
                    part.hear_pending();
                }
            }
            InputState::Undelivered | InputState::SteerRefused => {
                return Err("child_result_notice_undelivered".into());
            }
        }
        Ok(())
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
            Err(error) => Err(error.code().into()),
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
            .map_err(|error| BackendDispatchError::from(error.code()))
    }

    /// Whether an earlier backend delivered the outcome on its own.
    async fn delivered_alone(&self, earlier_input_id: &str) -> Result<bool, BackendDispatchError> {
        let Ok(id) = AgentClientMessageIdV1::new(earlier_input_id) else {
            return Ok(false);
        };
        Ok(self.input_state(&id).await? != InputState::Undelivered)
    }

    /// Every child's waiting part, in the order the notice lists them.
    fn entries(&self) -> Vec<&ChildResultPendingNoticeV1> {
        let mut entries: Vec<_> = self
            .parts
            .values()
            .filter_map(|part| part.pending.as_ref())
            .collect();
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        entries
    }
}

fn held(id: &AgentClientMessageIdV1, state: InputState) -> HeldInput {
    HeldInput {
        client_message_id: id.clone(),
        state,
    }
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
