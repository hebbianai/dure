//! The Host's own wait for a first-run question the runtime expects from
//! provider state, such as Claude Code's one-time Code Mode question.
use super::super::first_run_prompt::FIRST_RUN_PROMPT_GRACE;
use super::*;
use crate::local_protocol::AgentInputReason;

/// A Host whose runtime expects a first-run question, with its agent started
/// as process inspection sees it, and the time it started.
fn expecting_provider() -> (TerminalReplay, Instant) {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.expect_first_run_prompt(Instant::now());
    let started = Instant::now();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    (replay, started)
}

fn idle_report() -> AgentStateReportObservation {
    state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    )
}

fn published(replay: &TerminalReplay) -> (AgentRuntimeAttention, Option<AgentInputReason>) {
    let state = replay.agent_runtime_state().unwrap();
    (state.attention, state.input_reason)
}

const RAISED: (AgentRuntimeAttention, Option<AgentInputReason>) = (
    AgentRuntimeAttention::InputRequired,
    Some(AgentInputReason::FirstRunPrompt),
);
const PLAIN: (AgentRuntimeAttention, Option<AgentInputReason>) =
    (AgentRuntimeAttention::None, None);

/// A silent provider is behind the question once its grace is up, and not
/// before; its session start, however late, ends the wait.
#[test]
fn a_silent_provider_is_raised_after_its_grace_and_a_late_session_start_ends_it() {
    let (mut replay, started) = expecting_provider();
    replay
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE - Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), PLAIN, "not before the grace");
    replay
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), RAISED);
    assert_eq!(
        replay.agent_runtime_state().unwrap().source,
        AgentRuntimeStateSource::ProcessLifecycle,
        "the Host's own wait is published over what it observed"
    );

    replay
        .apply_agent_state_report_at(idle_report(), started + Duration::from_secs(45))
        .unwrap();
    assert_eq!(published(&replay), PLAIN);
    replay
        .expire_agent_runtime_state(started + Duration::from_secs(60))
        .unwrap();
    assert_eq!(published(&replay), PLAIN, "it never comes back");
}

/// The program reports its status only past the question: the first status
/// ends the wait, and a dialog it reports then is its own.
#[test]
fn the_programs_first_status_ends_the_wait() {
    for status in [
        b"\x1b]7501;state=idle:app=claude-code\x07".as_slice(),
        b"\x1b]7501;state=blocked:app=claude-code\x07".as_slice(),
    ] {
        let (mut replay, started) = expecting_provider();
        replay
            .expire_agent_runtime_state(
                started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50),
            )
            .unwrap();
        assert_eq!(published(&replay), RAISED, "{status:?}");
        replay.ingest_output(status).unwrap();
        assert_ne!(
            replay.agent_runtime_state().unwrap().input_reason,
            Some(AgentInputReason::FirstRunPrompt),
            "{status:?}"
        );
    }
}

/// A provider that speaks within the grace showed no question, and the Host
/// raises nothing: neither on a report nor on a program status.
#[test]
fn a_provider_that_speaks_first_is_never_raised() {
    for spoke_by in ["provider report", "program status"] {
        let (mut replay, started) = expecting_provider();
        if spoke_by == "provider report" {
            replay
                .apply_agent_state_report_at(idle_report(), started)
                .unwrap();
        } else {
            replay
                .ingest_output(b"\x1b]7501;state=idle:app=claude-code\x07")
                .unwrap();
        }
        replay
            .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE * 3)
            .unwrap();
        assert_eq!(published(&replay), PLAIN, "{spoke_by}");
    }

    // A runtime that expects the question only after the provider spoke
    // expects nothing.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let started = Instant::now();
    replay
        .apply_agent_state_report_at(idle_report(), started)
        .unwrap();
    replay.expect_first_run_prompt(started);
    replay
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE * 3)
        .unwrap();
    assert_eq!(published(&replay), PLAIN);
}

/// The person answering in the terminal ends the wait at once, and the
/// provider's own ordered reports that follow land as usual: its session
/// start and the turn its brief starts.
#[test]
fn the_persons_answer_ends_the_wait_and_the_providers_reports_follow() {
    let (mut replay, started) = expecting_provider();
    replay
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), RAISED);
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_ne!(
        replay.agent_runtime_state().unwrap().input_reason,
        Some(AgentInputReason::FirstRunPrompt)
    );

    let sequenced = |mut report: AgentStateReportObservation, sequence, work_id: Option<&str>| {
        report.causality = Some(crate::local_protocol::AgentStateReportCausality {
            sequence,
            work_id: work_id.map(str::to_string),
        });
        report
    };
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sequenced(idle_report(), 1, None), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(
            sequenced(
                state_report(
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                ),
                2,
                Some("prompt-0001"),
            ),
            now,
        )
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Working);
    assert_eq!(state.attention, AgentRuntimeAttention::None);
    assert_eq!(state.source, AgentRuntimeStateSource::ProviderEvent);
}
