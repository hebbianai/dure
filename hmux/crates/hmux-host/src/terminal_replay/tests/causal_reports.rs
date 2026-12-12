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

/// A turn a sender's prompts were queued into, as Claude Code reports them:
/// it runs UserPromptSubmit with the running turn's identity the moment it
/// queues each one.
fn turn_with_queued_prompts(prompts: u64, now: Instant) -> TerminalReplay {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(causal(1, "turn", false), now)
        .unwrap();
    for prompt in 0..prompts {
        replay
            .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report_at(causal(2 + prompt, "turn", false), now)
            .unwrap();
        assert!(!replay.has_pending_controller_input());
    }
    replay
}

/// Applies `report` at `now` and lets a completion in it settle.
fn settle(replay: &mut TerminalReplay, report: AgentStateReportObservation, now: Instant) -> u64 {
    replay.apply_agent_state_report_at(report, now).unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    replay.agent_runtime_state().unwrap().turn_completed_count
}

/// Prompts no tool step took up run as a turn of their own once the running
/// turn ends. Claude Code reports no begin for that turn, only its end, under
/// an identity the Host never saw.
#[test]
fn the_end_of_a_turn_that_runs_queued_prompts_counts_without_a_begin() {
    for prompts in [1, 3] {
        let now = Instant::now();
        let mut replay = turn_with_queued_prompts(prompts, now);
        assert_eq!(settle(&mut replay, causal(10, "turn", true), now), 1);
        let later = now + Duration::from_secs(2);
        assert_eq!(
            settle(&mut replay, causal(11, "queued-turn", true), later),
            2,
            "{prompts} queued"
        );
        assert!(replay.is_semantically_quiescent());
        // Delivered again, it is the same end.
        assert_eq!(
            settle(&mut replay, causal(12, "queued-turn", true), later),
            2
        );
    }
}

/// Only prompts queued into a turn that has ended explain such an end. Any
/// other completion the Host saw no begin for stays obsolete.
#[test]
fn an_unseen_completion_counts_only_after_a_turn_with_queued_prompts_ended() {
    let now = Instant::now();
    let later = now + Duration::from_secs(2);

    // Nothing was queued.
    let mut replay = turn_with_queued_prompts(0, now);
    assert_eq!(settle(&mut replay, causal(10, "turn", true), now), 1);
    assert_eq!(settle(&mut replay, causal(11, "unseen", true), later), 1);

    // The turn the prompt was queued into still runs.
    let mut replay = turn_with_queued_prompts(1, now);
    assert_eq!(settle(&mut replay, causal(10, "unseen", true), now), 0);
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Working
    );

    // It waits on an approval, which is not its end.
    let mut replay = turn_with_queued_prompts(1, now);
    let mut approval = causal(10, "turn", false);
    approval.activity = AgentRuntimeActivity::Waiting;
    approval.attention = AgentRuntimeAttention::ApprovalRequired;
    replay.apply_agent_state_report_at(approval, now).unwrap();
    assert_eq!(settle(&mut replay, causal(11, "unseen", true), now), 0);
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention,
        AgentRuntimeAttention::ApprovalRequired
    );

    // A later turn began: the queued prompts were taken up before it.
    let mut replay = turn_with_queued_prompts(1, now);
    assert_eq!(settle(&mut replay, causal(10, "turn", true), now), 1);
    replay
        .apply_agent_state_report_at(causal(11, "next-turn", false), later)
        .unwrap();
    assert_eq!(settle(&mut replay, causal(12, "next-turn", true), later), 2);
    let last = later + Duration::from_secs(2);
    assert_eq!(settle(&mut replay, causal(13, "unseen", true), last), 2);
}

/// The person's Enter during the turn takes up no queued prompt, whether it
/// answered a dialog or opened something no report tells of, such as
/// `/model`. Nor does the end of the turn the Enter landed in, which stays
/// uncounted: a turn of the Enter's own could still follow.
#[test]
fn an_enter_during_the_turn_keeps_prompts_queued() {
    let now = Instant::now();
    let later = now + Duration::from_secs(2);

    let mut replay = turn_with_queued_prompts(1, now);
    replay
        .ingest_output(b"\x1b]7501;state=blocked:app=claude-code\x07")
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .ingest_output(b"\x1b]7501;state=working:app=claude-code\x07")
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(9, "turn", false), now)
        .unwrap();
    assert_eq!(settle(&mut replay, causal(10, "turn", true), now), 1);
    assert_eq!(
        settle(&mut replay, causal(11, "queued-turn", true), later),
        2
    );

    let mut replay = turn_with_queued_prompts(1, now);
    replay
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(settle(&mut replay, causal(10, "turn", true), now), 0);
    // The turn stopping again is not the one that runs the prompt.
    assert_eq!(settle(&mut replay, causal(11, "turn", true), now), 0);
    assert_eq!(
        settle(&mut replay, causal(12, "queued-turn", true), later),
        1
    );
    assert!(replay.has_pending_controller_input());
}

/// A prompt sent while the turn of the one before it runs is queued into that
/// turn, whose identity its own report is the first to name.
#[test]
fn each_prompt_queued_into_the_turn_of_the_last_one_counts_its_own_end() {
    let mut now = Instant::now();
    let mut replay = turn_with_queued_prompts(1, now);
    assert_eq!(settle(&mut replay, causal(10, "turn", true), now), 1);
    let mut sequence = 10;
    for (ended, turn) in (2..).zip(["second-turn", "third-turn"]) {
        now += Duration::from_secs(2);
        replay
            .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report_at(causal(sequence + 1, turn, false), now)
            .unwrap();
        assert!(!replay.has_pending_controller_input());
        assert_eq!(
            settle(&mut replay, causal(sequence + 2, turn, true), now),
            ended
        );
        sequence += 2;
    }
    now += Duration::from_secs(2);
    assert_eq!(settle(&mut replay, causal(20, "last-turn", true), now), 4);
    assert!(replay.is_semantically_quiescent());
}

/// Claude Code still queues into a turn whose Stop hooks run: the turn's end
/// was counted, and the report of the prompt names that turn again.
#[test]
fn a_prompt_queued_while_the_turns_stop_hooks_run_ends_with_its_own_turn() {
    let now = Instant::now();
    let mut replay = turn_with_queued_prompts(0, now);
    assert_eq!(settle(&mut replay, causal(10, "turn", true), now), 1);
    let later = now + Duration::from_secs(2);
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .apply_agent_state_report_at(causal(11, "turn", false), later)
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Working
    );
    assert_eq!(
        settle(&mut replay, causal(12, "queued-turn", true), later),
        2
    );
    assert!(replay.is_semantically_quiescent());
}

/// The end of a turn the Host saw no begin for acknowledges no input: the
/// prompts it ran were acknowledged as they were queued, and nothing says the
/// provider read what was submitted since. A subagent's report, which names
/// the ended turn, changes neither.
#[test]
fn the_end_of_a_queued_turn_never_acknowledges_later_input() {
    for background in [false, true] {
        let now = Instant::now();
        let later = now + Duration::from_secs(2);
        let mut replay = turn_with_queued_prompts(1, now);
        let working_on = |sequence: u64, activity: AgentRuntimeActivity| {
            let mut report = causal(sequence, "turn", false);
            report.activity = activity;
            report.background_work = true;
            report
        };
        if background {
            let ended = working_on(10, AgentRuntimeActivity::Waiting);
            replay.apply_agent_state_report_at(ended, now).unwrap();
        } else {
            settle(&mut replay, causal(10, "turn", true), now);
        }
        let before = replay.agent_runtime_state().unwrap().turn_completed_count;
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        if background {
            let subagent = working_on(11, AgentRuntimeActivity::Working);
            replay.apply_agent_state_report_at(subagent, later).unwrap();
        }
        assert_eq!(
            settle(&mut replay, causal(12, "queued-turn", true), later),
            before + 1,
            "background: {background}"
        );
        assert!(replay.has_pending_controller_input());
        assert!(!replay.is_semantically_quiescent());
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
