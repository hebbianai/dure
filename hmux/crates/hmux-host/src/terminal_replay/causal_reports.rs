use std::collections::VecDeque;

use super::agent_runtime::{ProviderStart, SubmittedInput};
use super::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeStateSource,
    AgentStateReportObservation, TerminalReplay, TerminalReplayError,
};

const RECENT_TURNS_CAPACITY: usize = 512;

/// The identities of the last `RECENT_TURNS_CAPACITY` turns something was
/// learned of, oldest first.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct RecentTurns(VecDeque<String>);

impl RecentTurns {
    pub(super) fn contains(&self, turn: &str) -> bool {
        self.0.iter().any(|known| known == turn)
    }

    pub(super) fn remember(&mut self, turn: &str) {
        if self.contains(turn) {
            return;
        }
        if self.0.len() >= RECENT_TURNS_CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back(turn.to_string());
    }

    fn forget(&mut self, turn: &str) {
        self.0.retain(|known| known != turn);
    }
}

/// A controller submit that landed in a provider-reported turn, kept until
/// the turn's own end or newer work is reported.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SubmittedOverTurn {
    /// The turn's identity, which the submit took from the reported
    /// causality.
    work_id: String,
    /// The most any submit over the turn may have been, in the order of
    /// `SubmittedInput`.
    input: SubmittedInput,
}

/// The latest events, in order or overtaken, that said what the provider's
/// own turn does, not only its background work: that it works, or that it
/// stopped (`AgentStateReportObservation::stops_own_turn`, and an
/// interrupted turn's rest, `remember_own_turn_rest`). Hooks that overlap
/// arrive in either order, and a background agent's tool call may overtake
/// the begin of a turn, its end, or a turn its Stop hook kept going.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct OwnTurnReports {
    worked_at: Option<u64>,
    stopped_at: Option<u64>,
}

impl OwnTurnReports {
    fn remember(&mut self, report: &AgentStateReportObservation) {
        let Some(incoming) = report.causality.as_ref() else {
            return;
        };
        if report.reports_own_turn_work() {
            self.worked_at = self.worked_at.max(Some(incoming.sequence));
        } else if report.stops_own_turn() {
            self.stopped(incoming.sequence);
        }
    }

    fn stopped(&mut self, sequence: u64) {
        self.stopped_at = self.stopped_at.max(Some(sequence));
    }
}

impl TerminalReplay {
    pub(super) fn causal_report_matches(
        &self,
        report: &AgentStateReportObservation,
    ) -> Result<bool, TerminalReplayError> {
        let Some(incoming) = &report.causality else {
            // Once ordered evidence owns this epoch, unsequenced input can
            // conservatively protect work, but cannot establish quiescence.
            return Ok(self.report_causality.is_none()
                || report.projected_activity() == AgentRuntimeActivity::Working
                || report.attention != AgentRuntimeAttention::None);
        };
        if incoming.sequence == 0
            || incoming.work_id.as_ref().is_some_and(|id| {
                id.is_empty()
                    || id.len() > 256
                    || !id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._:+-".contains(&byte))
            })
            || (report.turn_completed
                && (incoming.work_id.is_none() || incoming.work_id != report.turn_completion_id))
        {
            return Err(TerminalReplayError::InvalidAgentRuntimeState);
        }
        if self
            .report_causality
            .as_ref()
            .is_some_and(|current| incoming.sequence <= current.sequence)
        {
            return Ok(false);
        }
        if report.compaction.is_some() {
            // A new boundary can update presentation, never settle a turn.
            return Ok(true);
        }
        if report.turn_completed {
            return Ok(self.submitted_over_completed_turn(report).is_some()
                || self.reports_current_turn(incoming)
                || self.completes_unannounced_turn(incoming));
        }
        // A newer report that the provider signed in ends the gate it is
        // stopped at, which is the provider's own word that it is idle
        // again, and opens its confirmation either way.
        if report.projected_activity() == AgentRuntimeActivity::Working
            || report.attention != AgentRuntimeAttention::None
            || report.resolved_startup_gate.is_some()
        {
            return Ok(true);
        }
        // The first start settles a startup answer even if process
        // inspection or a new draft arrived since Enter. It has no work
        // identity to acknowledge a prompt or contradict established work.
        let startup_keys = self.provider_start == ProviderStart::Unreported
            && !self.provider_reports_turns()
            && self.input_before_provider_start
            && matches!(
                self.pending_controller_input.unacknowledged_submit(),
                None | Some(SubmittedInput::DialogAnswer)
            );
        Ok(
            (self.report_causality.is_none() || self.provider_start == ProviderStart::Unreported)
                && (!self.has_pending_controller_input() || startup_keys)
                && !self.agent_runtime_state.as_ref().is_some_and(|current| {
                    current.activity == AgentRuntimeActivity::Working
                        && matches!(
                            current.source,
                            AgentRuntimeStateSource::ProviderEvent
                                | AgentRuntimeStateSource::OrchestrationEvent
                        )
                }),
        )
    }

    /// Whether an idle report whose activity cannot supersede ordered turn
    /// state (`causal_report_matches`) still carries an in-order conversation
    /// identity announcement (such as Claude's `SessionStart` for an in-place
    /// `/resume` or `/branch`).
    pub(super) fn causal_identity_matches(&self, report: &AgentStateReportObservation) -> bool {
        let Some(incoming) = &report.causality else {
            return false;
        };
        !report.turn_completed
            && report.projected_activity() != AgentRuntimeActivity::Working
            && report.attention == AgentRuntimeAttention::None
            && report.resolved_startup_gate.is_none()
            && self
                .report_causality
                .as_ref()
                .is_none_or(|current| incoming.sequence > current.sequence)
            && self
                .conversation_identity_sequence
                .is_none_or(|sequence| incoming.sequence > sequence)
    }

    /// A submit starts a new work boundary even if its provider begin report
    /// is lost. It takes the reported turn's identity, so an older
    /// completion cannot acknowledge it, while the turn's own end can still
    /// say it stopped. A later submit over the same turn only raises what
    /// was submitted over it.
    pub(super) fn remember_submit_over_turn(&mut self, submitted: SubmittedInput) {
        self.prompt_unread |= submitted.may_be_a_prompt();
        if let Some(work_id) = self
            .report_causality
            .as_mut()
            .and_then(|causality| causality.work_id.take())
        {
            self.submitted_over_turn = Some(SubmittedOverTurn {
                work_id,
                input: submitted,
            });
        } else if let Some(over) = self.submitted_over_turn.as_mut() {
            over.input = over.input.max(submitted);
        }
    }

    /// What a controller submit put into the turn `report` completes, if
    /// one landed in it. That completion cannot acknowledge the submit. The
    /// provider has still said the turn is over, and a submit that started
    /// no turn (Enter answered a dialog, or the line editor kept the text)
    /// is followed by no report that could say so. A prompt waits for a
    /// turn of its own, so the completion counts no turn a waiter could
    /// mistake for that prompt's; an answer to a dialog, such as the
    /// person's approval, belongs to the turn it answered, which counts.
    pub(super) fn submitted_over_completed_turn(
        &self,
        report: &AgentStateReportObservation,
    ) -> Option<SubmittedInput> {
        let work_id = report.causality.as_ref()?.work_id.as_ref()?;
        self.submitted_over(work_id)
            .filter(|_| report.turn_completed)
    }

    fn submitted_over(&self, work_id: &str) -> Option<SubmittedInput> {
        self.submitted_over_turn
            .as_ref()
            .filter(|over| over.work_id == work_id)
            .map(|over| over.input)
    }

    /// Whether a stop that leaves only scheduled work proves it as firmly as a
    /// completion proves idleness, so a fenced stop may rely on it: in order,
    /// it ends the exact turn the Host follows, and a turn began since any
    /// prompt was submitted (`prompt_unread`). An answer to a dialog belongs to
    /// the turn it answered, as for a completion.
    pub(super) fn proves_only_scheduled_work(&self, report: &AgentStateReportObservation) -> bool {
        let Some(incoming) = report.causality.as_ref() else {
            return false;
        };
        let Some(work_id) = incoming.work_id.as_ref() else {
            return false;
        };
        report.scheduled_only
            && !self.prompt_unread
            && (self.reports_current_turn(incoming)
                || self.submitted_over(work_id) == Some(SubmittedInput::DialogAnswer))
    }

    /// Whether `report` ends the turn with nothing of it running on: it
    /// completed, or only prompts scheduled to run later are left.
    pub(super) fn ends_turn(&self, report: &AgentStateReportObservation) -> bool {
        report.turn_completed || self.proves_only_scheduled_work(report)
    }

    /// Whether `report` begins a turn that no report began before.
    pub(super) fn begins_turn(&self, report: &AgentStateReportObservation) -> bool {
        report.activity == AgentRuntimeActivity::Working
            && !report.background_work
            && report
                .causality
                .as_ref()
                .and_then(|incoming| incoming.work_id.as_ref())
                .is_some_and(|turn| !self.begun_turns.contains(turn))
    }

    /// Whether a report after event `sequence` said the provider's own turn
    /// works, not only its background work: a turn its Stop hook kept going,
    /// or one that began since. Otherwise an Enter at `sequence` began no
    /// turn yet (`turnless_submit`).
    pub(super) fn turn_work_reported_since(&self, sequence: u64) -> bool {
        self.own_turn_reports
            .worked_at
            .is_some_and(|reported_at| reported_at > sequence)
    }

    /// Whether a report after event `sequence` said what the provider's own
    /// turn does: that it works, or that it stopped. Otherwise what the
    /// report at `sequence` said of that turn still stands, as it would had
    /// it arrived in order.
    pub(super) fn own_turn_reported_since(&self, sequence: u64) -> bool {
        let OwnTurnReports {
            worked_at,
            stopped_at,
        } = self.own_turn_reports;
        worked_at
            .max(stopped_at)
            .is_some_and(|reported_at| reported_at > sequence)
    }

    /// Remembers what `report` said of the provider's own turn, if anything,
    /// in order or overtaken (`OwnTurnReports`).
    pub(super) fn remember_own_turn_report(&mut self, report: &AgentStateReportObservation) {
        self.own_turn_reports.remember(report);
    }

    /// Remembers that the provider's own turn stopped after every event read
    /// so far, though no report says so: the person interrupted it at a
    /// prompt it asked, and Claude Code reports no end for that. A report of
    /// that turn arriving later says nothing of what followed.
    pub(super) fn remember_own_turn_rest(&mut self) {
        if let Some(current) = self.report_causality.as_ref() {
            self.own_turn_reports.stopped(current.sequence);
        }
    }

    /// Whether `incoming` names the turn the reporter last began.
    fn reports_current_turn(
        &self,
        incoming: &crate::local_protocol::AgentStateReportCausality,
    ) -> bool {
        self.report_causality
            .as_ref()
            .is_some_and(|current| current.work_id.is_some() && current.work_id == incoming.work_id)
    }

    /// Whether the completion `incoming` ends a turn no report began. Claude
    /// Code reports a message it queues under the turn that runs then, and
    /// runs those no step of that turn took up as a turn of their own without
    /// a begin, so only the end names it. A provider runs one turn at a time
    /// and orders its reports, so that turn was the last one, also where the
    /// turn before it never ended by report (Escape). A turn the Host did see
    /// begin, and another supersede, is over: its late end is obsolete.
    pub(super) fn completes_unannounced_turn(
        &self,
        incoming: &crate::local_protocol::AgentStateReportCausality,
    ) -> bool {
        incoming
            .work_id
            .as_ref()
            .is_some_and(|turn| !self.begun_turns.contains(turn))
    }

    /// Whether the completion `report` proves the provider read the input
    /// submitted before it. The end of the turn the reporter last began does.
    /// The end of a turn the input landed in does not
    /// (`submitted_over_completed_turn`), nor does that of a turn no report
    /// began (`completes_unannounced_turn`): nothing says which input it ran.
    pub(super) fn completion_acknowledges_input(
        &self,
        report: &AgentStateReportObservation,
    ) -> bool {
        report.expected_observation.is_none()
            && report
                .causality
                .as_ref()
                .is_none_or(|incoming| self.reports_current_turn(incoming))
    }

    /// Whether the provider is reported through events its source orders,
    /// each delivered on its own: Claude Code's hooks. No event covers the
    /// answer to a prompt or an interrupt, one can arrive after what it
    /// reports is over, and the program shows the conversation they report,
    /// so the Host reads from the program whether a prompt still waits (see
    /// `provider_prompt`). It does not for a reporter without source order,
    /// whose program may show another conversation: Codex's driver reports
    /// the main one, answers and interrupts included, while its `/side` chat
    /// is on screen.
    pub(super) fn provider_reports_ordered_events(&self) -> bool {
        self.report_causality.is_some()
    }

    pub(super) fn remember_report_causality(&mut self, report: &AgentStateReportObservation) {
        // A turn that no report began before runs the prompts sent so far. A
        // step of a turn already begun may be Claude Code queueing a prompt
        // under it, which does not say that the turn runs it.
        if self.begins_turn(report) {
            self.prompt_unread = false;
        }
        match &report.causality {
            Some(incoming) => {
                self.remember_own_turn_report(report);
                let work_id = if report.projected_activity() == AgentRuntimeActivity::Working {
                    self.submitted_over_turn = None;
                    if let Some(turn) = &incoming.work_id {
                        self.begun_turns.remember(turn);
                        // A turn its Stop hook kept going ends once more.
                        if !report.background_work {
                            self.accepted_turn_completions.forget(turn);
                        }
                    }
                    incoming.work_id.clone()
                } else {
                    self.report_causality
                        .as_ref()
                        .and_then(|current| current.work_id.clone())
                };
                self.report_causality = Some(crate::local_protocol::AgentStateReportCausality {
                    sequence: incoming.sequence,
                    work_id,
                });
            }
            None => {
                // An unsequenced update may represent new work. Preserve the
                // watermark, but require a new identified begin before idle.
                self.submitted_over_turn = None;
                if let Some(current) = self.report_causality.as_mut() {
                    current.work_id = None;
                }
            }
        }
    }
}
