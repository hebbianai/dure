//! Agent prompts the person's unsent text holds back.
//!
//! A prompt to the running conversation, such as an inbox message, is
//! refused while the person's unsent text stands at the prompt: Dure never
//! types over it or sends it for them. The Host counts each such prompt once
//! however often its sender retries it, and publishes the count beside the
//! running agent (`held_prompts`), so nobody reads the agent as idle while
//! its messages wait.
//!
//! The count lives exactly as long as that text: an erase back to an empty
//! line or a submit releases the prompts to their senders' retries. Once
//! the text has held prompts for [`HELD_PROMPTS_GRACE`], or held
//! [`HELD_PROMPTS_DUE_COUNT`] of them, the agent's messages wait on the
//! person: the Host raises that as a person-wait (see `person_wait`), so a
//! draft nobody remembers does not sit unseen for hours.
use super::{TerminalReplay, TerminalReplayError};
use crate::local_protocol::{
    AgentRuntimeLifecycle, AgentRuntimeStateProjection, HeldAgentPromptsProjection,
    HeldDraftProjection,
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

/// The most distinct prompts one stretch of unsent input counts. Past it the
/// count stops growing, so a retry can never be counted as a new prompt.
const MAX_HELD_AGENT_PROMPTS: usize = 1024;

/// How long unsent text may hold prompts before their wait is the person's.
/// Long enough that a person still writing their message is not called away
/// from it; short enough that a forgotten draft surfaces within minutes.
pub(super) const HELD_PROMPTS_GRACE: Duration = Duration::from_secs(5 * 60);

/// How many distinct prompts make the wait the person's before the grace.
pub(super) const HELD_PROMPTS_DUE_COUNT: usize = 5;

/// Agent prompts the person's unsent input refused, and when the first of
/// them was refused: in Unix time for the projection, and on the monotonic
/// clock for the grace.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct HeldAgentPrompts {
    prompts: BTreeSet<AgentPromptKey>,
    since_unix_ms: u64,
    since: Option<Instant>,
}

impl HeldAgentPrompts {
    /// Returns whether the count changed.
    fn hold(&mut self, prompt: AgentPromptKey, now_unix_ms: u64, now: Instant) -> bool {
        if self.prompts.is_empty() {
            self.since_unix_ms = now_unix_ms;
            self.since = Some(now);
        }
        self.prompts.len() < MAX_HELD_AGENT_PROMPTS && self.prompts.insert(prompt)
    }

    /// Whether any prompt is held now.
    pub(super) fn holds_any(&self) -> bool {
        !self.prompts.is_empty()
    }

    /// Returns whether any prompt was held.
    pub(super) fn release(&mut self) -> bool {
        let held = !self.prompts.is_empty();
        self.prompts.clear();
        self.since = None;
        held
    }

    /// Whether the prompts held at `now` wait on the person: there are
    /// enough of them, or the first was held a grace ago.
    pub(super) fn due(&self, now: Instant) -> bool {
        self.prompts.len() >= HELD_PROMPTS_DUE_COUNT
            || self
                .since
                .is_some_and(|since| now.saturating_duration_since(since) >= HELD_PROMPTS_GRACE)
    }

    fn projection(
        &self,
        draft: impl FnOnce() -> Option<HeldDraftProjection>,
    ) -> Option<HeldAgentPromptsProjection> {
        (!self.prompts.is_empty()).then(|| HeldAgentPromptsProjection {
            count: self.prompts.len() as u64,
            since_unix_ms: self.since_unix_ms,
            draft: draft(),
        })
    }
}

impl TerminalReplay {
    /// Records that an agent prompt to the running conversation was refused
    /// because the person's unsent input stands at the prompt. The pane and
    /// session listings show how many prompts that input holds and since
    /// when, so nobody reads the agent as idle while its messages wait.
    /// Returns the projection to publish when the count changed, or when
    /// enough prompts are now held that their wait is the person's.
    pub fn hold_agent_prompt(
        &mut self,
        prompt: AgentPromptKey,
        now_unix_ms: u64,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        self.hold_agent_prompt_at(prompt, now_unix_ms, Instant::now())
    }

    pub(super) fn hold_agent_prompt_at(
        &mut self,
        prompt: AgentPromptKey,
        now_unix_ms: u64,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        if !self.has_unsubmitted_controller_draft()
            || !self.held_agent_prompts.hold(prompt, now_unix_ms, now)
        {
            return Ok(None);
        }
        self.republish_presentation(now)
    }

    /// Held prompts are published only beside a running agent, with the
    /// draft that holds them while the Host counts every character of it.
    pub(super) fn held_prompts_projection(
        &self,
        lifecycle: AgentRuntimeLifecycle,
    ) -> Option<HeldAgentPromptsProjection> {
        (lifecycle == AgentRuntimeLifecycle::Running)
            .then(|| self.held_agent_prompts.projection(|| self.held_draft()))
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_prompts_are_due_after_the_grace_or_at_the_count() {
        let start = Instant::now();
        let mut held = HeldAgentPrompts::default();
        assert!(!held.due(start + HELD_PROMPTS_GRACE), "nothing held");
        assert!(held.hold(AgentPromptKey::of(b"first"), 1_000, start));
        assert!(!held.due(start + HELD_PROMPTS_GRACE - Duration::from_millis(1)));
        assert!(held.due(start + HELD_PROMPTS_GRACE));

        let later = start + Duration::from_secs(1);
        assert!(
            !held.hold(AgentPromptKey::of(b"first"), 2_000, later),
            "a retry is the same prompt"
        );
        for index in 1..HELD_PROMPTS_DUE_COUNT {
            assert!(!held.due(later), "{index} held is not enough yet");
            assert!(held.hold(AgentPromptKey::of(&index.to_be_bytes()), 2_000, later));
        }
        assert!(held.due(later));
        assert_eq!(
            held.projection(|| None)
                .map(|projection| projection.since_unix_ms),
            Some(1_000),
            "the first refusal dates them all"
        );

        assert!(held.release());
        assert!(!held.due(start + 2 * HELD_PROMPTS_GRACE));
        assert!(held.hold(AgentPromptKey::of(b"again"), 9_000, later));
        assert!(
            !held.due(later + HELD_PROMPTS_GRACE / 2),
            "new unsent input starts its own grace"
        );
    }
}
