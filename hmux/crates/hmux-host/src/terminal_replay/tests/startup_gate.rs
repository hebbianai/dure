use super::*;
use crate::local_protocol::AgentStartupGate;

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

/// A sign-in that succeeded (Claude Code's `auth_success` notification) ends
/// the gate's episode without a turn: the agent is idle again, so the prompts
/// held while it was signed out can be written. A plain idle report keeps the
/// episode, as any provider's attention-less idle notification does.
#[test]
fn a_resolved_sign_in_ends_its_episode_and_the_agent_is_idle_again() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sign_in_report(), now)
        .unwrap();
    let mut resolved = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    resolved.attention_resolved = true;
    let projection = applied(replay.apply_agent_state_report_at(resolved, now).unwrap());
    assert_eq!(projection.attention, AgentRuntimeAttention::None);
    assert_eq!(projection.attention_id, None);
    assert_eq!(projection.startup_gate, None);
    assert_eq!(replay.agent_startup_gate(), None);
    assert!(replay.is_semantically_quiescent());
}
