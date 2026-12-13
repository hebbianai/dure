use super::super::terminal_dialog::TERMINAL_DIALOG_GRACE;
use super::*;
use crate::local_protocol::{AgentStartupGate, AgentStateReportCausality, AgentTurnFailure};

fn report(
    sequence: u64,
    activity: AgentRuntimeActivity,
    background_work: bool,
) -> AgentStateReportObservation {
    let mut report = state_report(activity, AgentRuntimeAttention::None, false);
    report.background_work = background_work;
    report.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
    report.causality = Some(AgentStateReportCausality {
        sequence,
        work_id: Some("parent-turn".into()),
    });
    report
}

#[test]
fn a_turn_that_ended_with_background_work_admits_prompts_but_stays_busy() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let target = existing_conversation_prompt_target();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(report(1, AgentRuntimeActivity::Working, false), now)
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );

    let ended = applied(
        replay
            .apply_agent_state_report_at(report(2, AgentRuntimeActivity::Waiting, true), now)
            .unwrap(),
    );
    assert_eq!(ended.activity, AgentRuntimeActivity::Working);
    assert!(ended.background_work);
    assert!(!ended.is_semantically_quiescent());
    assert!(!replay.is_semantically_quiescent());
    assert_eq!(replay.semantic_idle_ms_at(now), None);
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
    assert_eq!(replay.prepare_agent_prompt(&target), Some(ended.revision));

    // Silence neither revokes the ready prompt nor releases background work.
    let lease = Duration::from_millis(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
    assert!(
        replay
            .expire_agent_runtime_state(now + lease)
            .unwrap()
            .is_none()
    );
    assert_eq!(replay.agent_runtime_state(), Some(&ended));

    // A tool call inside background work keeps the ended turn ready.
    assert_eq!(
        replay
            .apply_agent_state_report_at(report(3, AgentRuntimeActivity::Working, true), now)
            .unwrap(),
        AgentStateReportFold::NoOp
    );
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );

    // A new foreground turn ends readiness, and background work observed
    // during it cannot restore readiness.
    let resumed = applied(
        replay
            .apply_agent_state_report_at(report(4, AgentRuntimeActivity::Working, false), now)
            .unwrap(),
    );
    assert!(!resumed.background_work);
    replay
        .apply_agent_state_report_at(report(5, AgentRuntimeActivity::Working, true), now)
        .unwrap();
    assert!(!replay.agent_runtime_state().unwrap().background_work);
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
}

#[test]
fn background_work_cannot_grant_readiness_after_attention_or_survive_completion() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let target = existing_conversation_prompt_target();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(report(1, AgentRuntimeActivity::Waiting, true), now)
        .unwrap();
    let mut approval = report(2, AgentRuntimeActivity::Waiting, false);
    approval.attention = AgentRuntimeAttention::ApprovalRequired;
    approval.working_ttl_ms = None;
    assert!(!applied(replay.apply_agent_state_report_at(approval, now).unwrap()).background_work);
    let resumed = applied(
        replay
            .apply_agent_state_report_at(report(3, AgentRuntimeActivity::Working, true), now)
            .unwrap(),
    );
    assert_eq!(resumed.activity, AgentRuntimeActivity::Working);
    assert_eq!(resumed.attention, AgentRuntimeAttention::None);
    assert!(!resumed.background_work);
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );

    let mut invalid = report(4, AgentRuntimeActivity::Waiting, true);
    invalid.attention = AgentRuntimeAttention::ApprovalRequired;
    assert_eq!(
        replay.apply_agent_state_report_at(invalid, now),
        Err(TerminalReplayError::InvalidAgentRuntimeState)
    );

    replay
        .apply_agent_state_report_at(report(5, AgentRuntimeActivity::Waiting, true), now)
        .unwrap();
    let mut completed = report(6, AgentRuntimeActivity::Waiting, false);
    completed.turn_completed = true;
    completed.turn_completion_id = Some("parent-turn".into());
    completed.working_ttl_ms = None;
    replay.apply_agent_state_report_at(completed, now).unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    let settled = replay.agent_runtime_state().unwrap();
    assert_eq!(settled.activity, AgentRuntimeActivity::Waiting);
    assert!(!settled.background_work);
    assert!(replay.is_semantically_quiescent());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
}

/// What the provider reports when its turn ended on `failure`, after report 1.
fn failed_turn(failure: Option<AgentTurnFailure>) -> AgentStateReportObservation {
    let mut failed = report(2, AgentRuntimeActivity::Waiting, false);
    failed.attention = AgentRuntimeAttention::Error;
    failed.turn_failure = failure;
    failed
}

/// A usage or rate limit, or an expired sign-in, stops the foreground on its
/// login until someone acts, and work on that login cannot go on either.
/// Background work it left running goes on reporting beside it: a
/// subagent's tool call, or a stop that leaves tasks running, keeps the
/// episode with its identity, its cause and its gate, so the session still
/// reads as stopped there and recovery can act on it. The next foreground
/// turn ends the episode.
#[test]
fn background_work_leaves_a_limit_or_a_sign_in_standing() {
    let mut signed_out = report(2, AgentRuntimeActivity::Waiting, false);
    signed_out.attention = AgentRuntimeAttention::InputRequired;
    signed_out.startup_gate = Some(AgentStartupGate::Login);
    for mut stopped_at in [
        failed_turn(Some(AgentTurnFailure::RateLimit)),
        failed_turn(Some(AgentTurnFailure::UsageLimit)),
        signed_out,
    ] {
        stopped_at.working_ttl_ms = None;
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(report(1, AgentRuntimeActivity::Working, false), now)
            .unwrap();
        let stopped = applied(replay.apply_agent_state_report_at(stopped_at, now).unwrap());
        assert!(stopped.attention_id.is_some());
        assert!(replay.is_stop_boundary(), "{stopped:?}");

        // A subagent's tool call, then a stop that leaves it running.
        for (sequence, activity) in [
            (3, AgentRuntimeActivity::Working),
            (4, AgentRuntimeActivity::Waiting),
        ] {
            assert_eq!(
                replay
                    .apply_agent_state_report_at(report(sequence, activity, true), now)
                    .unwrap(),
                AgentStateReportFold::NoOp,
                "{activity:?} beside {stopped:?}"
            );
            assert_eq!(replay.agent_runtime_state(), Some(&stopped));
            assert!(replay.is_stop_boundary(), "{activity:?} beside {stopped:?}");
        }
        assert!(
            replay
                .expire_agent_runtime_state(now + Duration::from_secs(60))
                .unwrap()
                .is_none()
        );
        assert_eq!(replay.agent_runtime_state(), Some(&stopped));

        let resumed = applied(
            replay
                .apply_agent_state_report_at(report(5, AgentRuntimeActivity::Working, false), now)
                .unwrap(),
        );
        assert_eq!(resumed.attention, AgentRuntimeAttention::None);
        assert_eq!(resumed.attention_id, None);
        assert_eq!(resumed.turn_failure, None);
        assert_eq!(resumed.startup_gate, None);
        assert!(!replay.is_stop_boundary());
    }
}

/// Any other failed turn, such as a server error, leaves its login usable,
/// so the subagent it left running is real work: its tool call reads as
/// working, and the session is no stop boundary, so a switch that would end
/// that work is refused as busy.
#[test]
fn background_work_after_another_failure_keeps_the_session_busy() {
    for failure in [Some(AgentTurnFailure::ProviderError), None] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(report(1, AgentRuntimeActivity::Working, false), now)
            .unwrap();
        replay
            .apply_agent_state_report_at(failed_turn(failure), now)
            .unwrap();
        assert!(replay.is_stop_boundary(), "{failure:?}");

        let working = applied(
            replay
                .apply_agent_state_report_at(report(3, AgentRuntimeActivity::Working, true), now)
                .unwrap(),
        );
        assert_eq!(
            working.activity,
            AgentRuntimeActivity::Working,
            "{failure:?}"
        );
        assert_eq!(
            working.attention,
            AgentRuntimeAttention::None,
            "{failure:?}"
        );
        assert!(!replay.is_stop_boundary(), "{failure:?}");
    }
}

/// A turn left work running or scheduled, and a later one stopped at the
/// sign-in. Signing in moves past that gate without a turn's end, so the
/// work the earlier turn left stands: the session is busy, and once the
/// person closed the confirmation its prompt takes input (#1714).
#[test]
fn signing_in_leaves_the_work_an_earlier_turn_left() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    let mut signed_out = report(4, AgentRuntimeActivity::Waiting, false);
    signed_out.attention = AgentRuntimeAttention::InputRequired;
    signed_out.startup_gate = Some(AgentStartupGate::Login);
    let mut signed_in = report(5, AgentRuntimeActivity::Waiting, false);
    signed_in.resolved_startup_gate = Some(AgentStartupGate::Login);
    for mut reported in [
        report(1, AgentRuntimeActivity::Working, false),
        report(2, AgentRuntimeActivity::Waiting, true),
        report(3, AgentRuntimeActivity::Working, false),
        signed_out,
        signed_in,
    ] {
        if reported.activity == AgentRuntimeActivity::Waiting && !reported.background_work {
            reported.working_ttl_ms = None;
        }
        replay.apply_agent_state_report_at(reported, now).unwrap();
    }
    assert_eq!(replay.agent_startup_gate(), None);
    assert!(!replay.is_semantically_quiescent());

    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    let answered = Instant::now();
    replay.expire_agent_runtime_state(answered).unwrap();
    replay
        .expire_agent_runtime_state(answered + TERMINAL_DIALOG_GRACE)
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.attention, state.background_work),
        (
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            true
        )
    );
    assert!(!replay.is_semantically_quiescent());
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Eligible
    );
}
