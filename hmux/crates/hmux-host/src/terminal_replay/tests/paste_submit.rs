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
    ready_in_pane(provider, width, 40, working)
}

pub(super) fn ready_in_pane(
    provider: &str,
    width: u16,
    height: u16,
    working: bool,
) -> TerminalReplay {
    let mut replay =
        TerminalReplay::new(fence(), height, width, TerminalReplayLimits::default()).unwrap();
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
fn qwen_requires_an_empty_editor_and_waits_only_until_the_deadline() {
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
        let id = id.unwrap();
        let now = Instant::now();
        assert_eq!(replay.deferred_enter(id, now + LATER), Some(false));
        let expired = now + Duration::from_secs(10);
        assert_eq!(replay.deferred_enter(id, expired), None);
        replay
            .ingest_output_at(&qwen(100, true, LABEL, false, false), expired)
            .unwrap();
        assert_eq!(replay.deferred_enter(id, expired + LATER), None);
        assert!(!replay.claim_resubmit(expired + LATER));
    }
}

#[test]
fn qwen_restarts_the_settle_interval_after_each_partial_redraw() {
    for key in [false, true] {
        let mut replay = ready("qwen-code", 100, false);
        draws(&mut replay, &qwen(100, true, "", false, false));
        let paste = replay.deferred_paste(&"x".repeat(3000)).unwrap();
        let id = replay.record_deferred_paste(paste).unwrap();
        let draft = qwen(100, true, LABEL, false, false);
        let partial = qwen(100, true, "[Pasted Content 300", false, false);
        let start = Instant::now();
        replay.ingest_output_at(&partial, start).unwrap();
        assert_eq!(replay.deferred_enter(id, start + LATER), Some(false));
        replay.ingest_output_at(&draft, start + LATER).unwrap();
        replay
            .ingest_output_at(&partial, start + LATER + Duration::from_millis(70))
            .unwrap();
        let restored = start + 2 * LATER;
        assert_eq!(replay.deferred_enter(id, restored), Some(false));
        if key {
            replay.record_controller_key_input();
        }
        replay.ingest_output_at(&draft, restored).unwrap();
        if key {
            assert_eq!(replay.deferred_enter(id, restored + LATER), None);
        } else {
            assert_eq!(
                replay.deferred_enter(id, restored + Duration::from_millis(99)),
                Some(false)
            );
            assert_eq!(
                replay.deferred_enter(id, restored + Duration::from_millis(100)),
                Some(true)
            );
            replay
                .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
                .unwrap();
            assert_eq!(replay.deferred_enter(id, restored + LATER), None);
        }
        assert!(!replay.claim_resubmit(restored + LATER));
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
fn openclaude_waits_through_partial_draws_without_changing_the_bound_label() {
    for (text, partial, full, changed) in [
        (SHORT, "Send one", SHORT, "Send one messag"),
        (
            SEVEN,
            "[Pasted text #",
            "[Pasted text #12 +6 lines]",
            "[Pasted text #13 +6 lines]",
        ),
    ] {
        let mut replay = sent(100, text, false, false);
        let frame = |body| openclaude(100, &[body], false, false);
        let start = Instant::now();
        replay.ingest_output_at(&frame(partial), start).unwrap();
        assert!(!replay.claim_resubmit(start + LATER));
        replay
            .ingest_output_at(&frame(full), start + LATER)
            .unwrap();
        assert!(replay.claim_resubmit(start + 2 * LATER));
        replay
            .ingest_output_at(&frame(changed), start + 2 * LATER)
            .unwrap();
        assert!(!replay.resubmit_admitted());
        let restored = start + 3 * LATER;
        assert!(!replay.claim_resubmit(restored));
        replay.ingest_output_at(&frame(full), restored).unwrap();
        assert!(!replay.claim_resubmit(restored + Duration::from_millis(149)));
        assert!(replay.claim_resubmit(restored + Duration::from_millis(150)));
        assert!(replay.resubmit_admitted());
        replay
            .record_controller_submit(SubmitWrite::Resubmit, ProgramStatusRead::Settled)
            .unwrap();
        assert!(!replay.claim_resubmit(restored + LATER));
    }
}

#[test]
fn openclaude_cannot_recover_a_partial_paste_after_a_key_or_an_empty_prompt() {
    for key in [false, true] {
        let mut replay = sent(100, SHORT, false, false);
        draws(&mut replay, &openclaude(100, &["Send one"], false, false));
        if key {
            replay.record_controller_key_input();
        } else {
            draws(&mut replay, &openclaude(100, &[""], false, false));
        }
        draws(&mut replay, &openclaude(100, &[SHORT], false, false));
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
    }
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

// Goose 1.64.0 and Hermes v1.1.2. Restore cursor and mode changes omitted
// from the recorded text. Hermes parks its hidden cursor at the left margin
// on a suggestion, even after focus-out.
const RECORDED: &str = include_str!("recorded/goose-hermes.txt");
const HINT: &str = "   Ctrl+P expand paste to read / edit";
const LABEL_SEVEN: &str = "[[ ZQfirst1x7 QLINE.. [7 lines] .. QLINE4 QLINE5 QLINE6 QLINE7 ]]";
const FIRST_SEVEN: &str = "ZQfirst1x7\nQLINE2\nQLINE3\nQLINE4\nQLINE5\nQLINE6\nQLINE7";

fn hermes_frame(status: &str, body: &str, hint: bool) -> Vec<u8> {
    let last = 40 - usize::from(hint);
    let start = last - body.matches('\n').count();
    let column = body.split('\n').next_back().unwrap().chars().count() + 4;
    let cursor = if body.starts_with("Try \"")
        || matches!(body, "Ctrl+C to interrupt…" | "Ask me anything…")
    {
        "\x1b[?25l\x1b[40;1H".to_owned()
    } else {
        format!("\x1b[?25h\x1b[{last};{column}H")
    };
    let body = body.replace('\n', "\r\n   ");
    let body = if cursor.starts_with("\x1b[?25l") {
        format!("\x1b[2m{body}\x1b[22m")
    } else {
        body
    };
    let footer = if hint {
        format!("\r\n{HINT}")
    } else {
        String::new()
    };
    format!(
        "\x1b[?2004h\x1b[H\x1b[2J\x1b[{};1H{status}\r\n ❯ {body}{footer}{cursor}",
        start - 1
    )
    .into_bytes()
}

const READY: &str = " ─ ready │ gpt 4o │ 2 sessions ─ ~/room";
const BUSY: &str = " ─ ヽ(>∀<☆)☆ ruminating…    · 0s │ gpt";

#[test]
fn goose_and_hermes_launchers_require_the_same_live_editor_as_the_writer() {
    for (agent, other, frame) in [
        (
            AgentProvider::Goose,
            AgentProvider::Hermes,
            b"\x1b[?2004h> \x1b[2mEnter to send\x1b[0m\r\x1b[2C".to_vec(),
        ),
        (
            AgentProvider::Hermes,
            AgentProvider::Goose,
            hermes_frame(READY, "Ask me anything…", false),
        ),
    ] {
        let mut replay =
            TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap();
        replay.observe_provider_start(Some(agent), None);
        assert!(replay.startup_editor_pending());
        draws(&mut replay, &frame);
        assert!(replay.shows_startup_editor(agent));
        assert!(!replay.shows_startup_editor(other));
        assert!(!replay.startup_editor_pending());
        draws(&mut replay, DIALOG);
        assert!(!replay.shows_startup_editor(agent));
        assert!(replay.startup_editor_pending());
    }
}

#[test]
fn hermes_waits_for_the_session_then_for_the_exact_paste_and_its_hint() {
    assert!(RECORDED.contains(&format!(" ❯ {LABEL_SEVEN}\n{HINT}")));
    let starting = RECORDED
        .lines()
        .find(|s| s.contains("summoning hermes"))
        .unwrap();
    for width in [40, 100] {
        let wrapped = if width == 40 {
            "[[ ZQfirst1x7 QLINE.. [7 lines] ..\n QLINE4 QLINE5 QLINE6 QLINE7 ]]"
        } else {
            LABEL_SEVEN
        };
        let long = "q".repeat(600);
        let rows = long
            .as_bytes()
            .chunks(usize::from(width - 6))
            .map(|s| std::str::from_utf8(s).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let large = format!("ZQbusy1x3000{}", "q".repeat(2988));
        let large_label = if width == 40 {
            "[[ ZQbusy1x3000qqqq.. [1 lines] ..\n qqqqqqqqqqqqqqqqqqqqqqqqqqqq ]]"
        } else {
            "[[ ZQbusy1x3000qqqq.. [1 lines] .. qqqqqqqqqqqqqqqqqqqqqqqqqqqq ]]"
        };
        for (text, body, hint) in [
            (SHORT, SHORT, false),
            (
                "ZQrest1x3\nQLINE2\nQLINE3",
                "ZQrest1x3\nQLINE2\nQLINE3",
                false,
            ),
            (FIRST_SEVEN, wrapped, true),
            (SEVEN, "[[ 1 2 3 4 5 6 7 [7 lines] ]]", true),
            (long.as_str(), rows.as_str(), false),
            (large.as_str(), large_label, true),
        ] {
            let mut replay = ready("hermes", width, false);
            if width == 100 {
                draws(
                    &mut replay,
                    &hermes_frame(starting, "Try \"how does the config loader work?\"", false),
                );
                assert!(replay.startup_editor_pending());
                assert!(!replay.input_reserved_for_person());
            }
            let empty = hermes_frame(READY, "Try \"explain this codebase\"", false);
            draws(&mut replay, &empty);
            assert!(!replay.startup_editor_pending());
            let paste = replay
                .deferred_paste(text)
                .expect("even a short Hermes paste waits");
            let id = replay.record_deferred_paste(paste).unwrap();
            let now = Instant::now();
            replay
                .ingest_output_at(&hermes_frame(READY, body, hint), now)
                .unwrap();
            assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
            assert!(!replay.claim_resubmit(now + LATER));
            assert_eq!(
                replay.deferred_enter(id, now + Duration::from_millis(149)),
                Some(false)
            );
            assert_eq!(
                replay.deferred_enter(id, now + Duration::from_millis(150)),
                Some(true),
                "{body}"
            );
            replay
                .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
                .unwrap();
            assert_eq!(replay.deferred_enter(id, now + LATER), None);
            assert!(replay.input_reserved_for_person());
            draws(&mut replay, &hermes_frame(READY, "", false));
            assert!(!replay.input_reserved_for_person());
            assert!(!replay.claim_resubmit(now + LATER));
        }
    }
}

// Ink can paint the label, overwrite the old suggestion with the
// expansion hint, then return the cursor to the label in separate reads.
#[test]
fn hermes_waits_for_the_cursor_to_return_from_painting_the_hint() {
    let label = "[[ DURE_FIRST 2 3 4 5 6 7 [7 lines] ]]";
    for (partial, key) in [
        ("", false),
        ("Ctrl+P", false),
        (HINT.trim_start(), false),
        ("Ctrl+P", true),
    ] {
        let mut replay = ready("hermes", 100, false);
        draws(
            &mut replay,
            &hermes_frame(READY, "Try \"explain this codebase\"", false),
        );
        let paste = replay
            .deferred_paste("DURE_FIRST\n2\n3\n4\n5\n6\n7")
            .unwrap();
        let id = replay.record_deferred_paste(paste).unwrap();
        let start = Instant::now();
        let drawing = format!("\x1b[?25h\x1b[38;1H{READY}\r\n ❯ {label}\x1b[K\r\n   {partial}");
        replay.ingest_output_at(drawing.as_bytes(), start).unwrap();
        assert!(replay.message_left_on_line());
        assert!(!replay.claim_resubmit(start + LATER));
        assert_eq!(replay.deferred_enter(id, start + LATER), Some(false));
        if key {
            replay.record_controller_key_input();
        }
        let returned = start + LATER;
        let rest = format!(
            "{}\x1b[40;1H\x1b[39;42H",
            &HINT.trim_start()[partial.len()..]
        );
        replay.ingest_output_at(rest.as_bytes(), returned).unwrap();
        if key {
            assert_eq!(replay.deferred_enter(id, returned + LATER), None);
            continue;
        }
        assert_eq!(
            replay.deferred_enter(id, returned + Duration::from_millis(149)),
            Some(false)
        );
        assert_eq!(
            replay.deferred_enter(id, returned + Duration::from_millis(150)),
            Some(true)
        );
    }
}

#[test]
fn hermes_submit_ignores_the_scrollbar_outside_the_composer() {
    // At 100 columns the 600-character smoke wraps onto seven rows.
    // The transcript gutter on the first row may never repaint.
    let text = format!("DURE_LONG_{}", "x".repeat(590));
    let rows = text
        .as_bytes()
        .chunks(94)
        .map(|row| std::str::from_utf8(row).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let clean = hermes_frame(READY, &rows, false);
    for gutter in ["  ┃", "  │", " ░█"] {
        for repaint in [true, false] {
            let mut replay = ready("hermes", 100, false);
            draws(&mut replay, &hermes_frame(READY, "", false));
            let paste = replay.deferred_paste(&text).unwrap();
            let id = replay.record_deferred_paste(paste).unwrap();
            let mut draft = clean.clone();
            draft.extend_from_slice(
                format!("\x1b[33;100H┃\x1b[34;98H{gutter}\x1b[40;40H").as_bytes(),
            );
            let start = Instant::now();
            replay.ingest_output_at(&draft, start).unwrap();
            assert_eq!(
                replay.deferred_enter(id, start + Duration::from_millis(149)),
                Some(false)
            );
            assert_eq!(
                replay.deferred_enter(id, start + Duration::from_millis(150)),
                Some(true)
            );
            replay
                .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
                .unwrap();
            if repaint {
                replay
                    .ingest_output_at(&clean, start + Duration::from_secs(1))
                    .unwrap();
            }
            assert_eq!(replay.deferred_enter(id, start + LATER), None);
            assert!(!replay.claim_resubmit(start + LATER));
        }
    }
}

#[test]
fn the_last_hermes_composer_cell_still_has_to_match() {
    let mut replay = ready("hermes", 100, false);
    draws(&mut replay, &hermes_frame(READY, "", false));
    let text = "x".repeat(94);
    let paste = replay.deferred_paste(&text).unwrap();
    let id = replay.record_deferred_paste(paste).unwrap();
    let mut frame = hermes_frame(READY, &text, false);
    frame.extend_from_slice("\x1b[40;97H┃\x1b[40;98H".as_bytes());
    draws(&mut replay, &frame);
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + LATER),
        Some(false)
    );
}

#[test]
fn hermes_never_submits_an_orphan_or_someone_elses_text() {
    for (body, hint) in [
        (LABEL_SEVEN, false),
        (
            "[[ ZQfirst1x7 QLINE.. [8 lines] .. QLINE4 QLINE5 QLINE6 QLINE7 ]]",
            true,
        ),
        ("someone else", false),
    ] {
        let mut replay = ready("hermes", 100, false);
        draws(&mut replay, &hermes_frame(READY, "", false));
        let paste = replay.deferred_paste(FIRST_SEVEN).unwrap();
        let id = replay.record_deferred_paste(paste).unwrap();
        draws(&mut replay, &hermes_frame(READY, LABEL_SEVEN, true));
        draws(&mut replay, &hermes_frame(READY, body, hint));
        let restored = Instant::now() + LATER;
        assert_eq!(replay.deferred_enter(id, restored), Some(false));
        assert!(!replay.claim_resubmit(restored));
        replay
            .ingest_output_at(&hermes_frame(READY, LABEL_SEVEN, true), restored)
            .unwrap();
        assert_eq!(
            replay.deferred_enter(id, restored + Duration::from_millis(149)),
            Some(false)
        );
        assert_eq!(
            replay.deferred_enter(id, restored + Duration::from_millis(150)),
            Some(true)
        );
    }
}

#[test]
fn hermes_pauses_over_a_dialog_and_a_persons_key_cancels_the_enter() {
    let mut replay = ready("hermes", 40, true);
    draws(
        &mut replay,
        &hermes_frame(BUSY, "Ctrl+C to interrupt…", false),
    );
    let paste = replay.deferred_paste(SHORT).unwrap();
    let id = replay.record_deferred_paste(paste).unwrap();
    let draft = hermes_frame(BUSY, SHORT, false);
    draws(&mut replay, &draft);
    let now = Instant::now() + LATER;
    assert_eq!(replay.deferred_enter(id, now), Some(true));
    replay.ingest_output_at(DIALOG, now).unwrap();
    assert_eq!(replay.deferred_enter(id, now + LATER), Some(false));
    replay.ingest_output_at(&draft, now + LATER).unwrap();
    assert_eq!(replay.deferred_enter(id, now + LATER), Some(false));
    replay.record_controller_key_input();
    draws(&mut replay, &draft);
    assert_eq!(replay.deferred_enter(id, now + 2 * LATER), None);
}

#[test]
fn goose_needs_the_live_readline_prompt_and_never_repeats_a_submit() {
    let (usage, hint) = RECORDED
        .split_once("\n\n")
        .unwrap()
        .0
        .split_once("\n> ")
        .unwrap();
    for width in [40, 100] {
        let mut replay = ready("goose", width, false);
        // DIALOG hides the cursor. Clearing the screen and moving it
        // back to the readline prompt leave that mode unchanged.
        let empty = format!(
            "\x1b[?25h\x1b[H\x1b[2J{usage}\r\n\x1b[?2026h\r\x1b[K> \x1b[2m{hint}\x1b[0m\r\x1b[2C\x1b[?2026l"
        );
        draws(&mut replay, empty.as_bytes());
        assert!(replay.startup_editor_pending());
        assert!(!replay.input_reserved_for_person());
        draws(&mut replay, b"\x1b[?2004h");
        assert!(!replay.startup_editor_pending());
        // Real input moved back to column two can spell the same hint.
        let typed = empty.replace("\x1b[2m", "");
        draws(&mut replay, typed.as_bytes());
        assert!(replay.startup_editor_pending());
        draws(&mut replay, empty.as_bytes());
        draws(&mut replay, b"\x1b[?2004l");
        assert!(replay.startup_editor_pending());
        draws(&mut replay, b"\x1b[?2004h");
        draws(&mut replay, DIALOG);
        assert!(replay.startup_editor_pending());
        draws(&mut replay, empty.as_bytes());
        assert!(!replay.startup_editor_pending());
        assert!(!replay.input_reserved_within(DraftGuardScope::OverDraft));
        replay
            .record_written_submit(
                SubmitWrite::Admitted,
                ProgramStatusRead::Settled,
                None,
                Some(SHORT),
            )
            .unwrap();
        assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
        draws(&mut replay, b"\r\x1b[K> Send one messagez");
        assert!(replay.startup_editor_pending());
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
        draws(&mut replay, b"\x1b[?2004l\r\nOK");
        assert!(replay.startup_editor_pending());
        draws(&mut replay, empty.as_bytes());
        assert_eq!(replay.terminal.cursor_position(), (1, 2));
        assert!(replay.terminal.cursor_visible());
        assert!(replay.startup_editor_pending());
        draws(&mut replay, b"\x1b[?2004h");
        assert!(!replay.input_reserved_within(DraftGuardScope::OverDraft));
        assert!(!replay.startup_editor_pending());
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
    }
}

#[test]
fn hermes_knows_its_other_launch_hints_only_with_the_parked_cursor() {
    for hint in [
        "Ask me anything…",
        "Try \"/help\" for commands",
        "Try \"how does the config loader",
    ] {
        let mut replay = ready("hermes", 40, false);
        draws(&mut replay, &hermes_frame(READY, hint, false));
        assert!(!replay.startup_editor_pending());
        draws(&mut replay, b"\x1b[?25h\x1b[40;4H");
        assert!(
            replay.startup_editor_pending(),
            "a person moved to the start of a draft"
        );
    }
}

#[test]
fn hermes_after_focus_out_parks_the_cursor_before_the_empty_marker() {
    let mut replay = ready("hermes", 40, false);
    draws(&mut replay, &hermes_frame(READY, "", false));
    draws(&mut replay, b"\x1b[?25l\x1b[40;1H");
    assert!(!replay.startup_editor_pending());
    let paste = replay.deferred_paste(SHORT).unwrap();
    let id = replay.record_deferred_paste(paste).unwrap();
    draws(&mut replay, &hermes_frame(READY, SHORT, false));
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + LATER),
        Some(true)
    );
}

#[test]
fn a_reported_question_over_the_same_hermes_editor_forbids_enter() {
    let mut replay = ready("hermes", 100, false);
    draws(&mut replay, &hermes_frame(READY, "", false));
    let paste = replay.deferred_paste(SHORT).unwrap();
    let id = replay.record_deferred_paste(paste).unwrap();
    draws(&mut replay, &hermes_frame(READY, SHORT, false));
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::new(
            AgentRuntimeLifecycle::Running,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::InputRequired,
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert_ne!(
        replay.deferred_enter(id, Instant::now() + LATER),
        Some(true)
    );
    assert!(!replay.claim_resubmit(Instant::now() + LATER));
}

#[test]
fn goose_uses_the_readline_hint_after_an_interrupt_even_with_a_cost_report() {
    for width in [40, 100] {
        for hint in [
            "Interrupted, what should goose work on instead?",
            "Press Ctrl+C again to exit, or type new instructions to continue",
            "A different hint",
        ] {
            let mut replay = ready("goose", width, false);
            let screen = format!(
                "\x1b[?2004h  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌ 0% 22/128k\r\nCost: $0.0001 USD (22 tokens: in 20, out 2)\r\n> \x1b7\x1b[2m{hint}\x1b[0m\x1b8"
            );
            draws(&mut replay, screen.as_bytes());
            assert!(!replay.startup_editor_pending(), "{width} {hint}");
            draws(&mut replay, b"\x1b[?2004l");
            assert!(replay.startup_editor_pending());
        }
    }
    for line in [
        "> a person's draft",
        "> ",
        "  \x1b[2mchoice",
        "> \x1b[2mfirst\x1b[0m second",
    ] {
        let mut replay = ready("goose", 40, false);
        draws(
            &mut replay,
            format!("\x1b[?2004h{line}\r\x1b[2C").as_bytes(),
        );
        assert!(replay.startup_editor_pending());
    }
}

// Hermes composerHint and hintCursorCell. The colored first cell is the
// synthetic cursor, the remaining text uses its background as foreground.
fn ghost(hint: &str) -> String {
    let mut chars = hint.chars();
    let first = chars.next().unwrap();
    format!(
        "\x1b[48;5;136m\x1b[38;5;15m{first}\x1b[49m\x1b[38;5;136m{}\x1b[0m",
        chars.as_str()
    )
}

fn composer(marker: &str, body: &str, above: &str, below: &str, cursor: &str) -> Vec<u8> {
    let row = 40 - body.matches('\n').count() - below.matches('\n').count();
    format!("\x1b[?2004h\x1b[H\x1b[2J\x1b[{};1H{above}\r\n \x1b[1m{marker}\x1b[22m {body}{below}{cursor}", row - 1).into_bytes()
}

const PARKED: &str = "\x1b[?25l\x1b[40;1H";

const SESSION_TITLE: &[u8] = "\x1b]2;✓ gpt-4o · ~/room\x07".as_bytes();

#[test]
fn hermes_recording_and_transcription_own_the_composer() {
    for capture in ["● REC", "◉ STT"] {
        for bottom in [false, true] {
            let mut replay = ready("hermes", 100, false);
            let status = format!(" ─ ready │ gpt 4o │ {capture} │ 1 session");
            let below = format!("\r\n{status}");
            let (above, below) = if bottom {
                ("", below.as_str())
            } else {
                (status.as_str(), "")
            };
            for body in [
                "",
                &ghost("a thought in progress"),
                &ghost("Ask me anything…"),
            ] {
                draws(&mut replay, &composer("❯", body, above, below, PARKED));
                assert!(!replay.at_empty_paste_editor(), "{capture}");
                assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
            }
        }
    }
    let mut replay = ready("hermes", 100, false);
    draws(&mut replay, &hermes_frame(READY, "", false));
    let id = replay
        .record_deferred_paste(replay.deferred_paste(SHORT).unwrap())
        .unwrap();
    draws(
        &mut replay,
        &hermes_frame(" ─ ready │ gpt 4o │ ● REC", SHORT, false),
    );
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + LATER),
        Some(false)
    );
}

#[test]
fn hermes_uses_hint_style_unless_the_status_shows_active_dictation() {
    for (width, bar) in [
        (40, " ─ ready │ gpt 4o"),
        (100, " ─ ready │ gpt 4o │ voice on"),
        (100, " ─ ready │ gpt 4o │ ◉ focus │ ● live 1m │ voice off"),
        (100, " ─ ready │ gpt 4o │ ● RECENT │ ◉ STT idle"),
        (100, " ─ ready │ gpt 4o │ unknown ─ Title │ ● REC"),
        (100, ""),
    ] {
        let mut replay = ready("hermes", width, false);
        draws(&mut replay, SESSION_TITLE);
        for hint in [
            ghost("a thought in progress"),
            ghost("run checks  ⇥ Tab"),
            "\x1b[2ma new hint\x1b[22m".to_owned(),
        ] {
            draws(&mut replay, &composer("❯", &hint, bar, "", PARKED));
            assert!(replay.at_empty_paste_editor(), "{bar} {hint}");
        }
        draws(&mut replay, &composer("❯", "my draft", bar, "", PARKED));
        assert!(!replay.at_empty_paste_editor(), "{bar}");
    }
}

#[test]
fn hermes_without_a_status_bar_waits_for_session_info_or_a_settled_start() {
    let mut replay = ready("hermes", 100, false);
    let frame = composer("❯", &ghost("Ask me anything…"), "", "", PARKED);
    let earlier = Instant::now() - Duration::from_secs(3);
    replay
        .ingest_output_at(b"\x1b]0;Hermes\x07", earlier)
        .unwrap();
    replay.ingest_output_at(&frame, earlier).unwrap();
    assert!(replay.startup_editor_pending());
    assert!(!replay.at_empty_paste_editor());
    assert!(!replay.input_reserved_for_person());
    draws(&mut replay, SESSION_TITLE);
    assert!(!replay.startup_editor_pending());
    assert!(replay.at_empty_paste_editor());

    // Windows can set process.title without sending a terminal title.
    let mut untitled = ready("hermes", 100, false);
    draws(&mut untitled, &frame);
    assert!(!untitled.at_empty_paste_editor());
    let mut settled = ready("hermes", 100, false);
    settled.ingest_output_at(&frame, earlier).unwrap();
    assert!(settled.at_empty_paste_editor());
    draws(&mut settled, DIALOG);
    assert!(!settled.at_empty_paste_editor());
    draws(&mut settled, &frame);
    assert!(!settled.at_empty_paste_editor());
}

#[test]
fn hermes_without_colour_accepts_only_english_hints_at_the_parked_cursor() {
    for (width, hint) in [
        (100, "Ask me anything…"),
        (100, "Try \"explain this codebase\""),
        (100, "Try \"write a test for…\""),
        (100, "Try \"refactor the auth module\""),
        (100, "Try \"/help\" for commands"),
        (100, "Try \"fix the lint errors\""),
        (100, "Try \"how does the config loader work?\""),
        (40, "Try \"how does the config loader"),
        (40, "Ctrl+C to interrupt…"),
    ] {
        let mut replay = ready("hermes", width, false);
        let screen = |body: &str, cursor: &str| {
            format!("\x1b[?2004h\x1b[H\x1b[2J\x1b[39;1H{READY}\r\n ❯ {body}{cursor}")
        };
        draws(&mut replay, screen(hint, PARKED).as_bytes());
        assert!(replay.at_empty_paste_editor(), "{hint}");
        draws(&mut replay, screen(hint, "\x1b[?25h\x1b[40;4H").as_bytes());
        assert!(!replay.at_empty_paste_editor());
        draws(&mut replay, screen("Try \"my draft\"", PARKED).as_bytes());
        assert!(!replay.at_empty_paste_editor());
    }
    let mut replay = ready("hermes", 100, false);
    for hint in ["何でも聞いてください…", "run checks  ⇥ Tab"] {
        draws(&mut replay, &composer("❯", hint, READY, "", PARKED));
        assert!(!replay.at_empty_paste_editor(), "{hint}");
    }
}

#[test]
fn hermes_counts_the_cells_of_a_multi_symbol_prompt_without_consuming_a_draft() {
    for marker in [">>", "⚔ ❯", "work >>"] {
        let mut replay = ready("hermes", 100, false);
        draws(&mut replay, &composer(marker, ">", READY, "", PARKED));
        assert!(!replay.at_empty_paste_editor());
        draws(
            &mut replay,
            &composer(marker, &ghost("Ask me anything…"), READY, "", PARKED),
        );
        assert!(replay.at_empty_paste_editor(), "{marker}");
        let id = replay
            .record_deferred_paste(replay.deferred_paste(SHORT).unwrap())
            .unwrap();
        // Leave the terminal cursor where printing the draft put it.
        draws(
            &mut replay,
            &composer(marker, SHORT, READY, "", "\x1b[?25h"),
        );
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + LATER),
            Some(true)
        );
    }
}

#[test]
fn hermes_reads_the_composer_across_profiles_skins_languages_and_status_positions() {
    for (marker, above, below, hint) in [
        (
            "work ❯",
            " ─ 🔋 87% │ prêt │ gpt 4o",
            "",
            "Add a regression test  ⇥ Tab",
        ),
        ("Ψ", "", "\r\n ─ ⠏ · 1s │ gpt 4o", "중단하려면 Ctrl+C…"),
        (
            "✦",
            " ─ 更新があります │ gpt 4o │ 音声 オフ",
            "",
            "次の手順を説明して",
        ),
        ("◉", "", "", "Probiere diese Eingabe  ⇥ Tab"),
        ("❯", " ─ ⠙ │ gpt 4o", "", "Ctrl+C para interrumpir…"),
    ] {
        let mut replay = ready("hermes", 100, false);
        draws(&mut replay, SESSION_TITLE);
        let frame = composer(marker, &ghost(hint), above, below, PARKED);
        draws(&mut replay, &frame);
        assert!(
            !replay.input_reserved_within(DraftGuardScope::OverDraft),
            "{marker} {hint}"
        );
        let paste = replay.deferred_paste("hello").unwrap();
        let id = replay.record_deferred_paste(paste).unwrap();
        let cursor = format!(
            "\x1b[?25h\x1b[{};{}H",
            if below.is_empty() { 40 } else { 39 },
            marker.chars().count() + 8
        );
        draws(
            &mut replay,
            &composer(marker, "hello", above, below, &cursor),
        );
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + LATER),
            Some(true),
            "{marker} {hint}"
        );
    }
}

#[test]
fn hermes_rejects_a_picker_a_dialog_and_a_draft_even_when_the_cursor_is_parked() {
    for frame in [
        composer("Allow?", "", "", "", PARKED),
        composer(
            "❯",
            &ghost("pending"),
            " ─ ⚡ 35% │ starting │  │ voice off",
            "",
            PARKED,
        ),
        composer("$", &ghost("shell command"), READY, "", PARKED),
        composer("❯", "❯", READY, "", PARKED),
        composer("❯", "❯", READY, "", "\x1b[?25h\x1b[40;6H"),
        composer("❯", "\x1b[48;5;136mX\x1b[49mmy draft", READY, "", PARKED),
        composer("❯", "my draft", READY, "", PARKED),
        composer("❯", "/model", READY, "", PARKED),
        composer("❯", "\x1b[2msuggestion\x1b[0m mine", READY, "", PARKED),
        composer("❯", &ghost("choose one"), READY, "\r\n   2. Cancel", PARKED),
        composer("❯", &ghost("draft"), READY, "", "\x1b[?25h\x1b[40;4H"),
        composer(
            "❯",
            &ghost("hello"),
            " ─ summoning hermes… │  │ voice off",
            "",
            PARKED,
        ),
        composer(
            "❯",
            &ghost("hello"),
            " ─ summoning hermes… │         ─ ~/room",
            "",
            PARKED,
        ),
        DIALOG.to_vec(),
    ] {
        let mut replay = ready("hermes", 100, false);
        draws(&mut replay, &frame);
        assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
        assert!(!replay.claim_resubmit(Instant::now() + LATER));
    }
}

#[test]
fn hermes_matches_translated_line_counts_only_with_the_expansion_hint() {
    for unit in [
        " líneas",
        " Zeilen",
        " 行",
        "줄",
        " строк",
        " سطر",
        " lignes",
        " righe",
        " satır",
        " sor",
        " linhas",
        " líne",
        " reëls",
        " рядків",
    ] {
        let mut replay = ready("hermes", 100, false);
        draws(&mut replay, &hermes_frame(READY, "", false));
        let id = replay
            .record_deferred_paste(replay.deferred_paste(SEVEN).unwrap())
            .unwrap();
        let label = format!("[[ 1 2 3 4 5 6 7 [7{unit}] ]]");
        let width = label.chars().count() + usize::from(matches!(unit, " 行" | "줄"));
        let cursor = format!("\x1b[?25h\x1b[38;{}H", width + 4);
        let hint = "\r\n   Ctrl+P déplie le collage pour lire\r\n   / modifier";
        draws(&mut replay, &composer("❯", &label, READY, hint, &cursor));
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + LATER),
            Some(true),
            "{unit}"
        );
        let cursor = format!("\x1b[?25h\x1b[40;{}H", width + 4);
        draws(&mut replay, &composer("❯", &label, READY, "", &cursor));
        assert_ne!(
            replay.deferred_enter(id, Instant::now() + LATER),
            Some(true)
        );
    }
}

#[test]
fn hermes_rejects_a_different_compact_count_and_an_incomplete_expansion_hint() {
    for (chip, hint) in [
        ("7k줄", "Ctrl+P 붙여넣기를 펼쳐 읽기 / 편집"),
        ("7 lines", "Ctrl+P"),
    ] {
        let mut replay = ready("hermes", 100, false);
        draws(&mut replay, &hermes_frame(READY, "", false));
        let id = replay
            .record_deferred_paste(replay.deferred_paste(SEVEN).unwrap())
            .unwrap();
        let label = format!("[[ 1 2 3 4 5 6 7 [{chip}] ]]");
        let width = label.chars().count() + usize::from(chip.contains('줄'));
        let cursor = format!("\x1b[?25h\x1b[39;{}H", width + 4);
        draws(
            &mut replay,
            &composer("❯", &label, READY, &format!("\r\n   {hint}"), &cursor),
        );
        assert_ne!(
            replay.deferred_enter(id, Instant::now() + LATER),
            Some(true)
        );
    }
}

#[test]
fn hermes_compares_visible_spaces_at_hard_breaks_wraps_and_tab_stops() {
    let word = "x".repeat(33);
    for (text, drawn, cursor, matches) in [
        (
            "hello \nworld".to_string(),
            "hello\r\n   world".to_string(),
            9,
            true,
        ),
        (
            "ZQhello\tworld".into(),
            "ZQhello      world".into(),
            17,
            true,
        ),
        (
            "ZQhello \nwor\tld".into(),
            "ZQhello\r\n   wor  ld".into(),
            10,
            true,
        ),
        (
            format!("{word}  end"),
            format!("{word}\r\n    end"),
            8,
            true,
        ),
        (
            format!("ZQab  {word} end"),
            format!("ZQab\r\n   {word}\r\n   end"),
            7,
            true,
        ),
        (
            "hello \nworld".into(),
            "hello\r\n   world!".into(),
            10,
            false,
        ),
        ("a  b".into(), "a b".into(), 7, false),
        ("a\tb".into(), "a   b".into(), 7, false),
        ("hello".into(), "hello".into(), 4, false),
    ] {
        let mut replay = ready("hermes", 40, false);
        draws(&mut replay, &hermes_frame(READY, "", false));
        let id = replay
            .record_deferred_paste(replay.deferred_paste(&text).unwrap())
            .unwrap();
        let at = format!("\x1b[?25h\x1b[40;{cursor}H");
        draws(&mut replay, &composer("❯", &drawn, READY, "", &at));
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + LATER) == Some(true),
            matches,
            "{text:?}"
        );
    }
}

// Use distinct rows so the beginning of a paste cannot stand in for its end.
pub(super) fn tall_text(length: usize) -> String {
    (0..length)
        .map(|i| char::from(b'a' + (i % 23) as u8))
        .collect()
}

fn wrapped(text: &str, width: usize) -> Vec<&str> {
    text.as_bytes()
        .chunks(width)
        .map(|row| std::str::from_utf8(row).unwrap())
        .collect()
}

#[test]
fn hermes_clamps_the_end_cursor_but_clips_the_bottom_of_a_tall_composer() {
    // Hermes v1.1.2 leaves two rows above the status and the prompt.
    for (width, height, length) in [(80, 24, 1600), (40, 15, 700), (60, 20, 1900)] {
        let mut replay = ready_in_pane("hermes", width, height, false);
        let empty = format!(
            "\x1b[?2004h\x1b[?25h\x1b[H\x1b[2J\x1b[{};1H{READY}\r\n ❯ ",
            height - 1
        );
        draws(&mut replay, empty.as_bytes());
        let text = tall_text(length);
        let id = replay
            .record_deferred_paste(replay.deferred_paste(&text).unwrap())
            .unwrap();
        let rows = wrapped(&text, usize::from(width - 6));
        let visible = usize::from(height - 3);
        let body = rows[..visible].join("\r\n   ");
        let col = rows.last().unwrap().len() + 4;
        let frame = format!("\x1b[H\x1b[2J\x1b[3;1H{READY}\r\n ❯ {body}\x1b[{height};{col}H");
        for wrong in [
            frame.replacen("abc", "Xbc", 1),
            format!("{frame}\x1b[D"),
            format!("{frame}\x1b[1;1H?\x1b[{height};{col}H"),
            frame.replace(READY, " ─ ready │ gpt 4o │ ● REC"),
        ] {
            draws(&mut replay, wrong.as_bytes());
            assert_ne!(
                replay.deferred_enter(id, Instant::now() + LATER),
                Some(true)
            );
        }
        let now = Instant::now();
        replay.ingest_output_at(frame.as_bytes(), now).unwrap();
        assert_eq!(
            replay.deferred_enter(id, now + Duration::from_millis(149)),
            Some(false)
        );
        assert_eq!(
            replay.deferred_enter(id, now + Duration::from_millis(150)),
            Some(true)
        );
        replay
            .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
            .unwrap();
        assert_eq!(replay.deferred_enter(id, now + LATER), None);
        draws(&mut replay, empty.as_bytes());
        assert!(!replay.startup_editor_pending());
        assert!(
            replay
                .record_deferred_paste(replay.deferred_paste(SHORT).unwrap())
                .is_some()
        );
    }
}

#[test]
fn a_scrolled_hermes_draft_requires_the_whole_visible_suffix_and_no_persons_key() {
    let text = tall_text(700);
    let rows = wrapped(&text, 34);
    let body = rows[rows.len() - 15..].join("\r\n   ");
    let frame = format!("\x1b[H\x1b[2J   {body}\x1b[15;24H");
    for key in [false, true] {
        let mut replay = ready_in_pane("hermes", 40, 15, false);
        draws(
            &mut replay,
            format!("\x1b[?2004h\x1b[?25h\x1b[14;1H{READY}\r\n ❯ ").as_bytes(),
        );
        let id = replay
            .record_deferred_paste(replay.deferred_paste(&text).unwrap())
            .unwrap();
        for wrong in [
            frame.replacen("abc", "ab!", 1),
            format!("{frame}\x1b[D"),
            format!("{frame}\x1b[1;1H\x1b[K\x1b[15;24H"),
        ] {
            draws(&mut replay, wrong.as_bytes());
            assert_ne!(
                replay.deferred_enter(id, Instant::now() + LATER),
                Some(true)
            );
        }
        draws(&mut replay, frame.as_bytes());
        if key {
            replay.record_controller_key_input();
        }
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + LATER),
            (!key).then_some(true)
        );
    }
}

#[test]
fn openclaude_on_a_short_pane_needs_the_exact_tail_cursor_and_lower_rule() {
    let text = tall_text(700);
    let rows = wrapped(&text, 36);
    let rule = "─".repeat(40);
    let empty = openclaude(40, &[""], false, false);
    for key in [false, true] {
        let mut replay = ready_in_pane("openclaude", 40, 10, false);
        draws(&mut replay, &empty);
        replay.record_controller_key_input();
        replay
            .record_written_submit(
                SubmitWrite::Admitted,
                ProgramStatusRead::Settled,
                None,
                Some(&text),
            )
            .unwrap();
        // OpenClaude 0.40.0 shows the final seven rows and the lower rule.
        let body = rows[rows.len() - 7..].join("\r\n  ");
        let frame = format!("\x1b[H\x1b[2J  {body}\r\n{rule}\r\n  fixture-model\x1b[7;19H");
        let short = rows[rows.len() - 4..].join("\r\n  ");
        for wrong in [
            frame.replacen("abc", "ab!", 1),
            frame.replace(&rule, "menu"),
            format!("{frame}\x1b[D"),
            format!("\x1b[H\x1b[2J  {short}\r\n{rule}\x1b[4;19H"),
        ] {
            draws(&mut replay, wrong.as_bytes());
            assert!(!replay.claim_resubmit(Instant::now() + LATER));
        }
        let now = Instant::now();
        replay.ingest_output_at(frame.as_bytes(), now).unwrap();
        assert!(!replay.claim_resubmit(now + Duration::from_millis(149)));
        assert!(replay.claim_resubmit(now + Duration::from_millis(150)));
        if key {
            replay.record_controller_key_input();
            assert!(!replay.resubmit_admitted());
        } else {
            assert!(replay.resubmit_admitted());
            replay
                .record_controller_submit(SubmitWrite::Resubmit, ProgramStatusRead::Settled)
                .unwrap();
        }
        assert!(!replay.claim_resubmit(now + LATER));
    }
}

#[test]
fn an_unseen_openclaude_paste_requires_a_full_match_after_the_hold_expires() {
    let empty = openclaude(40, &[""], false, false);
    let first = "a".repeat(36);
    let second = tall_text(700);
    // One whole hidden row before B leaves its last seven rows and cursor unchanged.
    let both = format!("{first}{second}");
    let rows = wrapped(&both, 36);
    let body = rows[rows.len() - 7..].join("\r\n  ");
    let rule = "─".repeat(40);
    let tail = format!("\x1b[H\x1b[2J  {body}\r\n{rule}\r\n  fixture-model\x1b[7;19H");
    let send = |replay: &mut TerminalReplay, text: &str| {
        replay.record_controller_key_input();
        replay
            .record_written_submit(
                SubmitWrite::Admitted,
                ProgramStatusRead::Settled,
                None,
                Some(text),
            )
            .unwrap();
    };
    for tick in [false, true] {
        for full in [false, true] {
            let mut replay = ready_in_pane("openclaude", 40, 10, false);
            draws(&mut replay, &empty);
            send(&mut replay, &first);
            draws(&mut replay, &empty);
            let expired = Instant::now() + super::super::left_message::UNSEEN_MESSAGE_HOLD;
            if tick {
                replay.settle_sent_message(expired);
            }
            assert!(!replay.sent_message_untaken(expired));
            if full {
                // A complete intervening match accounts for the line again.
                send(&mut replay, SHORT);
                draws(&mut replay, &openclaude(40, &[SHORT], false, false));
                assert!(replay.claim_resubmit(Instant::now() + LATER));
                replay
                    .record_controller_submit(SubmitWrite::Resubmit, ProgramStatusRead::Settled)
                    .unwrap();
                draws(&mut replay, &empty);
            }
            send(&mut replay, &second);
            draws(&mut replay, tail.as_bytes());
            assert_eq!(replay.claim_resubmit(Instant::now() + LATER), full);
        }
    }
}

#[test]
fn hermes_cannot_submit_two_identical_clipped_pastes_after_a_writer_timeout() {
    let mut replay = ready_in_pane("hermes", 40, 15, false);
    let empty = format!("\x1b[?2004h\x1b[?25h\x1b[14;1H{READY}\r\n ❯ ");
    draws(&mut replay, empty.as_bytes());
    // Both copies end at the same column and Ink shows only the first twelve rows.
    let text = tall_text(34 * 20);
    let first = replay
        .record_deferred_paste(replay.deferred_paste(&text).unwrap())
        .unwrap();
    let expired = first + Duration::from_secs(10);
    assert_eq!(replay.deferred_enter(first, expired), None);
    replay.settle_sent_message(expired);
    assert!(!replay.sent_message_untaken(expired));
    replay.record_controller_key_input();
    let second = replay
        .record_deferred_paste(replay.deferred_paste(&text).unwrap())
        .unwrap();
    let body = wrapped(&text, 34)[..12].join("\r\n   ");
    let frame = format!("\x1b[H\x1b[2J\x1b[3;1H{READY}\r\n ❯ {body}\x1b[15;38H");
    draws(&mut replay, frame.as_bytes());
    assert_eq!(
        replay.deferred_enter(second, Instant::now() + LATER),
        Some(false)
    );
}

#[test]
fn only_an_occupied_then_empty_hermes_line_accounts_for_a_timed_out_paste() {
    let empty = format!("\x1b[?2004h\x1b[?25h\x1b[H\x1b[2J\x1b[14;1H{READY}\r\n ❯ ");
    let occupied = format!("{empty}{SHORT}");
    let text = tall_text(700);
    let rows = wrapped(&text, 34);
    let body = rows[rows.len() - 15..].join("\r\n   ");
    let tail = format!("\x1b[H\x1b[2J   {body}\x1b[15;24H");
    for (appeared, late) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut replay = ready_in_pane("hermes", 40, 15, false);
        draws(&mut replay, empty.as_bytes());
        // This submit can be acknowledged later. The deferred paste has no Enter.
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
            .unwrap();
        let id = replay
            .record_deferred_paste(replay.deferred_paste(SHORT).unwrap())
            .unwrap();
        let expired = id + Duration::from_secs(10);
        assert_eq!(replay.deferred_enter(id, expired), None);
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        if late {
            // The editor may stay empty past the lifetime of SentMessage.
            draws(&mut replay, empty.as_bytes());
            replay.settle_sent_message(expired);
            replay.settle_sent_message(expired + Duration::from_secs(20));
        }
        if appeared {
            draws(&mut replay, occupied.as_bytes());
        }
        draws(&mut replay, empty.as_bytes());
        assert!(!replay.sent_message_untaken(expired));
        replay.record_controller_key_input();
        let next = replay
            .record_deferred_paste(replay.deferred_paste(&text).unwrap())
            .unwrap();
        draws(&mut replay, tail.as_bytes());
        assert_eq!(
            replay.deferred_enter(next, Instant::now() + LATER),
            Some(appeared)
        );
    }
}

#[test]
fn scrolled_rows_measure_the_cursor_in_cells_even_when_the_hidden_text_is_wide() {
    let mut replay = ready_in_pane("hermes", 40, 10, false);
    draws(
        &mut replay,
        format!("\x1b[?2004h\x1b[?25h\x1b[9;1H{READY}\r\n ❯ ").as_bytes(),
    );
    let text = format!("{}끝", "한".repeat(17 * 12));
    let id = replay
        .record_deferred_paste(replay.deferred_paste(&text).unwrap())
        .unwrap();
    let rows = format!("   {}\r\n", "한".repeat(17)).repeat(9);
    let frame = format!("\x1b[H\x1b[2J{rows}   끝\x1b[10;5H");
    draws(&mut replay, frame.as_bytes());
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + LATER),
        Some(false)
    );
    draws(&mut replay, b"\x1b[10;6H");
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + LATER),
        Some(true)
    );
}
