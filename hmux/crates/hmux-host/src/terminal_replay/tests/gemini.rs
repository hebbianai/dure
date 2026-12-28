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
    let mut replay =
        TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap();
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
        assert!(!replay.claim_resubmit(start + Duration::from_millis(149)));
        let due = start + Duration::from_millis(150);
        assert!(replay.claim_resubmit(due), "{text}");
        assert!(!replay.claim_resubmit(due));
        assert!(replay.resubmit_admitted());
        submit(&mut replay, SubmitWrite::Resubmit, "");
        assert!(!replay.resubmit_admitted());
        draws(&mut replay, &screen);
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

#[test]
fn a_sent_box_or_a_visible_cursor_is_not_the_editor() {
    // The completed transcript frame ends below the lower rule. The
    // following redraw restores the cursor inside a separate, empty box.
    let history = format!(
        "\x1b[?2026h\x1b[38;2;95;95;95m{}\x1b[39m\r\n\x1b[48;2;95;95;95m \
         \x1b[38;2;215;175;255m> \x1b[38;2;255;255;255mSend one message\x1b[39m{}\x1b[49m\r\n\
         \x1b[38;2;95;95;95m{}\x1b[39m\r\n\x1b[?2026l\x1b[?25l",
        "▄".repeat(100),
        " ".repeat(81),
        "▀".repeat(100)
    );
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
fn only_time_showing_the_complete_matching_text_counts() {
    let mut replay = sent(ONE);
    let start = Instant::now();
    replay.ingest_output_at(&left(""), start).unwrap();
    let later = start + LATER;
    replay.ingest_output_at(&single_row(), later).unwrap();
    replay.ingest_output_at(&left(""), later).unwrap();
    assert!(!replay.claim_resubmit(later + Duration::from_millis(149)));
    assert!(replay.claim_resubmit(later + Duration::from_millis(150)));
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
            replay.claim_resubmit(Instant::now() + Duration::from_millis(150)),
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

#[test]
fn an_unknown_editor_holds_nobody_and_cannot_earn_an_enter() {
    let vim = editor(
        "",
        &[(
            "\x1b[7m\x1b[39m \x1b[27m\x1b[38;2;175;175;175m Press 'Esc' for NORMAL mode.\x1b[39m",
            67,
        )],
        4,
    );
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
    for (name, frame) in [
        ("vim", vim),
        ("voice", voice.into_bytes()),
        ("plain", plain.into_bytes()),
        ("no background", no_background.into_bytes()),
        ("screen reader", reader.into_bytes()),
        ("unknown", format!("{}\x1b[?2026l", redraw()).into_bytes()),
    ] {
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
            AgentPromptAdmission::Eligible,
            "{name}"
        );
        submit(&mut replay, SubmitWrite::Admitted, ONE);
        assert!(!replay.sent_message_untaken(Instant::now()), "{name}");
        draws(&mut replay, &left(""));
        assert!(!replay.claim_resubmit(Instant::now() + LATER), "{name}");
    }
}

#[test]
fn a_completed_frame_without_the_editor_ends_the_old_messages_hold() {
    let mut replay = sent(SIX);
    let label = editor("", &[(SIX_LABEL, 75), (CURSOR, 96)], 4);
    draws(&mut replay, &label);
    draws(&mut replay, redraw().as_bytes());
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
    draws(&mut replay, b"\x1b[?2026l");
    assert!(!replay.input_reserved_for_person());
    draws(&mut replay, &label);
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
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
fn session_start_bounds_the_wait_for_an_unknown_editor_only() {
    let mut replay = ready("gemini");
    let target = fresh_agent_prompt_target();
    let start = Instant::now();
    replay.follow_startup_editor(start + Duration::from_secs(1));
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Pending
    );
    replay.follow_startup_editor(start + Duration::from_secs(2));
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
    for question in QUESTIONS {
        let mut replay = ready("gemini");
        draws(
            &mut replay,
            format!("{}{question}\r\n\x1b[?2026l", redraw()).as_bytes(),
        );
        replay.follow_startup_editor(start + LATER);
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Pending
        );
        assert!(replay.input_reserved_for_person());
        draws(&mut replay, redraw().as_bytes());
        draws(&mut replay, b"\x1b[?2026l");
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
        let dialog = format!("{}{question}\r\n\x1b[?2026l", redraw());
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

#[test]
fn the_editor_that_flashes_before_folder_trust_is_not_a_start() {
    let mut replay =
        TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap();
    // The managed extension owes a start report even before the process
    // is identified. A flash of the editor cannot release that hold.
    replay.expect_start(
        Instant::now(),
        super::start_hold::start_behind(
            super::super::start_hold::StartObstacle::Unnamed,
            super::super::start_hold::StartEnd::ProgramStatusOrReport,
        ),
    );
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
