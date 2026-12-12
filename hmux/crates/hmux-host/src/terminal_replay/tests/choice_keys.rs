//! A key typed into an empty prompt that a card above it offers as a
//! choice answers the card. It holds nothing once the program shows the
//! line empty, and a prompt suggestion drawn faint on that line is no text
//! (#1438). The screens are Claude Code 2.1.337's in a real Hmux Host: its
//! "Heads up" note above the input box, the suggestion it draws after a
//! turn with its own cursor over the first character, and its shortcuts
//! panel, which pushes the input box up.
use super::super::line_reading::{COUNTED_TEXT_GONE, LINE_SETTLE, TURNLESS_SUBMIT_SETTLE};
use super::line_steps::{assert_released, draws, holds_a_message, ticks_for, ticks_from, types};
use super::*;
use crate::local_protocol::HeldDraftProjection;

const DIALOG_OPEN: &[u8] = b"\x1b]7501;state=blocked:app=claude-code\x07";
const DONE: &[u8] = b"\x1b]7501;state=done:app=claude-code\x07";
/// The note, its choice keys drawn in Claude's suggestion color.
const NOTE: &[&str] = &[
    "  Heads up \u{b7} The release checks skip the Windows build, so a break there goes unseen.",
    "  \x1b[38;2;87;105;247m1\x1b[0m: Learn more   \x1b[38;2;87;105;247m2\x1b[0m: Knew this \
     already   \x1b[38;2;87;105;247m0\x1b[0m: Dismiss",
];
const SUGGESTION: &str = "\x1b[0m\x1b[7mr\x1b[0m\x1b[2mun the release checks\x1b[0m";
const STATUS: &[&str] =
    &["  \x1b[38;2;102;102;102m\u{23f8} manual mode on \u{b7} ? for shortcuts\x1b[0m"];
/// What `?` opens below the input box.
const SHORTCUTS: &[&str] = &[
    "  ! for shell mode        esc esc to clear input             ctrl+shift+_ to undo",
    "  / for commands          shift+tab to cycle modes           ctrl+z to suspend",
    "  @ for file paths        ctrl+o to see full transcript      ctrl+v to paste images",
    "  /btw for side question  ctrl+t to toggle tasks             opt+p to switch model",
    "                          backslash (\\) then enter for       ctrl+s to stash prompt",
    "                          newline                            ctrl+g to edit in $EDITOR",
    "                                                             /keybindings to customize",
];

/// Claude's screen, 100 columns by 30 rows: `above` right above its input
/// box, `below` under it to the last row. The line holds `typed`, with
/// Claude's cursor after it, or shows the suggestion when nothing is typed.
fn screen(above: &[&str], typed: &str, below: &[&str]) -> Vec<u8> {
    let rule = "\u{2500}".repeat(100);
    let line_row = 30 - below.len() - 1;
    let first_above = line_row - 1 - above.len();
    let mut drawn = String::from("\x1b[?1049h\x1b[H\x1b[2J");
    for (offset, row) in above.iter().enumerate() {
        drawn.push_str(&format!("\x1b[{};1H{row}", first_above + offset));
    }
    let line = if typed.is_empty() {
        SUGGESTION.to_owned()
    } else {
        format!("{typed}\x1b[7m \x1b[0m")
    };
    drawn.push_str(&format!(
        "\x1b[{};1H{rule}\r\n\u{276f}\u{a0}{line}\r\n{rule}",
        line_row - 1
    ));
    for row in below {
        drawn.push_str(&format!("\r\n{row}"));
    }
    let cursor_column = 3 + typed.chars().count();
    drawn.push_str(&format!("\x1b[{line_row};{cursor_column}H"));
    drawn.into_bytes()
}

/// Claude at rest after a turn the person's typed prompt started, showing
/// `above` over the input box and its suggestion.
fn at_rest(above: &[&str]) -> TerminalReplay {
    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    let (mut replay, _) = provider_ready(replay);
    draws(&mut replay, &screen(&[], "", STATUS));
    types(&mut replay, "Say hi.");
    draws(&mut replay, &screen(&[], "Say hi.", STATUS));
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    for observation in [
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    ] {
        replay.observe_agent_runtime_state(observation).unwrap();
    }
    draws(&mut replay, &screen(above, "", STATUS));
    replay
}

fn draft_of(projection: &AgentRuntimeStateProjection) -> Option<&HeldDraftProjection> {
    projection.held_prompts.as_ref()?.draft.as_ref()
}

#[test]
fn a_key_that_answers_a_card_holds_nothing_once_the_card_shows_it() {
    for after in [&[][..], &["  Dismissed."][..]] {
        let mut replay = at_rest(NOTE);
        types(&mut replay, "2");
        let held = holds_a_message(&mut replay);
        assert_eq!(draft_of(&held), None, "the key is never shown as text");
        // Until Claude draws, the key may still be on its way to the line.
        ticks_for(&mut replay, LINE_SETTLE * 2);
        assert!(replay.has_unsubmitted_controller_draft(), "not drawn yet");
        // A stalled Claude may first draw a frame from before the key: the
        // note as it was, above the empty line.
        draws(&mut replay, &screen(NOTE, "", STATUS));
        ticks_for(&mut replay, LINE_SETTLE * 2);
        assert!(replay.has_unsubmitted_controller_draft(), "a stale frame");
        // The note closed, or showed what it does next, and the line still
        // shows only the suggestion.
        draws(&mut replay, &screen(after, "", STATUS));
        let published = ticks_for(&mut replay, LINE_SETTLE * 2);
        assert_released(&replay, published);
    }
}

#[test]
fn a_key_that_answers_a_card_leaves_an_earlier_enter_to_its_own_wait() {
    // The Enter on the empty prompt started no turn (`turnless_submit`).
    // The key ends only what it typed; the Enter's wait ends once the prompt
    // has shown empty long enough after the card took the key.
    let mut replay = at_rest(NOTE);
    draws(&mut replay, DONE);
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    types(&mut replay, "2");
    draws(&mut replay, &screen(&[], "", STATUS));
    let start = Instant::now();
    ticks_from(&mut replay, start, LINE_SETTLE * 2);
    assert!(!replay.has_unsubmitted_controller_draft());
    assert!(replay.has_pending_controller_input(), "the Enter waits on");
    ticks_from(&mut replay, start + LINE_SETTLE * 2, TURNLESS_SUBMIT_SETTLE);
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Eligible
    );
}

#[test]
fn a_key_a_card_offers_is_the_draft_once_the_line_shows_it() {
    let mut replay = at_rest(NOTE);
    types(&mut replay, "2");
    holds_a_message(&mut replay);
    draws(&mut replay, &screen(NOTE, "2", STATUS));
    let published = ticks_for(&mut replay, LINE_SETTLE * 2).expect("the draft is offered");
    let draft = draft_of(&published).expect("the key on the line is the draft");
    assert_eq!(draft.preview, "2");
    assert!(replay.draft_resolution_admitted(draft.revision));
    // It stays: the line shows it.
    ticks_for(&mut replay, COUNTED_TEXT_GONE * 2);
    assert!(replay.has_unsubmitted_controller_draft());
}

#[test]
fn a_key_a_card_never_answered_ends_as_typed_text_does() {
    // Claude drew since the key, but the note stands as it was above an
    // empty line: the key went nowhere, and the wait for typed text ends it.
    let mut replay = at_rest(NOTE);
    types(&mut replay, "2");
    holds_a_message(&mut replay);
    draws(
        &mut replay,
        &screen(NOTE, "", &["  \u{23f8} manual mode on"]),
    );
    let start = Instant::now();
    ticks_from(&mut replay, start, COUNTED_TEXT_GONE);
    assert!(replay.has_unsubmitted_controller_draft());
    let published = ticks_from(&mut replay, start + COUNTED_TEXT_GONE, LINE_SETTLE * 2);
    assert_released(&replay, published);
}

#[test]
fn a_key_no_card_offers_is_counted_as_typed() {
    // No card; a key the card does not offer; a key after typed text; and
    // a paste that starts with an offered key.
    for (above, keys, typed) in [
        (&[][..], &["2"][..], "2"),
        (NOTE, &["5"][..], "5"),
        (NOTE, &["x", "2"][..], "x2"),
        (NOTE, &["2 apples"][..], "2 apples"),
    ] {
        let mut replay = at_rest(above);
        for key in keys {
            types(&mut replay, key);
        }
        let held = holds_a_message(&mut replay);
        assert_eq!(
            draft_of(&held).map(|draft| draft.preview.as_str()),
            Some(typed),
            "{keys:?}"
        );
    }
}

#[test]
fn a_key_typed_while_a_dialog_holds_the_keys_is_the_dialogs() {
    // Text typed in a dialog the program reports open stays counted, card
    // or not, so its Enter waits for the turn it may start.
    for above in [&[][..], NOTE] {
        let mut replay = at_rest(above);
        draws(&mut replay, DIALOG_OPEN);
        types(&mut replay, "2");
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        draws(&mut replay, DONE);
        assert_eq!(
            replay.agent_prompt_admission(&existing_conversation_prompt_target()),
            AgentPromptAdmission::Refused,
            "{above:?}"
        );
    }
}

#[test]
fn a_suggestion_alone_reads_as_an_empty_line_where_the_line_moved() {
    // `?` opens the shortcuts below the input box, which pushes the line up
    // six rows: only the prompt a turn came from finds it there. It still
    // shows only the suggestion, so the `?` the Host counted is gone.
    let mut replay = at_rest(&[]);
    types(&mut replay, "?");
    holds_a_message(&mut replay);
    draws(&mut replay, &screen(&[], "", SHORTCUTS));
    let published = ticks_for(&mut replay, COUNTED_TEXT_GONE + LINE_SETTLE);
    assert_released(&replay, published);
}
