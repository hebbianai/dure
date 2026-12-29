//! Gemini CLI 0.74.1, npm, Linux PTY, COLORTERM=truecolor, 100x40.
//! Recorded row bytes, including the reverse-video blank and cursor moves.
//! Repeat runs of identical cells and omit the two footer labels and paths.
use super::line_steps::draws;
use super::*;

const ONE: &str = "Send one message";
const MULTI: &str = "First line\nSecond line\nThird line";
const WRAPPED: &str = "Wrap this message. Wrap this message. Wrap this message. Wrap this message. Wrap this message. Wrap this message. end";
const HINT: &str =
    "\x1b[7m\x1b[39m \x1b[27m\x1b[38;2;175;175;175m Type your message or @path/to/file\x1b[39m";
const CURSOR: &str = "\x1b[7m \x1b[27m";
const QUEUED: &str =
    "  \x1b[2mQueued (press ↑ to edit):\x1b[22m\r\n    \x1b[2mSend one message\x1b[22m\r\n\r\n";
const WORKING: &str = " \x1b[38;2;175;175;175m(esc to cancel, 1s)\x1b[39m\r\n";
const QUESTIONS: [&str; 3] = [
    "\x1b[38;2;215;255;215m│\x1b[39m   \x1b[38;2;215;255;215m\x1b[48;2;0;95;0m●\x1b[39m \x1b[38;2;215;255;215m1.\x1b[39m \x1b[38;2;215;255;215mSign in with Google\x1b[39m\x1b[49m                                                                       \x1b[38;2;215;255;215m│\x1b[39m",
    " \x1b[38;2;255;255;175m│\x1b[39m \x1b[1m\x1b[38;2;255;255;255mDo you trust the files in this folder?\x1b[22m\x1b[39m                                                         \x1b[38;2;255;255;175m│\x1b[39m",
    "\x1b[38;2;135;135;135m│\x1b[39m \x1b[38;2;255;255;255mApply this change?\x1b[39m                                                                               \x1b[38;2;135;135;135m│\x1b[39m",
];

fn redraw() -> String {
    format!(
        "\x1b[?25l\x1b[?2026h\x1b[4B{}\x1b[2K\x1b[G\r\n\r\n",
        "\x1b[2K\x1b[1A".repeat(15)
    )
}

fn editor(status: &str, lines: &[(&str, usize)], column: u16) -> Vec<u8> {
    let mut frame = format!(
        "{}{}\x1b[2m\x1b[38;2;135;135;135m{}\x1b[39m\x1b[22m\r\n \
        \x1b[38;2;175;175;175mShift+Tab to accept edits\x1b[39m\r\n\x1b[38;2;95;95;95m{}\x1b[39m\r\n",
        redraw(),
        status,
        "─".repeat(100),
        "▄".repeat(100)
    );
    for (i, &(text, padding)) in lines.iter().enumerate() {
        let prefix = if i == 0 {
            " \x1b[38;2;215;175;255m> "
        } else {
            "   "
        };
        frame.push_str(&format!(
            "\x1b[48;2;95;95;95m{prefix}{text}{}\x1b[49m\r\n",
            " ".repeat(padding)
        ));
    }
    format!(
        "{frame}\x1b[38;2;95;95;95m{}\x1b[39m\r\n\r\n\r\n\x1b[4A\x1b[{column}G\x1b[?2026l",
        "▀".repeat(100)
    )
    .into_bytes()
}

fn single_row() -> Vec<u8> {
    editor(
        "",
        &[(
            "\x1b[38;2;255;255;255mSingle row\x1b[7m\x1b[39m \x1b[27m",
            86,
        )],
        14,
    )
}

fn empty() -> Vec<u8> {
    editor("", &[(HINT, 61)], 4)
}

// The Enter in the same write often adds one empty row.
fn left(status: &str) -> Vec<u8> {
    editor(
        status,
        &[
            ("\x1b[38;2;255;255;255mSend one message\x1b[39m", 81),
            (CURSOR, 96),
        ],
        4,
    )
}

fn ready(provider: &str) -> TerminalReplay {
    ready_at_width(provider, 100)
}

fn ready_at_width(provider: &str, width: u16) -> TerminalReplay {
    ready_in_pane(provider, width, 40)
}

fn ready_in_pane(provider: &str, width: u16, height: u16) -> TerminalReplay {
    let mut replay =
        TerminalReplay::new(fence(), height, width, TerminalReplayLimits::default()).unwrap();
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            provider,
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    replay
}

fn submit(replay: &mut TerminalReplay, write: SubmitWrite, text: &str) {
    replay.record_controller_key_input();
    replay
        .record_written_submit(write, ProgramStatusRead::Settled, None, Some(text))
        .unwrap();
}

fn sent(text: &str) -> TerminalReplay {
    let mut replay = ready("gemini");
    replay
        .ingest_output_at(&empty(), Instant::now() - Duration::from_secs(2))
        .unwrap();
    assert!(!replay.input_reserved_for_person());
    submit(&mut replay, SubmitWrite::Admitted, text);
    assert!(replay.sent_message_untaken(Instant::now()));
    replay
}

const LATER: Duration = Duration::from_secs(20);

#[test]
fn only_the_complete_message_gets_one_early_enter() {
    for (text, screen) in [
        (ONE, left("")),
        (
            ONE,
            editor(
                "",
                &[(
                    "\x1b[38;2;255;255;255mSend one message\x1b[7m\x1b[39m \x1b[27m",
                    80,
                )],
                20,
            ),
        ),
        (
            MULTI,
            editor(
                "",
                &[
                    ("\x1b[38;2;255;255;255mFirst line\x1b[39m", 87),
                    ("\x1b[38;2;255;255;255mSecond line\x1b[39m", 86),
                    ("\x1b[38;2;255;255;255mThird line\x1b[39m", 87),
                    (CURSOR, 96),
                ],
                4,
            ),
        ),
        (
            WRAPPED,
            editor(
                "",
                &[
                    (
                        "\x1b[38;2;255;255;255mWrap this message. Wrap this message. Wrap this message. Wrap this message. Wrap this\x1b[39m",
                        12,
                    ),
                    (
                        "\x1b[38;2;255;255;255mmessage. Wrap this message. end\x1b[39m",
                        66,
                    ),
                    (CURSOR, 96),
                ],
                4,
            ),
        ),
    ] {
        let mut replay = sent(text);
        let start = Instant::now();
        replay.ingest_output_at(&screen, start).unwrap();
        assert!(!replay.claim_resubmit(start + Duration::from_millis(399)));
        let due = start + Duration::from_millis(400);
        assert!(replay.claim_resubmit(due), "{text}");
        assert!(!replay.claim_resubmit(due));
        assert!(replay.resubmit_admitted());
        submit(&mut replay, SubmitWrite::Resubmit, "");
        assert!(!replay.resubmit_admitted());
        draws(&mut replay, &screen);
        assert!(replay.sent_message_untaken(due));
        assert!(replay.sent_message_untaken(due + LATER));
        assert!(!replay.claim_resubmit(due + LATER));
        draws(&mut replay, &empty());
        assert!(!replay.sent_message_untaken(due + LATER));
    }
}

#[test]
fn a_busy_turn_takes_only_one_message_into_its_queue() {
    let mut replay = ready("gemini");
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    let busy = editor(WORKING, &[(HINT, 61)], 4);
    draws(&mut replay, &busy);
    submit(&mut replay, SubmitWrite::Admitted, ONE);
    draws(&mut replay, &left(WORKING));
    let later = Instant::now() + Duration::from_millis(750);
    assert!(replay.claim_resubmit(later));
    submit(&mut replay, SubmitWrite::Resubmit, "");
    draws(
        &mut replay,
        &editor(&format!("{QUEUED}{WORKING}"), &[(HINT, 61)], 4),
    );
    assert!(!replay.claim_resubmit(later + LATER));
    assert!(replay.sent_message_untaken(later + LATER));
    assert!(replay.input_reserved_for_person());
    draws(&mut replay, &busy);
    assert!(!replay.sent_message_untaken(later + LATER));
}

#[test]
fn a_different_message_or_paste_label_stays_held() {
    for (text, screen) in [
        ("Send two message", left("")),
        ("Send one  message", left("")),
        ("Send one message more", left("")),
        (
            "One\nTwo\nThree\nFour\nFive\nSix\nSeven",
            editor(
                "",
                &[("[Pasted Text: 6 lines]\x1b[39m", 75), (CURSOR, 96)],
                4,
            ),
        ),
        (
            "/model",
            editor("", &[("/model\x1b[7m\x1b[39m \x1b[27m", 90)], 10),
        ),
    ] {
        let mut replay = sent(text);
        draws(&mut replay, &screen);
        let later = Instant::now() + LATER;
        assert!(!replay.claim_resubmit(later));
        assert!(replay.sent_message_untaken(later));
    }
}

#[test]
fn a_persons_text_or_key_never_gets_the_hosts_enter() {
    for write in [SubmitWrite::OrdinaryText, SubmitWrite::AdmittedEnter] {
        let mut replay = ready("gemini");
        draws(&mut replay, &empty());
        submit(&mut replay, write, ONE);
        draws(&mut replay, &left(""));
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
    }
    let mut replay = sent(ONE);
    draws(&mut replay, &left(""));
    assert!(replay.claim_resubmit(Instant::now() + LATER));
    replay.record_controller_key_input();
    assert!(!replay.resubmit_admitted());
    assert!(!replay.claim_resubmit(Instant::now() + LATER * 2));
}

#[test]
fn an_incomplete_redraw_or_a_changed_line_revokes_the_claim() {
    let mut replay = sent(ONE);
    let frame = left("");
    let (partial, end) = frame.split_at(frame.len() - b"\x1b[?2026l".len());
    draws(&mut replay, partial);
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
    draws(&mut replay, end);
    assert!(replay.claim_resubmit(Instant::now() + LATER));
    draws(&mut replay, partial);
    assert!(!replay.resubmit_admitted());
    draws(&mut replay, end);
    draws(&mut replay, &single_row());
    assert!(!replay.resubmit_admitted());
    draws(&mut replay, &left(""));
    assert!(!replay.resubmit_admitted());
}

// Gemini CLI 0.74.1 at 40x15. The prompt stays beside the first
// visible row when the editor scrolls. Its tenth row can be just the
// cursor on a newline inserted by the Enter that came with the paste.
fn narrow_editor(rows: &[&str], column: usize, away: bool) -> Vec<u8> {
    let top = 11 - rows.len();
    let cursor = if away {
        "\x1b[15;1H".to_owned()
    } else {
        format!("\x1b[11;{}H", column + 4)
    };
    format!(
        "\x1b[?25l\x1b[?2026h\x1b[H\x1b[2J\x1b[{top};1H{}\r\n > {}\r\n{}\r\n workspace               sandbox\r\n ~/room                  no sandbox   …{cursor}\x1b[?2026l",
        "▄".repeat(40),
        rows.join("\r\n   "),
        "▀".repeat(40),
    )
    .into_bytes()
}

fn narrow_paste(text: &str) -> TerminalReplay {
    let mut replay = ready_in_pane("gemini", 40, 15);
    replay
        .ingest_output_at(&narrow_editor(&[HINT], 0, false), Instant::now() - LATER)
        .unwrap();
    assert!(!replay.input_reserved_for_person());
    submit(&mut replay, SubmitWrite::Admitted, text);
    replay
}

#[test]
fn a_full_gemini_editor_can_show_only_the_end_of_the_owned_paste() {
    let text = "0123456789abcdefghij".repeat(25);
    let rows: Vec<_> = text
        .as_bytes()
        .chunks(34)
        .map(|r| std::str::from_utf8(r).unwrap())
        .collect();
    for (newline, away) in [(true, false), (true, true), (false, false)] {
        let mut visible = rows[rows.len() - 10 + usize::from(newline)..].to_vec();
        let column = if newline {
            visible.push(CURSOR);
            0
        } else {
            visible.last().unwrap().len()
        };
        let frame = narrow_editor(&visible, column, away);
        let mut replay = narrow_paste(&text);
        let now = Instant::now();
        replay.ingest_output_at(&frame, now).unwrap();
        assert!(replay.editor_holds_input());
        assert!(!replay.claim_resubmit(now + Duration::from_millis(399)));
        assert!(replay.claim_resubmit(now + Duration::from_millis(400)));
        assert!(replay.resubmit_admitted());
        replay
            .record_controller_submit(SubmitWrite::Resubmit, ProgramStatusRead::Settled)
            .unwrap();
        assert!(!replay.claim_resubmit(now + LATER));

        let mut replay = narrow_paste(&text);
        draws(&mut replay, &frame);
        replay.record_controller_key_input();
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
    }
}

fn claim_next_tall_paste(replay: &mut TerminalReplay) -> bool {
    let text = "x".repeat(500);
    let mut rows = vec![&text[..34]; 8];
    rows.extend([&text[..24], CURSOR]);
    submit(replay, SubmitWrite::Admitted, &text);
    draws(replay, &narrow_editor(&rows, 0, false));
    replay.claim_resubmit(Instant::now() + LATER)
}

#[test]
fn a_queued_prompt_does_not_block_the_next_scrolled_gemini_paste() {
    let mut replay = ready_in_pane("gemini", 40, 15);
    let source = AgentRuntimeStateSource::ProviderEvent;
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(source))
        .unwrap();
    draws(&mut replay, b"\x1b]7501;state=working\x07");
    draws(&mut replay, &narrow_editor(&[HINT], 0, false));
    submit(&mut replay, SubmitWrite::Queueable, ONE);
    assert_eq!(
        replay.pending_controller_input.unacknowledged_submit(),
        Some(SubmittedInput::QueuedPrompt)
    );
    draws(&mut replay, b"\x1b]7501;state=idle\x07");
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(source))
        .unwrap();
    assert!(
        replay
            .pending_controller_input
            .unacknowledged_submit()
            .is_none()
    );
    assert!(claim_next_tall_paste(&mut replay));
}

#[test]
fn only_an_acknowledged_submit_accounts_for_a_gemini_paste_that_never_drew() {
    for late in [false, true] {
        for acknowledged in [false, true] {
            let mut replay = ready_in_pane("gemini", 40, 15);
            let empty = narrow_editor(&[HINT], 0, false);
            replay
                .ingest_output_at(&empty, Instant::now() - LATER)
                .unwrap();
            replay.follow_startup_editor(Instant::now());
            submit(&mut replay, SubmitWrite::Admitted, ONE);
            if late {
                replay.settle_sent_message(Instant::now() + LATER);
            }
            if acknowledged {
                replay
                    .observe_agent_runtime_state(AgentRuntimeObservation::working(
                        AgentRuntimeStateSource::ProviderEvent,
                    ))
                    .unwrap();
            } else {
                // Even a busy report followed by the same empty editor
                // does not acknowledge this particular submit.
                draws(&mut replay, b"\x1b]7501;state=working\x07");
                draws(&mut replay, &empty);
            }
            assert_eq!(
                replay
                    .pending_controller_input
                    .unacknowledged_submit()
                    .is_none(),
                acknowledged
            );
            assert_eq!(claim_next_tall_paste(&mut replay), acknowledged);
        }
    }
}

#[test]
fn a_scrolled_gemini_paste_cannot_hide_two_keys_typed_during_a_gap() {
    let text = "x".repeat(500);
    let mut rows = vec![&text[..34]; 8];
    rows.extend([&text[..24], CURSOR]);
    let frame = narrow_editor(&rows, 0, true);
    let mut replay = narrow_paste(&text);
    draws(&mut replay, &frame);
    draws(&mut replay, b"\x1b[H\x1b[2J");
    for key in ["a", "b"] {
        replay.record_controller_key_input();
        super::line_steps::types(&mut replay, key);
    }
    draws(&mut replay, &frame);
    assert!(replay.has_unsubmitted_controller_draft());
    assert!(!replay.claim_resubmit(Instant::now() + LATER));

    // The writer also checks the live draft after a successful claim.
    let mut replay = narrow_paste(&text);
    draws(&mut replay, &frame);
    assert!(replay.claim_resubmit(Instant::now() + LATER));
    super::line_steps::types(&mut replay, "ab");
    assert!(!replay.resubmit_admitted());
}

#[test]
fn a_gemini_suffix_requires_the_full_viewport_both_rules_and_the_end_cursor() {
    let text = "x".repeat(500);
    let mut rows = vec![&text[..34]; 8];
    rows.extend([&text[..24], CURSOR]);
    let full = narrow_editor(&rows, 0, false);
    let mut truncated = rows.clone();
    truncated[8] = &text[..23];
    let away = String::from_utf8(narrow_editor(&rows, 0, true)).unwrap();
    let change = |from: &str, to: &str| {
        String::from_utf8_lossy(&full)
            .replacen(from, to, 1)
            .into_bytes()
    };
    for wrong in [
        narrow_editor(&rows[1..], 0, false),
        narrow_editor(&rows[..9], 24, false),
        narrow_editor(&rows, 1, false),
        narrow_editor(&truncated, 0, false),
        away.replace("workspace", "something").into_bytes(),
        change(" > x", " > y"),
        change("▄▄", "  "),
        change("▀▀", "  "),
        change(" > ", "   "),
    ] {
        let mut replay = narrow_paste(&text);
        draws(&mut replay, &wrong);
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
    }
    let mut replay = narrow_paste(&text);
    draws(&mut replay, &full);
    assert!(replay.claim_resubmit(Instant::now() + LATER));
    draws(&mut replay, &narrow_editor(&rows[1..], 0, false));
    assert!(!replay.resubmit_admitted());
}

#[test]
fn a_wide_word_wraps_after_47_characters_in_94_columns() {
    let first = "\x1b[38;2;255;255;255m한\x1b[39m";
    let second = "\x1b[38;2;255;255;255m글\x1b[39m";
    let pair = format!("{first}{second}");
    let upper = format!("{}{first}", pair.repeat(23));
    let lower = format!("{second}{}", pair.repeat(6));
    let frame = editor("", &[(&upper, 3), (&lower, 71), (CURSOR, 96)], 4);
    let mut replay = sent(&"한글".repeat(30));
    draws(&mut replay, &frame);
    assert!(replay.claim_resubmit(Instant::now() + Duration::from_secs(1)));
}

fn sent_box() -> String {
    // The completed transcript frame ends below the lower rule. The
    // following redraw restores the cursor inside a separate, empty box.
    format!(
        "\x1b[?2026h\x1b[38;2;95;95;95m{}\x1b[39m\r\n\x1b[48;2;95;95;95m \
         \x1b[38;2;215;175;255m> \x1b[38;2;255;255;255mSend one message\x1b[39m{}\x1b[49m\r\n\
         \x1b[38;2;95;95;95m{}\x1b[39m\r\n\x1b[?2026l\x1b[?25l",
        "▄".repeat(100),
        " ".repeat(81),
        "▀".repeat(100)
    )
}

#[test]
fn a_sent_box_or_a_visible_cursor_is_not_the_editor() {
    let history = sent_box();
    let mut replay = sent(ONE);
    draws(&mut replay, &left(""));
    draws(&mut replay, history.as_bytes());
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
    draws(&mut replay, &empty());
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
    draws(&mut replay, &left(""));
    assert!(!replay.claim_resubmit(Instant::now() + LATER));

    let mut replay = sent(ONE);
    draws(&mut replay, &left(""));
    draws(&mut replay, b"\x1b[?25h");
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
}

#[test]
fn a_different_draft_permanently_spends_the_enter() {
    let mut replay = sent(ONE);
    let start = Instant::now();
    replay.ingest_output_at(&left(""), start).unwrap();
    let later = start + LATER;
    replay.ingest_output_at(&single_row(), later).unwrap();
    replay.ingest_output_at(&left(""), later).unwrap();
    assert!(!replay.claim_resubmit(later + Duration::from_millis(399)));
    assert!(!replay.claim_resubmit(later + Duration::from_millis(400)));
}

const SIX: &str = "One\nTwo\nThree\nFour\nFive\nSix";
const SIX_LABEL: &str = "[Pasted Text: 6 lines]\x1b[39m";
const CHARS_LABEL: &str = "[Pasted Text: 501 chars]\x1b[39m";
const AWAY_HINT: &str = "\x1b[38;2;175;175;175m  Type your message or @path/to/file\x1b[39m";

// After CSI O, Ink no longer moves the cursor up four rows from the
// footer. Omit the variable working directory from its second row.
fn away(lines: &[(&str, usize)]) -> Vec<u8> {
    let mut bytes = editor("", lines, 4);
    bytes.truncate(bytes.len() - b"\r\n\r\n\x1b[4A\x1b[4G\x1b[?2026l".len());
    bytes.extend_from_slice(format!(
        " \x1b[38;2;175;175;175mworkspace (/directory)\x1b[39m{}\x1b[38;2;175;175;175msandbox\x1b[39m{}\x1b[38;2;175;175;175m/model\x1b[39m\r\n\
        {}\x1b[38;2;255;135;175mno sandbox\x1b[39m{}\x1b[38;2;255;255;255mgemini-3.8-flash\x1b[39m\r\n\x1b[?2026l",
        " ".repeat(31), " ".repeat(32), " ".repeat(54), " ".repeat(19),
    ).as_bytes());
    bytes
}

#[test]
fn a_focus_report_leaves_the_editor_above_the_footer() {
    for (text, row, padding) in [
        (ONE, "\x1b[38;2;255;255;255mSend one message\x1b[39m", 81),
        (SIX, SIX_LABEL, 75),
        (&"q".repeat(501), CHARS_LABEL, 73),
    ] {
        let mut replay = ready("gemini");
        let hint = away(&[(AWAY_HINT, 61)]);
        replay
            .ingest_output_at(&hint, Instant::now() - LATER)
            .unwrap();
        assert!(!replay.input_reserved_for_person());
        submit(&mut replay, SubmitWrite::Admitted, text);
        draws(&mut replay, &away(&[(row, padding), ("", 97)]));
        assert!(
            replay.claim_resubmit(Instant::now() + Duration::from_millis(400)),
            "{text}"
        );
        assert!(replay.resubmit_admitted());
        draws(&mut replay, &hint);
        assert!(!replay.resubmit_admitted());
        assert!(!replay.sent_message_untaken(Instant::now()));
    }
}

#[test]
fn only_the_label_for_a_single_paste_into_an_empty_editor_can_submit() {
    let six = editor("", &[(SIX_LABEL, 75), (CURSOR, 96)], 4);
    let chars = editor("", &[(CHARS_LABEL, 73), (CURSOR, 96)], 4);
    for (text, frame) in [
        (SIX.to_owned(), &six),
        (SIX.replace('\n', "\r\n"), &six),
        (format!("{}{}", "q".repeat(5_000), SIX), &six),
        ("q".repeat(501), &chars),
        (format!("{}😀", "q".repeat(499)), &chars),
    ] {
        let mut replay = sent(&text);
        draws(&mut replay, frame);
        assert!(replay.claim_resubmit(Instant::now() + LATER));
        replay.record_controller_key_input();
        assert!(!replay.resubmit_admitted());
    }
    let twice = editor(
        "",
        &[(
            "[Pasted Text: 6 lines][Pasted Text: 6 lines #2]\x1b[7m\x1b[39m \x1b[27m",
            49,
        )],
        51,
    );
    for (text, frame) in [
        (SIX.to_owned(), &twice),
        (SIX.to_owned(), &chars),
        ("q".repeat(500), &chars),
        ("q".repeat(502), &chars),
        (format!("/{SIX}"), &six),
        (format!("/{}", "q".repeat(500)), &chars),
    ] {
        let mut replay = sent(&text);
        draws(&mut replay, frame);
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
        assert!(replay.input_reserved_for_person());
    }
    let mut replay = ready("gemini");
    draws(&mut replay, &six);
    submit(&mut replay, SubmitWrite::Admitted, SIX);
    draws(&mut replay, &six);
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
}

#[test]
fn a_taken_or_abandoned_paste_cannot_submit_a_later_identical_label() {
    let label = editor("", &[(SIX_LABEL, 75), (CURSOR, 96)], 4);
    for taken in [true, false] {
        let mut replay = sent(SIX);
        if taken {
            draws(&mut replay, &label);
            draws(&mut replay, &empty());
        } else {
            replay.settle_sent_message(Instant::now() + LATER);
        }
        draws(&mut replay, &label);
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
        assert!(replay.input_reserved_for_person());
    }
}

fn alternate_prompts() -> [(&'static str, Vec<u8>); 4] {
    let vim = editor(
        "",
        &[(
            "\x1b[7m\x1b[39m \x1b[27m\x1b[38;2;175;175;175m Press 'Esc' for NORMAL mode.\x1b[39m",
            67,
        )],
        4,
    );
    let plain = format!(
        "{}{}\r\n > \x1b[7m \x1b[27m Type your message or @path/to/file\r\n{}\r\n\r\n\r\n\x1b[4A\x1b[4G\x1b[?2026l",
        redraw(),
        "─".repeat(100),
        "─".repeat(100)
    );
    let no_background = format!(
        "{}\x1b[38;2;215;255;215m{}\x1b[39m\r\n \x1b[38;2;215;175;255m> {HINT}\r\n\x1b[38;2;215;255;215m{}\x1b[39m\r\n\r\n\r\n\x1b[4A\x1b[4G\x1b[?2026l",
        redraw(),
        "─".repeat(100),
        "─".repeat(100)
    );
    let reader = format!(
        "{}Shift+Tab to accept edits\x1b[39m\r\n>  \x1b[7m \x1b[27m\x1b[38;2;175;175;175m Type your message or @path/to/file\x1b[39m\x1b[?2026l",
        redraw()
    );
    [
        ("vim", vim),
        ("plain", plain.into_bytes()),
        ("no background", no_background.into_bytes()),
        ("screen reader", reader.into_bytes()),
    ]
}

#[test]
fn an_unknown_editor_holds_nobody_and_needs_an_exact_redraw_to_earn_enter() {
    let voice = format!(
        "{}\x1b[38;2;95;95;95m{}\x1b[39m\r\n\
        \x1b[48;2;95;95;95m \x1b[38;2;215;175;255m🎤\x1b[39m\x1b[38;2;215;175;255m > \
        \x1b[7m\x1b[39m \x1b[27m\x1b[38;2;175;175;175m Type your message or hold space to talk (Esc to exit)\x1b[39m{}\x1b[49m\r\n\
        \x1b[38;2;95;95;95m{}\x1b[39m\r\n\r\n\r\n\x1b[4A\x1b[7G\x1b[?2026l",
        redraw(),
        "▄".repeat(100),
        " ".repeat(39),
        "▀".repeat(100)
    );
    for (name, frame) in alternate_prompts().into_iter().chain([
        ("voice", voice.into_bytes()),
        ("blank", format!("{}\x1b[?2026l", redraw()).into_bytes()),
    ]) {
        let mut replay = ready("gemini");
        draws(&mut replay, &frame);
        assert!(!replay.input_reserved_for_person(), "{name}");
        assert_eq!(
            replay.agent_prompt_admission(&AgentPromptTarget::ExistingConversation {
                expected_provider_id: "gemini".into(),
                expected_conversation_id: "conversation-1".into(),
                accepts_input_while_working: false,
                limit_hold_until_unix_ms: None,
            }),
            AgentPromptAdmission::Eligible,
            "{name}"
        );
        replay.follow_startup_editor(Instant::now() + LATER);
        assert_eq!(
            replay.agent_prompt_admission(&fresh_agent_prompt_target()),
            if name == "blank" {
                AgentPromptAdmission::Pending
            } else {
                AgentPromptAdmission::Eligible
            },
            "{name}"
        );
        submit(&mut replay, SubmitWrite::Admitted, ONE);
        assert!(!replay.sent_message_untaken(Instant::now()), "{name}");
        assert!(!replay.claim_resubmit(Instant::now()), "{name}");
        draws(&mut replay, &left(""));
        assert!(replay.claim_resubmit(Instant::now() + LATER), "{name}");
    }
}

#[test]
fn a_write_between_the_transcript_and_editor_follows_the_single_paste_label() {
    let label = editor("", &[(SIX_LABEL, 75), (CURSOR, 96)], 4);
    for write in [SubmitWrite::Admitted, SubmitWrite::Brief] {
        let mut replay = ready("gemini");
        draws(&mut replay, sent_box().as_bytes());
        submit(&mut replay, write, SIX);
        let now = Instant::now();
        replay.settle_sent_message(now);
        draws(&mut replay, &empty());
        let (partial, end) = label.split_at(label.len() - b"\x1b[?2026l".len());
        replay.ingest_output_at(partial, now).unwrap();
        let shown = now + Duration::from_secs(1);
        assert!(!replay.claim_resubmit(shown));
        replay.ingest_output_at(end, shown).unwrap();
        assert!(replay.sent_message_untaken(shown));
        assert!(!replay.claim_resubmit(shown + Duration::from_millis(399)));
        assert!(replay.claim_resubmit(shown + Duration::from_millis(400)));
        assert!(replay.resubmit_admitted());
        submit(&mut replay, SubmitWrite::Resubmit, "");
        draws(&mut replay, &label);
        assert!(!replay.claim_resubmit(shown + LATER));
    }
}

#[test]
fn a_brief_waits_for_the_poll_that_finishes_startup() {
    let mut replay = silent_launch();
    report_resume(&mut replay);
    // The writer's clock has crossed the settle boundary since the last
    // poll. Finishing startup would acknowledge input written in this gap.
    let start = Instant::now() - Duration::from_secs(2);
    replay.ingest_output_at(&empty(), start).unwrap();
    let target = fresh_agent_prompt_target();
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay.expire_agent_runtime_state(Instant::now()).unwrap();
    assert!(replay.prepare_agent_prompt(&target).is_some());
    submit(&mut replay, SubmitWrite::Brief, SIX);
    replay.expire_agent_runtime_state(Instant::now()).unwrap();
    draws(
        &mut replay,
        &editor("", &[(SIX_LABEL, 75), (CURSOR, 96)], 4),
    );
    assert!(replay.claim_resubmit(Instant::now() + LATER));
}

#[test]
fn a_completed_frame_without_the_editor_pauses_the_messages_hold() {
    let label = editor("", &[(SIX_LABEL, 75), (CURSOR, 96)], 4);
    for gap in [sent_box(), dialog(QUESTIONS[2])] {
        let mut replay = sent(SIX);
        draws(&mut replay, &label);
        assert!(replay.claim_resubmit(Instant::now() + LATER));
        draws(&mut replay, redraw().as_bytes());
        assert!(!replay.resubmit_admitted());
        draws(&mut replay, b"\x1b[?2026l");
        assert!(replay.input_reserved_for_person());
        draws(&mut replay, gap.as_bytes());
        let later = Instant::now() + LATER;
        replay.settle_sent_message(later);
        assert!(!replay.claim_resubmit(later));
        replay.ingest_output_at(&label, later).unwrap();
        assert!(!replay.resubmit_admitted());
        assert!(!replay.claim_resubmit(later + Duration::from_millis(399)));
        assert!(replay.claim_resubmit(later + Duration::from_millis(400)));
        submit(&mut replay, SubmitWrite::Resubmit, "");
        draws(&mut replay, &label);
        assert!(!replay.claim_resubmit(later + LATER));
    }
}

#[test]
fn an_approval_can_hide_the_first_draw_too() {
    let mut replay = sent(ONE);
    draws(&mut replay, dialog(QUESTIONS[2]).as_bytes());
    let later = Instant::now() + LATER;
    replay.settle_sent_message(later);
    assert!(!replay.claim_resubmit(later));
    replay.ingest_output_at(&left(WORKING), later).unwrap();
    assert!(replay.claim_resubmit(later + Duration::from_millis(400)));
}

#[test]
fn a_key_during_a_gap_does_not_edit_the_hidden_message() {
    for gap in [sent_box(), dialog(QUESTIONS[2])] {
        let mut replay = sent(ONE);
        draws(&mut replay, &left(WORKING));
        draws(&mut replay, gap.as_bytes());
        replay.record_controller_key_input();
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
        let back = Instant::now();
        replay.ingest_output_at(&left(WORKING), back).unwrap();
        assert!(!replay.claim_resubmit(back + Duration::from_millis(399)));
        assert!(replay.claim_resubmit(back + Duration::from_millis(400)));
    }
}

#[test]
fn answering_an_approval_with_enter_does_not_spend_the_messages_enter() {
    for shown in [false, true] {
        let mut replay = sent(ONE);
        if shown {
            draws(&mut replay, &left(WORKING));
        }
        draws(&mut replay, dialog(QUESTIONS[2]).as_bytes());
        submit(&mut replay, SubmitWrite::OrdinaryEnter, "");
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        let back = Instant::now();
        replay.ingest_output_at(&left(WORKING), back).unwrap();
        assert!(!replay.claim_resubmit(back + Duration::from_millis(399)));
        assert!(replay.claim_resubmit(back + Duration::from_millis(400)));
        submit(&mut replay, SubmitWrite::Resubmit, "");
        assert!(!replay.claim_resubmit(back + LATER));
    }
}

#[test]
fn a_spent_enter_cannot_let_the_next_message_join_an_unsent_one() {
    for resubmit in [false, true] {
        let mut replay = sent(ONE);
        draws(&mut replay, &left(""));
        if resubmit {
            assert!(replay.claim_resubmit(Instant::now() + Duration::from_millis(400)));
            submit(&mut replay, SubmitWrite::Resubmit, "");
        } else {
            replay.record_controller_key_input();
        }
        let later = Instant::now() + LATER;
        assert!(replay.sent_message_untaken(later));
        draws(&mut replay, &left(WORKING));
        replay.settle_sent_message(later);
        assert!(replay.sent_message_untaken(later));
        assert!(replay.input_reserved_for_person_at(later));
        assert!(!replay.claim_resubmit(later));
        assert_eq!(
            replay.agent_prompt_admission(&AgentPromptTarget::ExistingConversation {
                expected_provider_id: "gemini".into(),
                expected_conversation_id: "conversation-1".into(),
                accepts_input_while_working: false,
                limit_hold_until_unix_ms: None,
            }),
            AgentPromptAdmission::Refused
        );
        draws(&mut replay, &empty());
        assert!(!replay.sent_message_untaken(later));
    }
}

fn dialog(row: &str) -> String {
    let (indent, color, width) = if row == QUESTIONS[1] {
        (" ", "255;255;175", 96)
    } else if row == QUESTIONS[0] {
        ("", "215;255;215", 98)
    } else {
        ("", "135;135;135", 98)
    };
    let rule = "─".repeat(width);
    format!(
        "{}{indent}\x1b[38;2;{color}m╭{rule}╮\x1b[39m\r\n{row}\r\n{indent}\x1b[38;2;{color}m╰{rule}╯\x1b[39m\r\n\x1b[?2026l",
        redraw()
    )
}

#[test]
fn a_single_bordered_tool_output_row_is_not_a_dialog() {
    let mut replay = ready("gemini");
    draws(
        &mut replay,
        format!("{}{}\r\n\x1b[?2026l", redraw(), QUESTIONS[2]).as_bytes(),
    );
    assert!(!replay.input_reserved_for_person());
}

#[test]
fn a_question_quoted_outside_a_dialog_is_no_hold() {
    let mut replay = ready("gemini");
    let quoted = QUESTIONS[2].split('│').nth(1).unwrap();
    draws(
        &mut replay,
        format!("{}{quoted}\r\n\x1b[?2026l", redraw()).as_bytes(),
    );
    assert!(!replay.input_reserved_for_person());
}

#[test]
fn a_screen_reader_queue_still_holds_the_next_sender() {
    // Screen reader mode drops the queue's indentation and dim styling.
    let mut replay = ready("gemini");
    let queue = format!(
        "{}gemini-3.8-flash\r\nQueued (press ↑ to edit):\r\nSend one message\r\n\
        responding Executing Hook: fixture-observer (esc to cancel, 1s) ? for shortcuts\r\n\
        \x1b[38;2;175;175;175mShift+Tab to accept edits\x1b[39m\r\n\
        >    Type your message or @path/to/file\x1b[?2026l",
        redraw()
    );
    draws(&mut replay, queue.as_bytes());
    assert!(replay.input_reserved_for_person());
    assert!(!replay.at_available_gemini_editor());
}

#[test]
fn a_known_draft_holds_even_without_an_outstanding_send() {
    let mut replay = ready("gemini");
    draws(&mut replay, &single_row());
    assert!(replay.input_reserved_for_person());
    draws(&mut replay, &empty());
    replay.follow_startup_editor(Instant::now() + LATER);
    assert!(!replay.input_reserved_for_person());
}

#[test]
fn a_wrapped_hint_in_a_narrow_terminal_holds_nobody() {
    let mut replay = TerminalReplay::new(fence(), 40, 32, TerminalReplayLimits::default()).unwrap();
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Gemini,
        )))
        .unwrap();
    let narrow = format!(
        "{}\x1b[38;2;95;95;95m{}\x1b[39m\r\n\
        \x1b[48;2;95;95;95m \x1b[38;2;215;175;255m> \x1b[7m\x1b[39m \x1b[27m\x1b[38;2;175;175;175m Type your message or\x1b[39m       \x1b[49m\r\n\
        \x1b[48;2;95;95;95m   \x1b[38;2;175;175;175m@path/to/file\x1b[39m                \x1b[49m\r\n\
        \x1b[38;2;95;95;95m{}\x1b[39m\r\n\r\n\r\n\x1b[5A\x1b[4G\x1b[?2026l",
        redraw(),
        "▄".repeat(32),
        "▀".repeat(32)
    );
    draws(&mut replay, narrow.as_bytes());
    assert!(!replay.input_reserved_for_person());
    assert!(!replay.at_available_gemini_editor());
}

#[test]
fn session_start_bounds_the_wait_from_the_first_finished_nonblank_screen() {
    let mut replay = ready("gemini");
    let target = fresh_agent_prompt_target();
    let start = Instant::now();
    replay.follow_startup_editor(start + LATER);
    assert!(replay.startup_editor_pending());
    replay
        .ingest_output_at(b"\x1b[?2026h", start + LATER)
        .unwrap();
    replay
        .ingest_output_at(NOTICE.as_bytes(), start + LATER)
        .unwrap();
    let first = start + LATER * 2;
    replay.follow_startup_editor(first);
    assert!(replay.startup_editor_pending());
    replay.ingest_output_at(b"\x1b[?2026l", first).unwrap();
    replay.follow_startup_editor(first + Duration::from_millis(1999));
    assert!(replay.startup_editor_pending());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Pending
    );
    replay.follow_startup_editor(first + Duration::from_secs(2));
    assert!(!replay.startup_editor_pending());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
}

#[test]
fn session_start_waits_for_the_question_to_leave_and_the_next_screen_to_appear() {
    let target = fresh_agent_prompt_target();
    let start = Instant::now();
    for question in QUESTIONS {
        let mut replay = ready("gemini");
        draws(&mut replay, dialog(question).as_bytes());
        replay.follow_startup_editor(start + LATER);
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending
        );
        assert!(replay.input_reserved_for_person());
        draws(&mut replay, redraw().as_bytes());
        draws(&mut replay, b"\x1b[?2026l");
        replay.follow_startup_editor(start + LATER);
        assert!(replay.startup_editor_pending());
        draws(&mut replay, NOTICE.as_bytes());
        replay.follow_startup_editor(start + LATER);
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible
        );
    }
}

#[test]
fn a_turn_report_before_the_first_draw_spends_the_paste() {
    let mut replay = sent(SIX);
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(!replay.sent_message_untaken(Instant::now()));
    draws(
        &mut replay,
        &editor("", &[(SIX_LABEL, 75), (CURSOR, 96)], 4),
    );
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
}

#[test]
fn the_queue_heading_alone_holds_no_message() {
    let mut replay = ready("gemini");
    let (heading, _) = QUEUED.split_once("\r\n").unwrap();
    draws(
        &mut replay,
        &editor(&format!("{heading}\r\n\r\n{WORKING}"), &[(HINT, 61)], 4),
    );
    assert!(!replay.input_reserved_for_person());
}

#[test]
fn a_queue_drawn_before_the_sender_arrived_also_holds_the_sender() {
    let mut replay = ready("gemini");
    let queue = editor(&format!("{QUEUED}{WORKING}"), &[(HINT, 61)], 4);
    replay
        .ingest_output_at(&queue, Instant::now() - LATER)
        .unwrap();
    assert!(replay.input_reserved_for_person());
    assert_eq!(
        replay.agent_prompt_admission(&fresh_agent_prompt_target()),
        AgentPromptAdmission::Pending
    );
}

#[test]
fn a_question_replaces_the_editor_at_launch_or_before_the_write() {
    for question in QUESTIONS {
        let dialog = dialog(question);
        let mut replay = ready("gemini");
        draws(&mut replay, dialog.as_bytes());
        let target = fresh_agent_prompt_target();
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending
        );
        assert!(replay.input_reserved_for_person());
        let start = Instant::now();
        replay.ingest_output_at(&empty(), start).unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending
        );
        replay.follow_startup_editor(start + Duration::from_secs(1));
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible
        );
        submit(&mut replay, SubmitWrite::Brief, ONE);
        draws(&mut replay, &left(""));
        assert!(replay.claim_resubmit(Instant::now() + Duration::from_secs(1)));
        draws(&mut replay, dialog.as_bytes());
        assert!(!replay.resubmit_admitted());
        assert!(replay.input_reserved_for_person());
    }
}

#[test]
fn a_permission_hook_wins_before_the_dialog_is_drawn() {
    let mut replay = sent(ONE);
    draws(&mut replay, &left(""));
    assert!(replay.claim_resubmit(Instant::now() + LATER));
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::ApprovalRequired,
                false,
            ),
            Instant::now(),
        )
        .unwrap();
    assert!(!replay.resubmit_admitted());
}

#[test]
fn the_picture_alone_never_authorizes_an_enter() {
    let mut replay = ready("codex");
    draws(&mut replay, &empty());
    submit(&mut replay, SubmitWrite::Admitted, ONE);
    draws(&mut replay, &left(""));
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
}

fn expected_launch() -> TerminalReplay {
    let mut replay =
        TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap();
    let expected = super::start_hold::start_behind(
        super::super::start_hold::StartObstacle::Unnamed,
        super::super::start_hold::StartEnd::ProgramStatusOrReport,
    );
    replay.observe_provider_start(Some(AgentProvider::Gemini), Some(expected));
    replay
}

#[test]
fn a_silent_launch_needs_a_drawing_even_before_process_inspection() {
    let mut replay = expected_launch();
    assert!(replay.start_held());
    replay
        .expire_agent_runtime_state(Instant::now() + LATER)
        .unwrap();
    assert!(replay.start_held());
    assert!(replay.input_reserved_for_person());
    draws(&mut replay, NOTICE.as_bytes());
    replay.follow_startup_editor(Instant::now() + LATER);
    assert!(!replay.start_held());
    assert!(!replay.input_reserved_for_person());
    assert_eq!(
        replay.agent_prompt_admission(&fresh_agent_prompt_target()),
        AgentPromptAdmission::Pending
    );
}

fn silent_launch() -> TerminalReplay {
    with_gemini_process(expected_launch())
}

fn with_gemini_process(mut replay: TerminalReplay) -> TerminalReplay {
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Gemini,
        )))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay
}

fn seed_resume(replay: &mut TerminalReplay) {
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            "gemini",
            "original",
            ProviderConversationIdentitySource::LaunchRequest,
        ))
        .unwrap();
}

// Loaded --resume, 100x40. Ink draws an active editor, replaces it
// with the spinner, then commits history before remounting InputPrompt.
// Keep the spinner, hook status and final answer rows from these frames.
const RESUMING: &str =
    "\x1b[38;2;215;175;255m⠋\x1b[39m \x1b[38;2;255;255;255mResuming session...\x1b[39m\r\n";
const HOOKS: &str = "  \x1b[3m\x1b[38;2;255;255;255mExecuting Hooks: fixture-observer (1/2), dure-gemini-lifecycle (2/2)\x1b[23m\x1b[39m              \x1b[38;2;175;175;175m? for shortcuts\x1b[39m\r\n";
const CLEAR_HISTORY: &str = "\x1b[?2026h\x1b[1;1H\x1b[J\x1b[?2026l";
const RESTORED: &str =
    "\x1b[38;2;215;175;255m✦ \x1b[38;2;255;255;255mDURE_GEMINI_OK_initial\x1b[39m";

fn resuming() -> String {
    format!("{}{RESUMING}\x1b[?2026l", redraw())
}

fn report_resume(replay: &mut TerminalReplay) {
    replay
        .apply_agent_state_report_with_identity(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
            ),
            Some(ProviderConversationIdentityObservation::new(
                "gemini",
                "original",
                ProviderConversationIdentitySource::ProviderEvent,
            )),
        )
        .unwrap();
}

#[test]
fn a_resume_waits_past_the_first_editor_with_or_without_session_start() {
    let conversation = AgentPromptTarget::ExistingConversation {
        expected_provider_id: "gemini".into(),
        expected_conversation_id: "original".into(),
        accepts_input_while_working: false,
        limit_hold_until_unix_ms: None,
    };
    for reported in [false, true] {
        let mut replay = silent_launch();
        seed_resume(&mut replay);
        // Even a report after this first editor settled is too early.
        let start = Instant::now() - Duration::from_secs(2);
        replay.ingest_output_at(&empty(), start).unwrap();
        if reported {
            report_resume(&mut replay);
        }
        let target = fresh_agent_prompt_target();
        replay.follow_startup_editor(start + Duration::from_secs(2));
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending
        );
        let during = start + Duration::from_millis(2100);
        replay
            .ingest_output_at(resuming().as_bytes(), during)
            .unwrap();
        assert!(replay.prepare_agent_prompt(&target).is_none());
        assert!(replay.prepare_agent_prompt(&conversation).is_none());
        let history = format!("{CLEAR_HISTORY}\x1b[?2026h{RESTORED}\r\n\x1b[?2026l");
        replay.ingest_output_at(history.as_bytes(), during).unwrap();
        assert!(replay.prepare_agent_prompt(&target).is_none());
        replay.ingest_output_at(&empty(), during).unwrap();
        replay.follow_startup_editor(during + Duration::from_millis(999));
        assert!(replay.prepare_agent_prompt(&target).is_none());
        assert!(replay.prepare_agent_prompt(&conversation).is_none());
        replay.follow_startup_editor(during + Duration::from_secs(1));
        assert!(replay.prepare_agent_prompt(&target).is_some());
        assert_eq!(
            replay.prepare_agent_prompt(&conversation).is_some(),
            reported
        );
    }
}

fn check_slow_resume(reported: bool) {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    if reported {
        report_resume(&mut replay);
    }
    let target = fresh_agent_prompt_target();
    let start = Instant::now();
    replay.ingest_output_at(&empty(), start).unwrap();
    let spinner = start + Duration::from_secs(1);
    replay
        .ingest_output_at(resuming().as_bytes(), spinner)
        .unwrap();
    let loaded = spinner + Duration::from_secs(20);
    replay.follow_startup_editor(loaded);
    assert!(replay.startup_editor_pending());
    assert!(replay.prepare_agent_prompt(&target).is_none());

    // Even a finished frame of history is not yet the composer.
    let history = format!("{CLEAR_HISTORY}\x1b[?2026h{RESTORED}\r\n\x1b[?2026l");
    replay.ingest_output_at(history.as_bytes(), loaded).unwrap();
    let editor = loaded + Duration::from_millis(4999);
    replay.follow_startup_editor(editor);
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay.ingest_output_at(&empty(), editor).unwrap();
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay.follow_startup_editor(editor + Duration::from_secs(1));
    assert!(replay.prepare_agent_prompt(&target).is_some());
}

#[test]
fn session_start_cannot_admit_a_brief_over_a_twenty_second_resume_spinner() {
    check_slow_resume(true);
}

#[test]
fn a_silent_launch_waits_through_a_twenty_second_resume_spinner() {
    check_slow_resume(false);
}

#[test]
fn a_late_spinner_between_ready_and_the_write_takes_the_editor_away() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    report_resume(&mut replay);
    let target = fresh_agent_prompt_target();
    let start = Instant::now();
    replay.ingest_output_at(&empty(), start).unwrap();
    let ready = start + Duration::from_secs(5);
    replay.follow_startup_editor(ready);
    assert!(replay.prepare_agent_prompt(&target).is_some());
    replay
        .ingest_output_at(resuming().as_bytes(), ready)
        .unwrap();
    replay.follow_startup_editor(ready + LATER);
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay
        .ingest_output_at(CLEAR_HISTORY.as_bytes(), ready + LATER)
        .unwrap();
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay.ingest_output_at(&empty(), ready + LATER).unwrap();
    replay.follow_startup_editor(ready + LATER + Duration::from_secs(1));
    assert!(replay.prepare_agent_prompt(&target).is_some());
}

#[test]
fn a_resume_without_a_launch_id_still_cannot_type_over_the_spinner() {
    let mut replay = ready("gemini");
    draws(&mut replay, resuming().as_bytes());
    replay.follow_startup_editor(Instant::now() + LATER);
    assert!(
        replay
            .prepare_agent_prompt(&fresh_agent_prompt_target())
            .is_none()
    );
}

#[test]
fn a_brief_admitted_by_process_alone_still_needs_the_gemini_prompt() {
    let mut replay = with_gemini_process(
        TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap(),
    );
    let target = process_observed_fresh_agent_prompt_target("gemini");
    draws(&mut replay, resuming().as_bytes());
    replay.follow_startup_editor(Instant::now() + LATER);
    assert!(replay.prepare_agent_prompt(&target).is_none());
    draws(&mut replay, &empty());
    replay.follow_startup_editor(Instant::now() + Duration::from_secs(1));
    assert!(replay.prepare_agent_prompt(&target).is_some());
}

#[test]
fn the_unknown_layout_grace_can_start_again_after_a_slow_resume() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    report_resume(&mut replay);
    let target = fresh_agent_prompt_target();
    let start = Instant::now();
    replay
        .ingest_output_at(resuming().as_bytes(), start)
        .unwrap();
    let gone = start + LATER;
    // The clear and the next drawing can share a PTY read.
    let layout = format!("{CLEAR_HISTORY}{NOTICE}");
    replay.ingest_output_at(layout.as_bytes(), gone).unwrap();
    replay.follow_startup_editor(gone + Duration::from_millis(4999));
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay.follow_startup_editor(gone + Duration::from_secs(5));
    assert!(replay.prepare_agent_prompt(&target).is_some());
}

#[test]
fn time_on_the_spinner_does_not_settle_an_alternate_prompt() {
    for (reported, seconds) in [(true, 2), (false, 10)] {
        for (layout, prompt) in alternate_prompts() {
            let mut replay = silent_launch();
            seed_resume(&mut replay);
            if reported {
                report_resume(&mut replay);
            }
            let target = fresh_agent_prompt_target();
            let start = Instant::now();
            replay
                .ingest_output_at(resuming().as_bytes(), start)
                .unwrap();
            let shown = start + LATER;
            replay.ingest_output_at(&prompt, shown).unwrap();
            let due = shown + Duration::from_secs(seconds);
            replay.follow_startup_editor(due - Duration::from_millis(1));
            assert!(replay.prepare_agent_prompt(&target).is_none(), "{layout}");
            replay.follow_startup_editor(due);
            assert!(replay.prepare_agent_prompt(&target).is_some(), "{layout}");
        }
    }
}

#[test]
fn a_blank_replacing_the_ready_editor_cannot_take_a_brief() {
    let mut replay = ready("gemini");
    let target = fresh_agent_prompt_target();
    let start = Instant::now();
    replay.ingest_output_at(&empty(), start).unwrap();
    let ready = start + Duration::from_secs(1);
    replay.follow_startup_editor(ready);
    assert!(replay.prepare_agent_prompt(&target).is_some());
    replay
        .ingest_output_at(CLEAR_HISTORY.as_bytes(), ready)
        .unwrap();
    replay.follow_startup_editor(ready + LATER);
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay
        .ingest_output_at(NOTICE.as_bytes(), ready + LATER)
        .unwrap();
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay.follow_startup_editor(ready + LATER + Duration::from_secs(2));
    assert!(replay.prepare_agent_prompt(&target).is_some());
}

#[test]
fn a_resumed_editor_settles_after_the_startup_hooks_leave() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    report_resume(&mut replay);
    let start = Instant::now();
    replay
        .ingest_output_at(resuming().as_bytes(), start)
        .unwrap();
    let with_hooks = editor(HOOKS, &[(HINT, 61)], 4);
    replay
        .ingest_output_at(CLEAR_HISTORY.as_bytes(), start)
        .unwrap();
    replay
        .ingest_output_at(&resumed(RESTORED, &with_hooks), start)
        .unwrap();
    let after_hooks = start + Duration::from_secs(2);
    replay.follow_startup_editor(after_hooks);
    assert!(
        replay
            .prepare_agent_prompt(&fresh_agent_prompt_target())
            .is_none()
    );
    replay.ingest_output_at(&empty(), after_hooks).unwrap();
    replay.follow_startup_editor(after_hooks + Duration::from_secs(1));
    assert!(
        replay
            .prepare_agent_prompt(&fresh_agent_prompt_target())
            .is_some()
    );
}

#[test]
fn a_missed_resume_spinner_costs_only_the_resume_grace() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    report_resume(&mut replay);
    let first = Instant::now() + LATER;
    replay.follow_startup_editor(first);
    assert!(replay.startup_editor_pending());
    replay.ingest_output_at(&empty(), first).unwrap();
    replay.follow_startup_editor(first + Duration::from_millis(4999));
    assert!(
        replay
            .prepare_agent_prompt(&fresh_agent_prompt_target())
            .is_none()
    );
    replay.follow_startup_editor(first + Duration::from_secs(5));
    assert!(
        replay
            .prepare_agent_prompt(&fresh_agent_prompt_target())
            .is_some()
    );
}

#[test]
fn a_spinner_quoted_in_history_cannot_extend_the_resume_grace() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    let start = Instant::now();
    let quote = format!("{RESTORED}\r\n\r\n  \x1b[38;2;255;255;255m⠋ Resuming session...\x1b[39m");
    replay
        .ingest_output_at(&resumed(&quote, &empty()), start)
        .unwrap();
    // With no live spinner observed, use exactly the missed-frame grace.
    replay.follow_startup_editor(start + Duration::from_secs(2));
    assert!(replay.startup_editor_pending());
    replay.follow_startup_editor(start + Duration::from_secs(5));
    assert!(
        replay
            .prepare_agent_prompt(&fresh_agent_prompt_target())
            .is_some()
    );
}

#[test]
fn a_resumed_brief_allows_a_slow_paste_guard_but_only_one_extra_enter() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    draws(&mut replay, &empty());
    replay.follow_startup_editor(Instant::now() + LATER);
    assert!(
        replay
            .prepare_agent_prompt(&fresh_agent_prompt_target())
            .is_some()
    );
    submit(&mut replay, SubmitWrite::Brief, ONE);
    let start = Instant::now();
    replay.ingest_output_at(&left(""), start).unwrap();
    assert!(!replay.claim_resubmit(start + Duration::from_millis(399)));
    assert!(replay.claim_resubmit(start + Duration::from_millis(400)));
    submit(&mut replay, SubmitWrite::Resubmit, "");
    draws(&mut replay, &left(""));
    assert!(!replay.claim_resubmit(start + LATER));
}

#[test]
fn a_silent_new_conversation_takes_one_brief_after_a_startup_answer() {
    for question in &QUESTIONS[..2] {
        let mut replay = silent_launch();
        let target = fresh_agent_prompt_target();
        draws(&mut replay, dialog(question).as_bytes());
        submit(&mut replay, SubmitWrite::OrdinaryEnter, "");
        assert!(replay.prepare_agent_prompt(&target).is_none());
        let back = Instant::now();
        replay.ingest_output_at(&empty(), back).unwrap();
        replay.follow_startup_editor(back + Duration::from_secs(1));
        assert!(replay.prepare_agent_prompt(&target).is_some());
        submit(&mut replay, SubmitWrite::Brief, ONE);
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Refused
        );
    }
}

#[test]
fn a_process_seen_without_an_expected_hook_can_answer_trust_at_start() {
    let mut replay =
        TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap();
    replay.observe_provider_start(Some(AgentProvider::Gemini), None);
    let mut replay = with_gemini_process(replay);
    draws(&mut replay, dialog(QUESTIONS[1]).as_bytes());
    submit(&mut replay, SubmitWrite::OrdinaryEnter, "");
    draws(&mut replay, &empty());
    replay.follow_startup_editor(Instant::now() + Duration::from_secs(1));
    assert!(
        replay
            .prepare_agent_prompt(&fresh_agent_prompt_target())
            .is_some()
    );
}

#[test]
fn a_silent_start_does_not_treat_a_persons_submit_as_a_dialog_answer() {
    for resume in [false, true] {
        let mut replay = silent_launch();
        if resume {
            seed_resume(&mut replay);
        }
        draws(&mut replay, dialog(QUESTIONS[1]).as_bytes());
        submit(&mut replay, SubmitWrite::OrdinaryEnter, "");
        draws(&mut replay, &empty());
        submit(&mut replay, SubmitWrite::OrdinaryText, ONE);
        draws(&mut replay, &empty());
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(
            replay
                .prepare_agent_prompt(&fresh_agent_prompt_target())
                .is_none()
        );
    }
}

#[test]
fn a_controller_estimate_without_a_startup_question_cannot_admit_a_brief() {
    for enter in [false, true] {
        let mut replay = silent_launch();
        draws(&mut replay, &empty());
        if enter {
            submit(&mut replay, SubmitWrite::OrdinaryEnter, "");
        } else {
            replay
                .observe_agent_runtime_state(AgentRuntimeObservation::working(
                    AgentRuntimeStateSource::ControllerInput,
                ))
                .unwrap();
        }
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(
            replay
                .prepare_agent_prompt(&fresh_agent_prompt_target())
                .is_none()
        );
    }
}

#[test]
fn time_at_trust_does_not_settle_an_unknown_layout() {
    let mut replay = silent_launch();
    let now = Instant::now();
    replay
        .ingest_output_at(dialog(QUESTIONS[1]).as_bytes(), now - LATER)
        .unwrap();
    submit(&mut replay, SubmitWrite::OrdinaryEnter, "");
    let notice = format!("{}{}\x1b[?2026l", redraw(), NOTICE);
    replay.ingest_output_at(notice.as_bytes(), now).unwrap();
    assert!(replay.startup_editor_pending());
    replay.follow_startup_editor(now + Duration::from_secs(10));
    assert!(!replay.startup_editor_pending());
}

#[test]
fn a_held_gemini_brief_gets_thirty_seconds_to_start() {
    for resume in [false, true] {
        let mut replay = silent_launch();
        if resume {
            seed_resume(&mut replay);
        }
        let held = Instant::now() - Duration::from_secs(29);
        assert_eq!(
            replay.hold_fresh_prompt_at(AgentPromptKey::of(ONE.as_bytes()), held),
            FreshPromptHold::Started
        );
        assert!(replay.fresh_prompt_on_its_way(Instant::now()));
        assert!(!replay.fresh_prompt_attempt_over(&fresh_agent_prompt_target()));
        assert!(!replay.fresh_prompt_on_its_way(held + Duration::from_secs(30)));
    }
}

#[test]
fn closing_a_long_question_restarts_the_held_briefs_grace() {
    let target = fresh_agent_prompt_target();
    for held_first in [false, true] {
        let mut replay = silent_launch();
        seed_resume(&mut replay);
        let old = Instant::now() - LATER * 2;
        if held_first {
            replay.hold_fresh_prompt_at(AgentPromptKey::of(ONE.as_bytes()), old);
        }
        replay
            .ingest_output_at(dialog(QUESTIONS[1]).as_bytes(), old)
            .unwrap();
        if !held_first {
            replay.hold_fresh_prompt_at(AgentPromptKey::of(ONE.as_bytes()), old);
        }
        assert!(!replay.fresh_prompt_attempt_over(&target));
        submit(&mut replay, SubmitWrite::OrdinaryEnter, "");
        let closed = Instant::now();
        replay
            .ingest_output_at(CLEAR_HISTORY.as_bytes(), closed)
            .unwrap();
        assert!(!replay.fresh_prompt_attempt_over(&target));
        assert!(replay.fresh_prompt_on_its_way(closed + Duration::from_secs(29)));
        assert!(!replay.fresh_prompt_on_its_way(closed + Duration::from_secs(30)));
        assert!(replay.prepare_agent_prompt(&target).is_none());
    }
}

#[test]
fn an_unfinished_frame_cannot_time_out_a_held_resume() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    let target = fresh_agent_prompt_target();
    replay.hold_fresh_prompt_at(
        AgentPromptKey::of(ONE.as_bytes()),
        Instant::now() - LATER * 2,
    );
    let frame = dialog(QUESTIONS[1]);
    let (open, close) = frame.split_at(frame.find("Do you trust").unwrap());
    draws(&mut replay, open.as_bytes());
    assert!(!replay.fresh_prompt_attempt_over(&target));
    assert!(replay.prepare_agent_prompt(&target).is_none());
    draws(&mut replay, close.as_bytes());
    assert!(!replay.fresh_prompt_attempt_over(&target));
}

#[test]
fn a_question_between_ready_and_the_write_still_pauses_the_brief() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    draws(&mut replay, &empty());
    replay.follow_startup_editor(Instant::now() + LATER);
    let target = fresh_agent_prompt_target();
    assert!(replay.prepare_agent_prompt(&target).is_some());
    let frame = dialog(QUESTIONS[1]);
    let (open, close) = frame.split_at(frame.find("Do you trust").unwrap());
    draws(&mut replay, open.as_bytes());
    assert!(replay.prepare_agent_prompt(&target).is_none());
    draws(&mut replay, close.as_bytes());
    let key = AgentPromptKey::of(ONE.as_bytes());
    replay.hold_fresh_prompt_at(key, Instant::now() - LATER * 2);
    assert!(!replay.fresh_prompt_attempt_over(&target));
    draws(&mut replay, &empty());
    assert!(replay.prepare_agent_prompt(&target).is_some());
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Codex,
        )))
        .unwrap();
    assert!(!replay.fresh_prompt_attempt_over(&target));
    replay.held_brief_start_moved(Instant::now() - LATER * 2);
    assert!(replay.fresh_prompt_attempt_over(&target));
}

#[test]
fn an_unidentified_launcher_without_hooks_cannot_publish_a_gemini_hold() {
    for (provider, hold) in [
        (AgentProvider::Gemini, FreshPromptHold::Unavailable),
        (AgentProvider::Codex, FreshPromptHold::Started),
    ] {
        let mut replay =
            TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap();
        replay.observe_provider_start(Some(provider), None);
        assert!(!replay.start_held());
        assert_eq!(
            replay.hold_fresh_prompt(AgentPromptKey::of(ONE.as_bytes())),
            hold
        );
    }
}

#[test]
fn a_new_gemini_launch_without_runtime_state_cannot_hold_a_brief() {
    let mut replay = expected_launch();
    let key = AgentPromptKey::of(ONE.as_bytes());
    assert_eq!(replay.hold_fresh_prompt(key), FreshPromptHold::Unavailable);
    draws(&mut replay, &empty());
    replay.follow_startup_editor(Instant::now() + LATER);
    assert_eq!(replay.hold_fresh_prompt(key), FreshPromptHold::Unavailable);
}

#[test]
fn a_silent_resume_waits_through_trust_then_takes_one_brief() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    let target = fresh_agent_prompt_target();
    let start = Instant::now();
    replay
        .ingest_output_at(dialog(QUESTIONS[1]).as_bytes(), start)
        .unwrap();
    assert_eq!(
        replay.hold_fresh_prompt_at(AgentPromptKey::of(ONE.as_bytes()), start - LATER * 2),
        FreshPromptHold::Started
    );
    replay.follow_startup_editor(start + LATER);
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Pending
    );
    assert!(!replay.fresh_prompt_attempt_over(&target));
    submit(&mut replay, SubmitWrite::OrdinaryEnter, "");
    assert!(replay.prepare_agent_prompt(&target).is_none());
    let back = start + LATER;
    replay
        .ingest_output_at(resuming().as_bytes(), back)
        .unwrap();
    assert!(!replay.fresh_prompt_attempt_over(&target));
    replay.ingest_output_at(&empty(), back).unwrap();
    assert!(replay.prepare_agent_prompt(&target).is_none());
    assert!(!replay.fresh_prompt_attempt_over(&target));
    replay.follow_startup_editor(back + Duration::from_secs(1));
    assert!(replay.prepare_agent_prompt(&target).is_some());
    assert!(!replay.fresh_prompt_attempt_over(&target));
    assert_eq!(
        replay.provider_conversation_identity().unwrap().source,
        ProviderConversationIdentitySource::LaunchRequest
    );
    submit(&mut replay, SubmitWrite::Brief, ONE);
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
    draws(&mut replay, &left(""));
    assert!(replay.claim_resubmit(Instant::now() + LATER));
}

#[test]
fn a_silent_resume_never_uses_a_disputed_launch_or_a_different_process() {
    for conflict in [true, false] {
        let mut replay = silent_launch();
        seed_resume(&mut replay);
        draws(&mut replay, &empty());
        replay.follow_startup_editor(Instant::now() + LATER);
        let target = fresh_agent_prompt_target();
        assert!(replay.prepare_agent_prompt(&target).is_some());
        if conflict {
            let other = ProviderConversationIdentityObservation::new(
                "gemini",
                "other",
                ProviderConversationIdentitySource::ProviderEvent,
            );
            assert_eq!(
                replay.observe_provider_conversation_identity(other),
                Err(TerminalReplayError::ProviderConversationIdentityConflict)
            );
        } else {
            replay
                .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
                    AgentProvider::Codex,
                )))
                .unwrap();
        }
        assert!(replay.prepare_agent_prompt(&target).is_none());
        assert_eq!(
            replay.hold_fresh_prompt_at(
                AgentPromptKey::of(ONE.as_bytes()),
                Instant::now() - LATER * 2
            ),
            FreshPromptHold::Started
        );
        assert!(replay.fresh_prompt_attempt_over(&target));
    }
}

#[test]
fn a_brief_for_the_launch_does_not_follow_a_report_to_another_conversation() {
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    draws(&mut replay, &empty());
    replay.follow_startup_editor(Instant::now() + LATER);
    let mut other = ProviderConversationIdentityObservation::new(
        "gemini",
        "other",
        ProviderConversationIdentitySource::ProviderEvent,
    );
    other.previous_conversation_id = Some("original".into());
    replay
        .observe_provider_conversation_identity(other)
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    let target = fresh_agent_prompt_target();
    assert!(replay.prepare_agent_prompt(&target).is_none());
    assert_eq!(
        replay.hold_fresh_prompt_at(
            AgentPromptKey::of(ONE.as_bytes()),
            Instant::now() - LATER * 2
        ),
        FreshPromptHold::Started
    );
    assert!(replay.fresh_prompt_attempt_over(&target));
}

#[test]
fn a_silent_resume_without_a_runtime_cannot_publish_a_held_brief() {
    let mut replay = expected_launch();
    seed_resume(&mut replay);
    draws(&mut replay, &empty());
    replay.follow_startup_editor(Instant::now() + LATER);
    assert_eq!(
        replay.agent_prompt_admission(&fresh_agent_prompt_target()),
        AgentPromptAdmission::Pending
    );
    assert_eq!(
        replay.hold_fresh_prompt(AgentPromptKey::of(ONE.as_bytes())),
        FreshPromptHold::Unavailable
    );
}

#[test]
fn a_silent_resume_with_no_drawing_lets_an_unwritten_brief_go() {
    use crate::local_protocol::{FreshPromptLetGoReason, FreshPromptProjection};

    let mut replay = silent_launch();
    seed_resume(&mut replay);
    let target = fresh_agent_prompt_target();
    let key = AgentPromptKey::of(ONE.as_bytes());
    assert_eq!(replay.hold_fresh_prompt(key), FreshPromptHold::Started);
    assert_eq!(replay.fresh_prompt_end(&target), None);
    replay.held_brief_start_moved(Instant::now() - Duration::from_secs(30));
    let reason = replay.fresh_prompt_end(&target).unwrap();
    assert_eq!(reason, FreshPromptLetGoReason::WriteFailed);
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay.release_fresh_prompt(reason);
    assert_eq!(
        replay.fresh_prompt_projection(AgentRuntimeLifecycle::Running),
        Some(FreshPromptProjection::let_go(reason))
    );
}

#[test]
fn the_editor_that_flashes_before_folder_trust_is_not_a_start() {
    let mut replay = silent_launch();
    draws(&mut replay, &empty());
    assert!(replay.input_reserved_for_person());
    for target in [
        fresh_agent_prompt_target(),
        process_observed_fresh_agent_prompt_target("gemini"),
    ] {
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending
        );
    }
}

// Windows' console repaints the screen itself, 100 columns, and leaves the
// cursor where it stopped or shows it in the editor.
fn on_windows(line: &str, cursor: &str) -> Vec<u8> {
    let (above, below) = ("▄".repeat(100), "▀".repeat(100));
    format!(
        "\x1b[?25l\x1b[2J\x1b[10;1H{above}\r\n{line}\x1b[K\r\n{below}\r\n \
        workspace (/directory)        branch         sandbox           /model            quota\x1b[K\r\n \
        ~\\a project                   main           no sandbox        Auto          12% used\x1b[K\r\n\x1b[K{cursor}"
    )
    .into_bytes()
}

const PARKED: &str = "\x1b[100C";
const WINDOWS_HINT: &str = " >   Type your message or @path/to/file";

/// The launcher names Gemini at once, and the Host publishes no state before
/// a report that never comes there.
#[test]
fn a_windows_resume_that_takes_long_keeps_its_brief_until_the_editor_is_there() {
    let mut replay =
        TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap();
    replay.observe_direct_agent_launch();
    replay
        .observe_agent_identity(AgentIdentityObservation::managed_launch(
            AgentProvider::Gemini,
        ))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    seed_resume(&mut replay);
    let target = fresh_agent_prompt_target();
    let start = Instant::now();
    // The editor stands there for a moment before the history loads.
    replay
        .ingest_output_at(&on_windows(WINDOWS_HINT, PARKED), start)
        .unwrap();
    replay
        .ingest_output_at(b"\x1b[?25l\x1b[2J\x1b[3;1H Resuming session...", start)
        .unwrap();
    assert_eq!(
        replay.hold_fresh_prompt_at(AgentPromptKey::of(ONE.as_bytes()), start - LATER * 2),
        FreshPromptHold::Started
    );
    replay.follow_startup_editor(start + LATER);
    assert!(replay.agent_runtime_state().is_none());
    assert!(replay.prepare_agent_prompt(&target).is_none());
    assert!(!replay.fresh_prompt_attempt_over(&target));

    let back = start + LATER;
    replay
        .ingest_output_at(&on_windows(WINDOWS_HINT, PARKED), back)
        .unwrap();
    assert!(replay.prepare_agent_prompt(&target).is_none());
    replay.follow_startup_editor(back + Duration::from_secs(1));
    assert!(replay.prepare_agent_prompt(&target).is_some());
    submit(&mut replay, SubmitWrite::Brief, ONE);
    draws(&mut replay, &on_windows(&format!(" > {ONE}"), PARKED));
    assert!(replay.claim_resubmit(Instant::now() + LATER));
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
}

#[test]
fn the_editor_above_the_footer_is_read_wherever_windows_leaves_the_cursor() {
    for (at_empty, at_text) in [
        (PARKED, PARKED),
        ("\x1b[11;4H\x1b[?25h", "\x1b[11;20H\x1b[?25h"),
    ] {
        let mut replay = ready("gemini");
        draws(&mut replay, &on_windows(WINDOWS_HINT, at_empty));
        assert!(replay.at_available_gemini_editor(), "{at_empty:?}");
        submit(&mut replay, SubmitWrite::Admitted, ONE);
        draws(&mut replay, &on_windows(&format!(" > {ONE}"), at_text));
        assert!(!replay.at_available_gemini_editor());
        assert!(replay.claim_resubmit(Instant::now() + LATER), "{at_text:?}");
    }
    // A shell's cursor below what Gemini left on the screen.
    let mut replay = ready("gemini");
    draws(
        &mut replay,
        &on_windows(WINDOWS_HINT, "\x1b[15;3H\x1b[?25h"),
    );
    assert!(!replay.at_available_gemini_editor());
}

#[test]
fn a_persons_admitted_message_or_an_unknown_write_remains_theirs() {
    for (person, text) in [(Some(true), Some(ONE)), (None, None)] {
        let mut replay = ready("gemini");
        draws(&mut replay, &empty());
        replay
            .record_written_submit(
                SubmitWrite::Admitted,
                ProgramStatusRead::Settled,
                person,
                text,
            )
            .unwrap();
        draws(&mut replay, &left(""));
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
        assert!(replay.sent_message_untaken(Instant::now() + LATER));
    }
}

#[test]
fn disabling_hooks_does_not_reserve_a_settled_editor_or_an_unknown_screen_forever() {
    for known in [true, false] {
        let mut replay = silent_launch();
        let start = Instant::now();
        let slow = start + Duration::from_secs(30);
        replay.follow_startup_editor(slow);
        assert!(replay.start_held());
        replay
            .ingest_output_at(b"\x1b[?2026h\x1b[?25l\x1b[?2026l", slow)
            .unwrap();
        replay.follow_startup_editor(slow + LATER);
        assert!(replay.start_held());
        let first = slow + LATER * 2;
        if known {
            replay.ingest_output_at(&empty(), first).unwrap();
        } else {
            replay
                .ingest_output_at(b"\x1b[?2026h", slow + LATER)
                .unwrap();
            replay
                .ingest_output_at(NOTICE.as_bytes(), slow + LATER)
                .unwrap();
            replay.follow_startup_editor(first);
            assert!(replay.start_held());
            replay.ingest_output_at(b"\x1b[?2026l", first).unwrap();
        }
        let due = first + Duration::from_secs(if known { 1 } else { 10 });
        replay.follow_startup_editor(due - Duration::from_millis(1));
        assert!(replay.start_held());
        replay.follow_startup_editor(due);
        assert!(!replay.start_held());
        assert!(!replay.input_reserved_for_person());
        for target in [
            fresh_agent_prompt_target(),
            process_observed_fresh_agent_prompt_target("gemini"),
        ] {
            assert_eq!(
                replay.agent_prompt_admission(&target),
                AgentPromptAdmission::Eligible
            );
        }
    }
}

// Recorded trust headings and borders. Omit the explanation and choices.
fn trust(width: u16) -> String {
    let rows: &[(&str, usize)] = match width {
        30 => &[("Do you trust the files", 3), ("in this folder?", 10)],
        40 => &[("Do you trust the files in this", 5), ("folder?", 28)],
        44 => &[("Do you trust the files in this folder?", 1)],
        _ => unreachable!(),
    };
    let rule = "─".repeat(usize::from(width) - 4);
    let edge = "\x1b[38;2;255;255;175m│\x1b[39m";
    let mut bytes = format!("{} \x1b[38;2;255;255;175m╭{rule}╮\x1b[39m\r\n", redraw());
    for &(text, padding) in rows {
        bytes.push_str(&format!(
            " {edge} \x1b[1m\x1b[38;2;255;255;255m{text}\x1b[22m\x1b[39m{}{edge}\r\n",
            " ".repeat(padding)
        ));
    }
    format!("{bytes} \x1b[38;2;255;255;175m╰{rule}╯\x1b[39m\r\n\x1b[?2026l")
}

#[test]
fn wrapped_trust_is_a_question_even_past_both_start_graces() {
    // At 30x18 Ink clips the top border and most of the heading.
    // Keep the selected action and the bottom border.
    const CLIPPED: &str = "\x1b[?2026h \x1b[38;2;255;255;175m│\x1b[39m \x1b[38;2;215;255;215m\x1b[48;2;0;95;0m●\x1b[39m \x1b[38;2;215;255;215m1.\x1b[39m \x1b[38;2;215;255;215mTrust folder (work)\x1b[39m\x1b[49m \x1b[38;2;255;255;175m│\x1b[39m\r\n \x1b[38;2;255;255;175m╰──────────────────────────╯\x1b[39m\r\n\x1b[?2026l";
    for (width, screen) in [
        (30, trust(30)),
        (40, trust(40)),
        (44, trust(44)),
        (30, CLIPPED.to_owned()),
    ] {
        let mut replay = ready_at_width("gemini", width);
        draws(&mut replay, screen.as_bytes());
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(replay.input_reserved_for_person(), "{width}");
        assert_eq!(
            replay.agent_prompt_admission(&fresh_agent_prompt_target()),
            AgentPromptAdmission::Pending
        );
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        assert!(
            replay.input_reserved_for_person(),
            "after launch at {width}"
        );
    }
}

// Screen-reader mode, 100 columns. No box surrounds this notice.
const NOTICE: &str = "You are currently in screen reader-friendly view. To switch out, open ";

#[test]
fn screen_reader_trust_holds_only_during_startup() {
    for (width, heading) in [
        (30, "Do you trust the files in this\r\n folder?"),
        (100, "Do you trust the files in this folder?"),
    ] {
        let mut replay = ready_at_width("gemini", width);
        let bytes = format!("\x1b[?2026h{heading}\r\n\x1b[?2026l");
        draws(&mut replay, bytes.as_bytes());
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(replay.input_reserved_for_person(), "{width}");
        assert_eq!(
            replay.agent_prompt_admission(&fresh_agent_prompt_target()),
            AgentPromptAdmission::Pending
        );
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        assert!(
            !replay.input_reserved_for_person(),
            "quoted after launch at {width}"
        );
    }
}

#[test]
fn a_trust_heading_above_a_settled_editor_is_history() {
    let mut frame = format!("\x1b[?25l\x1b[?2026h{}\r\n", QUESTIONS[1]).into_bytes();
    frame.extend_from_slice(&empty()[redraw().len()..]);
    let mut replay = ready("gemini");
    replay
        .ingest_output_at(&frame, Instant::now() - LATER)
        .unwrap();
    assert!(replay.at_available_gemini_editor());
    replay.follow_startup_editor(Instant::now());
    assert!(!replay.startup_editor_pending());
    assert!(!replay.input_reserved_for_person());
}

#[test]
fn a_bordered_sign_in_notice_without_choices_still_holds_start() {
    const AUTH_NOTICE: &str = "\x1b[38;2;215;255;215m│\x1b[39m   \x1b[38;2;255;135;175mNo authentication method selected.\x1b[39m                                                             \x1b[38;2;215;255;215m│\x1b[39m";
    let panel = dialog(QUESTIONS[0]).replace(QUESTIONS[0], AUTH_NOTICE);
    for mut replay in [silent_launch(), ready("gemini")] {
        draws(&mut replay, panel.as_bytes());
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(replay.input_reserved_for_person());
        assert_eq!(
            replay.agent_prompt_admission(&fresh_agent_prompt_target()),
            AgentPromptAdmission::Pending
        );
    }
}

#[test]
fn a_numbered_startup_choice_outlasts_both_timeouts() {
    // The unselected second option has no bullet and no known question.
    const OPTION: &str = "\x1b[38;2;215;255;215m│\x1b[39m   \x1b[38;2;255;255;255m \x1b[39m \x1b[38;2;255;255;255m2.\x1b[39m \x1b[38;2;255;255;255mUse Gemini API Key\x1b[39m                                                                        \x1b[38;2;215;255;215m│\x1b[39m";
    let panel = dialog(QUESTIONS[0]).replace(QUESTIONS[0], OPTION);
    for mut replay in [silent_launch(), ready("gemini")] {
        draws(&mut replay, panel.as_bytes());
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(replay.input_reserved_for_person());
        assert_eq!(
            replay.agent_prompt_admission(&fresh_agent_prompt_target()),
            AgentPromptAdmission::Pending
        );
        draws(&mut replay, &empty());
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(!replay.input_reserved_for_person());
    }
}

const KEY: &str = "\x1b[38;2;215;255;215m│\x1b[39m \x1b[1m\x1b[38;2;255;255;255mEnter Gemini API Key\x1b[22m\x1b[39m                                                                             \x1b[38;2;215;255;215m│\x1b[39m";
const WAIT: &str = "\x1b[38;2;135;135;135m│\x1b[39m ⠋ Waiting for authentication... (Press Esc or Ctrl+C to cancel)                                  \x1b[38;2;135;135;135m│\x1b[39m";

#[test]
fn authentication_holds_the_brief_with_or_without_borders() {
    // 0.74.1 screen-reader rows at 30 columns, then the default UI at 100.
    for screen in [
        "?  Get started".to_owned(),
        "How would you like to \r\nauthenticate for this project?".to_owned(),
        "(checked) 1. Sign in with \r\nGoogle".to_owned(),
        "2. Use Gemini API Key".to_owned(),
        "No authentication method \r\nselected.".to_owned(),
        "Enter Gemini API Key".to_owned(),
        "⠋ Waiting for \r\nauthentication... (Press Esc \r\nor Ctrl+C to cancel)".to_owned(),
        dialog(QUESTIONS[0]).replace(QUESTIONS[0], KEY),
        dialog(WAIT),
    ] {
        for mut replay in [silent_launch(), ready("gemini")] {
            draws(&mut replay, screen.as_bytes());
            replay.follow_startup_editor(Instant::now() + LATER);
            assert!(replay.startup_editor_pending(), "{screen}");
            assert!(replay.input_reserved_for_person());
            assert_eq!(
                replay.agent_prompt_admission(&fresh_agent_prompt_target()),
                AgentPromptAdmission::Pending
            );
        }
        if !screen.contains('│') {
            // After launch, a transcript can quote these same words.
            let mut replay = ready("gemini");
            replay
                .observe_agent_runtime_state(AgentRuntimeObservation::working(
                    AgentRuntimeStateSource::ProviderEvent,
                ))
                .unwrap();
            draws(&mut replay, screen.as_bytes());
            assert!(!replay.input_reserved_for_person(), "{screen}");
        }
    }
}

// Banner.tsx and UpdateNotification.tsx at 30 columns, with a local
// banner string and version in place of the experiment and npm responses.
const HEADER: &str = " \x1b[1m\x1b[38;2;255;255;255mGemini CLI\x1b[22m\x1b[38;2;175;175;175m v0.74.1\x1b[39m\r\n\r\n \x1b[38;2;255;255;255mAuthenticated with gemini-api\x1b[38;2;175;175;175m /auth\x1b[39m\r\n\r\n\r\n";
const BANNER: &str = "\x1b[38;2;255;255;175m│\x1b[39m \x1b[1m\x1b[38;2;255;255;175mService notice\x1b[22m\x1b[39m             \x1b[38;2;255;255;175m│\x1b[39m";
const UPDATE: &str = "\x1b[38;2;255;255;175m│\x1b[39m \x1b[38;2;255;255;175mGemini CLI update\x1b[39m          \x1b[38;2;255;255;175m│\x1b[39m\r\n\
\x1b[38;2;255;255;175m│\x1b[39m \x1b[38;2;255;255;175mavailable! 0.74.1 → 0.74.2\x1b[39m \x1b[38;2;255;255;175m│\x1b[39m";

fn notice(body: &str) -> String {
    format!(
        "\x1b[38;2;255;255;175m╭────────────────────────────╮\x1b[39m\r\n{body}\r\n\x1b[38;2;255;255;175m╰────────────────────────────╯\x1b[39m\r\n"
    )
}

#[test]
fn the_header_banner_and_update_notice_do_not_hold_an_unrecognized_editor() {
    let banner = format!("{HEADER}{}", notice(BANNER));
    // At 30 columns the update can scroll the version off the top.
    let clipped = banner.split_once("\r\n\r\n").unwrap().1;
    let update = notice(UPDATE);
    for screen in [
        banner.clone(),
        update.clone(),
        format!("{clipped}\r\n{update}"),
    ] {
        let mut replay = ready_at_width("gemini", 30);
        draws(&mut replay, screen.as_bytes());
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(!replay.startup_editor_pending());
        assert!(!replay.input_reserved_for_person());
    }
}

#[test]
fn a_box_outside_the_header_still_holds_even_with_an_update_below_it() {
    let other = notice(BANNER);
    for screen in [other.clone(), format!("{other}\r\n{}", notice(UPDATE))] {
        let mut replay = ready_at_width("gemini", 30);
        draws(&mut replay, screen.as_bytes());
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(replay.input_reserved_for_person());
    }
}

#[test]
fn neither_an_old_approval_nor_a_clipped_answer_above_the_prompt_holds() {
    // After folder trust, the bottom of the answered dialog can stay
    // above the restarted CLI. The heading and upper border have scrolled off.
    const ANSWER: &str = " \x1b[38;2;255;255;175m│\x1b[39m \x1b[38;2;215;255;215m\x1b[48;2;0;95;0m●\x1b[39m \x1b[38;2;175;175;175m1.\x1b[39m \x1b[38;2;215;255;215mTrust folder (work)\x1b[39m              \x1b[49m                                                         \x1b[38;2;255;255;175m│\x1b[39m";
    let trust = dialog(QUESTIONS[1]);
    let bottom = trust.split_once(QUESTIONS[1]).unwrap().1;
    let answered = format!("{ANSWER}{bottom}");
    let approval = dialog(QUESTIONS[2]);
    for panel in [&approval[redraw().len()..], answered.as_str()] {
        let mut replay = ready("gemini");
        let mut frame = format!(
            "\x1b[?25l\x1b[?2026h{}",
            panel.trim_end_matches("\x1b[?2026l")
        )
        .into_bytes();
        frame.extend_from_slice(&empty()[redraw().len()..]);
        draws(&mut replay, &frame);
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(!replay.input_reserved_for_person());
    }
}

// --resume, 100x40. Keep the shell command and its borders or the model's
// quoted titles. Omit the tool result, other turns and the variable paths.
// Ink commits the transcript before it draws the composer in its own frame.
fn resumed(history: &str, prompt: &[u8]) -> Vec<u8> {
    let mut bytes = format!("\x1b[?2026h{history}\r\n\x1b[?2026l\x1b[?25l\x1b[?2026h").into_bytes();
    bytes.extend_from_slice(&prompt[redraw().len()..]);
    bytes
}

fn check_resume(layout: &str, history: &str, prompt: &[u8]) {
    let mut replay = ready("gemini");
    let start = Instant::now();
    replay
        .ingest_output_at(&resumed(history, prompt), start)
        .unwrap();
    replay.follow_startup_editor(start + Duration::from_secs(2));
    assert_eq!(replay.provider_start, ProviderStart::Ready, "{layout}");
    assert!(!replay.input_reserved_for_person(), "{layout}");
    assert_eq!(
        replay.agent_prompt_admission(&fresh_agent_prompt_target()),
        AgentPromptAdmission::Eligible,
        "{layout}"
    );
    assert_eq!(replay.at_available_gemini_editor(), layout == "default");
}

#[test]
fn resumed_shell_output_does_not_hold_the_brief() {
    let rule = "─".repeat(94);
    let padding = " ".repeat(68);
    let color = format!(
        "\x1b[38;2;135;135;135m╭{rule}╮\x1b[39m\r\n\
        \x1b[38;2;135;135;135m│\x1b[39m \x1b[38;2;215;255;215m✓\x1b[39m  \x1b[1m\x1b[38;2;255;255;255mShell\x1b[22m\x1b[39m \x1b[38;2;175;175;175mprintf \"ready\\n\"\x1b[39m{padding}\x1b[38;2;135;135;135m│\x1b[39m\r\n\
        \x1b[38;2;135;135;135m╰{rule}╯\x1b[39m"
    );
    let plain =
        format!("╭{rule}╮\r\n│ ✓  \x1b[1mShell\x1b[22m printf \"ready\\n\"{padding}│\r\n╰{rule}╯");
    let mut replay = silent_launch();
    seed_resume(&mut replay);
    draws(&mut replay, resuming().as_bytes());
    draws(&mut replay, CLEAR_HISTORY.as_bytes());
    draws(&mut replay, &resumed(&color, &empty()));
    replay.follow_startup_editor(Instant::now() + Duration::from_secs(1));
    assert!(
        replay
            .prepare_agent_prompt(&fresh_agent_prompt_target())
            .is_some()
    );
    assert_eq!(
        replay.agent_prompt_admission(&AgentPromptTarget::ExistingConversation {
            expected_provider_id: "gemini".into(),
            expected_conversation_id: "original".into(),
            accepts_input_while_working: false,
            limit_hold_until_unix_ms: None,
        }),
        AgentPromptAdmission::Refused
    );
    check_resume("default", &color, &empty());
    for (layout, prompt) in alternate_prompts() {
        let history = match layout {
            "plain" => &plain,
            "screen reader" => continue, // No box in this layout.
            _ => &color,
        };
        check_resume(layout, history, &prompt);
    }
}

#[test]
fn a_resumed_answer_can_quote_trust_and_authentication_questions() {
    let color = "\x1b[38;2;215;175;255m✦ \x1b[38;2;255;255;255mDo you trust the files in this folder?\x1b[39m\r\n  \x1b[38;2;255;255;255mEnter Gemini API Key\x1b[39m\r\n  \x1b[38;2;255;255;255mWaiting for authentication...\x1b[39m";
    let plain = "✦ Do you trust the files in this folder?\r\n  Enter Gemini API Key\r\n  Waiting for authentication...";
    let reader = "Model:  \x1b[38;2;255;255;255mDo you trust the files in this folder?\x1b[39m\r\n\x1b[38;2;255;255;255mEnter Gemini API Key\x1b[39m\r\n\x1b[38;2;255;255;255mWaiting for authentication...\x1b[39m";
    check_resume("default", color, &empty());
    for (layout, prompt) in alternate_prompts() {
        let history = match layout {
            "plain" => plain,
            "screen reader" => reader,
            _ => color,
        };
        check_resume(layout, history, &prompt);
    }
}

#[test]
fn typing_in_the_plain_prompt_does_not_reopen_a_quoted_question() {
    // NO_COLOR, after typing over the hint. The draft belongs to the
    // person even once the start wait ends.
    let history = "✦ Do you trust the files in this folder?";
    let rule = "─".repeat(100);
    let prompt = format!(
        "{}{rule}\r\n > Draft\x1b[7m \x1b[27m\r\n{rule}\r\n\r\n\r\n\x1b[4A\x1b[9G\x1b[?2026l",
        redraw()
    );
    let mut replay = ready("gemini");
    super::line_steps::types(&mut replay, "Draft");
    draws(&mut replay, &resumed(history, prompt.as_bytes()));
    replay.follow_startup_editor(Instant::now() + LATER);
    assert_eq!(replay.provider_start, ProviderStart::Ready);
    assert!(replay.has_unsubmitted_controller_draft());
    assert!(replay.input_reserved_for_person());
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
}

#[test]
fn a_live_dialog_replaces_the_composer_in_every_layout() {
    // Default, Vim and ui.useBackgroundColor=false give identical dialogs.
    // NO_COLOR keeps the same borders and bold titles.
    let plain = |indent: &str, row: &str, padding: usize| {
        let rule = "─".repeat(if indent.is_empty() { 98 } else { 96 });
        format!(
            "{}{indent}╭{rule}╮\r\n{indent}│{row}{}│\r\n{indent}╰{rule}╯\r\n\x1b[?2026l",
            redraw(),
            " ".repeat(padding)
        )
    };
    for panel in [
        dialog(QUESTIONS[0]),
        dialog(QUESTIONS[0]).replace(QUESTIONS[0], KEY),
        dialog(WAIT),
        dialog(QUESTIONS[1]),
        plain("", "   ● 1. Sign in with Google", 71),
        plain("", " \x1b[1mEnter Gemini API Key\x1b[22m", 77),
        plain(
            "",
            " ⠋ Waiting for authentication... (Press Esc or Ctrl+C to cancel)",
            34,
        ),
        plain(
            " ",
            " \x1b[1mDo you trust the files in this folder?\x1b[22m",
            57,
        ),
    ] {
        let mut replay = ready("gemini");
        draws(&mut replay, panel.as_bytes());
        replay.follow_startup_editor(Instant::now() + LATER);
        assert!(replay.startup_editor_pending(), "{panel}");
        assert!(replay.input_reserved_for_person());
        assert_eq!(
            replay.agent_prompt_admission(&fresh_agent_prompt_target()),
            AgentPromptAdmission::Pending
        );
    }
}
