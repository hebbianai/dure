//! An approval names its dialog, over which surfaces offer its answers, only
//! while the Host would take an answer for it from outside the terminal
//! (#1664). Whenever it would not, the request is answered in the terminal.
use super::*;

const NAME: &str = "approve Bash: command 2";

/// The dialog the published approval names, if any.
fn named(replay: &TerminalReplay) -> Option<String> {
    replay
        .agent_runtime_state()?
        .approval_request
        .as_ref()?
        .dialog_name
        .clone()
}

fn still_asks(replay: &TerminalReplay) -> bool {
    replay
        .agent_runtime_state()
        .is_some_and(|state| state.attention == AgentRuntimeAttention::ApprovalRequired)
}

/// A turn in a terminal of `rows`, whose program asks for command 2.
fn asked_in(rows: u16) -> TerminalReplay {
    let (mut replay, _) = provider_ready(
        TerminalReplay::new(fence(), rows, 80, TerminalReplayLimits::default()).unwrap(),
    );
    replay
        .apply_agent_state_report(event(1, working()))
        .unwrap();
    replay.ingest_output(WORKING).unwrap();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    replay
}

/// The approval of command 2, its answers offered over its dialog.
fn offered() -> TerminalReplay {
    let replay = asked_in(24);
    assert_asks(&replay, 2);
    replay
}

#[test]
fn a_dialog_taller_than_the_pane_is_answered_in_the_terminal_until_drawn_whole() {
    let mut replay = asked_in(8);
    assert!(still_asks(&replay));
    assert_eq!(named(&replay), None);
    // The pane grows, and the program draws the whole dialog again.
    replay.resize(24, 80).unwrap();
    replay.ingest_output(&dialog_of(2)).unwrap();
    tick(&mut replay);
    assert_eq!(named(&replay).as_deref(), Some(NAME));
}

#[test]
fn a_key_that_reached_the_terminal_takes_the_answers_away() {
    let mut replay = offered();
    replay.record_controller_key_input();
    tick(&mut replay);
    assert!(still_asks(&replay));
    assert_eq!(named(&replay), None);
    // The same dialog drawn again does not bring them back: the key may have
    // moved its choice.
    replay.ingest_output(&dialog_of(2)).unwrap();
    tick(&mut replay);
    assert_eq!(named(&replay), None);
}

#[test]
fn a_cleared_status_takes_the_answers_away() {
    let mut replay = offered();
    replay.ingest_output(b"\x1b]7501;state=clear\x07").unwrap();
    tick(&mut replay);
    assert_eq!(named(&replay), None);
}

#[test]
fn a_turn_reported_complete_takes_the_answers_away_as_it_is_delivered() {
    let mut replay = offered();
    let mut ends = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    ends.turn_completion_id = Some("turn-1".into());
    replay
        .apply_agent_state_report_at(event(3, ends), Instant::now())
        .unwrap();
    assert_eq!(named(&replay), None);
}

/// The provider reports the request while its program still works; the
/// program reports its dialog open, and draws it in a later read.
#[test]
fn a_dialog_drawn_after_its_status_is_offered_as_it_is_drawn() {
    let mut replay = in_a_turn();
    ask(&mut replay, 2);
    replay.ingest_output(&dialog(NAME)).unwrap();
    assert!(still_asks(&replay));
    assert_eq!(named(&replay), None);
    replay.ingest_output(&drawing("command 2")).unwrap();
    assert_eq!(named(&replay).as_deref(), Some(NAME));
}

/// The dialog of command 2 as the program draws it when `waiting` requests
/// wait for a dialog.
pub(super) fn counted_dialog_of_2(waiting: usize) -> Vec<u8> {
    let drawn = String::from_utf8(drawing("command 2")).unwrap().replace(
        " Bash command",
        &format!(" Bash command                    1 of {waiting}"),
    );
    [drawn.into_bytes(), dialog(NAME)].concat()
}

#[test]
fn a_dialog_that_counts_more_requests_than_are_known_is_answered_in_the_terminal() {
    let mut replay = in_a_turn();
    replay.ingest_output(&counted_dialog_of_2(2)).unwrap();
    ask(&mut replay, 2);
    tick(&mut replay);
    assert!(still_asks(&replay));
    assert_eq!(named(&replay), None);
    // The other request is reported too.
    ask(&mut replay, 3);
    replay.ingest_output(&counted_dialog_of_2(2)).unwrap();
    tick(&mut replay);
    assert_eq!(named(&replay).as_deref(), Some(NAME));
}

/// A terminal model that applies each write of an update as it comes (the
/// Ghostty core) would show half a frame here; the default one holds the
/// update's writes until it ends.
#[test]
fn a_frame_in_the_middle_of_its_update_changes_nothing() {
    let mut replay = offered();
    replay.ingest_output(b"\x1b[?2026h\x1b[2J").unwrap();
    // What publishes now, such as another request the provider reports,
    // keeps the name.
    ask(&mut replay, 3);
    tick(&mut replay);
    assert_eq!(named(&replay).as_deref(), Some(NAME));
    // The frame ends without the dialog.
    replay.ingest_output(b"\x1b[?2026l").unwrap();
    tick(&mut replay);
    assert_eq!(named(&replay), None);
}

/// The person's answer of `key` to the approval that is raised.
fn answer_of(replay: &TerminalReplay, key: &str) -> AttentionResponse {
    AttentionResponse {
        expected_attention_id: replay
            .agent_runtime_state()
            .unwrap()
            .attention_id
            .clone()
            .unwrap(),
        key: Some(key.into()),
        arrived_at: Instant::now(),
    }
}

/// Claude Code drops a key typed into a dialog it drew moments before, so an
/// answer that comes then waits until the dialog has taken answers for
/// `APPROVAL_ANSWER_DELAY`.
#[test]
fn an_answer_waits_while_its_dialog_was_drawn_only_a_moment_ago() {
    let before = Instant::now();
    let replay = offered();
    let after = Instant::now();
    for key in ["1", "Escape"] {
        let answer = answer_of(&replay, key);
        let ready_at = replay.attention_response_ready_at(&answer).unwrap();
        assert!(before + APPROVAL_ANSWER_DELAY <= ready_at);
        assert!(ready_at <= after + APPROVAL_ANSWER_DELAY);
        assert!(replay.attention_response_waits(&answer, before));
        assert!(!replay.attention_response_waits(&answer, ready_at));
    }
    // An answer to another attention does not wait: it is refused.
    let stale = AttentionResponse {
        expected_attention_id: "attention-0".into(),
        ..answer_of(&replay, "1")
    };
    assert_eq!(replay.attention_response_ready_at(&stale), None);
}

/// The dialog drawn again, as the program does while it waits, keeps the time
/// it first took answers. A new approval's dialog has its own.
#[test]
fn an_answer_waits_from_when_its_dialog_first_took_answers() {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    let first_offered = Instant::now();
    std::thread::sleep(Duration::from_millis(5));
    replay.ingest_output(&dialog_of(2)).unwrap();
    tick(&mut replay);
    assert_asks(&replay, 2);
    let after = first_offered + APPROVAL_ANSWER_DELAY;
    assert!(!replay.attention_response_waits(&answer_of(&replay, "1"), after));

    replay.ingest_output(WORKING).unwrap();
    replay.ingest_output(&dialog_of(3)).unwrap();
    ask(&mut replay, 3);
    assert_asks(&replay, 3);
    assert!(replay.attention_response_waits(&answer_of(&replay, "1"), after));
}

/// Answers taken away and given back, as when the program cleared its status
/// and reports the dialog again, wait from when they came back.
#[test]
fn an_answer_waits_again_once_its_dialog_takes_answers_again() {
    let mut replay = offered();
    replay.ingest_output(b"\x1b]7501;state=clear\x07").unwrap();
    tick(&mut replay);
    assert_eq!(named(&replay), None);
    std::thread::sleep(Duration::from_millis(5));
    let back = Instant::now();
    replay.ingest_output(&dialog_of(2)).unwrap();
    tick(&mut replay);
    assert_eq!(named(&replay).as_deref(), Some(NAME));
    let ready_at = replay
        .attention_response_ready_at(&answer_of(&replay, "1"))
        .unwrap();
    assert!(back + APPROVAL_ANSWER_DELAY <= ready_at);
}

/// Command 2's dialog, reported, saying `why` under the request.
fn noting(why: &str) -> Vec<u8> {
    let (top, request) = ("─".repeat(80), "╌".repeat(80));
    let rows = [
        &*top,
        " Bash command",
        "",
        &*request,
        " command 2",
        &*request,
        &*format!(" {why}"),
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " esc to cancel",
    ];
    let drawn = format!("\x1b[2J\x1b[H{}\x1b[10;2H", rows.join("\r\n"));
    [drawn.into_bytes(), dialog(NAME)].concat()
}

/// Why the program asks, which only its dialog says, goes with the answers
/// offered over it, follows what the dialog says once a frame is drawn, and
/// goes with them (#2704).
#[test]
fn the_reason_a_dialog_gives_goes_with_its_answers() {
    let reason = |replay: &TerminalReplay| {
        replay
            .agent_runtime_state()?
            .approval_request
            .as_ref()?
            .reason
            .clone()
    };
    let mut replay = in_a_turn();
    replay.ingest_output(&noting("Rule says to ask.")).unwrap();
    ask(&mut replay, 2);
    assert_eq!(named(&replay).as_deref(), Some(NAME));
    assert_eq!(reason(&replay).as_deref(), Some("Rule says to ask."));

    replay
        .ingest_output(&noting("A variable can't be checked"))
        .unwrap();
    assert_eq!(named(&replay).as_deref(), Some(NAME));
    assert_eq!(
        reason(&replay).as_deref(),
        Some("A variable can't be checked")
    );
    replay.ingest_output(&dialog_of(2)).unwrap();
    tick(&mut replay);
    assert_eq!(named(&replay).as_deref(), Some(NAME));
    assert_eq!(reason(&replay), None, "it says none now");

    // In the middle of an update, it stays as it was published.
    replay.ingest_output(&noting("Rule says to ask.")).unwrap();
    replay.ingest_output(b"\x1b[?2026h\x1b[2J").unwrap();
    tick(&mut replay);
    assert_eq!(reason(&replay).as_deref(), Some("Rule says to ask."));
    let redrawn = [&noting("A variable can't be checked")[..], b"\x1b[?2026l"].concat();
    replay.ingest_output(&redrawn).unwrap();
    tick(&mut replay);
    assert_eq!(
        reason(&replay).as_deref(),
        Some("A variable can't be checked")
    );

    replay.ingest_output(&noting("Rule says to ask.")).unwrap();
    replay.record_controller_key_input();
    tick(&mut replay);
    assert!(still_asks(&replay));
    assert_eq!((named(&replay), reason(&replay)), (None, None));
}
