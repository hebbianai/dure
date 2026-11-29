use super::*;
use crate::local_protocol::AgentTurnFailure;

/// What a provider adapter reports when the provider's turn ended on a typed
/// API failure, such as a rate limit: the prompt is idle and nothing runs.
fn failed_turn_report(failure: AgentTurnFailure) -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::Error,
        false,
    );
    report.turn_failure = Some(failure);
    report
}

/// The Host projects the reported failure beside its error, for exactly the
/// error episode it arrived with, and never infers it from terminal output.
#[test]
fn a_reported_turn_failure_lasts_for_its_error_episode() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let failed = applied(
        replay
            .apply_agent_state_report_at(failed_turn_report(AgentTurnFailure::RateLimit), now)
            .unwrap(),
    );
    assert_eq!(failed.attention, AgentRuntimeAttention::Error);
    assert_eq!(failed.turn_failure, Some(AgentTurnFailure::RateLimit));
    assert!(failed.attention_id.is_some());
    assert!(failed.is_settled_turn_failure());

    // An idle report keeps the episode, its identity and its failure.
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
    let kept = replay.agent_runtime_state().unwrap().clone();
    assert_eq!(kept.turn_failure, Some(AgentTurnFailure::RateLimit));
    assert_eq!(kept.attention_id, failed.attention_id);

    // A new turn ends both.
    let working = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                ),
                now,
            )
            .unwrap(),
    );
    assert_eq!(working.turn_failure, None);
    assert_eq!(working.attention_id, None);
}

#[test]
fn another_attention_ends_the_failure() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(failed_turn_report(AgentTurnFailure::UsageLimit), now)
        .unwrap();
    let asking = applied(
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
    assert_eq!(asking.turn_failure, None);
}

/// A failure that differs from the episode's is a projection change, so
/// observers see the latest reason.
#[test]
fn a_new_reason_in_the_same_episode_is_published() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(failed_turn_report(AgentTurnFailure::ProviderError), now)
        .unwrap();
    let limited = applied(
        replay
            .apply_agent_state_report_at(failed_turn_report(AgentTurnFailure::UsageLimit), now)
            .unwrap(),
    );
    assert_eq!(limited.turn_failure, Some(AgentTurnFailure::UsageLimit));
}

/// A settled failure admits a fenced managed stop, but it is never idle:
/// semantic idle age, and with it hibernation, stays quiescence-only.
#[test]
fn a_settled_turn_failure_is_a_stop_boundary_but_never_idle() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(failed_turn_report(AgentTurnFailure::RateLimit), now)
        .unwrap();
    assert!(replay.is_stop_boundary());
    assert!(!replay.is_semantically_quiescent());
    assert_eq!(
        replay.semantic_idle_ms_at(now + Duration::from_secs(60)),
        None
    );
}

/// A turn that ended on an error its reporter did not name is settled too:
/// the reason is only what recovery acts on. A turn that is still running is
/// never a stop boundary.
#[test]
fn an_error_without_a_typed_failure_is_a_stop_boundary_but_a_running_turn_is_not() {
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
    assert!(!replay.is_stop_boundary());
    let failed = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::Error,
                    false,
                ),
                now,
            )
            .unwrap(),
    );
    assert_eq!(failed.turn_failure, None);
    assert!(replay.is_stop_boundary());
    assert!(!replay.is_semantically_quiescent());
}

/// Unsent input at the prompt is the person's, so no automatic stop may
/// discard it.
#[test]
fn pending_input_at_a_failed_turn_keeps_the_session() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(
            failed_turn_report(AgentTurnFailure::RateLimit),
            Instant::now(),
        )
        .unwrap();
    replay.record_controller_input();
    assert!(!replay.is_stop_boundary());
}

/// A person who touched the terminal after the failure may be answering it
/// there, so the failure no longer admits an automatic stop.
#[test]
fn key_input_since_the_failure_keeps_the_session() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(
            failed_turn_report(AgentTurnFailure::RateLimit),
            Instant::now(),
        )
        .unwrap();
    replay.record_controller_key_input();
    assert!(!replay.is_stop_boundary());
}

fn agent_message_target() -> AgentPromptTarget {
    AgentPromptTarget::ExistingConversation {
        expected_provider_id: "codex".into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: false,
        agent_message: true,
    }
}

/// At a usage or rate limit another agent's message would start a turn that
/// stops the same way, so the Host holds it. The person's own prompt and the
/// conversation owner's continuation, which do not declare themselves agent
/// messages, still continue the conversation.
#[test]
fn an_agent_message_waits_at_a_provider_limit_while_the_persons_prompt_goes_through() {
    for failure in [AgentTurnFailure::UsageLimit, AgentTurnFailure::RateLimit] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let failed = applied(
            replay
                .apply_agent_state_report_at(failed_turn_report(failure), Instant::now())
                .unwrap(),
        );
        assert!(failed.is_settled_at_provider_limit(), "{failure:?}");
        assert!(replay.holds_agent_messages(), "{failure:?}");
        assert_eq!(
            replay.agent_prompt_admission(&agent_message_target()),
            AgentPromptAdmission::Refused,
            "{failure:?}"
        );
        assert_eq!(replay.prepare_agent_prompt(&agent_message_target()), None);
        let person = existing_conversation_prompt_target();
        assert_eq!(
            replay.agent_prompt_admission(&person),
            AgentPromptAdmission::Eligible,
            "{failure:?}"
        );
        assert_eq!(replay.prepare_agent_prompt(&person), Some(failed.revision));
    }
}

/// Any other failed turn keeps today's admission: another message is how its
/// conversation continues, whoever sends it.
#[test]
fn an_agent_message_continues_a_turn_that_failed_for_another_reason() {
    let untyped = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::Error,
        false,
    );
    for report in [failed_turn_report(AgentTurnFailure::ProviderError), untyped] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        replay
            .apply_agent_state_report_at(report, Instant::now())
            .unwrap();
        assert!(!replay.holds_agent_messages());
        assert_eq!(
            replay.agent_prompt_admission(&agent_message_target()),
            AgentPromptAdmission::Eligible
        );
    }
}

/// The hold lasts exactly as long as the limit's error episode. An idle
/// report keeps it; the person's input starting a turn ends it, and once
/// that turn settles the next agent message is admitted again.
#[test]
fn the_hold_ends_when_the_conversation_continues() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(failed_turn_report(AgentTurnFailure::RateLimit), now)
        .unwrap();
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
    assert!(replay.holds_agent_messages());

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
    assert!(!replay.holds_agent_messages());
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
    assert_eq!(
        replay.agent_prompt_admission(&agent_message_target()),
        AgentPromptAdmission::Eligible
    );
}
