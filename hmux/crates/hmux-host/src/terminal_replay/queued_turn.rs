//! The end of a turn that prompts stand queued behind (#1620).
//!
//! Claude Code queues a prompt submitted while a turn runs. One that no step
//! of the turn takes up runs after the turn's end as a turn of its own, which
//! its provider does not announce: no report begins it, and only its end
//! names it. Settled at once, the end before it would show the agent waiting
//! while it works, and count a turn that a waiter for the queued prompt would
//! take for its own.
//!
//! So where the provider reports ordered events and a prompt was submitted
//! into a turn while the program said `working`, the end the provider reports
//! for that turn is held (`TurnEndHold`). It waits for the next turn's end,
//! which runs the queue and replaces it, or for the program to rest (`idle`
//! or `done`) or stop reporting, whichever comes first; then it settles and
//! counts its turn, superseded only by a later report. That is the only
//! place the program's status keeps an agent working (`program_status`).
//!
//! Meanwhile reports of the work that follows leave the held end standing. A
//! failure or a stop at the sign-in is never put off: it replaces the held
//! end uncounted, and the end of the queued turn that gets past it ends that
//! episode. A queued turn that leaves background work running counts the turn
//! at once, since no completion follows while that work runs. An Escape
//! that interrupts the turn the prompts were queued into ends it with no
//! report, and Claude Code runs them at once as one turn, whose end then ends
//! the wait. Where the person interrupts the queued turn after it reported
//! work, the turn before counts and the agent stays as after any Escape: only
//! the interrupted turn's end could say what it left running.
//!
//! A command queued beside messages runs as one more unannounced turn after
//! theirs; the agent reads waiting between the two, as before. A message sent
//! once the end has settled, while the program still runs its Stop hooks,
//! holds nothing: Claude Code reports it the moment it queues it, which shows
//! the agent working again, and each of the two turns counts.
use std::time::Instant;

use super::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeObservation,
    AgentStateReportObservation, ProgramStatusState, TerminalReplay, turn_end_settles_at,
};

/// How the pending end of a turn settles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TurnEndHold {
    /// Through the provider's successor-turn boundary: at its deadline,
    /// unless any state is folded first.
    Successor,
    /// Until the turn that runs the prompts queued behind it ends, or the
    /// program rests. `went_on`: the provider reported work of its own since,
    /// and only the end of that work says what it left running.
    Queue { went_on: bool },
    /// The program rested: at its deadline, whatever state was folded since,
    /// such as the close of a dialog the queued turn asked. Only a later
    /// report supersedes it.
    Rested { went_on: bool },
}

impl TurnEndHold {
    pub(super) fn of(queued: bool) -> Self {
        if queued {
            Self::Queue { went_on: false }
        } else {
            Self::Successor
        }
    }

    /// Whether the end waits for the program.
    pub(super) fn waits_for_program(self) -> bool {
        matches!(self, Self::Queue { .. })
    }

    /// Whether the end was held for a queue: any later state only tells of
    /// the work that followed it.
    pub(super) fn was_held(self) -> bool {
        self != Self::Successor
    }

    /// Whether work of the provider's own followed the held end, and no end
    /// of it came.
    pub(super) fn went_on(self) -> bool {
        matches!(
            self,
            Self::Queue { went_on: true } | Self::Rested { went_on: true }
        )
    }

    /// The provider reported more of the work that follows the held end.
    pub(super) fn work_reported(&mut self, foreground_works: bool) {
        if let Self::Queue { went_on } = self {
            *went_on |= foreground_works;
        }
    }

    /// The held turn ended again under its own identity, which ends what
    /// went on.
    pub(super) fn work_ended(&mut self) {
        if let Self::Queue { went_on } | Self::Rested { went_on } = self {
            *went_on = false;
        }
    }
}

impl TerminalReplay {
    /// A prompt was submitted. While the program works on a turn, it queues
    /// the prompt: into the running turn, whose end then waits for the turn
    /// that runs it, or into the turn whose end the Host has yet to settle,
    /// which then waits as well.
    pub(super) fn note_prompt_queued(&mut self) {
        if !self.provider_reports_ordered_events()
            || self.program_state() != Some(ProgramStatusState::Working)
        {
            return;
        }
        if let Some(pending) = self
            .pending_turn_completion
            .as_mut()
            .filter(|pending| pending.hold == TurnEndHold::Successor)
        {
            pending.hold = TurnEndHold::of(true);
            if let Some(held_by_person) = pending.turn_by_person.take() {
                self.turn_origin.merge_held_origin(held_by_person);
            }
        } else if self
            .agent_runtime_state
            .as_ref()
            .is_some_and(|state| state.activity == AgentRuntimeActivity::Working)
        {
            self.prompts_queued = true;
        }
    }

    /// Whether the end of a turn that `report` tells of leaves prompts in the
    /// program's queue, which the next turn runs. The end takes them along,
    /// so that next turn's own end waits only for prompts queued into it.
    pub(super) fn take_queued_prompts(&mut self, report: &AgentStateReportObservation) -> bool {
        ends_or_stops_turn(report) && std::mem::take(&mut self.prompts_queued)
    }

    /// An Escape interrupted the running turn, which ends it with no report.
    /// Claude Code then runs the prompts queued into it at once, together
    /// with the one interrupted, as a turn whose own end ends the wait.
    pub(super) fn queued_turn_interrupted(&mut self) {
        self.prompts_queued = false;
    }

    /// Whether the held end of a turn stands past `report`: anything but the
    /// end of the work that followed, or what stopped it, tells of that work.
    pub(super) fn held_end_outlives(&self, report: &AgentStateReportObservation) -> bool {
        self.holds_turn_end() && !ends_or_stops_turn(report)
    }

    /// Whether `report` ends the work that followed a held end without being
    /// a completion, since background work runs on. The turns are over all
    /// the same, so it counts the one it replaces.
    pub(super) fn finishes_held_turn(&self, report: &AgentStateReportObservation) -> bool {
        self.holds_turn_end()
            && report.reports_only_background_work()
            && report.ends_foreground_turn()
            && self
                .pending_turn_completion
                .as_ref()
                .is_some_and(|pending| pending.report.turn_completed)
    }

    /// Whether `report` ends a turn that ran after the one that failed, or
    /// that stopped at its sign-in. The begin of a turn ends such an episode;
    /// a turn that runs queued prompts has none.
    pub(super) fn ends_past_a_stopped_turn(&self, report: &AgentStateReportObservation) -> bool {
        let stopped = self.agent_startup_gate().is_some()
            || self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|current| current.attention == AgentRuntimeAttention::Error);
        stopped
            && report.ends_foreground_turn()
            && report
                .causality
                .as_ref()
                .is_some_and(|incoming| self.completes_unannounced_turn(incoming))
    }

    /// The program reported something of itself at `now`. Resting, or no
    /// longer reporting, it holds no prompt any more: the held end settles as
    /// any end does, from now on, so a prompt sent as the program came to
    /// rest begins its turn first. It counts its turn whatever was submitted
    /// over it, since no turn follows for that.
    pub(super) fn program_rest_ends_queue(&mut self, now: Instant) {
        // A failed turn's queue runs on at once, and its report says how
        // that turn ended.
        if matches!(
            self.program_state(),
            Some(
                ProgramStatusState::Working
                    | ProgramStatusState::Blocked
                    | ProgramStatusState::Error
            )
        ) {
            return;
        }
        self.prompts_queued = false;
        if let Some(pending) = self.pending_turn_completion.as_mut() {
            if let TurnEndHold::Queue { went_on } = pending.hold {
                pending.hold = TurnEndHold::Rested { went_on };
                pending.counts_turn = true;
                pending.expires_at = turn_end_settles_at(now);
            }
        }
    }

    /// The agent started or exited: what was queued went with the program.
    pub(super) fn forget_queued_prompts(&mut self) {
        self.prompts_queued = false;
    }

    /// Whether a turn's end is held for the prompts queued behind it.
    fn holds_turn_end(&self) -> bool {
        self.pending_turn_completion
            .as_ref()
            .is_some_and(|pending| pending.hold.waits_for_program())
    }

    /// Whether `observation`, the agent's exit, counts the completed turn
    /// whose end it held: that turn had ended before the agent did.
    pub(super) fn exit_counts_held_turn(&self, observation: &AgentRuntimeObservation) -> bool {
        observation.lifecycle == AgentRuntimeLifecycle::Exited
            && self
                .pending_turn_completion
                .as_ref()
                .is_some_and(|pending| pending.hold.was_held() && pending.report.turn_completed)
    }
}

/// Whether `report` ends the foreground's turn or tells what stopped it: a
/// failure, or a stop at the sign-in.
fn ends_or_stops_turn(report: &AgentStateReportObservation) -> bool {
    report.ends_foreground_turn()
        || report.attention == AgentRuntimeAttention::Error
        || report.startup_gate.is_some()
}
