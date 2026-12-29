//! A full-screen startup dialog that a provider draws without reporting
//! OSC 7501 `blocked`, as Codex 0.166.0–0.180.0 does for its model migration
//! prompt when the configured model comes from the user's own config (#5173).
use super::super::terminal_dialog::TERMINAL_DIALOG_GRACE;
use super::*;
use crate::local_protocol::{AgentInputReason, ProgramStatusState};

const MIGRATION_OPT1: &str = "\x1b[2J\x1b[H\r\n  Meet GPT-6 Sol\r\n\r\n  Our latest Sol is more intelligent.\r\n\r\n› 1. Try new model\r\n  2. Use existing model\r\n\r\n  enter/esc confirm · ctrl+c quit";
const MIGRATION_OPT2: &str = "\x1b[2J\x1b[H\r\n  Meet GPT-6 Sol\r\n\r\n  Our latest Sol is more intelligent.\r\n\r\n  1. Try new model\r\n› 2. Use existing model\r\n\r\n  enter/esc confirm · ctrl+c quit";
const NORMAL_PROMPT: &str = "\x1b[2J\x1b[H\r\n  >_ OpenAI Codex (v0.180.0)\r\n\r\n› Ask Codex to do anything\r\n\r\n  GPT-5.5 default · /work\r\n  ← for agents · ? for shortcuts";
const CODEX_IDLE: &str = "\x1b]7501;state=idle:app=codex\x07";
const CODEX_TRUST_BLOCKED: &str = "\x1b]7501;state=blocked:app=codex:kind=permission\x1b\\";
const CODEX_TRUST_CLEAR: &str = "\x1b]7501;state=clear\x1b\\";

fn codex_migration_matcher(provider: &str) -> Option<fn(&str) -> bool> {
    (provider == "codex").then_some(|screen: &str| {
        screen.contains("1. Try new model")
            && screen.contains("2. Use existing model")
            && screen.contains("enter/esc confirm")
    })
}

fn codex_adapter() -> ProgramStatusAdapter {
    ProgramStatusAdapter {
        is_open_review: |_| false,
        ends_turn: |_| false,
        controller_turn: |_, _| None,
        silenced: false,
        menu_row: |_| None,
        limit_menu_heading: |_| None,
        startup_dialog: codex_migration_matcher,
    }
}

fn codex_replay() -> TerminalReplay {
    let mut replay = TerminalReplay::new(fence(), 24, 80, TerminalReplayLimits::default()).unwrap();
    replay.observe_direct_agent_launch();
    replay.read_program_status_with(codex_adapter());
    replay.observe_provider_start(Some(AgentProvider::Codex), None);
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Codex,
        )))
        .unwrap();
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        ))
        .unwrap();
    replay
}

fn assert_raised_dialog(state: &AgentRuntimeStateProjection) {
    assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(state.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(state.input_reason, Some(AgentInputReason::TerminalDialog));
}

#[test]
fn codex_model_migration_dialog_raises_input_required_and_holds_senders_until_closed() {
    for emits_idle in [true, false] {
        let mut replay = codex_replay();
        assert!(!replay.terminal_dialog_open());
        assert!(!replay.input_reserved_for_person());

        let opened = replay.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
        assert!(opened.program_records_changed);
        assert_raised_dialog(
            opened
                .agent_runtime_state
                .as_ref()
                .expect("migration screen raises input_required immediately"),
        );
        assert!(replay.terminal_dialog_open());
        assert!(replay.input_reserved_within(DraftGuardScope::Whole));
        assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
        assert_eq!(
            replay.agent_prompt_admission(&AgentPromptTarget::FreshAgent),
            AgentPromptAdmission::Pending
        );
        assert!(!replay.enter_reaches_agents_line(None));
        assert!(!replay.is_semantically_quiescent());
        assert!(!replay.is_stop_boundary());

        // Redrawing with option 2 selected keeps the dialog open without
        // churning program_records_changed.
        let moved = replay.ingest_output(MIGRATION_OPT2.as_bytes()).unwrap();
        assert!(!moved.program_records_changed);
        assert!(replay.terminal_dialog_open());

        let close_bytes = if emits_idle {
            format!("{CODEX_IDLE}{NORMAL_PROMPT}")
        } else {
            NORMAL_PROMPT.to_string()
        };
        let closed = replay.ingest_output(close_bytes.as_bytes()).unwrap();
        assert!(closed.program_records_changed);
        let state = closed
            .agent_runtime_state
            .as_ref()
            .expect("closing the dialog republishes waiting without attention");
        assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
        assert_eq!(state.attention, AgentRuntimeAttention::None);
        assert_eq!(state.input_reason, None);
        assert!(!replay.terminal_dialog_open());
        assert!(!replay.input_reserved_within(DraftGuardScope::Whole));
        assert!(!replay.input_reserved_within(DraftGuardScope::OverDraft));
    }
}

#[test]
fn person_answering_migration_dialog_leaves_no_stuck_draft_and_preserves_fresh_brief() {
    #[derive(Clone, Copy, Debug)]
    enum Answer {
        Digit,
        ArrowThenEnter,
        Enter,
        Escape,
    }

    for answer in [
        Answer::Digit,
        Answer::ArrowThenEnter,
        Answer::Enter,
        Answer::Escape,
    ] {
        for emits_idle in [true, false] {
            let mut replay = codex_replay();
            replay.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
            let read = ProgramStatusRead::Settled;

            match answer {
                Answer::Digit => {
                    replay.record_controller_key_input();
                    replay
                        .record_controller_draft_edit(ControllerDraftEdit::inserted("2"), read)
                        .unwrap();
                }
                Answer::ArrowThenEnter => {
                    replay.record_controller_key_input();
                    replay
                        .record_controller_draft_edit(ControllerDraftEdit::InsertedUncounted, read)
                        .unwrap();
                    assert!(
                        !replay.has_unsubmitted_controller_draft(),
                        "arrow choosing an option is no draft"
                    );
                    assert_raised_dialog(replay.agent_runtime_state().unwrap());
                    replay.ingest_output(MIGRATION_OPT2.as_bytes()).unwrap();
                    replay.record_controller_key_input();
                    replay
                        .record_controller_submit(SubmitWrite::OrdinaryEnter, read)
                        .unwrap();
                }
                Answer::Enter => {
                    replay.record_controller_key_input();
                    replay
                        .record_controller_submit(SubmitWrite::OrdinaryEnter, read)
                        .unwrap();
                }
                Answer::Escape => {
                    replay.record_controller_key_input();
                    replay.record_controller_interrupt_request().unwrap();
                }
            }

            // Until the screen actually redraws past the dialog, it stays
            // raised and never reports false quiescence or admits senders.
            assert!(
                replay.terminal_dialog_open(),
                "{answer:?} idle={emits_idle}"
            );
            assert!(
                replay.input_reserved_for_person(),
                "{answer:?} idle={emits_idle}"
            );
            assert!(
                !replay.is_semantically_quiescent(),
                "{answer:?} idle={emits_idle}"
            );
            assert!(!replay.is_stop_boundary(), "{answer:?} idle={emits_idle}");
            assert_raised_dialog(replay.agent_runtime_state().unwrap());
            assert!(
                !replay.has_unsubmitted_controller_draft(),
                "{answer:?} must not leave a draft"
            );

            let close_bytes = if emits_idle {
                format!("{CODEX_IDLE}{NORMAL_PROMPT}")
            } else {
                NORMAL_PROMPT.to_string()
            };
            replay.ingest_output(close_bytes.as_bytes()).unwrap();
            assert!(
                !replay.terminal_dialog_open(),
                "{answer:?} idle={emits_idle}"
            );
            assert!(
                !replay.has_unsubmitted_controller_draft(),
                "{answer:?} idle={emits_idle}"
            );
            assert!(
                !replay.has_pending_controller_input(),
                "{answer:?} idle={emits_idle}"
            );
            assert!(
                !replay.input_reserved_for_person(),
                "{answer:?} idle={emits_idle}"
            );
            assert_eq!(
                replay.agent_runtime_state().unwrap().attention,
                AgentRuntimeAttention::None
            );
            assert_eq!(
                replay.agent_prompt_admission(&AgentPromptTarget::FreshAgent),
                AgentPromptAdmission::Eligible,
                "{answer:?} idle={emits_idle} must preserve fresh-brief authority"
            );
        }
    }
}

#[test]
fn windows_managed_codex_launch_publishes_migration_wait_and_admits_brief_after_answer() {
    #[derive(Clone, Copy, Debug)]
    enum Answer {
        Digit,
        ArrowThenEnter,
        Enter,
        Escape,
    }

    for answer in [
        Answer::Digit,
        Answer::ArrowThenEnter,
        Answer::Enter,
        Answer::Escape,
    ] {
        let mut replay =
            TerminalReplay::new(fence(), 24, 80, TerminalReplayLimits::default()).unwrap();
        replay.observe_direct_agent_launch();
        replay.read_program_status_with(codex_adapter());
        replay
            .observe_agent_identity(AgentIdentityObservation::managed_launch(
                AgentProvider::Codex,
            ))
            .unwrap();
        let initial = replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProcessLifecycle,
            ))
            .unwrap();
        assert_eq!(
            initial, None,
            "normal Windows managed launch state stays withheld before startup dialog"
        );

        let opened = replay.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
        assert_raised_dialog(
            opened
                .agent_runtime_state
                .as_ref()
                .expect("Windows managed Codex launch publishes input_required for migration"),
        );
        let target = process_observed_fresh_agent_prompt_target("codex");
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending
        );
        assert!(!replay.is_semantically_quiescent());
        assert!(!replay.is_stop_boundary());

        let quiet = Instant::now() + Duration::from_secs(2);
        let read = replay.read_without_settling(quiet);
        assert_eq!(read, ProgramStatusRead::Settled);
        match answer {
            Answer::Digit => {
                replay.record_controller_key_input();
                replay
                    .record_controller_draft_edit(ControllerDraftEdit::inserted("2"), read)
                    .unwrap();
            }
            Answer::ArrowThenEnter => {
                replay.record_controller_key_input();
                replay
                    .record_controller_draft_edit(ControllerDraftEdit::InsertedUncounted, read)
                    .unwrap();
                replay.ingest_output(MIGRATION_OPT2.as_bytes()).unwrap();
                let quiet_after_move = Instant::now() + Duration::from_secs(2);
                replay.record_controller_key_input();
                replay
                    .record_controller_submit(
                        SubmitWrite::OrdinaryEnter,
                        replay.read_without_settling(quiet_after_move),
                    )
                    .unwrap();
            }
            Answer::Enter => {
                replay.record_controller_key_input();
                replay
                    .record_controller_submit(SubmitWrite::OrdinaryEnter, read)
                    .unwrap();
            }
            Answer::Escape => {
                replay.record_controller_key_input();
                replay.record_controller_interrupt_request().unwrap();
            }
        }

        // Answering must not flip ProcessLifecycle into a 30s Working lease.
        assert_eq!(
            replay.agent_runtime_state.as_ref().unwrap().activity,
            AgentRuntimeActivity::Waiting,
            "{answer:?}"
        );

        // Codex redraws its empty composer without OSC 7501.
        let rule = "─".repeat(80);
        let composer = format!(
            "\x1b[2J\x1b[H\x1b[?25h{rule}\r\n\x1b[1m›\x1b[22m \x1b[2mAsk anything\x1b[0m\r\n{rule}\x1b[2;3H"
        );
        let closed = replay.ingest_output(composer.as_bytes()).unwrap();
        let settled = closed
            .agent_runtime_state
            .as_ref()
            .expect("closing migration clears input_required");
        assert_eq!(settled.activity, AgentRuntimeActivity::Waiting);
        assert_eq!(settled.attention, AgentRuntimeAttention::None);
        assert_eq!(settled.input_reason, None);
        assert!(!replay.is_semantically_quiescent());
        assert!(!replay.is_stop_boundary());
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible,
            "{answer:?} must preserve fresh-brief admission on Windows managed Codex"
        );
    }
}

#[test]
fn non_inserting_and_stray_keys_keep_migration_dialog_raised_and_accept_later_digit() {
    let mut replay = codex_replay();
    replay.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();

    // ArrowRight / non-inserting keys keep input_required raised and leave the
    // dialog unanswered so pressing 2 right after still leaves no draft.
    replay.record_controller_key_input();
    replay
        .record_controller_suggestion_key(ProgramStatusRead::Settled)
        .unwrap();
    assert_raised_dialog(replay.agent_runtime_state().unwrap());
    assert!(!replay.is_semantically_quiescent());
    assert!(!replay.is_stop_boundary());

    // A stray single character marks the dialog answered briefly, stays raised
    // (no false-quiescence window), and once the grace passes with the dialog
    // still visible, a real `2` is consumed cleanly without sticking as a draft.
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("x"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert_raised_dialog(replay.agent_runtime_state().unwrap());
    assert!(replay.terminal_dialog_open());
    assert!(replay.input_reserved_for_person());
    assert!(!replay.is_semantically_quiescent());

    replay
        .expire_agent_runtime_state(Instant::now() + TERMINAL_DIALOG_GRACE + Duration::from_secs(1))
        .unwrap();
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("2"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(
        !replay.has_unsubmitted_controller_draft(),
        "2 after an ignored stray key and grace must not stick as a draft"
    );

    replay.ingest_output(NORMAL_PROMPT.as_bytes()).unwrap();
    assert!(!replay.terminal_dialog_open());
    assert!(!replay.has_pending_controller_input());
    assert!(!replay.has_unsubmitted_controller_draft());
    assert_eq!(
        replay.agent_prompt_admission(&AgentPromptTarget::FreshAgent),
        AgentPromptAdmission::Eligible,
        "ArrowRight on the migration menu must not spend fresh-brief authority"
    );
}

#[test]
fn draft_typed_and_erased_across_screen_close_does_not_strand_dialog_answer() {
    let mut replay = codex_replay();
    replay.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();

    // Person answers `2`, then begins typing `"hi"` before Codex redraws.
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("2"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("hi"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(replay.has_unsubmitted_controller_draft());

    // Screen redraws to composer without OSC 7501 `idle`.
    replay.ingest_output(NORMAL_PROMPT.as_bytes()).unwrap();
    assert!(!replay.terminal_dialog_open());
    assert!(replay.has_unsubmitted_controller_draft());

    // Person erases `"hi"` back to empty: the earlier DialogAnswer was already
    // acknowledged when the migration dialog closed, so nothing is stranded.
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(2), ProgramStatusRead::Settled)
        .unwrap();
    assert!(!replay.has_unsubmitted_controller_draft());
    assert!(!replay.has_pending_controller_input());
    assert!(replay.is_semantically_quiescent());

    // Stray `x` followed by Down + Enter (`UncountedInDialog`) also clears on
    // screen-only close.
    let mut uncounted = codex_replay();
    uncounted.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    uncounted.record_controller_key_input();
    uncounted
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("x"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    uncounted.record_controller_key_input();
    uncounted
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Settled,
        )
        .unwrap();
    uncounted.record_controller_key_input();
    uncounted
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    uncounted.ingest_output(NORMAL_PROMPT.as_bytes()).unwrap();
    assert!(!uncounted.has_pending_controller_input());
    assert!(uncounted.is_semantically_quiescent());
}

#[test]
fn windows_read_without_settling_treats_quiet_migration_dialog_as_settled_until_answered() {
    let mut replay = codex_replay();
    replay.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    let quiet = Instant::now() + Duration::from_secs(2);
    assert_eq!(
        replay.read_without_settling(quiet),
        ProgramStatusRead::Settled
    );

    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("2"),
            replay.read_without_settling(quiet),
        )
        .unwrap();
    assert!(!replay.has_unsubmitted_controller_draft());
    // Subsequent typing right after the answer is kept as the person's draft.
    assert_eq!(
        replay.read_without_settling(quiet),
        ProgramStatusRead::Unsettled
    );
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("hi"),
            replay.read_without_settling(quiet),
        )
        .unwrap();
    assert!(replay.has_unsubmitted_controller_draft());
}

#[test]
fn folder_trust_followed_by_migration_dialog_keeps_keys_held_without_gap() {
    let mut replay = codex_replay();
    replay
        .ingest_output(format!("{CODEX_TRUST_BLOCKED}Folder access").as_bytes())
        .unwrap();
    assert!(replay.terminal_dialog_open());

    let transition = replay
        .ingest_output(format!("{CODEX_TRUST_CLEAR}{MIGRATION_OPT1}").as_bytes())
        .unwrap();
    assert!(replay.terminal_dialog_open());
    assert!(replay.input_reserved_for_person());
    assert_raised_dialog(
        transition
            .agent_runtime_state
            .as_ref()
            .expect("migration dialog raises immediately after folder trust clears"),
    );
}

#[test]
fn launch_provider_and_late_identities_guard_migration_dialog() {
    // Managed Unix launch before first process inspection: agent_identity is None,
    // launch_provider is Codex.
    let mut managed =
        TerminalReplay::new(fence(), 24, 80, TerminalReplayLimits::default()).unwrap();
    managed.read_program_status_with(codex_adapter());
    managed
        .observe_agent_identity(AgentIdentityObservation::process_inspection(None))
        .unwrap();
    managed.observe_provider_start(Some(AgentProvider::Codex), None);
    managed.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    assert!(managed.terminal_dialog_open());
    assert!(managed.input_reserved_for_person());

    // Shell launch where Codex draws before process inspection identifies it.
    let mut shell = TerminalReplay::new(fence(), 24, 80, TerminalReplayLimits::default()).unwrap();
    shell.read_program_status_with(codex_adapter());
    shell.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    assert!(!shell.terminal_dialog_open());
    shell
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Codex,
        )))
        .unwrap();
    assert!(shell.terminal_dialog_open());
    let published = shell
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap()
        .unwrap();
    assert_raised_dialog(&published);

    // Conversation identity arriving after the migration screen also guards it.
    let mut conv = TerminalReplay::new(fence(), 24, 80, TerminalReplayLimits::default()).unwrap();
    conv.read_program_status_with(codex_adapter());
    conv.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    assert!(!conv.terminal_dialog_open());
    conv.observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
        "codex",
        "conv-1",
        ProviderConversationIdentitySource::ProviderEvent,
    ))
    .unwrap();
    assert!(conv.terminal_dialog_open());
}

#[test]
fn stop_reading_output_and_recovered_checkpoint_never_reopen_startup_dialog() {
    // stop_reading_output permanently disables screen rescans on frozen output.
    let mut stopped = codex_replay();
    stopped.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    assert!(stopped.terminal_dialog_open());
    stopped.stop_reading_output();
    assert!(!stopped.terminal_dialog_open());
    stopped
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Codex,
        )))
        .unwrap();
    assert!(!stopped.terminal_dialog_open());

    // restore_checkpoint carries a predecessor's frozen migration screen at
    // output_seq == 0; observe_provider_start must not treat it as live.
    let mut predecessor = codex_replay();
    predecessor
        .ingest_output(MIGRATION_OPT1.as_bytes())
        .unwrap();
    let snapshot = predecessor.snapshot(ScreenSnapshotProfile::Full).unwrap();
    let recovered = RecoveredPresentation {
        source_fence: snapshot.fence.clone(),
        sequence_through: snapshot.sequence_through,
        captured_unix_ms: 1_700_000_000_000,
        truncated: snapshot.truncated,
    };
    let mut successor_fence = fence();
    successor_fence.terminal_epoch = "epoch-2".into();
    let mut successor =
        TerminalReplay::new(successor_fence, 24, 80, TerminalReplayLimits::default()).unwrap();
    successor
        .restore_presentation(
            recovered,
            snapshot.rows,
            snapshot.columns,
            &snapshot.repaint_bytes,
        )
        .unwrap();
    successor.read_program_status_with(codex_adapter());
    successor.observe_provider_start(Some(AgentProvider::Codex), None);
    successor
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Codex,
        )))
        .unwrap();
    assert!(
        !successor.terminal_dialog_open(),
        "predecessor pixels at output_seq 0 must not open startup dialog"
    );
}

#[test]
fn synchronized_update_keeps_migration_dialog_steady_mid_redraw() {
    let mut replay = codex_replay();
    replay.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    assert!(replay.terminal_dialog_open());

    // Mid-frame screen clear inside synchronized update must not drop the guard.
    replay.ingest_output(b"\x1b[?2026h\x1b[2J").unwrap();
    assert!(replay.terminal_dialog_open());
    assert!(replay.input_reserved_for_person());

    // Closing the frame with Codex's normal prompt ends the dialog.
    replay
        .ingest_output(format!("{NORMAL_PROMPT}\x1b[?2026l").as_bytes())
        .unwrap();
    assert!(!replay.terminal_dialog_open());
    assert!(!replay.input_reserved_for_person());
}

#[test]
fn past_start_latches_across_osc_reset_and_turn_activity() {
    // OSC 7501 idle latches past start even after a full terminal reset clears
    // program status records.
    let mut replay = codex_replay();
    replay
        .ingest_output(format!("{CODEX_IDLE}{NORMAL_PROMPT}").as_bytes())
        .unwrap();
    assert_eq!(
        replay
            .agent_runtime_state()
            .unwrap()
            .program_status
            .as_ref()
            .map(|s| s.state),
        Some(ProgramStatusState::Idle)
    );
    replay.ingest_output(b"\x1bc").unwrap();
    replay.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    assert!(!replay.terminal_dialog_open());
    assert!(!replay.input_reserved_for_person());
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention,
        AgentRuntimeAttention::None
    );

    // Without OSC 7501 (e.g. Windows ConPTY dropping it), a provider-reported
    // working turn also latches past start.
    let mut no_osc = codex_replay();
    no_osc
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        ))
        .unwrap();
    no_osc
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        ))
        .unwrap();
    no_osc.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    assert!(!no_osc.terminal_dialog_open());
    assert!(!no_osc.input_reserved_for_person());
}

#[test]
fn another_provider_and_agent_exit_never_hold_migration_dialog() {
    let mut claude = TerminalReplay::new(fence(), 24, 80, TerminalReplayLimits::default()).unwrap();
    claude.read_program_status_with(codex_adapter());
    claude.observe_provider_start(Some(AgentProvider::Claude), None);
    claude
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Claude,
        )))
        .unwrap();
    claude.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    assert!(!claude.terminal_dialog_open());

    let mut codex = codex_replay();
    codex.ingest_output(MIGRATION_OPT1.as_bytes()).unwrap();
    assert!(codex.terminal_dialog_open());
    codex
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap();
    assert!(!codex.terminal_dialog_open());
    assert!(!codex.input_reserved_for_person());
}
