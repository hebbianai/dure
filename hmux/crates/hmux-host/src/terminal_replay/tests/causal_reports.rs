use super::*;
use crate::local_protocol::AgentStateReportCausality;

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

    fn report(&mut self, mut report: AgentStateReportObservation) -> &mut Self {
        self.sequence += 1;
        report.causality.as_mut().unwrap().sequence = self.sequence;
        self.now += Duration::from_millis(300);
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
