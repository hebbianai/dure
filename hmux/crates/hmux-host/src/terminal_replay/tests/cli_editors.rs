//! Cline 3.0.77, Continue 1.5.47 and Command Code 1.100.3 in a Linux PTY.
//! Restore the cursor and private modes omitted from the plain screen excerpts.
use super::line_steps::draws;
use super::paste_submit::{ready, ready_in_pane, tall_text};
use super::*;

const SETTLE: Duration = Duration::from_millis(150);
const SEVEN: &str = "Probe first1 size 7\nLine 2\nLine 3\nLine 4\nLine 5\nLine 6\nLine 7";
const DIALOG: &str = "\x1b[H\x1b[2J\x1b[?25lAllow this command?\r\n❯ Yes\r\n  No\r\nEsc to cancel";
const PROVIDERS: [&str; 3] = ["cline", "continue", "command-code"];

fn frame(provider: &str, rows: &str, cursor: (usize, usize)) -> Vec<u8> {
    let modes = match provider {
        "cline" => "\x1b[?2004h\x1b[?25h",
        "continue" => "\x1b[?25l",
        _ => "\x1b[?2004h\x1b[?25l",
    };
    let rows = rows.replace('\n', "\r\n");
    format!("\x1b[H\x1b[2J{modes}{rows}\x1b[{};{}H", cursor.0, cursor.1).into_bytes()
}

fn recorded(provider: &str, width: u16, empty: bool) -> Vec<u8> {
    let (start, end, cursor) = match (provider, width, empty) {
        ("cline", 100, true) => (70, 76, (2, 19)),
        ("cline", 100, false) => (78, 85, (3, 25)),
        ("continue", 100, true) => (114, 116, (5, 1)),
        ("continue", 100, false) => (118, 120, (5, 1)),
        ("command-code", 100, true) => (143, 146, (8, 1)),
        ("command-code", 100, false) => (148, 150, (8, 1)),
        ("cline", 40, true) => (1, 5, (2, 3)),
        ("cline", 40, false) => (7, 11, (3, 36)),
        ("continue", 40, true) => (13, 17, (7, 1)),
        ("continue", 40, false) => (19, 21, (5, 1)),
        ("command-code", 40, true) => (23, 26, (8, 1)),
        ("command-code", 40, false) => (28, 30, (8, 1)),
        _ => unreachable!(),
    };
    let screen = if width == 40 {
        include_str!("recorded/agent-editors-40.txt")
    } else {
        include_str!("recorded/agent-editors.txt")
    };
    let mut rows = screen
        .lines()
        .skip(start - 1)
        .take(end - start + 1)
        .collect::<Vec<_>>()
        .join("\n");
    if provider == "continue" {
        rows.push_str("\n  ◉ Continue CLI");
    }
    if empty {
        // The plain recordings omit OpenTUI's muted foreground, Ink's
        // grey placeholder and Command Code's inverse cursor cell.
        rows = match provider {
            "cline" => rows
                .replace("❯ What", "❯ \x1b[38;2;131;137;140mWhat")
                .replace("you?", "you?\x1b[0m"),
            "continue" => rows
                .replace("▋", "\x1b[3;90m▋")
                .replace("shell mode", "shell mode\x1b[0m"),
            _ => rows.replace(
                "Ask your question...",
                "\x1b[7mA\x1b[27;38;2;138;148;168msk your question...\x1b[0m",
            ),
        };
    } else if provider == "continue" {
        rows = rows.replace("#1] ", "#1]\x1b[7m \x1b[27m");
    } else if provider == "command-code" {
        rows = rows.replace("+1L]", "+1L]\x1b[7m \x1b[27m");
    }
    frame(provider, &rows, cursor)
}

fn reserve(replay: &mut TerminalReplay, text: &str) -> Instant {
    assert!(!replay.input_reserved_for_person());
    let paste = replay
        .deferred_paste(text)
        .expect("even a short message needs separate Enter");
    let id = replay.record_deferred_paste(paste).expect("empty editor");
    assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
    id
}

#[test]
fn only_the_writer_submits_a_complete_stable_paste_once() {
    for provider in PROVIDERS {
        for width in [40, 100] {
            let text = match provider {
                "cline" => SEVEN.to_owned(),
                "continue" => "x".repeat(3000),
                _ if width == 40 => format!("Probe first1 size 3000 {}", "x".repeat(2977)),
                _ => format!("Probe idle1 size 600 {}", "x".repeat(579)),
            };
            for working in [false, true] {
                let mut replay = ready(provider, width, working);
                let empty = recorded(provider, width, true);
                draws(&mut replay, &empty);
                let id = reserve(&mut replay, &text);
                draws(&mut replay, b"\x1b[?2026h");
                draws(&mut replay, &recorded(provider, width, false));
                let now = Instant::now() + Duration::from_millis(450);
                assert_eq!(replay.deferred_enter(id, now), Some(false));
                replay.ingest_output_at(b"\x1b[?2026l", now).unwrap();
                assert_eq!(
                    replay.deferred_enter(id, now + Duration::from_millis(149)),
                    Some(false)
                );
                assert_eq!(
                    replay.deferred_enter(id, now + SETTLE),
                    Some(true),
                    "{provider} {width}"
                );
                assert!(!replay.claim_resubmit(now + SETTLE));
                replay
                    .record_written_submit(
                        SubmitWrite::Admitted,
                        ProgramStatusRead::Settled,
                        None,
                        None,
                    )
                    .unwrap();
                assert_eq!(replay.deferred_enter(id, now + SETTLE), None);
                assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
                draws(&mut replay, &empty);
                assert!(!replay.sent_message_untaken(now + SETTLE));
                assert!(
                    !replay.input_reserved_within(DraftGuardScope::Whole),
                    "{provider} must accept another sender when the editor clears"
                );
                assert!(!replay.claim_resubmit(now + Duration::from_secs(4)));
            }
        }
    }
}

fn three_lines(provider: &str) -> Vec<u8> {
    let rule = "─".repeat(40);
    match provider {
        "cline" => frame(
            provider,
            &format!("{rule}\n❯ one\n  two\n  three\n{rule}\n model    ○ Plan ● Act (Tab)"),
            (4, 8),
        ),
        "continue" => {
            let border = "─".repeat(38);
            frame(
                provider,
                &format!(
                    "╭{border}╮\n│ ● {:34} │\n│   {:34} │\n│   three{CARET}{} │\n╰{border}╯\n   ◉ Continue CLI",
                    "one",
                    "two",
                    " ".repeat(28)
                ),
                (7, 1),
            )
        }
        _ => frame(
            provider,
            &format!("{rule}\n❯ one\ntwo\nthree{CARET}\n{rule}"),
            (10, 1),
        ),
    }
}

#[test]
fn a_dialog_breaks_the_settle_and_a_person_spends_the_enter() {
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        draws(&mut replay, &recorded(provider, 40, true));
        let id = reserve(&mut replay, "one\rtwo\rthree");
        let draft = three_lines(provider);
        draws(&mut replay, &draft);
        let now = Instant::now() + SETTLE;
        assert_eq!(replay.deferred_enter(id, now), Some(true));
        replay.ingest_output_at(DIALOG.as_bytes(), now).unwrap();
        assert_eq!(replay.deferred_enter(id, now + SETTLE), Some(false));
        replay.ingest_output_at(&draft, now + SETTLE).unwrap();
        assert_eq!(replay.deferred_enter(id, now + SETTLE), Some(false));
        assert_eq!(replay.deferred_enter(id, now + 2 * SETTLE), Some(true));
        replay.record_controller_key_input();
        line_steps::types(&mut replay, "x");
        draws(&mut replay, &draft);
        assert_eq!(replay.deferred_enter(id, now + 3 * SETTLE), None);
        assert!(!replay.claim_resubmit(now + Duration::from_secs(4)));
    }
}

#[test]
fn a_wrong_label_extra_text_or_clipped_draft_never_gets_enter() {
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        draws(&mut replay, b"unrecognised");
        assert!(!replay.input_reserved_for_person());
        draws(&mut replay, &recorded(provider, 40, true));
        let id = reserve(&mut replay, "one\ntwo\nthree\nfour");
        draws(&mut replay, &three_lines(provider));
        assert_ne!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true)
        );
        assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
        let mut replay = ready(provider, 40, false);
        draws(&mut replay, &recorded(provider, 40, true));
        let id = reserve(&mut replay, &"different\n".repeat(301));
        draws(&mut replay, &recorded(provider, 40, false));
        assert_ne!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true)
        );
    }
}

#[test]
fn command_code_fallback_brief_waits_for_the_editor_behind_folder_trust() {
    let mut replay =
        TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap();
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::CommandCode,
        )))
        .unwrap();
    let runtime = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap()
        .unwrap();
    let target = process_observed_fresh_agent_prompt_target("command-code");
    let question = frame(
        "command-code",
        include_str!("recorded/command-code-trust.txt"),
        (16, 1),
    );
    draws(&mut replay, &question);
    assert!(!replay.at_empty_paste_editor());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Pending
    );
    assert_eq!(replay.prepare_agent_prompt(&target), None);
    assert!(!replay.fresh_prompt_spent(&target));

    draws(&mut replay, &recorded("command-code", 100, true));
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
    assert_eq!(replay.prepare_agent_prompt(&target), Some(runtime.revision));
}

#[test]
fn cline_can_take_its_process_observed_brief_after_resume_without_a_hook() {
    let target = process_observed_fresh_agent_prompt_target("cline");
    let mut replay = ready("cline", 100, false);
    // A report does not make an unreadable editor ready.
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Pending
    );
    draws(&mut replay, &recorded("cline", 100, true));
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );

    let mut replay =
        TerminalReplay::new(fence(), 40, 100, TerminalReplayLimits::default()).unwrap();
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            "cline",
            "conversation-1",
            ProviderConversationIdentitySource::LaunchRequest,
        ))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    draws(&mut replay, DIALOG.as_bytes());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Pending
    );
    let resumed = include_str!("recorded/agent-editors.txt")
        .lines()
        .skip(98)
        .take(14)
        .collect::<Vec<_>>()
        .join("\n");
    let resumed = resumed.replace(
        "❯ Ask anything...",
        "❯ \x1b[38;2;131;137;140mAsk anything...\x1b[0m",
    );
    draws(&mut replay, &frame("cline", &resumed, (10, 3)));
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Pending
    );
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Cline,
        )))
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
    let _id = reserve(&mut replay, "follow up");
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
}

#[test]
fn a_paired_cline_draft_cannot_submit_the_first_message_again() {
    let mut replay = ready("cline", 100, false);
    draws(&mut replay, &recorded("cline", 100, true));
    let id = reserve(&mut replay, &SEVEN.replace("first1", "pair1"));
    let both = include_str!("recorded/agent-editors.txt")
        .lines()
        .skip(90)
        .take(7)
        .collect::<Vec<_>>()
        .join("\n");
    draws(&mut replay, &frame("cline", &both, (3, 43)));
    assert_ne!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
    assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
}

#[test]
fn a_question_holds_back_the_final_return_even_when_the_draft_matches() {
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        draws(&mut replay, &recorded(provider, 40, true));
        let id = reserve(&mut replay, "one\ntwo\nthree");
        draws(&mut replay, &three_lines(provider));
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::new(
                AgentRuntimeLifecycle::Running,
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::InputRequired,
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        assert_ne!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true)
        );
    }
}

#[test]
fn continue_wraps_an_unbroken_word_against_the_right_border() {
    let mut replay = ready("continue", 100, false);
    draws(&mut replay, &recorded("continue", 100, true));
    let text = format!("DURE_LONG_{}", "x".repeat(590));
    let id = reserve(&mut replay, &text);
    let rule = "─".repeat(98);
    let mut rows = format!("╭{rule}╮\n");
    for (i, line) in text.as_bytes().chunks(95).enumerate() {
        let lead = if i == 0 { "●" } else { " " };
        let line = std::str::from_utf8(line).unwrap();
        if line.len() < 95 {
            rows.push_str(&format!(
                "│ {lead} {line}{CARET}{}│\n",
                " ".repeat(94 - line.len())
            ));
        } else {
            rows.push_str(&format!("│ {lead} {line}│\n"));
        }
    }
    rows.push_str(&format!("╰{rule}╯\n  ◉ Continue CLI"));
    draws(&mut replay, &frame("continue", &rows, (11, 1)));
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
}

// The frames left by Escape during a held streaming response in a 40-column PTY.
fn interrupted(provider: &str) -> Vec<u8> {
    let bar = "─".repeat(40);
    match provider {
        "cline" => frame(
            provider,
            &format!(
                "{bar}\n❯ \x1b[38;2;131;137;140mAsk anything...\x1b[0m\n{bar}\n gpt-4o              ○ Plan ● Act (Tab)\n ██████ (0) $0.00"
            ),
            (2, 3),
        ),
        "continue" => {
            let edge = "─".repeat(38);
            frame(
                provider,
                &format!(
                    " Interrupted by user - Press enter to\n continue\n╭{edge}╮\n│ ●\x1b[3;90m▋Ask anything, @ for context, / for\x1b[0m │\n│   \x1b[3;90mslash commands, ! for shell mode\x1b[0m   │\n│                                      │\n╰{edge}╯\n                        ◉ Continue CLI"
                ),
                (9, 1),
            )
        }
        _ => frame(
            provider,
            &format!(
                "❯ Wait for interruption\n\n{bar}\n❯ \x1b[7mA\x1b[27;38;2;138;148;168msk your question...\x1b[0m\n{bar}\n  ? for shortcuts"
            ),
            (10, 1),
        ),
    }
}

#[test]
fn an_interrupted_turn_leaves_an_editor_for_the_next_message() {
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        draws(&mut replay, &interrupted(provider));
        let id = reserve(&mut replay, "one\ntwo\nthree");
        draws(&mut replay, &three_lines(provider));
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true),
            "{provider}"
        );
    }
}

fn suggestion(provider: &str, text: &str) -> Vec<u8> {
    let bar = "─".repeat(40);
    match provider {
        "cline" => frame(
            provider,
            &format!("{bar}\n❯ {text}\n{bar}\n model  ○ Entwurf ● Aktion (Tab)"),
            (2, 3),
        ),
        "continue" => {
            let edge = "─".repeat(38);
            let visible = text.replace("\x1b[2m", "").replace("\x1b[0m", "");
            let pad = " ".repeat(34 - visible.chars().count());
            frame(
                provider,
                &format!("╭{edge}╮\n│ ● ▋{text}{pad}│\n╰{edge}╯\n ◉ Lokal"),
                (5, 1),
            )
        }
        _ => frame(
            provider,
            &format!("{bar}\n❯ \x1b[7mQ\x1b[27m{text}\n{bar}\n  ? Hilfe"),
            (8, 1),
        ),
    }
}

#[test]
fn only_faint_suggestions_can_follow_the_start_cursor() {
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        draws(
            &mut replay,
            &suggestion(provider, "\x1b[2mVorschlag\x1b[0m"),
        );
        assert!(replay.at_empty_paste_editor(), "{provider}");
        for text in ["Vorschlag", "\x1b[2mVorschlag\x1b[0mx"] {
            draws(&mut replay, &suggestion(provider, text));
            assert!(!replay.at_empty_paste_editor(), "{provider}");
        }
        draws(
            &mut replay,
            &suggestion(provider, "\x1b[2mVorschlag\x1b[0m"),
        );
        draws(&mut replay, b"\x1b[1C");
        assert!(!replay.at_empty_paste_editor(), "{provider}");
    }
}

#[test]
fn ordinary_text_spelling_a_familiar_placeholder_is_a_draft() {
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        let rows = include_str!("recorded/agent-editors-40.txt")
            .lines()
            .collect::<Vec<_>>();
        let screen = match provider {
            "cline" => frame(provider, &rows[..5].join("\n"), (2, 3)),
            "continue" => frame(
                provider,
                &format!("{}\n  ◉ Continue CLI", rows[12..17].join("\n")),
                (7, 1),
            ),
            _ => frame(provider, &rows[22..26].join("\n"), (8, 1)),
        };
        draws(&mut replay, &screen);
        assert!(!replay.at_empty_paste_editor(), "{provider}");
    }
}

#[test]
fn whitespace_changes_preserve_the_message_but_an_extra_glyph_does_not() {
    for provider in PROVIDERS {
        let bar = "─".repeat(40);
        let screen = match provider {
            "cline" => frame(
                provider,
                &format!("{bar}\n❯ X  Y\n  ab  cd\n  abcd  e\n{bar}\n model  ○ Plan ● Act (Tab)"),
                (4, 10),
            ),
            "continue" => {
                // Ink counts each HT as one cell when padding. The terminal
                // expands it to the next stop, spilling the border below.
                let edge = "─".repeat(38);
                frame(
                    provider,
                    &format!(
                        "╭{edge}╮\n│ ● X   Y\n │\n│   ab  cd\n│\n│   abcd        e\x1b[7m \x1b[0m\n      │\n╰{edge}╯\n ◉ Continue CLI"
                    ),
                    (10, 1),
                )
            }
            _ => frame(
                provider,
                &format!("{bar}\n❯ X     Y\nab      cd\nabcd    e\x1b[7m \x1b[0m\n{bar}"),
                (10, 1),
            ),
        };
        for (text, matching) in [
            ("X\tY  \nab\tcd \nabcd\te", true),
            ("X Y  \nab\tcd \nabcd\te", true),
            ("X\tY  \nab\tcd \nabcd\te!", false),
        ] {
            let mut replay = ready(provider, 40, false);
            draws(&mut replay, &interrupted(provider));
            let id = reserve(&mut replay, text);
            draws(&mut replay, &screen);
            assert_eq!(
                replay.deferred_enter(id, Instant::now() + SETTLE) == Some(true),
                matching,
                "{provider} {text:?}"
            );
        }
    }
}

#[test]
fn a_blank_at_the_cursor_is_not_a_missing_character() {
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        draws(&mut replay, &interrupted(provider));
        let id = reserve(&mut replay, "Final space ");
        let bar = "─".repeat(40);
        let screen = match provider {
            "cline" => frame(
                provider,
                &format!("{bar}\n❯ Final space \n{bar}\n model  ○ Plan ● Act (Tab)"),
                (2, 15),
            ),
            "continue" => {
                let edge = "─".repeat(38);
                frame(
                    provider,
                    &format!(
                        "╭{edge}╮\n│ ● Final space \x1b[7m \x1b[0m{}│\n╰{edge}╯\n ◉ Continue CLI",
                        " ".repeat(22)
                    ),
                    (5, 1),
                )
            }
            _ => frame(
                provider,
                &format!("{bar}\n❯ Final space \x1b[7m \x1b[0m\n{bar}"),
                (8, 1),
            ),
        };
        draws(&mut replay, &screen);
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true),
            "{provider}"
        );
    }
}

#[test]
fn a_cursor_inside_the_matching_text_cannot_take_enter() {
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        draws(&mut replay, &interrupted(provider));
        let id = reserve(&mut replay, "hello");
        let bar = "─".repeat(40);
        let screen = match provider {
            "cline" => frame(
                provider,
                &format!("{bar}\n❯ hello\n{bar}\n model  ○ Plan ● Act (Tab)"),
                (2, 5),
            ),
            "continue" => {
                let edge = "─".repeat(38);
                frame(
                    provider,
                    &format!(
                        "╭{edge}╮\n│ ● he\x1b[7ml\x1b[0mlo{}│\n╰{edge}╯\n ◉ Continue CLI",
                        " ".repeat(30)
                    ),
                    (5, 1),
                )
            }
            _ => frame(
                provider,
                &format!("{bar}\n❯ he\x1b[7ml\x1b[0mlo\n{bar}"),
                (8, 1),
            ),
        };
        draws(&mut replay, &screen);
        assert_ne!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true),
            "{provider}"
        );
    }
}

#[test]
fn a_continue_cursor_on_a_later_row_belongs_to_a_draft() {
    let mut replay = ready("continue", 40, false);
    let edge = "─".repeat(38);
    let rows = format!(
        "╭{edge}╮\n│ ● ▋{}│\n│   \x1b[7m \x1b[0m{}│\n╰{edge}╯\n ◉ Continue CLI",
        " ".repeat(34),
        " ".repeat(34)
    );
    draws(&mut replay, &frame("continue", &rows, (6, 1)));
    assert!(!replay.at_empty_paste_editor());
}

#[test]
fn a_continue_border_spill_cannot_hide_extra_text() {
    let mut replay = ready("continue", 40, false);
    draws(&mut replay, &interrupted("continue"));
    let id = reserve(&mut replay, "X\tY");
    let edge = "─".repeat(38);
    let rows = format!("╭{edge}╮\n│ ● X   Y\nx│\n╰{edge}╯\n ◉ Continue CLI");
    draws(&mut replay, &frame("continue", &rows, (6, 1)));
    assert_ne!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
}

const CARET: &str = "\x1b[7m \x1b[27m";

fn command_code_frame(body: &str, footer: &str) -> Vec<u8> {
    let bar = "─".repeat(40);
    let rows = format!(
        "\x1b[38;2;138;148;168m{bar}\x1b[0m\n❯ {body}\n\x1b[38;2;138;148;168m{bar}\x1b[0m\n{footer}"
    );
    frame("command-code", &rows, (rows.lines().count() + 4, 1))
}

#[test]
fn command_code_accepts_a_folder_status_but_blocks_a_single_slash_choice() {
    let mut replay = ready("command-code", 40, false);
    let status = "  /workspace                 12% left";
    draws(&mut replay, &command_code_frame(CARET, status));
    assert!(replay.deferred_paste_ready());
    let id = reserve(&mut replay, "/work");
    let draft = format!("/work {CARET}");
    let menu = " /workspace              Open workspace";
    draws(&mut replay, &command_code_frame(&draft, menu));
    assert_ne!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
    assert_settles_after_redraw(&mut replay, id, &command_code_frame(&draft, status));
}

#[test]
fn command_code_keeps_the_editor_with_modes_statusline_and_a_pull_request() {
    for mode in [
        "",
        "  plan mode [shift+tab]",
        "  » accept edits on [shift+tab]",
        "  » permission bypass on [shift+tab]",
        "  » don't-ask on [shift+tab]",
    ] {
        let footer =
            format!("  fixture/model-a · v1.100.3 · branch:…\n{mode}\n  ? for shortcuts · PR #123");
        let mut replay = ready("command-code", 40, false);
        let empty = command_code_frame("\x1b[7mA\x1b[27;2msk your question...\x1b[0m", &footer);
        draws(&mut replay, &empty);
        assert!(replay.at_empty_paste_editor(), "{mode}");
        let id = reserve(&mut replay, "Second turn");
        draws(
            &mut replay,
            &command_code_frame(&format!("Second turn{CARET}"), &footer),
        );
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true),
            "{mode}"
        );
    }
}

#[test]
fn command_code_indents_a_wrapped_sentence_without_changing_the_message() {
    let mut replay = ready("command-code", 40, false);
    draws(&mut replay, &interrupted("command-code"));
    let lines = [
        "Please explain how this project maps",
        "an incoming message to a running",
        "editor and how the editor handles a",
        "terminal with a narrow width for",
        "developers.",
    ];
    let text = lines.join(" ");
    assert_eq!(text.len(), 150);
    let id = reserve(&mut replay, &text);
    let body = format!("{}{CARET}", lines.join("\n  "));
    draws(&mut replay, &command_code_frame(&body, ""));
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
}

#[test]
fn a_long_path_can_break_in_the_current_row_or_inside_the_next_word() {
    let bar = "─".repeat(40);
    let edge = "─".repeat(38);
    let a = |n| "a".repeat(n);
    let text = format!("See src/{}", a(96));
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        draws(&mut replay, &interrupted(provider));
        let id = reserve(&mut replay, &text);
        let draft = match provider {
            "cline" => frame(
                provider,
                &format!(
                    "{bar}\n❯ See src/\n  {}\n  {}\n  {}\n{bar}\n project (feature/measure-this-very-...)",
                    a(38),
                    a(38),
                    a(20)
                ),
                (5, 23),
            ),
            "continue" => frame(
                provider,
                &format!(
                    "╭{edge}╮\n│ ● See src/{}│\n│   {}│\n│   {}{CARET}│\n│{}│\n╰{edge}╯\n  ◉ Continue CLI",
                    a(27),
                    a(35),
                    a(34),
                    " ".repeat(38)
                ),
                (8, 1),
            ),
            _ => command_code_frame(
                &format!("See\n  src/{}\n{}\n{}{CARET}", a(34), a(40), a(22)),
                "",
            ),
        };
        draws(&mut replay, &draft);
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true),
            "{provider}"
        );
    }
}

#[test]
fn continue_after_a_turn_can_wrap_the_status_below_the_box() {
    let mut replay = ready("continue", 40, false);
    let edge = "─".repeat(38);
    let draw = |body: &str| {
        frame(
            "continue",
            &format!(
                "╭{edge}╮\n│ ● {body}│\n╰{edge}╯\n  …ure/projec  •Context:   ◉ Continue\n                5%         CLI"
            ),
            (6, 1),
        )
    };
    draws(
        &mut replay,
        &draw(&format!("\x1b[2m▋{:34}\x1b[0m", "Next question")),
    );
    assert!(replay.at_empty_paste_editor());
    let id = reserve(&mut replay, "Second turn");
    draws(
        &mut replay,
        &draw(&format!("Second turn{CARET}{}", " ".repeat(23))),
    );
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
}

fn assert_settles_after_redraw(replay: &mut TerminalReplay, id: Instant, redraw: &[u8]) {
    let now = Instant::now();
    replay.ingest_output_at(redraw, now).unwrap();
    assert_eq!(
        replay.deferred_enter(id, now + Duration::from_millis(149)),
        Some(false)
    );
    assert_eq!(replay.deferred_enter(id, now + SETTLE), Some(true));
}

#[test]
fn a_picker_must_close_before_enter_even_if_the_words_match() {
    let bar = "─".repeat(40);
    let edge = "─".repeat(38);
    let clear = "/clear         Start a new session";
    for (text, choice) in [
        ("Tell me what happens after /clear", clear),
        (
            "Tell me what happens after /quit",
            "/quit                   Exit Cline",
        ),
        ("review @src/app", "src/app.py"),
        ("/cle", clear),
    ] {
        let menu = format!("╭{edge}╮\n│ ❯ {choice:<34} │\n╰{edge}╯");
        let editor = format!("{bar}\n❯ {text}\n{bar}");
        // Cline opens below the welcome prompt and above the next turn.
        for above in [false, true] {
            let mut replay = ready("cline", 40, false);
            draws(&mut replay, &interrupted("cline"));
            let id = reserve(&mut replay, text);
            let (rows, row, first) = if above {
                (
                    format!("{menu}\n{editor}\n gpt-4o              ○ Plan ● Act (Tab)"),
                    5,
                    1,
                )
            } else {
                (format!("{editor}\n{menu}"), 2, 4)
            };
            let column = text.len() + 3;
            draws(&mut replay, &frame("cline", &rows, (row, column)));
            assert_eq!(
                replay.deferred_enter(id, Instant::now() + SETTLE),
                Some(false),
                "{text}"
            );

            // OpenTUI advances the cursor and removes the box in two
            // synchronized updates. Keep the box on screen for the first.
            let end = column + 1;
            let space = format!("\x1b[?2026h\x1b[?25l \x1b[{row};{end}H\x1b[?25h\x1b[?2026l");
            draws(&mut replay, space.as_bytes());
            assert_eq!(
                replay.deferred_enter(id, Instant::now() + SETTLE),
                Some(false),
                "{text}"
            );

            let mut closed = String::from("\x1b[?2026h\x1b[?25l");
            for line in first..first + 3 {
                closed.push_str(&format!("\x1b[{line};1H{:40}", ""));
            }
            if !above {
                closed.push_str("\x1b[5;1H gpt-4o              ○ Plan ● Act (Tab)");
            }
            closed.push_str(&format!("\x1b[{row};{end}H\x1b[?25h\x1b[?2026l"));
            assert_settles_after_redraw(&mut replay, id, closed.as_bytes());
        }
    }
}

#[test]
fn continue_erases_the_wrapped_file_picker_before_enter() {
    let mut replay = ready("continue", 40, false);
    draws(&mut replay, &interrupted("continue"));
    let id = reserve(&mut replay, "ask @bob");
    let edge = "─".repeat(38);
    let footer = "                        ◉ Continue CLI";
    let open = format!(
        "╭{edge}╮\n│ ● ask @bob{CARET}{:26}│\n╰{edge}╯\n    @bob.md\n\n  ↑/↓ to navigate, Enter to select,\n  Tab to complete, Ctrl+r to refresh\n  list\n\n{footer}",
        ""
    );
    draws(&mut replay, &frame("continue", &open, (11, 1)));
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(false)
    );

    // Ink erases upward from its parked cursor and repaints the whole box.
    let erase = "\x1b[2K\x1b[1A".repeat(10);
    let closed = format!(
        "{erase}\x1b[2K\x1b[G╭{edge}╮\r\n│ ● ask @bob {CARET}{:25}│\r\n╰{edge}╯\r\n{footer}\r\n",
        ""
    );
    assert_settles_after_redraw(&mut replay, id, closed.as_bytes());
}

#[test]
fn whitespace_inside_a_paste_label_is_significant() {
    // Command Code repaints the input row seven rows above its parked
    // cursor. The inverse blank is outside the muted label.
    let redraw = |gap: &str| {
        format!(
            "\x1b[?2026h\x1b[7A\r\x1b[2K❯ \x1b[38;2;138;148;168m[xxxxxxxxxx…{gap}+1L]\x1b[39m{CARET}\r\n\x1b[1B\x1b[1B\x1b[2K\r\n\x1b[3B\x1b[?2026l"
        )
    };
    for cancel in [false, true] {
        let mut replay = ready("command-code", 40, false);
        let empty = command_code_frame(
            "\x1b[7mA\x1b[27;38;2;138;148;168msk your question...\x1b[0m",
            "  fixture/model-a · v1.100.3\n  ? for shortcuts",
        );
        draws(&mut replay, &empty);
        let id = reserve(&mut replay, &"x".repeat(301));
        draws(&mut replay, redraw("  ").as_bytes());
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(false)
        );
        if cancel {
            replay.record_controller_key_input();
            draws(&mut replay, redraw(" ").as_bytes());
            assert_eq!(replay.deferred_enter(id, Instant::now() + SETTLE), None);
        } else {
            // Only the complete matching redraw starts a new settle period.
            let update = redraw(" ");
            let (partial, rest) = update.split_at(update.find("+1L]").unwrap());
            draws(&mut replay, partial.as_bytes());
            assert_eq!(
                replay.deferred_enter(id, Instant::now() + SETTLE),
                Some(false)
            );
            assert_settles_after_redraw(&mut replay, id, rest.as_bytes());
        }
    }
}

#[test]
fn a_persistent_mismatch_expires_without_submitting_a_later_match() {
    let mut replay = ready("command-code", 40, false);
    draws(&mut replay, &interrupted("command-code"));
    let id = reserve(&mut replay, &"x".repeat(301));
    draws(
        &mut replay,
        &command_code_frame(&format!("[xxxxxxxxxx…  +1L]{CARET}"), ""),
    );
    let deadline = id + 3 * super::super::left_message::LEFT_MESSAGE_SETTLE;
    assert_eq!(
        replay.deferred_enter(id, deadline - Duration::from_millis(1)),
        Some(false)
    );
    assert_eq!(replay.deferred_enter(id, deadline), None);
    draws(
        &mut replay,
        &command_code_frame(&format!("[xxxxxxxxxx… +1L]{CARET}"), ""),
    );
    assert_eq!(replay.deferred_enter(id, deadline + SETTLE), None);
}

#[test]
fn an_unreadable_sender_editor_is_not_a_persons_draft() {
    for provider in PROVIDERS {
        let mut replay = ready(provider, 40, false);
        draws(&mut replay, b"starting");
        assert!(replay.sender_editor_pending());
        assert!(replay.input_reserved_within(DraftGuardScope::Whole));
        assert!(!replay.input_reserved_for_person());
        draws(&mut replay, &recorded(provider, 40, true));
        assert!(!replay.sender_editor_pending());
        assert!(!replay.input_reserved_within(DraftGuardScope::Whole));
    }
}

#[test]
fn a_newly_identified_agent_replaces_the_launch_editor_for_guarded_sends() {
    for launch in [
        AgentProvider::Cline,
        AgentProvider::Continue,
        AgentProvider::CommandCode,
        AgentProvider::Hermes,
        AgentProvider::Goose,
    ] {
        // A conversation identity can outlive the program that reported it.
        let mut replay = ready(launch.as_str(), 40, false);
        replay.observe_provider_start(Some(launch), None);
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::exited())
            .unwrap();
        replay
            .observe_agent_identity(AgentIdentityObservation::process_inspection(None))
            .unwrap();
        draws(&mut replay, b"$ ");
        assert!(replay.sender_editor_pending());

        replay
            .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
                AgentProvider::Claude,
            )))
            .unwrap();
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProcessLifecycle,
            ))
            .unwrap();
        assert!(replay.sender_editor().is_none(), "{launch:?}");
        assert!(!replay.input_reserved_within(DraftGuardScope::Whole));
        assert!(replay.deferred_paste("hello").is_none());
    }
}

#[test]
fn a_replacement_with_a_guarded_editor_must_show_its_own_empty_frame() {
    let mut replay = ready("cline", 40, false);
    replay.observe_provider_start(Some(AgentProvider::Cline), None);
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::CommandCode,
        )))
        .unwrap();
    draws(&mut replay, &recorded("cline", 40, true));
    assert!(replay.sender_editor_pending());
    draws(&mut replay, &recorded("command-code", 40, true));
    assert!(replay.deferred_paste_ready());
    assert!(!replay.input_reserved_within(DraftGuardScope::Whole));
}

#[test]
fn an_empty_editor_for_another_provider_cannot_admit_the_launch_message() {
    let mut replay = ready("cline", 40, false);
    replay.observe_provider_start(Some(AgentProvider::CommandCode), None);
    draws(&mut replay, &recorded("cline", 40, true));
    assert!(replay.at_empty_paste_editor());
    assert!(replay.sender_editor_pending());
    assert!(!replay.deferred_paste_ready());
}

#[test]
fn continue_still_requires_a_live_cursor_and_a_closed_menu() {
    let edge = "─".repeat(38);
    let mut replay = ready("continue", 40, false);
    draws(&mut replay, &interrupted("continue"));
    let id = reserve(&mut replay, "/cle");
    for (cursor, menu, accepted) in [
        (" ", "", false),
        (
            CARET,
            "    /clear\n  ↑/↓ to navigate, Enter to select\n",
            false,
        ),
        (CARET, "", true),
    ] {
        let rows = format!(
            "╭{edge}╮\n│ ● {:34}{cursor}│\n╰{edge}╯\n{menu} ◉ Continue CLI",
            "/cle"
        );
        draws(
            &mut replay,
            &frame("continue", &rows, (rows.lines().count() + 1, 1)),
        );
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + SETTLE) == Some(true),
            accepted
        );
    }
}

#[test]
fn command_code_never_submits_a_choice_below_a_matching_draft() {
    for (text, picker) in [
        (
            "review @",
            " Files: project\n src/\n ↑↓ navigate · Enter to select",
        ),
        (
            "/cle",
            " /clear (new)   Start a new session\n /goal          Set an objective",
        ),
    ] {
        let mut replay = ready("command-code", 40, false);
        draws(&mut replay, &interrupted("command-code"));
        let id = reserve(&mut replay, text);
        draws(
            &mut replay,
            &command_code_frame(&format!("{text} {CARET}"), picker),
        );
        assert_ne!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true)
        );
        draws(&mut replay, &command_code_frame(text, ""));
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true)
        );
    }
}

#[test]
fn cline_mention_survives_a_line_break_until_a_literal_space() {
    let bar = "─".repeat(40);
    let rows = format!("{bar}\n❯ @src/app.py\n  고쳐줘\n{bar}\n ○ Plan ● Act");
    for (column, accepted) in [(9, false), (10, true)] {
        let mut replay = ready("cline", 40, false);
        draws(&mut replay, &interrupted("cline"));
        let id = reserve(&mut replay, "@src/app.py\n고쳐줘");
        draws(&mut replay, &frame("cline", &rows, (3, column)));
        assert_eq!(
            replay.deferred_enter(id, Instant::now() + SETTLE) == Some(true),
            accepted
        );
    }
}

#[test]
fn command_code_can_lose_the_inverse_cursor_at_any_wrap() {
    for width in [40u16, 80, 100] {
        let bar = "─".repeat(width.into());
        let empty = frame(
            "command-code",
            &format!("{bar}\n❯ \x1b[7mA\x1b[27;2msk\x1b[0m\n{bar}"),
            (5, 1),
        );
        for len in 60..=300 {
            let mut replay = ready("command-code", width, false);
            let text = "x".repeat(len);
            draws(&mut replay, &empty);
            let id = reserve(&mut replay, &text);
            // Ink can drop the entire inverse span, leaving just the
            // marker, wrapped text and a blank line above the lower rule.
            let padded = format!("  {text}");
            let body = padded
                .as_bytes()
                .chunks(width.into())
                .map(|chunk| std::str::from_utf8(chunk).unwrap())
                .collect::<Vec<_>>()
                .join("\n");
            let rows = format!("{bar}\n❯ {}\n\n{bar}", &body[2..]);
            draws(
                &mut replay,
                &frame("command-code", &rows, (rows.lines().count() + 2, 1)),
            );
            assert_eq!(
                replay.deferred_enter(id, Instant::now() + SETTLE),
                Some(true),
                "{len} characters at {width} columns"
            );
            replay.record_controller_key_input();
            assert_eq!(replay.deferred_enter(id, Instant::now() + SETTLE), None);
        }
    }
}

#[test]
fn a_long_word_needs_every_glyph_even_when_ink_loses_the_cursor() {
    let bar = "─".repeat(40);
    let text = format!("See src/{}", "a".repeat(96));
    let mut replay = ready("cline", 40, false);
    draws(&mut replay, &interrupted("cline"));
    let id = reserve(&mut replay, &text);
    // OpenTUI can omit a glyph at each hard break of an unbroken word.
    let clipped = format!(
        "{bar}\n❯ See src/\n  {}\n  {}\n  {}\n{bar}",
        "a".repeat(38),
        "a".repeat(38),
        "a".repeat(18)
    );
    draws(&mut replay, &frame("cline", &clipped, (5, 21)));
    assert_ne!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );

    let mut replay = ready("command-code", 40, false);
    draws(&mut replay, &interrupted("command-code"));
    let id = reserve(&mut replay, &text);
    let wrapped = format!(
        "See\n  src/{}\n{}\n{}\n",
        "a".repeat(34),
        "a".repeat(40),
        "a".repeat(22)
    );
    for wrong in [wrapped.replacen('a', "", 1), format!("{wrapped}x")] {
        let mut replay = ready("command-code", 40, false);
        draws(&mut replay, &interrupted("command-code"));
        let id = reserve(&mut replay, &text);
        draws(&mut replay, &command_code_frame(&wrong, ""));
        assert_ne!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true)
        );
    }
    draws(&mut replay, &command_code_frame(&wrapped, ""));
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
    draws(
        &mut replay,
        &command_code_frame(&format!("{wrapped}   {CARET}"), ""),
    );
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
}

// Neither another copy of an unseen paste nor a person's keys are
// necessarily visible in the final rows. An occupied editor clearing
// does account for the previous paste, even after the writer timed out.
fn assert_clipped_paste_guards(
    provider: &str,
    width: u16,
    height: u16,
    empty: &[u8],
    text: &str,
    tail: &[u8],
) {
    let start = || {
        let mut replay = ready_in_pane(provider, width, height, false);
        draws(&mut replay, empty);
        let id = reserve(&mut replay, text);
        (replay, id)
    };

    let (mut replay, id) = start();
    draws(&mut replay, tail);
    draws(&mut replay, b"\x1b[H\x1b[2J");
    for key in ["a", "b"] {
        replay.record_controller_key_input();
        super::line_steps::types(&mut replay, key);
    }
    draws(&mut replay, tail);
    assert!(replay.has_unsubmitted_controller_draft());
    assert_ne!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );

    for appeared in [false, true] {
        let (mut replay, first) = start();
        let expired = first + Duration::from_secs(10);
        assert_eq!(replay.deferred_enter(first, expired), None);
        replay.settle_sent_message(expired);
        if appeared {
            draws(&mut replay, tail);
        }
        draws(&mut replay, empty);
        let next = reserve(&mut replay, text);
        draws(&mut replay, tail);
        assert_eq!(
            replay.deferred_enter(next, Instant::now() + SETTLE),
            Some(appeared)
        );
    }
}

// Cline 3.0.77 keeps the chevron and both rules around the last five
// rows. At the pane edge the last column of a hard wrap is off screen.
#[test]
fn cline_needs_the_whole_five_row_tail_and_its_end_cursor() {
    for (width, height, size, margin, wrap) in [(80, 24, 1600, 6, 67), (40, 15, 700, 0, 39)] {
        let rule = format!("{}{}", " ".repeat(margin), "─".repeat(wrap + 1));
        let marker = format!("{}❯ ", " ".repeat(margin));
        let empty = frame(
            "cline",
            &format!("{rule}\n{marker}\n{rule}"),
            (2, margin + 3),
        );
        for text in [tall_text(size), "x".repeat(size)] {
            let rows = text
                .as_bytes()
                .chunks(wrap)
                .map(|bytes| {
                    let visible = bytes.len().min(width as usize - margin - 2);
                    std::str::from_utf8(&bytes[..visible]).unwrap()
                })
                .collect::<Vec<_>>();
            let col = margin + 3 + rows.last().unwrap().len();
            let draw = |rows: &[&str], col| {
                let body = rows.join(&format!("\n{}", " ".repeat(margin + 2)));
                frame(
                    "cline",
                    &format!("{rule}\n{marker}{body}\n{rule}"),
                    (rows.len() + 1, col),
                )
            };
            let tail = &rows[rows.len() - 5..];
            let mut replay = ready_in_pane("cline", width, height, false);
            draws(&mut replay, &empty);
            let id = reserve(&mut replay, &text);
            for wrong in [
                draw(&tail[1..], col),
                draw(tail, col - 1),
                draw(&tail[..4], col),
                draw(&rows[..5], col),
            ] {
                draws(&mut replay, &wrong);
                assert_ne!(
                    replay.deferred_enter(id, Instant::now() + SETTLE),
                    Some(true)
                );
            }
            if col < usize::from(width) {
                draws(&mut replay, &draw(tail, col + 1));
                assert_ne!(
                    replay.deferred_enter(id, Instant::now() + SETTLE),
                    Some(true)
                );
            }
            let mut wrong = tail.to_vec();
            let hint = format!("\x1b[2m{}\x1b[22m", tail[0]);
            wrong[0] = &hint;
            draws(&mut replay, &draw(&wrong, col));
            assert_ne!(
                replay.deferred_enter(id, Instant::now() + SETTLE),
                Some(true)
            );
            wrong[0] = tail[0];
            let changed = format!("!{}", &tail[2][1..]);
            wrong[2] = &changed;
            draws(&mut replay, &draw(&wrong, col));
            assert_eq!(
                replay.deferred_enter(id, Instant::now() + SETTLE),
                Some(false)
            );
            assert_settles_after_redraw(&mut replay, id, &draw(tail, col));
            assert_clipped_paste_guards("cline", width, height, &empty, &text, &draw(tail, col));
            replay.record_controller_key_input();
            assert_eq!(replay.deferred_enter(id, Instant::now() + SETTLE), None);
        }
    }
}

// Continue 1.5.47: the top border and the bullet have scrolled away.
// 700 characters occupy 20 rows of 35 cells. The cursor is on row 21.
#[test]
fn continue_needs_bordered_rows_to_the_pane_edge_even_with_a_blank_cursor_row() {
    let text = tall_text(700);
    let mut replay = ready_in_pane("continue", 40, 15, false);
    let empty = interrupted("continue");
    draws(&mut replay, &empty);
    let id = reserve(&mut replay, &text);
    let visible = text.as_bytes()[700 - 11 * 35..]
        .chunks(35)
        .map(|row| format!("│   {}│", std::str::from_utf8(row).unwrap()))
        .collect::<Vec<_>>()
        .join("\n");
    let rows = format!(
        "{visible}\n│   {CARET}{}│\n╰{}╯\n                        ◉ Continue CLI",
        " ".repeat(34),
        "─".repeat(38)
    );
    let draw = |body: &str| frame("continue", body, (15, 1));
    for wrong in [
        rows.replacen('│', " ", 1),
        rows.replacen("abc", "ab!", 1),
        rows.replace(CARET, " "),
        rows.replace('╰', " "),
        rows.replace("◉ Continue CLI", "❯ Allow"),
        rows.replace(&format!("{CARET} "), &format!(" {CARET}")),
    ] {
        draws(&mut replay, &draw(&wrong));
        assert_ne!(
            replay.deferred_enter(id, Instant::now() + SETTLE),
            Some(true)
        );
    }
    let draft = draw(&rows);
    assert_clipped_paste_guards("continue", 40, 15, &empty, &text, &draft);
    draws(&mut replay, &draft);
    assert!(!replay.at_empty_paste_editor());
    draws(&mut replay, DIALOG.as_bytes());
    assert_ne!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
    assert_settles_after_redraw(&mut replay, id, &draft);
    replay
        .record_written_submit(
            SubmitWrite::Admitted,
            ProgramStatusRead::Settled,
            None,
            None,
        )
        .unwrap();
    assert_eq!(replay.deferred_enter(id, Instant::now() + SETTLE), None);
    draws(&mut replay, &empty);
    assert!(!replay.sent_message_untaken(Instant::now()));
    assert!(replay.deferred_paste_ready());
}

// A full row ends at the right border. Continue prints the separating
// space at the start of the next row instead of eliding it at the wrap.
#[test]
fn continue_preserves_the_word_after_a_full_row_at_the_top_of_the_pane() {
    let text = (0..=100)
        .map(|i| format!("path{i}"))
        .collect::<Vec<_>>()
        .join(" ")
        + " pz";
    assert_eq!(text.len(), 700);
    let body = (46..=96)
        .step_by(5)
        .map(|start| {
            let words = (start..start + 5)
                .map(|i| format!("path{i}"))
                .collect::<Vec<_>>()
                .join(" ");
            format!("│   {words:35}│")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let rows = format!(
        "{body}\n│    pz{CARET}{}│\n╰{}╯\n                        ◉ Continue CLI",
        " ".repeat(31),
        "─".repeat(38)
    );
    let mut replay = ready_in_pane("continue", 40, 15, false);
    draws(&mut replay, &interrupted("continue"));
    let id = reserve(&mut replay, &text);
    let draw = |s: &str| frame("continue", s, (15, 1));
    draws(&mut replay, &draw(&rows.replacen("path46", "path16", 1)));
    assert_ne!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
    assert_settles_after_redraw(&mut replay, id, &draw(&rows));
}
