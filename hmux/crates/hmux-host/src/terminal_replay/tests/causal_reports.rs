use super::*;
use crate::local_protocol::AgentCompaction;
use crate::local_protocol::{AgentStartupGate, AgentStateReportCausality, AgentTurnFailure};

#[test]
fn verified_conversation_continuation_keeps_turn_completion_live() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let identity = |id: &str| {
        ProviderConversationIdentityObservation::new(
            "claude",
            id,
            ProviderConversationIdentitySource::ProviderEvent,
        )
    };
    replay
        .apply_agent_state_report_with_identity_at(
            causal(10, "parent-work", false),
            Some(identity("original")),
            now,
        )
        .unwrap();
    let before = replay.agent_runtime_state().cloned();
    assert_eq!(
        replay.apply_agent_state_report_with_identity_at(
            causal(11, "child-work", false),
            Some(identity("unrelated-child")),
            now,
        ),
        Err(TerminalReplayError::ProviderConversationIdentityConflict)
    );
    assert_eq!(replay.agent_runtime_state(), before.as_ref());

    let mut continued = identity("continued");
    continued.previous_conversation_id = Some("original".into());
    replay
        .apply_agent_state_report_with_identity_at(
            causal(12, "parent-work", false),
            Some(continued),
            now,
        )
        .unwrap();
    let current = replay.provider_conversation_identity().unwrap();
    assert_eq!(current.conversation_id, "continued");
    assert_eq!(current.revision, 2);
    replay
        .apply_agent_state_report_with_identity_at(
            causal(13, "parent-work", true),
            Some(identity("continued")),
            now,
        )
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Waiting
    );
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );

    let stale = replay
        .apply_agent_state_report_with_identity_at(
            causal(11, "parent-work", false),
            Some(identity("original")),
            now,
        )
        .unwrap();
    assert_eq!(stale.0, AgentStateReportFold::NoOp);
    assert_eq!(
        replay
            .provider_conversation_identity()
            .unwrap()
            .conversation_id,
        "continued"
    );
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Waiting
    );
}

#[test]
fn conversation_continuation_requires_the_exact_predecessor() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_with_identity_at(
            causal(10, "work", false),
            Some(ProviderConversationIdentityObservation::new(
                "claude",
                "current",
                ProviderConversationIdentitySource::ProviderEvent,
            )),
            now,
        )
        .unwrap();
    for (provider, previous) in [("claude", "another"), ("codex", "current")] {
        let mut changed = ProviderConversationIdentityObservation::new(
            provider,
            "next",
            ProviderConversationIdentitySource::ProviderEvent,
        );
        changed.previous_conversation_id = Some(previous.into());
        assert_eq!(
            replay.apply_agent_state_report_with_identity_at(
                causal(11, "work", false),
                Some(changed),
                now,
            ),
            Err(TerminalReplayError::ProviderConversationIdentityConflict)
        );
        assert_eq!(
            replay
                .provider_conversation_identity()
                .unwrap()
                .conversation_id,
            "current"
        );
    }
}

fn causal(sequence: u64, work: &str, completed: bool) -> AgentStateReportObservation {
    let mut report = state_report(
        if completed {
            AgentRuntimeActivity::Waiting
        } else {
            AgentRuntimeActivity::Working
        },
        AgentRuntimeAttention::None,
        completed,
    );
    report.turn_completion_id = completed.then(|| work.to_string());
    report.causality = Some(AgentStateReportCausality {
        sequence,
        work_id: Some(work.to_string()),
    });
    report
}

#[test]
fn obsolete_completion_cannot_retire_new_work_even_with_a_later_delivery_sequence() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "old-work", false), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(2, "new-work", false), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(3, "old-work", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Working
    );
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        0
    );
    assert!(!replay.is_semantically_quiescent());
}

#[test]
fn unseen_delayed_begin_cannot_replace_the_current_work_identity() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(20, "new-work", false), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(10, "unseen-old-work", false), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(11, "unseen-old-work", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert!(!replay.is_semantically_quiescent());
    replay
        .apply_agent_state_report_at(causal(21, "new-work", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert!(replay.is_semantically_quiescent());
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
}

#[test]
fn submitted_input_without_a_new_begin_cannot_be_acknowledged_by_old_completion() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "old-work", false), now)
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(2, "old-work", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert!(replay.has_pending_controller_input());
    assert!(!replay.is_semantically_quiescent());
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        0
    );
}

/// Enter reached the PTY during a turn but started no turn of its own (it
/// answered a dialog the program never reported, or the line editor kept the
/// text as a draft), so no later report can ever arrive to end this turn.
/// `dialog_answer` covers a dialog the program reported.
#[test]
fn a_submit_that_starts_no_turn_cannot_hold_the_ended_turn_working() {
    for submits in [1, 2] {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(causal(1, "turn", false), now)
            .unwrap();
        for _ in 0..submits {
            replay
                .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
                .unwrap();
        }
        replay
            .apply_agent_state_report_at(causal(2, "turn", true), now)
            .unwrap();
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(1))
            .unwrap();
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
        // The turn ended, but nothing proves the submitted input was read.
        assert_eq!(state.turn_completed_count, 0);
        assert!(replay.has_pending_controller_input());
        assert!(!replay.is_semantically_quiescent());
    }
}

#[test]
fn input_submitted_during_a_turn_is_acknowledged_only_by_the_turn_it_starts() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "turn", false), now)
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(2, "turn", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert!(replay.has_pending_controller_input());

    replay
        .apply_agent_state_report_at(causal(3, "next-turn", false), now)
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Working
    );
    assert!(!replay.has_pending_controller_input());
    replay
        .apply_agent_state_report_at(causal(4, "next-turn", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(2))
        .unwrap();
    assert!(replay.is_semantically_quiescent());
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
}

#[test]
fn a_queued_prompt_starting_inside_the_settle_window_never_shows_waiting() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "turn", false), now)
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(2, "turn", true), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(
            causal(3, "queued-turn", false),
            now + Duration::from_millis(100),
        )
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Working);
    assert_eq!(state.turn_completed_count, 0);
}

#[test]
fn a_submit_only_preserves_the_turn_it_landed_in_and_only_once() {
    let settled_activity = |replay: &TerminalReplay| replay.agent_runtime_state().unwrap().activity;

    // A completion of any other work stays obsolete.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "old-turn", false), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(2, "turn", false), now)
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(3, "old-turn", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert_eq!(settled_activity(&replay), AgentRuntimeActivity::Working);

    // Unsequenced work may be new, so it requires a fresh identified begin.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(causal(1, "turn", false), now)
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    let mut unknown = causal(2, "unknown", false);
    unknown.causality = None;
    replay.apply_agent_state_report_at(unknown, now).unwrap();
    replay
        .apply_agent_state_report_at(causal(3, "turn", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert_eq!(settled_activity(&replay), AgentRuntimeActivity::Working);

    // The one completion it preserves is spent once observed.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(causal(1, "turn", false), now)
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(2, "turn", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    let settled = replay.agent_runtime_state().cloned();
    assert_eq!(
        replay
            .apply_agent_state_report_at(causal(3, "turn", true), now + Duration::from_secs(1))
            .unwrap(),
        AgentStateReportFold::NoOp
    );
    assert_eq!(replay.agent_runtime_state().cloned(), settled);
}

/// The reports and Enters of one Claude Code session in the order their hooks
/// started, with what the Host makes of them.
struct Session {
    replay: TerminalReplay,
    now: Instant,
    sequence: u64,
}

impl Session {
    fn new() -> Self {
        Self {
            replay: replay_with_limits(TerminalReplayLimits::default()),
            now: Instant::now(),
            sequence: 0,
        }
    }

    /// UserPromptSubmit or a tool call of `turn`.
    fn works(&mut self, turn: &str) -> &mut Self {
        self.report(causal(0, turn, false))
    }

    /// A subagent's tool call, which names the parent's `turn`.
    fn subagent_works(&mut self, turn: &str) -> &mut Self {
        let mut report = causal(0, turn, false);
        report.background_work = true;
        self.report(report)
    }

    /// Stop of `turn`, and the time a completion takes to settle.
    fn stops(&mut self, turn: &str) -> &mut Self {
        self.report(causal(0, turn, true));
        self.now += Duration::from_secs(1);
        self.replay.expire_agent_runtime_state(self.now).unwrap();
        self
    }

    /// Stop of `turn` with nothing left but prompts scheduled to run later,
    /// and the time its end takes to settle.
    fn stops_leaving_only_scheduled_work(&mut self, turn: &str) -> &mut Self {
        let mut report = causal(0, turn, false);
        report.activity = AgentRuntimeActivity::Waiting;
        report.background_work = true;
        report.scheduled_only = true;
        self.report(report);
        self.now += Duration::from_secs(1);
        self.replay.expire_agent_runtime_state(self.now).unwrap();
        self
    }

    fn report(&mut self, report: AgentStateReportObservation) -> &mut Self {
        self.now += Duration::from_millis(300);
        self.report_now(report)
    }

    fn report_now(&mut self, mut report: AgentStateReportObservation) -> &mut Self {
        self.sequence += 1;
        report.causality.as_mut().unwrap().sequence = self.sequence;
        self.replay
            .apply_agent_state_report_at(report, self.now)
            .unwrap();
        self
    }

    /// Dure writes a prompt, or the person presses Enter.
    fn enter(&mut self, write: SubmitWrite) -> &mut Self {
        self.replay
            .record_controller_submit(write, ProgramStatusRead::Settled)
            .unwrap();
        self
    }

    /// A prompt sent while `turn` runs. Claude Code runs UserPromptSubmit
    /// with that turn's identity the moment it queues it.
    fn queues_into(&mut self, turn: &str) -> &mut Self {
        self.enter(SubmitWrite::Admitted).works(turn)
    }

    /// The program reports its own state (OSC 7501), and the Host polls.
    fn program(&mut self, state: &str) -> &mut Self {
        self.replay
            .ingest_output_at(format!("\x1b]7501;state={state}\x07").as_bytes(), self.now)
            .unwrap();
        self.replay.expire_agent_runtime_state(self.now).unwrap();
        self
    }

    /// The time an end takes to settle once nothing holds it.
    fn settles(&mut self) -> &mut Self {
        self.now += Duration::from_secs(1);
        self.replay.expire_agent_runtime_state(self.now).unwrap();
        self
    }

    fn assert_working_after(&self, turns: u64) {
        let state = self.replay.agent_runtime_state().unwrap();
        assert_eq!(state.activity, AgentRuntimeActivity::Working);
        assert_eq!(state.turn_completed_count, turns);
        assert!(!self.replay.is_semantically_quiescent());
    }

    fn assert_at_rest_after(&self, turns: u64) {
        let state = self.replay.agent_runtime_state().unwrap();
        assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
        assert_eq!(state.turn_completed_count, turns);
        assert!(self.replay.is_semantically_quiescent());
    }
}

/// Prompts no tool step took up run as a turn of their own, which Claude Code
/// reports no begin for: its Stop is the first to name it.
#[test]
fn the_end_of_a_turn_that_runs_queued_prompts_counts() {
    for prompts in [1, 3] {
        let mut session = Session::new();
        session.works("turn");
        for _ in 0..prompts {
            session.queues_into("turn");
            assert!(!session.replay.has_pending_controller_input());
        }
        session.stops("turn").assert_at_rest_after(1);
        session.stops("queued").assert_at_rest_after(2);
        // Delivered again, it is the same end.
        session.stops("queued").assert_at_rest_after(2);
    }
}

/// Messages sent during a turn run together after it, as a turn no report
/// begins. The agent works until that turn ends and finishes once, while the
/// program still says `working` through its Stop hooks.
#[test]
fn queued_prompts_keep_the_agent_working_until_the_turn_that_runs_them_ends() {
    let mut session = Session::new();
    session.works("turn").program("working");
    session.queues_into("turn").queues_into("turn");
    session.stops("turn").assert_working_after(0);
    session.stops("queued").assert_at_rest_after(1);

    // The next turn holds nothing: its end counts while its hooks run.
    session.works("next").stops("next").assert_at_rest_after(2);

    // A message sent while the queued turn runs is queued behind that one.
    let mut session = Session::new();
    session.works("turn").program("working").queues_into("turn");
    session.stops("turn").queues_into("queued");
    session.stops("queued").assert_working_after(0);
    session.stops("again").assert_at_rest_after(1);

    // So is one sent while the turn's Stop hooks run, before its end settled.
    let mut session = Session::new();
    session.works("turn").program("working");
    session.report(causal(0, "turn", true));
    session
        .queues_into("turn")
        .settles()
        .assert_working_after(0);
    session.stops("queued").assert_at_rest_after(1);
}

/// What real Claude Code did with two messages and a command sent during one
/// turn: the messages ran together, then the command, each as a turn no
/// report begins. The end of the first of them ends the wait, so the agent
/// reads waiting until the command's turn reports, as it did before.
#[test]
fn a_command_queued_beside_messages_runs_as_one_more_turn() {
    let mut session = Session::new();
    session.works("turn").program("working");
    session.queues_into("turn").queues_into("turn");
    // Claude Code runs no hook for a command it queues.
    session.enter(SubmitWrite::Admitted);
    session.stops("turn").assert_working_after(0);
    session.stops("queued");
    let state = session.replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(state.turn_completed_count, 1);
    // The command still waits for a turn of its own.
    assert!(session.replay.has_pending_controller_input());
    session.works("command").stops("command");
    session.program("done").settles().assert_at_rest_after(2);
}

/// Only a prompt that may stand in the program's queue holds a turn's end.
#[test]
fn a_program_that_works_on_holds_no_end_without_a_queued_prompt() {
    let mut session = Session::new();
    session.works("turn").program("working").stops("turn");
    session.assert_at_rest_after(1);

    // The Enter that started the turn found the program at rest.
    let mut session = Session::new();
    session.works("first").stops("first").program("done");
    session.enter(SubmitWrite::Admitted);
    session.program("working").works("turn").stops("turn");
    session.assert_at_rest_after(2);

    // A program that reports nothing about itself settles as before.
    let mut session = Session::new();
    session.works("turn").queues_into("turn").stops("turn");
    session.assert_at_rest_after(1);
}

/// What the queued turn asks or how it ends is the provider's to report, and
/// the turn before it stays uncounted: the agent finishes once, or not yet.
#[test]
fn a_queued_turn_asks_fails_and_leaves_background_work_as_any_turn_does() {
    let queued = || {
        let mut session = Session::new();
        session.works("turn").program("working").queues_into("turn");
        session.stops("turn").assert_working_after(0);
        session
    };
    let waits = |attention| {
        let mut report = causal(0, "queued", false);
        report.activity = AgentRuntimeActivity::Waiting;
        report.attention = attention;
        report
    };
    let shows = |session: &Session, attention, turns| {
        let state = session.replay.agent_runtime_state().unwrap();
        assert_eq!(state.attention, attention);
        assert_eq!(state.turn_completed_count, turns);
    };

    let mut session = queued();
    session.report(waits(AgentRuntimeAttention::ApprovalRequired));
    session.program("blocked");
    shows(&session, AgentRuntimeAttention::ApprovalRequired, 0);
    session.works("queued").program("working").stops("queued");
    session.assert_at_rest_after(1);

    // A dialog its provider reports nothing of is a wait over the turn.
    let mut session = queued();
    session.program("blocked");
    session.now += Duration::from_secs(60);
    session
        .replay
        .expire_agent_runtime_state(session.now)
        .unwrap();
    shows(&session, AgentRuntimeAttention::InputRequired, 0);
    session
        .program("working")
        .stops("queued")
        .program("done")
        .settles();
    session.assert_at_rest_after(1);

    let mut session = queued();
    session.report(waits(AgentRuntimeAttention::Error));
    shows(&session, AgentRuntimeAttention::Error, 0);
    session.program("error").settles();
    shows(&session, AgentRuntimeAttention::Error, 0);

    // Background work keeps the agent busy past the last turn's end, which
    // is over all the same: its tool call and a background agent's do not
    // take back that the turn before it finished.
    for works_first in [false, true] {
        let mut session = queued();
        if works_first {
            session.works("queued").subagent_works("turn");
        }
        session.report(left_work("queued")).program("done");
        session.assert_working_after(1);
        let state = session.replay.agent_runtime_state().unwrap();
        assert!(state.background_work);
        session.settles().assert_working_after(1);
    }

    // Escape ends the queued turn, with nothing to report it. The turn before
    // finished; what the interrupted one left running only its end could say,
    // so the agent is not at rest, as after any Escape.
    let mut session = queued();
    session.works("queued").program("idle").settles();
    session.assert_working_after(1);
    session.works("next").stops("next").assert_at_rest_after(2);

    // One that reported nothing started nothing the Host was told of.
    let mut session = queued();
    session.program("idle").settles();
    session.assert_at_rest_after(1);
}

/// The person denies the queued turn's approval with Escape. The turn before
/// counts, and the agent comes to rest as at any approval interrupted.
#[test]
fn a_denied_approval_in_the_queued_turn_counts_the_turn_before() {
    let mut session = Session::new();
    session.works("turn").program("working").queues_into("turn");
    session.stops("turn").assert_working_after(0);
    let mut asks = causal(0, "queued", false);
    asks.activity = AgentRuntimeActivity::Waiting;
    asks.attention = AgentRuntimeAttention::ApprovalRequired;
    session.works("queued").report(asks).program("blocked");
    session
        .replay
        .record_controller_interrupt_request()
        .unwrap();
    session.program("idle").settles().assert_at_rest_after(1);
}

/// Stop of `turn`, which left only prompts scheduled to run later.
fn scheduled_only(turn: &str) -> AgentStateReportObservation {
    let mut report = left_work(turn);
    report.scheduled_only = true;
    report
}

/// Stop of `turn`, which left work running in the background.
fn left_work(turn: &str) -> AgentStateReportObservation {
    let mut report = causal(0, turn, false);
    report.activity = AgentRuntimeActivity::Waiting;
    report.background_work = true;
    report
}

/// `turn` failed on an API error, or on its sign-in.
fn failed(turn: &str, gate: Option<AgentStartupGate>) -> AgentStateReportObservation {
    let mut report = causal(0, turn, false);
    report.activity = AgentRuntimeActivity::Waiting;
    report.startup_gate = gate;
    if gate.is_some() {
        report.attention = AgentRuntimeAttention::InputRequired;
    } else {
        report.attention = AgentRuntimeAttention::Error;
        report.turn_failure = Some(AgentTurnFailure::RateLimit);
    }
    report
}

/// Claude Code runs its queue at once after a turn that failed, and announces
/// nothing of it. The failure shows until the turn that got past it is over.
#[test]
fn a_queued_turn_that_completes_ends_the_failure_before_it() {
    for gate in [None, Some(AgentStartupGate::Login)] {
        let mut session = Session::new();
        session.works("turn").program("working").queues_into("turn");
        session.report(failed("turn", gate));
        let state = session.replay.agent_runtime_state().unwrap().clone();
        assert_ne!(state.attention, AgentRuntimeAttention::None);
        session.stops("queued").program("done").settles();
        session.assert_at_rest_after(1);
        let state = session.replay.agent_runtime_state().unwrap();
        assert_eq!(state.attention, AgentRuntimeAttention::None);
        assert_eq!(state.turn_failure, None);
        assert_eq!(state.startup_gate, None);
    }

    // Nor does it stand once that turn left background work.
    for gate in [None, Some(AgentStartupGate::Login)] {
        let mut session = Session::new();
        session.works("turn").program("working").queues_into("turn");
        session.report(failed("turn", gate));
        session.report(left_work("queued"));
        let state = session.replay.agent_runtime_state().unwrap();
        assert_eq!(state.attention, AgentRuntimeAttention::None);
        assert!(!session.replay.is_stop_boundary());
    }

    // The same turn's own end says nothing against its failure.
    let mut session = Session::new();
    session.works("turn").program("working");
    session.report(failed("turn", None)).stops("turn");
    let state = session.replay.agent_runtime_state().unwrap();
    assert_eq!(state.attention, AgentRuntimeAttention::Error);
}

/// A failure shows at once, and the agent can be moved off it, whatever keeps
/// its program working: a server it left running, or a background agent.
#[test]
fn nothing_the_program_does_hides_a_failure() {
    let mut shell = Session::new();
    shell.works("a").program("working").report(left_work("a"));
    shell.enter(SubmitWrite::Admitted).works("b");
    shell.report(failed("b", None)).settles();

    let mut subagent = Session::new();
    subagent.works("a").program("working").queues_into("a");
    subagent.report(failed("a", None)).subagent_works("a");
    subagent.program("error").settles();

    // `/status` just before it leaves nothing pending either.
    let mut status = Session::new();
    status.works("a").program("working");
    status.enter(SubmitWrite::OrdinaryEnter);
    status.report(failed("a", None)).program("error").settles();

    for session in [shell, subagent, status] {
        let state = session.replay.agent_runtime_state().unwrap();
        assert_eq!(state.attention, AgentRuntimeAttention::Error);
        assert!(session.replay.is_stop_boundary());
    }
}

/// A turn Claude Code began by itself, on a background agent's notice, leaves
/// the state of the turn before: a prompt queued into it is queued all the
/// same.
#[test]
fn a_prompt_queued_beside_background_work_holds_the_end() {
    let mut session = Session::new();
    session.works("a").program("working").report(left_work("a"));
    session.queues_into("notice").stops("notice");
    session.assert_working_after(0);
    session.stops("queued").program("done").settles();
    session.assert_at_rest_after(1);
}

/// Claude Code names the ended turn again: a Stop hook refused its stop, or a
/// message was queued while its Stop hooks run. It still finishes once.
#[test]
fn a_held_end_named_again_counts_once() {
    let held = || {
        let mut session = Session::new();
        session.works("turn").program("working").queues_into("turn");
        session.stops("turn").assert_working_after(0);
        session
    };
    let mut session = held();
    session.works("turn").stops("turn").assert_working_after(0);
    session.program("done").settles().assert_at_rest_after(1);

    let mut session = held();
    session.queues_into("turn").stops("queued");
    session.program("done").settles().assert_at_rest_after(1);

    let mut session = held();
    session.queues_into("turn").report(left_work("queued"));
    session.assert_working_after(1);
}

/// A held end settles a moment after the program came to rest, however long
/// ago the Host last polled.
#[test]
fn a_held_end_settles_a_moment_after_the_rest() {
    let mut session = Session::new();
    session.works("turn").program("working").queues_into("turn");
    session.stops("turn").assert_working_after(0);
    session.now += Duration::from_secs(30);
    session
        .replay
        .ingest_output_at(b"\x1b]7501;state=done\x07", session.now)
        .unwrap();
    session.now += Duration::from_millis(200);
    session
        .replay
        .expire_agent_runtime_state(session.now)
        .unwrap();
    session.assert_working_after(0);
    session.settles().assert_at_rest_after(1);
}

/// An Enter that started no turn (`/status`, an empty prompt) leaves the last
/// end uncounted only while a turn of its own may follow. At the program's
/// rest none does.
#[test]
fn an_enter_that_started_no_turn_does_not_lose_the_finish() {
    let mut session = Session::new();
    session.works("turn").program("working").queues_into("turn");
    session.stops("turn").works("queued");
    session.enter(SubmitWrite::OrdinaryEnter).stops("queued");
    session.assert_working_after(0);
    session.program("done").settles();
    let state = session.replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(state.turn_completed_count, 1);

    // One sent as the program came to rest starts its turn just after.
    let mut session = Session::new();
    session.works("turn").program("working");
    session.enter(SubmitWrite::Admitted);
    session.report(causal(0, "turn", true)).program("done");
    session.works("next").settles().assert_working_after(0);
}

/// The agent exits while it holds an end: the turn had ended all the same.
#[test]
fn an_exit_counts_the_end_it_interrupts() {
    let mut session = Session::new();
    session.works("turn").program("working").queues_into("turn");
    session.stops("turn").assert_working_after(0);
    session
        .replay
        .observe_agent_runtime_state_at(AgentRuntimeObservation::exited(), session.now)
        .unwrap();
    let state = session.replay.agent_runtime_state().unwrap();
    assert_eq!(state.lifecycle, AgentRuntimeLifecycle::Exited);
    assert_eq!(state.turn_completed_count, 1);
}

/// A driver without source order reports every turn itself, and its program
/// may show another conversation: Codex's `/side` chat works on after the
/// turn the driver reports over.
#[test]
fn a_driver_that_reports_every_turn_holds_none() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let report = |activity, completed: Option<&str>| {
        let mut report = state_report(activity, AgentRuntimeAttention::None, completed.is_some());
        report.turn_completion_id = completed.map(Into::into);
        report
    };
    replay
        .apply_agent_state_report_at(report(AgentRuntimeActivity::Working, None), now)
        .unwrap();
    replay
        .ingest_output(b"\x1b]7501;state=working\x07")
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .apply_agent_state_report_at(report(AgentRuntimeActivity::Waiting, Some("turn")), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(state.turn_completed_count, 1);
}

/// A tool step that took the prompt up leaves nothing queued, which the
/// program says as soon as the turn is over. A program that stops reporting
/// holds nothing the Host could wait for. A failed turn's queue runs on at
/// once, and its own report says how that turn ended.
#[test]
fn an_end_held_for_a_prompt_settles_with_the_programs_rest() {
    for rest in ["done", "idle", "clear"] {
        let mut session = Session::new();
        session.works("turn").program("working").queues_into("turn");
        session.works("turn").stops("turn").assert_working_after(0);
        session.program(rest).settles().assert_at_rest_after(1);
    }

    let mut session = Session::new();
    session.works("turn").program("working").queues_into("turn");
    session.stops("turn").program("error").settles();
    session.assert_working_after(0);
    session.stops("queued").assert_at_rest_after(1);
}

/// A held end that only proved scheduled work left counts no turn, also
/// when the work after it was interrupted.
#[test]
fn an_interrupted_queue_counts_only_a_completed_turn() {
    let mut session = Session::new();
    session.works("a").program("working").queues_into("a");
    session.works("b").report(scheduled_only("b"));
    session.assert_working_after(0);
    session.works("b").program("idle").settles();
    session.assert_working_after(0);
}

/// Escape ends the turn without a report, and the queue runs at once, as one
/// turn whose end ends the wait while the program still runs its Stop hooks.
#[test]
fn the_queue_escape_released_finishes_once() {
    let mut session = Session::new();
    session.works("turn").program("working");
    session.queues_into("turn").queues_into("turn");
    session
        .replay
        .record_controller_interrupt_request()
        .unwrap();
    session.assert_working_after(0);
    session.stops("queued").assert_at_rest_after(1);
}

/// Every order real Claude Code reported a prompt queued around the end of
/// a turn in, each followed by the turn that runs it.
#[test]
fn a_prompt_queued_around_the_end_of_a_turn_leaves_the_agent_at_rest() {
    // Queued while the turn's Stop hooks run: the report follows the end.
    let mut session = Session::new();
    session.works("a").stops("a").queues_into("a").stops("b");
    session.assert_at_rest_after(2);

    // The same during the Stop hooks of a turn no report began.
    let mut session = Session::new();
    session.works("a").queues_into("a").stops("a").stops("b");
    session.queues_into("b").stops("c").assert_at_rest_after(3);

    // Enter just before the end, its report just after. That end cannot
    // count: the prompt could still have a turn of its own.
    let mut session = Session::new();
    session.works("a").enter(SubmitWrite::Admitted).stops("a");
    session.works("a").stops("b").assert_at_rest_after(1);

    // One prompt into each turn, which its report is the first to name.
    let mut session = Session::new();
    session.works("a").queues_into("a").stops("a");
    session.queues_into("b").stops("b");
    session.queues_into("c").stops("c");
    session.stops("d").assert_at_rest_after(4);

    // A subagent's report between the Enter and the prompt's own.
    let mut session = Session::new();
    session.works("a").enter(SubmitWrite::Admitted);
    session.subagent_works("a").works("a").stops("a").stops("b");
    session.assert_at_rest_after(2);
}

/// A Stop that leaves only scheduled prompts proves that nothing else will run
/// only once the prompts sent before it were taken up. Claude Code reports a
/// prompt it queues under the running turn, so that report does not say the
/// turn ran it. A turn that no report began before does: the queued prompts
/// run as one (#1607).
#[test]
fn a_queued_prompt_keeps_a_scheduled_work_stop_from_proving_its_end() {
    let mut session = Session::new();
    session.works("a").stops_leaving_only_scheduled_work("a");
    assert!(session.replay.is_scheduled_work_stop_boundary());

    let mut session = Session::new();
    session
        .works("a")
        .queues_into("a")
        .stops_leaving_only_scheduled_work("a");
    assert!(!session.replay.has_pending_controller_input());
    assert!(!session.replay.is_scheduled_work_stop_boundary());
    // A step of the turn that runs the queued prompt.
    session.works("b").stops_leaving_only_scheduled_work("b");
    assert!(session.replay.is_scheduled_work_stop_boundary());
}

/// A Stop hook can refuse the stop: the turn goes on under its identity and
/// ends again, whether or not a report began it.
#[test]
fn a_turn_that_goes_on_after_its_end_ends_again() {
    let mut session = Session::new();
    session.works("turn").stops("turn").assert_at_rest_after(1);
    session.works("turn").stops("turn").assert_at_rest_after(2);

    let mut session = Session::new();
    session.works("turn").queues_into("turn").stops("turn");
    session.stops("queued").works("queued").stops("queued");
    session.assert_at_rest_after(3);

    // It goes on before its first end settled, which then was none.
    let mut session = Session::new();
    session.works("turn").report(causal(0, "turn", true));
    session.now -= Duration::from_millis(200);
    session.works("turn").stops("turn").assert_at_rest_after(1);
}

/// Escape ends a turn without a report, and Claude Code runs the prompts
/// queued into it at once, without one either.
#[test]
fn the_end_of_the_queued_turn_ends_the_turn_escape_interrupted() {
    let mut session = Session::new();
    session.works("turn").queues_into("turn");
    session
        .replay
        .record_controller_interrupt_request()
        .unwrap();
    session.stops("queued").assert_at_rest_after(1);
}

/// A turn the Host saw begin and another one supersede is over: its late end
/// says nothing of the turn that runs now.
#[test]
fn the_late_end_of_a_superseded_turn_stays_obsolete() {
    let mut session = Session::new();
    session.works("old").works("turn").stops("old");
    let state = session.replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Working);
    assert_eq!(state.turn_completed_count, 0);
    session.stops("turn").assert_at_rest_after(1);
}

/// The end of a turn the Host saw no begin for acknowledges no input: nothing
/// says the provider read what was submitted before it. A subagent's report,
/// which names the ended turn, changes nothing of that.
#[test]
fn the_end_of_an_unannounced_turn_acknowledges_no_input() {
    for subagent in [false, true] {
        let mut session = Session::new();
        session.works("turn").queues_into("turn").stops("turn");
        session.enter(SubmitWrite::OrdinaryEnter);
        if subagent {
            session.subagent_works("turn");
        }
        session.stops("queued");
        let state = session.replay.agent_runtime_state().unwrap();
        assert_eq!(state.turn_completed_count, 2, "subagent: {subagent}");
        assert!(session.replay.has_pending_controller_input());
        assert!(!session.replay.is_semantically_quiescent());
        // Its own report does.
        session.works("next").stops("next").assert_at_rest_after(3);
    }
}

#[test]
fn stale_causal_report_cannot_change_conversation_identity() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_with_identity_at(
            causal(20, "current-work", false),
            Some(ProviderConversationIdentityObservation::new(
                "provider",
                "current-conversation",
                ProviderConversationIdentitySource::ProviderEvent,
            )),
            now,
        )
        .unwrap();
    let before = replay.provider_conversation_identity().cloned();
    let result = replay
        .apply_agent_state_report_with_identity_at(
            causal(10, "old-work", false),
            Some(ProviderConversationIdentityObservation::new(
                "provider",
                "old-conversation",
                ProviderConversationIdentitySource::ProviderEvent,
            )),
            now,
        )
        .unwrap();
    assert_eq!(result.0, AgentStateReportFold::NoOp);
    assert!(!result.2);
    assert_eq!(replay.provider_conversation_identity(), before.as_ref());
}

#[test]
fn in_place_resume_session_start_updates_conversation_identity_after_completed_turn() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let identity = |id: &str, previous: Option<&str>| {
        let mut observation = ProviderConversationIdentityObservation::new(
            "claude",
            id,
            ProviderConversationIdentitySource::ProviderEvent,
        );
        observation.previous_conversation_id = previous.map(str::to_string);
        observation
    };
    let idle_session_start = |sequence: u64| {
        let mut report = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        );
        report.causality = Some(AgentStateReportCausality {
            sequence,
            work_id: None,
        });
        report
    };

    // Complete a turn in conversation A.
    replay
        .apply_agent_state_report_with_identity_at(
            causal(10, "turn-1", false),
            Some(identity("conversation-a", None)),
            now,
        )
        .unwrap();
    replay
        .apply_agent_state_report_with_identity_at(
            causal(20, "turn-1", true),
            Some(identity("conversation-a", None)),
            now,
        )
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    let runtime_before = replay.agent_runtime_state().cloned();
    let causality_before = replay.report_causality.clone();

    // An unannounced idle SessionStart for another conversation is still refused.
    assert_eq!(
        replay.apply_agent_state_report_with_identity_at(
            idle_session_start(25),
            Some(identity("unrelated-copy", None)),
            now,
        ),
        Err(TerminalReplayError::ProviderConversationIdentityConflict)
    );
    assert_eq!(
        replay
            .provider_conversation_identity()
            .unwrap()
            .conversation_id,
        "conversation-a"
    );

    // Claude's in-place `/resume C` fires SessionStart:resume as an idle
    // report with a newer source sequence and no work id.
    let (fold, projection, changed) = replay
        .apply_agent_state_report_with_identity_at(
            idle_session_start(30),
            Some(identity("conversation-c", Some("conversation-a"))),
            now,
        )
        .unwrap();
    assert_eq!(fold, AgentStateReportFold::NoOp);
    assert!(changed);
    assert_eq!(projection.unwrap().conversation_id, "conversation-c");
    assert_eq!(
        replay
            .provider_conversation_identity()
            .unwrap()
            .conversation_id,
        "conversation-c"
    );
    assert_eq!(replay.agent_runtime_state(), runtime_before.as_ref());
    assert_eq!(replay.report_causality, causality_before);

    // A later SessionStart:resume advances again, and an out-of-order earlier
    // one cannot roll conversation identity back.
    let (_, projection, changed) = replay
        .apply_agent_state_report_with_identity_at(
            idle_session_start(40),
            Some(identity("conversation-d", Some("conversation-c"))),
            now,
        )
        .unwrap();
    assert!(changed);
    assert_eq!(projection.unwrap().conversation_id, "conversation-d");
    let (stale_fold, stale_projection, stale_changed) = replay
        .apply_agent_state_report_with_identity_at(
            idle_session_start(35),
            Some(identity("conversation-c", Some("conversation-d"))),
            now,
        )
        .unwrap();
    assert_eq!(stale_fold, AgentStateReportFold::NoOp);
    assert!(!stale_changed);
    assert_eq!(stale_projection.unwrap().conversation_id, "conversation-d");
    assert_eq!(
        replay
            .provider_conversation_identity()
            .unwrap()
            .conversation_id,
        "conversation-d"
    );
}

#[test]
fn in_place_resume_session_start_sets_first_identity_without_acknowledging_input_or_ending_work() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let idle_session_start = |sequence: u64| {
        let mut report = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        );
        report.causality = Some(AgentStateReportCausality {
            sequence,
            work_id: None,
        });
        report
    };
    let identity = |id: &str, previous: Option<&str>| {
        let mut observation = ProviderConversationIdentityObservation::new(
            "claude",
            id,
            ProviderConversationIdentitySource::ProviderEvent,
        );
        observation.previous_conversation_id = previous.map(str::to_string);
        observation
    };

    // Initial SessionStart:startup has no transcript yet (no identity) and
    // sets ordered causality.
    replay
        .apply_agent_state_report_with_identity_at(idle_session_start(10), None, now)
        .unwrap();
    assert!(replay.provider_conversation_identity().is_none());

    // Typing `/resume C` leaves pending controller input.
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.has_pending_controller_input());

    let (fold, projection, changed) = replay
        .apply_agent_state_report_with_identity_at(
            idle_session_start(20),
            Some(identity("conversation-c", None)),
            now,
        )
        .unwrap();
    assert_eq!(fold, AgentStateReportFold::NoOp);
    assert!(changed);
    assert_eq!(projection.unwrap().conversation_id, "conversation-c");
    assert!(
        replay.has_pending_controller_input(),
        "an idle identity announcement must not acknowledge submitted input"
    );

    // While a turn is working, an idle identity announcement updates
    // conversation identity without ending the working turn.
    replay
        .apply_agent_state_report_with_identity_at(
            causal(30, "active-turn", false),
            Some(identity("conversation-c", None)),
            now,
        )
        .unwrap();
    let (fold, projection, changed) = replay
        .apply_agent_state_report_with_identity_at(
            idle_session_start(40),
            Some(identity("conversation-d", Some("conversation-c"))),
            now,
        )
        .unwrap();
    assert_eq!(fold, AgentStateReportFold::NoOp);
    assert!(changed);
    assert_eq!(projection.unwrap().conversation_id, "conversation-d");
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Working
    );
}

#[test]
fn causal_settlement_is_not_readmitted_and_duplicates_do_not_extend_it() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "current-work", false), now)
        .unwrap();
    let completed = causal(2, "current-work", true);
    replay
        .apply_agent_state_report_at(completed.clone(), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(completed.clone(), now + Duration::from_millis(200))
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_millis(300))
        .unwrap();
    assert!(replay.is_semantically_quiescent());
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
    assert_eq!(
        replay
            .apply_agent_state_report_at(completed, now + Duration::from_secs(1))
            .unwrap(),
        AgentStateReportFold::NoOp
    );
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
}

#[test]
fn new_work_supersedes_a_pending_causal_completion() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "old-work", false), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(2, "old-work", true), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(3, "new-work", false), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert!(!replay.is_semantically_quiescent());
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        0
    );
}

#[test]
fn unsequenced_work_requires_a_fresh_identified_begin_before_completion() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "old-work", false), now)
        .unwrap();
    let mut unknown = causal(2, "new-work", false);
    unknown.causality = None;
    replay.apply_agent_state_report_at(unknown, now).unwrap();
    replay
        .apply_agent_state_report_at(causal(3, "old-work", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert!(!replay.is_semantically_quiescent());
    replay
        .apply_agent_state_report_at(causal(4, "new-work", false), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(5, "new-work", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert!(replay.is_semantically_quiescent());
}

#[test]
fn first_causal_bootstrap_cannot_end_work_observed_before_it() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ),
            now,
        )
        .unwrap();
    let mut bootstrap = causal(1, "bootstrap", false);
    bootstrap.activity = AgentRuntimeActivity::Waiting;
    bootstrap.causality.as_mut().unwrap().work_id = None;
    replay.apply_agent_state_report_at(bootstrap, now).unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Working
    );
    assert!(!replay.is_semantically_quiescent());
}

fn ordered_start() -> AgentStateReportObservation {
    let mut start = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    start.causality = Some(AgentStateReportCausality {
        sequence: 1,
        work_id: None,
    });
    start
}

#[test]
fn the_first_ordered_start_settles_startup_keys_but_not_a_persons_prompt() {
    let inserted = ControllerDraftEdit::inserted;
    for (edit, enter, pending) in [
        (ControllerDraftEdit::InsertedUncounted, true, false),
        (inserted("1"), true, false),
        (inserted("mine"), false, true),
        (inserted("mine"), true, true),
    ] {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        replay
            .record_controller_draft_edit(edit, ProgramStatusRead::Unsettled)
            .unwrap();
        if enter {
            replay
                .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Unsettled)
                .unwrap();
        }
        replay
            .apply_agent_state_report_with_identity(ordered_start(), None)
            .unwrap();
        assert_eq!(replay.has_pending_controller_input(), pending);
        assert_eq!(
            replay.fresh_prompt_spent(&fresh_agent_prompt_target()),
            pending
        );
        assert!(replay.has_agent_runtime_state());
    }
}

#[test]
fn an_ordered_start_publishes_state_without_taking_a_prompt_or_its_following_draft() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let read = ProgramStatusRead::Unsettled;
    replay
        .record_controller_draft_edit(ControllerDraftEdit::inserted("/compact"), read)
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, read)
        .unwrap();
    replay
        .record_controller_draft_edit(ControllerDraftEdit::inserted("x"), read)
        .unwrap();

    let (fold, _, _) = replay
        .apply_agent_state_report_with_identity(ordered_start(), None)
        .unwrap();
    assert_eq!(applied(fold).activity, AgentRuntimeActivity::Waiting);
    assert!(replay.has_unsubmitted_controller_draft());
    assert!(replay.fresh_prompt_spent(&fresh_agent_prompt_target()));
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(1), read)
        .unwrap();
    assert!(replay.has_pending_controller_input());
    assert!(!replay.is_semantically_quiescent());

    replay
        .apply_agent_state_report(causal(2, "turn", false))
        .unwrap();
    assert!(!replay.has_pending_controller_input());
}

#[test]
fn the_first_ordered_start_settles_an_answer_across_a_process_report_or_a_new_draft() {
    use ControllerDraftEdit::{Erased, InsertedUncounted};
    let read = ProgramStatusRead::Unsettled;
    for later in [
        None,
        Some(ControllerDraftEdit::inserted("x")),
        Some(InsertedUncounted),
    ] {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        replay
            .record_controller_draft_edit(ControllerDraftEdit::inserted("1"), read)
            .unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, read)
            .unwrap();
        if let Some(edit) = later.clone() {
            replay.record_controller_draft_edit(edit, read).unwrap();
        } else {
            replay
                .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                    AgentRuntimeStateSource::ProcessLifecycle,
                ))
                .unwrap();
        }
        replay
            .apply_agent_state_report_with_identity(ordered_start(), None)
            .unwrap();
        assert_eq!(replay.has_pending_controller_input(), later.is_some());
        assert_eq!(replay.has_unsubmitted_controller_draft(), later.is_some());
        assert_eq!(
            replay.fresh_prompt_spent(&fresh_agent_prompt_target()),
            later.is_some()
        );
        if matches!(later, Some(ControllerDraftEdit::Inserted(_))) {
            replay
                .record_controller_draft_edit(Erased(1), read)
                .unwrap();
            assert!(!replay.has_pending_controller_input());
        }
    }
}

#[test]
fn a_recall_after_the_program_took_the_answer_still_protects_the_line_at_start() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    let read = ProgramStatusRead::Unsettled;
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, read)
        .unwrap();
    replay
        .ingest_output(b"\x1b]7501;state=idle:app=fixture\x07")
        .unwrap();
    assert!(!replay.has_pending_controller_input());

    replay.record_controller_input();
    replay
        .apply_agent_state_report_with_identity(ordered_start(), None)
        .unwrap();
    assert!(replay.has_unsubmitted_controller_draft());
    assert!(replay.has_pending_controller_input());
    assert!(replay.fresh_prompt_spent(&fresh_agent_prompt_target()));
}

#[test]
fn first_causal_bootstrap_cannot_acknowledge_submitted_input() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
            ),
            now,
        )
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    let mut bootstrap = causal(1, "bootstrap", false);
    bootstrap.activity = AgentRuntimeActivity::Waiting;
    bootstrap.causality.as_mut().unwrap().work_id = None;
    replay.apply_agent_state_report_at(bootstrap, now).unwrap();
    assert!(replay.has_pending_controller_input());
    assert!(!replay.is_semantically_quiescent());
}

#[test]
fn invalid_causal_report_cannot_publish_identity_or_advance_the_watermark() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "current-work", false), now)
        .unwrap();
    let before = replay.report_causality.clone();
    for report in [causal(0, "invalid-sequence", false), causal(2, "", false)] {
        assert_eq!(
            replay.apply_agent_state_report_with_identity_at(
                report,
                Some(ProviderConversationIdentityObservation::new(
                    "provider",
                    "unexpected-conversation",
                    ProviderConversationIdentitySource::ProviderEvent
                )),
                now
            ),
            Err(TerminalReplayError::InvalidAgentRuntimeState)
        );
        assert!(replay.provider_conversation_identity().is_none());
        assert_eq!(replay.report_causality, before);
    }
}

#[test]
fn late_state_failure_restores_causal_identity_and_watermark() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "current-work", false), now)
        .unwrap();
    replay.agent_runtime_state.as_mut().unwrap().revision = u64::MAX;
    let before = replay.report_causality.clone();
    let mut permission = causal(2, "current-work", false);
    permission.activity = AgentRuntimeActivity::Waiting;
    permission.attention = AgentRuntimeAttention::ApprovalRequired;
    assert_eq!(
        replay.apply_agent_state_report_with_identity_at(
            permission,
            Some(ProviderConversationIdentityObservation::new(
                "provider",
                "new-conversation",
                ProviderConversationIdentitySource::ProviderEvent
            )),
            now
        ),
        Err(TerminalReplayError::StateRevisionExhausted)
    );
    assert!(replay.provider_conversation_identity().is_none());
    assert_eq!(replay.report_causality, before);
}

/// A provider turn that fails ends without a completion (Claude's
/// StopFailure). Once ordered reports own the epoch, a plain idle report
/// cannot end the turn, so the failure carries its attention: that ends the
/// working turn without counting a completion, and the next turn clears it.
#[test]
fn a_failed_causal_turn_ends_with_its_attention_not_a_plain_idle() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let ended = |sequence, work: &str, attention| {
        let mut report = causal(sequence, work, false);
        report.activity = AgentRuntimeActivity::Waiting;
        report.attention = attention;
        report
    };
    replay
        .apply_agent_state_report_at(causal(10, "first-turn", false), now)
        .unwrap();
    assert_eq!(
        replay
            .apply_agent_state_report_at(ended(11, "first-turn", AgentRuntimeAttention::None), now)
            .unwrap(),
        AgentStateReportFold::NoOp
    );
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Working
    );
    for (sequence, work, next_work, attention) in [
        (
            12,
            "first-turn",
            "second-turn",
            AgentRuntimeAttention::Error,
        ),
        (
            14,
            "second-turn",
            "third-turn",
            AgentRuntimeAttention::InputRequired,
        ),
    ] {
        let state = applied(
            replay
                .apply_agent_state_report_at(ended(sequence, work, attention), now)
                .unwrap(),
        );
        assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
        assert_eq!(state.attention, attention);
        assert_eq!(state.turn_completed_count, 0);
        replay
            .apply_agent_state_report_at(causal(sequence + 1, next_work, false), now)
            .unwrap();
        let next = replay.agent_runtime_state().unwrap();
        assert_eq!(next.activity, AgentRuntimeActivity::Working);
        assert_eq!(next.attention, AgentRuntimeAttention::None);
    }
}

#[test]
fn a_failed_turn_admits_the_next_prompt_to_its_conversation_but_no_fresh_brief() {
    let existing = existing_conversation_prompt_target();
    let fresh = fresh_agent_prompt_target();
    let now = Instant::now();
    for (sequence, attention, admits_existing) in [
        (10, AgentRuntimeAttention::Error, true),
        (20, AgentRuntimeAttention::InputRequired, false),
        (30, AgentRuntimeAttention::ApprovalRequired, false),
    ] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        replay
            .apply_agent_state_report_at(causal(sequence, "failed-turn", false), now)
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused
        );
        let mut ended = causal(sequence + 1, "failed-turn", false);
        ended.activity = AgentRuntimeActivity::Waiting;
        ended.attention = attention;
        let ended = applied(replay.apply_agent_state_report_at(ended, now).unwrap());

        // An API error ended the turn at the provider's own prompt: a message
        // to the conversation, such as an inbox wake, continues it. A question
        // or an approval would take the prompt as its answer.
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            if admits_existing {
                AgentPromptAdmission::Eligible
            } else {
                AgentPromptAdmission::Refused
            },
            "{attention:?}"
        );
        assert_eq!(
            replay.prepare_agent_prompt(&existing),
            admits_existing.then_some(ended.revision),
            "{attention:?}"
        );
        assert_eq!(
            replay.agent_prompt_admission(&fresh),
            AgentPromptAdmission::Refused,
            "{attention:?}"
        );
        assert_eq!(replay.has_open_provider_prompt(), !admits_existing);

        // The turn that message starts clears the failure.
        replay
            .apply_agent_state_report_at(causal(sequence + 2, "next-turn", false), now)
            .unwrap();
        let next = replay.agent_runtime_state().unwrap();
        assert_eq!(next.attention, AgentRuntimeAttention::None);
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused
        );
    }
}

impl Session {
    fn compacting_since(&self) -> Option<u64> {
        self.replay
            .agent_runtime_state()
            .unwrap()
            .compacting_since_unix_ms
    }
}

fn compacting(began: bool) -> AgentStateReportObservation {
    let mut report = causal(0, "turn", false);
    report.causality.as_mut().unwrap().work_id = None;
    report.activity = AgentRuntimeActivity::Waiting;
    report.working_ttl_ms = None;
    report.compaction = Some(if began {
        AgentCompaction::Started
    } else {
        AgentCompaction::Ended
    });
    report
}

#[test]
fn manual_compaction_ends_on_cancellation_or_a_different_conversation_without_an_end_hook() {
    for escape in [false, true] {
        let mut session = Session::claude();
        let identity = |id| {
            ProviderConversationIdentityObservation::new(
                "claude",
                id,
                ProviderConversationIdentitySource::ProviderEvent,
            )
        };
        session
            .replay
            .observe_provider_conversation_identity(identity("first"))
            .unwrap();
        session
            .enter(SubmitWrite::OrdinaryEnter)
            .report(compacting(true));
        assert!(session.compacting_since().is_some());
        if escape {
            session
                .replay
                .record_controller_interrupt_request()
                .unwrap();
            assert!(!session.replay.is_stop_boundary());
            assert!(session.replay.has_pending_controller_input());
            session
                .replay
                .ingest_output_at(b"\x1b[2J", session.now)
                .unwrap();
            session.settles();
            assert!(!session.replay.is_stop_boundary());
            session.claude_screen(CANCELED);
        } else {
            let mut next = identity("second");
            next.previous_conversation_id = Some("first".into());
            let mut start = state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
            );
            start.causality = Some(AgentStateReportCausality {
                sequence: 2,
                work_id: None,
            });
            session
                .replay
                .apply_agent_state_report_with_identity_at(start, Some(next), session.now)
                .unwrap();
        }
        session.assert_at_rest_after(0);
        assert!(session.compacting_since().is_none());
    }
}

#[test]
fn compaction_survives_reattach_and_a_repeated_begin_but_never_completes_a_turn() {
    for in_turn in [false, true] {
        let mut session = Session::new();
        if in_turn {
            session.works("turn");
        } else {
            session.replay = provider_ready_for_agent_prompt().0;
        }
        session.report(compacting(true));
        let began = session.compacting_since().unwrap();
        session.report(compacting(true));
        session.now += Duration::from_secs(1800);
        session
            .replay
            .expire_agent_runtime_state(session.now)
            .unwrap();
        for profile in [
            ScreenSnapshotProfile::Full,
            ScreenSnapshotProfile::ViewportOnly,
        ] {
            let snapshot = session
                .replay
                .snapshot(profile)
                .unwrap()
                .agent_runtime_state
                .unwrap();
            assert_eq!(
                snapshot.activity,
                if in_turn {
                    AgentRuntimeActivity::Working
                } else {
                    AgentRuntimeActivity::Waiting
                }
            );
            assert_eq!(snapshot.compacting_since_unix_ms, Some(began));
        }
        assert!(!session.replay.is_semantically_quiescent());
        assert!(!session.replay.is_stop_boundary());
        // A repeated SessionStart with source compact is harmless.
        session.report(compacting(false)).report(compacting(false));
        assert_eq!(session.compacting_since(), None);
        if in_turn {
            session.assert_working_after(0);
            session.stops("turn").assert_at_rest_after(1);
        } else {
            session.assert_at_rest_after(0);
        }
    }
}

#[test]
fn a_missing_compaction_end_cannot_outlive_the_next_foreground_fact_or_its_bound() {
    for end in [
        "tool",
        "prompt",
        "approval",
        "question",
        "failure",
        "stop",
        "interrupt",
        "exit",
        "lost",
    ] {
        let mut session = Session::new();
        session.works("turn").report(compacting(true));
        assert!(session.compacting_since().is_some());
        match end {
            "tool" | "prompt" => {
                session.works(if end == "tool" { "turn" } else { "next" });
            }
            "stop" => {
                session.stops("turn");
            }
            "interrupt" => {
                session
                    .replay
                    .record_controller_interrupt_request()
                    .unwrap();
                assert!(session.compacting_since().is_some());
                session.replay.resize(18, 110).unwrap();
                session.claude_screen(CANCELED);
            }
            "exit" => {
                session
                    .replay
                    .observe_agent_runtime_state(AgentRuntimeObservation::exited())
                    .unwrap();
            }
            "lost" => {
                session
                    .replay
                    .expire_agent_runtime_state(session.now + Duration::from_secs(3600))
                    .unwrap();
            }
            _ => {
                let mut report = causal(0, "turn", false);
                report.activity = AgentRuntimeActivity::Waiting;
                report.attention = match end {
                    "approval" => AgentRuntimeAttention::ApprovalRequired,
                    "question" => AgentRuntimeAttention::InputRequired,
                    _ => AgentRuntimeAttention::Error,
                };
                session.report(report);
            }
        }
        assert_eq!(session.compacting_since(), None, "{end}");
    }
}

// Claude Code 2.1.358, successive frames recorded 400 ms apart.
const CLAUDE_FRAMES: [&str; 7] = [
    "✽ Compacting conversation… (0s)",
    "✳ Compacting conversation… (0s · ↓ 3 tokens)",
    "· Compacting conversation… (1s · ↓ 28 tokens)",
    "✻ Compacting conversation… (2s · ↓ 220 tokens)",
    "✢ Compacting conversation… (3s · ↓ 279 tokens)",
    "✶ Compacting conversation… (4s · ↓ 517 tokens)",
    // Linux draws this where macOS shows `✳`.
    "* Compacting conversation… (5s · ↓ 530 tokens)",
];

fn preparing() -> AgentStateReportObservation {
    let mut report = compacting(true);
    report.compaction = Some(AgentCompaction::Pending);
    report
}

impl Session {
    fn claude() -> Self {
        let mut s = Self::new();
        s.replay = TerminalReplay::new(fence(), 18, 110, TerminalReplayLimits::default()).unwrap();
        s.replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        s
    }

    fn screen(&mut self, line: &str) -> &mut Self {
        let rule = "─".repeat(110);
        let frame = format!(
            "\x1b[2J\x1b[H  something the river continually shapes, and its form reflects the accumulated decisions of water moving\r\n  downhill over thousands of years.\r\n\r\n✻ Worked for 13s · done 8:13 PM\r\n\r\n❯ /compact\r\n\r\n{line}\r\n  ⎿ \u{a0}Tip: Run /doctor prompt-audit to tune CLAUDE.md and skills for Haiku 5.5\r\n\r\n{rule}\r\n❯\u{a0}\r\n{rule}\r\n  ⏵⏵ auto mode on (shift+tab to cycle) · esc to interrupt"
        );
        self.now += Duration::from_millis(400);
        self.replay
            .ingest_output_at(frame.as_bytes(), self.now)
            .unwrap();
        self.settles()
    }
}

// Claude Code 2.1.358, recorded at 110 and 45 columns.
const WRAPPED_TIP: &str = "❯ And once more, please.
✽ Compacting conversation… (4s · ↓ 412 tokens)
  ⎿  Tip: Create skills by adding .md files to .claude/skills/ in your project or ~/.claude/skills/ for skills
     that work in any project
──────────────────────────────────────────────────────────────────────────────────────────────────────────────
❯
──────────────────────────────────────────────────────────────────────────────────────────────────────────────
  ⏵⏵ auto mode on (shift+tab to cycle) · esc to interrupt                                  auto-compact next";
const QUEUED_NOTICE: &str = "❯ /compact
❯ And which word came first?
  ⎿  Queued · ctrl+x ctrl+s to send now
✻ Compacting conversation… (3s · ↓ 126 tokens)
  You've used 90% of your weekly limit · resets Jan 2, 2027 at 9am · /usage-credits to keep us…
──────────────────────────────────────────────────────────────────────────────────────────────────────────────
❯ Press up to edit queued messages
──────────────────────────────────────────────────────────────────────────────────────────────────────────────
  ⏵⏵ auto mode on (shift+tab to cycle) · esc to interrupt";
const QUEUED_NARROW: &str = "❯ /compact
❯ And which word came first?
  ⎿  Queued · ctrl+x ctrl+s to send now
✻ Compacting conversation… (4s)
─────────────────────────────────────────────
❯ Press up to edit queued messages
─────────────────────────────────────────────
  ⏵⏵ auto mode on · esc to interrupt";
const CANCELED: &str = "❯ /compact
  ⎿  Compaction canceled.
  You've used 90% of your weekly limit · resets Jan 2, 2027 at 9am · /usage-credits to keep us…
──────────────────────────────────────────────────────────────────────────────────────────────────────────────
❯";
const IDEATING: &str = "❯ /compact
  ⎿  Compacted (ctrl+o to see full summary)
❯ And which word came first?
✻ Ideating…
─────────────────────────────────────────────
❯";

impl Session {
    fn claude_screen(&mut self, screen: &str) -> &mut Self {
        let frame = format!("\x1b[2J\x1b[H{}", screen.replace('\n', "\r\n"));
        self.replay
            .ingest_output_at(frame.as_bytes(), self.now)
            .unwrap();
        self.replay.expire_agent_runtime_state(self.now).unwrap();
        self
    }
}

#[test]
fn compaction_stays_above_tips_notices_and_tasks_until_a_new_status() {
    let tasks = QUEUED_NARROW.replace(
        "(4s)",
        "(4s)\n  2 tasks\n  ◼ Read the file\n  ◻ Write tests",
    );
    for (width, screen) in [
        (110, WRAPPED_TIP),
        (110, QUEUED_NOTICE),
        (45, tasks.as_str()),
        (45, QUEUED_NARROW),
    ] {
        let mut s = Session::claude();
        s.replay.resize(18, width).unwrap();
        s.report(preparing()).claude_screen(screen);
        let began = s.compacting_since().expect(screen);
        s.claude_screen(screen).settles();
        assert_eq!(s.compacting_since(), Some(began));
        assert!(!s.replay.is_stop_boundary());
        s.claude_screen(IDEATING);
        assert_eq!(s.compacting_since(), Some(began));
        s.settles().assert_at_rest_after(0);
        assert!(s.replay.is_stop_boundary());
    }
}

#[test]
fn compaction_beyond_twenty_rows_is_inconclusive_in_both_directions() {
    let mut s = Session::claude();
    s.replay.resize(30, 110).unwrap();
    let buried = WRAPPED_TIP.replace("     that work in any project", &"  task\n".repeat(20));
    s.report(preparing()).claude_screen(&buried);
    assert_eq!(s.compacting_since(), None);
    s.claude_screen(WRAPPED_TIP);
    let began = s.compacting_since().unwrap();
    s.claude_screen(&buried).settles().settles();
    assert_eq!(s.compacting_since(), Some(began));
    assert!(!s.replay.is_stop_boundary());
}

#[test]
fn manual_compaction_ends_before_the_queued_prompt_starts_its_only_turn() {
    let mut s = Session::claude();
    s.enter(SubmitWrite::OrdinaryEnter).report(compacting(true));
    let start = s.now;
    let began = s.compacting_since().unwrap();
    s.screen(CLAUDE_FRAMES[0]);
    s.now = start + Duration::from_secs(3);
    s.enter(SubmitWrite::Admitted)
        .claude_screen(QUEUED_NOTICE)
        .settles();
    assert_eq!(s.compacting_since(), Some(began));
    assert!(!s.replay.is_stop_boundary());
    // SessionStart(compact) is the subscribed end. A second end is idempotent.
    s.now = start + Duration::from_secs(6);
    s.report_now(compacting(false));
    assert_eq!(s.compacting_since(), None);
    s.now = start + Duration::from_secs(7);
    s.report_now(compacting(false));
    assert_eq!(s.compacting_since(), None);
    assert_eq!(
        s.replay.agent_runtime_state().unwrap().turn_completed_count,
        0
    );
    s.works("queued").assert_working_after(0);
    s.stops("queued").assert_at_rest_after(1);
}

#[test]
fn automatic_compaction_ends_inside_the_turn_before_stop() {
    let mut s = Session::claude();
    s.works("turn").report_now(preparing());
    let start = s.now;
    s.now = start + Duration::from_secs(4);
    s.claude_screen(WRAPPED_TIP);
    assert!(s.compacting_since().is_some());
    s.now = start + Duration::from_millis(5600);
    s.report_now(compacting(false))
        .report_now(compacting(false));
    assert_eq!(s.compacting_since(), None);
    s.assert_working_after(0);
    s.now = start + Duration::from_millis(7300);
    s.report_now(causal(0, "turn", true))
        .settles()
        .assert_at_rest_after(1);
}

#[test]
fn stop_discards_an_unseen_compaction_after_background_preparation() {
    let mut s = Session::claude();
    s.works("turn").report_now(preparing());
    let start = s.now;
    s.settles();
    assert_eq!(s.compacting_since(), None);
    s.now = start + Duration::from_millis(1400);
    s.report_now(causal(0, "turn", true))
        .settles()
        .assert_at_rest_after(1);
    s.claude_screen(WRAPPED_TIP);
    assert_eq!(s.compacting_since(), None);
}

#[test]
fn compaction_protects_the_submit_and_restarts_idle_time_only_at_the_end() {
    for manual in [true, false] {
        let mut s = Session::claude();
        if manual {
            s.enter(SubmitWrite::OrdinaryEnter).report(compacting(true));
            assert!(s.replay.has_pending_controller_input());
        } else {
            s.report(preparing());
            assert!(s.replay.is_semantically_quiescent());
        }
        s.screen(CLAUDE_FRAMES[2]);
        assert!(s.compacting_since().is_some());
        assert!(!s.replay.is_semantically_quiescent());
        assert!(!s.replay.is_stop_boundary());
        assert_eq!(s.replay.semantic_idle_ms_at(s.now), None);
        assert_eq!(s.replay.has_pending_controller_input(), manual);
        s.report(compacting(false));
        s.assert_at_rest_after(0);
        assert!(s.replay.is_stop_boundary());
        assert_eq!(s.replay.semantic_idle_ms_at(s.now), Some(0));
    }
}

#[test]
fn automatic_compaction_waits_through_tools_for_the_live_claude_line() {
    for frame in CLAUDE_FRAMES
        .into_iter()
        .chain(["✽ Compacting conversation…"])
    {
        let mut s = Session::claude();
        s.works("turn")
            .report(preparing())
            .works("turn")
            .subagent_works("turn");
        s.now += Duration::from_secs(12);
        s.settles();
        assert_eq!(s.compacting_since(), None);
        s.screen(frame);
        assert!(s.compacting_since().is_some(), "{frame}");
        s.assert_working_after(0);
        s.works("turn");
        assert_eq!(s.compacting_since(), None);
        s.stops("turn").assert_at_rest_after(1);
    }
}

#[test]
fn a_quotation_file_or_bullet_cannot_confirm_compaction() {
    for line in [
        "❯ quote ✻ Compacting conversation…",
        "> ✻ Compacting conversation…",
        " ✻ Compacting conversation…",
        // Claude indents its own text, so a list item never starts at the edge,
        // where Linux draws the status line with the same `*`.
        "  * Compacting conversation…",
        "● * Compacting conversation…",
        "✻ Compacting conversation... (1s)",
        "✻ Compacting conversation… in a file",
        "✻ Compacting conversation…\r\nanother file line\r\nmore output\r\nand another line",
    ] {
        let mut s = Session::claude();
        s.works("turn").report(preparing()).screen(line);
        assert_eq!(s.compacting_since(), None, "{line}");
    }
}

#[test]
fn pending_compaction_ends_at_a_turn_or_session_boundary_or_the_bound() {
    for event in ["end", "stop", "session", "prompt", "lost"] {
        let mut s = Session::claude();
        s.works("turn").report(preparing());
        match event {
            "end" => {
                s.report(compacting(false));
            }
            "stop" => {
                s.stops("turn").assert_at_rest_after(1);
            }
            "session" => {
                let mut start = compacting(false);
                start.compaction = None;
                s.report(start);
            }
            "prompt" => {
                s.works("next");
            }
            _ => {
                s.now += Duration::from_secs(45 * 60);
            }
        }
        s.screen(CLAUDE_FRAMES[0]);
        assert_eq!(s.compacting_since(), None, "{event}");
    }
}

#[test]
fn compaction_survives_a_message_a_partial_draw_and_an_unconfirmed_escape() {
    let mut s = Session::claude();
    s.works("turn").report(preparing()).screen(CLAUDE_FRAMES[0]);
    let began = s.compacting_since().unwrap();
    s.enter(SubmitWrite::Admitted);
    assert_eq!(s.compacting_since(), Some(began));
    s.replay.record_controller_interrupt_request().unwrap();
    assert_eq!(s.compacting_since(), Some(began));
    s.settles();
    assert_eq!(s.compacting_since(), Some(began));
    s.replay.ingest_output_at(b"\x1b[2J", s.now).unwrap();
    s.settles().settles();
    assert!(s.compacting_since().is_some());
    s.screen("");
    assert!(s.compacting_since().is_some());
    s.screen(CLAUDE_FRAMES[1]);
    s.screen("  ⎿  Compacted (ctrl+o to see full summary)");
    assert!(s.compacting_since().is_some());
    s.settles();
    assert_eq!(s.compacting_since(), None);
    s.assert_working_after(0);
}

#[test]
fn a_new_report_of_rest_after_manual_compaction_clears_the_line_without_a_turn() {
    let mut s = Session::new();
    s.replay = provider_ready_for_agent_prompt().0;
    s.program("working").report(compacting(true));
    assert!(s.compacting_since().is_some());
    s.program("idle").settles().assert_at_rest_after(0);
    assert_eq!(s.compacting_since(), None);
}

#[test]
fn quiet_time_never_follows_a_superseded_turn() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let start = Instant::now();
    replay
        .apply_agent_state_report_at(causal(1, "old-work", false), start)
        .unwrap();
    for seconds in (0..=3600).step_by(4) {
        let now = start + Duration::from_secs(seconds);
        super::agent_progress::sample(&mut replay, now, 0, 3);
        replay.expire_agent_runtime_state(now).unwrap();
    }
    let now = start + Duration::from_secs(3600);
    replay
        .apply_agent_state_report_at(causal(2, "old-work", false), now)
        .unwrap();
    assert!(
        replay
            .agent_runtime_state()
            .unwrap()
            .quiet_since_unix_ms
            .is_some()
    );
    replay
        .apply_agent_state_report_at(causal(3, "new-work", false), now)
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().quiet_since_unix_ms,
        None
    );
    let next = now + Duration::from_secs(4);
    super::agent_progress::sample(&mut replay, next, 0, 3);
    replay.expire_agent_runtime_state(next).unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().quiet_since_unix_ms,
        None
    );
}
