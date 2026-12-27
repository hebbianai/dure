use super::*;

#[test]
fn acknowledged_input_never_revalidates_a_pre_input_quiescence_fence() {
    use crate::local_protocol::{AgentRuntimeStateSource, ManagedProviderStopQuiescenceFence};
    let mut host = host();
    let current = fence("runner-1", 1, "terminal-1");
    let waiting = AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent);
    let before = host
        .observe_agent_runtime_state(&current, waiting)
        .unwrap()
        .unwrap();
    let previous = ManagedProviderStopQuiescenceFence {
        terminal_epoch: before.terminal_epoch.clone(),
        runtime_revision: before.revision,
        observed_through_output_seq: host.current_output_seq(),
        ends_scheduled_work: false,
    };
    assert!(
        host.matches_agent_runtime_quiescence(&current, &previous)
            .unwrap()
    );
    host.record_controller_input(&current).unwrap();
    host.record_controller_submit(
        &current,
        SubmitWrite::OrdinaryEnter,
        ProgramStatusRead::Settled,
    )
    .unwrap();
    host.observe_agent_runtime_state(&current, waiting).unwrap();
    assert!(
        !host
            .matches_agent_runtime_quiescence(&current, &previous)
            .unwrap(),
        "a semantic acknowledgement must retire idle evidence captured before the submitted input"
    );
    let snapshot = host.current_snapshot(ScreenSnapshotProfile::Full).unwrap();
    let after = snapshot.agent_runtime_state.unwrap();
    assert!(after.revision > before.revision);
    assert_eq!(after.turn_completed_count, before.turn_completed_count);
    assert_eq!(snapshot.controller_input_pending, Some(false));
    let fresh = ManagedProviderStopQuiescenceFence {
        terminal_epoch: after.terminal_epoch,
        runtime_revision: after.revision,
        observed_through_output_seq: snapshot.sequence_through,
        ends_scheduled_work: false,
    };
    assert!(
        host.matches_agent_runtime_quiescence(&current, &fresh)
            .unwrap()
    );
    assert!(
        host.observe_agent_runtime_state(&current, waiting)
            .unwrap()
            .is_none()
    );
    assert!(
        host.matches_agent_runtime_quiescence(&current, &fresh)
            .unwrap()
    );
}

#[test]
fn inspection_and_stop_share_pending_input_until_submission_is_acknowledged() {
    use crate::local_protocol::{AgentRuntimeStateSource, ManagedProviderStopQuiescenceFence};
    let mut host = host();
    let current = fence("runner-1", 1, "terminal-1");
    let waiting = AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent);
    host.observe_agent_runtime_state(&current, waiting).unwrap();

    let assert_protection = |host: &SessionHost, pending: bool| {
        let snapshot = host.current_snapshot(ScreenSnapshotProfile::Full).unwrap();
        let (metadata, _) = host.inspect_metadata(&current).unwrap();
        assert_eq!(snapshot.controller_input_pending, Some(pending));
        assert_eq!(metadata.controller_input_pending, Some(pending));
        let runtime = snapshot.agent_runtime_state.unwrap();
        assert_eq!(
            runtime.activity,
            crate::local_protocol::AgentRuntimeActivity::Waiting
        );
        let fence = ManagedProviderStopQuiescenceFence {
            terminal_epoch: runtime.terminal_epoch,
            runtime_revision: runtime.revision,
            observed_through_output_seq: snapshot.sequence_through,
            ends_scheduled_work: false,
        };
        assert_eq!(
            host.matches_agent_runtime_quiescence(&current, &fence)
                .unwrap(),
            !pending
        );
    };

    assert_protection(&host, false);
    host.record_controller_input(&current).unwrap();
    assert_protection(&host, true);
    host.observe_agent_runtime_state(&current, waiting).unwrap();
    assert_protection(&host, true);
    host.record_controller_submit(
        &current,
        SubmitWrite::OrdinaryEnter,
        ProgramStatusRead::Settled,
    )
    .unwrap();
    assert_protection(&host, true);
    host.observe_agent_runtime_state(&current, waiting).unwrap();
    assert_protection(&host, false);
    host.record_controller_submit(
        &current,
        SubmitWrite::OrdinaryEnter,
        ProgramStatusRead::Settled,
    )
    .unwrap();
    host.record_controller_input(&current).unwrap();
    host.observe_agent_runtime_state(&current, waiting).unwrap();
    assert_protection(&host, true);
}

#[test]
fn quiescence_fence_pairs_the_waiting_revision_with_a_current_output_snapshot() {
    let mut host = host();
    let current = fence("runner-1", 1, "terminal-1");
    let waiting = host
        .observe_agent_runtime_state(
            &current,
            AgentRuntimeObservation::waiting(
                crate::local_protocol::AgentRuntimeStateSource::ProviderEvent,
            ),
        )
        .unwrap()
        .unwrap();
    let expected = crate::local_protocol::ManagedProviderStopQuiescenceFence {
        terminal_epoch: waiting.terminal_epoch.clone(),
        runtime_revision: waiting.revision,
        observed_through_output_seq: waiting.observed_through_output_seq,
        ends_scheduled_work: false,
    };
    assert!(
        host.matches_agent_runtime_quiescence(&current, &expected)
            .unwrap()
    );

    host.ingest_output(&current, b"late provider output")
        .unwrap();
    assert!(
        !host
            .matches_agent_runtime_quiescence(&current, &expected)
            .unwrap(),
        "output after the captured high-water invalidates its quiescence fence"
    );

    let refreshed = crate::local_protocol::ManagedProviderStopQuiescenceFence {
        terminal_epoch: waiting.terminal_epoch.clone(),
        runtime_revision: waiting.revision,
        observed_through_output_seq: waiting.observed_through_output_seq + 1,
        ends_scheduled_work: false,
    };
    assert!(
        host.matches_agent_runtime_quiescence(&current, &refreshed)
            .unwrap(),
        "the same typed waiting revision can be paired with a later exact output snapshot"
    );

    host.record_controller_input(&current).unwrap();
    assert!(
        !host
            .matches_agent_runtime_quiescence(&current, &refreshed)
            .unwrap(),
        "an unsubmitted controller draft prevents automatic replacement"
    );

    host.observe_agent_runtime_state(
        &current,
        AgentRuntimeObservation::working(
            crate::local_protocol::AgentRuntimeStateSource::ControllerInput,
        ),
    )
    .unwrap();
    assert!(
        !host
            .matches_agent_runtime_quiescence(&current, &expected)
            .unwrap()
    );

    let controller_waiting = host
        .expire_agent_runtime_state(
            &current,
            Instant::now() + std::time::Duration::from_secs(31),
        )
        .unwrap()
        .expect("the controller working claim must expire");
    let controller_waiting_fence = crate::local_protocol::ManagedProviderStopQuiescenceFence {
        terminal_epoch: controller_waiting.terminal_epoch,
        runtime_revision: controller_waiting.revision,
        observed_through_output_seq: controller_waiting.observed_through_output_seq,
        ends_scheduled_work: false,
    };
    assert!(
        !host
            .matches_agent_runtime_quiescence(&current, &controller_waiting_fence)
            .unwrap(),
        "controller expiry is not provider-authored quiescence"
    );
}

#[test]
fn semantic_working_expiry_cannot_authorize_idle_stop() {
    use crate::local_protocol::{AgentRuntimeStateSource, ManagedProviderStopQuiescenceFence};
    for source in [
        AgentRuntimeStateSource::ProviderEvent,
        AgentRuntimeStateSource::OrchestrationEvent,
    ] {
        let mut host = host();
        let current = fence("runner-1", 1, "terminal-1");
        host.observe_agent_runtime_state(&current, AgentRuntimeObservation::working(source))
            .unwrap();
        host.expire_agent_runtime_state(
            &current,
            Instant::now() + std::time::Duration::from_secs(600),
        )
        .unwrap();
        let snapshot = host.current_snapshot(ScreenSnapshotProfile::Full).unwrap();
        let observed = snapshot.agent_runtime_state.unwrap();
        let expected = ManagedProviderStopQuiescenceFence {
            terminal_epoch: observed.terminal_epoch.clone(),
            runtime_revision: observed.revision,
            observed_through_output_seq: host.current_output_seq(),
            ends_scheduled_work: false,
        };
        assert!(
            !host
                .matches_agent_runtime_quiescence(&current, &expected)
                .unwrap(),
            "an expired semantic working lease is not a completed task"
        );
        let waiting = host
            .observe_agent_runtime_state(&current, AgentRuntimeObservation::waiting(source))
            .unwrap()
            .unwrap();
        let expected = ManagedProviderStopQuiescenceFence {
            terminal_epoch: waiting.terminal_epoch,
            runtime_revision: waiting.revision,
            observed_through_output_seq: host.current_output_seq(),
            ends_scheduled_work: false,
        };
        assert!(
            host.matches_agent_runtime_quiescence(&current, &expected)
                .unwrap(),
            "a later explicit idle report restores idle-stop authority"
        );
    }
}

#[test]
fn process_existence_cannot_authorize_idle_stop() {
    use crate::local_protocol::{AgentRuntimeStateSource, ManagedProviderStopQuiescenceFence};
    let mut host = host();
    let current = fence("runner-1", 1, "terminal-1");
    host.observe_agent_runtime_state(
        &current,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProcessLifecycle),
    )
    .unwrap();
    let snapshot = host.current_snapshot(ScreenSnapshotProfile::Full).unwrap();
    let observed = snapshot.agent_runtime_state.unwrap();
    let expected = ManagedProviderStopQuiescenceFence {
        terminal_epoch: observed.terminal_epoch.clone(),
        runtime_revision: observed.revision,
        observed_through_output_seq: host.current_output_seq(),
        ends_scheduled_work: false,
    };
    assert!(
        !host
            .matches_agent_runtime_quiescence(&current, &expected)
            .unwrap(),
        "a running process does not prove that its provider is idle"
    );
}

fn report(
    activity: crate::local_protocol::AgentRuntimeActivity,
    attention: crate::local_protocol::AgentRuntimeAttention,
    turn_failure: Option<crate::local_protocol::AgentTurnFailure>,
) -> crate::terminal_replay::AgentStateReportObservation {
    crate::terminal_replay::AgentStateReportObservation {
        progress: None,
        activity,
        attention,
        turn_completed: false,
        turn_completion_id: None,
        causality: None,
        working_ttl_ms: None,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        approval_request: None,
        question_request: None,
        turn_failure,
        resolved_startup_gate: None,
        compaction: None,
    }
}

#[test]
fn a_fresh_stop_fence_cannot_cut_off_an_idle_compaction() {
    use crate::local_protocol::{
        AgentCompaction, AgentRuntimeActivity::Waiting, AgentRuntimeAttention::None as Quiet,
        AgentRuntimeStateSource, ManagedProviderStopQuiescenceFence,
    };
    for manual in [true, false] {
        let mut host = host();
        let current = fence("runner-1", 1, "terminal-1");
        host.observe_agent_runtime_state(
            &current,
            AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
        )
        .unwrap();
        if manual {
            host.record_controller_input(&current).unwrap();
            host.record_controller_submit(
                &current,
                SubmitWrite::OrdinaryEnter,
                ProgramStatusRead::Settled,
            )
            .unwrap();
        }
        let mut edge = report(Waiting, Quiet, None);
        edge.compaction = Some(if manual {
            AgentCompaction::Started
        } else {
            AgentCompaction::Pending
        });
        host.apply_agent_state_report(&current, edge).unwrap();
        if !manual {
            let rule = "─".repeat(80);
            host.ingest_output(
                &current,
                format!("✻ Compacting conversation… (2s)\r\n{rule}\r\n❯ \r\n{rule}").as_bytes(),
            )
            .unwrap();
            host.expire_agent_runtime_state(&current, Instant::now())
                .unwrap();
        }
        for ended in [false, true] {
            if ended {
                let mut edge = report(Waiting, Quiet, None);
                edge.compaction = Some(AgentCompaction::Ended);
                host.apply_agent_state_report(&current, edge).unwrap();
            }
            let snapshot = host.current_snapshot(ScreenSnapshotProfile::Full).unwrap();
            let state = snapshot.agent_runtime_state.unwrap();
            assert_eq!(state.compacting_since_unix_ms.is_some(), !ended);
            assert_eq!(state.turn_completed_count, 0);
            let stop = ManagedProviderStopQuiescenceFence {
                terminal_epoch: state.terminal_epoch,
                runtime_revision: state.revision,
                observed_through_output_seq: snapshot.sequence_through,
                ends_scheduled_work: false,
            };
            assert_eq!(
                host.matches_agent_runtime_quiescence(&current, &stop)
                    .unwrap(),
                ended
            );
        }
    }
}

/// A turn that settled on a typed API failure admits the exact fenced stop
/// a managed account switch needs, and nothing later: new output or a new
/// runtime revision refuses the same fence.
#[test]
fn a_settled_turn_failure_admits_only_its_exact_stop_fence() {
    use crate::local_protocol::{
        AgentRuntimeActivity, AgentRuntimeAttention, AgentTurnFailure,
        ManagedProviderStopQuiescenceFence,
    };
    let mut host = host();
    let current = fence("runner-1", 1, "terminal-1");
    let AgentStateReportFold::Applied(failed) = host
        .apply_agent_state_report(
            &current,
            report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::Error,
                Some(AgentTurnFailure::RateLimit),
            ),
        )
        .unwrap()
    else {
        panic!("the failure report must apply");
    };
    let at_failure = ManagedProviderStopQuiescenceFence {
        terminal_epoch: failed.terminal_epoch.clone(),
        runtime_revision: failed.revision,
        observed_through_output_seq: host.current_output_seq(),
        ends_scheduled_work: false,
    };
    assert!(
        host.matches_agent_runtime_quiescence(&current, &at_failure)
            .unwrap()
    );

    host.ingest_output(&current, b"late provider output")
        .unwrap();
    assert!(
        !host
            .matches_agent_runtime_quiescence(&current, &at_failure)
            .unwrap(),
        "output after the captured failure invalidates its fence"
    );

    let after_output = ManagedProviderStopQuiescenceFence {
        observed_through_output_seq: host.current_output_seq(),
        ..at_failure.clone()
    };
    assert!(
        host.matches_agent_runtime_quiescence(&current, &after_output)
            .unwrap()
    );
    host.apply_agent_state_report(
        &current,
        report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            None,
        ),
    )
    .unwrap();
    assert!(
        !host
            .matches_agent_runtime_quiescence(&current, &after_output)
            .unwrap(),
        "a new turn retires the failure's stop authority"
    );

    // An error its reporter did not name is just as settled, so it admits its
    // exact stop fence too; only recovery needs the reason.
    let mut host = super::host();
    let AgentStateReportFold::Applied(untyped) = host
        .apply_agent_state_report(
            &current,
            report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::Error,
                None,
            ),
        )
        .unwrap()
    else {
        panic!("the error report must apply");
    };
    assert!(
        host.matches_agent_runtime_quiescence(
            &current,
            &ManagedProviderStopQuiescenceFence {
                terminal_epoch: untyped.terminal_epoch.clone(),
                runtime_revision: untyped.revision,
                observed_through_output_seq: host.current_output_seq(),
                ends_scheduled_work: false,
            },
        )
        .unwrap()
    );
}

/// A provider stopped at an expired sign-in admits the exact fenced stop an
/// account switch needs; a question from the provider does not, because a
/// person answers it.
#[test]
fn a_settled_sign_in_gate_admits_its_exact_stop_fence_and_a_question_does_not() {
    use crate::local_protocol::{
        AgentRuntimeActivity, AgentRuntimeAttention, AgentStartupGate,
        ManagedProviderStopQuiescenceFence,
    };
    use crate::terminal_replay::AgentStateReportObservation;
    let input_request = |startup_gate| AgentStateReportObservation {
        progress: None,
        activity: AgentRuntimeActivity::Waiting,
        attention: AgentRuntimeAttention::InputRequired,
        turn_completed: false,
        turn_completion_id: None,
        causality: None,
        working_ttl_ms: None,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate,
        approval_request: None,
        question_request: None,
        turn_failure: None,
        resolved_startup_gate: None,
        compaction: None,
    };
    let current = fence("runner-1", 1, "terminal-1");
    for (startup_gate, admitted) in [(Some(AgentStartupGate::Login), true), (None, false)] {
        let mut host = host();
        let AgentStateReportFold::Applied(waiting) = host
            .apply_agent_state_report(&current, input_request(startup_gate))
            .unwrap()
        else {
            panic!("the input request must apply");
        };
        assert_eq!(waiting.startup_gate, startup_gate);
        assert_eq!(
            host.matches_agent_runtime_quiescence(
                &current,
                &ManagedProviderStopQuiescenceFence {
                    terminal_epoch: waiting.terminal_epoch.clone(),
                    runtime_revision: waiting.revision,
                    observed_through_output_seq: host.current_output_seq(),
                    ends_scheduled_work: false,
                },
            )
            .unwrap(),
            admitted
        );
    }
}

/// A turn that ended with only scheduled prompts pending admits a fenced stop
/// whose caller accepts that, and only while that exact turn is current.
/// Work that runs never does, whatever the fence accepts.
#[test]
fn only_scheduled_work_admits_a_stop_that_accepts_ending_it() {
    use crate::local_protocol::{
        AgentRuntimeActivity, AgentRuntimeAttention, ManagedProviderStopQuiescenceFence,
    };
    use crate::terminal_replay::AgentStateReportObservation;
    let current = fence("runner-1", 1, "terminal-1");
    let mut sequence = 0;
    let mut apply = |host: &mut SessionHost, activity, background_work, scheduled_only| {
        sequence += 1;
        host.apply_agent_state_report(
            &current,
            AgentStateReportObservation {
                progress: None,
                activity,
                attention: AgentRuntimeAttention::None,
                turn_completed: false,
                turn_completion_id: None,
                causality: Some(crate::local_protocol::AgentStateReportCausality {
                    sequence,
                    work_id: Some("turn-1".into()),
                }),
                working_ttl_ms: None,
                expected_observation: None,
                background_work,
                scheduled_only,
                startup_gate: None,
                approval_request: None,
                question_request: None,
                turn_failure: None,
                resolved_startup_gate: None,
                compaction: None,
            },
        )
        .unwrap()
    };
    let observed = |host: &SessionHost, ends_scheduled_work| {
        let snapshot = host.current_snapshot(ScreenSnapshotProfile::Full).unwrap();
        let runtime = snapshot.agent_runtime_state.unwrap();
        ManagedProviderStopQuiescenceFence {
            terminal_epoch: runtime.terminal_epoch,
            runtime_revision: runtime.revision,
            observed_through_output_seq: snapshot.sequence_through,
            ends_scheduled_work,
        }
    };
    let admits = |host: &SessionHost, fence: &ManagedProviderStopQuiescenceFence| {
        host.matches_agent_runtime_quiescence(&current, fence)
            .unwrap()
    };
    let settle = |host: &mut SessionHost| {
        host.expire_agent_runtime_state(
            &current,
            Instant::now() + std::time::Duration::from_secs(1),
        )
        .unwrap();
    };
    let mut host = host();

    apply(&mut host, AgentRuntimeActivity::Working, false, false);
    apply(&mut host, AgentRuntimeActivity::Waiting, true, false);
    for ends_scheduled_work in [false, true] {
        assert!(
            !admits(&host, &observed(&host, ends_scheduled_work)),
            "a running shell or subagent is never ended by this stop"
        );
    }

    apply(&mut host, AgentRuntimeActivity::Waiting, true, true);
    settle(&mut host);
    assert!(
        !admits(&host, &observed(&host, false)),
        "scheduled work is not idle"
    );
    let scheduled = observed(&host, true);
    assert!(admits(&host, &scheduled));

    // Background work seen later, such as a subagent's tool call, takes the
    // fact back without a turn of the provider's own.
    let AgentStateReportFold::Applied(running) =
        apply(&mut host, AgentRuntimeActivity::Working, true, false)
    else {
        panic!("running work must be published");
    };
    assert!(running.background_work && !running.scheduled_only);
    assert!(!admits(&host, &scheduled));
    assert!(!admits(&host, &observed(&host, true)));

    // So does a new turn, such as a scheduled prompt firing, and typed input.
    apply(&mut host, AgentRuntimeActivity::Waiting, true, true);
    settle(&mut host);
    let scheduled = observed(&host, true);
    assert!(admits(&host, &scheduled));
    apply(&mut host, AgentRuntimeActivity::Working, false, false);
    assert!(!admits(&host, &scheduled));
    assert!(!admits(&host, &observed(&host, true)));
    apply(&mut host, AgentRuntimeActivity::Waiting, true, true);
    settle(&mut host);
    assert!(admits(&host, &observed(&host, true)));
    host.record_controller_input(&current).unwrap();
    assert!(!admits(&host, &observed(&host, true)));
}
