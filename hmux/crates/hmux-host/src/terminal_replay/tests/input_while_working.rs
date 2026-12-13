use super::*;

fn while_working_prompt_target() -> AgentPromptTarget {
    AgentPromptTarget::ExistingConversation {
        expected_provider_id: "codex".into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: true,
        limit_hold_until_unix_ms: None,
    }
}

fn working_report() -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    report.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
    report
}

fn attention_report(attention: AgentRuntimeAttention) -> AgentStateReportObservation {
    state_report(AgentRuntimeActivity::Waiting, attention, false)
}

/// The program's own report about itself, through OSC 7501.
fn program_reports(replay: &mut TerminalReplay, state: &str) {
    replay
        .ingest_output(format!("\x1b]7501;state={state}:app=claude-code\x07").as_bytes())
        .unwrap();
}

/// A provider whose prompt takes typed input during a turn (it queues the
/// text or steers the turn with it) is sent to while it works, as a person
/// typing in its terminal could. The turn itself is unchanged: the pane
/// stays busy for every idle operation.
#[test]
fn a_prompt_for_a_provider_that_takes_input_while_working_is_admitted_during_the_turn() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(working_report(), now)
        .unwrap();
    program_reports(&mut replay, "working");
    let working = replay.agent_runtime_state().unwrap().clone();

    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Refused
    );
    let target = while_working_prompt_target();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
    assert_eq!(replay.prepare_agent_prompt(&target), Some(working.revision));
    assert_eq!(replay.agent_runtime_state(), Some(&working));
    assert!(!replay.is_semantically_quiescent());
}

/// An inbox wake to such a provider is admitted during the turn too, even
/// when its sender knows a limit reset still ahead: a turn that runs has not
/// stopped at that limit, so there is nothing to hold it for.
#[test]
fn an_agent_message_with_a_known_limit_reset_is_admitted_during_a_running_turn() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .apply_agent_state_report_at(working_report(), Instant::now())
        .unwrap();
    program_reports(&mut replay, "working");
    let wake = AgentPromptTarget::ExistingConversation {
        expected_provider_id: "codex".into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: true,
        limit_hold_until_unix_ms: Some(u64::MAX),
    };
    assert_eq!(
        replay.agent_prompt_admission(&wake),
        AgentPromptAdmission::Eligible
    );
}

/// Text and Enter would answer a question or approval, so any attention
/// refuses the prompt during a turn as it does at a ready prompt.
#[test]
fn input_while_working_never_answers_an_open_question_or_approval() {
    for attention in [
        AgentRuntimeAttention::ApprovalRequired,
        AgentRuntimeAttention::InputRequired,
    ] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(working_report(), now)
            .unwrap();
        replay
            .apply_agent_state_report_at(attention_report(attention), now)
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&while_working_prompt_target()),
            AgentPromptAdmission::Refused,
            "{attention:?}"
        );
    }
}

/// During a turn only the program's own word that it is working admits the
/// prompt. A provider reports a dialog after drawing it, and some dialogs
/// never, so a program that reports nothing, or anything else, refuses:
/// Enter would confirm whatever the dialog has selected.
#[test]
fn input_while_working_needs_the_program_to_say_it_is_working() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let target = while_working_prompt_target();
    replay
        .apply_agent_state_report_at(working_report(), Instant::now())
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused,
        "no program status"
    );
    for state in ["idle", "done", "error"] {
        program_reports(&mut replay, state);
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Refused,
            "{state}"
        );
    }
    program_reports(&mut replay, "working");
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
}

/// The person's unsent text in the terminal holds the prompt back, and so
/// does input submitted during the turn until a provider report shows the
/// provider read it.
#[test]
fn input_while_working_waits_for_the_persons_draft_and_unread_submit() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let target = while_working_prompt_target();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(working_report(), now)
        .unwrap();
    program_reports(&mut replay, "working");

    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xxx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(3), ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );

    // The admitted prompt's own Enter is input submitted over this turn.
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
    // The provider's next report (Claude Code runs UserPromptSubmit for a
    // message it steers into the turn) acknowledges it.
    replay
        .apply_agent_state_report_at(working_report(), now)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
}

/// A dialog the program itself reports open (a permission, a question, a
/// sign-in, an announcement) would take typed text as its answer, even one
/// its provider adapter never reported: no prompt to the running
/// conversation is written then, at a ready prompt or during a turn. The
/// prompt takes it again once the program reports it moved past the dialog.
#[test]
fn no_prompt_is_typed_into_a_dialog_the_program_reports_open() {
    for (activity, target) in [
        (
            AgentRuntimeActivity::Waiting,
            existing_conversation_prompt_target(),
        ),
        (AgentRuntimeActivity::Working, while_working_prompt_target()),
    ] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let mut report = working_report();
        if activity == AgentRuntimeActivity::Waiting {
            report = state_report(activity, AgentRuntimeAttention::None, false);
        }
        replay
            .apply_agent_state_report_at(report, Instant::now())
            .unwrap();
        program_reports(&mut replay, "blocked");
        assert_eq!(
            replay.agent_runtime_state().unwrap().attention,
            AgentRuntimeAttention::None,
            "the program's report changes no Host semantics"
        );
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Refused,
            "{activity:?}"
        );

        program_reports(&mut replay, "working");
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible,
            "{activity:?}"
        );
    }
}

/// A fresh agent's one-shot brief waits out a dialog the program reports
/// open instead of answering it: a program may open one before its first
/// turn (Claude Code's auto-mode offer). The brief is admitted once the
/// program reports it moved on, whichever readiness the brief started from.
#[test]
fn a_fresh_brief_waits_for_a_dialog_the_program_reports_open() {
    let mut provider_ready = replay_with_limits(TerminalReplayLimits::default());
    provider_ready
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    let mut process_observed = replay_with_limits(TerminalReplayLimits::default());
    process_observed
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Codex,
        )))
        .unwrap();
    process_observed
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    for (mut replay, target) in [
        (provider_ready, fresh_agent_prompt_target()),
        (
            process_observed,
            process_observed_fresh_agent_prompt_target("codex"),
        ),
    ] {
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible,
            "{target:?}"
        );

        program_reports(&mut replay, "blocked");
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending,
            "{target:?} waits, not refused: its one attempt is still ahead"
        );
        assert_eq!(replay.prepare_agent_prompt(&target), None, "{target:?}");

        program_reports(&mut replay, "idle");
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible,
            "{target:?}"
        );
    }
}

/// The person's keys that answer a dialog the program reports open (an arrow
/// choosing an option, then a bare Enter, or the option's digit alone) begin
/// no conversation. Where the provider reports its turns, a fresh brief
/// waiting out that dialog keeps its one attempt and is admitted once the
/// program rests. Where only the agent's process is observed, the answer
/// becomes the runtime's working state, as before, and refuses the brief at
/// once instead of leaving it to wait out its budget. Text the person types
/// past one character is a conversation the brief no longer starts.
#[test]
fn keys_answering_a_reported_dialog_keep_a_fresh_brief_waiting_where_turns_are_reported() {
    let provider_ready = || {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        program_reports(&mut replay, "blocked");
        (replay, fresh_agent_prompt_target())
    };
    let process_observed = || {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        replay
            .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
                AgentProvider::Codex,
            )))
            .unwrap();
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProcessLifecycle,
            ))
            .unwrap();
        program_reports(&mut replay, "blocked");
        (replay, process_observed_fresh_agent_prompt_target("codex"))
    };

    for (start, after_enter) in [
        (
            provider_ready as fn() -> (TerminalReplay, AgentPromptTarget),
            AgentPromptAdmission::Pending,
        ),
        (process_observed, AgentPromptAdmission::Refused),
    ] {
        let (mut answered, target) = start();
        answered
            .record_controller_draft_edit(
                ControllerDraftEdit::InsertedUncounted,
                ProgramStatusRead::Settled,
            )
            .unwrap();
        assert_eq!(
            answered.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending,
            "{target:?}: an arrow choosing an option"
        );
        answered
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert_eq!(
            answered.agent_prompt_admission(&target),
            after_enter,
            "{target:?}: the Enter that answers the dialog"
        );
        program_reports(&mut answered, "idle");
        let at_rest = if after_enter == AgentPromptAdmission::Pending {
            AgentPromptAdmission::Eligible
        } else {
            AgentPromptAdmission::Refused
        };
        assert_eq!(
            answered.agent_prompt_admission(&target),
            at_rest,
            "{target:?}"
        );

        let (mut digit, target) = start();
        digit
            .record_controller_draft_edit(
                ControllerDraftEdit::inserted("2"),
                ProgramStatusRead::Settled,
            )
            .unwrap();
        assert_eq!(
            digit.agent_prompt_admission(&target),
            after_enter,
            "{target:?}: the digit that answers the dialog"
        );
        program_reports(&mut digit, "idle");
        assert_eq!(digit.agent_prompt_admission(&target), at_rest, "{target:?}");

        let (mut typed, target) = start();
        typed
            .record_controller_draft_edit(
                ControllerDraftEdit::inserted("xy"),
                ProgramStatusRead::Settled,
            )
            .unwrap();
        program_reports(&mut typed, "idle");
        assert_eq!(
            typed.agent_prompt_admission(&target),
            AgentPromptAdmission::Refused,
            "{target:?}"
        );
    }
}

/// Claude's hooks reach the Host as state reports. After the person's arrow
/// and Enter answer a reported dialog, a report of a turn says that the Enter
/// started one after all: UserPromptSubmit (working) or a Stop for a
/// completed turn consumes the brief's attempt. SessionStart, a report of
/// rest, does not.
#[test]
fn a_turn_reported_after_a_dialog_answer_consumes_the_fresh_brief() {
    let target = fresh_agent_prompt_target();
    let waiting = || {
        state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        )
    };
    let stop = || {
        state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        )
    };
    for (case, reports, expected) in [
        (
            "UserPromptSubmit, then rest",
            vec![working_report(), waiting()],
            AgentPromptAdmission::Refused,
        ),
        (
            "a Stop for a completed turn",
            vec![stop()],
            AgentPromptAdmission::Refused,
        ),
        (
            "SessionStart",
            vec![waiting()],
            AgentPromptAdmission::Eligible,
        ),
    ] {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        program_reports(&mut replay, "blocked");
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::InsertedUncounted,
                ProgramStatusRead::Settled,
            )
            .unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        let now = Instant::now();
        for report in reports {
            replay.apply_agent_state_report_at(report, now).unwrap();
        }
        program_reports(&mut replay, "idle");
        assert_eq!(replay.agent_prompt_admission(&target), expected, "{case}");
    }
}
