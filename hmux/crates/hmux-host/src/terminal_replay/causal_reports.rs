use super::agent_runtime::SubmittedInput;
use super::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeStateSource,
    AgentStateReportObservation, TerminalReplay, TerminalReplayError,
};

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
        if report.turn_completed {
            return Ok(self.submitted_over_completed_turn(report).is_some()
                || self.reports_current_turn(incoming)
                || self.completes_turn_of_queued_prompts(incoming));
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
        // Bootstrap has no work identity to acknowledge input or contradict
        // semantic work that an older reporter already established.
        Ok(self.report_causality.is_none()
            && !self.has_pending_controller_input()
            && !self.agent_runtime_state.as_ref().is_some_and(|current| {
                current.activity == AgentRuntimeActivity::Working
                    && matches!(
                        current.source,
                        AgentRuntimeStateSource::ProviderEvent
                            | AgentRuntimeStateSource::OrchestrationEvent
                    )
            }))
    }

    /// A submit starts a new work boundary even if its provider begin report
    /// is lost. It takes the reported turn's identity, so an older
    /// completion cannot acknowledge it, while the turn's own end can still
    /// say it stopped. A later submit over the same turn only raises what
    /// was submitted over it.
    pub(super) fn remember_submit_over_turn(&mut self, submitted: SubmittedInput) {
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
        let over = self.submitted_over_turn.as_ref()?;
        (report.turn_completed
            && report
                .causality
                .as_ref()
                .is_some_and(|incoming| incoming.work_id.as_ref() == Some(&over.work_id)))
        .then_some(over.input)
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

    /// Whether the completion `incoming`, which the Host saw no begin for,
    /// ends the turn that runs queued prompts. A provider reports each prompt
    /// it queues under the turn that runs then (Claude Code runs
    /// UserPromptSubmit at once), and when no step of that turn took them up,
    /// it runs them next without a begin: only the end names that turn. So the
    /// turn they were queued into has ended, and this names another. Any
    /// other unseen completion stays obsolete.
    fn completes_turn_of_queued_prompts(
        &self,
        incoming: &crate::local_protocol::AgentStateReportCausality,
    ) -> bool {
        self.prompts_queued_into
            .as_ref()
            .is_some_and(|turn| incoming.work_id.as_ref() != Some(turn) && self.turn_ended(turn))
    }

    /// Whether the last reported turn, `turn`, has ended by the provider's
    /// own reports. Its counted end stands even where a prompt queued while
    /// its Stop hooks ran was reported under it since. A wait on the person
    /// is no end.
    fn turn_ended(&self, turn: &str) -> bool {
        self.accepted_turn_completion_ids.contains(turn)
            || self.pending_turn_completion.is_some()
            || self.agent_runtime_state.as_ref().is_some_and(|current| {
                current.attention == AgentRuntimeAttention::None
                    && (current.activity == AgentRuntimeActivity::Waiting
                        || current.background_work)
            })
    }

    /// Whether the completion `report` proves the provider read the input
    /// submitted before it. The end of the turn the reporter last began does.
    /// The end of a turn the input landed in does not
    /// (`submitted_over_completed_turn`), nor does that of a turn the Host saw
    /// no begin for: the prompts it ran were acknowledged as they were queued.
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

    /// The turn prompts stand queued into once `report` of `incoming` is
    /// applied. Working on the turn a prompt was submitted over queues it
    /// there. While earlier ones wait, the report of another turn may be the
    /// first to name the one that runs them, with the new prompt queued into
    /// it. Without a new prompt, another turn's begin or end took them up.
    /// Background work says nothing of the foreground's turns.
    fn prompts_queued_into_after(
        &self,
        report: &AgentStateReportObservation,
        incoming: &crate::local_protocol::AgentStateReportCausality,
    ) -> Option<String> {
        let queued_into = self.prompts_queued_into.as_ref();
        if report.reports_only_background_work() {
            return queued_into.cloned();
        }
        let works = report.activity == AgentRuntimeActivity::Working;
        let queues_prompt = works
            && self.submitted_over_turn.as_ref().is_some_and(|over| {
                over.input == SubmittedInput::Prompt
                    && (queued_into.is_some() || incoming.work_id.as_ref() == Some(&over.work_id))
            });
        if queues_prompt {
            return incoming.work_id.clone();
        }
        queued_into
            .filter(|turn| {
                incoming.work_id.as_ref() == Some(*turn) || !(works || report.turn_completed)
            })
            .cloned()
    }

    pub(super) fn remember_report_causality(&mut self, report: &AgentStateReportObservation) {
        self.prompts_queued_into = report
            .causality
            .as_ref()
            .and_then(|incoming| self.prompts_queued_into_after(report, incoming));
        match &report.causality {
            Some(incoming) => {
                let work_id = if report.projected_activity() == AgentRuntimeActivity::Working {
                    self.submitted_over_turn = None;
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
