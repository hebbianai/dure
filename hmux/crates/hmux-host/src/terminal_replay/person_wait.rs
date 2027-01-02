//! Person-waits the Host raises itself, when no provider report asked.
//!
//! Three facts on the terminal side mean only the person can move the agent
//! forward, though its provider reported nothing for them:
//! - the agent started and has said nothing since (see `start_hold`);
//! - a dialog holds the terminal's keys (see `terminal_dialog`);
//! - the person's unsent text, or what their Enter opened, has held the
//!   agent's prompts long enough, or held enough of them, while the agent
//!   waits at its prompt (see `held_prompts`).
//!
//! The Host publishes such a wait as `input_required` with its typed
//! `input_reason`, or, for a start that waits for a sign-in, with the same
//! `startup_gate` a provider reports, so every view (rows, Needs you,
//! notifications, the phone and a lead's child results) reads one fact.
//!
//! The observed projection (`TerminalReplay::agent_runtime_state`) never
//! holds this attention, so the provider report fold keeps its own rules and
//! prompt admission keeps reading what was observed. The published
//! projection is the observed one with the wait raised over it; everything
//! outside the fold reads that one.
use super::agent_runtime::KeysSinceRaised;
use super::held_prompts::PromptsHeldBy;
use super::provider_prompt::Answerable;
use super::start_hold::StartObstacle;
use super::{TerminalReplay, unix_ms_now};
use crate::local_protocol::{
    AgentApprovalAlways, AgentApprovalRequest, AgentInputReason, AgentRuntimeActivity,
    AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeStateProjection,
    AgentRuntimeStateSource, AgentStartupGate,
};
use std::time::Instant;

/// What surfaces are offered over an approval or a question: the dialog its
/// answers go to, what an approval's "Always allow" saves there, and why the
/// program asks.
#[derive(Default, PartialEq)]
struct Offered {
    dialog_name: Option<String>,
    always: Option<AgentApprovalAlways>,
    reason: Option<String>,
    /// The hook that reported the question waits for its answers.
    takes_answers: bool,
}

impl Offered {
    /// What `published` offers.
    fn of(published: &AgentRuntimeStateProjection) -> Self {
        let request = published.approval_request.as_ref();
        Self {
            dialog_name: named_dialog(published).flatten().cloned(),
            always: request.and_then(|request| request.always.clone()),
            reason: request.and_then(|request| request.reason.clone()),
            takes_answers: published
                .question_request
                .as_ref()
                .is_some_and(|request| request.takes_answers),
        }
    }
}

/// The dialog a projection's approval or question names, over which surfaces
/// offer its answers, and whether it carries a request at all.
fn named_dialog(state: &AgentRuntimeStateProjection) -> Option<Option<&String>> {
    match (&state.approval_request, &state.question_request) {
        (Some(request), _) => Some(request.dialog_name.as_ref()),
        (None, Some(request)) => Some(request.dialog_name.as_ref()),
        (None, None) => None,
    }
}

/// The facts on the terminal side that may raise a wait, read at one moment.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct WaitFacts {
    /// A dialog holds the keys and is due (`terminal_dialog`).
    dialog_due: bool,
    /// That dialog is the confirmation of a sign-in (`SignInConfirmation`),
    /// which no other fact shows.
    sign_in_confirmation: bool,
    /// What the provider is silent behind since its start, once due
    /// (`start_hold`).
    start_obstacle: Option<StartObstacle>,
    /// What holds prompts whose wait is due (`held_prompts`).
    held_prompts_due: Option<PromptsHeldBy>,
}

/// A wait the Host raises: how the published projection names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RaisedWait {
    Input(AgentInputReason),
    Gate(AgentStartupGate),
}

impl RaisedWait {
    fn input_reason(self) -> Option<AgentInputReason> {
        match self {
            Self::Input(reason) => Some(reason),
            Self::Gate(_) => None,
        }
    }

    fn startup_gate(self) -> Option<AgentStartupGate> {
        match self {
            Self::Input(_) => None,
            Self::Gate(gate) => Some(gate),
        }
    }

    /// Whether `published` names this wait.
    fn names(self, published: &AgentRuntimeStateProjection) -> bool {
        published.input_reason == self.input_reason()
            && published.startup_gate == self.startup_gate()
    }
}

impl From<StartObstacle> for RaisedWait {
    fn from(obstacle: StartObstacle) -> Self {
        match obstacle {
            StartObstacle::SignIn { .. } => Self::Gate(AgentStartupGate::Login),
            StartObstacle::FirstRunPrompt => Self::Input(AgentInputReason::FirstRunPrompt),
            StartObstacle::Unnamed => Self::Input(AgentInputReason::StartHeld),
        }
    }
}

/// The wait the Host raises over `observed`, if any. A provider attention is
/// always its own, except that a failed turn left the provider at its prompt:
/// a confirmation of a sign-in the person ran there holds the keys over it. A
/// dialog the program itself reports is not raised over that failure, which
/// would hide why the turn failed: every view reads it beside the failure, from
/// the program's status. A dialog holds the keys whatever the turn does, so it
/// comes first. Held prompts wait on the person only once the agent's prompt
/// would take them: it waits there, or its turn ended beside background work
/// (`background_work`). While a turn works, its messages would wait for the
/// turn anyway. What an Enter opened is a dialog that nobody reported: it is
/// closed in the terminal, like one the program reports.
fn raised_wait(observed: &AgentRuntimeStateProjection, facts: WaitFacts) -> Option<RaisedWait> {
    let takes_a_wait = match observed.attention {
        AgentRuntimeAttention::None => true,
        AgentRuntimeAttention::Error => facts.sign_in_confirmation,
        AgentRuntimeAttention::InputRequired | AgentRuntimeAttention::ApprovalRequired => false,
    };
    if observed.lifecycle != AgentRuntimeLifecycle::Running || !takes_a_wait {
        return None;
    }
    if facts.dialog_due {
        Some(RaisedWait::Input(AgentInputReason::TerminalDialog))
    } else if let Some(obstacle) = facts.start_obstacle {
        Some(obstacle.into())
    } else {
        facts
            .held_prompts_due
            .filter(|_| {
                observed.activity == AgentRuntimeActivity::Waiting || observed.background_work
            })
            .map(|by| match by {
                PromptsHeldBy::UnsentText => AgentInputReason::HeldPrompts,
                PromptsHeldBy::OpenedByEnter => AgentInputReason::TerminalDialog,
            })
            .map(RaisedWait::Input)
    }
}

/// `observed` as published. A raised wait is a person-wait at the prompt, so
/// it reads as waiting, without background work, progress or the failure it
/// may stand over, and keeps the attention identity it was raised with until
/// it ends or is raised for something else.
fn present(
    observed: &AgentRuntimeStateProjection,
    previous: Option<&AgentRuntimeStateProjection>,
    raised: Option<RaisedWait>,
) -> AgentRuntimeStateProjection {
    let Some(raised) = raised else {
        return observed.clone();
    };
    let attention_id = previous
        .filter(|previous| raised.names(previous))
        .and_then(|previous| previous.attention_id.clone())
        .unwrap_or_else(|| format!("attention-{}", observed.revision));
    AgentRuntimeStateProjection {
        progress: None,
        activity: AgentRuntimeActivity::Waiting,
        attention: AgentRuntimeAttention::InputRequired,
        attention_id: Some(attention_id),
        background_work: false,
        scheduled_only: false,
        turn_failure: None,
        startup_gate: raised.startup_gate(),
        input_reason: raised.input_reason(),
        ..observed.clone()
    }
}

impl TerminalReplay {
    fn person_wait(
        &self,
        observed: &AgentRuntimeStateProjection,
        now: Instant,
    ) -> Option<RaisedWait> {
        let facts = WaitFacts {
            dialog_due: self.terminal_dialog_due(now),
            sign_in_confirmation: self.sign_in_confirmation_holds_keys(),
            start_obstacle: self.start_obstacle_due(now),
            held_prompts_due: self.held_prompts_due(now),
        };
        let wait = raised_wait(observed, facts)?;
        // A menu can explain a wait the Host already raised. It neither
        // creates a wait on its own nor replaces a provider's own question.
        let may_resume = match wait {
            RaisedWait::Input(AgentInputReason::TerminalDialog) => self.program_reports_blocked(),
            RaisedWait::Input(AgentInputReason::StartHeld) => true,
            _ => false,
        };
        if !may_resume {
            return Some(wait);
        }
        // A partial synchronized redraw cannot end a choice and reset the
        // one-key guard. Admission still requires a complete live screen.
        let resume = RaisedWait::Input(AgentInputReason::ResumeChoice);
        let shown = if self.synchronized_update.is_open() {
            self.agent_runtime_state()
                .is_some_and(|state| resume.names(state))
        } else {
            self.resume_choice().is_some()
        };
        Some(if shown { resume } else { wait })
    }

    /// Publishes the observed projection, with a wait raised over it when
    /// one is due, and returns what was published. Every change to the
    /// observed projection goes through here, so the published one never
    /// lags it. A wait raised over a failed turn keeps counting keys toward
    /// that failure. A more specific name for a wait keeps its keys too.
    pub(super) fn publish_agent_runtime_state(
        &mut self,
        now: Instant,
    ) -> Option<AgentRuntimeStateProjection> {
        let observed = self.agent_runtime_state.as_ref()?;
        let wait = self.person_wait(observed, now);
        if self.withholds_launch_state(observed, now, wait) {
            return None;
        }
        let previous = self.published_agent_runtime_state.as_ref();
        let published = present(observed, previous, wait);
        let counted_for = observed
            .attention_id
            .as_ref()
            .or(published.attention_id.as_ref());
        if self.keys_counted_for.as_ref() != counted_for {
            self.keys_counted_for = counted_for.cloned();
            // A poll between clear and redraw can lose the menu. Invalidate
            // the old id, but never allow a second answer on the same wait.
            use AgentInputReason::{ResumeChoice, StartHeld, TerminalDialog};
            let previous_reason = previous.and_then(|state| state.input_reason);
            if !matches!(
                (previous_reason, published.input_reason),
                (Some(ResumeChoice), Some(StartHeld | TerminalDialog))
                    | (Some(StartHeld | TerminalDialog), Some(ResumeChoice))
            ) {
                self.keys_since_raised = KeysSinceRaised::default();
            }
        }
        self.follow_answerable_dialog(now, true);
        self.follow_question_wait();
        let observed = self.agent_runtime_state.as_ref()?;
        let mut published = published;
        let offered = self.offered(observed, now);
        if let Some(request) = published.approval_request.as_mut() {
            request.dialog_name = offered.dialog_name;
            request.always = offered.always;
            request.reason = offered.reason;
        } else if let Some(request) = published.question_request.as_mut() {
            request.dialog_name = offered.dialog_name;
            request.takes_answers = offered.takes_answers;
        }
        if published.lifecycle != AgentRuntimeLifecycle::Running
            || published.background_work
            || published.attention != AgentRuntimeAttention::None
        {
            self.compaction = None;
        }
        published.compacting_since_unix_ms = self.compacting_since();
        if wait.is_some()
            || !self.quiet_turn(now)
            || self
                .published_agent_runtime_state
                .as_ref()
                .is_some_and(|old| old.turn_completed_count != published.turn_completed_count)
        {
            self.agent_progress.quiet = None;
        }
        published.quiet_since_unix_ms = self.quiet_since(now);
        published.attention_since_unix_ms = self.attention_since(&published);
        published.limit_menu_since_unix_ms = self.published_limit_menu_since(&published);
        self.published_agent_runtime_state = Some(published.clone());
        Some(published)
    }

    /// The state a Windows launch starts with only admits Dure's own message.
    /// Until the provider reports, nobody may take it for an agent at rest:
    /// that one could be stopped or replaced in the middle of its work. An
    /// unreported startup dialog (such as a resume choice) still
    /// publishes its `input_required` wait so the person knows why the agent
    /// is blocked; `ProcessLifecycle` never satisfies semantic quiescence.
    fn withholds_launch_state(
        &self,
        observed: &AgentRuntimeStateProjection,
        now: Instant,
        wait: Option<RaisedWait>,
    ) -> bool {
        self.launch_requires_editor
            && self.published_agent_runtime_state.is_none()
            && wait != Some(RaisedWait::Input(AgentInputReason::ResumeChoice))
            && !self.startup_dialog_open()
            && !self.omp_dialog_due(now)
            && observed.lifecycle == AgentRuntimeLifecycle::Running
            && !(observed.activity == AgentRuntimeActivity::Working
                && self.program_work_rest(now).is_some())
            && !matches!(
                observed.source,
                AgentRuntimeStateSource::ProviderEvent
                    | AgentRuntimeStateSource::OrchestrationEvent
            )
    }

    /// When the attention about to be `published` began: as published with
    /// it before, or now for a new one.
    fn attention_since(&self, published: &AgentRuntimeStateProjection) -> Option<u64> {
        let attention_id = published.attention_id.as_ref()?;
        self.published_agent_runtime_state
            .as_ref()
            .filter(|previous| previous.attention_id.as_ref() == Some(attention_id))
            .and_then(|previous| previous.attention_since_unix_ms)
            .or_else(|| Some(unix_ms_now()))
    }

    /// What publishing at `now` offers over the observed approval or
    /// question: what its dialog takes, and whether its hook takes answers.
    fn offered(&self, observed: &AgentRuntimeStateProjection, now: Instant) -> Offered {
        Offered {
            takes_answers: self.question_takes_answers(),
            ..self.offered_by_dialog(observed, now)
        }
    }

    /// What the dialog of the observed approval or question offers at `now`,
    /// from one read of the screen: its dialog, only while that
    /// takes an answer from outside the terminal (`answerable`), what "Always
    /// allow" saves there (`always_of`), and why the program asks
    /// (`approval_dialog::reason_of`), when it can be published. While the
    /// program is in the middle of an update, they stay as they were
    /// published beside that dialog.
    fn offered_by_dialog(&self, observed: &AgentRuntimeStateProjection, now: Instant) -> Offered {
        let Some(named) = named_dialog(observed).flatten() else {
            return Offered::default();
        };
        if self.synchronized_update.is_open() {
            return self
                .published_agent_runtime_state
                .as_ref()
                .map(Offered::of)
                .filter(|published| published.dialog_name.as_ref() == Some(named))
                .unwrap_or_default();
        }
        let Some(answerable) = self
            .answerable()
            .filter(|answerable| &answerable.dialog().name == named)
        else {
            return Offered::default();
        };
        let reason = match &answerable {
            Answerable::Approval { shown, .. } => shown
                .reason
                .clone()
                .filter(|reason| AgentApprovalRequest::is_reason(reason)),
            Answerable::Question { .. } => None,
        };
        Offered {
            dialog_name: Some(answerable.dialog().name.clone()),
            always: self.always_of(&answerable, now),
            reason,
            takes_answers: false,
        }
    }

    /// What publishing at `now` would offer for the approval or question,
    /// and what was published.
    fn offered_and_published(&self, now: Instant) -> Option<(Offered, Offered)> {
        let observed = self.agent_runtime_state.as_ref()?;
        named_dialog(observed)?;
        let published = self
            .published_agent_runtime_state
            .as_ref()
            .map(Offered::of)
            .unwrap_or_default();
        Some((self.offered(observed, now), published))
    }

    /// Whether the request's dialog, published without a name, now takes an
    /// answer: the program drew it whole after it reported it open. Output
    /// can only bring the name, as a frame drawn in several reads never shows
    /// a whole dialog it does not have; it goes on the poll or with what the
    /// program or the provider reports. The rule "Always allow" saves there,
    /// and why the program asks, follow what the whole dialog shows at `now`
    /// at once: they come, and they go when the dialog shows another one.
    pub(super) fn offered_dialog_appears(&self, now: Instant) -> bool {
        let Some((offered, published)) = self.offered_and_published(now) else {
            return false;
        };
        self.published_agent_runtime_state
            .as_ref()
            .is_some_and(|published| named_dialog(published).is_some())
            && offered.dialog_name.is_some()
            && (published.dialog_name.is_none()
                || (published.dialog_name == offered.dialog_name
                    && (published.always != offered.always || published.reason != offered.reason)))
    }

    /// Whether publishing at `now` would name another dialog, or none, for
    /// the approval or question than was published, or another rule for
    /// "Always allow".
    pub(super) fn offered_dialog_changes(&self, now: Instant) -> bool {
        self.offered_and_published(now)
            .is_some_and(|(offered, published)| offered != published)
    }

    /// Whether publishing at `now` would raise a wait, end it, or raise it
    /// for another reason.
    pub(super) fn raised_wait_changes(&self, now: Instant) -> bool {
        let Some(observed) = self.agent_runtime_state.as_ref() else {
            return false;
        };
        let wait = self.person_wait(observed, now);
        if self.withholds_launch_state(observed, now, wait) {
            return false;
        }
        let published = self.published_agent_runtime_state.as_ref();
        match wait {
            Some(raised) => !published.is_some_and(|published| raised.names(published)),
            None => published.is_some_and(|published| {
                (published.input_reason, published.startup_gate) != (None, observed.startup_gate)
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIALOG: WaitFacts = WaitFacts {
        dialog_due: true,
        sign_in_confirmation: false,
        start_obstacle: None,
        held_prompts_due: None,
    };
    const FIRST_RUN: WaitFacts = WaitFacts {
        dialog_due: false,
        sign_in_confirmation: false,
        start_obstacle: Some(StartObstacle::FirstRunPrompt),
        held_prompts_due: None,
    };
    const HELD: WaitFacts = WaitFacts {
        dialog_due: false,
        sign_in_confirmation: false,
        start_obstacle: None,
        held_prompts_due: Some(PromptsHeldBy::UnsentText),
    };
    const OPENED: WaitFacts = WaitFacts {
        dialog_due: false,
        sign_in_confirmation: false,
        start_obstacle: None,
        held_prompts_due: Some(PromptsHeldBy::OpenedByEnter),
    };

    fn reason_of(
        observed: &AgentRuntimeStateProjection,
        facts: WaitFacts,
    ) -> Option<AgentInputReason> {
        raised_wait(observed, facts).and_then(RaisedWait::input_reason)
    }

    fn observed(
        activity: AgentRuntimeActivity,
        attention: AgentRuntimeAttention,
    ) -> AgentRuntimeStateProjection {
        AgentRuntimeStateProjection {
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: 7,
            observed_through_output_seq: 3,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity,
            attention,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            quiet_since_unix_ms: None,
            attention_id: (attention != AgentRuntimeAttention::None).then(|| "attention-5".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 1,
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            approval_request: None,
            question_request: None,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        }
    }

    #[test]
    fn a_wait_is_raised_only_when_due_and_only_over_no_attention() {
        let idle = observed(AgentRuntimeActivity::Waiting, AgentRuntimeAttention::None);
        assert_eq!(reason_of(&idle, WaitFacts::default()), None);
        assert_eq!(
            reason_of(&idle, DIALOG),
            Some(AgentInputReason::TerminalDialog)
        );
        assert_eq!(reason_of(&idle, HELD), Some(AgentInputReason::HeldPrompts));
        assert_eq!(
            reason_of(
                &idle,
                WaitFacts {
                    dialog_due: true,
                    sign_in_confirmation: false,
                    start_obstacle: None,
                    held_prompts_due: Some(PromptsHeldBy::UnsentText),
                }
            ),
            Some(AgentInputReason::TerminalDialog),
            "a dialog holds the keys, so it is answered first"
        );
        assert_eq!(
            reason_of(&idle, OPENED),
            Some(AgentInputReason::TerminalDialog),
            "what an Enter opened is closed like a dialog, and no text is unsent"
        );
        assert_eq!(
            reason_of(&idle, FIRST_RUN),
            Some(AgentInputReason::FirstRunPrompt)
        );
        assert_eq!(
            reason_of(
                &observed(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::InputRequired
                ),
                FIRST_RUN
            ),
            None,
            "a provider's own attention stands"
        );
        let working = observed(AgentRuntimeActivity::Working, AgentRuntimeAttention::None);
        assert_eq!(
            reason_of(&working, DIALOG),
            Some(AgentInputReason::TerminalDialog),
            "a dialog during a turn waits on the person too"
        );
        for held in [HELD, OPENED] {
            assert_eq!(
                reason_of(&working, held),
                None,
                "held prompts wait for the turn while the agent works"
            );
        }
        let beside_background_work = AgentRuntimeStateProjection {
            background_work: true,
            ..working.clone()
        };
        assert_eq!(
            reason_of(&beside_background_work, HELD),
            Some(AgentInputReason::HeldPrompts),
            "a turn that ended beside background work has a prompt that takes them"
        );
        for attention in [
            AgentRuntimeAttention::InputRequired,
            AgentRuntimeAttention::ApprovalRequired,
            AgentRuntimeAttention::Error,
        ] {
            for facts in [DIALOG, HELD, OPENED] {
                assert_eq!(
                    reason_of(&observed(AgentRuntimeActivity::Waiting, attention), facts),
                    None,
                    "{attention:?} is the provider's own"
                );
            }
        }
        let confirmation = WaitFacts {
            sign_in_confirmation: true,
            ..DIALOG
        };
        for (attention, raised) in [
            (
                AgentRuntimeAttention::Error,
                Some(AgentInputReason::TerminalDialog),
            ),
            (AgentRuntimeAttention::InputRequired, None),
            (AgentRuntimeAttention::ApprovalRequired, None),
        ] {
            assert_eq!(
                reason_of(
                    &observed(AgentRuntimeActivity::Waiting, attention),
                    confirmation
                ),
                raised,
                "{attention:?}: only a failed turn left the prompt a sign-in is run at"
            );
        }
        let exited = AgentRuntimeStateProjection {
            lifecycle: AgentRuntimeLifecycle::Exited,
            ..idle
        };
        assert_eq!(reason_of(&exited, DIALOG), None);
        assert_eq!(reason_of(&exited, HELD), None);
        assert_eq!(reason_of(&exited, OPENED), None);
    }

    #[test]
    fn a_raised_wait_is_a_person_wait_that_keeps_its_identity() {
        let working = AgentRuntimeStateProjection {
            background_work: true,
            scheduled_only: false,
            ..observed(AgentRuntimeActivity::Working, AgentRuntimeAttention::None)
        };
        assert_eq!(present(&working, None, None), working);

        let dialog = present(
            &working,
            None,
            Some(RaisedWait::Input(AgentInputReason::TerminalDialog)),
        );
        assert_eq!(
            (
                dialog.activity,
                dialog.attention,
                dialog.attention_id.as_deref(),
                dialog.background_work,
                dialog.input_reason,
            ),
            (
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::InputRequired,
                Some("attention-7"),
                false,
                Some(AgentInputReason::TerminalDialog),
            )
        );
        assert_eq!(
            (dialog.revision, dialog.turn_completed_count, dialog.source),
            (
                working.revision,
                working.turn_completed_count,
                working.source
            )
        );

        let later = AgentRuntimeStateProjection {
            revision: 9,
            ..working.clone()
        };
        assert_eq!(
            present(
                &later,
                Some(&dialog),
                Some(RaisedWait::Input(AgentInputReason::TerminalDialog))
            )
            .attention_id
            .as_deref(),
            Some("attention-7"),
            "the same dialog keeps its attention"
        );
        assert_eq!(
            present(
                &later,
                Some(&dialog),
                Some(RaisedWait::Input(AgentInputReason::HeldPrompts))
            )
            .attention_id
            .as_deref(),
            Some("attention-9"),
            "a wait for another reason is a new one"
        );
        let approval = AgentRuntimeStateProjection {
            revision: 9,
            ..observed(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::ApprovalRequired,
            )
        };
        let after_approval = AgentRuntimeStateProjection {
            revision: 10,
            ..working
        };
        assert_eq!(
            present(
                &after_approval,
                Some(&approval),
                Some(RaisedWait::Input(AgentInputReason::TerminalDialog))
            )
            .attention_id
            .as_deref(),
            Some("attention-10"),
            "a dialog raised after another attention is a new one"
        );
    }
}
