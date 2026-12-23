//! A prompt Claude Code drops while its login is at a limit (`dropped_prompt`).
//! Events and program states come in the order Claude Code 2.1.351 gives them.
use super::*;
use crate::local_protocol::{
    AgentInputReason, AgentStartupGate, AgentStateReportCausality, AgentTurnFailure,
};

/// The reporter gives up before this, so no report of the turn follows.
const REPORTED: Duration = Duration::from_secs(3);
/// The Host looks once in this time.
const TICK: Duration = Duration::from_millis(750);

struct Session {
    replay: TerminalReplay,
    now: Instant,
    sequence: u64,
}

impl Session {
    /// A turn of its own ran into `failure`, which its provider reported.
    fn stopped_at(failure: AgentTurnFailure) -> Self {
        let mut session = Self {
            replay: provider_ready_for_agent_prompt().0,
            now: Instant::now(),
            sequence: 0,
        };
        session
            .begins("first")
            .program("error")
            .fails("first", failure);
        session
    }

    /// The program takes a prompt up, and its UserPromptSubmit hook reports
    /// the turn `turn`.
    fn begins(&mut self, turn: &str) -> &mut Self {
        self.program("working").works(turn)
    }

    /// UserPromptSubmit or a tool call of `turn`.
    fn works(&mut self, turn: &str) -> &mut Self {
        self.report(
            turn,
            state_report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ),
        )
    }

    /// StopFailure of `turn`.
    fn fails(&mut self, turn: &str, failure: AgentTurnFailure) -> &mut Self {
        let mut report = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::Error,
            false,
        );
        report.turn_failure = Some(failure);
        self.report(turn, report)
    }

    fn report(&mut self, turn: &str, mut report: AgentStateReportObservation) -> &mut Self {
        self.sequence += 1;
        report.causality = Some(AgentStateReportCausality {
            sequence: self.sequence,
            work_id: Some(turn.to_owned()),
        });
        self.now += Duration::from_millis(50);
        self.replay
            .apply_agent_state_report_at(report, self.now)
            .unwrap();
        self
    }

    /// The program reports its own state (OSC 7501).
    fn program(&mut self, state: &str) -> &mut Self {
        self.now += Duration::from_millis(50);
        self.replay
            .ingest_output_at(
                format!("\x1b]7501;state={state}:app=claude-code\x07").as_bytes(),
                self.now,
            )
            .unwrap();
        self
    }

    /// Claude Code takes `turn` up and drops it: it sends no request, runs no
    /// further hook, and shows the error it stopped on again.
    fn drops(&mut self, turn: &str) -> &mut Self {
        self.begins(turn).program("error")
    }

    fn waits(&mut self, time: Duration) -> &mut Self {
        let until = self.now + time;
        while self.now < until {
            self.now += TICK;
            self.replay.expire_agent_runtime_state(self.now).unwrap();
        }
        self
    }

    fn presses_escape(&mut self) -> &mut Self {
        self.replay.record_controller_key_input();
        self.replay.record_controller_interrupt_request().unwrap();
        self
    }

    fn state(&self) -> AgentRuntimeStateProjection {
        self.replay.agent_runtime_state().unwrap().clone()
    }

    fn assert_works(&self) {
        assert_eq!(self.state().activity, AgentRuntimeActivity::Working);
        assert!(!self.replay.is_stop_boundary());
    }

    /// The session stands at `stop` again, as the same episode.
    fn assert_back_at(&self, stop: &AgentRuntimeStateProjection) {
        let state = self.state();
        assert!(state.is_settled_at_provider_limit(), "{state:?}");
        assert_eq!(state.turn_failure, stop.turn_failure);
        assert_eq!(state.attention_id, stop.attention_id);
        assert_eq!(state.turn_completed_count, stop.turn_completed_count);
        assert!(state.revision > stop.revision);
    }
}

/// A cron job fires while Claude Code waits for its limit to reset. The
/// session works while a report of that turn may still come, and then stands
/// at the limit it never left: the same episode, so nobody is told twice.
#[test]
fn a_prompt_dropped_at_a_limit_leaves_the_session_at_that_limit() {
    for failure in [AgentTurnFailure::RateLimit, AgentTurnFailure::UsageLimit] {
        let mut session = Session::stopped_at(failure);
        let stop = session.state();
        assert!(session.replay.is_stop_boundary());
        // However often a cron job fires.
        for turn in ["cron-1", "cron-2"] {
            session.drops(turn).waits(REPORTED - TICK).assert_works();
            session.waits(TICK * 2).assert_back_at(&stop);
            assert!(session.replay.is_stop_boundary(), "{failure:?}");
            assert!(!session.replay.is_semantically_quiescent());
        }
    }
}

/// Two cron jobs due at once are dropped one after the other.
#[test]
fn prompts_dropped_one_after_another_leave_the_same_limit() {
    let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
    let stop = session.state();
    session.drops("cron-1").waits(TICK).drops("cron-2");
    session.waits(REPORTED - TICK).assert_works();
    session.waits(TICK * 2).assert_back_at(&stop);
}

/// A turn that reaches the limit again reports so, and is an episode of its
/// own, however late in its time the report comes.
#[test]
fn a_turn_that_reports_its_failure_is_a_new_episode() {
    let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
    let stop = session.state();
    session.drops("prompt").waits(REPORTED - TICK);
    session.fails("prompt", AgentTurnFailure::RateLimit);
    let again = session.state();
    assert!(again.is_settled_at_provider_limit());
    assert_ne!(again.attention_id, stop.attention_id);
    session.waits(REPORTED * 2);
    assert_eq!(session.state().attention_id, again.attention_id);
}

/// The limit reset, so the turn runs. Nothing but the program showing its
/// error again says that it did not.
#[test]
fn a_turn_the_program_works_on_is_never_taken_back() {
    let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
    session.begins("prompt").waits(REPORTED * 4).assert_works();
    for rest in ["idle", "done"] {
        session.program(rest).waits(REPORTED * 2).assert_works();
    }
}

/// A turn that took a step ran. Only its provider says how it ended.
#[test]
fn a_turn_that_took_a_step_is_never_taken_back() {
    let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
    session.begins("prompt").works("prompt").program("error");
    session.waits(REPORTED * 2).assert_works();
}

/// A subagent's tool call says nothing of the foreground.
#[test]
fn background_work_beside_a_dropped_prompt_changes_nothing() {
    let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
    let stop = session.state();
    let mut subagent = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    subagent.background_work = true;
    session.drops("cron").report("cron", subagent);
    session.waits(REPORTED + TICK).assert_back_at(&stop);
}

/// Other failures leave the login usable, so Claude Code drops nothing there.
#[test]
fn a_prompt_after_another_failure_is_never_taken_back() {
    let mut session = Session::stopped_at(AgentTurnFailure::ProviderError);
    session.drops("prompt").waits(REPORTED * 2).assert_works();
}

/// A prompt submitted meanwhile has yet to be taken up by the provider, also
/// once the person types on.
#[test]
fn a_submitted_prompt_is_waited_for() {
    for types_on in [false, true] {
        let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
        session.drops("cron");
        session
            .replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        if types_on {
            session.replay.record_controller_input();
        }
        session.waits(REPORTED * 2).assert_works();
    }
}

/// The person signs in while the dropped prompt still reads as a turn. Their
/// keys count at the limit that stands again, though the sign-in's own
/// confirmation was raised in between: they may have lifted it.
#[test]
fn keys_pressed_over_a_dropped_prompt_outlive_a_wait_the_host_raised() {
    let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
    let stop = session.state();
    session.drops("cron");
    session.replay.record_controller_key_input();
    session
        .replay
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
    let mut signed_in = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    signed_in.resolved_startup_gate = Some(AgentStartupGate::Login);
    session.report("cron", signed_in);
    // The limit stands again behind the confirmation, which nobody answered.
    session.waits(REPORTED + TICK);
    assert_eq!(
        session.state().input_reason,
        Some(AgentInputReason::TerminalDialog)
    );
    assert!(!session.replay.is_stop_boundary());

    session
        .replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    session.waits(REPORTED + TICK).assert_back_at(&stop);
    assert!(!session.replay.is_stop_boundary());
}

/// The agent left: what it stood at went with it.
#[test]
fn an_agent_that_exits_is_not_brought_back_to_its_limit() {
    let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
    session.drops("cron");
    session
        .replay
        .observe_agent_runtime_state_at(AgentRuntimeObservation::exited(), session.now)
        .unwrap();
    session.waits(REPORTED * 2);
    assert_eq!(session.state().lifecycle, AgentRuntimeLifecycle::Exited);
}

/// Escape cancels Claude Code's own wait for the reset, whether it comes
/// before a prompt is dropped, meanwhile or after. It answers nothing, so the
/// session still stops where it stands.
#[test]
fn an_escape_around_a_dropped_prompt_leaves_the_limit_a_stop_boundary() {
    for escapes_at in 0..3 {
        let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
        let stop = session.state();
        for step in 0..3 {
            if step == escapes_at {
                session.presses_escape();
            }
            match step {
                0 => session.drops("cron"),
                1 => session.waits(REPORTED + TICK),
                _ => &mut session,
            };
        }
        session.assert_back_at(&stop);
        assert!(!session.replay.has_interrupt_request());
        assert!(session.replay.is_stop_boundary(), "step {escapes_at}");
    }
}

/// Any other key may be the person's answer, also one pressed while the
/// dropped prompt still read as a turn.
#[test]
fn another_key_around_a_dropped_prompt_keeps_the_session() {
    for pressed_at_the_limit in [true, false] {
        let mut session = Session::stopped_at(AgentTurnFailure::RateLimit);
        let stop = session.state();
        if pressed_at_the_limit {
            session.replay.record_controller_key_input();
        }
        session.drops("cron");
        if !pressed_at_the_limit {
            session.replay.record_controller_key_input();
        }
        session.waits(REPORTED + TICK).assert_back_at(&stop);
        assert!(!session.replay.is_stop_boundary());
    }
}
