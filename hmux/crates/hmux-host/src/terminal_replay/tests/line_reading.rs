//! The Host reads the person's line from its own screen where it cannot
//! count the keys that put text there (#1200), from screens recorded with
//! Claude Code 2.1.332 in a real Hmux Host.
use super::*;
use crate::local_protocol::HeldDraftProjection;

/// The rows of Claude Code's input box as the Host repainted them, 100
/// columns wide: after a turn it drew the prompt suggestion "run the release
/// checks" faint after an empty line, with its own cursor over the first
/// character; Tab or Right accepted it; or the person typed "ship" over it.
const SUGGESTION_SHOWN_ROW: &[u8] =
    b"\xe2\x9d\xaf\xc2\xa0\x1b[0m\x1b[7mr\x1b[0m\x1b[2mun the release checks\x1b[0m";
const SUGGESTION_SHOWN_STATUS: &[u8] =
    b"  \x1b[0m\x1b[38;2;102;102;102m\xe2\x8f\xb8 manual mode on \
    \xc2\xb7 ? for shortcuts\x1b[0m\x1b[0m\x1b[=5;1u\x1b[28;3H\x1b[>4;2m";
const SUGGESTION_ACCEPTED_ROW: &[u8] =
    b"\xe2\x9d\xaf\xc2\xa0run the release checks\x1b[0m\x1b[7m \x1b[0m";
const SUGGESTION_ACCEPTED_STATUS: &[u8] =
    b"  \x1b[0m\x1b[38;2;102;102;102m\xe2\x8f\xb8 manual mode on\
    \x1b[0m\x1b[0m\x1b[=5;1u\x1b[28;25H\x1b[>4;2m";
const TYPED_ROW: &[u8] = b"\xe2\x9d\xaf\xc2\xa0ship\x1b[0m\x1b[7m \x1b[0m";
const TYPED_STATUS: &[u8] = b"  \x1b[0m\x1b[38;2;102;102;102m\xe2\x8f\xb8 manual mode on\x1b[0m\
    \x1b[0m\x1b[=5;1u\x1b[28;7H\x1b[>4;2m";
/// At startup Claude draws a placeholder exactly like a suggestion, which no
/// key accepts.
const PLACEHOLDER_ROW: &[u8] =
    b"\xe2\x9d\xaf\xc2\xa0\x1b[0m\x1b[7mT\x1b[0m\x1b[2mry \"fix lint errors\"\x1b[0m";
/// Tab accepted the suggestion, Shift+Enter began a second line and the
/// person typed "then tag v1": the box grew upward, so the second line took
/// the first line's row behind an indent.
const TWO_LINES_FIRST_ROW: &[u8] = b"\xe2\x9d\xaf\xc2\xa0run the release checks";
const TWO_LINES_SECOND_ROW: &[u8] = b"  then tag v1\x1b[0m\x1b[7m \x1b[0m";
const TWO_LINES_STATUS: &[u8] =
    b"  \x1b[0m\x1b[38;2;102;102;102m\xe2\x8f\xb8 manual mode on\x1b[0m\
    \x1b[0m\x1b[=5;1u\x1b[28;14H\x1b[>4;2m";
const SUGGESTION: &str = "run the release checks";
const MESSAGE: &[u8] = b"Dure inbox message: 0123";
const DIALOG_OPEN: &[u8] = b"\x1b]7501;state=blocked:app=claude-code\x07";
const DIALOG_CLOSED: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";

/// Claude redraws its whole screen with the input box at the bottom of 30
/// rows: the rule above the input, its rows, the rule below and the status
/// row, which ends by placing the cursor.
fn input_box(input_rows: &[&[u8]], status_row: &[u8]) -> Vec<u8> {
    let rule = format!("\x1b[0m\x1b[38;2;138;138;138m{}\x1b[0m", "─".repeat(100));
    let top = 28 - input_rows.len();
    let mut screen = format!("\x1b[?1049h\x1b[H\x1b[2J\x1b[{top};1H{rule}").into_bytes();
    for row in input_rows {
        screen.extend_from_slice(b"\r\n");
        screen.extend_from_slice(row);
    }
    screen.extend_from_slice(format!("\r\n{rule}\r\n").as_bytes());
    screen.extend_from_slice(status_row);
    screen
}

fn suggestion_shown() -> Vec<u8> {
    input_box(&[SUGGESTION_SHOWN_ROW], SUGGESTION_SHOWN_STATUS)
}

fn suggestion_accepted() -> Vec<u8> {
    input_box(&[SUGGESTION_ACCEPTED_ROW], SUGGESTION_ACCEPTED_STATUS)
}

fn typed() -> Vec<u8> {
    input_box(&[TYPED_ROW], TYPED_STATUS)
}

fn placeholder_shown() -> Vec<u8> {
    input_box(&[PLACEHOLDER_ROW], SUGGESTION_SHOWN_STATUS)
}

fn two_lines() -> Vec<u8> {
    input_box(
        &[TWO_LINES_FIRST_ROW, TWO_LINES_SECOND_ROW],
        TWO_LINES_STATUS,
    )
}

/// A provider at rest at its prompt, as wide as the recording, showing
/// `screen`.
fn provider_showing(screen: &[u8]) -> TerminalReplay {
    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    let (mut replay, _) = provider_ready(replay);
    replay.ingest_output(screen).unwrap();
    replay
}

/// Claude draws `screen`, and the Host's periodic tick comes once Claude
/// had time to draw the last key; what that publishes, if anything.
fn draws(replay: &mut TerminalReplay, screen: &[u8]) -> Option<AgentRuntimeStateProjection> {
    let drawn = replay.ingest_output(screen).unwrap().agent_runtime_state;
    let settled = replay.expire_agent_runtime_state(settled_tick()).unwrap();
    settled.or(drawn)
}

/// The Host's periodic tick once a program had time to draw the last key.
fn settled_tick() -> Instant {
    Instant::now() + super::super::line_reading::LINE_SETTLE
}

fn hold_message(replay: &mut TerminalReplay) -> Option<AgentRuntimeStateProjection> {
    replay
        .hold_agent_prompt(AgentPromptKey::of(MESSAGE), 1_000)
        .unwrap()
}

fn draft_of(projection: &AgentRuntimeStateProjection) -> Option<&HeldDraftProjection> {
    projection.held_prompts.as_ref()?.draft.as_ref()
}

fn press_tab(replay: &mut TerminalReplay) {
    // The scanner folds a typed Tab as text the Host cannot count.
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
}

fn press_right(replay: &mut TerminalReplay) {
    replay
        .record_controller_suggestion_key(ProgramStatusRead::Unsettled)
        .unwrap();
}

#[test]
fn a_suggestion_shown_with_no_key_pressed_holds_nothing() {
    let mut replay = provider_showing(&suggestion_shown());
    assert!(replay.cursor_row().unwrap().suggestion_follows_cursor());
    assert!(!replay.has_unsubmitted_controller_draft());
    assert!(!replay.input_reserved_for_person());
    assert_eq!(hold_message(&mut replay), None);
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Eligible
    );
}

#[test]
fn a_suggestion_accepted_with_tab_or_right_is_the_draft_its_screen_shows() {
    for key in ["tab", "right"] {
        let mut replay = provider_showing(&suggestion_shown());
        match key {
            "tab" => press_tab(&mut replay),
            _ => press_right(&mut replay),
        }
        assert!(replay.has_unsubmitted_controller_draft(), "{key}");
        let held = hold_message(&mut replay).expect("the draft holds the message");
        assert_eq!(
            draft_of(&held),
            None,
            "{key}: nothing to offer before Claude draws the key"
        );
        // A frame right after the key may predate it: not read yet.
        let early = replay.ingest_output(&suggestion_accepted()).unwrap();
        assert_eq!(early.agent_runtime_state, None, "{key}");

        let drawn = draws(&mut replay, &suggestion_accepted()).expect("the draft is offered");
        let draft = draft_of(&drawn).expect("the accepted suggestion is offered");
        assert_eq!(draft.preview, SUGGESTION, "{key}");
        assert!(replay.draft_resolution_admitted(draft.revision), "{key}");
        // Claude drawing the same line again changes nothing.
        assert_eq!(draws(&mut replay, &suggestion_accepted()), None, "{key}");
    }
}

#[test]
fn a_key_over_a_placeholder_holds_nothing_once_claude_drew_it() {
    for key in ["tab", "right"] {
        let mut replay = provider_showing(&placeholder_shown());
        match key {
            "tab" => press_tab(&mut replay),
            _ => press_right(&mut replay),
        }
        // While Claude may still draw an accepted suggestion, a message
        // waits rather than landing on it.
        assert!(replay.has_unsubmitted_controller_draft(), "{key}");
        assert!(hold_message(&mut replay).is_some(), "{key}");
        // Claude drew nothing new: the line still reads empty, so the key
        // put nothing there and what it held is released.
        let settled = replay
            .expire_agent_runtime_state(settled_tick())
            .unwrap()
            .expect("the release is published");
        assert_eq!(settled.held_prompts, None, "{key}");
        assert!(!replay.has_unsubmitted_controller_draft(), "{key}");
        assert!(!replay.input_reserved_for_person(), "{key}");
    }
}

#[test]
fn a_draft_of_two_lines_offers_only_open() {
    let mut replay = provider_showing(&suggestion_shown());
    press_tab(&mut replay);
    // Shift+Enter begins a second line, a key the Host cannot count.
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("then tag v1"),
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
    hold_message(&mut replay).unwrap();
    // Only the second line stands on the row where the draft started:
    // sending or clearing it would leave the first.
    assert_eq!(draws(&mut replay, &two_lines()), None);
    assert!(replay.has_unsubmitted_controller_draft());
    assert!(!replay.draft_resolution_admitted(replay.draft_revision));
    let held = replay
        .hold_agent_prompt(AgentPromptKey::of(b"Dure inbox message: 0124"), 2_000)
        .unwrap()
        .expect("a second message is published");
    assert_eq!(held.held_prompts.as_ref().map(|held| held.count), Some(2));
    assert_eq!(draft_of(&held), None);
}

#[test]
fn clearing_an_accepted_suggestion_erases_what_the_screen_showed_and_releases_what_it_held() {
    let mut replay = provider_showing(&suggestion_shown());
    press_tab(&mut replay);
    hold_message(&mut replay).unwrap();
    let drawn = draws(&mut replay, &suggestion_accepted()).unwrap();
    let revision = draft_of(&drawn).unwrap().revision;
    assert!(!replay.admit_draft_resolution(revision + 1));
    assert!(replay.admit_draft_resolution(revision));
    // The keys a Clear writes: one Backspace per character it showed.
    let cleared = replay
        .record_controller_draft_edit(
            ControllerDraftEdit::Erased(SUGGESTION.chars().count()),
            ProgramStatusRead::Settled,
        )
        .unwrap()
        .expect("the release is published");
    assert_eq!(cleared.held_prompts, None);
    assert!(!replay.has_unsubmitted_controller_draft());

    let mut replay = provider_showing(&suggestion_shown());
    press_right(&mut replay);
    hold_message(&mut replay).unwrap();
    let drawn = draws(&mut replay, &suggestion_accepted()).unwrap();
    assert!(replay.admit_draft_resolution(draft_of(&drawn).unwrap().revision));
    let sent = replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap()
        .expect("the release is published");
    assert_eq!(sent.held_prompts, None);
}

#[test]
fn typed_text_reads_from_the_screen_as_the_host_counted_it() {
    let mut replay = provider_showing(&suggestion_shown());
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("ship"),
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
    assert_eq!(draws(&mut replay, &typed()), None, "nothing held yet");
    let held = hold_message(&mut replay).unwrap();
    assert_eq!(draft_of(&held).unwrap().preview, "ship");
    let anchor = replay
        .line_view
        .anchor()
        .expect("the line started at the prompt");
    assert_eq!(
        replay
            .cursor_row()
            .unwrap()
            .line_from(anchor)
            .map(|text| text.preview()),
        Some("ship".into())
    );

    // Right with nothing to accept inserts nothing.
    press_right(&mut replay);
    assert!(replay.unsubmitted_controller_draft.counted().is_some());
    // Tab with nothing to complete: the Host reads the line once drawn.
    press_tab(&mut replay);
    assert!(replay.unsubmitted_controller_draft.counted().is_none());
    let drawn = draws(&mut replay, &typed()).expect("offered again");
    assert_eq!(draft_of(&drawn).unwrap().preview, "ship");
}

#[test]
fn a_key_retires_what_the_screen_showed_until_claude_draws_a_line_it_can_read() {
    let mut replay = provider_showing(&suggestion_shown());
    press_tab(&mut replay);
    hold_message(&mut replay).unwrap();
    let shown = draft_of(&draws(&mut replay, &suggestion_accepted()).unwrap())
        .unwrap()
        .revision;

    // Left moves the cursor into the text: what follows it is the line's.
    let moved = replay
        .record_controller_draft_edit(
            ControllerDraftEdit::EditedUncounted,
            ProgramStatusRead::Unsettled,
        )
        .unwrap()
        .expect("the preview leaving is published");
    assert_eq!(draft_of(&moved), None);
    assert!(!replay.draft_resolution_admitted(shown));
    let cursor_in_text = [suggestion_accepted(), b"\x1b[28;10H".to_vec()].concat();
    assert_eq!(draws(&mut replay, &cursor_in_text), None);
    assert!(!replay.draft_resolution_admitted(replay.draft_revision));

    let back = draws(&mut replay, &suggestion_accepted()).expect("offered again");
    let again = draft_of(&back).unwrap();
    assert_eq!(again.preview, SUGGESTION);
    assert_ne!(again.revision, shown);
}

#[test]
fn a_line_begun_behind_a_dialog_is_never_read() {
    let mut replay = provider_showing(&suggestion_shown());
    replay.ingest_output(DIALOG_OPEN).unwrap();
    // Right answers the dialog; a suggestion drawn behind it is not taken.
    press_right(&mut replay);
    assert!(!replay.has_unsubmitted_controller_draft());
    press_tab(&mut replay);
    assert!(replay.has_unsubmitted_controller_draft());
    assert_eq!(replay.line_view.anchor(), None);
    replay.ingest_output(DIALOG_CLOSED).unwrap();
    replay.ingest_output(&suggestion_accepted()).unwrap();
    assert!(!replay.draft_resolution_admitted(replay.draft_revision));
}

#[test]
fn a_line_below_scrolled_history_reads_the_same() {
    // A shell on the main screen, its prompt on the last row after history
    // scrolled away, with an autosuggestion drawn faint after the cursor.
    let history: String = (0..50).map(|line| format!("line {line}\r\n")).collect();
    let prompt = format!("{history}$ \x1b[2m{SUGGESTION}\x1b[0m\r\x1b[2C");
    let mut replay = provider_showing(prompt.as_bytes());
    press_right(&mut replay);
    hold_message(&mut replay).unwrap();
    let drawn = draws(&mut replay, format!("\r$ {SUGGESTION}\x1b[K").as_bytes())
        .expect("the accepted line is offered");
    assert_eq!(draft_of(&drawn).unwrap().preview, SUGGESTION);
}
