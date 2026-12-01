use super::*;

#[test]
fn semantic_idle_age_is_live_only_and_passive_output_does_not_reset_it() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let start = Instant::now() - Duration::from_secs(60);
    assert_eq!(replay.semantic_idle_ms_at(start), None);
    replay
        .observe_agent_runtime_state_at(
            AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProcessLifecycle),
            start,
        )
        .unwrap();
    assert_eq!(replay.semantic_idle_ms_at(Instant::now()), None);
    replay
        .observe_agent_runtime_state_at(
            AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
            start,
        )
        .unwrap();
    let first = replay.snapshot(ScreenSnapshotProfile::Full).unwrap();
    assert!(first.semantic_idle_ms.unwrap() >= 60_000);
    replay.ingest_output(b"passive redraw\r\n").unwrap();
    let next = replay
        .snapshot(ScreenSnapshotProfile::ViewportOnly)
        .unwrap();
    assert_eq!(first.agent_runtime_state, next.agent_runtime_state);
    assert!(next.sequence_through > first.sequence_through);
    assert!(next.semantic_idle_ms >= first.semantic_idle_ms);
    let replacement = replay_with_limits(TerminalReplayLimits::default());
    assert_eq!(replacement.semantic_idle_ms_at(Instant::now()), None);
    let changed_at = replay.agent_runtime_changed_at;
    replay.agent_runtime_state.as_mut().unwrap().revision = u64::MAX;
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert!(
        replay
            .apply_agent_state_report(state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false
            ))
            .is_err()
    );
    assert_eq!(
        replay.agent_runtime_changed_at, changed_at,
        "failed folds cannot rewrite the idle clock"
    );
    assert_eq!(
        replay.semantic_idle_ms_at(Instant::now()),
        None,
        "failed input acknowledgement remains protected"
    );
}

#[test]
fn semantic_idle_age_survives_observers_but_not_activity_or_acknowledged_input() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let start = Instant::now();
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ),
            start,
        )
        .unwrap();
    assert_eq!(replay.semantic_idle_ms_at(start), None);
    let waiting_at = start + Duration::from_secs(1);
    let waiting = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    replay
        .apply_agent_state_report_at(waiting.clone(), waiting_at)
        .unwrap();
    assert_eq!(replay.semantic_idle_ms_at(waiting_at), Some(0));
    let later = waiting_at + Duration::from_secs(3_600);
    assert_eq!(
        replay
            .apply_agent_state_report_at(waiting.clone(), later)
            .unwrap(),
        AgentStateReportFold::NoOp
    );
    assert_eq!(replay.semantic_idle_ms_at(later), Some(3_600_000));
    assert_eq!(
        replay.semantic_idle_ms_at(start),
        None,
        "clock regression is unknown"
    );
    replay.record_controller_input();
    assert_eq!(replay.semantic_idle_ms_at(later), None);
    replay
        .apply_agent_state_report_at(waiting.clone(), later)
        .unwrap();
    assert_eq!(
        replay.semantic_idle_ms_at(later),
        None,
        "a repeated idle report cannot erase a draft"
    );
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(replay.semantic_idle_ms_at(later), None);
    replay.apply_agent_state_report_at(waiting, later).unwrap();
    assert_eq!(replay.semantic_idle_ms_at(later), Some(0));
    assert_eq!(
        replay.semantic_idle_ms_at(later + Duration::from_secs(2)),
        Some(2_000)
    );
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::InputRequired,
                false,
            ),
            later,
        )
        .unwrap();
    assert_eq!(
        replay.semantic_idle_ms_at(later + Duration::from_secs(10)),
        None
    );
}

#[test]
fn existing_conversation_prompt_commits_written_submit_and_rearms_on_provider_waiting() {
    let (mut replay, waiting) = provider_ready_for_agent_prompt();
    let target = existing_conversation_prompt_target();
    assert_eq!(replay.prepare_agent_prompt(&target), Some(waiting.revision));
    replay.record_controller_input();
    assert!(
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap()
            .is_none()
    );
    assert_eq!(replay.agent_runtime_state(), Some(&waiting));
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
    assert_eq!(replay.prepare_agent_prompt(&target), None);
    assert!(
        replay
            .expire_agent_runtime_state(Instant::now() + Duration::from_secs(60))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );

    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    assert!(replay.has_pending_controller_input());
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
}

#[test]
fn provider_acknowledgement_preserves_a_newer_unsubmitted_draft() {
    for activity in [AgentRuntimeActivity::Working, AgentRuntimeActivity::Waiting] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        replay.record_controller_input();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        replay.record_controller_input();
        replay
            .apply_agent_state_report(state_report(activity, AgentRuntimeAttention::None, false))
            .unwrap();
        assert!(
            replay.has_pending_controller_input(),
            "provider progress cannot consume a newer draft"
        );
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report(state_report(activity, AgentRuntimeAttention::None, false))
            .unwrap();
        assert!(
            !replay.has_pending_controller_input(),
            "a new semantic report acknowledges submitted input even without an activity change"
        );
    }
}

#[test]
fn input_acknowledgement_advances_revision_without_inventing_a_completed_turn() {
    for identified_completion in [false, true] {
        let (mut replay, waiting) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        replay.record_controller_input();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        let mut report = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            identified_completion,
        );
        if identified_completion {
            report.turn_completion_id = Some("submitted-turn".into());
        }
        let acknowledged = applied(
            replay
                .apply_agent_state_report_at(report.clone(), now)
                .unwrap(),
        );
        assert!(acknowledged.revision > waiting.revision);
        assert_eq!(acknowledged.activity, waiting.activity);
        assert_eq!(acknowledged.attention, waiting.attention);
        assert_eq!(
            acknowledged.turn_completed_count,
            waiting.turn_completed_count
        );
        assert!(!replay.has_pending_controller_input());
        assert_eq!(
            replay.apply_agent_state_report_at(report, now).unwrap(),
            AgentStateReportFold::NoOp,
            "repeated idle evidence does not advance the acknowledged input epoch"
        );
        if identified_completion {
            let completed = replay
                .expire_agent_runtime_state(now + Duration::from_secs(1))
                .unwrap()
                .unwrap();
            assert_eq!(
                completed.turn_completed_count,
                waiting.turn_completed_count + 1
            );
            assert!(completed.revision > acknowledged.revision);
        }
    }
}

#[test]
fn exhausted_input_acknowledgement_preserves_pending_input_and_completion_state() {
    for identified_completion in [false, true] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        replay.agent_runtime_state.as_mut().unwrap().revision = u64::MAX;
        let mut pending = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
        pending.turn_completion_id = Some("previous-completion".into());
        assert_eq!(
            replay.apply_agent_state_report(pending).unwrap(),
            AgentStateReportFold::NoOp
        );
        let before_completion = replay.pending_turn_completion.clone();
        let before_ids = replay.accepted_turn_completion_ids.clone();
        replay.record_controller_input();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        let before = replay.agent_runtime_state().cloned();
        let mut report = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            identified_completion,
        );
        if identified_completion {
            report.turn_completion_id = Some("uncommitted-turn".into());
        }
        assert_eq!(
            replay.apply_agent_state_report(report),
            Err(TerminalReplayError::StateRevisionExhausted)
        );
        assert_eq!(replay.agent_runtime_state(), before.as_ref());
        assert!(replay.has_pending_controller_input());
        assert_eq!(replay.pending_turn_completion, before_completion);
        assert_eq!(replay.accepted_turn_completion_ids, before_ids);
        assert_eq!(
            replay.agent_prompt_admission(&existing_conversation_prompt_target()),
            AgentPromptAdmission::Refused
        );
    }
}

#[test]
fn snapshot_fenced_report_cannot_acknowledge_intervening_submit() {
    let (mut replay, waiting) = provider_ready_for_agent_prompt();
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    report.expected_observation = Some(crate::local_protocol::AgentStateReportObservationFence {
        terminal_epoch: waiting.terminal_epoch.clone(),
        runtime_revision: waiting.revision,
        output_sequence: replay.current_output_seq(),
    });
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(
        replay.apply_agent_state_report(report).unwrap(),
        AgentStateReportFold::NoOp
    );
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Refused
    );
}

#[test]
fn delayed_completion_settlement_cannot_acknowledge_a_later_submit() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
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
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    report.turn_completion_id = Some("previous-turn".into());
    assert_eq!(
        replay
            .apply_agent_state_report_at(report.clone(), now)
            .unwrap(),
        AgentStateReportFold::NoOp
    );
    replay.record_controller_input();
    assert!(
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap()
            .is_none()
    );
    let completed = replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap()
        .unwrap();
    assert_eq!(completed.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(completed.turn_completed_count, 1);
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.apply_agent_state_report(report).unwrap(),
        AgentStateReportFold::NoOp
    );
    assert!(
        replay.has_pending_controller_input(),
        "a duplicate completion is not a new input acknowledgement"
    );
}

#[test]
fn submit_preserves_semantic_activity_attention_and_deadline() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    let mut report = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    report.working_ttl_ms = Some(600_000);
    let working = applied(replay.apply_agent_state_report_at(report, now).unwrap());
    replay.record_controller_input();
    assert!(
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap()
            .is_none()
    );
    assert_eq!(replay.agent_runtime_state(), Some(&working));
    assert!(
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(31))
            .unwrap()
            .is_none()
    );

    let attention = applied(
        replay
            .apply_agent_state_report(state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::ApprovalRequired,
                false,
            ))
            .unwrap(),
    );
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(replay.agent_runtime_state(), Some(&attention));
}

#[test]
fn orchestration_activity_has_the_same_authority_over_controller_input() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let waiting = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::OrchestrationEvent,
        ))
        .unwrap()
        .unwrap();
    replay.record_controller_input();
    assert!(
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap()
            .is_none()
    );
    assert_eq!(replay.agent_runtime_state(), Some(&waiting));
    assert!(replay.has_pending_controller_input());
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::OrchestrationEvent,
        ))
        .unwrap();
    assert!(!replay.has_pending_controller_input());
}

#[test]
fn failed_controller_projection_keeps_written_input_pending() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay.record_controller_input();
    replay
        .agent_runtime_state
        .as_mut()
        .expect("provider-ready fixture has runtime state")
        .revision = u64::MAX;

    assert_eq!(
        replay.observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ControllerInput,
        )),
        Err(TerminalReplayError::StateRevisionExhausted)
    );
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Refused,
        "bytes already written must keep repeated prompt admission closed"
    );
}

#[test]
fn unsubmitted_controller_draft_is_released_by_any_submit_but_not_by_provider_progress() {
    // A plain shell has no runtime state. Its submit must still release the
    // draft guard, while idle replacement keeps its conservative input fact.
    let mut shell = replay_with_limits(TerminalReplayLimits::default());
    assert!(!shell.has_unsubmitted_controller_draft());
    shell.record_controller_write();
    assert!(
        !shell.has_unsubmitted_controller_draft(),
        "control-only traffic is not a draft"
    );
    shell.record_controller_input();
    assert!(shell.has_unsubmitted_controller_draft());
    shell
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert!(!shell.has_unsubmitted_controller_draft());
    assert!(shell.has_pending_controller_input());

    for activity in [AgentRuntimeActivity::Working, AgentRuntimeActivity::Waiting] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        replay.record_controller_input();
        assert!(replay.has_unsubmitted_controller_draft());
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert!(
            replay.has_pending_controller_input(),
            "the submitted turn still awaits its provider report"
        );
        assert!(
            !replay.has_unsubmitted_controller_draft(),
            "a submitted turn is not a draft"
        );
        replay.record_controller_input();
        replay
            .apply_agent_state_report(state_report(activity, AgentRuntimeAttention::None, false))
            .unwrap();
        assert!(
            replay.has_unsubmitted_controller_draft(),
            "provider progress cannot release a newer draft"
        );
        replay.record_controller_write();
        assert!(
            replay.has_unsubmitted_controller_draft(),
            "control-only traffic cannot erase a draft"
        );
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert!(!replay.has_unsubmitted_controller_draft());
    }
}

#[test]
fn counted_draft_follows_inserts_and_erases_and_gives_up_on_input_it_cannot_follow() {
    use ControllerDraft::Empty;
    use ControllerDraftEdit::{EditedUncounted, Erased, InsertedUncounted};
    let counted = |text: &str| ControllerDraft::Counted(DraftText::from(text));
    let typed = ControllerDraftEdit::inserted;
    let bytes = |bytes: &[u8]| {
        let mut text = DraftText::default();
        bytes.iter().for_each(|byte| text.push(*byte));
        text
    };
    let accent = "é".as_bytes();
    // The bytes that complete a character written before them: no new one.
    let completing = || ControllerDraftEdit::Inserted(bytes(&accent[1..]));
    // Whether the uncounted line also holds characters the Host counted.
    let uncounted = |with_counted_text| ControllerDraft::Uncounted { with_counted_text };
    for (before, edit, after) in [
        (Empty, typed("ab"), counted("ab")),
        (counted("ab"), typed("c"), counted("abc")),
        (
            ControllerDraft::Counted(bytes(&[b'a', accent[0]])),
            completing(),
            counted("aé"),
        ),
        (counted("ab"), Erased(1), counted("a")),
        (counted("ab"), Erased(2), Empty),
        // Backspace at the start of the line erases nothing.
        (counted("ab"), Erased(5), Empty),
        (Empty, Erased(3), Empty),
        (Empty, EditedUncounted, Empty),
        (counted("ab"), EditedUncounted, uncounted(true)),
        (Empty, InsertedUncounted, uncounted(false)),
        (counted("ab"), InsertedUncounted, uncounted(true)),
        (uncounted(false), Erased(usize::MAX), uncounted(false)),
        (uncounted(false), EditedUncounted, uncounted(false)),
        (uncounted(false), InsertedUncounted, uncounted(false)),
        (uncounted(false), typed("a"), uncounted(true)),
        (uncounted(false), completing(), uncounted(false)),
        (uncounted(true), Erased(usize::MAX), uncounted(true)),
        (uncounted(true), typed("a"), uncounted(true)),
        (uncounted(true), EditedUncounted, uncounted(true)),
        (Empty, completing(), Empty),
        (counted("a"), Erased(0), counted("a")),
    ] {
        let case = format!("{before:?} then {edit:?}");
        assert_eq!(before.apply(edit), after, "{case}");
    }
}

#[test]
fn a_draft_typed_and_erased_again_releases_both_input_facts() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let target = existing_conversation_prompt_target();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(1), ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.has_unsubmitted_controller_draft());
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );

    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(1), ProgramStatusRead::Settled)
        .unwrap();
    assert!(!replay.has_unsubmitted_controller_draft());
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
    assert_eq!(
        replay
            .snapshot(ScreenSnapshotProfile::Full)
            .unwrap()
            .controller_input_pending,
        Some(false)
    );

    // Erasing an empty line, or moving its cursor, changes nothing.
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(3), ProgramStatusRead::Settled)
        .unwrap();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::EditedUncounted,
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
}

#[test]
fn a_draft_the_host_cannot_count_waits_for_a_submit() {
    use ControllerDraftEdit::{EditedUncounted, Erased, InsertedUncounted};
    for edits in [
        vec![InsertedUncounted],
        vec![ControllerDraftEdit::inserted("ab"), EditedUncounted],
        vec![ControllerDraftEdit::inserted("a"), InsertedUncounted],
    ] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let target = existing_conversation_prompt_target();
        for edit in &edits {
            replay
                .record_controller_draft_edit(edit.clone(), ProgramStatusRead::Settled)
                .unwrap();
        }
        replay
            .record_controller_draft_edit(Erased(usize::MAX), ProgramStatusRead::Settled)
            .unwrap();
        assert!(replay.has_unsubmitted_controller_draft(), "{edits:?}");
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Refused,
            "{edits:?}"
        );
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert!(!replay.has_unsubmitted_controller_draft());
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible
        );
    }
}

#[test]
fn erasing_a_draft_typed_after_a_submit_keeps_waiting_for_the_provider() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let target = existing_conversation_prompt_target();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xxx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap()
            .is_none()
    );
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("x"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(1), ProgramStatusRead::Settled)
        .unwrap();
    assert!(!replay.has_unsubmitted_controller_draft());
    assert!(
        replay.has_pending_controller_input(),
        "the submit still awaits its provider observation"
    );
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
}

#[test]
fn provider_acknowledgement_during_a_draft_settles_the_earlier_submit() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xxx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("x"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(
        replay.has_pending_controller_input(),
        "provider progress cannot consume a newer draft"
    );
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(1), ProgramStatusRead::Settled)
        .unwrap();
    assert!(
        !replay.has_pending_controller_input(),
        "the acknowledged submit leaves nothing pending once the draft is erased"
    );
}

/// The count and the time of the first refusal, which these tests follow;
/// `draft_resolution` follows the draft published beside them.
fn held(count: u64, since_unix_ms: u64) -> Option<(u64, u64)> {
    Some((count, since_unix_ms))
}

fn counts(held: &Option<crate::local_protocol::HeldAgentPromptsProjection>) -> Option<(u64, u64)> {
    held.as_ref().map(|held| (held.count, held.since_unix_ms))
}

#[test]
fn unsent_input_counts_each_prompt_it_holds_once_until_a_submit_releases_them() {
    let (mut replay, idle) = provider_ready_for_agent_prompt();
    let first = AgentPromptKey::of(b"Dure inbox message: 0123456789ab");
    let second = AgentPromptKey::of(b"Dure inbox message: ba9876543210");
    assert_eq!(
        replay.hold_agent_prompt(first, 1_000).unwrap(),
        None,
        "without unsent input a refusal holds nothing back"
    );

    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xxxxx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    let one = replay
        .hold_agent_prompt(first, 1_000)
        .unwrap()
        .expect("the first held prompt is published");
    assert_eq!(counts(&one.held_prompts), held(1, 1_000));
    assert_eq!(one.revision, idle.revision + 1);
    assert_eq!(
        (one.lifecycle, one.activity, one.attention, one.source),
        (idle.lifecycle, idle.activity, idle.attention, idle.source),
        "holding prompts changes nothing the Host knows about the turn"
    );
    assert_eq!(
        replay.hold_agent_prompt(first, 31_000).unwrap(),
        None,
        "a retry of the same prompt is the same message"
    );
    let two = replay.hold_agent_prompt(second, 61_000).unwrap().unwrap();
    assert_eq!(counts(&two.held_prompts), held(2, 1_000));
    assert_eq!(replay.semantic_idle_ms_at(Instant::now()), None);

    let submitted = replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap()
        .expect("a submit that releases held prompts republishes");
    assert_eq!(submitted.held_prompts, None);
    assert_eq!(submitted.revision, two.revision + 1);

    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("x"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    let again = replay.hold_agent_prompt(first, 90_000).unwrap().unwrap();
    assert_eq!(
        counts(&again.held_prompts),
        held(1, 90_000),
        "new unsent input starts its own count"
    );
}

#[test]
fn erasing_unsent_input_releases_the_prompts_it_held() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let prompt = AgentPromptKey::of(b"prompt");
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay.hold_agent_prompt(prompt, 5).unwrap().unwrap();
    let shorter = replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(1), ProgramStatusRead::Settled)
        .unwrap()
        .expect("the shorter draft is published");
    let held = shorter.held_prompts.expect("a character remains");
    assert_eq!(held.count, 1);
    assert_eq!(held.draft.map(|draft| draft.preview).as_deref(), Some("x"));
    let released = replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(1), ProgramStatusRead::Settled)
        .unwrap()
        .expect("an empty line releases them");
    assert_eq!(released.held_prompts, None);
    assert_eq!(replay.hold_agent_prompt(prompt, 6).unwrap(), None);
}

#[test]
fn input_the_host_cannot_count_holds_prompts_until_a_submit() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay.record_controller_input();
    replay
        .hold_agent_prompt(AgentPromptKey::of(b"prompt"), 5)
        .unwrap()
        .unwrap();
    assert_eq!(
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::Erased(usize::MAX),
                ProgramStatusRead::Settled
            )
            .unwrap(),
        None
    );
    assert_eq!(
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap()
            .unwrap()
            .held_prompts,
        None
    );
}

#[test]
fn held_prompts_survive_runtime_reports_but_not_the_agent() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("x"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .hold_agent_prompt(AgentPromptKey::of(b"prompt"), 7)
        .unwrap()
        .unwrap();
    let working = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap()
        .unwrap();
    assert_eq!(counts(&working.held_prompts), held(1, 7));
    let exited = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap()
        .unwrap();
    assert_eq!(exited.held_prompts, None);
}

#[test]
fn a_full_count_stops_growing_instead_of_counting_retries() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("x"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    for index in 0..1024_u32 {
        replay
            .hold_agent_prompt(AgentPromptKey::of(&index.to_be_bytes()), 1)
            .unwrap();
    }
    let full = replay.agent_runtime_state.clone().unwrap();
    assert_eq!(counts(&full.held_prompts), held(1024, 1));
    assert_eq!(
        replay
            .hold_agent_prompt(AgentPromptKey::of(b"one more"), 2)
            .unwrap(),
        None
    );
    assert_eq!(replay.agent_runtime_state, Some(full));
}
