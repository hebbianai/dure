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
