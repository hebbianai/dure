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

/// One Escape at a limit cancels the wait for the reset that Claude Code shows
/// there and answers nothing, so the session may still be moved. A second one
/// may have opened its rewind, which its program status does not report. Any
/// other key, another failure and a program that does not say it rests keep
/// the session, as before.
#[test]
fn one_escape_at_a_limit_leaves_it_a_stop_boundary() {
    let admits = |failure, program: Option<&str>, escapes: usize, others: usize| {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        replay
            .apply_agent_state_report_at(failed_turn_report(failure), Instant::now())
            .unwrap();
        if let Some(state) = program {
            replay
                .ingest_output(format!("\x1b]7501;state={state}:app=claude-code\x07").as_bytes())
                .unwrap();
        }
        for _ in 0..escapes {
            replay.record_controller_key_input();
            replay.record_controller_interrupt_request().unwrap();
        }
        for _ in 0..others {
            replay.record_controller_key_input();
        }
        replay.is_stop_boundary()
    };
    let limit = AgentTurnFailure::RateLimit;
    assert!(admits(limit, Some("error"), 1, 0));
    assert!(!admits(limit, Some("error"), 2, 0));
    assert!(!admits(limit, Some("error"), 0, 1));
    assert!(!admits(limit, Some("error"), 1, 1));
    for busy in [None, Some("working"), Some("blocked")] {
        assert!(!admits(limit, busy, 1, 0), "{busy:?}");
    }
    assert!(!admits(
        AgentTurnFailure::ProviderError,
        Some("error"),
        1,
        0
    ));
}

fn unix_ms_now() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// A message from another agent whose sender knows the limit lasts until
/// `limit_hold_until_unix_ms`, as an inbox wake declares it.
fn agent_message_until(limit_hold_until_unix_ms: Option<u64>) -> AgentPromptTarget {
    AgentPromptTarget::ExistingConversation {
        expected_provider_id: "codex".into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: false,
        limit_hold_until_unix_ms,
    }
}

fn at_limit(failure: AgentTurnFailure) -> (TerminalReplay, AgentRuntimeStateProjection) {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let failed = applied(
        replay
            .apply_agent_state_report_at(failed_turn_report(failure), Instant::now())
            .unwrap(),
    );
    (replay, failed)
}

/// Before the reset its sender knows, another agent's message would start a
/// turn that stops at the same limit, so the Host holds it. The person's own
/// prompt and the conversation owner's continuation declare no hold and
/// still continue the conversation.
#[test]
fn an_agent_message_waits_out_a_known_limit_while_the_persons_prompt_goes_through() {
    for failure in [AgentTurnFailure::UsageLimit, AgentTurnFailure::RateLimit] {
        let (replay, failed) = at_limit(failure);
        assert!(failed.is_settled_at_provider_limit(), "{failure:?}");
        let held = agent_message_until(Some(unix_ms_now() + 3_600_000));
        assert!(replay.holds_agent_prompt(&held), "{failure:?}");
        assert_eq!(
            replay.agent_prompt_admission(&held),
            AgentPromptAdmission::Refused,
            "{failure:?}"
        );
        assert_eq!(replay.prepare_agent_prompt(&held), None);
        let person = existing_conversation_prompt_target();
        assert!(!replay.holds_agent_prompt(&person));
        assert_eq!(
            replay.prepare_agent_prompt(&person),
            Some(failed.revision),
            "{failure:?}"
        );
    }
}

/// The hold is tied to the limit, not to the error episode: once the reset
/// its sender knew has passed, or when the sender does not know a reset, the
/// message continues the conversation as any other prompt would.
#[test]
fn an_agent_message_is_admitted_after_the_reset_or_without_one() {
    for until in [Some(unix_ms_now() - 1), None] {
        let (replay, failed) = at_limit(AgentTurnFailure::RateLimit);
        let message = agent_message_until(until);
        assert!(!replay.holds_agent_prompt(&message), "{until:?}");
        assert_eq!(
            replay.prepare_agent_prompt(&message),
            Some(failed.revision),
            "{until:?}"
        );
    }
}

/// A person who typed into the terminal since the limit may have lifted it
/// without a turn, by signing in to another account, switching the model or
/// clearing the conversation, so the hold ends.
#[test]
fn key_input_since_the_limit_ends_the_hold() {
    let (mut replay, failed) = at_limit(AgentTurnFailure::UsageLimit);
    replay.record_controller_key_input();
    let message = agent_message_until(Some(unix_ms_now() + 3_600_000));
    assert!(!replay.holds_agent_prompt(&message));
    assert_eq!(replay.prepare_agent_prompt(&message), Some(failed.revision));
}

/// A person's input standing at the prompt is named before the hold, as it
/// is without a limit, so the prompts a draft holds stay counted against it.
#[test]
fn the_persons_unsent_input_is_named_before_the_hold() {
    let (mut replay, _) = at_limit(AgentTurnFailure::RateLimit);
    replay.record_controller_input();
    let message = agent_message_until(Some(unix_ms_now() + 3_600_000));
    assert!(!replay.holds_agent_prompt(&message));
    assert_eq!(
        replay.agent_prompt_admission(&message),
        AgentPromptAdmission::Refused
    );
}

/// So is what their Enter opened while the turn still ran.
#[test]
fn what_the_persons_enter_opened_is_named_before_the_hold() {
    let mut replay = super::emptied_line::at_prompt();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    applied(
        replay
            .apply_agent_state_report(failed_turn_report(AgentTurnFailure::UsageLimit))
            .unwrap(),
    );
    assert!(!replay.has_pending_controller_input());
    let message = agent_message_until(Some(unix_ms_now() + 3_600_000));
    assert!(!replay.holds_agent_prompt(&message));
    assert_eq!(
        replay.agent_prompt_admission(&message),
        AgentPromptAdmission::Refused
    );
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
        let message = agent_message_until(Some(unix_ms_now() + 3_600_000));
        assert!(!replay.holds_agent_prompt(&message));
        assert_eq!(
            replay.agent_prompt_admission(&message),
            AgentPromptAdmission::Eligible
        );
    }
}

/// The next turn ends the limit's episode, and with it the hold.
#[test]
fn the_next_turn_ends_the_hold() {
    let (mut replay, _) = at_limit(AgentTurnFailure::RateLimit);
    let now = Instant::now();
    let message = agent_message_until(Some(unix_ms_now() + 3_600_000));
    for activity in [AgentRuntimeActivity::Working, AgentRuntimeActivity::Waiting] {
        replay
            .apply_agent_state_report_at(
                state_report(activity, AgentRuntimeAttention::None, false),
                now,
            )
            .unwrap();
    }
    assert!(!replay.holds_agent_prompt(&message));
    assert_eq!(
        replay.agent_prompt_admission(&message),
        AgentPromptAdmission::Eligible
    );
}
