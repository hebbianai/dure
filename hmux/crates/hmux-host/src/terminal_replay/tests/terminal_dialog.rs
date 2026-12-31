use super::super::terminal_dialog::TERMINAL_DIALOG_GRACE;
use super::*;
use crate::local_protocol::{AgentInputReason, ProgramStatusState};

const DIALOG: &[u8] = b"\x1b]7501;state=blocked:app=claude-code\x07";

fn reported(ingested: IngestedTerminalOutput) -> AgentRuntimeStateProjection {
    ingested
        .agent_runtime_state
        .expect("the program's status change is published")
}

fn status_state(projection: &AgentRuntimeStateProjection) -> Option<ProgramStatusState> {
    projection
        .program_status
        .as_ref()
        .map(|status| status.state)
}

fn person_wait(
    projection: &AgentRuntimeStateProjection,
) -> (
    AgentRuntimeActivity,
    AgentRuntimeAttention,
    Option<AgentInputReason>,
) {
    (
        projection.activity,
        projection.attention,
        projection.input_reason,
    )
}

const DIALOG_WAIT: (
    AgentRuntimeActivity,
    AgentRuntimeAttention,
    Option<AgentInputReason>,
) = (
    AgentRuntimeActivity::Waiting,
    AgentRuntimeAttention::InputRequired,
    Some(AgentInputReason::TerminalDialog),
);

/// Opens a dialog nothing reports and lets its grace pass.
fn raise_dialog(replay: &mut TerminalReplay) -> (AgentRuntimeStateProjection, Instant) {
    let reported = reported(replay.ingest_output(DIALOG).unwrap());
    assert_eq!(
        reported.attention,
        AgentRuntimeAttention::None,
        "within its grace the dialog is the program's status only"
    );
    let opened = Instant::now();
    assert!(replay.expire_agent_runtime_state(opened).unwrap().is_none());
    let raised = replay
        .expire_agent_runtime_state(opened + TERMINAL_DIALOG_GRACE)
        .unwrap()
        .expect("the grace is up");
    assert_eq!(raised.revision, reported.revision + 1);
    (raised, opened)
}

// The short lines from the terminal recording in #5384. The text above the
// choices wraps, and the recording omits any blank rows.
const RESUME_MENU: &str = concat!(
    "  This session is 1h 47m old and 353.4k tokens.\r\n",
    "  Resuming the full session uses a lot of your usage limits. Resuming from a\r\n",
    "  summary uses less.\r\n\r\n",
    "  ❯ 1. Resume from summary (instant, recommended)\r\n",
    "    2. Resume full session as-is\r\n",
    "    3. Don't ask again\r\n\r\n",
    "  enter to confirm · esc to cancel",
);

fn with_menu(provider: AgentProvider, screen: &str) -> TerminalReplay {
    let mut replay = TerminalReplay::new(fence(), 16, 80, TerminalReplayLimits::default()).unwrap();
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(provider)))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    replay.ingest_output(screen.as_bytes()).unwrap();
    replay
}

#[test]
fn resume_choice_is_named_only_while_the_dialog_is_open() {
    let mut replay = with_menu(AgentProvider::Claude, RESUME_MENU);
    assert_eq!(replay.agent_runtime_state().unwrap().input_reason, None);
    let (raised, _) = raise_dialog(&mut replay);
    assert_eq!(
        raised.input_reason.map(AgentInputReason::as_str),
        Some("resume_choice")
    );
    assert_eq!(raised.attention, AgentRuntimeAttention::InputRequired);
    assert!(raised.question_request.is_none());
    assert!(replay.input_reserved_for_person());
    let id = raised.attention_id.as_deref().unwrap();
    assert!(!admits(&replay, "stale", "Enter"));
    for other in ["1", "3", "Escape", "ArrowDown"] {
        assert!(!admits(&replay, id, other));
    }
    assert!(!admits(&replay, "stale", "2"));
    assert!(admits(&replay, id, "Enter"));
    assert!(admits(&replay, id, "2"));
    replay.record_controller_key_input();
    assert!(!admits(&replay, id, "2"));
    assert!(!admits(&replay, id, "Enter"));
    let closed = reported(replay.ingest_output(b"\x1b]7501;state=idle\x07").unwrap());
    assert_eq!(closed.input_reason, None);
    assert_eq!(closed.attention, AgentRuntimeAttention::None);
    assert!(!admits(&replay, id, "Enter"));
}

#[test]
fn resume_choice_with_the_pointer_elsewhere_waits_for_the_person_in_the_terminal() {
    for choice in ["2.", "3."] {
        let moved = RESUME_MENU
            .replace("❯ 1.", "  1.")
            .replace(&format!("  {choice}"), &format!("❯ {choice}"));
        let mut replay = with_menu(AgentProvider::Claude, &moved);
        let (raised, _) = raise_dialog(&mut replay);
        assert_eq!(
            raised.input_reason.map(AgentInputReason::as_str),
            Some("resume_choice")
        );
        for key in ["Enter", "2"] {
            assert!(!admits(
                &replay,
                raised.attention_id.as_deref().unwrap(),
                key
            ));
        }
    }
}

#[test]
fn a_silent_start_at_the_resume_choice_takes_one_answer_only_on_the_default() {
    use super::super::start_hold::{StartEnd, StartObstacle, UNNAMED_OBSTACLE_GRACE};
    use super::start_hold::start_behind;

    for (screen, allowed) in [
        (RESUME_MENU.to_owned(), true),
        (RESUME_MENU.replace(" (instant, recommended)", ""), true),
        (
            RESUME_MENU.replace("❯ 1.", "  1.").replace("  2.", "❯ 2."),
            false,
        ),
        (
            RESUME_MENU.replace("❯ 1.", "  1.").replace("  3.", "❯ 3."),
            false,
        ),
        (format!("{RESUME_MENU}\r\n❯ "), false),
        (format!("{RESUME_MENU}\r\n  Another question?"), false),
    ] {
        let mut replay = with_menu(AgentProvider::Claude, &screen);
        replay.expect_start(
            Instant::now() - UNNAMED_OBSTACLE_GRACE,
            start_behind(StartObstacle::Unnamed, StartEnd::ProgramStatus),
        );
        let raised = replay
            .expire_agent_runtime_state(Instant::now())
            .unwrap()
            .unwrap();
        assert_eq!(raised.attention, AgentRuntimeAttention::InputRequired);
        assert!(replay.input_reserved_for_person());
        let id = raised.attention_id.as_deref().unwrap();
        for key in ["Enter", "2"] {
            assert_eq!(admits(&replay, id, key), allowed, "{screen}");
        }
        if screen == RESUME_MENU {
            replay.ingest_output(b"\r\n  Another question?").unwrap();
            assert!(!admits(&replay, id, "Enter"), "recheck the live screen");
            assert!(!admits(&replay, id, "2"));
            replay.expire_agent_runtime_state(Instant::now()).unwrap();
            assert_eq!(
                replay.agent_runtime_state().unwrap().input_reason,
                Some(AgentInputReason::StartHeld)
            );
        }
        replay.record_controller_key_input();
        assert!(!admits(&replay, id, "Enter"));
        assert!(!admits(&replay, id, "2"));
    }
}

#[test]
fn windows_managed_launch_shows_the_resume_choice_before_the_first_report() {
    use super::super::start_hold::{StartEnd, StartObstacle, UNNAMED_OBSTACLE_GRACE};
    use super::start_hold::start_behind;

    let mut replay = TerminalReplay::new(fence(), 16, 80, TerminalReplayLimits::default()).unwrap();
    replay.observe_direct_agent_launch();
    replay.observe_provider_start(
        Some(AgentProvider::Claude),
        Some(start_behind(
            StartObstacle::Unnamed,
            StartEnd::ProgramStatusOrReport,
        )),
    );
    replay
        .observe_agent_identity(AgentIdentityObservation::managed_launch(
            AgentProvider::Claude,
        ))
        .unwrap();
    replay
        .observe_agent_runtime_state_at(
            AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProcessLifecycle),
            Instant::now() - UNNAMED_OBSTACLE_GRACE,
        )
        .unwrap();
    assert!(replay.agent_runtime_state().is_none());
    replay.ingest_output(RESUME_MENU.as_bytes()).unwrap();
    replay.expire_agent_runtime_state(Instant::now()).unwrap();
    let raised = replay.agent_runtime_state().expect("publish the menu");
    assert_eq!(raised.input_reason, Some(AgentInputReason::ResumeChoice));
    assert!(!replay.is_semantically_quiescent());
    let id = raised.attention_id.clone().unwrap();
    assert!(admits(&replay, &id, "Enter"));
    replay.ingest_output(b"\x1b[?2026h").unwrap();
    replay.expire_agent_runtime_state(Instant::now()).unwrap();
    assert!(!admits(&replay, &id, "Enter"));
    replay.ingest_output(b"\x1b[?2026l").unwrap();
    replay.expire_agent_runtime_state(Instant::now()).unwrap();
    assert!(admits(&replay, &id, "Enter"));
}

#[test]
fn a_resume_choice_repaint_does_not_forget_a_key() {
    let mut replay = with_menu(AgentProvider::Claude, RESUME_MENU);
    let (raised, opened) = raise_dialog(&mut replay);
    let id = raised.attention_id.as_deref().unwrap();
    replay.record_controller_key_input();
    for paint in [
        "\x1b[?2026h\x1b[2J\x1b[H".to_owned(),
        format!("{RESUME_MENU}\x1b[?2026l"),
        format!("\x1b[2J\x1b[H{RESUME_MENU}"),
    ] {
        replay.ingest_output(paint.as_bytes()).unwrap();
        replay
            .expire_agent_runtime_state(opened + TERMINAL_DIALOG_GRACE)
            .unwrap();
        let current = replay.agent_runtime_state().unwrap();
        assert_eq!(current.input_reason, Some(AgentInputReason::ResumeChoice));
        assert_eq!(current.attention_id, raised.attention_id);
        assert!(!admits(&replay, id, "Enter"));
        assert!(!admits(&replay, id, "2"));
    }
    // Without synchronized output, the poll can see a blank screen between
    // clear and repaint. The old id expires, but the same dialog holds keys.
    replay.ingest_output(b"\x1b[2J\x1b[H").unwrap();
    replay
        .expire_agent_runtime_state(opened + TERMINAL_DIALOG_GRACE)
        .unwrap();
    assert_eq!(
        person_wait(replay.agent_runtime_state().unwrap()),
        DIALOG_WAIT
    );
    replay.ingest_output(RESUME_MENU.as_bytes()).unwrap();
    replay
        .expire_agent_runtime_state(opened + TERMINAL_DIALOG_GRACE)
        .unwrap();
    let redrawn = replay.agent_runtime_state().unwrap();
    assert_eq!(redrawn.input_reason, Some(AgentInputReason::ResumeChoice));
    assert_ne!(redrawn.attention_id, raised.attention_id);
    assert!(!admits(
        &replay,
        redrawn.attention_id.as_deref().unwrap(),
        "Enter"
    ));
}

#[test]
fn resume_choice_needs_all_four_lines_at_the_end_of_the_right_terminal() {
    for screen in [
        RESUME_MENU.replace("1. Resume from summary", "1. Resume"),
        RESUME_MENU.replace("2. Resume full session as-is", "2. Start again"),
        RESUME_MENU.replace("3. Don't ask again", ""),
        RESUME_MENU.replace("enter to confirm · esc to cancel", ""),
        RESUME_MENU.replace('❯', " "),
        format!("{RESUME_MENU}\r\n  Another question?"),
    ] {
        let mut replay = with_menu(AgentProvider::Claude, &screen);
        assert_eq!(person_wait(&raise_dialog(&mut replay).0), DIALOG_WAIT);
    }
    let mut other = with_menu(AgentProvider::Codex, RESUME_MENU);
    assert_eq!(person_wait(&raise_dialog(&mut other).0), DIALOG_WAIT);
}

#[test]
fn a_dialog_nothing_reports_is_an_input_wait_until_the_program_closes_it() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let (raised, opened) = raise_dialog(&mut replay);
    assert_eq!(person_wait(&raised), DIALOG_WAIT);
    assert!(raised.attention_id.is_some());
    assert_eq!(status_state(&raised), Some(ProgramStatusState::Blocked));
    assert_eq!(replay.agent_runtime_state(), Some(&raised));
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Refused
    );
    assert!(!replay.is_semantically_quiescent());
    assert!(
        replay
            .expire_agent_runtime_state(opened + 2 * TERMINAL_DIALOG_GRACE)
            .unwrap()
            .is_none(),
        "one dialog is raised once"
    );

    let closed = reported(replay.ingest_output(b"\x1b]7501;state=done\x07").unwrap());
    assert_eq!(closed.revision, raised.revision + 1);
    assert_eq!(
        (
            closed.activity,
            closed.attention,
            closed.attention_id,
            closed.input_reason
        ),
        (
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            None,
            None
        )
    );
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Eligible
    );
    assert!(replay.is_semantically_quiescent());
}

/// Claude Code's auto-mode offer at launch is reported before the Host sees
/// the agent start (#901). The agent keeps that report, so the dialog waits
/// its grace from when it opened, not from the start, and is raised like any
/// other.
#[test]
fn a_dialog_the_agent_reported_before_the_host_saw_it_start_is_raised() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.ingest_output(b"\x1b]7501;?\x1b\\").unwrap();
    replay.ingest_output(DIALOG).unwrap();
    let opened = Instant::now();
    let started = replay
        .observe_agent_runtime_state_at(
            AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
            opened + TERMINAL_DIALOG_GRACE / 2,
        )
        .unwrap()
        .unwrap();
    assert_eq!(status_state(&started), Some(ProgramStatusState::Blocked));
    assert_eq!(started.attention, AgentRuntimeAttention::None);

    let raised = replay
        .expire_agent_runtime_state(opened + TERMINAL_DIALOG_GRACE)
        .unwrap()
        .expect("the grace counts from the report");
    assert_eq!(person_wait(&raised), DIALOG_WAIT);
}

#[test]
fn a_new_prompt_mark_closes_the_dialog_too() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    raise_dialog(&mut replay);
    let closed = reported(replay.ingest_output(b"\x1b]133;A\x07").unwrap());
    assert_eq!(closed.attention, AgentRuntimeAttention::None);
    assert_eq!(closed.program_status, None);
}

#[test]
fn a_provider_report_of_the_same_prompt_raises_its_own_attention_instead() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    reported(
        replay
            .ingest_output(b"\x1b]7501;state=blocked:kind=permission\x07")
            .unwrap(),
    );
    let opened = Instant::now();
    let approval = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::ApprovalRequired,
                    false,
                ),
                opened,
            )
            .unwrap(),
    );
    assert_eq!(approval.input_reason, None);
    assert!(
        replay
            .expire_agent_runtime_state(opened + TERMINAL_DIALOG_GRACE)
            .unwrap()
            .is_none(),
        "the provider's approval is the person-wait"
    );
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention,
        AgentRuntimeAttention::ApprovalRequired
    );

    // The approval is answered. The provider's `working` arrives before the
    // program reports its own, so the dialog it still reports waits a grace
    // from the answer instead of flickering back as a wait.
    let answered = opened + TERMINAL_DIALOG_GRACE;
    let after = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                ),
                answered,
            )
            .unwrap(),
    );
    assert_eq!(
        (after.activity, after.attention, after.input_reason),
        (
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            None
        )
    );
    assert!(
        replay
            .expire_agent_runtime_state(answered + TERMINAL_DIALOG_GRACE / 2)
            .unwrap()
            .is_none()
    );
    // A program that still reports it a grace later shows a dialog of its own.
    let lasting = replay
        .expire_agent_runtime_state(answered + TERMINAL_DIALOG_GRACE)
        .unwrap()
        .expect("the dialog outlasted its grace");
    assert_eq!(person_wait(&lasting), DIALOG_WAIT);
    assert_ne!(lasting.attention_id, approval.attention_id);

    let resumed = reported(
        replay
            .ingest_output(b"\x1b]7501;state=working\x07")
            .unwrap(),
    );
    assert_eq!(
        (resumed.activity, resumed.attention, resumed.input_reason),
        (
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            None
        ),
        "the turn the provider reported resumes"
    );
}

/// The person answers a raised dialog and the program draws a permission
/// prompt at once, with no rest between. That prompt is another dialog: it
/// waits its own grace, so the provider's approval raises its own episode
/// and is announced as one.
#[test]
fn a_permission_prompt_that_replaces_a_dialog_gets_its_own_approval() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let (raised, _) = raise_dialog(&mut replay);
    let replaced = reported(
        replay
            .ingest_output(b"\x1b]7501;state=blocked:kind=permission\x07")
            .unwrap(),
    );
    assert_eq!(
        (replaced.attention, replaced.input_reason),
        (AgentRuntimeAttention::None, None),
        "a dialog of another kind waits its own grace"
    );
    let replaced_at = Instant::now();
    assert!(
        replay
            .expire_agent_runtime_state(replaced_at + TERMINAL_DIALOG_GRACE / 2)
            .unwrap()
            .is_none()
    );
    let approval = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::ApprovalRequired,
                    false,
                ),
                replaced_at + TERMINAL_DIALOG_GRACE / 2,
            )
            .unwrap(),
    );
    assert_eq!(approval.attention, AgentRuntimeAttention::ApprovalRequired);
    assert_eq!(approval.input_reason, None);
    assert_ne!(approval.attention_id, raised.attention_id);
}

#[test]
fn provider_reports_under_the_dialog_keep_it_and_never_take_it_over() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let (raised, opened) = raise_dialog(&mut replay);

    // A waiting report keeps the current attention episode; the dialog is
    // not the provider's, so its own state stays free of it.
    let counted = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::None,
                    true,
                ),
                opened + TERMINAL_DIALOG_GRACE,
            )
            .unwrap(),
    );
    assert_eq!(person_wait(&counted), DIALOG_WAIT);
    assert_eq!(counted.attention_id, raised.attention_id);
    assert_eq!(
        counted.turn_completed_count,
        raised.turn_completed_count + 1
    );
    assert_eq!(
        replay.agent_runtime_state.as_ref().unwrap().attention,
        AgentRuntimeAttention::None
    );

    let closed = reported(replay.ingest_output(b"\x1b]7501;state=idle\x07").unwrap());
    assert_eq!(closed.attention, AgentRuntimeAttention::None);
    assert_eq!(closed.attention_id, None);
}

#[test]
fn a_dialog_during_a_turn_waits_on_the_person_and_the_turn_goes_on_after_it() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                ),
                Instant::now(),
            )
            .unwrap(),
    );
    let (raised, _) = raise_dialog(&mut replay);
    assert_eq!(person_wait(&raised), DIALOG_WAIT);

    let resumed = reported(
        replay
            .ingest_output(b"\x1b]7501;state=working\x07")
            .unwrap(),
    );
    assert_eq!(
        (resumed.activity, resumed.attention),
        (AgentRuntimeActivity::Working, AgentRuntimeAttention::None)
    );
}

#[test]
fn a_raised_dialog_takes_no_attention_response() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let (raised, _) = raise_dialog(&mut replay);
    assert!(
        !admits(&replay, raised.attention_id.as_deref().unwrap(), "1"),
        "nothing reported an answer the Host could write"
    );
}

/// A fresh agent's brief waits out a dialog the program reports open for as
/// long as it stays open (#909). The wait raised over it after the grace
/// changes what the agent reads as, not what the brief waits for.
#[test]
fn a_fresh_brief_keeps_waiting_through_a_raised_dialog() {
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
        let (raised, _) = raise_dialog(&mut replay);
        assert_eq!(person_wait(&raised), DIALOG_WAIT, "{target:?}");
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending,
            "{target:?} waits, not refused: its one attempt is still ahead"
        );
        assert_eq!(replay.prepare_agent_prompt(&target), None, "{target:?}");

        reported(replay.ingest_output(b"\x1b]7501;state=idle\x07").unwrap());
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible,
            "{target:?}"
        );
    }
}

/// The person picks an option and confirms it in the terminal: an arrow and
/// Enter (#880), or the option's digit alone, as Claude Code's permission
/// dialog takes it (#1585). That answers the dialog, so it holds prompts
/// until the program reports itself at rest, and the wait stays raised until
/// then too.
#[test]
fn a_raised_dialog_answered_in_the_terminal_ends_once_the_program_rests() {
    for digit in [false, true] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let (raised, _) = raise_dialog(&mut replay);
        replay.record_controller_key_input();
        // The answer may close it, so the raised wait ends with it and its
        // end is published at once: whatever the program shows next starts
        // an episode of its own.
        let answering = if digit {
            replay.record_controller_draft_edit(
                ControllerDraftEdit::inserted("1"),
                ProgramStatusRead::Settled,
            )
        } else {
            replay.record_controller_input();
            replay.record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        }
        .unwrap()
        .expect("the answer ends the raised wait");
        assert_eq!(
            (answering.attention, answering.input_reason),
            (AgentRuntimeAttention::None, None),
            "digit: {digit}"
        );
        assert_eq!(answering.revision, raised.revision + 1, "digit: {digit}");
        assert!(replay.has_pending_controller_input(), "digit: {digit}");
        assert_eq!(
            replay.agent_prompt_admission(&existing_conversation_prompt_target()),
            AgentPromptAdmission::Refused,
            "the program's dialog still holds prompts (digit: {digit})"
        );
        assert!(
            replay
                .expire_agent_runtime_state(Instant::now())
                .unwrap()
                .is_none(),
            "a dialog still reported waits a grace from the keys (digit: {digit})"
        );

        let closed = reported(replay.ingest_output(b"\x1b]7501;state=done\x07").unwrap());
        assert_eq!(
            person_wait(&closed),
            (
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                None
            ),
            "digit: {digit}"
        );
        assert!(!replay.has_pending_controller_input(), "digit: {digit}");
        assert!(!replay.has_unsubmitted_controller_draft(), "digit: {digit}");
        assert_eq!(
            replay.agent_prompt_admission(&existing_conversation_prompt_target()),
            AgentPromptAdmission::Eligible,
            "digit: {digit}"
        );
        assert!(replay.is_semantically_quiescent(), "digit: {digit}");
    }
}

/// Keys that only choose in the dialog, such as Down moving its selection,
/// keep its raised wait: the person is answering that same dialog. Ending it
/// would raise it again under a new attention id once they pause, a new
/// episode and notification while they are in the terminal.
#[test]
fn choosing_keys_keep_a_raised_dialog_under_its_attention() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let (raised, opened) = raise_dialog(&mut replay);
    replay.record_controller_key_input();
    assert!(
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::InsertedUncounted,
                ProgramStatusRead::Settled,
            )
            .unwrap()
            .is_none()
    );
    assert!(
        replay
            .expire_agent_runtime_state(opened + 3 * TERMINAL_DIALOG_GRACE)
            .unwrap()
            .is_none(),
        "a pause past the grace raises nothing new"
    );
    assert_eq!(replay.agent_runtime_state(), Some(&raised));
}

/// An Escape may dismiss the dialog, so it ends the raised wait as a submit
/// does.
#[test]
fn an_escape_ends_a_raised_dialog_wait() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let (raised, _) = raise_dialog(&mut replay);
    replay.record_controller_key_input();
    let dismissed = replay
        .record_controller_interrupt_request()
        .unwrap()
        .expect("the Escape ends the raised wait");
    assert_eq!(
        (dismissed.attention, dismissed.input_reason),
        (AgentRuntimeAttention::None, None)
    );
    assert_eq!(dismissed.revision, raised.revision + 1);
}

#[test]
fn the_agents_exit_ends_its_dialog_and_a_successor_starts_without_it() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let (_, opened) = raise_dialog(&mut replay);
    let exited = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap()
        .unwrap();
    assert_eq!(
        (exited.attention, exited.input_reason),
        (AgentRuntimeAttention::None, None)
    );

    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap()
        .unwrap();
    assert!(
        replay
            .expire_agent_runtime_state(opened + 2 * TERMINAL_DIALOG_GRACE)
            .unwrap()
            .is_none(),
        "the previous agent's dialog is not the successor's"
    );
}

// Linux PTY excerpts. Restore the cursor, paste mode and blank margins. The
// colors and the transcript above the controls do not identify a dialog.
fn drawn_dialog_frame(
    provider: AgentProvider,
    width: u16,
    cursor: (u16, u16),
    bottom: u16,
    screen: &str,
) -> (TerminalReplay, String) {
    // Ink parks the cursor at the bottom. Cline leaves it on the spinner.
    let height = match provider {
        AgentProvider::Cline if width == 40 => 15,
        AgentProvider::Cline => 24,
        _ => cursor.0,
    };
    let mut replay =
        TerminalReplay::new(fence(), height, width, TerminalReplayLimits::default()).unwrap();
    replay.observe_provider_start(Some(provider), None);
    replay.observe_direct_agent_launch();
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(provider)))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    let alternate = if provider == AgentProvider::Cline {
        "\x1b[?1049h"
    } else {
        ""
    };
    let paste = if provider == AgentProvider::Continue {
        "l"
    } else {
        "h"
    };
    let start = height + 1 - bottom - screen.lines().count() as u16;
    let (row, col) = cursor;
    let rows = screen.replace('\n', "\r\n");
    let frame = format!(
        "{alternate}\x1b[2J\x1b[?2004{paste}\x1b[?25l\x1b[{start};1H{rows}\x1b[{row};{col}H"
    );
    (replay, frame)
}

fn check_drawn_dialog(
    provider: AgentProvider,
    width: u16,
    cursor: (u16, u16),
    bottom: u16,
    screen: &str,
) {
    let (mut replay, frame) = drawn_dialog_frame(provider, width, cursor, bottom, screen);
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    let now = Instant::now();
    replay.ingest_output_at(frame.as_bytes(), now).unwrap();
    replay.expire_agent_runtime_state(now).unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention,
        AgentRuntimeAttention::None
    );
    let due = now + TERMINAL_DIALOG_GRACE;
    if provider == AgentProvider::Continue {
        // Ink redraws the whole box on each spinner tick. A read can
        // end at a line break or partway through a line.
        for (i, split) in [frame.find("\r\n").unwrap() + 2, frame.find('◉').unwrap()]
            .into_iter()
            .enumerate()
        {
            let repaint = now + Duration::from_secs(1 + i as u64);
            let (first, last) = frame.as_bytes().split_at(split);
            replay.ingest_output_at(first, repaint).unwrap();
            replay
                .ingest_output_at(last, repaint + Duration::from_millis(75))
                .unwrap();
        }
    }
    replay.expire_agent_runtime_state(due).unwrap();
    let wait = replay.agent_runtime_state().unwrap();
    assert_eq!(person_wait(wait), DIALOG_WAIT, "{provider:?} {width}");
    assert!(wait.approval_request.is_none() && wait.question_request.is_none());
    assert!(replay.terminal_dialog_open());
    assert!(replay.dialog_holds_keys());
    replay.ingest_output_at(b"\x1b[H\x1b[2J", due).unwrap();
    replay.expire_agent_runtime_state(due).unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention,
        AgentRuntimeAttention::None
    );
    assert!(!replay.terminal_dialog_open());

    // Unknown controls in the right place must still fail closed.
    let altered = frame
        .replace("[n]", "[?]")
        .replace("❯ ", "  ")
        .replace("  > ", "    ");
    replay.ingest_output_at(altered.as_bytes(), due).unwrap();
    assert!(!replay.terminal_dialog_open());

    // The same text in the transcript with the cursor at an editor must
    // never summon the person. Nor may a different inspected program.
    for (i, overlay) in [
        "\x1b[?25h",
        "\x1b[H",
        "\x1b[999;1Hchanged\x1b[0m",
        "\x1b[?2026h",
        "\x1b[?2026l\x1b[H\x1b[J",
        "",
    ]
    .iter()
    .enumerate()
    {
        if overlay.is_empty() {
            replay
                .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
                    AgentProvider::Pi,
                )))
                .unwrap();
        }
        let at = due + TERMINAL_DIALOG_GRACE * (2 * i as u32);
        replay
            .ingest_output_at(format!("{frame}{overlay}").as_bytes(), at)
            .unwrap();
        replay.expire_agent_runtime_state(at).unwrap();
        replay
            .expire_agent_runtime_state(at + TERMINAL_DIALOG_GRACE)
            .unwrap();
        assert_eq!(
            replay.agent_runtime_state().unwrap().attention,
            AgentRuntimeAttention::None
        );
    }
}

// Cline 3.0.77. OpenTUI leaves the hidden cursor on the progress line.
#[test]
fn cline_drawn_dialog_waits_for_permission_or_a_choice() {
    let mut screens = include_str!("recorded/cline-dialogs.txt")
        .trim_end()
        .split("\n---\n");
    for (width, row) in [(80, 4), (40, 2), (80, 4), (40, 1)] {
        check_drawn_dialog(
            AgentProvider::Cline,
            width,
            (row, 3),
            0,
            screens.next().unwrap(),
        );
    }
}

// Continue 1.5.47. Ink parks the cursor below the box and status line.
#[test]
fn continue_drawn_dialog_waits_even_when_the_top_of_the_box_is_clipped() {
    let mut screens = include_str!("recorded/continue-dialogs.txt")
        .trim_end()
        .split("\n---\n");
    for (width, row) in [(80, 24), (40, 15), (80, 24), (40, 15)] {
        check_drawn_dialog(
            AgentProvider::Continue,
            width,
            (row, 1),
            1,
            screens.next().unwrap(),
        );
    }
}

// Command Code 1.100.3. Shell and file approvals, question and review.
#[test]
fn command_code_drawn_dialog_waits_at_the_numbered_choices() {
    let mut screens = include_str!("recorded/command-code-dialogs.txt")
        .trim_end()
        .split("\n---\n");
    for (width, row, margin) in [
        (80, 24, 2),
        (40, 15, 2),
        (80, 24, 2),
        (40, 15, 1),
        (80, 24, 2),
        (40, 15, 2),
        (80, 24, 2),
        (40, 15, 2),
    ] {
        check_drawn_dialog(
            AgentProvider::CommandCode,
            width,
            (row, 1),
            margin,
            screens.next().unwrap(),
        );
    }
}

#[test]
fn a_drawn_dialog_holds_senders_until_answered_even_with_a_launch_brief() {
    for (provider, cursor, margin, screens) in [
        (
            AgentProvider::Cline,
            (4, 3),
            0,
            include_str!("recorded/cline-dialogs.txt"),
        ),
        (
            AgentProvider::Continue,
            (24, 1),
            1,
            include_str!("recorded/continue-dialogs.txt"),
        ),
        (
            AgentProvider::CommandCode,
            (24, 1),
            2,
            include_str!("recorded/command-code-dialogs.txt"),
        ),
    ] {
        let screen = screens.split("\n---\n").next().unwrap();
        for submitted in [false, true] {
            let (mut replay, frame) = drawn_dialog_frame(provider, 80, cursor, margin, screen);
            if submitted {
                replay
                    .record_controller_submit(
                        SubmitWrite::OrdinaryEnter,
                        ProgramStatusRead::Settled,
                    )
                    .unwrap();
            }
            let opened = Instant::now();
            replay.ingest_output_at(frame.as_bytes(), opened).unwrap();
            let mut attention = None;
            for seconds in [3, 31, 600] {
                let at = opened + Duration::from_secs(seconds);
                replay.expire_agent_runtime_state(at).unwrap();
                let state = replay.agent_runtime_state().unwrap();
                assert_eq!(
                    person_wait(state),
                    DIALOG_WAIT,
                    "{provider:?} at {seconds}s, submitted={submitted}"
                );
                let id = state.attention_id.as_ref().unwrap();
                assert_eq!(attention.get_or_insert_with(|| id.clone()), id);
                assert!(replay.dialog_holds_keys());
                let launch = process_observed_fresh_agent_prompt_target(provider.as_str());
                assert_ne!(
                    replay.agent_prompt_admission_at(&launch, at),
                    AgentPromptAdmission::Eligible
                );
                assert_eq!(
                    replay.agent_prompt_admission_at(&fresh_agent_prompt_target(), at),
                    AgentPromptAdmission::Pending
                );
                assert_eq!(
                    replay.agent_prompt_admission_at(&existing_conversation_prompt_target(), at),
                    AgentPromptAdmission::Refused
                );
                if seconds == 31 {
                    replay
                        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
                            provider,
                        )))
                        .unwrap();
                    assert_eq!(
                        replay.agent_runtime_state().unwrap().attention_id,
                        attention
                    );
                }
            }
            let answered = opened + Duration::from_secs(601);
            replay
                .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
                .unwrap();
            replay.ingest_output_at(b"\x1b[H\x1b[2J", answered).unwrap();
            replay
                .expire_agent_runtime_state(answered + TERMINAL_DIALOG_GRACE)
                .unwrap();
            assert_eq!(
                replay.agent_runtime_state().unwrap().attention,
                AgentRuntimeAttention::None
            );
            assert!(!replay.dialog_holds_keys());
        }
    }
}

#[test]
fn a_drawn_dialog_does_not_override_provider_or_program_reports() {
    let screen = include_str!("recorded/continue-dialogs.txt")
        .split("\n---\n")
        .next()
        .unwrap();
    for source in [
        AgentRuntimeStateSource::ProviderEvent,
        AgentRuntimeStateSource::OrchestrationEvent,
        AgentRuntimeStateSource::ProcessLifecycle,
    ] {
        let (mut replay, frame) =
            drawn_dialog_frame(AgentProvider::Continue, 80, (24, 1), 1, screen);
        if source == AgentRuntimeStateSource::ProcessLifecycle {
            replay
                .ingest_output(b"\x1b]7501;state=working:app=continue\x07")
                .unwrap();
            assert_eq!(replay.program_state(), Some(ProgramStatusState::Working));
        } else {
            replay
                .observe_agent_runtime_state(AgentRuntimeObservation::waiting(source))
                .unwrap();
            assert_eq!(replay.agent_runtime_state().unwrap().source, source);
        }
        let now = Instant::now();
        replay.ingest_output_at(frame.as_bytes(), now).unwrap();
        replay
            .expire_agent_runtime_state(now + TERMINAL_DIALOG_GRACE)
            .unwrap();
        assert!(!replay.terminal_dialog_open());
        assert_eq!(
            replay.agent_runtime_state().unwrap().attention,
            AgentRuntimeAttention::None
        );
    }
}

#[test]
fn continue_drawn_dialog_after_a_turn_keeps_the_project_and_context_footer() {
    let mut screens = include_str!("recorded/continue-later-dialogs.txt")
        .trim_end()
        .split("\n---\n");
    for (width, row) in [(80, 24), (40, 15)] {
        check_drawn_dialog(
            AgentProvider::Continue,
            width,
            (row, 1),
            1,
            screens.next().unwrap(),
        );
    }
}

#[test]
fn continue_drawn_dialog_reaches_the_question_above_wrapped_options() {
    check_drawn_dialog(
        AgentProvider::Continue,
        40,
        (24, 1),
        1,
        include_str!("recorded/continue-tall-dialogs.txt").trim_end(),
    );
}

#[test]
fn command_code_drawn_dialog_reaches_the_strip_above_four_described_choices() {
    check_drawn_dialog(
        AgentProvider::CommandCode,
        80,
        (24, 1),
        2,
        include_str!("recorded/command-code-tall-dialogs.txt").trim_end(),
    );
}

#[test]
fn command_code_drawn_dialog_follows_later_questions_and_review() {
    let mut screens = include_str!("recorded/command-code-sequence-dialogs.txt")
        .trim_end()
        .split("\n---\n");
    for (width, row) in [(80, 24), (80, 24), (80, 24), (40, 15), (40, 15)] {
        check_drawn_dialog(
            AgentProvider::CommandCode,
            width,
            (row, 1),
            2,
            screens.next().unwrap(),
        );
    }
}

#[test]
fn a_drawn_dialog_needs_an_aligned_local_badge_or_one_current_step() {
    let later = include_str!("recorded/continue-later-dialogs.txt")
        .trim_end()
        .split("\n---\n")
        .last()
        .unwrap();
    let sequence = include_str!("recorded/command-code-sequence-dialogs.txt")
        .split("\n---\n")
        .next()
        .unwrap();
    for (provider, width, row, bottom, screen) in [
        (
            AgentProvider::Continue,
            40,
            15,
            1,
            later.replace(" CLI", "  CLI"),
        ),
        (
            AgentProvider::CommandCode,
            80,
            24,
            2,
            sequence.replace("✔ ", "● "),
        ),
        (
            AgentProvider::CommandCode,
            80,
            24,
            2,
            sequence.replace("◯ ", "✔ "),
        ),
    ] {
        let (mut replay, frame) = drawn_dialog_frame(provider, width, (row, 1), bottom, &screen);
        replay.ingest_output(frame.as_bytes()).unwrap();
        assert!(!replay.terminal_dialog_open());
    }
}

fn omp_replay(first: &super::super::omp_dialog::tests::Frame) -> TerminalReplay {
    let provider = AgentProvider::OhMyPi;
    let (height, width) = first.size;
    let mut replay =
        TerminalReplay::new(fence(), height, width, TerminalReplayLimits::default()).unwrap();
    replay.read_program_status_with(super::unreported_end::PROGRAM);
    replay.observe_provider_start(Some(provider), None);
    replay.observe_direct_agent_launch();
    let identity = if first.case == "tools" {
        AgentIdentityObservation::managed_launch(provider)
    } else {
        AgentIdentityObservation::process_inspection(Some(provider))
    };
    replay.observe_agent_identity(identity).unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay
}

fn omp_paint(frame: &super::super::omp_dialog::tests::Frame) -> String {
    let mut paint = frame.osc.clone();
    if frame.alternate {
        paint.push_str("\x1b[?1049h");
    }
    paint.push_str("\x1b[?2026h\x1b[?2004h\x1b[2J");
    for (i, line) in frame.rows.iter().enumerate() {
        if !line.is_empty() {
            paint.push_str(&format!("\x1b[{};1H{line}", i + 1));
        }
    }
    let (y, x) = frame.cursor;
    let show = if frame.hidden { 'l' } else { 'h' };
    paint.push_str(&format!(
        "\x1b[{};{}H\x1b[?25{show}\x1b[?2026l",
        y + 1,
        x + 1
    ));
    paint
}

#[test]
fn omp_requires_a_live_selector_and_defers_to_the_program() {
    use super::super::omp_dialog::tests::{LEGACY, frames};
    let frame = &frames(LEGACY)[0];
    let paint = omp_paint(frame);
    for (label, inactive) in [
        ("visible cursor", paint.replace("\x1b[?25l", "\x1b[?25h")),
        (
            "no bracketed paste",
            paint.replace("\x1b[?2004h", "\x1b[?2004l"),
        ),
        ("alternate screen", format!("\x1b[?1049h{paint}")),
        (
            "own report",
            // After the frame's own prompt mark (OSC 133;A), which clears a report.
            format!("{paint}\x1b]7501;state=working:app=omp\x07"),
        ),
    ] {
        let mut replay = omp_replay(frame);
        replay.ingest_output(inactive.as_bytes()).unwrap();
        assert!(!replay.terminal_dialog_open(), "{label}");
    }
}

#[test]
fn omp_holds_messages_across_resize_and_only_reports_the_finished_turn_once() {
    use super::super::omp_dialog::tests::{LEGACY, REPORTING, frames};
    let brief = process_observed_fresh_agent_prompt_target("oh-my-pi");
    let message = AgentPromptTarget::ExistingConversation {
        expected_provider_id: "oh-my-pi".into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: true,
        limit_hold_until_unix_ms: None,
    };
    for recording in [LEGACY, REPORTING] {
        let frames = frames(recording);
        for trial in frames.chunk_by(|a, b| a.case == b.case) {
            let mut replay = omp_replay(&trial[0]);
            let mut at = Instant::now();
            let mut last = 0;
            let mut turns = 0;
            for frame in trial {
                // Also let the shared grace elapse on short-lived screens.
                // A longer wait must not finish a turn.
                at += Duration::from_millis(frame.ms - last);
                last = frame.ms;
                let label = format!("{} {} {}ms", frame.case, frame.name, frame.ms);
                if frame.size != replay.terminal.size() {
                    replay.resize(frame.size.0, frame.size.1).unwrap();
                    // A color query before the replacement paint is not an answer.
                    replay.ingest_output_at(b"\x1b]11;?\x07", at).unwrap();
                    assert!(
                        replay.input_reserved_within(DraftGuardScope::OverDraft),
                        "{label}"
                    );
                }
                let paint = omp_paint(frame);
                replay.ingest_output_at(paint.as_bytes(), at).unwrap();
                assert_eq!(
                    replay.terminal_dialog_open(),
                    frame.expected.is_some(),
                    "{label}"
                );
                if frame.expected.is_some() {
                    assert_eq!(
                        person_wait(replay.agent_runtime_state().unwrap()),
                        DIALOG_WAIT,
                        "{label}"
                    );
                    assert!(replay.input_reserved_within(DraftGuardScope::Whole));
                    assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
                    if recording == LEGACY {
                        assert_eq!(
                            replay.agent_prompt_admission_at(&brief, at),
                            AgentPromptAdmission::Pending,
                            "{label}"
                        );
                    }
                    assert_eq!(
                        replay.agent_prompt_admission_at(&message, at),
                        AgentPromptAdmission::Refused
                    );
                } else {
                    assert_eq!(
                        replay.agent_runtime_state().unwrap().attention,
                        AgentRuntimeAttention::None,
                        "{label}"
                    );
                }
                replay.expire_agent_runtime_state(at).unwrap();
                at += TERMINAL_DIALOG_GRACE;
                replay.expire_agent_runtime_state(at).unwrap();
                let state = replay.agent_runtime_state().unwrap();
                if frame.osc.contains("7501;state=done:app=omp") {
                    turns += 1;
                }
                assert_eq!(state.turn_completed_count, turns, "{label}");
                if frame.expected.is_some() {
                    assert_eq!(person_wait(state), DIALOG_WAIT, "{label}");
                    assert!(state.approval_request.is_none() && state.question_request.is_none());
                    assert!(!admits(
                        &replay,
                        state.attention_id.as_deref().unwrap(),
                        "1"
                    ));
                } else {
                    assert_eq!(state.attention, AgentRuntimeAttention::None, "{label}");
                }
            }
        }
    }
}
