//! Agent prompts held for the person or a readable editor.
//!
//! A prompt to the running conversation, such as an inbox message, is
//! refused while the person's unsent text stands at the prompt: Dure never
//! types over it or sends it for them. It is refused as well while what their
//! Enter opened may stand there (`person_enter`), such as a `/status` panel.
//! The Host counts each such prompt once
//! however often its sender retries it, and publishes the count beside the
//! running agent (`held_prompts`), so nobody reads the agent as idle while
//! its messages wait.
//!
//! An inbox wake's sender also counts the distinct messages waiting behind
//! the prompt, by sender ([`HeldMessages`]): a repeat or replacement of a
//! held message counts once, however its wake's text changed. The largest
//! such count stands for every prompt that carried one; a prompt that
//! carried none, from an older sender or not an inbox wake, still counts
//! once by its text.
//!
//! The count lives exactly as long as that hold ([`PromptsHeldBy`]): an erase
//! back to an empty line, the screen showing the line empty (`line_reading`)
//! or the prompt back after the Enter releases the prompts to their senders'
//! retries, as does each submit, and text typed where an Enter had held
//! them. Once the person's input has held messages
//! for [`HELD_PROMPTS_GRACE`], or held [`HELD_PROMPTS_DUE_COUNT`] distinct
//! ones, the agent's messages wait on the person: the Host raises that as a
//! person-wait (see `person_wait`), so neither a draft nor a panel nobody
//! remembers sits unseen for hours.
use super::agent_runtime::ControllerDraft;
use super::line_reading::TURNLESS_SUBMIT_SETTLE;
use super::{TerminalReplay, TerminalReplayError};
pub use crate::local_protocol::HeldMessages;
use crate::local_protocol::{
    AgentRuntimeLifecycle, AgentRuntimeStateProjection, HeldAgentPromptsProjection,
    HeldDraftProjection, HeldMessageSender,
};
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

/// One agent prompt across the attempts that send it again. A sender that
/// retries a refused prompt, such as the Backend waking a worker for an inbox
/// message, writes the same text each time, so the text identifies it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AgentPromptKey(u64);

impl AgentPromptKey {
    #[must_use]
    pub fn of(text: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        Self(hasher.finish())
    }
}

/// One refused agent prompt: its text's key, and
/// the messages its sender counted behind it, if it counted any.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeldAgentPrompt {
    pub key: AgentPromptKey,
    pub messages: Option<HeldMessages>,
    /// A collapsed paste refused before its first byte needs a readable editor.
    pub awaiting_editor: bool,
}

impl From<AgentPromptKey> for HeldAgentPrompt {
    fn from(key: AgentPromptKey) -> Self {
        Self {
            key,
            messages: None,
            awaiting_editor: false,
        }
    }
}

/// What holds agent prompts back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PromptsHeldBy {
    /// Text they typed and neither sent nor cleared.
    UnsentText,
    /// What their Enter may have opened where the prompt was.
    OpenedByEnter,
    /// The Host could not establish an empty line. This is no evidence
    /// of a person's draft and must never raise a wait for that person.
    AwaitingEditor,
}

/// The most distinct prompts one hold counts. Past it the
/// count stops growing, so a retry can never be counted as a new prompt.
const MAX_HELD_AGENT_PROMPTS: usize = 1024;

/// How long the person's input may hold prompts before their wait is the
/// person's. Long enough that a person still writing their message is not
/// called away from it; short enough that a forgotten draft surfaces within
/// minutes.
pub(super) const HELD_PROMPTS_GRACE: Duration = Duration::from_secs(5 * 60);

/// How many distinct held messages make the wait the person's before the
/// grace.
pub(super) const HELD_PROMPTS_DUE_COUNT: u64 = 5;

/// How long an Enter holds prompts before that says something is open. One
/// that opened nothing holds them too, until the prompt was seen back for
/// [`TURNLESS_SUBMIT_SETTLE`] or the turn it started is reported.
pub(super) const ENTER_OPENED_SOMETHING: Duration = TURNLESS_SUBMIT_SETTLE.saturating_mul(2);

/// Refused agent prompts, the largest count of the
/// messages behind them that a sender gave, and when the first of them was
/// refused: in Unix time for the projection, and on the monotonic clock for
/// the grace.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct HeldAgentPrompts {
    prompts: BTreeSet<AgentPromptKey>,
    /// The held prompts whose sender counted the messages behind them: the
    /// largest count, `messages`, stands for all of them.
    counted: BTreeSet<AgentPromptKey>,
    messages: Option<HeldMessages>,
    since_unix_ms: u64,
    since: Option<Instant>,
    /// What held them back when the first was refused.
    by: Option<PromptsHeldBy>,
}

impl HeldAgentPrompts {
    /// Returns whether the count or its senders changed.
    fn hold(
        &mut self,
        prompt: HeldAgentPrompt,
        by: PromptsHeldBy,
        now_unix_ms: u64,
        now: Instant,
    ) -> bool {
        if self.prompts.is_empty() {
            self.since_unix_ms = now_unix_ms;
            self.since = Some(now);
            self.by = Some(by);
        }
        let before = (self.count(), self.senders().to_vec());
        let HeldAgentPrompt { key, messages, .. } = prompt;
        let known = self.prompts.contains(&key)
            || (self.prompts.len() < MAX_HELD_AGENT_PROMPTS && self.prompts.insert(key));
        if let Some(messages) = messages {
            if known {
                self.counted.insert(key);
            }
            // Nothing can be read or acknowledged while the hold lasts, so
            // the backlog behind it only grows. A smaller count is an older
            // view of it, such as one claimed while a sibling wake was still
            // on its way: the largest of the stretch stands, with its senders.
            if self
                .messages
                .as_ref()
                .is_none_or(|kept| messages.count >= kept.count)
            {
                self.messages = Some(messages);
            }
        }
        (self.count(), self.senders()) != (before.0, before.1.as_slice())
    }

    /// The distinct messages held: the largest count a sender gave, and
    /// every held prompt no sender counted, once by its text.
    fn count(&self) -> u64 {
        let uncounted = (self.prompts.len() - self.counted.len()) as u64;
        match &self.messages {
            Some(messages) => messages.count.saturating_add(uncounted),
            None => uncounted,
        }
    }

    fn senders(&self) -> &[HeldMessageSender] {
        self.messages
            .as_ref()
            .map_or(&[], |messages| messages.senders.as_slice())
    }

    /// Whether any prompt is held now.
    pub(super) fn holds_any(&self) -> bool {
        !self.prompts.is_empty()
    }

    pub(super) fn release(&mut self) {
        self.prompts.clear();
        self.counted.clear();
        self.messages = None;
        self.since = None;
        self.by = None;
    }

    /// Whether the first prompt was held `time` before `now`.
    fn held_for(&self, time: Duration, now: Instant) -> bool {
        self.since
            .is_some_and(|since| now.saturating_duration_since(since) >= time)
    }

    /// Whether the messages held at `now` wait on the person: there are
    /// enough distinct ones, or the first was held a grace ago.
    pub(super) fn due(&self, now: Instant) -> bool {
        (self.holds_any() && self.count() >= HELD_PROMPTS_DUE_COUNT)
            || self.held_for(HELD_PROMPTS_GRACE, now)
    }

    fn projection(
        &self,
        draft: impl FnOnce() -> Option<HeldDraftProjection>,
    ) -> Option<HeldAgentPromptsProjection> {
        self.by.map(|by| HeldAgentPromptsProjection {
            count: self.count(),
            since_unix_ms: self.since_unix_ms,
            opened_by_enter: by == PromptsHeldBy::OpenedByEnter,
            draft: match by {
                PromptsHeldBy::UnsentText => draft(),
                PromptsHeldBy::OpenedByEnter | PromptsHeldBy::AwaitingEditor => None,
            },
            senders: self.senders().to_vec(),
        })
    }
}

impl TerminalReplay {
    /// What of the person's holds agent prompts back now. Unsent text is
    /// named first, wherever it stands: it is theirs to send or clear. Keys
    /// that only choose, such as an arrow, are no text where an Enter may
    /// have opened something to choose from.
    fn prompts_held_by(&self) -> Option<PromptsHeldBy> {
        let opened = self
            .person_enter_holds_keys()
            .then_some(PromptsHeldBy::OpenedByEnter);
        match self.unsubmitted_controller_draft {
            ControllerDraft::Empty => opened.or_else(|| {
                self.message_left_on_line()
                    .then_some(PromptsHeldBy::UnsentText)
            }),
            ControllerDraft::Uncounted {
                with_counted_text: false,
            } => opened.or(Some(PromptsHeldBy::UnsentText)),
            ControllerDraft::Counted(_) | ControllerDraft::Uncounted { .. } => {
                Some(PromptsHeldBy::UnsentText)
            }
        }
    }

    /// Whether unsent text is what holds agent prompts back, the person's or a
    /// sender's message left on the line (`left_message`), so that a refused sender can be told.
    #[must_use]
    pub fn unsent_text_holds_prompts(&self) -> bool {
        self.prompts_held_by() == Some(PromptsHeldBy::UnsentText)
    }

    // An unreadable frame can extend a hold for a refused paste. It must
    // never start one or count unrelated refusals as waiting for the editor.
    fn continuing_prompt_hold(&self) -> Option<PromptsHeldBy> {
        self.prompts_held_by().or_else(|| {
            self.held_agent_prompts
                .by
                .filter(|by| *by == PromptsHeldBy::AwaitingEditor && !self.at_empty_qwen_editor())
        })
    }

    /// Releases the held prompts to their senders' retries once what held
    /// them back no longer does. Asked at every report and republication, so
    /// the count never outlives the hold. Text typed where an Enter had held
    /// them is another hold: whoever types it is there, and has the whole
    /// grace to finish.
    pub(super) fn release_unheld_prompts(&mut self) {
        if self.continuing_prompt_hold() != self.held_agent_prompts.by {
            self.held_agent_prompts.release();
        }
    }

    /// What visibly holds prompts back at `now`: the editor or unsent text
    /// at once, what an Enter opened once it outlasts an Enter that opened
    /// nothing ([`ENTER_OPENED_SOMETHING`]).
    fn prompts_wait_behind(&self, now: Instant) -> Option<PromptsHeldBy> {
        self.continuing_prompt_hold().filter(|by| match by {
            PromptsHeldBy::UnsentText | PromptsHeldBy::AwaitingEditor => true,
            PromptsHeldBy::OpenedByEnter => self
                .held_agent_prompts
                .held_for(ENTER_OPENED_SOMETHING, now),
        })
    }

    /// What holds prompts back whose wait is the person's at `now`.
    pub(super) fn held_prompts_due(&self, now: Instant) -> Option<PromptsHeldBy> {
        self.prompts_wait_behind(now)
            .filter(|_| self.held_agent_prompts.due(now))
    }

    /// Records that an agent prompt to the running conversation was refused
    /// while awaiting the editor or the person. The pane and session
    /// listings show how many prompts are held and since when, so
    /// nobody reads the agent as idle while its messages wait. Returns the
    /// projection to publish when the count changed, or when enough prompts
    /// are now held that their wait is the person's.
    pub fn hold_agent_prompt(
        &mut self,
        prompt: impl Into<HeldAgentPrompt>,
        now_unix_ms: u64,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.hold_agent_prompt_at(prompt.into(), now_unix_ms, Instant::now())
    }

    pub(super) fn hold_agent_prompt_at(
        &mut self,
        prompt: HeldAgentPrompt,
        now_unix_ms: u64,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.release_unheld_prompts();
        let Some(by) = self.prompts_held_by().or_else(|| {
            prompt
                .awaiting_editor
                .then_some(PromptsHeldBy::AwaitingEditor)
        }) else {
            return Ok(None);
        };
        if !self.held_agent_prompts.hold(prompt, by, now_unix_ms, now) {
            return Ok(None);
        }
        self.republish_presentation(now)
    }

    /// Held prompts are published only beside a running agent, with the
    /// draft that holds them while the Host counts every character of it.
    pub(super) fn held_prompts_projection(
        &self,
        lifecycle: AgentRuntimeLifecycle,
        now: Instant,
    ) -> Option<HeldAgentPromptsProjection> {
        self.prompts_wait_behind(now)
            .filter(|_| lifecycle == AgentRuntimeLifecycle::Running)?;
        self.held_agent_prompts.projection(|| self.held_draft())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counted(text: &[u8], count: u64, senders: Vec<HeldMessageSender>) -> HeldAgentPrompt {
        HeldAgentPrompt {
            key: AgentPromptKey::of(text),
            awaiting_editor: false,
            messages: Some(HeldMessages { count, senders }),
        }
    }

    fn lead(messages: u64) -> HeldMessageSender {
        HeldMessageSender {
            agent_id: Some("agent-lead".into()),
            label: None,
            decision_answer: false,
            messages,
        }
    }

    #[test]
    fn held_prompts_are_due_after_the_grace_or_at_the_count() {
        let start = Instant::now();
        let mut held = HeldAgentPrompts::default();
        assert!(!held.due(start + HELD_PROMPTS_GRACE), "nothing held");
        assert!(held.hold(
            AgentPromptKey::of(b"first").into(),
            PromptsHeldBy::UnsentText,
            1_000,
            start
        ));
        assert!(!held.due(start + HELD_PROMPTS_GRACE - Duration::from_millis(1)));
        assert!(held.due(start + HELD_PROMPTS_GRACE));

        let later = start + Duration::from_secs(1);
        assert!(
            !held.hold(
                AgentPromptKey::of(b"first").into(),
                PromptsHeldBy::UnsentText,
                2_000,
                later
            ),
            "a retry is the same prompt"
        );
        for index in 1..HELD_PROMPTS_DUE_COUNT {
            assert!(!held.due(later), "{index} held is not enough yet");
            assert!(held.hold(
                AgentPromptKey::of(&index.to_be_bytes()).into(),
                PromptsHeldBy::UnsentText,
                2_000,
                later
            ));
        }
        assert!(held.due(later));
        assert_eq!(
            held.projection(|| None)
                .map(|projection| projection.since_unix_ms),
            Some(1_000),
            "the first refusal dates them all"
        );

        held.release();
        assert!(!held.holds_any());
        assert!(!held.due(start + 2 * HELD_PROMPTS_GRACE));
        assert!(held.hold(
            AgentPromptKey::of(b"again").into(),
            PromptsHeldBy::UnsentText,
            9_000,
            later
        ));
        assert!(
            !held.due(later + HELD_PROMPTS_GRACE / 2),
            "new unsent input starts its own grace"
        );
    }

    #[test]
    fn repeats_a_sender_counted_once_never_make_the_wait_due_but_distinct_messages_do() {
        let start = Instant::now();
        let mut held = HeldAgentPrompts::default();
        // One sender repeats one message five times. Each wake reads
        // differently (a digest names the growing backlog), but the sender
        // counts one distinct message behind all of them.
        for attempt in 0..HELD_PROMPTS_DUE_COUNT {
            held.hold(
                counted(&attempt.to_be_bytes(), 1, vec![lead(1)]),
                PromptsHeldBy::UnsentText,
                1_000,
                start,
            );
        }
        assert!(!held.due(start), "five copies of one message");
        let projection = held.projection(|| None).unwrap();
        assert_eq!(projection.count, 1);
        assert_eq!(projection.senders, vec![lead(1)]);

        // Five distinct messages from the same sender are due at once.
        let mut distinct = HeldAgentPrompts::default();
        for count in 1..=HELD_PROMPTS_DUE_COUNT {
            assert!(!distinct.due(start), "{} distinct", count - 1);
            assert!(distinct.hold(
                counted(&count.to_be_bytes(), count, vec![lead(count)]),
                PromptsHeldBy::UnsentText,
                1_000,
                start,
            ));
        }
        assert!(distinct.due(start));
        assert_eq!(distinct.projection(|| None).unwrap().count, 5);
    }

    #[test]
    fn the_largest_count_stands_for_every_counted_prompt_and_the_rest_count_by_text() {
        let start = Instant::now();
        let mut held = HeldAgentPrompts::default();
        let nightly = HeldMessageSender {
            agent_id: None,
            label: Some("nightly".into()),
            decision_answer: false,
            messages: 1,
        };
        assert!(held.hold(
            AgentPromptKey::of(b"a person's other prompt").into(),
            PromptsHeldBy::UnsentText,
            1_000,
            start
        ));
        assert!(held.hold(
            counted(b"wake one", 2, vec![lead(2)]),
            PromptsHeldBy::UnsentText,
            1_100,
            start
        ));
        assert_eq!(
            held.count(),
            3,
            "two counted messages and one prompt by its text"
        );
        // A retry of a counted wake with a newer count updates the senders.
        assert!(held.hold(
            counted(b"wake one", 3, vec![lead(2), nightly.clone()]),
            PromptsHeldBy::UnsentText,
            1_200,
            start,
        ));
        let projection = held.projection(|| None).unwrap();
        assert_eq!(projection.count, 4);
        assert_eq!(projection.senders, vec![lead(2), nightly.clone()]);
        assert!(
            !held.hold(
                counted(b"wake two", 3, vec![lead(2), nightly.clone()]),
                PromptsHeldBy::UnsentText,
                1_300,
                start
            ),
            "a second wake for the same backlog changes nothing"
        );
        assert_eq!(held.count(), 4);
        assert!(
            !held.hold(
                counted(b"wake one", 2, vec![lead(2)]),
                PromptsHeldBy::UnsentText,
                1_400,
                start
            ),
            "a smaller count claimed earlier never lowers it"
        );
        assert_eq!(held.count(), 4);
        assert_eq!(held.senders(), &[lead(2), nightly][..]);

        held.release();
        assert!(!held.holds_any());
        let released = held.projection(|| None);
        assert_eq!(released, None);
        assert!(held.hold(
            AgentPromptKey::of(b"later").into(),
            PromptsHeldBy::UnsentText,
            2_000,
            start
        ));
        assert_eq!(
            held.projection(|| None).unwrap().senders,
            Vec::new(),
            "a release forgets the senders"
        );
    }
}
