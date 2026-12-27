use super::super::provider_prompt::REPORT_DELAY;
use super::*;
use crate::local_protocol::{AgentStartupGate, AgentStateReportCausality, ProgramStatusState};

const DIALOG_OPEN: &[u8] = b"\x1b]7501;state=blocked:app=claude-code\x07";
const DONE: &[u8] = b"\x1b]7501;state=done:app=claude-code\x07";
const WORKING: &[u8] = b"\x1b]7501;state=working:app=claude-code\x07";

fn report(sequence: u64, work: &str, completed: bool) -> AgentStateReportObservation {
    let mut report = state_report(
        if completed {
            AgentRuntimeActivity::Waiting
        } else {
            AgentRuntimeActivity::Working
        },
        AgentRuntimeAttention::None,
        completed,
    );
    report.turn_completion_id = completed.then(|| work.to_string());
    report.causality = Some(AgentStateReportCausality {
        sequence,
        work_id: Some(work.to_string()),
    });
    report
}

/// A provider whose first turn has ended: it waits at its prompt with no
/// attention, and nothing holds prompts back.
fn turn_ended() -> (TerminalReplay, Instant) {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(report(1, "turn-1", false), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(report(2, "turn-1", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(state.turn_completed_count, 1);
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Eligible
    );
    (replay, now)
}

fn admission(replay: &TerminalReplay) -> AgentPromptAdmission {
    replay.agent_prompt_admission(&existing_conversation_prompt_target())
}

/// The person picks an option with Down and confirms it with Enter. Down
/// may recall history in a line editor, so the Host cannot count what it
/// did; only the submit after it clears that.
fn answer_in_terminal(replay: &mut TerminalReplay) {
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
}

/// After its turn the provider opens its own dialog, which no provider
/// report announces. The person answers it in the terminal; the answer
/// starts no turn, so no provider report follows it. The program's own
/// status says the dialog closed, and that is what lets prompts in again.
#[test]
fn an_enter_that_answers_a_program_dialog_stops_holding_prompts_once_the_program_rests() {
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();

    answer_in_terminal(&mut replay);
    assert!(replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    let before = replay.agent_runtime_state().cloned().unwrap();
    let changed_at = replay.agent_runtime_changed_at;

    let closed = replay
        .ingest_output(DONE)
        .unwrap()
        .agent_runtime_state
        .expect("the program's new status is published");
    assert!(!replay.has_pending_controller_input());
    assert!(replay.is_semantically_quiescent());
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
    assert_eq!(
        replay.prepare_agent_prompt(&existing_conversation_prompt_target()),
        Some(closed.revision)
    );
    assert_eq!(
        (
            closed.activity,
            closed.attention,
            closed.turn_completed_count,
            closed.program_status.map(|status| status.state),
        ),
        (
            before.activity,
            before.attention,
            before.turn_completed_count,
            Some(ProgramStatusState::Done),
        ),
        "the closed dialog changes no provider fact"
    );
    assert_eq!(
        replay.agent_runtime_changed_at, changed_at,
        "semantic idle age runs on from the turn's end"
    );
}

/// The program draws its dialog as it starts, before the Host first sees the
/// agent (#901), as a resumed session starting on Claude Code's auto-mode
/// offer does. The person's Enter answers that dialog; it is not a prompt.
#[test]
fn an_enter_answers_a_dialog_drawn_before_the_agent_was_seen_to_start() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.ingest_output(b"\x1b]7501;?\x07").unwrap();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            "codex",
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);

    answer_in_terminal(&mut replay);
    replay.ingest_output(DONE).unwrap();
    assert_eq!(
        admission(&replay),
        AgentPromptAdmission::Eligible,
        "the program's rest acknowledges the answer"
    );
}

/// Claude Code asks whether to trust the folder before it starts and fires
/// no SessionStart until the person answers (2.1.346); the Host has only seen
/// its process start. The person's Down and Enter answer that question and
/// submit no prompt, so a fresh brief keeps its one attempt: it waits through
/// Claude's rest for the provider's first report and is admitted then (#865).
#[test]
fn a_dialog_answer_before_the_providers_first_report_keeps_the_fresh_brief() {
    let fresh = fresh_agent_prompt_target();
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay.ingest_output(b"\x1b]7501;?\x07").unwrap();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending
    );

    // Down and Enter, read settled as the Unix Host reads keys into a
    // dialog it sees.
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending
    );
    replay
        .ingest_output(b"\x1b]7501;state=idle:app=claude-code\x07")
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending,
        "the provider has not reported its start yet"
    );

    // Claude's SessionStart, as its managed hook reports it.
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            "claude",
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ))
        .unwrap();
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
            ),
            Instant::now(),
        )
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Eligible
    );
}

/// Claude Code's Code Mode offer reports no program status, so the person's
/// Enter on it is no dialog answer the Host can tell. Before the provider's
/// first report a fresh brief keeps its one attempt through such keys: a
/// first report at rest says they answered what Claude showed before its
/// prompt, and a first report of a turn says they began the conversation.
#[test]
fn the_providers_first_report_settles_keys_pressed_before_it() {
    let fresh = fresh_agent_prompt_target();
    let started = |activity| {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        replay.observe_direct_agent_launch();
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProcessLifecycle,
            ))
            .unwrap();
        // Down, then Enter: Claude's one-time Bypass Permissions warning
        // takes them as a choice, and reports no dialog.
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::InsertedUncounted,
                ProgramStatusRead::Settled,
            )
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&fresh),
            AgentPromptAdmission::Pending
        );
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&fresh),
            AgentPromptAdmission::Pending
        );
        replay
            .apply_agent_state_report_at(
                state_report(activity, AgentRuntimeAttention::None, false),
                Instant::now(),
            )
            .unwrap();
        replay
    };
    let at_rest = started(AgentRuntimeActivity::Waiting);
    assert_eq!(
        at_rest.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Eligible
    );
    let in_a_turn = started(AgentRuntimeActivity::Working);
    assert_eq!(
        in_a_turn.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Refused
    );
}

/// A sender's own write before the provider reported anything, as a brief
/// admitted on the agent's process alone is, uses the fresh attempt up at
/// once: a fresh prompt is written at most once.
#[test]
fn an_admitted_submit_before_the_providers_first_report_uses_the_attempt_up() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
            ),
            Instant::now(),
        )
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh_agent_prompt_target()),
        AgentPromptAdmission::Refused
    );
}

/// A report that only names a startup gate, such as the sign-in screen
/// Codex's driver reports before any turn, shows no start: keys pressed
/// after it are still settled by the provider's own first report.
#[test]
fn a_startup_gate_report_is_not_the_providers_start() {
    let fresh = fresh_agent_prompt_target();
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let mut gate = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    gate.startup_gate = Some(AgentStartupGate::Login);
    replay
        .apply_agent_state_report_at(gate, Instant::now())
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending
    );
}

/// Enter at the provider's own prompt submits input only the provider can
/// acknowledge, whatever the program says about itself afterwards.
#[test]
fn an_enter_at_the_prompt_still_waits_for_its_provider_report() {
    for status_at_enter in [None, Some(DONE), Some(WORKING)] {
        let (mut replay, now) = turn_ended();
        if let Some(status) = status_at_enter {
            replay.ingest_output(status).unwrap();
        }
        replay.record_controller_input();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        for later in [DIALOG_OPEN, DONE, b"\x1b]7501;state=idle\x07"] {
            replay.ingest_output(later).unwrap();
            assert_eq!(
                admission(&replay),
                AgentPromptAdmission::Refused,
                "{status_at_enter:?} then {later:?}"
            );
        }

        replay
            .apply_agent_state_report_at(report(3, "turn-2", false), now)
            .unwrap();
        assert!(!replay.has_pending_controller_input());
    }
}

/// Automation never answers a dialog: an agent prompt or a draft-guarded
/// write that lands in one is a prompt, and only a provider report ends its
/// wait. A brief typed into a dialog Claude Code ignores stays unread.
#[test]
fn an_automated_submit_into_an_open_dialog_waits_for_its_provider_report() {
    let (mut replay, now) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    for later in [DONE, b"\x1b]7501;state=idle\x07".as_slice()] {
        replay.ingest_output(later).unwrap();
        assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    }

    // The person's answer to the same dialog does not release it either.
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    answer_in_terminal(&mut replay);
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay
        .apply_agent_state_report_at(report(3, "turn-2", false), now)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
}

/// An answer never shortens the wait of input submitted before it that no
/// provider report has acknowledged yet.
#[test]
fn a_dialog_answer_keeps_an_earlier_unread_prompt_waiting() {
    let (mut replay, now) = turn_ended();
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);

    replay
        .apply_agent_state_report_at(report(3, "turn-2", false), now)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
}

/// An answer the program goes on working from may have started a turn, so
/// it still waits; a provider report or the program's rest ends the wait,
/// and so does the time in which a turn it began is reported, counted from
/// the dialog's close (#2705).
#[test]
fn a_dialog_answer_waits_while_the_program_works_from_it() {
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    replay.ingest_output(WORKING).unwrap();
    assert!(replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);

    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    // The dialog stands: its answer waits, however long.
    replay
        .expire_agent_runtime_state(Instant::now() + 2 * REPORT_DELAY)
        .unwrap();
    assert!(replay.has_pending_controller_input());
    let left = Instant::now();
    replay.ingest_output_at(WORKING, left).unwrap();
    replay
        .expire_agent_runtime_state(left + REPORT_DELAY - Duration::from_millis(1))
        .unwrap();
    assert!(replay.has_pending_controller_input());
    replay
        .expire_agent_runtime_state(left + REPORT_DELAY)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);

    let (mut replay, now) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    replay
        .apply_agent_state_report_at(report(3, "turn-2", false), now)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
}

/// The person approves in the terminal, and the program goes on working from
/// the answer. A prompt to a provider that takes input while it works waits
/// for that answer and goes in once a turn it began would have been
/// reported; one sent while the dialog stands is refused at once, as is one
/// to a provider that takes no input while it works (#2705).
#[test]
fn a_prompt_waits_through_an_answer_only_where_its_provider_takes_input_meanwhile() {
    let target = while_working_prompt_target();
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused,
        "the dialog stands"
    );
    answer_in_terminal(&mut replay);
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused,
        "the program has not left the dialog"
    );
    let left = Instant::now();
    replay.ingest_output_at(WORKING, left).unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Pending,
        "the program works from the answer"
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay
        .expire_agent_runtime_state(left + REPORT_DELAY)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
}

/// A record the program clears says nothing about where it stopped, so it
/// does not end the wait, nor start the time in which a turn begun from the
/// dialog is reported; only a report of rest ends it.
#[test]
fn a_cleared_program_status_is_not_rest() {
    let (mut replay, now) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    replay.ingest_output(b"\x1b]7501;state=clear\x07").unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay
        .expire_agent_runtime_state(now + 2 * REPORT_DELAY)
        .unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    for rest in [
        b"\x1b]7501;state=idle\x07".as_slice(),
        b"\x1b]7501;state=error\x07",
    ] {
        let (mut replay, _) = turn_ended();
        replay.ingest_output(DIALOG_OPEN).unwrap();
        answer_in_terminal(&mut replay);
        replay.ingest_output(rest).unwrap();
        assert_eq!(
            admission(&replay),
            AgentPromptAdmission::Eligible,
            "{rest:?}"
        );
    }
}

/// Text typed after the answer is the person's own draft and holds prompts
/// on its own; erasing it returns to whatever the answer still waits for.
#[test]
fn a_draft_typed_after_a_dialog_answer_keeps_its_own_hold() {
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xxx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(3), ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);

    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xxx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(3), ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";

/// Text the Enter submits may have reached the provider's prompt rather than
/// the dialog, and the program's rest may have been written before it read
/// that Enter. Only a provider report ends its wait.
#[test]
fn an_enter_that_submits_text_is_never_a_dialog_answer() {
    // Text and its Enter in one write.
    let (mut replay, now) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay
        .apply_agent_state_report_at(report(3, "turn-2", false), now)
        .unwrap();
    assert!(!replay.has_pending_controller_input());

    // Text the Host counted, typed before a bare Enter.
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xxx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
}

/// The person answers, and text with an Enter follows before the program's
/// rest is ingested: that text may start a turn, so the rest settles neither.
#[test]
fn text_submitted_before_the_rest_arrives_keeps_both_waiting() {
    let (mut replay, now) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    replay
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay
        .apply_agent_state_report_at(report(3, "turn-2", false), now)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
}

/// One dialog can follow another: the rest between them settles the first
/// answer, and the second dialog refuses prompts until it is answered too.
#[test]
fn chained_dialogs_each_need_their_own_answer() {
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    replay.ingest_output(IDLE).unwrap();
    replay
        .ingest_output(b"\x1b]7501;state=blocked:app=claude-code:msg=YWdhaW4=\x07")
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    answer_in_terminal(&mut replay);
    replay.ingest_output(IDLE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// Only a change of the program's own record to rest settles an answer: the
/// same `blocked` reported again, or another record going idle, does not.
#[test]
fn an_unchanged_or_child_record_settles_nothing() {
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    replay.ingest_output(DIALOG_OPEN).unwrap();
    replay
        .ingest_output(b"\x1b]7501;state=working:id=task\x07")
        .unwrap();
    replay
        .ingest_output(b"\x1b]7501;state=idle:id=task\x07")
        .unwrap();
    assert!(replay.has_pending_controller_input());
    replay.ingest_output(DONE).unwrap();
    assert!(!replay.has_pending_controller_input());
}

/// A provider in a turn whose program has a dialog open, answered by the
/// person in the terminal. Its Enter lands in the turn, so the turn's own
/// completion cannot acknowledge it.
fn answered_during_a_turn() -> (TerminalReplay, Instant) {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(report(1, "turn-1", false), now)
        .unwrap();
    replay.ingest_output(WORKING).unwrap();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    (replay, now)
}

fn turn_stops(replay: &mut TerminalReplay, now: Instant) {
    replay
        .apply_agent_state_report_at(report(2, "turn-1", true), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Waiting
    );
}

/// The program rests before the provider's turn reports its end: the answer
/// is settled, but prompts wait for the turn to stop.
#[test]
fn an_answer_during_a_turn_settled_at_rest_still_waits_for_the_stop() {
    let (mut replay, now) = answered_during_a_turn();
    replay.ingest_output(DONE).unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    turn_stops(&mut replay, now);
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// The provider's turn stops before the program rests: the stop cannot
/// acknowledge input submitted during the turn, so prompts wait for the rest.
#[test]
fn an_answer_during_a_turn_that_stops_first_waits_for_the_rest() {
    let (mut replay, now) = answered_during_a_turn();
    turn_stops(&mut replay, now);
    assert!(replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// The person answers and then interrupts the turn with Escape, which no
/// provider report follows. Once the program rests, prompts are admitted as
/// after any Escape, while the pane stays busy.
#[test]
fn an_answer_then_escape_admits_prompts_once_the_program_rests() {
    let (mut replay, _) = answered_during_a_turn();
    replay.record_controller_interrupt_request().unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay.ingest_output(IDLE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
    assert_eq!(
        replay.agent_runtime_state().unwrap().activity,
        AgentRuntimeActivity::Working
    );
    assert!(!replay.is_semantically_quiescent());
}

/// A settled answer never opens a running turn to input on its own: a
/// provider that takes input while working still needs the program to say it
/// is working.
#[test]
fn a_settled_answer_never_admits_mid_turn_input_without_working() {
    let while_working = AgentPromptTarget::ExistingConversation {
        expected_provider_id: "codex".into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: true,
        limit_hold_until_unix_ms: None,
    };
    let (mut replay, _) = answered_during_a_turn();
    for rest in [IDLE, DONE] {
        replay.ingest_output(rest).unwrap();
        assert!(!replay.has_pending_controller_input());
        assert_eq!(
            replay.agent_prompt_admission(&while_working),
            AgentPromptAdmission::Refused,
            "{rest:?}"
        );
    }
    replay.ingest_output(WORKING).unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&while_working),
        AgentPromptAdmission::Eligible
    );
}

/// Down then Enter answers; Up then Enter, before the program's rest is
/// ingested, may be a recalled history entry reaching the provider's prompt
/// after the dialog closed. Only the first answers, and the rest settles
/// neither.
#[test]
fn a_second_enter_after_uncounted_keys_is_a_prompt() {
    let (mut replay, now) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    answer_in_terminal(&mut replay);
    answer_in_terminal(&mut replay);
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay
        .apply_agent_state_report_at(report(3, "turn-2", false), now)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
}

/// Text the Host counted stays in the line through keys it cannot follow:
/// typed text then Left or Tab, or Down then typed text, is never an answer.
#[test]
fn counted_text_behind_uncounted_keys_is_never_an_answer() {
    let typed = ControllerDraftEdit::inserted("xxx");
    for edits in [
        [typed.clone(), ControllerDraftEdit::EditedUncounted],
        [typed.clone(), ControllerDraftEdit::InsertedUncounted],
        [ControllerDraftEdit::InsertedUncounted, typed],
    ] {
        let (mut replay, _) = turn_ended();
        replay.ingest_output(DIALOG_OPEN).unwrap();
        for edit in edits.clone() {
            replay
                .record_controller_draft_edit(edit, ProgramStatusRead::Settled)
                .unwrap();
        }
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        replay.ingest_output(DONE).unwrap();
        assert_eq!(
            admission(&replay),
            AgentPromptAdmission::Refused,
            "{edits:?}"
        );
    }
}

/// A bare Enter on an empty line submits nothing wherever it lands, so each
/// one answers, however many follow each other.
#[test]
fn bare_enters_on_an_empty_line_each_answer() {
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    for _ in 0..2 {
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
    }
    replay.ingest_output(DONE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// A provider in a turn that asks the person to approve a tool call. The
/// next report's sequence is 3.
fn approval_asked_in_a_turn() -> (TerminalReplay, Instant) {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(report(1, "turn-1", false), now)
        .unwrap();
    replay.ingest_output(WORKING).unwrap();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    let mut asks = report(2, "turn-1", false);
    asks.activity = AgentRuntimeActivity::Waiting;
    asks.attention = AgentRuntimeAttention::ApprovalRequired;
    let asked = applied(replay.apply_agent_state_report_at(asks, now).unwrap());
    assert_eq!(asked.attention, AgentRuntimeAttention::ApprovalRequired);
    (replay, now)
}

fn approve_in_the_terminal(replay: &mut TerminalReplay) {
    replay.record_controller_key_input();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
}

/// The turn's Stop as report `sequence`, settled.
fn stop(replay: &mut TerminalReplay, sequence: u64, now: Instant) {
    stop_settling_over(replay, sequence, now, &[]);
}

/// The turn's Stop as report `sequence`, with what the program writes
/// between its delivery and its settlement.
fn stop_settling_over(replay: &mut TerminalReplay, sequence: u64, now: Instant, program: &[&[u8]]) {
    replay
        .apply_agent_state_report_at(report(sequence, "turn-1", true), now)
        .unwrap();
    for status in program {
        replay.ingest_output(status).unwrap();
    }
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
}

fn attention_and_turns(replay: &TerminalReplay) -> (AgentRuntimeAttention, bool, u64) {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
    (
        state.attention,
        state.attention_id.is_some(),
        state.turn_completed_count,
    )
}

/// Nothing reached the terminal since the approval was raised, and the
/// program still reports its dialog open. The turn's completion counts and
/// keeps the approval, as any idle report does.
#[test]
fn an_approval_nobody_answered_stays_through_the_completion() {
    let (mut replay, now) = approval_asked_in_a_turn();
    stop(&mut replay, 3, now);
    assert_eq!(
        attention_and_turns(&replay),
        (AgentRuntimeAttention::ApprovalRequired, true, 1)
    );
}

/// The person approves with Enter in the terminal (#1279). Whether the
/// next report is the turn's Stop (the approved tool was the last call, or
/// the reporter left out the tool calls after it) or a later tool call, the
/// turn ends past the approval it asked, and it counts: the answer belongs
/// to that turn.
#[test]
fn an_approval_answered_in_the_terminal_ends_with_its_turn() {
    for next_tool_call_reported in [false, true] {
        let (mut replay, now) = approval_asked_in_a_turn();
        approve_in_the_terminal(&mut replay);
        let mut sequence = 3;
        if next_tool_call_reported {
            replay
                .apply_agent_state_report_at(report(sequence, "turn-1", false), now)
                .unwrap();
            sequence += 1;
        }
        stop(&mut replay, sequence, now);
        assert_eq!(
            attention_and_turns(&replay),
            (AgentRuntimeAttention::None, false, 1),
            "next tool call reported: {next_tool_call_reported}"
        );
    }
}

/// The same approval in a turn that leaves only scheduled work: the answer is
/// part of that turn, so its Stop still proves that nothing else is left, also
/// when the Host reads the dialog's end only later. A prompt typed over it does
/// not become part of it.
#[test]
fn an_approved_turn_can_leave_only_scheduled_work() {
    for prompt_typed in [false, true] {
        let (mut replay, now) = approval_asked_in_a_turn();
        approve_in_the_terminal(&mut replay);
        if prompt_typed {
            replay
                .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
                .unwrap();
        }
        let mut stopped = report(3, "turn-1", false);
        stopped.activity = AgentRuntimeActivity::Waiting;
        stopped.background_work = true;
        stopped.scheduled_only = true;
        replay.apply_agent_state_report_at(stopped, now).unwrap();
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(1))
            .unwrap();
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.scheduled_only, !prompt_typed, "{state:?}");
        assert!(!replay.is_scheduled_work_stop_boundary(), "{state:?}");
        replay.ingest_output(DONE).unwrap();
        assert_eq!(
            replay.is_scheduled_work_stop_boundary(),
            !prompt_typed,
            "{:?}",
            replay.agent_runtime_state()
        );
    }
}

/// So does a turn whose approval the person's own hook answered, however late
/// the Host reads that the dialog closed.
#[test]
fn a_turn_a_hook_approved_can_leave_only_scheduled_work() {
    for (before_the_stop, while_it_settles) in [
        (&[WORKING, DONE][..], &[][..]),
        (&[WORKING], &[DONE]),
        (&[], &[WORKING, DONE]),
    ] {
        let (mut replay, now) = approval_asked_in_a_turn();
        for status in before_the_stop {
            replay.ingest_output(status).unwrap();
        }
        let mut stopped = report(3, "turn-1", false);
        stopped.activity = AgentRuntimeActivity::Waiting;
        stopped.background_work = true;
        stopped.scheduled_only = true;
        replay.apply_agent_state_report_at(stopped, now).unwrap();
        for status in while_it_settles {
            replay.ingest_output(status).unwrap();
        }
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(1))
            .unwrap();
        assert!(
            replay.is_scheduled_work_stop_boundary(),
            "{before_the_stop:?}, {while_it_settles:?}: {:?}",
            replay.agent_runtime_state()
        );
    }
}

/// The person's own hook approves the request (#1595), so no key reaches
/// the terminal: the program closes its dialog and works on. The turn's Stop
/// ends the approval and counts, whether the program closes its dialog and
/// reports its turn done before that or while it settles, and whether or not
/// it then shows a dialog of its own.
#[test]
fn an_approval_a_hook_answered_ends_with_its_turn() {
    for (before_the_stop, while_it_settles) in [
        (&[WORKING, DONE][..], &[][..]),
        (&[WORKING], &[DONE]),
        (&[WORKING], &[DONE, DIALOG_OPEN]),
        (&[], &[WORKING, DONE]),
    ] {
        let (mut replay, now) = approval_asked_in_a_turn();
        for status in before_the_stop {
            replay.ingest_output(status).unwrap();
        }
        stop_settling_over(&mut replay, 3, now, while_it_settles);
        let state = replay.agent_runtime_state.as_ref().unwrap();
        assert_eq!(
            (
                state.attention,
                state.attention_id.as_deref(),
                state.turn_completed_count
            ),
            (AgentRuntimeAttention::None, None, 1),
            "{before_the_stop:?}, {while_it_settles:?}"
        );
    }
}

/// A program that shows no dialog says nothing of a failure or a sign-in:
/// neither is a dialog's to answer, so the turn's end keeps them.
#[test]
fn a_completion_without_a_dialog_keeps_a_failure_and_a_sign_in() {
    for (attention, startup_gate) in [
        (AgentRuntimeAttention::Error, None),
        (
            AgentRuntimeAttention::InputRequired,
            Some(AgentStartupGate::Login),
        ),
    ] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(report(1, "turn-1", false), now)
            .unwrap();
        replay.ingest_output(WORKING).unwrap();
        let mut stopped = report(2, "turn-1", false);
        stopped.activity = AgentRuntimeActivity::Waiting;
        stopped.attention = attention;
        stopped.startup_gate = startup_gate;
        replay.apply_agent_state_report_at(stopped, now).unwrap();
        stop(&mut replay, 3, now);
        assert_eq!(attention_and_turns(&replay), (attention, true, 1));
    }
}

/// The Host writes the answer from a chat card or the phone, which submits
/// nothing but is key input all the same. The turn's Stop ends the approval
/// the same way.
#[test]
fn an_approval_answered_through_the_host_ends_with_its_turn() {
    let (mut replay, now) = approval_asked_in_a_turn();
    replay.record_controller_key_input();
    replay.record_controller_non_inserting_key().unwrap();
    stop(&mut replay, 3, now);
    assert_eq!(
        attention_and_turns(&replay),
        (AgentRuntimeAttention::None, false, 1)
    );
}

/// A prompt typed over the turn, alone or after the approval's answer,
/// waits for a turn of its own. The Stop still ends the approval, but counts
/// no turn a waiter could take for that prompt's; the prompt's turn does.
#[test]
fn a_prompt_typed_over_an_approval_waits_for_its_own_turn() {
    for answered_first in [false, true] {
        let (mut replay, now) = approval_asked_in_a_turn();
        if answered_first {
            approve_in_the_terminal(&mut replay);
        }
        replay.record_controller_key_input();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        stop(&mut replay, 3, now);
        assert_eq!(
            attention_and_turns(&replay),
            (AgentRuntimeAttention::None, false, 0),
            "answered first: {answered_first}"
        );
        assert!(replay.has_pending_controller_input());

        replay
            .apply_agent_state_report_at(report(4, "turn-2", false), now)
            .unwrap();
        assert!(!replay.has_pending_controller_input());
        replay
            .apply_agent_state_report_at(report(5, "turn-2", true), now)
            .unwrap();
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(2))
            .unwrap();
        assert_eq!(
            attention_and_turns(&replay).2,
            1,
            "answered first: {answered_first}"
        );
    }
}

/// The person types `text` in the terminal, the Host having read the
/// program `read` before it.
fn type_in_terminal(replay: &mut TerminalReplay, text: &str, read: ProgramStatusRead) {
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(ControllerDraftEdit::inserted(text), read)
        .unwrap();
}

/// Claude Code's permission dialog takes `1` as its first option with no
/// Enter (#1585). The dialog took the key, so the line holds nothing: the
/// key waits as an Enter's answer does while the approved tool runs, until
/// the provider reports or the program rests. Once the person interrupted
/// the tool and the program rests, nothing is pending and prompts are
/// admitted. Claude Code 2.1.346 reports no hook while the approved tool
/// runs; a provider that does acknowledges the answer earlier.
#[test]
fn a_digit_that_answers_a_dialog_is_no_draft() {
    for tool_reported in [false, true] {
        let (mut replay, now) = approval_asked_in_a_turn();
        type_in_terminal(&mut replay, "1", ProgramStatusRead::Settled);
        assert!(!replay.has_unsubmitted_controller_draft());
        assert!(
            replay.has_pending_controller_input(),
            "it waits as an answer"
        );

        replay.ingest_output(WORKING).unwrap();
        if tool_reported {
            replay
                .apply_agent_state_report_at(report(3, "turn-1", false), now)
                .unwrap();
        }
        assert_eq!(
            replay.has_pending_controller_input(),
            !tool_reported,
            "tool reported: {tool_reported}"
        );
        replay.record_controller_interrupt_request().unwrap();
        replay.ingest_output(IDLE).unwrap();
        assert!(!replay.has_pending_controller_input(), "{tool_reported}");
        assert!(
            !replay.has_unsubmitted_controller_draft(),
            "{tool_reported}"
        );
        assert_eq!(
            admission(&replay),
            AgentPromptAdmission::Eligible,
            "tool reported: {tool_reported}"
        );
    }
}

/// The approved turn ends with its Stop. The digit's answer belongs to that
/// turn, which ends the approval and counts, and prompts are admitted once
/// the program rests.
#[test]
fn a_digit_answer_ends_its_approval_with_the_turn() {
    let (mut replay, now) = approval_asked_in_a_turn();
    type_in_terminal(&mut replay, "1", ProgramStatusRead::Settled);
    stop(&mut replay, 3, now);
    assert_eq!(
        attention_and_turns(&replay),
        (AgentRuntimeAttention::None, false, 1)
    );
    replay.ingest_output(IDLE).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// A digit that answers a dialog begins no conversation, as an Enter that
/// answers it does not, so a fresh agent's brief keeps its one attempt and
/// is admitted once the program rests.
#[test]
fn a_digit_answer_keeps_a_fresh_briefs_attempt() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    type_in_terminal(&mut replay, "1", ProgramStatusRead::Settled);
    let fresh = fresh_agent_prompt_target();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending
    );
    replay.ingest_output(IDLE).unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Eligible
    );
}

/// Down moves the dialog's selection and Escape dismisses it. Neither puts
/// anything into the line, so nothing is pending once the program rests.
#[test]
fn keys_that_choose_in_a_dialog_leave_no_draft_after_it_closed() {
    let (mut replay, _) = turn_ended();
    replay.ingest_output(DIALOG_OPEN).unwrap();
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(!replay.has_unsubmitted_controller_draft());
    replay.record_controller_interrupt_request().unwrap();
    replay.ingest_output(IDLE).unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// A key in the terminal, as the Host folds it.
#[derive(Clone, Copy, Debug)]
enum Key {
    Typed(&'static str, ProgramStatusRead),
    Escape,
    /// Ctrl+C, or the Host's own answer to an approval.
    NonInserting,
}

/// Only a key the dialog surely took is its own. A key after one that may
/// have answered or dismissed the dialog, the rest of a write after its
/// first character, or a key the Host did not read the program before, may
/// have reached the prompt past a close the Host has not read, so it stays
/// the person's draft.
#[test]
fn keys_that_may_have_reached_the_prompt_stay_a_draft() {
    use Key::{Escape, NonInserting, Typed};
    use ProgramStatusRead::{Settled, Unsettled};

    let cases = [
        vec![Typed("1", Settled), Typed("x", Settled)],
        vec![Escape, Typed("x", Settled)],
        vec![NonInserting, Typed("x", Settled)],
        vec![Typed("1x", Settled)],
        vec![Typed("1", Unsettled)],
    ];
    for keys in cases {
        let (mut replay, _) = turn_ended();
        replay.ingest_output(DIALOG_OPEN).unwrap();
        for key in keys.iter().copied() {
            match key {
                Typed(text, read) => type_in_terminal(&mut replay, text, read),
                Escape => {
                    replay.record_controller_interrupt_request().unwrap();
                }
                NonInserting => {
                    replay.record_controller_non_inserting_key().unwrap();
                }
            }
        }
        replay.ingest_output(DONE).unwrap();
        assert!(replay.has_unsubmitted_controller_draft(), "{keys:?}");
        assert_eq!(
            admission(&replay),
            AgentPromptAdmission::Refused,
            "{keys:?}"
        );
    }
}

/// A Host that can not settle the program's output (Windows) reads a dialog
/// settled once the program wrote nothing for as long as a card's answer
/// waits, and only while the program itself reports that dialog open.
#[test]
fn a_host_that_can_not_settle_reads_a_reported_dialog_once_the_program_is_quiet() {
    use ProgramStatusRead::{Settled, Unsettled};

    let (mut replay, _) = turn_ended();
    let shown = Instant::now();
    let after = |ms| shown + Duration::from_millis(ms);
    assert_eq!(
        replay.read_without_settling(after(60_000)),
        Unsettled,
        "the program reports nothing"
    );
    replay.ingest_output_at(DIALOG_OPEN, shown).unwrap();
    for (ms, read) in [(0, Unsettled), (249, Unsettled), (250, Settled)] {
        assert_eq!(replay.read_without_settling(after(ms)), read, "{ms} ms");
    }
    replay
        .ingest_output_at(b"any output at all", after(1_000))
        .unwrap();
    for (ms, read) in [(1_000, Unsettled), (1_249, Unsettled), (1_250, Settled)] {
        assert_eq!(replay.read_without_settling(after(ms)), read, "{ms} ms");
    }
    for closed in [WORKING, DONE] {
        replay.ingest_output_at(closed, after(2_000)).unwrap();
        assert_eq!(
            replay.read_without_settling(after(60_000)),
            Unsettled,
            "the dialog closed"
        );
    }
}

/// The provider's report of an answered dialog can arrive before the program
/// says that the dialog closed. Up and Enter may then submit a recalled prompt
/// of the person's own, so the Host no longer reads that dialog settled,
/// however quiet the program is. The program's next dialog is read again.
#[test]
fn a_host_that_can_not_settle_trusts_no_dialog_whose_answer_was_acknowledged() {
    use ProgramStatusRead::{Settled, Unsettled};

    let (mut replay, now) = turn_ended();
    let quiet = now + Duration::from_secs(60);
    replay.ingest_output_at(DIALOG_OPEN, now).unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, Settled)
        .unwrap();
    assert_eq!(replay.read_without_settling(quiet), Settled);

    replay
        .apply_agent_state_report_at(report(3, "turn-2", false), now)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(replay.read_without_settling(quiet), Unsettled);

    replay.ingest_output_at(DONE, now).unwrap();
    replay.ingest_output_at(DIALOG_OPEN, now).unwrap();
    assert_eq!(replay.read_without_settling(quiet), Settled);
}
