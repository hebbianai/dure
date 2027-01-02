use super::*;
use crate::local_protocol::{AGENT_PROGRESS_QUIET_MS, AgentProgressPhase, AgentProgressReport};

fn progress(sequence: u64, phase: AgentProgressPhase) -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    report.progress = Some(AgentProgressReport {
        source_id: "driver-1".into(),
        sequence,
        phase,
        turn_id: Some("turn-1".into()),
        message_turns: vec![],
    });
    report
}

#[test]
fn agent_progress_quiet_event_is_once_and_does_not_complete_or_exit() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let report = progress(1, AgentProgressPhase::Thinking);
    let first = applied(
        replay
            .apply_agent_state_report_at(report.clone(), now)
            .unwrap(),
    );
    let deadline = now + Duration::from_millis(AGENT_PROGRESS_QUIET_MS);
    assert!(
        replay
            .expire_agent_runtime_state(deadline - Duration::from_millis(1))
            .unwrap()
            .is_none()
    );
    // Delivery retries are not provider activity and must not refresh the clock.
    replay
        .apply_agent_state_report_at(report, deadline - Duration::from_secs(1))
        .unwrap();
    let quiet = replay
        .expire_agent_runtime_state(deadline)
        .unwrap()
        .unwrap();
    assert!(quiet.progress.as_ref().unwrap().progress_unconfirmed);
    assert_eq!(quiet.revision, first.revision + 1);
    assert_eq!(quiet.activity, AgentRuntimeActivity::Working);
    assert_eq!(quiet.lifecycle, AgentRuntimeLifecycle::Running);
    assert_eq!(quiet.turn_completed_count, 0);
    assert!(
        replay
            .expire_agent_runtime_state(deadline + Duration::from_secs(90))
            .unwrap()
            .is_none()
    );
    let resumed = applied(
        replay
            .apply_agent_state_report_at(progress(2, AgentProgressPhase::Thinking), deadline)
            .unwrap(),
    );
    assert!(!resumed.progress.unwrap().progress_unconfirmed);
}

#[test]
fn agent_progress_tools_approvals_old_hosts_and_polling_do_not_raise_false_stalls() {
    for phase in [AgentProgressPhase::ToolRunning, AgentProgressPhase::Waiting] {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(progress(1, phase), now)
            .unwrap();
        assert!(
            replay
                .expire_agent_runtime_state(now + Duration::from_secs(1000))
                .unwrap()
                .is_none()
        );
    }
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(progress(1, AgentProgressPhase::Thinking), now)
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
    assert!(
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(1000))
            .unwrap()
            .is_none()
    );
}

#[test]
fn agent_progress_invalid_report_does_not_mutate_projection() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let before = applied(
        replay
            .apply_agent_state_report_at(progress(1, AgentProgressPhase::Thinking), now)
            .unwrap(),
    );
    assert!(
        replay
            .apply_agent_state_report_at(progress(0, AgentProgressPhase::Thinking), now)
            .is_err()
    );
    assert_eq!(replay.agent_runtime_state.as_ref(), Some(&before));
}

pub(super) fn sample(
    replay: &mut TerminalReplay,
    at: Instant,
    cpu_percent: u32,
    process_count: u32,
) {
    sample_tree(replay, at, cpu_percent, process_count, Some(1));
}

fn sample_tree(
    replay: &mut TerminalReplay,
    at: Instant,
    cpu_percent: u32,
    process_count: u32,
    tree: Option<u64>,
) {
    replay.observe_process_load_at(
        ProcessLoadObservation {
            load: crate::local_protocol::ProcessLoadProjection {
                cpu_percent,
                process_count,
                window_ms: 4_000,
            },
            quiet_key: tree.and_then(std::num::NonZeroU64::new),
            current_until: at + Duration::from_secs(12),
        },
        at,
    );
}

#[test]
fn quiet_foreground_turn_without_provider_progress_publishes_once_and_resumes() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let start = Instant::now();
    let working = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    let first = applied(replay.apply_agent_state_report_at(working, start).unwrap());
    assert!(first.progress.is_none());
    for seconds in (0..3600).step_by(4) {
        let now = start + Duration::from_secs(seconds);
        sample(&mut replay, now, 0, 3);
        assert!(replay.expire_agent_runtime_state(now).unwrap().is_none());
    }
    let due = start + Duration::from_secs(3600);
    sample(&mut replay, due, 0, 3);
    let quiet = replay
        .expire_agent_runtime_state(due)
        .unwrap()
        .expect("one hour with no output or CPU should be visible");
    assert_eq!(quiet.revision, first.revision + 1);
    assert_eq!(quiet.activity, AgentRuntimeActivity::Working);
    assert_eq!(quiet.turn_completed_count, 0);
    assert!(quiet.progress.is_none());
    assert!(quiet.quiet_since_unix_ms.is_some());
    assert!(!quiet.is_semantically_quiescent());
    assert!(replay.expire_agent_runtime_state(due).unwrap().is_none());
    let resumed = replay
        .ingest_output_at(b"result", due)
        .unwrap()
        .agent_runtime_state
        .unwrap();
    assert_eq!(resumed.quiet_since_unix_ms, None);
    assert_eq!(resumed.revision, quiet.revision + 1);
    assert_eq!(resumed.activity, AgentRuntimeActivity::Working);
}

#[test]
fn only_continuous_quiet_during_a_foreground_turn_counts() {
    for (cpu, count, background) in [(100, 4, false), (0, 1, false), (0, 3, true)] {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        let start = Instant::now();
        let mut report = state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        if background {
            // A foreground stop that leaves a watcher behind.
            report.activity = AgentRuntimeActivity::Waiting;
            report.background_work = true;
        }
        replay.apply_agent_state_report_at(report, start).unwrap();
        assert_eq!(
            replay.agent_runtime_state().unwrap().background_work,
            background
        );
        for seconds in (0..=5400).step_by(4) {
            let now = start + Duration::from_secs(seconds);
            sample(&mut replay, now, cpu, count);
            replay.expire_agent_runtime_state(now).unwrap();
            assert!(
                replay
                    .agent_runtime_state()
                    .unwrap()
                    .quiet_since_unix_ms
                    .is_none()
            );
        }
    }
}

#[test]
fn tool_progress_and_process_activity_each_restart_the_quiet_interval() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let start = Instant::now();
    let tool = |sequence| progress(sequence, AgentProgressPhase::ToolRunning);
    replay.apply_agent_state_report_at(tool(1), start).unwrap();
    let at = |seconds| start + Duration::from_secs(seconds);
    for seconds in (0..=7200).step_by(4) {
        let now = at(seconds);
        sample(&mut replay, now, 1, 3);
        replay.expire_agent_runtime_state(now).unwrap();
        if seconds == 3600 {
            assert!(
                replay
                    .agent_runtime_state()
                    .unwrap()
                    .quiet_since_unix_ms
                    .is_some()
            );
            replay.apply_agent_state_report_at(tool(2), now).unwrap();
        }
        assert_eq!(
            replay
                .agent_runtime_state()
                .unwrap()
                .quiet_since_unix_ms
                .is_some(),
            seconds == 7200
        );
    }
    for (seconds, cpu, count) in [(7204, 3, 3), (7208, 0, 3), (7212, 0, 4), (7232, 0, 4)] {
        sample(&mut replay, at(seconds), cpu, count);
        replay.expire_agent_runtime_state(at(seconds)).unwrap();
        assert!(
            replay
                .agent_runtime_state()
                .unwrap()
                .quiet_since_unix_ms
                .is_none()
        );
        assert_eq!(
            replay.agent_progress.quiet.map(|window| window.since),
            (cpu == 0).then_some(at(seconds))
        );
    }
}

#[test]
fn quiet_hour_includes_the_automatic_progress_notice() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let start = Instant::now();
    replay
        .apply_agent_state_report_at(progress(1, AgentProgressPhase::Thinking), start)
        .unwrap();
    for seconds in (0..=3600).step_by(4) {
        let now = start + Duration::from_secs(seconds);
        sample(&mut replay, now, 0, 3);
        replay.expire_agent_runtime_state(now).unwrap();
    }
    let state = replay.agent_runtime_state().unwrap();
    assert!(state.progress.as_ref().unwrap().progress_unconfirmed);
    assert!(state.quiet_since_unix_ms.is_some());
    let expired = replay
        .expire_agent_runtime_state(start + Duration::from_secs(3612))
        .unwrap()
        .unwrap();
    assert_eq!(expired.quiet_since_unix_ms, None);
}

#[test]
fn a_deliberate_wait_and_a_replaced_command_do_not_lend_time_to_the_next_command() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let start = Instant::now();
    let working = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    replay.apply_agent_state_report_at(working, start).unwrap();
    let mut notices = Vec::new();
    for seconds in (0..=12_000).step_by(4) {
        let now = start + Duration::from_secs(seconds);
        // A CLI wait, a blocked command, then its replacement. The number of
        // processes never changes and the terminal prints nothing.
        let tree = match seconds {
            0..4200 => None,
            4200..8400 => Some(1),
            _ => Some(2),
        };
        sample_tree(&mut replay, now, 0, 3, tree);
        if let Some(state) = replay.expire_agent_runtime_state(now).unwrap() {
            notices.push((seconds, state.quiet_since_unix_ms.is_some()));
            assert_eq!(state.activity, AgentRuntimeActivity::Working);
            assert_eq!(state.turn_completed_count, 0);
        }
    }
    assert_eq!(notices, [(7800, true), (8400, false), (12_000, true)]);
}
