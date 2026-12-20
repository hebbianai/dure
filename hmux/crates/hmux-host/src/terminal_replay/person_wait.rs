//! Person-waits the Host raises itself, when no provider report asked.
//!
//! Two facts on the terminal side mean only the person can move the agent
//! forward, though its provider reported nothing for them:
//! - a dialog holds the terminal's keys (see `terminal_dialog`);
//! - the person's unsent text, or what their Enter opened, has held the
//!   agent's prompts long enough, or held enough of them, while the agent
//!   waits at its prompt (see `held_prompts`).
//!
//! The Host publishes such a wait as `input_required` with its typed
//! `input_reason`, so every view (rows, Needs you, notifications, the phone
//! and a lead's child results) reads one fact.
//!
//! The observed projection (`TerminalReplay::agent_runtime_state`) never
//! holds this attention, so the provider report fold keeps its own rules and
//! prompt admission keeps reading what was observed. The published
//! projection is the observed one with the wait raised over it; everything
//! outside the fold reads that one.
use super::TerminalReplay;
use super::agent_runtime::KeysSinceRaised;
use super::held_prompts::PromptsHeldBy;
use super::provider_prompt::Answerable;
use crate::local_protocol::{
    AgentApprovalAlways, AgentInputReason, AgentRuntimeActivity, AgentRuntimeAttention,
    AgentRuntimeLifecycle, AgentRuntimeStateProjection,
};
use std::time::Instant;

/// What surfaces are offered over an approval or a question: the dialog its
/// answers go to, what an approval's "Always allow" saves there, and why the
/// program asks.
type Offered = (Option<String>, Option<AgentApprovalAlways>, Option<String>);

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
    /// A first-run question the provider is silent behind is due
    /// (`first_run_prompt`).
    first_run_prompt_due: bool,
    /// What holds prompts whose wait is due (`held_prompts`).
    held_prompts_due: Option<PromptsHeldBy>,
}

/// The wait the Host raises over `observed`, if any. A provider attention is
/// always its own. A dialog holds the keys whatever the turn does, so it
/// comes first. Held prompts wait on the person only once the agent's prompt
/// would take them: it waits there, or its turn ended beside background work
/// (`background_work`). While a turn works, its messages would wait for the
/// turn anyway. What an Enter opened is a dialog that nobody reported: it is
/// closed in the terminal, like one the program reports.
fn raised_reason(
    observed: &AgentRuntimeStateProjection,
    facts: WaitFacts,
) -> Option<AgentInputReason> {
    if observed.lifecycle != AgentRuntimeLifecycle::Running
        || observed.attention != AgentRuntimeAttention::None
    {
        return None;
    }
    if facts.dialog_due {
        Some(AgentInputReason::TerminalDialog)
    } else if facts.first_run_prompt_due {
        Some(AgentInputReason::FirstRunPrompt)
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
    }
}

/// `observed` as published. A raised wait is a person-wait at the prompt, so
/// it reads as waiting, without background work or progress, and keeps the
/// attention identity it was raised with until it ends or its reason
/// changes.
fn present(
    observed: &AgentRuntimeStateProjection,
    previous: Option<&AgentRuntimeStateProjection>,
    reason: Option<AgentInputReason>,
) -> AgentRuntimeStateProjection {
    let Some(reason) = reason else {
        return observed.clone();
    };
    let attention_id = previous
        .filter(|previous| previous.input_reason == Some(reason))
        .and_then(|previous| previous.attention_id.clone())
        .unwrap_or_else(|| format!("attention-{}", observed.revision));
    AgentRuntimeStateProjection {
        progress: None,
        activity: AgentRuntimeActivity::Waiting,
        attention: AgentRuntimeAttention::InputRequired,
        attention_id: Some(attention_id),
        background_work: false,
        scheduled_only: false,
        input_reason: Some(reason),
        ..observed.clone()
    }
}

impl TerminalReplay {
    fn wait_facts(&self, now: Instant) -> WaitFacts {
        WaitFacts {
            dialog_due: self.terminal_dialog_due(now),
            first_run_prompt_due: self.first_run_prompt_due(now),
            held_prompts_due: self.held_prompts_due(now),
        }
    }

    /// Publishes the observed projection, with a wait raised over it when
    /// one is due, and returns what was published. Every change to the
    /// observed projection goes through here, so the published one never
    /// lags it. A new attention identity means nobody has typed since it was
    /// raised.
    pub(super) fn publish_agent_runtime_state(
        &mut self,
        now: Instant,
    ) -> Option<AgentRuntimeStateProjection> {
        let observed = self.agent_runtime_state.as_ref()?;
        let previous = self.published_agent_runtime_state.as_ref();
        let published = present(
            observed,
            previous,
            raised_reason(observed, self.wait_facts(now)),
        );
        if previous.and_then(|previous| previous.attention_id.as_ref())
            != published.attention_id.as_ref()
        {
            self.keys_since_raised = KeysSinceRaised::default();
        }
        self.follow_answerable_dialog(now, true);
        let observed = self.agent_runtime_state.as_ref()?;
        let mut published = published;
        let offered = self.offered_dialog_name(observed);
        if let Some(request) = published.approval_request.as_mut() {
            request.dialog_name = offered;
            request.always = self.offered_always(observed, now);
            request.reason = self.offered_reason(observed);
        } else if let Some(request) = published.question_request.as_mut() {
            request.dialog_name = offered;
        }
        self.published_agent_runtime_state = Some(published.clone());
        Some(published)
    }

    /// The dialog a published approval or question names, over which
    /// surfaces offer its answers: its request's, only while that takes an
    /// answer from outside the terminal (`answerable`). While the program is
    /// in the middle of an update, the name stays as it was published.
    fn offered_dialog_name(&self, observed: &AgentRuntimeStateProjection) -> Option<String> {
        let named = named_dialog(observed)??;
        if self.synchronized_update.is_open() {
            return named_dialog(self.published_agent_runtime_state.as_ref()?)?
                .filter(|published| *published == named)
                .cloned();
        }
        self.answerable()
            .filter(|answerable| &answerable.dialog().name == named)
            .map(|answerable| answerable.dialog().name.clone())
    }

    /// What "Always allow" saves beside the offered dialog at `now`
    /// (`answerable_always`). While the program is in the middle of an
    /// update, it stays as it was published beside that dialog.
    fn offered_always(
        &self,
        observed: &AgentRuntimeStateProjection,
        now: Instant,
    ) -> Option<AgentApprovalAlways> {
        let named = self.offered_dialog_name(observed)?;
        if self.synchronized_update.is_open() {
            return self
                .published_agent_runtime_state
                .as_ref()?
                .approval_request
                .as_ref()
                .filter(|published| published.dialog_name.as_ref() == Some(&named))?
                .always
                .clone();
        }
        self.answerable_always(now)
    }

    /// Why the program asks for the approval whose dialog is offered, as the
    /// dialog says (`approval_dialog::reason_of`). While the program is in
    /// the middle of an update, it stays as it was published beside that
    /// dialog.
    fn offered_reason(&self, observed: &AgentRuntimeStateProjection) -> Option<String> {
        let named = self.offered_dialog_name(observed)?;
        if self.synchronized_update.is_open() {
            return self
                .published_agent_runtime_state
                .as_ref()?
                .approval_request
                .as_ref()
                .filter(|published| published.dialog_name.as_ref() == Some(&named))?
                .reason
                .clone();
        }
        match self.answerable()? {
            Answerable::Approval { shown, .. } => shown.reason,
            Answerable::Question { .. } => None,
        }
    }

    /// The dialog, what "Always allow" saves there and why the program asks,
    /// that publishing at `now` would offer for the approval or question,
    /// and what was published.
    fn offered_and_published(&self, now: Instant) -> Option<(Offered, Offered)> {
        let observed = self.agent_runtime_state.as_ref()?;
        named_dialog(observed)?;
        let published = self.published_agent_runtime_state.as_ref();
        let request = published.and_then(|published| published.approval_request.as_ref());
        let published = (
            published.and_then(named_dialog).flatten().cloned(),
            request.and_then(|request| request.always.clone()),
            request.and_then(|request| request.reason.clone()),
        );
        let offered = (
            self.offered_dialog_name(observed),
            self.offered_always(observed, now),
            self.offered_reason(observed),
        );
        Some((offered, published))
    }

    /// Whether the request's dialog, published without a name, now takes an
    /// answer: the program drew it whole after it reported it open. Output
    /// can only bring the name, as a frame drawn in several reads never shows
    /// a whole dialog it does not have; it goes on the poll or with what the
    /// program or the provider reports. The rule "Always allow" saves there,
    /// and why the program asks, follow what the whole dialog shows at `now`
    /// at once: they come, and they go when the dialog shows another one.
    pub(super) fn offered_dialog_appears(&self, now: Instant) -> bool {
        let Some(((name, always, reason), (published_name, published_always, published_reason))) =
            self.offered_and_published(now)
        else {
            return false;
        };
        self.published_agent_runtime_state
            .as_ref()
            .is_some_and(|published| named_dialog(published).is_some())
            && name.is_some()
            && (published_name.is_none()
                || (published_name == name
                    && (published_always != always || published_reason != reason)))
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
        raised_reason(observed, self.wait_facts(now))
            != self
                .published_agent_runtime_state
                .as_ref()
                .and_then(|published| published.input_reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_protocol::AgentRuntimeStateSource;

    const DIALOG: WaitFacts = WaitFacts {
        dialog_due: true,
        first_run_prompt_due: false,
        held_prompts_due: None,
    };
    const FIRST_RUN: WaitFacts = WaitFacts {
        dialog_due: false,
        first_run_prompt_due: true,
        held_prompts_due: None,
    };
    const HELD: WaitFacts = WaitFacts {
        dialog_due: false,
        first_run_prompt_due: false,
        held_prompts_due: Some(PromptsHeldBy::UnsentText),
    };
    const OPENED: WaitFacts = WaitFacts {
        dialog_due: false,
        first_run_prompt_due: false,
        held_prompts_due: Some(PromptsHeldBy::OpenedByEnter),
    };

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
            attention_id: (attention != AgentRuntimeAttention::None).then(|| "attention-5".into()),
            source: AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: 1,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            approval_request: None,
            question_request: None,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
        }
    }

    #[test]
    fn a_wait_is_raised_only_when_due_and_only_over_no_attention() {
        let idle = observed(AgentRuntimeActivity::Waiting, AgentRuntimeAttention::None);
        assert_eq!(raised_reason(&idle, WaitFacts::default()), None);
        assert_eq!(
            raised_reason(&idle, DIALOG),
            Some(AgentInputReason::TerminalDialog)
        );
        assert_eq!(
            raised_reason(&idle, HELD),
            Some(AgentInputReason::HeldPrompts)
        );
        assert_eq!(
            raised_reason(
                &idle,
                WaitFacts {
                    dialog_due: true,
                    first_run_prompt_due: false,
                    held_prompts_due: Some(PromptsHeldBy::UnsentText),
                }
            ),
            Some(AgentInputReason::TerminalDialog),
            "a dialog holds the keys, so it is answered first"
        );
        assert_eq!(
            raised_reason(&idle, OPENED),
            Some(AgentInputReason::TerminalDialog),
            "what an Enter opened is closed like a dialog, and no text is unsent"
        );
        assert_eq!(
            raised_reason(&idle, FIRST_RUN),
            Some(AgentInputReason::FirstRunPrompt)
        );
        assert_eq!(
            raised_reason(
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
            raised_reason(&working, DIALOG),
            Some(AgentInputReason::TerminalDialog),
            "a dialog during a turn waits on the person too"
        );
        for held in [HELD, OPENED] {
            assert_eq!(
                raised_reason(&working, held),
                None,
                "held prompts wait for the turn while the agent works"
            );
        }
        let beside_background_work = AgentRuntimeStateProjection {
            background_work: true,
            ..working.clone()
        };
        assert_eq!(
            raised_reason(&beside_background_work, HELD),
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
                    raised_reason(&observed(AgentRuntimeActivity::Waiting, attention), facts),
                    None,
                    "{attention:?} is the provider's own"
                );
            }
        }
        let exited = AgentRuntimeStateProjection {
            lifecycle: AgentRuntimeLifecycle::Exited,
            ..idle
        };
        assert_eq!(raised_reason(&exited, DIALOG), None);
        assert_eq!(raised_reason(&exited, HELD), None);
        assert_eq!(raised_reason(&exited, OPENED), None);
    }

    #[test]
    fn a_raised_wait_is_a_person_wait_that_keeps_its_identity() {
        let working = AgentRuntimeStateProjection {
            background_work: true,
            scheduled_only: false,
            ..observed(AgentRuntimeActivity::Working, AgentRuntimeAttention::None)
        };
        assert_eq!(present(&working, None, None), working);

        let dialog = present(&working, None, Some(AgentInputReason::TerminalDialog));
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
                Some(AgentInputReason::TerminalDialog)
            )
            .attention_id
            .as_deref(),
            Some("attention-7"),
            "the same dialog keeps its attention"
        );
        assert_eq!(
            present(&later, Some(&dialog), Some(AgentInputReason::HeldPrompts))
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
                Some(AgentInputReason::TerminalDialog)
            )
            .attention_id
            .as_deref(),
            Some("attention-10"),
            "a dialog raised after another attention is a new one"
        );
    }
}
