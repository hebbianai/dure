//! A fresh agent's brief its sender left with the Host
//! (`hold_until_admitted`).
//!
//! A sender waits a bounded time for the agent's start. When the start is
//! still converging at the end of that wait, the Host keeps the brief beside
//! its one-shot authority instead of refusing it, and the runtime's writer
//! types it once its admission says so. One brief is held at a time: the
//! same brief sent again finds it held, and another brief is refused. The
//! hold lasts until its attempt is over: the brief written, the one attempt
//! spent another way, the agent gone, or a silent Gemini resume whose
//! start grace ran out without authority to write. A question still waits,
//! and so does Gemini on Windows, where nobody could be told.
//!
//! A brief on its way goes before every other write a sender's guard admits
//! (`input_reserved_for_person`): while one of its writes waits for the start
//! or the Host holds it, `dure send` waits too. Written first, that text
//! would take the brief's one attempt, or reach a start still converging.
//! Before the provider's first report a held brief does so only while the
//! start still moves (`HELD_BRIEF_START_GRACE`), so a provider that never
//! reports keeps its brief but not its terminal. Once written, the brief
//! goes first until the program shows it took its Enter up
//! (`brief_submit`).
//!
//! What became of the brief is published with the agent's state
//! (`fresh_prompt`) for the rest of the epoch, because its sender was only
//! told that the Host holds it: held, written, or let go and why.

use super::{
    AgentPromptAdmission, AgentPromptKey, AgentPromptTarget, AgentProvider, TerminalReplay,
};
use crate::local_protocol::{
    AgentRuntimeLifecycle, AgentRuntimeStateProjection, FreshPromptLetGoReason,
    FreshPromptProjection, FreshPromptState,
};
use std::time::{Duration, Instant};

/// Before the provider's first report, how long a held brief keeps senders'
/// other writes back after the agent's start last moved: the hold began, or
/// the program changed its status. Once the program is past its dialogs and
/// first-run questions, its provider reports its start within about a second
/// (Claude Code about half a second after its prompt shows), and the brief
/// goes first. A provider that never reports, such as one whose hooks fail,
/// leaves the terminal to senders again. A silent Gemini resume can also
/// give up an unwritable brief at that point (`fresh_prompt_end`).
pub(super) const HELD_BRIEF_START_GRACE: Duration = Duration::from_secs(10);

/// A loaded Gemini took up to 21 seconds to reach the model on resume.
/// A question can take arbitrarily longer and gets a fresh grace on close.
const GEMINI_BRIEF_START_GRACE: Duration = Duration::from_secs(30);

/// A brief the Host holds: its text, and when the agent's start last moved
/// while it waited.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct HeldBrief {
    key: AgentPromptKey,
    /// None while a Gemini question owns the keys.
    start_moved_at: Option<Instant>,
}

/// What became of the brief a sender left with the Host in this epoch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LeftBrief {
    key: AgentPromptKey,
    fate: FreshPromptProjection,
}

/// What asking the Host to hold a fresh brief found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FreshPromptHold {
    /// Nothing was held: this brief is now, and its writer must start.
    Started,
    /// This same brief is already held, and its writer runs.
    AlreadyHeld,
    /// Another brief is held.
    Taken,
    /// The sender's wait expired without authority to keep the brief.
    Unavailable,
}

impl TerminalReplay {
    /// Holds the fresh brief whose text gives `key`; see the module.
    pub fn hold_fresh_prompt(&mut self, key: AgentPromptKey) -> FreshPromptHold {
        self.hold_fresh_prompt_at(key, Instant::now())
    }

    pub(super) fn hold_fresh_prompt_at(
        &mut self,
        key: AgentPromptKey,
        now: Instant,
    ) -> FreshPromptHold {
        match self.held_fresh_prompt {
            // This is the sender's deadline. A missing model can leave a
            // perfectly drawn editor up forever. Do not promise a late write.
            None if self.startup_without_model() => FreshPromptHold::Unavailable,
            // A launcher can have a private state before its first report.
            // Only a published projection can tell the sender we let go. A
            // Windows launch is never let go in silence (`fresh_prompt_end`).
            None if self.agent_runtime_state().is_none()
                && !self.launch_requires_editor
                && (self.launch_provider == Some(AgentProvider::Gemini) || self.is_gemini()) =>
            {
                FreshPromptHold::Unavailable
            }
            None => {
                self.held_fresh_prompt = Some(HeldBrief {
                    key,
                    start_moved_at: Some(now),
                });
                if self.is_gemini() && !self.synchronized_update.is_open() {
                    self.follow_held_brief_question(self.gemini_start_question(), now);
                }
                self.left_brief = Some(LeftBrief {
                    key,
                    fate: FreshPromptProjection::HELD,
                });
                FreshPromptHold::Started
            }
            Some(held) if held.key == key => FreshPromptHold::AlreadyHeld,
            Some(_) => FreshPromptHold::Taken,
        }
    }

    /// The program changed its status: the start of an agent whose brief is
    /// held moved, and the brief keeps the terminal for another grace.
    pub(super) fn held_brief_start_moved(&mut self, now: Instant) {
        if let Some(held) = &mut self.held_fresh_prompt
            && let Some(moved) = &mut held.start_moved_at
        {
            *moved = now;
        }
    }

    /// Only a finished frame can show that the question left. Count
    /// from that frame, even if the brief arrived during the question.
    pub(super) fn follow_held_brief_question(&mut self, question: bool, now: Instant) {
        if let Some(held) = &mut self.held_fresh_prompt {
            if question {
                held.start_moved_at = None;
            } else {
                held.start_moved_at.get_or_insert(now);
            }
        }
    }

    fn within_brief_grace(&self, held: HeldBrief, now: Instant) -> bool {
        let grace = if self.is_gemini() {
            if self.synchronized_update.is_open() {
                return true;
            }
            GEMINI_BRIEF_START_GRACE
        } else {
            HELD_BRIEF_START_GRACE
        };
        held.start_moved_at
            .is_none_or(|at| now.saturating_duration_since(at) < grace)
    }

    /// Lets the held brief go once its writer is done with it: for `unwritten`
    /// when nothing of it reached the terminal.
    pub fn release_fresh_prompt(&mut self, unwritten: FreshPromptLetGoReason) {
        self.held_fresh_prompt = None;
        if let Some(left) = &mut self.left_brief {
            if left.fate.state == FreshPromptState::Held {
                left.fate = FreshPromptProjection::let_go(unwritten);
            }
        }
    }

    /// The first bytes of the fresh brief whose text gives `key` reached the
    /// terminal, whoever wrote it. A brief left with the Host is written then,
    /// also when the rest of it fails: sending it again would repeat what the
    /// program took.
    pub fn fresh_prompt_reached_terminal(&mut self, key: AgentPromptKey) {
        if let Some(left) = self.left_brief.as_mut().filter(|left| left.key == key) {
            left.fate = FreshPromptProjection::WRITTEN;
        }
    }

    /// The projection to publish when what became of the brief changed.
    pub fn fresh_prompt_publication(&mut self) -> Option<AgentRuntimeStateProjection> {
        self.republish_presentation(Instant::now()).ok().flatten()
    }

    /// What became of the brief left with the Host, beside an agent in
    /// `lifecycle`. One still held when the agent exits is not given any
    /// more, before its writer comes to say so.
    pub(super) fn fresh_prompt_projection(
        &self,
        lifecycle: AgentRuntimeLifecycle,
    ) -> Option<FreshPromptProjection> {
        let fate = self.left_brief?.fate;
        if fate.state != FreshPromptState::Held || lifecycle != AgentRuntimeLifecycle::Exited {
            return Some(fate);
        }
        Some(FreshPromptProjection::let_go(
            if self.fresh_agent_prompt_consumed {
                FreshPromptLetGoReason::PersonPrompt
            } else {
                FreshPromptLetGoReason::AgentExited
            },
        ))
    }

    /// Another agent started in the terminal after one exited: what became of
    /// a brief for that one is nothing about this one.
    pub(super) fn forget_exited_agents_brief(&mut self) {
        if self.held_fresh_prompt.is_none() {
            self.left_brief = None;
        }
    }

    /// A write of a fresh brief began: it waits for the agent's start, then
    /// writes. Each one ends with `fresh_prompt_write_ended`.
    pub fn fresh_prompt_write_began(&mut self) {
        self.awaited_fresh_prompts = self.awaited_fresh_prompts.saturating_add(1);
    }

    /// A write of a fresh brief ended: written, refused or held.
    pub fn fresh_prompt_write_ended(&mut self) {
        self.awaited_fresh_prompts = self.awaited_fresh_prompts.saturating_sub(1);
    }

    /// Whether a fresh brief is on its way at `now`: a write of it waits for
    /// the start or is being written, the Host holds it while the provider
    /// has reported its start or the start moved within its grace, or the
    /// program has not shown it took its Enter up (`brief_submit`). See the
    /// module.
    pub(super) fn fresh_prompt_on_its_way(&self, now: Instant) -> bool {
        self.awaited_fresh_prompts != 0
            || self.held_fresh_prompt.is_some_and(|held| {
                self.provider_start != super::ProviderStart::Unreported
                    || self.within_brief_grace(held, now)
            })
            || self.brief_enter_untaken(now)
    }

    #[cfg(test)]
    pub(super) fn fresh_prompt_attempt_over(&self, target: &AgentPromptTarget) -> bool {
        self.fresh_prompt_end(target).is_some()
    }

    /// Why a held brief can no longer be written. A launch identity alone
    /// may never be confirmed. Give Gemini the start grace after the sender
    /// stops waiting, but never time out a live question or a ready editor.
    pub(crate) fn fresh_prompt_end(
        &self,
        target: &AgentPromptTarget,
    ) -> Option<FreshPromptLetGoReason> {
        if self.fresh_prompt_spent(target) {
            return Some(FreshPromptLetGoReason::PersonPrompt);
        }
        let runtime = self.agent_runtime_state.as_ref()?;
        if runtime.lifecycle == AgentRuntimeLifecycle::Exited {
            return Some(FreshPromptLetGoReason::AgentExited);
        }
        if !target.started_by_report()
            || !self.is_gemini()
            || self.within_brief_grace(self.held_fresh_prompt?, Instant::now())
        {
            return None;
        }
        if self.launch_conversation_in_doubt {
            return Some(FreshPromptLetGoReason::WriteFailed);
        }
        // A Windows launch publishes nothing before the agent's own report,
        // so nobody would learn of the end: the brief waits for the editor.
        if self.launch_requires_editor
            || !self.gemini_launch_identity()
            || self.editor_holds_input()
            || self.terminal_dialog_open()
            || self.has_open_provider_prompt()
            || runtime.startup_gate.is_some()
        {
            return None;
        }
        // A long dialog may just have yielded to the editor. Give it the
        // same settling interval as if it appeared before the deadline.
        if self.provider_start != super::ProviderStart::Ready && self.at_available_gemini_editor() {
            return None;
        }
        (self.agent_prompt_admission(target) != AgentPromptAdmission::Eligible)
            .then_some(FreshPromptLetGoReason::WriteFailed)
    }

    /// Whether `target` is a fresh brief whose one attempt is used up: by an
    /// earlier write, or by keys pressed before a provider admitted on its
    /// process alone could report a turn they began
    /// (`AgentPromptTarget::started_by_report`).
    pub fn fresh_prompt_spent(&self, target: &AgentPromptTarget) -> bool {
        target.is_fresh()
            && (self.fresh_agent_prompt_consumed
                || (self.input_before_provider_start && !target.started_by_report()))
    }
}
