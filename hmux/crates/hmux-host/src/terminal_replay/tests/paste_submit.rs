//! Linux PTY rows from OpenClaude 0.32.0, 0.34.0 and 0.40.0 and Qwen Code
//! 0.24.0 and 0.33.1. Keep the editor, cursor and adjacent status rows,
//! omitting color, transcript, paths and repeated blank cells.
use super::line_steps::draws;
use super::*;

const SHORT: &str = "Send one message";
const SEVEN: &str = "1\n2\n3\n4\n5\n6\n7";
const DIALOG: &[u8] = b"\x1b[H\x1b[2J\x1b[?25l Do you want to proceed?\r\n \xe2\x9d\xaf 1. Yes\r\n   2. Yes, and always allow access\r\n   3. No, provide reason\r\n   4. No\r\n\r\n Esc to cancel | Tab to amend\x1b[2;2H";
const LATER: Duration = Duration::from_secs(2);

pub(super) fn ready(provider: &str, width: u16, working: bool) -> TerminalReplay {
    let mut replay =
        TerminalReplay::new(fence(), 40, width, TerminalReplayLimits::default()).unwrap();
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            provider,
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ))
        .unwrap();
    let source = AgentRuntimeStateSource::ProviderEvent;
    replay
        .observe_agent_runtime_state(if working {
            AgentRuntimeObservation::working(source)
        } else {
            AgentRuntimeObservation::waiting(source)
        })
        .unwrap();
    replay
}

pub(super) fn openclaude(width: u16, lines: &[&str], working: bool, away: bool) -> Vec<u8> {
    let rule = "─".repeat(width.into());
    let body = lines.join("\r\n  ");
    let status = if working {
        "  esc to interrupt"
    } else if body.is_empty() {
        "  ? for shortcuts"
    } else {
        ""
    };
    let row = lines.len() + 1;
    let column = 3 + lines.last().unwrap().len();
    let cursor = if away {
        format!("\x1b[{};1H", row + 4)
    } else {
        format!("\x1b[{row};{column}H")
    };
    format!("\x1b[?25l\x1b[?2026h\x1b[H\x1b[2J{rule}\r\n❯\u{a0}{body}\x1b[7m \x1b[27m\r\n{rule}\r\n  fixture-model\r\n{status}{cursor}\x1b[?2026l").into_bytes()
}

fn sent(width: u16, text: &str, working: bool, away: bool) -> TerminalReplay {
    let mut replay = ready("openclaude", width, working);
    draws(&mut replay, &openclaude(width, &[""], working, away));
    assert!(!replay.input_reserved_for_person());
    replay.record_controller_key_input();
    replay
        .record_written_submit(
            SubmitWrite::Admitted,
            ProgramStatusRead::Settled,
            None,
            Some(text),
        )
        .unwrap();
    replay
}

#[test]
fn openclaude_recovers_only_the_matching_paste_once() {
    for width in [100, 40] {
        let long = "a".repeat(600);
        let wrapped = long
            .as_bytes()
            .chunks(usize::from(width - 4))
            .map(|s| std::str::from_utf8(s).unwrap())
            .collect();
        for (text, rows) in [
            (SHORT.to_owned(), vec![SHORT]),
            ("1\n2\n3".to_owned(), vec!["1", "2", "3"]),
            (long.clone(), wrapped),
            (SEVEN.to_owned(), vec!["[Pasted text #12 +6 lines]"]),
            ("x".repeat(3000), vec!["[Pasted text #2]"]),
        ] {
            for (working, away) in [(false, false), (true, false), (false, true)] {
                let mut replay = sent(width, &text, working, away);
                assert!(replay.input_reserved_for_person());
                let now = Instant::now();
                let draft = openclaude(width, &rows, working, false);
                replay.ingest_output_at(&draft, now).unwrap();
                assert!(!replay.claim_resubmit(now + Duration::from_millis(100)));
                assert!(
                    replay.claim_resubmit(now + Duration::from_millis(150)),
                    "{width} {rows:?}, working {working}, away {away}"
                );
                assert!(replay.resubmit_admitted());
                replay.record_controller_key_input();
                replay
                    .record_controller_submit(SubmitWrite::Resubmit, ProgramStatusRead::Settled)
                    .unwrap();
                draws(&mut replay, &draft);
                assert!(!replay.claim_resubmit(now + LATER));
                assert!(replay.input_reserved_for_person());
                let later = now + Duration::from_secs(60);
                replay.settle_sent_message(later);
                assert!(replay.sent_message_untaken(later));
                assert!(replay.input_reserved_for_person_at(later));
                assert!(!replay.claim_resubmit(later));
                draws(&mut replay, &openclaude(width, &[""], working, false));
                assert!(!replay.sent_message_untaken(later));
            }
        }
    }
}

#[test]
fn a_dialog_pauses_openclaude_and_a_person_spends_the_claim() {
    for width in [40, 100] {
        let mut replay = sent(width, SHORT, true, false);
        let draft = openclaude(width, &[SHORT], true, false);
        draws(&mut replay, &draft);
        let later = Instant::now() + LATER;
        assert!(replay.claim_resubmit(later));
        replay.ingest_output_at(DIALOG, later).unwrap();
        assert!(!replay.resubmit_admitted());
        assert!(!replay.claim_resubmit(later + LATER));
        replay.record_controller_key_input();
        replay.ingest_output_at(&draft, later + LATER).unwrap();
        assert!(!replay.claim_resubmit(later + LATER));
        assert!(replay.claim_resubmit(later + 2 * LATER));
        replay.record_controller_key_input();
        assert!(!replay.resubmit_admitted());
        draws(
            &mut replay,
            &openclaude(width, &["Send one messagez"], false, false),
        );
        draws(&mut replay, &draft);
        assert!(!replay.claim_resubmit(later + 3 * LATER));
    }
}

#[test]
fn neither_a_similar_label_nor_an_unrecognised_prompt_can_authorize_enter() {
    for (text, wrong) in [
        (SHORT, "[Pasted text #1]"),
        (SEVEN, "[Pasted text #0 +6 lines]"),
        (SEVEN, "[Pasted text #01 +6 lines]"),
        (SEVEN, "[Pasted text #2 +7 lines]"),
        (SEVEN, "[Pasted text #1]"),
        (SEVEN, "[Pasted text #3 +6 lines]z"),
        ("/help", "/help"),
        (SHORT, "Send one messagez"),
    ] {
        let mut replay = sent(100, text, false, false);
        draws(&mut replay, &openclaude(100, &[wrong], false, false));
        assert!(!replay.claim_resubmit(Instant::now() + LATER), "{wrong}");
    }
    for provider in ["openclaude", "qwen-code"] {
        let mut replay = ready(provider, 100, false);
        draws(&mut replay, b"unrecognised editor");
        replay
            .record_written_submit(
                SubmitWrite::Admitted,
                ProgramStatusRead::Settled,
                None,
                Some(SHORT),
            )
            .unwrap();
        assert!(!replay.input_reserved_for_person());
        assert!(!replay.claim_resubmit(Instant::now()));
        draws(&mut replay, &openclaude(100, &[SHORT], false, false));
        assert_eq!(
            replay.claim_resubmit(Instant::now() + LATER),
            provider == "openclaude"
        );
    }
}

#[test]
fn openclaude_can_first_show_its_editor_after_the_write() {
    for (text, body) in [(SHORT, SHORT), (SEVEN, "[Pasted text #12 +6 lines]")] {
        let mut replay = ready("openclaude", 40, false);
        let empty = openclaude(40, &[""], false, false);
        let (partial, end) = empty.split_at(empty.len() - b"\x1b[?2026l".len());
        draws(&mut replay, partial);
        replay
            .record_written_submit(
                SubmitWrite::Admitted,
                ProgramStatusRead::Settled,
                None,
                Some(text),
            )
            .unwrap();
        replay.settle_sent_message(Instant::now());
        draws(&mut replay, end);
        let shown = Instant::now();
        let draft = openclaude(40, &[body], false, false);
        replay.ingest_output_at(&draft, shown).unwrap();
        assert!(!replay.claim_resubmit(shown + Duration::from_millis(149)));
        assert!(replay.claim_resubmit(shown + Duration::from_millis(150)));
        assert!(replay.resubmit_admitted());
        replay.record_controller_key_input();
        assert!(!replay.resubmit_admitted());
    }
}

#[test]
fn an_unseen_editor_cannot_authorize_a_stale_or_foreign_paste() {
    let draft = openclaude(40, &[SHORT], false, false);
    for case in [
        "key",
        "timeout",
        "different",
        "existing",
        "command",
        "person",
    ] {
        let mut replay = ready("openclaude", 40, false);
        let body = if case == "command" { "/help" } else { SHORT };
        if case == "existing" {
            draws(&mut replay, &draft);
        }
        replay
            .record_written_submit(
                SubmitWrite::Admitted,
                ProgramStatusRead::Settled,
                (case == "person").then_some(true),
                Some(body),
            )
            .unwrap();
        draws(&mut replay, b"\x1b[H\x1b[2J");
        match case {
            "key" => replay.record_controller_key_input(),
            "timeout" => replay.settle_sent_message(Instant::now() + 2 * LATER),
            "different" => draws(&mut replay, &openclaude(40, &["mine"], false, false)),
            _ => {}
        }
        draws(&mut replay, &openclaude(40, &[body], false, false));
        assert!(!replay.claim_resubmit(Instant::now() + LATER), "{case}");
    }
}

const LABEL: &str = "[Pasted Content 3000 chars]";
const PERMISSION: &str = "\x1b[H\x1b[2J\x1b[?25l   › 1. Yes, allow once\r\n     2. Always allow run 'printf *…\r\n     3. Always allow run 'printf *…\r\n     4. No, suggest changes (esc)\r\n\r\n  ⠏ Waiting for user confirmation...";

pub(super) fn qwen(width: u16, inset: bool, draft: &str, working: bool, away: bool) -> Vec<u8> {
    let margin = if inset { "  " } else { "" };
    let rule = format!(
        "{margin}{}",
        "─".repeat(usize::from(width) - 2 * margin.len())
    );
    let bottom = match (inset, width) {
        (false, _) => rule.as_str(),
        (true, 40) => "  ─ ⏸ Ask permissions (shift + ta… ──",
        _ => {
            "  ─────────────────────────────────────────────────── ⏸ Ask permissions (shift + tab to cycle) ──"
        }
    };
    let body = if !draft.is_empty() {
        draft
    } else if inset && width == 40 {
        "  Type your message or \r\n    @path/to/file"
    } else {
        "  Type your message or @path/to/file"
    };
    let status = if working {
        "  ⠙ (0s · esc to cancel)"
    } else {
        ""
    };
    let cursor = if away {
        "\x1b[?25l".to_string()
    } else {
        format!("\x1b[?25h\x1b[3;{}H", margin.len() + 3 + draft.len())
    };
    let tail = if draft.is_empty() {
        ""
    } else {
        "\x1b[48;5;252m \x1b[49m\u{200b}"
    };
    let footer = if inset {
        ""
    } else {
        "\r\n  ⏸ Ask permissions (shift + tab to c…"
    };
    format!("\x1b[H\x1b[2J{status}\r\n{rule}\r\n{margin}> {body}{tail}\r\n{bottom}\r\n  ➜ work · qwen-fixture{footer}{cursor}").into_bytes()
}

#[test]
fn only_the_waiting_writer_can_finish_qwens_paste_after_a_complete_redraw() {
    for width in [40, 100] {
        for inset in [false, true] {
            for (working, away) in [(false, false), (true, false), (false, true)] {
                let mut replay = ready("qwen-code", width, working);
                draws(&mut replay, &qwen(width, inset, "", working, away));
                let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
                let id = replay.record_deferred_paste(paste).unwrap();
                assert!(replay.input_reserved_for_person());
                let draft = qwen(width, inset, LABEL, working, false);
                let now = Instant::now();
                replay.ingest_output_at(&draft, now).unwrap();
                assert!(!replay.claim_resubmit(now + LATER));
                assert_eq!(replay.deferred_enter(id, now), Some(false));
                assert_eq!(
                    replay.deferred_enter(id, now + Duration::from_millis(100)),
                    Some(true)
                );
                replay
                    .ingest_output_at(PERMISSION.as_bytes(), now + LATER)
                    .unwrap();
                assert_eq!(replay.deferred_enter(id, now + LATER), Some(false));
                replay.record_controller_key_input();
                replay.ingest_output_at(&draft, now + 2 * LATER).unwrap();
                assert_eq!(replay.deferred_enter(id, now + 2 * LATER), Some(false));
                assert_eq!(replay.deferred_enter(id, now + 3 * LATER), Some(true));
                replay.record_controller_key_input();
                draws(
                    &mut replay,
                    &qwen(width, inset, "[Pasted Content 3000 chars]z", working, false),
                );
                draws(&mut replay, &draft);
                assert_eq!(replay.deferred_enter(id, now + 4 * LATER), None);
                assert!(!replay.claim_resubmit(now + 4 * LATER));
            }
        }
    }
}

#[test]
fn qwen_requires_an_empty_editor_and_the_first_exact_label() {
    for original in ["unknown", "person", ""] {
        let mut replay = ready("qwen-code", 100, false);
        if original != "unknown" {
            draws(&mut replay, &qwen(100, true, original, false, false));
        }
        let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
        let id = replay.record_deferred_paste(paste);
        if !original.is_empty() {
            assert!(id.is_none());
            continue;
        }
        draws(
            &mut replay,
            &qwen(100, true, "[Pasted Content 3000 chars] #2", false, false),
        );
        assert_eq!(
            replay.deferred_enter(id.unwrap(), Instant::now() + LATER),
            None
        );
    }
}

#[test]
fn a_short_qwen_write_waits_for_acknowledgement_and_never_repeats() {
    let mut replay = ready("qwen-code", 100, false);
    let empty = qwen(100, true, "", false, false);
    draws(&mut replay, &empty);
    assert!(replay.deferred_paste(SHORT).is_none());
    replay
        .record_written_submit(
            SubmitWrite::Admitted,
            ProgramStatusRead::Settled,
            None,
            Some(SHORT),
        )
        .unwrap();
    draws(&mut replay, &empty);
    assert!(replay.sent_message_untaken(Instant::now() + Duration::from_millis(50)));
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(!replay.sent_message_untaken(Instant::now()));
}

#[test]
fn a_qwen_label_still_on_the_line_after_enter_keeps_the_next_sender_out() {
    for width in [40, 100] {
        for inset in [false, true] {
            let mut replay = ready("qwen-code", width, false);
            let empty = qwen(width, inset, "", false, false);
            draws(&mut replay, &empty);
            let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
            let id = replay.record_deferred_paste(paste).unwrap();
            let draft = qwen(width, inset, LABEL, false, false);
            draws(&mut replay, &draft);
            let now = Instant::now() + LATER;
            assert_eq!(replay.deferred_enter(id, now), Some(true));
            replay
                .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
                .unwrap();
            draws(&mut replay, &draft);
            let later = now + Duration::from_secs(60);
            replay.settle_sent_message(later);
            assert!(replay.sent_message_untaken(later));
            assert!(replay.input_reserved_for_person_at(later));
            assert_eq!(replay.deferred_enter(id, later), None);
            assert!(!replay.claim_resubmit(later));
            draws(&mut replay, &empty);
            assert!(!replay.sent_message_untaken(later));
        }
    }
}

#[test]
fn a_hidden_paste_cannot_acquire_a_late_enter_after_the_writer_times_out() {
    let mut replay = ready("qwen-code", 40, false);
    draws(&mut replay, &qwen(40, true, "", false, false));
    let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
    let id = replay.record_deferred_paste(paste).unwrap();
    draws(&mut replay, PERMISSION.as_bytes());
    let later = Instant::now() + Duration::from_secs(10);
    assert_eq!(replay.deferred_enter(id, later), None);
    replay
        .ingest_output_at(&qwen(40, true, LABEL, false, false), later)
        .unwrap();
    assert!(!replay.claim_resubmit(later + LATER));
    assert_eq!(replay.deferred_enter(id, later + LATER), None);
    replay.settle_sent_message(later + 2 * LATER);
    assert!(replay.sent_message_untaken(later + 2 * LATER));
    assert!(replay.input_reserved_for_person_at(later + 2 * LATER));
    draws(&mut replay, &qwen(40, true, "person", false, false));
    assert!(replay.input_reserved_for_person_at(later + 3 * LATER));
}

#[test]
fn an_openclaude_label_cannot_change_its_number_after_a_claim() {
    let mut replay = sent(100, &"😀".repeat(401), false, false);
    draws(
        &mut replay,
        &openclaude(100, &["[Pasted text #1]"], false, false),
    );
    assert!(replay.claim_resubmit(Instant::now() + LATER));
    draws(
        &mut replay,
        &openclaude(100, &["[Pasted text #2]"], false, false),
    );
    assert!(!replay.resubmit_admitted());
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
}

#[test]
fn the_previous_turn_can_stop_while_openclaude_is_still_pasting() {
    let mut replay = sent(100, SHORT, true, false);
    draws(&mut replay, &openclaude(100, &[""], true, false));
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(replay.sent_message_untaken(Instant::now()));
    draws(&mut replay, &openclaude(100, &[SHORT], false, false));
    assert!(replay.claim_resubmit(Instant::now() + LATER));
}

// Linux PTYs at 100 columns. 0.24 puts the mode below the footer. 0.33
// puts it inside the rule. /rename and --resume retain the top title.
#[test]
fn qwens_launch_and_paste_recognise_the_same_localised_and_named_frames() {
    for (hint, modes) in [
        (
            "Type your message or @path/to/file",
            [
                (51, "⏸ Ask permissions (shift + tab to cycle)"),
                (52, "auto-accept edits (shift + tab to cycle)"),
                (60, "plan mode (shift + tab to cycle)"),
                (60, "YOLO mode (shift + tab to cycle)"),
            ],
        ),
        (
            "输入您的消息或 @ 文件路径",
            [
                (62, "⏸ 请求授权 (Shift + Tab 切换)"),
                (61, "自动接受编辑 (Shift + Tab 切换)"),
                (65, "规划模式 (Shift + Tab 切换)"),
                (64, "YOLO 模式 (Shift + Tab 切换)"),
            ],
        ),
    ] {
        for inset in [false, true] {
            let margin = if inset { "  " } else { "" };
            let width = 100 - margin.len() * 2;
            let rule = |leading: usize, label: &str| {
                if label.is_empty() {
                    return format!("{margin}{}", "─".repeat(width));
                }
                format!("{margin}{} {label} ──", "─".repeat(leading))
            };
            for (i, (leading, mode)) in modes.into_iter().enumerate() {
                let marker = if i == 3 { "*" } else { ">" };
                let color = if inset { 145 } else { 103 };
                let bottom = rule(leading, if inset { mode } else { "" });
                let footer = if inset {
                    String::new()
                } else {
                    format!("\r\n  {mode}")
                };
                for name in ["", "Fix login bug"] {
                    let top = rule(width - 17, name);
                    let screen = |draft: &str, away| {
                        let body = if draft.is_empty() {
                            format!("\x1b[48;5;252m \x1b[49m\x1b[38;5;{color}m {hint}\x1b[39m")
                        } else {
                            format!("{draft}\x1b[48;5;252m \x1b[49m\u{200b}")
                        };
                        let cursor = if away {
                            "\x1b[?25l".into()
                        } else {
                            format!("\x1b[?25h\x1b[2;{}H", margin.len() + 3 + draft.len())
                        };
                        format!(
                            "\x1b[H\x1b[2J{top}\r\n{margin}{marker} {body}\r\n{bottom}\r\n  ➜ work · qwen-fixture{footer}{cursor}"
                        )
                    };
                    let mut replay = ready("qwen-code", 100, false);
                    draws(&mut replay, screen("", false).as_bytes());
                    assert!(!replay.startup_editor_pending(), "{top} / {mode}");
                    for away in [false, true] {
                        draws(&mut replay, screen("", away).as_bytes());
                        let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
                        let id = replay
                            .record_deferred_paste(paste)
                            .expect("recognised empty editor");
                        draws(&mut replay, screen(LABEL, false).as_bytes());
                        let later = Instant::now() + LATER;
                        assert_eq!(
                            replay.deferred_enter(id, later),
                            Some(true),
                            "{top} / {mode}"
                        );
                        replay
                            .record_controller_submit(
                                SubmitWrite::Admitted,
                                ProgramStatusRead::Settled,
                            )
                            .unwrap();
                        draws(&mut replay, screen("", false).as_bytes());
                    }
                }
            }
        }
    }
}

#[test]
fn a_wrapped_localised_qwen_hint_is_empty_but_a_menu_is_not() {
    for away in [false, true] {
        let mut replay = ready("qwen-code", 40, false);
        let screen = String::from_utf8(qwen(40, true, "", false, away))
            .unwrap()
            .replace(
                "Type your message or \r\n    @path/to/file",
                "\x1b[2mTapez votre message ou \r\n    @chemin/vers/fichier\x1b[22m",
            );
        draws(&mut replay, screen.as_bytes());
        let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
        assert!(replay.record_deferred_paste(paste).is_some());
    }
    for wrong in ["1. Allow", "mine", " [Pasted Content 3000 chars]"] {
        let mut replay = ready("qwen-code", 100, false);
        let screen = String::from_utf8(qwen(100, true, "", false, false))
            .unwrap()
            .replace("  Type your message or @path/to/file", wrong);
        draws(&mut replay, screen.as_bytes());
        assert!(replay.startup_editor_pending());
        assert!(!replay.shows_startup_editor(AgentProvider::QwenCode));
        let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
        assert!(replay.record_deferred_paste(paste).is_none());
    }
}

#[test]
fn a_qwen_hint_cannot_hide_text_at_the_cursor_or_a_draft_after_it() {
    let frame = String::from_utf8(qwen(100, true, "", false, false)).unwrap();
    for (body, empty) in [
        (" \x1b[2mNachricht eingeben\x1b[22m", true),
        ("x\x1b[2mNachricht eingeben\x1b[22m", false),
        ("  \x1b[2mNachricht eingeben\x1b[22m mine", false),
    ] {
        let mut replay = ready("qwen-code", 100, false);
        let screen = frame.replace("  Type your message or @path/to/file", body);
        draws(&mut replay, screen.as_bytes());
        assert_eq!(replay.startup_editor_pending(), !empty, "{body:?}");
        assert_eq!(
            replay.shows_startup_editor(AgentProvider::QwenCode),
            empty,
            "{body:?}"
        );
        let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
        assert_eq!(replay.record_deferred_paste(paste).is_some(), empty);
    }
}

// Qwen 0.24.0 and 0.33.1, ui.statusLine null at 40 columns and the
// default preset at 24. Ink parks the cursor at or just below the footer.
#[test]
fn qwen_without_the_status_preset_or_with_a_wrapped_footer_still_takes_the_paste() {
    for (width, margin, bottom, hint, footer, parked, label, column) in [
        (
            40,
            "",
            "",
            "  Type your message or @path/to/file",
            "  ⏸ Ask permissions (shift + tab to c…",
            "\r\n",
            LABEL,
            30,
        ),
        (
            40,
            "  ",
            "─ ⏸ Ask permissions (shift + ta… ──",
            "  Type your message or\r\n    @path/to/file",
            "  ? for shortcuts",
            "",
            LABEL,
            32,
        ),
        (
            24,
            "",
            "",
            "  Type your message or \r\n  @path/to/file",
            "  ➜ work ·\r\n  qwen-fixture\r\n  ⏸ Ask permissions (…",
            "\r\n",
            "[Pasted\r\n  Content 3000\r\n  chars]",
            9,
        ),
        (
            24,
            "  ",
            "─ ⏸ Ask permiss… ──",
            "  Type your message\r\n     or @path/to/file\r\n",
            "  ➜ work ·\r\n  qwen-fixture",
            "",
            "[Pasted Content\r\n    3000 chars]",
            16,
        ),
    ] {
        let top = "─".repeat(usize::from(width) - 2 * margin.len());
        let bottom = if bottom.is_empty() { &top } else { bottom };
        let frame = |body: &str| {
            format!(
                "\x1b[H\x1b[2J{margin}{top}\r\n{margin}> {body}\r\n{margin}{bottom}\r\n{footer}"
            )
        };
        let mut replay = ready("qwen-code", width, false);
        draws(
            &mut replay,
            format!("\x1b[?25l{}{parked}", frame(hint)).as_bytes(),
        );
        let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
        let id = replay.record_deferred_paste(paste).expect("empty editor");
        let row = 1 + label.lines().count();
        let draft = format!("{}\x1b[?25h\x1b[{row};{column}H", frame(label));
        draws(&mut replay, draft.as_bytes());
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + LATER),
            Some(true),
            "{draft:?}"
        );
    }
}

// ui.statusLine disabled. The mode hint uses Tab on Windows. In 0.33
// the translated shortcut marker can touch the next word or follow one.
#[test]
fn qwen_after_focus_out_needs_a_recognisable_footer_below_the_empty_editor() {
    for (inset, footer, empty) in [
        (false, "auto-accept edits (shift + tab to c…", true),
        (false, "YOLO mode (shift + tab to cycle)", true),
        (false, "plan mode (tab to cycle)", true),
        (true, "?로 단축키 표시", true),
        (true, "按 ? 查看快捷键", true),
        (true, "a custom status line", false),
        (false, "auto-accept edits (shift + …", false),
    ] {
        let frame = String::from_utf8(qwen(40, inset, "", false, true)).unwrap();
        let (editor, _) = frame.split_once("  ➜ ").unwrap();
        let parked = if inset { "" } else { "\r\n" };
        let mut replay = ready("qwen-code", 40, false);
        draws(
            &mut replay,
            format!("{editor}  {footer}{parked}\x1b[?25l").as_bytes(),
        );
        assert_eq!(replay.at_empty_qwen_editor(), empty, "{footer}");
    }
}
