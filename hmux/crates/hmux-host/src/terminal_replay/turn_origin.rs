//! Who submitted the prompts of a terminal agent's turn, tracked at the Host's
//! PTY write boundary (#3242).
//!
//! This module owns only prompt authorship (`current`, `queued` and
//! `last_completed_by_person`); it reads turn liveness directly from
//! `TerminalReplay`'s single authoritative state (`agent_runtime_state` and
//! `pending_turn_completion`) rather than maintaining a second turn-lifecycle
//! state machine.

use super::agent_runtime::{InputAcknowledgement, SubmitWrite, SubmittedInput};
use super::{
    AgentProvider, AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeObservation, AgentRuntimeStateProjection, AgentRuntimeStateSource, TerminalReplay,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum PromptOrigin {
    #[default]
    None,
    Person,
    Other,
    Launch(AgentProvider),
}

impl PromptOrigin {
    fn merge(self, by_person: bool) -> Self {
        match (self, by_person) {
            (Self::None | Self::Person, true) => Self::Person,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct TurnOrigin {
    current: PromptOrigin,
    // A submit during reported work may start only after the answer settles.
    queued: PromptOrigin,
    last_completed_by_person: bool,
}

impl TurnOrigin {
    pub(super) fn owns_message(&self, provider: Option<AgentProvider>) -> bool {
        match self.current {
            PromptOrigin::None => false,
            PromptOrigin::Launch(agent) => provider == Some(agent),
            PromptOrigin::Person | PromptOrigin::Other => true,
        }
    }

    pub(super) fn start_queued_prompt(&mut self) {
        self.current = std::mem::take(&mut self.queued);
    }

    pub(super) fn merge_queued_prompt(&mut self) {
        let queued = std::mem::take(&mut self.queued);
        if queued != PromptOrigin::None {
            self.current = self.current.merge(queued == PromptOrigin::Person);
        }
    }

    pub(super) fn record_submit(&mut self, foreground_working: bool, by_person: bool) {
        if !foreground_working {
            self.current = self.current.merge(by_person);
        } else if !by_person {
            // An automated prompt arriving during a turn may steer it or run
            // inside its held queue; never claim the turn was person-only.
            self.current = PromptOrigin::Other;
        }
    }

    pub(super) fn take_for_completion(&mut self) -> bool {
        let by_person = self.current == PromptOrigin::Person;
        self.current = PromptOrigin::None;
        by_person
    }

    /// Re-merges a snapshotted completion origin when a held successor turn
    /// upgrades into a queued turn (`note_prompt_queued`).
    pub(super) fn merge_held_origin(&mut self, held_by_person: bool) {
        self.current = self.current.merge(held_by_person);
    }

    pub(super) fn clear_current(&mut self) {
        self.current = PromptOrigin::None;
        self.queued = PromptOrigin::None;
    }

    pub(super) fn observe(
        &mut self,
        was_foreground_working: bool,
        observation: &AgentRuntimeObservation,
        turn_completed: bool,
        settled_by_person: Option<bool>,
    ) -> bool {
        if turn_completed {
            self.last_completed_by_person =
                settled_by_person.unwrap_or_else(|| self.take_for_completion());
            return self.last_completed_by_person;
        }
        let semantic = matches!(
            observation.source,
            AgentRuntimeStateSource::ProviderEvent | AgentRuntimeStateSource::OrchestrationEvent
        );
        if observation.lifecycle != AgentRuntimeLifecycle::Running || !semantic {
            return self.last_completed_by_person;
        }
        let now_foreground_working =
            observation.activity == AgentRuntimeActivity::Working && !observation.background_work;
        if now_foreground_working {
            if !was_foreground_working && self.current == PromptOrigin::None {
                // Turn started without any person submit (launch prompt,
                // scheduled wakeup, etc.).
                self.current = PromptOrigin::Other;
            }
        } else if observation.attention == AgentRuntimeAttention::Error
            || observation.startup_gate.is_some()
            || (was_foreground_working
                && (observation.background_work
                    || (observation.activity == AgentRuntimeActivity::Waiting
                        && observation.attention == AgentRuntimeAttention::None)))
        {
            // Turn failed, stopped at a gate, ended beside background work, or
            // ended without a completion report (e.g. Ctrl+C / unreported_end).
            // Mid-turn ApprovalRequired / InputRequired waits preserve `current`.
            self.current = PromptOrigin::None;
        }
        self.last_completed_by_person
    }
}

pub(super) fn is_foreground_working(state: Option<&AgentRuntimeStateProjection>) -> bool {
    state.is_some_and(|state| {
        state.lifecycle == AgentRuntimeLifecycle::Running
            && matches!(
                state.source,
                AgentRuntimeStateSource::ProviderEvent
                    | AgentRuntimeStateSource::OrchestrationEvent
            )
            && state.activity == AgentRuntimeActivity::Working
            && !state.background_work
    })
}

impl TerminalReplay {
    /// A prompt carried by the launch has no PTY write to record.
    pub(crate) fn observe_launch_brief(&mut self, provider: AgentProvider) {
        self.turn_origin.current = PromptOrigin::Launch(provider);
    }

    /// Whether a foreground turn is currently running in the Host's single
    /// authoritative state (and has neither been interrupted by Escape nor
    /// entered a successor-settle hold).
    fn foreground_turn_active(&self) -> bool {
        !self.interrupt_requested
            && is_foreground_working(self.agent_runtime_state.as_ref())
            && self
                .pending_turn_completion
                .as_ref()
                .is_none_or(|pending| pending.turn_by_person.is_none())
    }

    /// Records prompt authorship for a submit before the draft is cleared.
    /// Dialog answers and bare Enters on an empty line are ignored, even when
    /// scripted (`person_override == Some(false)`), so an automated startup or
    /// approval answer neither spends a brief nor taints turn authorship.
    /// `person_override` lets an admitted `ExistingConversation` prompt from
    /// the phone Chat tab (`InputActor::Person`) count as the person's own, and
    /// scripted ordinary input (`InputActor::Automated` / `InputActor::Other`)
    /// count as non-person.
    pub(super) fn record_turn_origin_submit(
        &mut self,
        write: SubmitWrite,
        submitted: SubmittedInput,
        person_override: Option<bool>,
    ) {
        let by_person = match write {
            SubmitWrite::OrdinaryEnter | SubmitWrite::OrdinaryText => {
                if submitted == SubmittedInput::DialogAnswer
                    || self.has_open_provider_prompt()
                    || self.start_held()
                {
                    return;
                }
                if write == SubmitWrite::OrdinaryEnter
                    && self.unsubmitted_controller_draft.is_empty()
                {
                    return;
                }
                person_override.unwrap_or(true)
            }
            SubmitWrite::Admitted
            | SubmitWrite::AdmittedEnter
            | SubmitWrite::Queueable
            | SubmitWrite::Brief
            | SubmitWrite::Resubmit => person_override.unwrap_or(false),
        };
        if !self.provider_reports_turns() && write != SubmitWrite::Resubmit {
            if self.program_reports_work()
                && self.turn_origin.owns_message(self.current_agent_provider())
            {
                self.turn_origin.queued = self.turn_origin.queued.merge(by_person);
                return;
            }
            // A fresh submit replaces a failed prompt that could still retry.
            if self
                .running_agent()
                .is_some_and(|state| state.attention == AgentRuntimeAttention::Error)
            {
                self.turn_origin.clear_current();
            }
        }
        self.turn_origin
            .record_submit(self.foreground_turn_active(), by_person);
    }

    pub(super) fn turn_origin_acknowledge(&mut self, acknowledgement: InputAcknowledgement) {
        if acknowledgement == InputAcknowledgement::NoTurnStarted && !self.foreground_turn_active()
        {
            self.turn_origin.clear_current();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_protocol::{
        AgentApprovalChoice, AgentApprovalRequest, AgentRuntimeActivity, AgentRuntimeAttention,
        AgentRuntimeLifecycle, AgentRuntimeStateSource, AgentStateReportCausality,
    };
    use crate::terminal_replay::{
        AgentStateReportObservation, ControllerDraftEdit, ProgramStatusRead, TerminalReplay,
        TerminalReplayLimits,
    };
    use std::time::{Duration, Instant};

    fn test_replay() -> TerminalReplay {
        let fence = crate::local_protocol::SessionFence {
            workspace_id: "ws-1".into(),
            session_id: "sess-1".into(),
            runner_principal: "p".into(),
            runner_instance: "i".into(),
            channel_epoch: 1,
            host_instance_id: "h".into(),
            terminal_epoch: "epoch-1".into(),
        };
        let mut replay =
            TerminalReplay::new(fence, 24, 80, TerminalReplayLimits::default()).unwrap();
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        replay
    }

    fn report(
        activity: AgentRuntimeActivity,
        attention: AgentRuntimeAttention,
        turn_completed: bool,
    ) -> AgentStateReportObservation {
        AgentStateReportObservation {
            progress: None,
            activity,
            attention,
            turn_completed,
            turn_completion_id: None,
            causality: None,
            working_ttl_ms: None,
            expected_observation: None,
            background_work: false,
            scheduled_only: false,
            startup_gate: None,
            approval_request: None,
            question_request: None,
            turn_failure: None,
            resolved_startup_gate: None,
            compaction: None,
        }
    }

    fn complete_turn(replay: &mut TerminalReplay) -> bool {
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                true,
            ))
            .unwrap();
        replay.agent_runtime_state().unwrap().last_turn_by_person
    }

    #[test]
    fn person_typed_prompt_marks_completed_turn_as_by_person() {
        let mut replay = test_replay();
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::inserted("hello"),
                ProgramStatusRead::Settled,
            )
            .unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert!(complete_turn(&mut replay));
        // A following turn with no submit (e.g. scheduled wakeup) resets it.
        assert!(!complete_turn(&mut replay));
    }

    #[test]
    fn launch_prompt_on_first_running_report_and_person_prompt_before_first_report() {
        // Codex Run: first Running + Working arrives with no prior state and no submit.
        let fence = crate::local_protocol::SessionFence {
            workspace_id: "ws-1".into(),
            session_id: "sess-1".into(),
            runner_principal: "p".into(),
            runner_instance: "i".into(),
            channel_epoch: 1,
            host_instance_id: "h".into(),
            terminal_epoch: "epoch-1".into(),
        };
        let mut codex_run =
            TerminalReplay::new(fence.clone(), 24, 80, TerminalReplayLimits::default()).unwrap();
        codex_run
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        // Even if the person submits mid-turn, the launch turn stays non-person.
        codex_run
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        codex_run
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                true,
            ))
            .unwrap();
        assert!(!codex_run.agent_runtime_state().unwrap().last_turn_by_person);

        // Conversely, a person prompt typed before the first Running report is preserved.
        let mut early_person =
            TerminalReplay::new(fence, 24, 80, TerminalReplayLimits::default()).unwrap();
        early_person
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        assert!(complete_turn(&mut early_person));
    }

    #[test]
    fn launch_prompt_and_automated_writes_never_mark_person_turn() {
        let mut replay = test_replay();
        assert!(!complete_turn(&mut replay));
        for write in [
            SubmitWrite::Admitted,
            SubmitWrite::AdmittedEnter,
            SubmitWrite::Queueable,
            SubmitWrite::Brief,
            SubmitWrite::Resubmit,
        ] {
            replay
                .record_controller_submit(write, ProgramStatusRead::Settled)
                .unwrap();
            assert!(!complete_turn(&mut replay), "{write:?}");
        }
        // Scripted ordinary input (`person_override == Some(false)`) also stays non-person.
        replay
            .record_controller_submit_with_origin(
                SubmitWrite::OrdinaryText,
                ProgramStatusRead::Settled,
                Some(false),
            )
            .unwrap();
        assert!(!complete_turn(&mut replay));
    }

    #[test]
    fn automated_dialog_answer_neither_spends_fresh_prompt_nor_taints_person_turn() {
        let fence = crate::local_protocol::SessionFence {
            workspace_id: "ws-1".into(),
            session_id: "sess-1".into(),
            runner_principal: "p".into(),
            runner_instance: "i".into(),
            channel_epoch: 1,
            host_instance_id: "h".into(),
            terminal_epoch: "epoch-1".into(),
        };
        let mut replay =
            TerminalReplay::new(fence, 24, 80, TerminalReplayLimits::default()).unwrap();
        // Before any provider state, an automated Down + Enter answers a startup
        // dialog without spending the fresh prompt attempt.
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::InsertedUncounted,
                ProgramStatusRead::Settled,
            )
            .unwrap();
        replay
            .record_controller_submit_with_origin(
                SubmitWrite::OrdinaryEnter,
                ProgramStatusRead::Settled,
                Some(false),
            )
            .unwrap();
        assert!(!replay.fresh_agent_prompt_consumed);

        // Mid-turn, an automated approval dialog answer does not taint a person turn.
        let mut running = test_replay();
        running
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        running
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        let mut approval = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
            false,
        );
        approval.approval_request = Some(AgentApprovalRequest {
            tool_name: "Bash".into(),
            summary: "echo hi".into(),
            choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
            whole: true,
            dialog: None,
            dialog_name: None,
            always: None,
            reason: None,
        });
        running.apply_agent_state_report(approval).unwrap();
        running
            .record_controller_submit_with_origin(
                SubmitWrite::OrdinaryEnter,
                ProgramStatusRead::Settled,
                Some(false),
            )
            .unwrap();
        assert!(complete_turn(&mut running));
    }

    #[test]
    fn person_override_for_phone_chat_admitted_prompt_marks_turn_by_person() {
        let mut replay = test_replay();
        replay
            .record_controller_submit_with_origin(
                SubmitWrite::Admitted,
                ProgramStatusRead::Settled,
                Some(true),
            )
            .unwrap();
        assert!(complete_turn(&mut replay));
    }

    #[test]
    fn pending_turn_completion_retire_and_settle_preserve_exact_turn_origins() {
        let mut replay = test_replay();
        let start = Instant::now();
        // Person Turn 1 finishes with turn_completion_id -> held in pending_turn_completion.
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report_at(
                report(
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                ),
                start,
            )
            .unwrap();
        let mut done1 = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
        done1.turn_completion_id = Some("turn-1".into());
        done1.causality = Some(AgentStateReportCausality {
            sequence: 2,
            work_id: Some("turn-1".into()),
        });
        replay.apply_agent_state_report_at(done1, start).unwrap();
        // Before Turn 1 settles, a scheduled wakeup starts Turn 2 (retiring pending_turn_completion).
        let mut wake = report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        wake.causality = Some(AgentStateReportCausality {
            sequence: 3,
            work_id: Some("turn-2".into()),
        });
        replay
            .apply_agent_state_report_at(wake, start + Duration::from_millis(50))
            .unwrap();
        let mut done2 = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
        done2.turn_completion_id = Some("turn-2".into());
        done2.causality = Some(AgentStateReportCausality {
            sequence: 4,
            work_id: Some("turn-2".into()),
        });
        replay
            .apply_agent_state_report_at(done2, start + Duration::from_millis(100))
            .unwrap();
        // Settle Turn 2: must NOT inherit Person from Turn 1.
        replay
            .expire_agent_runtime_state(start + Duration::from_secs(5))
            .unwrap();
        assert!(!replay.agent_runtime_state().unwrap().last_turn_by_person);

        // Reverse: Automated Turn 3 finishes into pending_turn_completion; Person submits Turn 4 before settle.
        replay
            .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
            .unwrap();
        let mut work3 = report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        work3.causality = Some(AgentStateReportCausality {
            sequence: 5,
            work_id: Some("turn-3".into()),
        });
        replay
            .apply_agent_state_report_at(work3, start + Duration::from_secs(6))
            .unwrap();
        let mut done3 = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
        done3.turn_completion_id = Some("turn-3".into());
        done3.causality = Some(AgentStateReportCausality {
            sequence: 6,
            work_id: Some("turn-3".into()),
        });
        replay
            .apply_agent_state_report_at(done3, start + Duration::from_secs(6))
            .unwrap();
        // Person submits Turn 4 while Turn 3 is still settling.
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        let mut work4 = report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        work4.causality = Some(AgentStateReportCausality {
            sequence: 7,
            work_id: Some("turn-4".into()),
        });
        replay
            .apply_agent_state_report_at(work4, start + Duration::from_secs(6))
            .unwrap();
        let mut done4 = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
        done4.turn_completion_id = Some("turn-4".into());
        done4.causality = Some(AgentStateReportCausality {
            sequence: 8,
            work_id: Some("turn-4".into()),
        });
        replay
            .apply_agent_state_report_at(done4, start + Duration::from_secs(7))
            .unwrap();
        replay
            .expire_agent_runtime_state(start + Duration::from_secs(12))
            .unwrap();
        assert!(replay.agent_runtime_state().unwrap().last_turn_by_person);
    }

    #[test]
    fn unreported_end_and_background_work_clear_current_turn_origin() {
        let mut replay = test_replay();
        // Person turn ends without turn_completed (e.g. Ctrl+C / unreported_end).
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        // Subsequent scheduled wakeup must not inherit Person.
        assert!(!complete_turn(&mut replay));

        // Automated turn ends beside background work -> subsequent person turn counts!
        replay
            .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        let mut bg = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        );
        bg.background_work = true;
        replay.apply_agent_state_report(bg).unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        assert!(complete_turn(&mut replay));
    }

    #[test]
    fn automated_submit_during_person_turn_taints_turn() {
        let mut replay = test_replay();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        replay
            .record_controller_submit(SubmitWrite::Queueable, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                true,
            ))
            .unwrap();
        assert!(!replay.agent_runtime_state().unwrap().last_turn_by_person);
    }

    #[test]
    fn provider_prompt_answer_preserves_current_turn_origin() {
        let mut replay = test_replay();
        replay
            .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        let mut approval = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
            false,
        );
        approval.approval_request = Some(AgentApprovalRequest {
            tool_name: "Bash".into(),
            summary: "echo hi".into(),
            choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
            whole: true,
            dialog: None,
            dialog_name: None,
            always: None,
            reason: None,
        });
        replay.apply_agent_state_report(approval.clone()).unwrap();
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::inserted("1"),
                ProgramStatusRead::Settled,
            )
            .unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert!(!complete_turn(&mut replay));

        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        replay.apply_agent_state_report(approval).unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert!(complete_turn(&mut replay));
    }

    #[test]
    fn bare_enter_on_empty_line_and_turnless_submit_do_not_claim_next_turn() {
        let mut replay = test_replay();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert!(!complete_turn(&mut replay));

        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::inserted("/status"),
                ProgramStatusRead::Settled,
            )
            .unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        replay.acknowledge_controller_submit(InputAcknowledgement::NoTurnStarted);
        assert!(!complete_turn(&mut replay));
    }

    #[test]
    fn escape_interrupting_automated_turn_lets_next_person_prompt_count() {
        let mut replay = test_replay();
        replay
            .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ))
            .unwrap();
        replay.record_controller_interrupt_request().unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        assert!(complete_turn(&mut replay));
    }

    #[test]
    fn turn_failure_clears_pending_origin() {
        let mut replay = test_replay();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report(report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::Error,
                false,
            ))
            .unwrap();
        assert!(!complete_turn(&mut replay));
    }

    #[test]
    fn exited_agent_preserves_last_completed_turn_origin_until_next_completion() {
        let mut replay = test_replay();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        assert!(complete_turn(&mut replay));
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::exited())
            .unwrap();
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.lifecycle, AgentRuntimeLifecycle::Exited);
        assert!(state.last_turn_by_person);
    }

    #[test]
    fn background_work_progress_report_does_not_wipe_new_person_prompt() {
        use crate::local_protocol::{AgentProgressPhase, AgentProgressReport};
        let mut replay = test_replay();
        // Agent finishes foreground and rests beside background work
        // (`Waiting + background_work: true` projects `Working + background_work: true`).
        let mut resting_bg = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        );
        resting_bg.background_work = true;
        resting_bg.progress = Some(AgentProgressReport {
            source_id: "bg".into(),
            sequence: 1,
            phase: AgentProgressPhase::Thinking,
            turn_id: None,
            message_turns: Vec::new(),
        });
        replay.apply_agent_state_report(resting_bg).unwrap();
        assert!(replay.agent_runtime_state().unwrap().background_work);
        // Person submits a foreground prompt while background work continues.
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        // A background progress update arrives before the foreground turn's Working hook.
        let mut bg_progress = report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        bg_progress.background_work = true;
        bg_progress.progress = Some(AgentProgressReport {
            source_id: "bg".into(),
            sequence: 2,
            phase: AgentProgressPhase::Thinking,
            turn_id: None,
            message_turns: Vec::new(),
        });
        replay.apply_agent_state_report(bg_progress).unwrap();
        assert!(complete_turn(&mut replay));
    }

    #[test]
    fn uncounted_completion_submitted_over_prompt_preserves_new_person_origin() {
        let mut replay = test_replay();
        let start = Instant::now();
        // Automated turn 1 is running with a causal work_id.
        replay
            .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
            .unwrap();
        let mut work1 = report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        work1.causality = Some(AgentStateReportCausality {
            sequence: 1,
            work_id: Some("turn-1".into()),
        });
        replay.apply_agent_state_report_at(work1, start).unwrap();
        // Person interrupts turn 1 and submits turn 2 before turn 1's late Stop arrives.
        replay.record_controller_interrupt_request().unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        // Turn 1's late completion arrives with the same work_id -> submitted_over = Some(Prompt) -> counts_turn == false.
        let mut late_done1 = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
        late_done1.turn_completion_id = Some("turn-1".into());
        late_done1.causality = Some(AgentStateReportCausality {
            sequence: 2,
            work_id: Some("turn-1".into()),
        });
        replay
            .apply_agent_state_report_at(late_done1, start + Duration::from_millis(20))
            .unwrap();
        // Turn 2 runs and finishes -> must still count as by_person!
        let mut work2 = report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        work2.causality = Some(AgentStateReportCausality {
            sequence: 3,
            work_id: Some("turn-2".into()),
        });
        replay
            .apply_agent_state_report_at(work2, start + Duration::from_millis(40))
            .unwrap();
        let mut done2 = report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
        done2.turn_completion_id = Some("turn-2".into());
        done2.causality = Some(AgentStateReportCausality {
            sequence: 4,
            work_id: Some("turn-2".into()),
        });
        replay
            .apply_agent_state_report_at(done2, start + Duration::from_millis(60))
            .unwrap();
        replay
            .expire_agent_runtime_state(start + Duration::from_secs(5))
            .unwrap();
        assert!(replay.agent_runtime_state().unwrap().last_turn_by_person);
    }
}
