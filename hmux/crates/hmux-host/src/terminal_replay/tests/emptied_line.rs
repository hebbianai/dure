//! Unsent input ends once the program shows its line empty, however the
//! text left it: cleared with a key the Host cannot count, taken by a card
//! that is not the line, or moved by a resize (#1385). The screens are
//! Claude Code 2.1.337's in a real Hmux Host.
use super::super::line_reading::{COUNTED_TEXT_GONE, LINE_SETTLE};
use super::*;

const MESSAGE: &[u8] = b"Dure inbox message: 0123";

/// Claude's screen, `columns` wide and `rows` high: its input box holding
/// `lines` above the status row, with the cursor after the last of them.
pub(super) fn input_box(rows: usize, columns: usize, lines: &[&str]) -> Vec<u8> {
    let rule = "─".repeat(columns);
    let top = rows - 2 - lines.len();
    let mut screen = format!("\x1b[?1049h\x1b[H\x1b[2J\x1b[{top};1H{rule}");
    for (index, line) in lines.iter().enumerate() {
        let marker = if index == 0 { "❯\u{a0}" } else { "  " };
        screen.push_str(&format!("\r\n{marker}{line}"));
    }
    let cursor_row = rows - 2;
    let cursor_column = 3 + lines.last().map_or(0, |line| line.chars().count());
    screen.push_str(&format!(
        "\r\n{rule}\r\n  ? for shortcuts\x1b[{cursor_row};{cursor_column}H"
    ));
    screen.into_bytes()
}

/// Claude at rest at its empty prompt.
pub(super) fn at_prompt() -> TerminalReplay {
    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    let (mut replay, _) = provider_ready(replay);
    draws(&mut replay, &input_box(30, 100, &[""]));
    replay
}

/// Claude at rest after a turn the person's typed prompt started.
pub(super) fn after_a_turn() -> TerminalReplay {
    let mut replay = at_prompt();
    types(&mut replay, "Say hi.");
    draws(&mut replay, &input_box(30, 100, &["Say hi."]));
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    for observation in [
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    ] {
        replay.observe_agent_runtime_state(observation).unwrap();
    }
    draws(&mut replay, &input_box(30, 100, &[""]));
    replay
}

pub(super) fn draws(replay: &mut TerminalReplay, screen: &[u8]) {
    replay.ingest_output(screen).unwrap();
}

pub(super) fn types(replay: &mut TerminalReplay, text: &str) {
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted(text),
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
}

/// An arrow, Page Up or another key whose effect the Host cannot count.
fn presses_uncounted_key(replay: &mut TerminalReplay) {
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
}

fn holds_a_message(replay: &mut TerminalReplay) {
    replay
        .hold_agent_prompt(AgentPromptKey::of(MESSAGE), 1_000)
        .unwrap()
        .expect("the unsent input holds the message");
}

/// The Host's periodic ticks over the next `duration`; what the last one
/// that published says.
pub(super) fn ticks_for(
    replay: &mut TerminalReplay,
    duration: Duration,
) -> Option<AgentRuntimeStateProjection> {
    ticks_from(replay, Instant::now(), duration)
}

/// `ticks_for`, from `start`.
pub(super) fn ticks_from(
    replay: &mut TerminalReplay,
    start: Instant,
    duration: Duration,
) -> Option<AgentRuntimeStateProjection> {
    let interval = Duration::from_millis(750);
    let mut published = None;
    let mut elapsed = Duration::ZERO;
    while elapsed <= duration {
        let projection = replay.expire_agent_runtime_state(start + elapsed).unwrap();
        published = projection.or(published);
        elapsed += interval;
    }
    published
}

fn assert_released(replay: &TerminalReplay, published: Option<AgentRuntimeStateProjection>) {
    assert_eq!(
        published.expect("the release is published").held_prompts,
        None
    );
    assert!(!replay.has_unsubmitted_controller_draft());
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Eligible
    );
}

#[test]
fn typed_text_the_program_cleared_holds_nothing() {
    // Ctrl+C and a second Escape clear Claude's line. The Host counts
    // neither, so only the screen says the text is gone.
    for escape in [false, true] {
        let mut replay = at_prompt();
        types(&mut replay, "ship it");
        draws(&mut replay, &input_box(30, 100, &["ship it"]));
        holds_a_message(&mut replay);
        if escape {
            replay.record_controller_interrupt_request().unwrap();
            replay.record_controller_interrupt_request().unwrap();
        } else {
            replay.record_controller_non_inserting_key().unwrap();
        }
        draws(&mut replay, &input_box(30, 100, &[""]));
        assert!(replay.has_unsubmitted_controller_draft());
        let published = ticks_for(&mut replay, COUNTED_TEXT_GONE + LINE_SETTLE);
        assert_released(&replay, published);
    }
}

#[test]
fn a_typed_key_a_card_took_holds_nothing() {
    // `?` opens Claude's shortcuts and a digit answers its feedback card:
    // neither is put on the line.
    let mut replay = at_prompt();
    types(&mut replay, "0");
    holds_a_message(&mut replay);
    draws(&mut replay, &input_box(30, 100, &[""]));
    let published = ticks_for(&mut replay, COUNTED_TEXT_GONE + LINE_SETTLE);
    assert_released(&replay, published);
}

#[test]
fn typed_text_is_held_while_it_may_still_be_on_the_line() {
    let long = COUNTED_TEXT_GONE * 4;
    // It is shown there.
    let mut replay = at_prompt();
    types(&mut replay, "ship it");
    draws(&mut replay, &input_box(30, 100, &["ship it"]));
    ticks_for(&mut replay, long);
    assert!(replay.has_unsubmitted_controller_draft(), "shown");

    // The program drew nothing since the key: it may not have read it yet.
    let mut replay = at_prompt();
    types(&mut replay, "ship it");
    ticks_for(&mut replay, long);
    assert!(replay.has_unsubmitted_controller_draft(), "not drawn yet");

    // The line has not read empty for long enough.
    let mut replay = at_prompt();
    types(&mut replay, "ship it");
    draws(&mut replay, &input_box(30, 100, &[""]));
    ticks_for(&mut replay, COUNTED_TEXT_GONE / 2);
    assert!(replay.has_unsubmitted_controller_draft(), "a slow draw");
    draws(&mut replay, &input_box(30, 100, &["ship it"]));
    ticks_for(&mut replay, long);
    assert!(replay.has_unsubmitted_controller_draft(), "drawn late");
}

#[test]
fn a_stale_frame_after_a_stall_does_not_release_typed_text() {
    // Claude stalls while the person types, drawing nothing for longer than
    // the wait. Its first frame then still shows the line without their text.
    let stall = COUNTED_TEXT_GONE * 4;
    let mut replay = at_prompt();
    types(&mut replay, "ship it");
    holds_a_message(&mut replay);
    let typed_at = Instant::now();
    ticks_from(&mut replay, typed_at, stall);
    draws(&mut replay, &input_box(30, 100, &[""]));
    let drawn_at = typed_at + stall + Duration::from_secs(1);
    ticks_from(
        &mut replay,
        drawn_at,
        COUNTED_TEXT_GONE - Duration::from_millis(1),
    );
    assert!(
        replay.has_unsubmitted_controller_draft(),
        "the wait starts at the first look after the draw"
    );
    // The text was never on the line: it is gone once the wait is over.
    let published = ticks_from(
        &mut replay,
        drawn_at + COUNTED_TEXT_GONE,
        Duration::from_secs(1),
    );
    assert_released(&replay, published);
}

#[test]
fn typed_text_at_a_prompt_that_need_not_echo_it_is_held() {
    // No agent runs here: a password prompt shows nothing of what is typed.
    let mut replay =
        TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    draws(&mut replay, b"Password: ");
    types(&mut replay, "hunter2");
    // A clock elsewhere on the screen says nothing about the password.
    draws(&mut replay, b"\x1b7\x1b[30;90H12:00\x1b8");
    ticks_for(&mut replay, COUNTED_TEXT_GONE * 4);
    assert!(replay.has_unsubmitted_controller_draft());
}

#[test]
fn a_resize_after_a_key_that_put_nothing_there_holds_nothing() {
    let mut replay = after_a_turn();
    presses_uncounted_key(&mut replay);
    holds_a_message(&mut replay);
    replay.resize(24, 70).unwrap();
    draws(&mut replay, &input_box(24, 70, &[""]));
    let published = ticks_for(&mut replay, LINE_SETTLE * 2);
    assert_released(&replay, published);
}

#[test]
fn a_resized_line_is_still_the_draft_its_screen_shows() {
    let mut replay = after_a_turn();
    presses_uncounted_key(&mut replay);
    holds_a_message(&mut replay);
    replay.resize(24, 70).unwrap();
    draws(&mut replay, &input_box(24, 70, &["Say hi."]));
    let shown = ticks_for(&mut replay, LINE_SETTLE * 2).expect("the draft is offered");
    let draft = shown.held_prompts.unwrap().draft.unwrap();
    assert_eq!(draft.preview, "Say hi.");
    assert!(replay.draft_resolution_admitted(draft.revision));
}

#[test]
fn a_key_pressed_in_a_picker_the_program_closed_holds_nothing() {
    let picker = b"\x1b[H\x1b[2JSelect model\r\n\r\n  1. Default\r\n  2. Opus\r\n\x1b[?25l";
    let mut replay = after_a_turn();
    draws(&mut replay, picker);
    presses_uncounted_key(&mut replay);
    holds_a_message(&mut replay);
    ticks_for(&mut replay, LINE_SETTLE * 2);
    assert!(
        replay.has_unsubmitted_controller_draft(),
        "no prompt on screen"
    );
    replay.record_controller_interrupt_request().unwrap();
    draws(&mut replay, &input_box(30, 100, &[""]));
    let published = ticks_for(&mut replay, LINE_SETTLE * 2);
    assert_released(&replay, published);
}

#[test]
fn only_a_prompt_that_took_a_line_into_a_turn_is_known_on_another_row() {
    // An Enter that started no turn may have chosen in a menu, so nothing
    // says yet which row is Claude's prompt.
    let mut replay = at_prompt();
    types(&mut replay, "2");
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    presses_uncounted_key(&mut replay);
    replay.resize(24, 70).unwrap();
    draws(&mut replay, &input_box(24, 70, &[""]));
    ticks_for(&mut replay, LINE_SETTLE * 2);
    assert!(replay.has_unsubmitted_controller_draft());
}

#[test]
fn an_empty_first_line_above_another_is_not_an_empty_prompt() {
    let mut replay = after_a_turn();
    presses_uncounted_key(&mut replay);
    replay.resize(24, 70).unwrap();
    // The cursor went back up to the empty first line of two.
    let mut two_lines = input_box(24, 70, &["", "then tag v1"]);
    two_lines.extend_from_slice(b"\x1b[21;3H");
    draws(&mut replay, &two_lines);
    ticks_for(&mut replay, LINE_SETTLE * 2);
    assert!(replay.has_unsubmitted_controller_draft());
}

#[test]
fn a_prompt_sent_in_one_write_makes_the_prompt_known() {
    // An inbox wake or a composer send writes its text and Enter together.
    let mut replay = at_prompt();
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    for observation in [
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    ] {
        replay.observe_agent_runtime_state(observation).unwrap();
    }
    presses_uncounted_key(&mut replay);
    holds_a_message(&mut replay);
    replay.resize(24, 70).unwrap();
    draws(&mut replay, &input_box(24, 70, &[""]));
    let published = ticks_for(&mut replay, LINE_SETTLE * 2);
    assert_released(&replay, published);
}
