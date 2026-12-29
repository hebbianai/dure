use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::{ProviderEpoch, SessionHost, SessionHostError};
use crate::local_protocol::{
    AgentRuntimeStateProjection, DismissLimitMenuRefusal, FreshPromptLetGoReason, SessionFence,
};
use crate::terminal_replay::{
    AttentionResponse, ControllerDraftEdit, DeferredPaste, DraftGuardScope, HeldAgentPrompt,
    ProgramStatusRead, SenderEditor, SubmitWrite,
};

impl SessionHost {
    /// Consumes fresh-prompt authority after a controller-to-PTY operation may
    /// have changed the terminal, without classifying control-only bytes as a
    /// pending draft.
    pub fn record_controller_write(
        &mut self,
        expected_fence: &SessionFence,
    ) -> Result<(), SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay.record_controller_write();
        Ok(())
    }

    /// Marks a successful draft-capable controller-to-PTY write as user-owned
    /// runtime state. Submission and provider acknowledgement are separate,
    /// so automatic idle replacement cannot discard an unsubmitted draft or
    /// incomplete interaction that has no corresponding output delta.
    pub fn record_controller_input(
        &mut self,
        expected_fence: &SessionFence,
    ) -> Result<(), SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay.record_controller_input();
        Ok(())
    }

    /// Records one accepted edit of the person's unsubmitted line. Typed
    /// characters are counted and Backspaces count against them, so a draft
    /// that was typed and then erased again stops refusing draft-guarded
    /// automation and inbox wakes without waiting for an Enter. Returns the
    /// projection to publish when that releases held agent prompts.
    pub fn record_controller_draft_edit(
        &mut self,
        expected_fence: &SessionFence,
        edit: ControllerDraftEdit,
        read: ProgramStatusRead,
    ) -> Result<Option<AgentRuntimeStateProjection>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay
            .record_controller_draft_edit(edit, read)
            .map_err(SessionHostError::from)
    }

    /// Records that a controller key that cannot insert text reached the
    /// PTY, such as Ctrl+C or Delete. A line editor may have acted on it, so
    /// a counted draft stops being resolvable until the person edits it
    /// again. Returns the projection to publish when that took a held
    /// draft's preview away.
    pub fn record_controller_non_inserting_key(
        &mut self,
        expected_fence: &SessionFence,
    ) -> Result<Option<AgentRuntimeStateProjection>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay
            .record_controller_non_inserting_key()
            .map_err(SessionHostError::from)
    }

    /// Records Right reaching the PTY: it may accept a suggestion the line
    /// editor draws after the cursor, which is text the Host cannot count,
    /// and otherwise inserts nothing. See
    /// `TerminalReplay::record_controller_suggestion_key`.
    pub fn record_controller_suggestion_key(
        &mut self,
        expected_fence: &SessionFence,
        read: ProgramStatusRead,
    ) -> Result<Option<AgentRuntimeStateProjection>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay
            .record_controller_suggestion_key(read)
            .map_err(SessionHostError::from)
    }

    /// Records that an agent prompt to the running conversation was refused
    /// while the person's unsent text, or what their Enter opened, holds
    /// prompts back, so the pane and session listings can say how many
    /// messages wait, from whom and since when. Returns the projection to
    /// publish when that changed.
    pub fn hold_agent_prompt(
        &mut self,
        expected_fence: &SessionFence,
        prompt: impl Into<HeldAgentPrompt>,
    ) -> Result<Option<AgentRuntimeStateProjection>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        let now_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        replay
            .hold_agent_prompt(prompt, now_unix_ms)
            .map_err(SessionHostError::from)
    }

    /// Reports whether the person's unsent text is what holds agent prompts
    /// back. A refused sender is told so (`hmux_input_draft_pending`).
    pub fn unsent_text_holds_prompts(
        &self,
        expected_fence: &SessionFence,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.unsent_text_holds_prompts())
    }

    /// Reports whether draft-guarded automation within `scope` must leave
    /// the terminal to its person; see
    /// `TerminalReplay::input_reserved_within`. Read under the serialized PTY
    /// writer before the first byte, like the draft.
    pub fn input_reserved_within(
        &self,
        expected_fence: &SessionFence,
        scope: DraftGuardScope,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.input_reserved_within(scope))
    }

    /// Reports whether this agent prompt waits out the provider's limit;
    /// see `TerminalReplay::holds_agent_prompt`.
    pub fn holds_agent_prompt(
        &self,
        expected_fence: &SessionFence,
        target: &crate::terminal_replay::AgentPromptTarget,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.holds_agent_prompt(target))
    }

    /// Whether a dialog holds the terminal's keys; see
    /// `TerminalReplay::terminal_dialog_open`. A write the Host does not
    /// admit for a sender reads it before the PTY I/O lock, to settle the
    /// provider's output first: its keys may be read as that dialog's answer.
    pub fn terminal_dialog_open(
        &self,
        expected_fence: &SessionFence,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.terminal_dialog_open())
    }

    /// Records a bare Escape that reached the PTY. During a provider-reported
    /// working turn it may be a person interrupting that turn, which the
    /// provider need not report, so the Host admits agent prompts while the
    /// pane stays busy for idle replacement, account switches and
    /// hibernation.
    pub fn record_controller_interrupt_request(
        &mut self,
        expected_fence: &SessionFence,
    ) -> Result<Option<AgentRuntimeStateProjection>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay
            .record_controller_interrupt_request()
            .map_err(SessionHostError::from)
    }

    /// Reports whether a bare Escape reached a provider-reported working turn
    /// that no later provider report or accepted submit has superseded.
    pub fn has_interrupt_request(
        &self,
        expected_fence: &SessionFence,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.has_interrupt_request())
    }

    /// Records that controller key input reached the PTY, so an attention it
    /// may have answered admits no attention response any more.
    pub fn record_controller_key_input(
        &mut self,
        expected_fence: &SessionFence,
    ) -> Result<(), SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay.record_controller_key_input();
        Ok(())
    }

    /// Rechecks under the serialized PTY writer whether a bare Escape may be
    /// written to close a running provider's usage-limit menu; see
    /// `TerminalReplay::dismiss_limit_menu_admitted_at`.
    pub fn dismiss_limit_menu_admitted(
        &self,
        expected_fence: &SessionFence,
        read: ProgramStatusRead,
    ) -> Result<Result<(), DismissLimitMenuRefusal>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.dismiss_limit_menu_admitted_at(read, Instant::now()))
    }

    /// Records that a guarded dismiss Escape reached the PTY; see
    /// `TerminalReplay::record_limit_menu_dismiss_written_at`.
    pub fn record_limit_menu_dismiss_written(
        &mut self,
        expected_fence: &SessionFence,
    ) -> Result<(), SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay.record_limit_menu_dismiss_written_at(Instant::now());
        Ok(())
    }

    /// The rule used at admission and again before the first byte.
    pub fn sender_editor(&self) -> Option<SenderEditor> {
        match &self.current {
            ProviderEpoch::Running { replay, .. } => replay.sender_editor(),
            _ => None,
        }
    }

    /// The encoded sender paste whose Enter must wait for its redraw.
    pub fn deferred_paste(&self, text: &str) -> Option<DeferredPaste> {
        match &self.current {
            ProviderEpoch::Running { replay, .. } => replay.deferred_paste(text),
            _ => None,
        }
    }

    /// Check the frame under the same lock as the first PTY byte.
    pub fn deferred_paste_ready(&self) -> bool {
        matches!(&self.current, ProviderEpoch::Running { replay, .. }
            if replay.deferred_paste_ready() && !replay.has_unsubmitted_controller_draft())
    }

    /// Reserve the line at the first written byte of a deferred submit.
    pub fn record_deferred_paste(
        &mut self,
        expected_fence: &SessionFence,
        paste: DeferredPaste,
    ) -> Result<Option<Instant>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.record_deferred_paste(paste))
    }

    /// Recheck the same writer's reservation under the serialized PTY lock.
    pub fn deferred_enter(
        &mut self,
        expected_fence: &SessionFence,
        id: Instant,
        now: Instant,
    ) -> Option<bool> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return None;
        };
        expected_fence.ensure_matches(replay.fence()).ok()?;
        replay.deferred_enter(id, now)
    }

    /// Claims the Host's own Enter for a sender whose Enter the program never
    /// read, once it is due; see `TerminalReplay::claim_resubmit`.
    pub fn claim_resubmit(
        &mut self,
        expected_fence: &SessionFence,
        now: Instant,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.claim_resubmit(now))
    }

    /// Rechecks the claimed Enter under the caller's serialized PTY writer; see `TerminalReplay::resubmit_admitted`.
    pub fn resubmit_admitted(
        &self,
        expected_fence: &SessionFence,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.resubmit_admitted())
    }

    /// Rechecks one attention response under the caller's serialized PTY
    /// writer, decided on `read`: the attention it names is current and
    /// unanswered, and its key goes to that attention's dialog; see
    /// `TerminalReplay::attention_response_admitted`.
    pub fn attention_response_admitted(
        &self,
        expected_fence: &SessionFence,
        response: &AttentionResponse,
        read: ProgramStatusRead,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.attention_response_admitted(response, read, Instant::now()))
    }

    /// How a Host that can not settle the provider's output read it before a
    /// write at `now`; see `TerminalReplay::read_without_settling`.
    pub fn read_without_settling(
        &self,
        expected_fence: &SessionFence,
        now: Instant,
    ) -> Result<ProgramStatusRead, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.read_without_settling(now))
    }

    /// Whether one attention response waits at `now` before its key is
    /// written; see `TerminalReplay::attention_response_waits`.
    pub fn attention_response_waits(
        &self,
        expected_fence: &SessionFence,
        response: &AttentionResponse,
        now: Instant,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.attention_response_waits(response, now))
    }

    /// When one attention response may be written, if it waits for that at
    /// all; see `TerminalReplay::attention_response_ready_at`.
    pub fn attention_response_ready_at(
        &self,
        expected_fence: &SessionFence,
        response: &AttentionResponse,
    ) -> Result<Option<Instant>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.attention_response_ready_at(response))
    }

    /// Rechecks one draft resolution under the caller's serialized PTY
    /// writer: the draft it names is current and resolvable, and no dialog
    /// would take its keys. Once admitted, its keys act on the text the
    /// person saw; see `TerminalReplay::admit_draft_resolution`.
    pub fn admit_draft_resolution(
        &mut self,
        expected_fence: &SessionFence,
        expected_draft_revision: u64,
    ) -> Result<bool, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.admit_draft_resolution(expected_draft_revision))
    }

    /// Observes whether the Host should wait for provider-event startup,
    /// proceed to the serialized PTY cut, or refuse this attempt.
    pub fn agent_prompt_admission(
        &self,
        expected_fence: &SessionFence,
        target: &crate::terminal_replay::AgentPromptTarget,
    ) -> Result<crate::terminal_replay::AgentPromptAdmission, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.agent_prompt_admission(target))
    }

    /// Holds a fresh brief for the agent's start; see
    /// `TerminalReplay::hold_fresh_prompt`.
    pub fn hold_fresh_prompt(
        &mut self,
        expected_fence: &SessionFence,
        key: crate::terminal_replay::AgentPromptKey,
    ) -> Result<crate::terminal_replay::FreshPromptHold, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.hold_fresh_prompt(key))
    }

    /// Lets the fresh brief held in the epoch `expected_fence` names go, for
    /// `unwritten` when nothing of it was written. A Host whose provider epoch
    /// ended holds nothing any more, and another epoch's brief is its own.
    pub fn release_fresh_prompt(
        &mut self,
        expected_fence: &SessionFence,
        unwritten: FreshPromptLetGoReason,
    ) {
        if let ProviderEpoch::Running { replay, .. } = &mut self.current {
            if expected_fence.ensure_matches(replay.fence()).is_ok() {
                replay.release_fresh_prompt(unwritten);
            }
        }
    }

    /// The first bytes of a fresh brief reached the terminal; see
    /// `TerminalReplay::fresh_prompt_reached_terminal`.
    pub fn fresh_prompt_reached_terminal(
        &mut self,
        expected_fence: &SessionFence,
        key: crate::terminal_replay::AgentPromptKey,
    ) -> Result<(), SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay.fresh_prompt_reached_terminal(key);
        Ok(())
    }

    /// The agent projection to publish when what became of the brief left
    /// with the Host changed. The change itself stands even when it cannot be
    /// published now.
    pub fn fresh_prompt_publication(&mut self) -> Option<AgentRuntimeStateProjection> {
        match &mut self.current {
            ProviderEpoch::Running { replay, .. } => replay.fresh_prompt_publication(),
            _ => None,
        }
    }

    /// A write of a fresh brief began; see
    /// `TerminalReplay::fresh_prompt_write_began`.
    pub fn fresh_prompt_write_began(
        &mut self,
        expected_fence: &SessionFence,
    ) -> Result<(), SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay.fresh_prompt_write_began();
        Ok(())
    }

    /// A write of a fresh brief that began in the epoch `expected_fence`
    /// names ended. Another epoch never counted it.
    pub fn fresh_prompt_write_ended(&mut self, expected_fence: &SessionFence) {
        if let ProviderEpoch::Running { replay, .. } = &mut self.current {
            if expected_fence.ensure_matches(replay.fence()).is_ok() {
                replay.fresh_prompt_write_ended();
            }
        }
    }

    /// The terminal's reason for letting a held brief go, if any.
    /// An ended or replaced epoch ends it too.
    #[must_use]
    pub fn fresh_prompt_end(
        &self,
        expected_fence: &SessionFence,
        target: &crate::terminal_replay::AgentPromptTarget,
    ) -> Option<FreshPromptLetGoReason> {
        match &self.current {
            ProviderEpoch::Running { replay, .. }
                if expected_fence.ensure_matches(replay.fence()).is_ok() =>
            {
                replay.fresh_prompt_end(target)
            }
            _ => Some(FreshPromptLetGoReason::AgentExited),
        }
    }

    /// Rechecks one agent prompt under the caller's serialized PTY mutation
    /// lock without changing Host state. The written prefix commits all input
    /// effects after the writer returns.
    pub fn prepare_agent_prompt(
        &self,
        expected_fence: &SessionFence,
        target: &crate::terminal_replay::AgentPromptTarget,
    ) -> Result<Option<u64>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay.prepare_agent_prompt(target))
    }

    /// Commits an accepted Enter without replacing semantic provider activity.
    /// `write` says what carried it: only an ordinary Enter that submits no
    /// text can answer a dialog the program reports open.
    pub fn record_controller_submit(
        &mut self,
        expected_fence: &SessionFence,
        write: SubmitWrite,
        read: ProgramStatusRead,
    ) -> Result<Option<AgentRuntimeStateProjection>, SessionHostError> {
        self.record_controller_submit_with_origin(expected_fence, write, read, None)
    }

    pub fn record_controller_submit_with_origin(
        &mut self,
        expected_fence: &SessionFence,
        write: SubmitWrite,
        read: ProgramStatusRead,
        person_override: Option<bool>,
    ) -> Result<Option<AgentRuntimeStateProjection>, SessionHostError> {
        self.record_written_submit(expected_fence, write, read, person_override, None)
    }

    /// The exact text, if known, accompanies the accepted write only.
    pub fn record_written_submit(
        &mut self,
        expected_fence: &SessionFence,
        write: SubmitWrite,
        read: ProgramStatusRead,
        person_override: Option<bool>,
        text: Option<&str>,
    ) -> Result<Option<AgentRuntimeStateProjection>, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        replay
            .record_written_submit(write, read, person_override, text)
            .map_err(SessionHostError::from)
    }
}
