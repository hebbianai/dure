//! An Enter that started no turn stops refusing agent prompts once the
//! program rested throughout and is back at its empty prompt; an Enter the
//! program took up still waits for its provider report (#1386). The screens
//! and status reports are Claude Code 2.1.337's in a real Hmux Host: it
//! reports `working` within milliseconds of a prompt, a shell command or a
//! compaction, and nothing at all for an empty Enter, `/model` or `/status`.
//! Once its turn ended beside a background agent, Claude Code 2.1.351 says
//! `working` until that agent ends, and draws its prompt as at rest (#2705).
use super::super::line_reading::{LINE_SETTLE, TURNLESS_SUBMIT_SETTLE};
use super::super::provider_prompt::REPORT_DELAY;
use super::emptied_line::{after_a_turn, at_prompt, input_box};
use super::line_steps::{draws, ticks_for, ticks_from, types};
use super::*;
use crate::local_protocol::AgentStateReportCausality;

const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";
const WORKING: &[u8] = b"\x1b]7501;state=working:app=claude-code\x07";
const DONE: &[u8] = b"\x1b]7501;state=done:app=claude-code\x07";
const PERMISSION: &[u8] = b"\x1b]7501;state=blocked:kind=permission:app=claude-code\x07";
const MODEL_PICKER: &[u8] =
    b"\x1b[H\x1b[2JSelect model\r\n\r\n> 1. Default\r\n  2. Opus\r\n\x1b[?25l";
const MODEL_PICKER_ON_THE_SECOND: &[u8] =
    b"\x1b[H\x1b[2JSelect model\r\n\r\n  1. Default\r\n> 2. Opus\r\n\x1b[?25l";
/// Longer than any look the Host makes for an Enter that started no turn.
const LONG: Duration = Duration::from_secs(20);

/// Claude resting at its empty prompt, before any turn.
fn resting_at_prompt() -> TerminalReplay {
    let mut replay = at_prompt();
    draws(&mut replay, IDLE);
    replay
}

/// Claude resting at its empty prompt after a turn.
fn resting_after_a_turn() -> TerminalReplay {
    let mut replay = after_a_turn();
    draws(&mut replay, DONE);
    replay
}

/// What Claude's hook reports as event `sequence` of turn `work`.
fn hook(
    sequence: u64,
    work: &str,
    activity: AgentRuntimeActivity,
    background_work: bool,
) -> AgentStateReportObservation {
    let mut report = state_report(activity, AgentRuntimeAttention::None, false);
    report.background_work = background_work;
    report.causality = Some(AgentStateReportCausality {
        sequence,
        work_id: Some(work.into()),
    });
    report
}

/// Claude at its empty prompt after a turn that ended beside a background
/// agent, which runs on.
fn resting_beside_background_work() -> TerminalReplay {
    let mut replay = at_prompt();
    types(&mut replay, "Run the checks.");
    draws(&mut replay, &input_box(30, 100, &["Run the checks."]));
    presses_enter(&mut replay);
    draws(&mut replay, WORKING);
    replay
        .apply_agent_state_report(hook(1, "turn-1", AgentRuntimeActivity::Working, false))
        .unwrap();
    draws(&mut replay, &input_box(30, 100, &[""]));
    replay
        .apply_agent_state_report(hook(2, "turn-1", AgentRuntimeActivity::Waiting, true))
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.background_work),
        (AgentRuntimeActivity::Working, true)
    );
    assert_released(&replay, "resting beside its work");
    replay
}

fn presses_enter(replay: &mut TerminalReplay) {
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
}

/// The provider reports a whole turn.
fn runs_a_turn(replay: &mut TerminalReplay) {
    for observation in [
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    ] {
        replay.observe_agent_runtime_state(observation).unwrap();
    }
}

fn admission(replay: &TerminalReplay) -> AgentPromptAdmission {
    replay.agent_prompt_admission(&existing_conversation_prompt_target())
}

fn assert_waits(replay: &TerminalReplay, case: &str) {
    assert!(replay.has_pending_controller_input(), "{case}");
    assert_eq!(admission(replay), AgentPromptAdmission::Refused, "{case}");
}

/// `assert_waits` for a prompt that arrives `at`, the time the last ticks
/// reached: the Host's wait for a program that has not answered the Enter
/// yet, or for a turn's report, is over by then.
fn assert_waits_at(replay: &TerminalReplay, at: Instant, case: &str) {
    assert!(replay.has_pending_controller_input(), "{case}");
    assert_eq!(
        replay.agent_prompt_admission_at(&existing_conversation_prompt_target(), at),
        AgentPromptAdmission::Refused,
        "{case}"
    );
}

/// The Enter still holds prompts back, but it will settle without the person,
/// so a sender that may wait for it waits (#2705).
fn assert_sender_waits(replay: &TerminalReplay, case: &str) {
    assert!(replay.has_pending_controller_input(), "{case}");
    assert_eq!(admission(replay), AgentPromptAdmission::Pending, "{case}");
}

fn assert_released(replay: &TerminalReplay, case: &str) {
    assert!(!replay.has_pending_controller_input(), "{case}");
    assert_eq!(admission(replay), AgentPromptAdmission::Eligible, "{case}");
}

#[test]
fn an_enter_on_an_empty_prompt_stops_refusing_prompts_once_the_program_rests_there() {
    // Before any turn the prompt is the one the Enter was pressed at; after
    // one it is also the one that turn proved.
    for (case, mut replay) in [
        ("before a turn", resting_at_prompt()),
        ("after a turn", resting_after_a_turn()),
    ] {
        presses_enter(&mut replay);
        assert_sender_waits(&replay, case);
        // Claude draws nothing for it.
        let start = Instant::now();
        ticks_from(&mut replay, start, TURNLESS_SUBMIT_SETTLE / 2);
        assert_sender_waits(&replay, case);
        ticks_from(&mut replay, start, TURNLESS_SUBMIT_SETTLE);
        assert_released(&replay, case);
        // The next Enter is looked at on its own.
        presses_enter(&mut replay);
        let later = start + LONG;
        ticks_from(&mut replay, later, TURNLESS_SUBMIT_SETTLE / 2);
        assert_sender_waits(&replay, case);
        ticks_from(&mut replay, later, TURNLESS_SUBMIT_SETTLE);
        assert_released(&replay, case);
    }
}

/// The person runs `/model` at Claude's prompt, `replay`, and `closes` its
/// picker. Until it closes, the picker stands where the prompt was.
fn closes_a_picker(case: &str, mut replay: TerminalReplay, closes: impl Fn(&mut TerminalReplay)) {
    types(&mut replay, "/model");
    draws(&mut replay, &input_box(30, 100, &["/model"]));
    presses_enter(&mut replay);
    draws(&mut replay, MODEL_PICKER);
    ticks_for(&mut replay, LONG);
    assert_waits(&replay, &format!("{case}: the picker is open"));
    let closed_at = Instant::now();
    closes(&mut replay);
    ticks_from(&mut replay, closed_at, LONG);
    assert_waits_at(
        &replay,
        closed_at + LONG,
        &format!("{case}: the picker is still drawn"),
    );
    // Claude notes the model above its prompt.
    draws(&mut replay, &input_box(28, 100, &[""]));
    ticks_for(
        &mut replay,
        LINE_SETTLE + TURNLESS_SUBMIT_SETTLE + Duration::from_secs(1),
    );
    assert_released(
        &replay,
        &format!("{case}: back at the prompt, a row higher"),
    );
}

fn presses_an_arrow(replay: &mut TerminalReplay) {
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
    draws(replay, MODEL_PICKER_ON_THE_SECOND);
}

#[test]
fn a_local_command_stops_refusing_prompts_once_its_picker_closed() {
    let escape = |replay: &mut TerminalReplay| {
        replay.record_controller_interrupt_request().unwrap();
    };
    let arrow_then_escape = |replay: &mut TerminalReplay| {
        presses_an_arrow(replay);
        escape(replay);
    };
    let arrow_then_enter = |replay: &mut TerminalReplay| {
        presses_an_arrow(replay);
        presses_enter(replay);
    };
    for (when, replay) in [
        ("before a turn", resting_at_prompt as fn() -> TerminalReplay),
        ("after a turn", resting_after_a_turn),
        ("beside background work", resting_beside_background_work),
    ] {
        closes_a_picker(&format!("Escape, {when}"), replay(), escape);
        closes_a_picker(
            &format!("an option chosen, {when}"),
            replay(),
            arrow_then_enter,
        );
    }
    // Before any turn the arrow leaves input the Host cannot read on another
    // row (`line_reading`), which holds prompts on its own.
    closes_a_picker(
        "an arrow, then Escape",
        resting_after_a_turn(),
        arrow_then_escape,
    );
}

#[test]
fn a_prompt_the_program_took_up_waits_for_its_provider_report() {
    // Claude shows its empty prompt while it works, and its hooks may
    // report its turn seconds after it began, or even after it ended.
    for (case, reports) in [
        ("working, then done", vec![WORKING.to_vec(), DONE.to_vec()]),
        (
            "working and done in one read",
            vec![[WORKING, DONE].concat()],
        ),
    ] {
        let mut replay = resting_after_a_turn();
        types(&mut replay, "Say hi.");
        draws(&mut replay, &input_box(30, 100, &["Say hi."]));
        presses_enter(&mut replay);
        for report in reports {
            draws(&mut replay, &report);
            draws(&mut replay, &input_box(30, 100, &[""]));
            ticks_for(&mut replay, LONG);
            assert_waits(&replay, case);
        }
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        assert!(!replay.has_pending_controller_input(), "{case}");
    }
}

/// The program says it works for the background agent throughout, so no
/// busy report tells a turn the Enter began; the provider, which reports one
/// before the empty prompt has shown for `TURNLESS_SUBMIT_SETTLE`, reported
/// none.
#[test]
fn an_enter_beside_background_work_stops_refusing_prompts_once_no_turn_was_reported() {
    let mut replay = resting_beside_background_work();
    presses_enter(&mut replay);
    assert_sender_waits(&replay, "the Enter");
    let start = Instant::now();
    ticks_from(
        &mut replay,
        start,
        TURNLESS_SUBMIT_SETTLE - Duration::from_millis(1),
    );
    assert_sender_waits(&replay, "a turn it began may still be reported");
    ticks_from(&mut replay, start, TURNLESS_SUBMIT_SETTLE);
    assert_released(&replay, "it started no turn");
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.background_work),
        (AgentRuntimeActivity::Working, true)
    );
}

/// The person answers a background agent's approval in the terminal, and
/// presses Enter at the empty prompt the program shows again before a turn
/// the answer began could have been reported (#2705). That Enter starts no
/// turn: it stops refusing prompts once the empty prompt has shown for
/// `TURNLESS_SUBMIT_SETTLE` with no turn reported, as one pressed later does,
/// and not only at the agent's next report.
#[test]
fn an_enter_at_the_prompt_just_after_an_answer_starts_its_own_look() {
    let mut replay = resting_beside_background_work();
    draws(&mut replay, PERMISSION);
    presses_enter(&mut replay);
    assert_waits(&replay, "the answer");
    draws(&mut replay, WORKING);
    draws(&mut replay, &input_box(30, 100, &[""]));
    presses_enter(&mut replay);
    assert_sender_waits(&replay, "the Enter at the prompt");
    let start = Instant::now();
    ticks_from(
        &mut replay,
        start,
        TURNLESS_SUBMIT_SETTLE - Duration::from_millis(1),
    );
    assert_sender_waits(&replay, "a turn either began may still be reported");
    ticks_from(&mut replay, start, TURNLESS_SUBMIT_SETTLE);
    assert_released(&replay, "neither began a turn");
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.background_work),
        (AgentRuntimeActivity::Working, true)
    );
}

/// A prompt typed there begins a turn, which the provider reports in time:
/// the Enter waits for that report, though the program showed its empty
/// prompt all along.
#[test]
fn a_prompt_typed_beside_background_work_waits_for_its_report() {
    let mut replay = resting_beside_background_work();
    types(&mut replay, "Say hi.");
    draws(&mut replay, &input_box(30, 100, &["Say hi."]));
    presses_enter(&mut replay);
    draws(&mut replay, &input_box(30, 100, &[""]));
    ticks_for(
        &mut replay,
        TURNLESS_SUBMIT_SETTLE - Duration::from_millis(1),
    );
    assert_sender_waits(&replay, "its turn is reported in time");
    replay
        .apply_agent_state_report(hook(3, "turn-2", AgentRuntimeActivity::Working, false))
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.background_work),
        (AgentRuntimeActivity::Working, false)
    );
}

/// A background agent's tool call may overtake the report of the turn a
/// prompt typed there began: the Enter waits for that turn all the same.
#[test]
fn a_prompt_whose_turn_report_was_overtaken_beside_background_work_waits() {
    let mut replay = resting_beside_background_work();
    types(&mut replay, "Say hi.");
    draws(&mut replay, &input_box(30, 100, &["Say hi."]));
    presses_enter(&mut replay);
    draws(&mut replay, &input_box(30, 100, &[""]));
    replay
        .apply_agent_state_report(hook(4, "turn-1", AgentRuntimeActivity::Working, true))
        .unwrap();
    replay
        .apply_agent_state_report(hook(3, "turn-2", AgentRuntimeActivity::Working, false))
        .unwrap();
    ticks_for(&mut replay, LONG);
    assert_waits(&replay, "its turn runs");
}

/// Where the provider's own turn runs, a prompt typed into it may start the
/// next one, so the Enter waits for its report however long.
#[test]
fn an_enter_during_a_reported_turn_waits_for_its_report() {
    let mut replay = at_prompt();
    types(&mut replay, "Run the checks.");
    draws(&mut replay, &input_box(30, 100, &["Run the checks."]));
    presses_enter(&mut replay);
    draws(&mut replay, WORKING);
    replay
        .apply_agent_state_report(hook(1, "turn-1", AgentRuntimeActivity::Working, false))
        .unwrap();
    draws(&mut replay, &input_box(30, 100, &[""]));
    presses_enter(&mut replay);
    ticks_for(&mut replay, LONG);
    assert_waits(&replay, "the turn runs");
}

#[test]
fn an_enter_after_a_denied_approval_stops_refusing_prompts_too() {
    // Escape denied the approval, which Claude reports only as `idle`
    // (`provider_prompt`). It rests from there on, so the next Enter on its
    // empty prompt is judged like any other.
    let mut replay = resting_after_a_turn();
    types(&mut replay, "Run it.");
    draws(&mut replay, &input_box(30, 100, &["Run it."]));
    presses_enter(&mut replay);
    draws(&mut replay, WORKING);
    for (activity, attention) in [
        (AgentRuntimeActivity::Working, AgentRuntimeAttention::None),
        (
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
        ),
    ] {
        replay
            .apply_agent_state_report(state_report(activity, attention, false))
            .unwrap();
    }
    draws(&mut replay, PERMISSION);
    replay.record_controller_key_input();
    replay.record_controller_interrupt_request().unwrap();
    draws(&mut replay, IDLE);
    draws(&mut replay, &input_box(30, 100, &[""]));
    assert_released(&replay, "the denied approval left nothing waiting");
    presses_enter(&mut replay);
    assert_sender_waits(&replay, "an Enter at the prompt");
    ticks_for(&mut replay, TURNLESS_SUBMIT_SETTLE);
    assert_released(&replay, "the Enter started no turn");
}

#[test]
fn an_enter_with_text_counts_only_from_a_draw_after_it() {
    // A program slow to read its input still shows its empty prompt from
    // before the text: a prompt written with its Enter, or typed faster
    // than the program drew it.
    let written_whole = |replay: &mut TerminalReplay| {
        replay
            .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
            .unwrap();
    };
    let typed_fast = |replay: &mut TerminalReplay| {
        types(replay, "Say hi.");
        presses_enter(replay);
    };
    let an_empty_enter_then_typed_fast = |replay: &mut TerminalReplay| {
        presses_enter(replay);
        typed_fast(replay);
    };
    for (case, submits) in [
        (
            "written whole",
            &written_whole as &dyn Fn(&mut TerminalReplay),
        ),
        ("typed fast", &typed_fast),
        (
            "an empty Enter, then typed fast",
            &an_empty_enter_then_typed_fast,
        ),
    ] {
        let mut replay = resting_after_a_turn();
        submits(&mut replay);
        let entered_at = Instant::now();
        ticks_from(&mut replay, entered_at, LONG);
        assert_waits_at(&replay, entered_at + LONG, case);
        // Its first frame after the stall is still the prompt from before.
        draws(&mut replay, &input_box(30, 100, &[""]));
        let drawn_at = entered_at + LONG + Duration::from_secs(1);
        let short_of_the_wait = TURNLESS_SUBMIT_SETTLE - Duration::from_millis(1);
        ticks_from(&mut replay, drawn_at, short_of_the_wait);
        assert_sender_waits(&replay, case);
        // Then it reads the text and reports the turn.
        draws(&mut replay, WORKING);
        ticks_from(&mut replay, drawn_at + TURNLESS_SUBMIT_SETTLE, LONG);
        assert_waits(&replay, case);
    }
}

#[test]
fn an_enter_shares_the_wait_of_an_earlier_one_the_program_took_up() {
    let mut replay = resting_after_a_turn();
    types(&mut replay, "Say hi.");
    presses_enter(&mut replay);
    draws(&mut replay, WORKING);
    draws(&mut replay, DONE);
    // Its report is still to come when the person presses Enter again.
    presses_enter(&mut replay);
    ticks_for(&mut replay, LONG);
    assert_waits(&replay, "the earlier prompt's report is still due");
}

#[test]
fn an_enter_while_the_program_works_waits_for_its_provider_report() {
    let mut replay = resting_after_a_turn();
    draws(&mut replay, WORKING);
    presses_enter(&mut replay);
    draws(&mut replay, DONE);
    ticks_for(&mut replay, LONG);
    assert_waits(&replay, "queued input may start the next turn");
}

#[test]
fn an_enter_waits_for_its_provider_report_once_the_program_dropped_its_status() {
    let mut replay = resting_at_prompt();
    presses_enter(&mut replay);
    // A full reset takes every record the program wrote along.
    draws(&mut replay, b"\x1bc");
    draws(&mut replay, &input_box(30, 100, &[""]));
    ticks_for(&mut replay, LONG);
    assert_waits(&replay, "nothing says the program still rests");
}

#[test]
fn an_enter_waits_for_its_provider_report_without_the_programs_status() {
    let mut replay = at_prompt();
    presses_enter(&mut replay);
    ticks_for(&mut replay, LONG);
    assert_waits(&replay, "nothing says the program took nothing up");
}

#[test]
fn a_second_enter_before_the_redraw_teaches_no_prompt() {
    // The second Enter lands while the screen still shows the first one's
    // line, so where the cursor stands is not where a line starts.
    let mut replay = resting_at_prompt();
    types(&mut replay, "go");
    draws(&mut replay, &input_box(30, 100, &["go"]));
    presses_enter(&mut replay);
    presses_enter(&mut replay);
    draws(&mut replay, WORKING);
    runs_a_turn(&mut replay);
    draws(&mut replay, DONE);
    draws(&mut replay, &input_box(30, 100, &[""]));
    // The same text is back on the line, and a resize moves it.
    types(&mut replay, "go");
    draws(&mut replay, &input_box(28, 100, &["go"]));
    ticks_for(&mut replay, LONG);
    assert!(replay.has_unsubmitted_controller_draft());
    assert_waits(&replay, "the line still holds the text");
}

#[test]
fn an_enter_on_a_recalled_line_the_host_gave_up_on_teaches_no_prompt() {
    // The program draws the recalled line only after the Host ended its
    // draft, so the Enter counts as one on an empty line, and the cursor
    // stands after the recalled text.
    let recall = |replay: &mut TerminalReplay| {
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::InsertedUncounted,
                ProgramStatusRead::Unsettled,
            )
            .unwrap();
    };
    let mut replay = resting_after_a_turn();
    recall(&mut replay);
    ticks_for(&mut replay, LINE_SETTLE * 2);
    assert!(!replay.has_unsubmitted_controller_draft());
    draws(&mut replay, &input_box(30, 100, &["go"]));
    presses_enter(&mut replay);
    draws(&mut replay, WORKING);
    runs_a_turn(&mut replay);
    draws(&mut replay, DONE);
    draws(&mut replay, &input_box(30, 100, &[""]));
    // The same line is recalled, and a resize moves it.
    recall(&mut replay);
    draws(&mut replay, &input_box(28, 100, &["go"]));
    ticks_for(&mut replay, LONG);
    assert!(replay.has_unsubmitted_controller_draft());
    assert_waits(&replay, "the line still holds the text");
}

#[test]
fn an_enter_on_a_line_the_screen_shows_cleared_is_judged_at_once() {
    // Two Escapes clear Claude's line, and the Enter after them draws nothing.
    let mut replay = resting_after_a_turn();
    types(&mut replay, "go");
    draws(&mut replay, &input_box(30, 100, &["go"]));
    replay.record_controller_interrupt_request().unwrap();
    replay.record_controller_interrupt_request().unwrap();
    draws(&mut replay, &input_box(30, 100, &[""]));
    assert!(replay.has_unsubmitted_controller_draft(), "still counted");
    presses_enter(&mut replay);
    assert_sender_waits(&replay, "just pressed");
    ticks_for(&mut replay, TURNLESS_SUBMIT_SETTLE);
    assert_released(&replay, "the Enter submitted nothing");
}

#[test]
fn an_enter_after_a_key_the_program_never_drew_counts_only_from_a_draw() {
    // Up may recall a line the stalled program has not drawn. The Host ends
    // its draft when the line still reads empty, but the Enter then submits
    // whatever the key put there.
    let mut replay = resting_after_a_turn();
    let start = Instant::now();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
    ticks_from(&mut replay, start, LINE_SETTLE * 2);
    assert!(!replay.has_unsubmitted_controller_draft());
    presses_enter(&mut replay);
    ticks_from(&mut replay, start + LINE_SETTLE * 2, LONG);
    assert_waits_at(
        &replay,
        start + LINE_SETTLE * 2 + LONG,
        "nothing shows what the key did",
    );
    // Once the program drew, its empty prompt counts.
    draws(&mut replay, &input_box(28, 100, &[""]));
    let drawn_at = start + LINE_SETTLE * 2 + LONG + Duration::from_secs(1);
    ticks_from(&mut replay, drawn_at, TURNLESS_SUBMIT_SETTLE);
    assert_released(&replay, "back at the empty prompt");
}

#[test]
fn a_key_that_draws_nothing_leaves_the_empty_prompt_to_be_judged() {
    // Claude draws nothing for Escape or Backspace on its empty prompt.
    let escape = |replay: &mut TerminalReplay| {
        replay.record_controller_interrupt_request().unwrap();
    };
    let backspace = |replay: &mut TerminalReplay| {
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::Erased(1),
                ProgramStatusRead::Unsettled,
            )
            .unwrap();
    };
    let closes_a_panel = |replay: &mut TerminalReplay| {
        types(replay, "/status");
        draws(replay, &input_box(30, 100, &["/status"]));
        presses_enter(replay);
        draws(replay, MODEL_PICKER);
        escape(replay);
        draws(replay, &input_box(28, 100, &[""]));
    };
    for (case, keys) in [
        (
            "Escape, then Enter",
            &(|replay: &mut TerminalReplay| {
                escape(replay);
                presses_enter(replay);
            }) as &dyn Fn(&mut TerminalReplay),
        ),
        ("Backspace, then Enter", &|replay| {
            backspace(replay);
            presses_enter(replay);
        }),
        ("a panel closed with a second Escape", &|replay| {
            closes_a_panel(replay);
            escape(replay);
        }),
        ("an Enter right after a closed panel", &|replay| {
            closes_a_panel(replay);
            presses_enter(replay);
        }),
    ] {
        let mut replay = resting_after_a_turn();
        keys(&mut replay);
        assert_sender_waits(&replay, case);
        ticks_for(&mut replay, TURNLESS_SUBMIT_SETTLE + Duration::from_secs(1));
        assert_released(&replay, case);
    }
}

#[test]
fn a_key_after_an_empty_enter_holds_it_until_the_program_draws() {
    // Up may recall a line the stalled program has read neither key of.
    let mut replay = resting_after_a_turn();
    presses_enter(&mut replay);
    let start = Instant::now();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
    ticks_from(&mut replay, start, LONG);
    assert_waits_at(&replay, start + LONG, "nothing shows what the key did");
}

#[test]
fn a_key_after_the_enter_starts_the_look_again() {
    let mut replay = resting_at_prompt();
    presses_enter(&mut replay);
    let start = Instant::now();
    let half = TURNLESS_SUBMIT_SETTLE / 2;
    ticks_from(&mut replay, start, half);
    // Ctrl+C or another key that inserts nothing, which a picker opened in
    // place of the prompt might have taken.
    replay.record_controller_non_inserting_key().unwrap();
    let after_key = start + half;
    ticks_from(&mut replay, after_key, TURNLESS_SUBMIT_SETTLE - half / 2);
    assert_sender_waits(&replay, "settled since the Enter, not since the key");
    ticks_from(&mut replay, after_key, TURNLESS_SUBMIT_SETTLE);
    assert_released(&replay, "settled since the key");
}

/// A prompt the person sends from Chat or the phone while their own Enter
/// in the terminal settles waits for it, however its provider takes input,
/// and goes in once it settled (#2705).
#[test]
fn a_prompt_waits_through_an_enter_that_began_no_turn() {
    for (case, scene) in [
        ("before a turn", resting_at_prompt as fn() -> TerminalReplay),
        ("after a turn", resting_after_a_turn),
        ("beside background work", resting_beside_background_work),
    ] {
        let mut replay = scene();
        presses_enter(&mut replay);
        let start = Instant::now();
        for target in [
            existing_conversation_prompt_target(),
            while_working_prompt_target(),
        ] {
            assert_eq!(
                replay.agent_prompt_admission(&target),
                AgentPromptAdmission::Pending,
                "{case}"
            );
        }
        ticks_from(&mut replay, start, TURNLESS_SUBMIT_SETTLE);
        assert_released(&replay, case);
    }
}

/// A picker the Enter opened stands until the person closes it, which
/// nothing but the end of a sender's wait would tell: the prompt is refused
/// at once, as anything else the person must end refuses it.
#[test]
fn a_prompt_is_refused_at_once_while_a_picker_the_enter_opened_stands() {
    let mut replay = resting_after_a_turn();
    types(&mut replay, "/model");
    draws(&mut replay, &input_box(30, 100, &["/model"]));
    presses_enter(&mut replay);
    assert_sender_waits(&replay, "the program has not answered the Enter yet");
    draws(&mut replay, MODEL_PICKER);
    for target in [
        existing_conversation_prompt_target(),
        while_working_prompt_target(),
    ] {
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Refused,
            "the picker is open"
        );
    }
}

/// The person's own prompt began a turn. Where the provider takes input while
/// it works, a prompt waits for that turn's report and then goes in beside
/// it; elsewhere it is refused once the program says it works, as before.
#[test]
fn a_prompt_waits_for_the_persons_turn_only_where_its_provider_takes_input_meanwhile() {
    let mut replay = resting_after_a_turn();
    types(&mut replay, "Say hi.");
    draws(&mut replay, &input_box(30, 100, &["Say hi."]));
    presses_enter(&mut replay);
    assert_sender_waits(&replay, "the program has not answered the Enter yet");
    draws(&mut replay, WORKING);
    assert_waits(&replay, "the provider takes no input while it works");
    assert_eq!(
        replay.agent_prompt_admission(&while_working_prompt_target()),
        AgentPromptAdmission::Pending,
        "the turn's report ends the wait"
    );
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&while_working_prompt_target()),
        AgentPromptAdmission::Eligible
    );
}

/// A wait that nothing may end without the person refuses a prompt, at once
/// or once a program that answered nothing, or a turn its provider has not
/// reported, has had the time a report takes: a shell command runs no turn
/// of the provider's, and a program may never draw (#2705).
#[test]
fn a_prompt_is_refused_once_nothing_may_end_the_persons_enter_without_them() {
    let both = [
        existing_conversation_prompt_target(),
        while_working_prompt_target(),
    ];
    let refuses = |replay: &TerminalReplay, at: Instant, case: &str| {
        assert!(replay.has_pending_controller_input(), "{case}");
        for target in &both {
            assert_eq!(
                replay.agent_prompt_admission_at(target, at),
                AgentPromptAdmission::Refused,
                "{case}"
            );
        }
    };

    let mut replay = resting_after_a_turn();
    types(&mut replay, "Say hi.");
    draws(&mut replay, &input_box(30, 100, &["Say hi."]));
    presses_enter(&mut replay);
    let pressed = Instant::now();
    assert_sender_waits(&replay, "the program has not answered the Enter yet");
    refuses(
        &replay,
        pressed + REPORT_DELAY,
        "the program never answered it",
    );

    let mut replay = resting_after_a_turn();
    types(&mut replay, "!make");
    draws(&mut replay, &input_box(30, 100, &["!make"]));
    presses_enter(&mut replay);
    let pressed = Instant::now();
    draws(&mut replay, WORKING);
    refuses(
        &replay,
        pressed + REPORT_DELAY,
        "no report of a turn came in time",
    );
    for rest in [IDLE, DONE] {
        draws(&mut replay, WORKING);
        draws(&mut replay, rest);
        refuses(&replay, pressed, "the program rests, and no report came");
    }

    let mut replay = resting_at_prompt();
    presses_enter(&mut replay);
    let pressed = Instant::now();
    draws(&mut replay, b"\x1bc");
    draws(&mut replay, &input_box(30, 100, &[""]));
    refuses(&replay, pressed, "the program dropped its status");
}

/// Whatever else holds a prompt back during the person's Enter refuses it at
/// once, as it did before senders could wait: text typed since, a dialog,
/// another conversation, and an Enter that is a fresh brief's, which the
/// program may never have read.
#[test]
fn whatever_else_holds_a_prompt_refuses_it_at_once_during_the_persons_enter() {
    let mut replay = resting_after_a_turn();
    presses_enter(&mut replay);
    types(&mut replay, "and then");
    assert_eq!(
        replay.agent_prompt_admission(&while_working_prompt_target()),
        AgentPromptAdmission::Refused,
        "text typed since"
    );

    let mut replay = resting_after_a_turn();
    presses_enter(&mut replay);
    draws(&mut replay, PERMISSION);
    assert_eq!(
        replay.agent_prompt_admission(&while_working_prompt_target()),
        AgentPromptAdmission::Refused,
        "a dialog the program reports open"
    );

    let mut replay = resting_after_a_turn();
    presses_enter(&mut replay);
    let another = AgentPromptTarget::ExistingConversation {
        expected_provider_id: "codex".into(),
        expected_conversation_id: "conversation-2".into(),
        accepts_input_while_working: true,
        limit_hold_until_unix_ms: None,
    };
    assert_eq!(
        replay.agent_prompt_admission(&another),
        AgentPromptAdmission::Refused,
        "another conversation"
    );

    let mut replay = resting_after_a_turn();
    replay
        .record_controller_submit(SubmitWrite::Brief, ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&while_working_prompt_target()),
        AgentPromptAdmission::Refused,
        "a fresh brief's Enter"
    );
}

/// A sender's prompt the Host wrote holds the next one as the person's Enter
/// does: where the provider takes input while it works, the next waits for
/// the first one's report.
#[test]
fn a_prompt_waits_for_the_report_of_one_a_sender_wrote_before_it() {
    let mut replay = resting_after_a_turn();
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    draws(&mut replay, WORKING);
    assert_waits(&replay, "the provider takes no input while it works");
    assert_eq!(
        replay.agent_prompt_admission(&while_working_prompt_target()),
        AgentPromptAdmission::Pending
    );
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&while_working_prompt_target()),
        AgentPromptAdmission::Eligible
    );
}

/// Codex draws a rule above its prompt and a blank row below it: an empty
/// Enter or a local command panel there still settles once the prompt is back.
#[test]
fn a_turnless_enter_at_a_top_ruled_prompt_settles_once_the_prompt_is_back() {
    let codex_screen = |line: &str| {
        let rule = "─".repeat(100);
        let hint = if line.is_empty() {
            "Ask Codex to do anything"
        } else {
            ""
        };
        format!(
            "\x1b[?25h\x1b[H\x1b[2J\x1b[27;1H{rule}\r\n› {line}\x1b[2m{hint}\x1b[0m\r\n\r\n  a-model · ~/project\x1b[28;{}H",
            3 + line.chars().count()
        )
        .into_bytes()
    };
    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    let (mut replay, _) = provider_ready(replay);
    draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
    draws(&mut replay, &codex_screen(""));

    // Empty Enter settles after TURNLESS_SUBMIT_SETTLE.
    presses_enter(&mut replay);
    assert!(replay.has_pending_controller_input());
    ticks_for(&mut replay, TURNLESS_SUBMIT_SETTLE);
    assert!(!replay.has_pending_controller_input());

    // Local command opens a picker, then closes back to the prompt.
    types(&mut replay, "/model");
    draws(&mut replay, &codex_screen("/model"));
    presses_enter(&mut replay);
    draws(&mut replay, MODEL_PICKER);
    ticks_for(&mut replay, LONG);
    assert!(replay.has_pending_controller_input());
    draws(&mut replay, &codex_screen(""));
    ticks_for(&mut replay, TURNLESS_SUBMIT_SETTLE);
    assert!(!replay.has_pending_controller_input());
}

/// Codex 0.180.0 draws shaded blank padding rows above and below its prompt
/// with no horizontal rules, so `PromptFrame::around` is `None`. An empty
/// Enter or local command panel there still settles once the visible empty
/// prompt returns, while a prompt the program took up still waits (#5131).
#[test]
fn a_turnless_enter_at_a_shaded_codex_prompt_settles_once_the_prompt_is_back() {
    let shaded_codex = |marker: &str, line: &str| {
        let pad = " ".repeat(100);
        let hint = if line.is_empty() {
            "Ask Codex to do anything"
        } else {
            ""
        };
        format!(
            "\x1b[?25h\x1b[H\x1b[2J\x1b[26;1H\x1b[39;48;5;234m{pad}\x1b[0m\r\n\x1b[1m{marker}\x1b[22m {line}\x1b[2m{hint}\x1b[22m\r\n\x1b[39;48;5;234m{pad}\x1b[0m\r\n  a-model · ~/project\x1b[27;{}H",
            3 + line.chars().count()
        )
        .into_bytes()
    };
    for marker in ["›", "»"] {
        let replay =
            TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
        let (mut replay, _) = provider_ready(replay);
        draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
        draws(&mut replay, &shaded_codex(marker, ""));

        // Empty Enter waits briefly as Pending, then settles after TURNLESS_SUBMIT_SETTLE.
        presses_enter(&mut replay);
        assert_sender_waits(&replay, marker);
        ticks_for(&mut replay, TURNLESS_SUBMIT_SETTLE);
        assert_released(&replay, marker);

        // Local command opens a picker, then closes back to the shaded prompt.
        types(&mut replay, "/model");
        draws(&mut replay, &shaded_codex(marker, "/model"));
        presses_enter(&mut replay);
        draws(&mut replay, MODEL_PICKER);
        ticks_for(&mut replay, LONG);
        assert_waits(&replay, marker);
        draws(&mut replay, &shaded_codex(marker, ""));
        ticks_for(&mut replay, TURNLESS_SUBMIT_SETTLE);
        assert_released(&replay, marker);

        // Codex's text-input panel (/rename) draws a non-bold `›` with a faint
        // placeholder and blank rows above/below while staying `idle`; the
        // submit must stay held past LONG until Escape restores the bold prompt.
        let rename_panel = "\x1b[?25h\x1b[H\x1b[2J\x1b[24;1H  \x1b[1mName thread\x1b[22m\r\n\r\n\x1b[36m›\x1b[39m \x1b[2mType a name and press Enter\x1b[22m\r\n\r\n  \x1b[2menter submit · esc back\x1b[22m\x1b[26;3H".as_bytes();
        types(&mut replay, "/rename");
        draws(&mut replay, &shaded_codex(marker, "/rename"));
        presses_enter(&mut replay);
        draws(&mut replay, rename_panel);
        ticks_for(&mut replay, LONG * 2);
        assert_waits(&replay, marker);
        replay.record_controller_interrupt_request().unwrap();
        draws(&mut replay, &shaded_codex(marker, ""));
        ticks_for(&mut replay, TURNLESS_SUBMIT_SETTLE);
        assert_released(&replay, marker);

        // A prompt Codex reports `working` for still waits for a provider report.
        types(&mut replay, "Say hi.");
        draws(&mut replay, &shaded_codex(marker, "Say hi."));
        presses_enter(&mut replay);
        draws(&mut replay, b"\x1b]7501;state=working:app=codex\x07");
        draws(&mut replay, b"\x1b]7501;state=idle:app=codex\x07");
        draws(&mut replay, &shaded_codex(marker, ""));
        ticks_for(&mut replay, LONG);
        assert_waits(&replay, marker);
    }
}
