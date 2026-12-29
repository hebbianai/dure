//! A start the provider has not got past yet.
//!
//! A provider that reports its own start says so within seconds: Claude Code
//! runs its session-start hook and reports its program status once its prompt
//! is up. While it is silent something stands in the way, and only a person
//! can move it: its onboarding and sign-in, its one-time question whether to
//! turn on Code Mode, or a screen Dure knows nothing about. None of these runs
//! a hook or reports a status (Claude Code 2.1.358).
//!
//! The runtime, which knows what it launched, expects the start here
//! ([`ExpectedStart`]), and only for a launch whose provider reports one: a
//! provider silent by design would wait for good. Once the agent has started
//! and stayed silent through a grace, the Host raises `input_required` (see
//! `person_wait`), so every view shows the person's wait instead of a merely
//! waiting agent. What stands in the way ([`StartObstacle`]) names the wait
//! and never decides whether there is one. The runtime reads it from the
//! provider's own state, again while the wait lasts: a person who signed in
//! may find the next question there.
//!
//! The program's own status at work or at rest ends the hold, for good. A
//! dialog the program reports open (`blocked`) only sets it aside, since
//! another screen may follow: Claude Code 2.1.347 reports its folder-trust
//! question `blocked`, clears its status once it is answered, and then shows
//! the Code Mode question without a word. The provider's first report ends the
//! hold as well ([`StartEnd::ProgramStatusOrReport`]), unless the launch asked
//! for a first-run question: a start report can come before that question is
//! drawn (#2398), and it would still take the keys. A report that the person
//! signed in there is no start (`signs_in_before_start`). The person's keys end
//! nothing by themselves, as they may answer one screen of several, except a
//! line of their own text where nothing explains the silence: it shows that the
//! prompt was up, so a provider that never reports takes messages again. The
//! agent's exit ends it too.
//!
//! What stands there takes the terminal's keys from the moment it is drawn,
//! well before the grace is up, so from the runtime's word until the hold ends
//! a sender's guarded write waits (`input_reserved_for_person`), and a fresh
//! brief waits as for a dialog (`agent_prompt_admission`): an Enter would
//! answer for the person. An Enter the person presses there answers it, as for
//! a dialog, and the program's rest settles it. Gemini can disable all
//! hooks after launch. Its settled editor or a bounded wait for an unknown
//! layout it has drawn can also end the hold (see `follow_startup_editor`).
use super::{AgentProvider, TerminalReplay};
use crate::local_protocol::{AgentRuntimeLifecycle, AgentRuntimeStateSource, ProgramStatusState};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a started provider may stay silent before the Host raises an
/// obstacle the provider's own state names. Claude Code draws it about 0.2 s
/// after it starts; the margin covers a slow start under load.
pub(super) const NAMED_OBSTACLE_GRACE: Duration = Duration::from_secs(8);

/// The same for a start nothing explains, where silence is all the Host has.
/// Claude Code 2.1.358 reports 1.6 s after its launch on an idle computer,
/// and took up to 25.3 s on one with six times as much work as processors.
pub(super) const UNNAMED_OBSTACLE_GRACE: Duration = Duration::from_secs(30);

/// How often the obstacle is read again while the start lasts. A reading parses
/// the provider's config under the Host's lock.
const OBSTACLE_READ_INTERVAL: Duration = Duration::from_secs(5);

/// What tells the Host that the provider is past its start.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StartEnd {
    /// The program's own status at rest or at work, which a Unix PTY relays.
    #[default]
    ProgramStatus,
    /// That, or the provider's first report. A Windows ConPTY may drop the
    /// program's status (OSC 7501), and the hold would then last until the
    /// agent exits; a report that comes while a first-run question still
    /// shows ends it early there (#2398).
    ProgramStatusOrReport,
}

/// What stands in the way of a start, as the provider's own state says.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StartObstacle {
    /// The account was never signed in: the provider's onboarding asks for it.
    /// `certain` where the account read is known to be the one the provider
    /// starts on. A shell that starts it may choose another in its profile, so
    /// the reading then only names a silence that is long by itself.
    SignIn { certain: bool },
    /// A first-run question the launch asked for is unanswered.
    FirstRunPrompt,
    /// Nothing Dure can read explains the silence.
    #[default]
    Unnamed,
}

impl StartObstacle {
    fn grace(self) -> Duration {
        match self {
            Self::SignIn { certain: true } | Self::FirstRunPrompt => NAMED_OBSTACLE_GRACE,
            Self::SignIn { certain: false } | Self::Unnamed => UNNAMED_OBSTACLE_GRACE,
        }
    }
}

/// A start the runtime expects its provider to report.
#[derive(Clone)]
pub struct ExpectedStart {
    pub ends: StartEnd,
    /// Reads what stands in the way now.
    pub obstacle: Arc<dyn Fn() -> StartObstacle + Send + Sync>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    /// No start is expected, or the one expected ended.
    #[default]
    Over,
    /// Expected, and the agent has not started yet.
    Expected,
    /// Expected, and the agent started at this time.
    Started(Instant),
}

/// Where an expected start stands.
#[derive(Default)]
pub(super) struct StartHold {
    phase: Phase,
    expected: Option<ExpectedStart>,
    obstacle: StartObstacle,
    /// When `obstacle` was read last.
    read_at: Option<Instant>,
}

impl StartHold {
    fn due(&self, now: Instant) -> bool {
        self.silent_for(self.obstacle.grace(), now)
    }

    fn silent_for(&self, grace: Duration, now: Instant) -> bool {
        matches!(self.phase, Phase::Started(at) if now.saturating_duration_since(at) >= grace)
    }

    /// Takes what a new reading found. A named obstacle that is gone was a
    /// person's to clear, so what follows gets a whole grace of its own, and
    /// one sign-in is not told as two waits.
    fn read(&mut self, now: Instant) {
        let Some(expected) = &self.expected else {
            return;
        };
        let obstacle = (expected.obstacle)();
        if obstacle == StartObstacle::Unnamed && self.obstacle != StartObstacle::Unnamed {
            self.phase = Phase::Started(now);
        }
        self.obstacle = obstacle;
        self.read_at = Some(now);
    }

    fn reading_is_old(&self, now: Instant) -> bool {
        self.read_at
            .is_none_or(|at| now.saturating_duration_since(at) >= OBSTACLE_READ_INTERVAL)
    }

    fn report_ends(&self) -> bool {
        self.expected
            .as_ref()
            .is_some_and(|expected| expected.ends == StartEnd::ProgramStatusOrReport)
    }

    pub(super) fn end(&mut self) {
        *self = Self::default();
    }
}

impl TerminalReplay {
    /// Remember the launch separately from the temporary wait for a report.
    /// A launch alone never authorizes input.
    pub(crate) fn observe_provider_start(
        &mut self,
        provider: Option<AgentProvider>,
        expected: Option<ExpectedStart>,
    ) {
        self.launch_provider = provider;
        if let Some(expected) = expected {
            self.expect_start(Instant::now(), expected);
        }
        self.follow_startup_dialog(true);
    }

    /// The runtime launched a provider that reports its start. One already
    /// past it, by `expected.ends`, holds nothing.
    pub fn expect_start(&mut self, now: Instant, expected: ExpectedStart) {
        if self.start_hold.phase != Phase::Over {
            return;
        }
        self.start_hold = StartHold {
            obstacle: (expected.obstacle)(),
            expected: Some(expected),
            phase: Phase::Expected,
            read_at: Some(now),
        };
        if self.past_start() {
            self.start_hold.end();
        } else if self
            .agent_runtime_state
            .as_ref()
            .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Running)
        {
            self.start_hold.phase = Phase::Started(now);
        }
    }

    /// The agent started: the grace runs from now.
    pub(super) fn start_hold_agent_started(&mut self, now: Instant) {
        if self.start_hold.phase == Phase::Expected {
            self.start_hold.phase = Phase::Started(now);
        }
    }

    /// The program reported its status: one at work or at rest says it is
    /// past its start; a dialog it reports open leaves the hold for after
    /// that dialog.
    pub(super) fn program_reported_past_start(&mut self) {
        if self.program_status_past_start() {
            self.start_hold.end();
        }
    }

    /// The provider reported: where that ends the start, it is behind.
    pub(super) fn provider_reported_past_start(&mut self) {
        if self.start_hold.report_ends() {
            self.start_hold.end();
        }
    }

    /// A person submitted a line of their own text. Where nothing explains the
    /// silence, that shows the provider's prompt was up. A named obstacle
    /// stays: a pasted sign-in code is such a line too, as is text typed at a
    /// dialog, the confirmation of a sign-in included.
    pub(super) fn person_line_past_start(&mut self, now: Instant) {
        if !self.start_held() || self.terminal_dialog_open() {
            return;
        }
        self.start_hold.read(now);
        if self.start_hold.obstacle == StartObstacle::Unnamed {
            self.start_hold.end();
        }
    }

    /// Whether text a person types now goes to the provider's sign-in, such as
    /// the code its browser page shows. It is no prompt of theirs, so a held
    /// brief keeps its attempt. Read anew: once they signed in, what they type
    /// may stand at the prompt. A first-run question gives no such answer, as
    /// its provider's state may still name it after the person answered it.
    pub(super) fn sign_in_takes_text(&mut self, now: Instant) -> bool {
        let signs_in = |hold: &StartHold| matches!(hold.obstacle, StartObstacle::SignIn { .. });
        if !self.start_held() || !signs_in(&self.start_hold) {
            return false;
        }
        self.start_hold.read(now);
        signs_in(&self.start_hold)
    }

    /// Reads again what stands in the way of a start that is silent for long
    /// enough to be raised for it.
    pub(super) fn refresh_start_obstacle(&mut self, now: Instant) {
        if self.start_held()
            && self.start_hold.silent_for(NAMED_OBSTACLE_GRACE, now)
            && self.start_hold.reading_is_old(now)
        {
            self.start_hold.read(now);
        }
    }

    /// What stands in the way of a start that is due to be raised at `now`.
    /// While the program reports a dialog of its own, that dialog is the wait.
    pub(super) fn start_obstacle_due(&self, now: Instant) -> Option<StartObstacle> {
        (self.start_hold.due(now) && !self.past_start() && !self.program_reports_blocked())
            .then_some(self.start_hold.obstacle)
    }

    /// Whether the provider may still be short of its start, with a screen of
    /// its own that takes the keys: the runtime expects the start, nothing
    /// showed it since, and the agent has not exited. The grace does not
    /// matter here; see the module.
    pub(super) fn start_held(&self) -> bool {
        self.start_hold.phase != Phase::Over
            && !self.past_start()
            && !self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.lifecycle == AgentRuntimeLifecycle::Exited)
    }

    fn past_start(&self) -> bool {
        self.program_status_past_start()
            || (self.start_hold.report_ends()
                && self
                    .agent_runtime_state
                    .as_ref()
                    .is_some_and(|state| state.source == AgentRuntimeStateSource::ProviderEvent))
    }

    pub(super) fn program_status_past_start(&self) -> bool {
        self.program_state()
            .is_some_and(|state| state != ProgramStatusState::Blocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_is_due_only_after_the_agents_grace() {
        let started = Instant::now();
        for (obstacle, grace) in [
            (
                StartObstacle::SignIn { certain: true },
                NAMED_OBSTACLE_GRACE,
            ),
            (
                StartObstacle::SignIn { certain: false },
                UNNAMED_OBSTACLE_GRACE,
            ),
            (StartObstacle::FirstRunPrompt, NAMED_OBSTACLE_GRACE),
            (StartObstacle::Unnamed, UNNAMED_OBSTACLE_GRACE),
        ] {
            let hold = |phase| StartHold {
                phase,
                expected: None,
                obstacle,
                read_at: None,
            };
            assert!(!hold(Phase::Over).due(started + grace));
            assert!(!hold(Phase::Expected).due(started + grace));
            let started_hold = hold(Phase::Started(started));
            assert!(!started_hold.due(started + grace - Duration::from_millis(1)));
            assert!(started_hold.due(started + grace));
        }
    }
}
