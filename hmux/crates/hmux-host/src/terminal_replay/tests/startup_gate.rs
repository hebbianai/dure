use super::*;
use crate::local_protocol::{
    AgentApprovalChoice, AgentApprovalRequest, AgentStartupGate, AgentStateReportCausality,
    AgentTurnFailure,
};

/// What a provider adapter reports when it read a signed-out account before
/// any conversation: the provider waits for a person at its sign-in screen.
fn sign_in_report() -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    report.startup_gate = Some(AgentStartupGate::Login);
    report
}

/// The Host keeps a reported sign-in gate exactly as long as the attention
/// it arrived with, so a provider that exits from that screen leaves a typed
/// cause. Nothing here reads terminal output.
#[test]
fn a_reported_sign_in_gate_lasts_for_its_attention_episode() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let projection = applied(
        replay
            .apply_agent_state_report_at(sign_in_report(), now)
            .unwrap(),
    );
    assert_eq!(projection.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(replay.agent_startup_gate(), Some(AgentStartupGate::Login));

    // A waiting report without attention keeps the episode, and the gate.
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
    assert_eq!(replay.agent_startup_gate(), Some(AgentStartupGate::Login));

    // Work after sign-in ends both.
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
    assert_eq!(replay.agent_startup_gate(), None);
}

#[test]
fn another_attention_without_the_gate_ends_it() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sign_in_report(), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::ApprovalRequired,
                false,
            ),
            now,
        )
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), None);
}

/// Choosing a sign-in method at the screen is input, not evidence that the
/// account signed in; the gate stays until the provider reports otherwise.
#[test]
fn input_at_the_sign_in_screen_keeps_the_gate() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(sign_in_report(), Instant::now())
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), Some(AgentStartupGate::Login));
}

/// Observers read the gate from the published projection, beside the input
/// request it arrived with, so they can tell a signed-out provider from one
/// that asked a question.
#[test]
fn the_gate_is_projected_beside_its_input_request() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let signed_out = applied(
        replay
            .apply_agent_state_report_at(sign_in_report(), now)
            .unwrap(),
    );
    assert_eq!(signed_out.startup_gate, Some(AgentStartupGate::Login));
    assert!(signed_out.is_settled_startup_gate());

    // A question in a later turn is a new input request without the gate.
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
    let question = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::InputRequired,
                    false,
                ),
                now,
            )
            .unwrap(),
    );
    assert_eq!(question.startup_gate, None);
    assert_ne!(question.attention_id, signed_out.attention_id);
}

/// A provider stopped at an expired sign-in runs nothing until a person
/// signs in, so a fenced managed stop that preserves its conversation, such
/// as an account switch, loses no work. It is never idle time.
#[test]
fn a_settled_sign_in_gate_is_a_stop_boundary_but_never_idle() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sign_in_report(), now)
        .unwrap();
    assert!(replay.is_stop_boundary());
    assert!(!replay.is_semantically_quiescent());
    assert_eq!(
        replay.semantic_idle_ms_at(now + Duration::from_secs(60)),
        None
    );
}

/// A question is answered by a person, never by a stop.
#[test]
fn an_input_request_without_a_gate_is_not_a_stop_boundary() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::InputRequired,
                false,
            ),
            Instant::now(),
        )
        .unwrap();
    assert!(!replay.is_stop_boundary());
}

/// A person typing at the sign-in prompt (for example `/login`) is signing
/// in there, so the gate no longer admits an automatic stop.
#[test]
fn key_input_at_the_gate_keeps_the_session() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(sign_in_report(), Instant::now())
        .unwrap();
    replay.record_controller_key_input();
    assert!(!replay.is_stop_boundary());
}

/// What Claude's hook sends, in source order: the hook numbers every event
/// and names the turn it belongs to when Claude does.
fn sequenced(
    mut report: AgentStateReportObservation,
    sequence: u64,
    work_id: Option<&str>,
) -> AgentStateReportObservation {
    report.causality = Some(AgentStateReportCausality {
        sequence,
        work_id: work_id.map(str::to_string),
    });
    report
}

/// Claude Code's `auth_success` notification: idle, naming the gate passed.
fn signed_in_report() -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    report.resolved_startup_gate = Some(AgentStartupGate::Login);
    report
}

/// A sign-in that succeeded ends the gate's episode without a turn: the
/// agent is idle again, so the prompts held while it was signed out can be
/// written. The reports arrive as the hook sends them, the gate on its
/// failed turn's StopFailure and the sign-in on a later event; ordered
/// evidence already owns the epoch, yet the newer resolution applies.
#[test]
fn a_resolved_sign_in_ends_its_episode_and_the_agent_is_idle_again() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sequenced(sign_in_report(), 4, Some("prompt-0001")), now)
        .unwrap();
    // A plain idle notification keeps the episode, as any provider's does.
    replay
        .apply_agent_state_report_at(
            sequenced(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::None,
                    false,
                ),
                5,
                None,
            ),
            now,
        )
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), Some(AgentStartupGate::Login));

    let projection = applied(
        replay
            .apply_agent_state_report_at(sequenced(signed_in_report(), 6, None), now)
            .unwrap(),
    );
    assert_eq!(projection.attention, AgentRuntimeAttention::None);
    assert_eq!(projection.attention_id, None);
    assert_eq!(projection.startup_gate, None);
    assert_eq!(replay.agent_startup_gate(), None);
    assert!(replay.is_semantically_quiescent());

    // A replayed or reordered copy is no newer than what the Host has seen.
    replay
        .apply_agent_state_report_at(sequenced(sign_in_report(), 6, Some("prompt-0001")), now)
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), None);
}

/// A sign-in resolves only the gate: an approval, a question or an error
/// raised in its place outlives it, with its request or failure, as a plain
/// idle report would leave it.
#[test]
fn a_resolved_sign_in_leaves_any_other_attention_in_place() {
    let now = Instant::now();
    let mut approval = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    );
    approval.approval_request = Some(AgentApprovalRequest {
        tool_name: "Bash".into(),
        summary: "rm -rf build".into(),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
    });
    let mut failure = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::Error,
        false,
    );
    failure.turn_failure = Some(AgentTurnFailure::ProviderError);
    let question = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    for raised in [approval, failure, question] {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        let before = applied(
            replay
                .apply_agent_state_report_at(sequenced(raised, 1, Some("prompt-0001")), now)
                .unwrap(),
        );
        let after = replay
            .apply_agent_state_report_at(sequenced(signed_in_report(), 2, None), now)
            .unwrap();
        assert!(
            matches!(after, AgentStateReportFold::NoOp),
            "a resolution with no gate current changed {before:?}: {after:?}"
        );
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.attention, before.attention);
        assert_eq!(state.attention_id, before.attention_id);
        assert_eq!(state.approval_request, before.approval_request);
        assert_eq!(state.turn_failure, before.turn_failure);
    }
}

/// A sign-in raised on the same input request as a question answered in the
/// terminal is a new prompt: observers that notify once per attention see a
/// new one, not the question continued.
#[test]
fn a_gate_raised_after_a_question_is_a_new_attention() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let question = applied(
        replay
            .apply_agent_state_report_at(
                sequenced(
                    state_report(
                        AgentRuntimeActivity::Waiting,
                        AgentRuntimeAttention::InputRequired,
                        false,
                    ),
                    1,
                    Some("prompt-0001"),
                ),
                now,
            )
            .unwrap(),
    );
    let gate = applied(
        replay
            .apply_agent_state_report_at(sequenced(sign_in_report(), 2, Some("prompt-0001")), now)
            .unwrap(),
    );
    assert_eq!(gate.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(gate.startup_gate, Some(AgentStartupGate::Login));
    assert_ne!(gate.attention_id, question.attention_id);

    // The same gate reported again continues its own episode.
    replay
        .apply_agent_state_report_at(sequenced(sign_in_report(), 3, Some("prompt-0001")), now)
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention_id,
        gate.attention_id
    );
}
