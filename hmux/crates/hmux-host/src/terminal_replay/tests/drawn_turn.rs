//! Replay the recorded status rows against their actual editors. The text
//! excerpts omit OpenTUI's palette and Ink's faint and inverse spans.
use super::super::turn_rows::tests::{Frame, frames};
use super::*;
use AgentProvider::{Cline, CommandCode, Continue};
use AgentRuntimeActivity::{Waiting, Working};

fn session(provider: AgentProvider, case: &str) -> TerminalReplay {
    let mut replay = TerminalReplay::new(
        fence(),
        if case == "short" { 12 } else { 24 },
        Frame::case_width(case),
        TerminalReplayLimits::default(),
    )
    .unwrap();
    replay.observe_provider_start(Some(provider), None);
    replay.observe_direct_agent_launch();
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(provider)))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay
}

fn screen(provider: AgentProvider, frame: &Frame) -> String {
    let width = usize::from(frame.width());
    let border = "─".repeat(width);
    let top = frame.rows.len();
    let mut rows = frame.rows.join("\r\n");
    if provider == Cline && frame.observation == "error" {
        rows = rows.replace(" * Error:", " \x1b[38;5;203m* Error:\x1b[0m");
    }
    let (modes, editor, position) = match provider {
        Cline => {
            let (input, col) = if frame.case == "draft-long" && top == 14 {
                // Five visible rows of a 100-word draft, clipped at the top.
                let wrapped = format!("{}\r\n  ", "text ".repeat(15));
                (wrapped.repeat(4) + &"text ".repeat(10), 53)
            } else if let Some(draft) = frame.draft {
                (draft.to_owned(), draft.len() + 3)
            } else {
                ("\x1b[90mAsk anything...\x1b[0m".to_owned(), 3)
            };
            let cursor = top + 1 + input.lines().count();
            (
                "\x1b[?1049h\x1b[?25h\x1b[?2004h",
                format!(
                    "{border}\r\n❯ {input}\r\n{border}\r\n gpt-4o ██████ (10) $0.00  ○ Plan ● Act (Tab)\r\n project\r\n ▶▶ Auto-approve all enabled (Shift+Tab)"
                ),
                (cursor, col),
            )
        }
        Continue => {
            let rule = "─".repeat(width - 2);
            let mut editor = format!("╭{rule}╮\r\n");
            let hints: &[&str] = match width {
                60 => &[
                    "● ▋Ask anything, @ for context, / for slash commands, !",
                    "  for shell mode",
                ],
                72 => &[
                    "● ▋Ask anything, @ for context, / for slash commands, ! for shell",
                    "  mode",
                ],
                _ => &["● ▋Ask anything, @ for context, / for slash commands, ! for shell mode"],
            };
            if let Some(draft) = frame.draft {
                editor.push_str(&format!(
                    "│ ● {draft}\x1b[7m \x1b[0m{}│\r\n",
                    " ".repeat(width - draft.len() - 6)
                ));
            } else {
                for hint in hints {
                    editor.push_str(&format!(
                        "│ \x1b[90m{hint:<pad$}\x1b[0m│\r\n",
                        pad = width - 3
                    ));
                }
            }
            editor.push_str(&format!(
                "╰{rule}╯\r\n{:>pad$}",
                "◉ Continue CLI",
                pad = width - 2
            ));
            let cursor = top + editor.lines().count() + 1;
            ("\x1b[?25l\x1b[?2004l", editor, (cursor, 1))
        }
        CommandCode => {
            let (input, shortcuts) = if let Some(draft) = frame.draft {
                (format!("{draft}\x1b[7m "), "")
            } else {
                (
                    "\x1b[7mA\x1b[27;90msk your question...".to_owned(),
                    "  ? for shortcuts · taste off (byok)",
                )
            };
            let permission = if frame.case == "compact" {
                "  » permission bypass on [shift+tab]\r\n"
            } else {
                ""
            };
            (
                "\x1b[?25l\x1b[?2004h",
                format!(
                    "{border}\r\n❯ {input}\x1b[0m\r\n{border}\r\n  fixture/model-a · v1.100.3\r\n{permission}{shortcuts}"
                ),
                (top + 9 + permission.lines().count(), 1),
            )
        }
        _ => unreachable!(),
    };
    format!(
        "{modes}\x1b[H\x1b[2J{rows}\r\n{editor}\x1b[{};{}H",
        position.0, position.1
    )
}

fn submit(replay: &mut TerminalReplay) {
    replay
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
}

fn replay_case(provider: AgentProvider, case: &str) {
    let mut replay = session(provider, case);
    let launch = case == "resume" || case == "background";
    if !launch {
        submit(&mut replay);
    }
    let start = Instant::now();
    let mut now = start;
    let mut read = false;
    let mut queued = false;
    for frame in frames(provider).filter(|f| f.case == case) {
        now = start + Duration::from_millis(frame.ms);
        if read {
            let before = frame
                .event
                .map_or(now, |(_, ms)| start + Duration::from_millis(ms));
            replay.expire_agent_runtime_state(before).unwrap();
            let current = replay.agent_runtime_state().unwrap();
            assert_eq!(
                current.activity, Working,
                "{provider:?} {case} before {}",
                frame.ms
            );
            assert_eq!(current.turn_completed_count, 0);
        }
        if case == "queue"
            && read
            && frame.observation == "work"
            && frame.rows.iter().any(|line| line.contains("second"))
            && !queued
        {
            submit(&mut replay);
            queued = true;
        }
        let mut paint = screen(provider, &frame);
        if let Some((event, at)) = frame.event {
            let key = match event {
                "ctrl-c" => InterruptKey::ControlC,
                "escape" => InterruptKey::Escape,
                _ => panic!("{event}"),
            };
            let pressed = start + Duration::from_millis(at);
            if case.starts_with("key-draft") {
                replay
                    .ingest_output_at(b"\x1b[?2026h\x1b[2J", pressed)
                    .unwrap();
                paint.push_str("\x1b[?2026l");
            }
            replay
                .record_controller_interrupt_key_at(key, pressed)
                .unwrap();
            assert!(!replay.has_interrupt_request());
        }
        replay.ingest_output_at(paint.as_bytes(), now).unwrap();
        if case == "draft-long" && read {
            assert_eq!(replay.program_status.turn_state(), None);
        }
        replay.expire_agent_runtime_state(now).unwrap();
        read = true;
    }
    assert!(read);
    assert_eq!(queued, case == "queue");
    let clipped = provider == Cline && matches!(case, "scroll" | "draft-long");
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(2))
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        state.activity,
        if clipped { Working } else { Waiting },
        "{provider:?} {case}"
    );
    assert_eq!(
        state.attention,
        if case.starts_with("error") {
            AgentRuntimeAttention::Error
        } else {
            AgentRuntimeAttention::None
        }
    );
    let cancelled = matches!(case, "cancel" | "key-draft-esc")
        || (provider == CommandCode && case.ends_with("-ctrl"));
    let completed = !clipped && !case.starts_with("error") && !cancelled && case != "resume";
    assert_eq!(
        state.turn_completed_count,
        u64::from(completed),
        "{provider:?} {case}"
    );
    assert_eq!(
        state.source,
        if launch {
            AgentRuntimeStateSource::ProcessLifecycle
        } else {
            AgentRuntimeStateSource::ControllerInput
        }
    );
    assert!(state.program_status.is_none());
    assert!(!replay.is_stop_boundary());
    assert_eq!(replay.semantic_idle_ms_at(now), None);
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(50))
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, Waiting);
    assert_eq!(state.turn_completed_count, u64::from(completed));
}

#[test]
fn only_finished_answers_reach_the_parent_once() {
    for case in ["width-50", "width-61", "width-72"] {
        replay_case(CommandCode, case);
    }
    replay_case(Cline, "draft-long");
    replay_case(CommandCode, "error-fast");
    replay_case(CommandCode, "error-narrow");
    for provider in [Cline, Continue, CommandCode] {
        for case in [
            "plain",
            "compact",
            "fast",
            "three",
            "quiet",
            "background",
            "cancel",
            "error",
            "retry",
            "queue",
            "resume",
            "narrow",
            "short",
            "scroll",
            "quote",
            "echo",
            "fake",
            "next",
        ] {
            replay_case(provider, case);
        }
    }
}

#[test]
fn silence_and_a_question_do_not_end_a_drawn_turn() {
    for (provider, dialog) in [
        (Cline, include_str!("recorded/cline-dialogs.txt")),
        (Continue, include_str!("recorded/continue-dialogs.txt")),
        (
            CommandCode,
            include_str!("recorded/command-code-dialogs.txt"),
        ),
    ] {
        let mut replay = session(provider, "quiet");
        submit(&mut replay);
        let now = Instant::now();
        let mut quiet = frames(provider).filter(|f| f.case == "quiet");
        let work = screen(provider, &quiet.nth(1).unwrap());
        replay.ingest_output_at(work.as_bytes(), now).unwrap();
        let later = now + Duration::from_secs(45);
        replay.expire_agent_runtime_state(later).unwrap();
        assert_eq!(replay.agent_runtime_state().unwrap().activity, Working);
        let (index, bottom) = match provider {
            Cline => (2, 0),
            Continue => (2, 1),
            _ => (4, 2),
        };
        let question = dialog.split("\n---\n").nth(index).unwrap().trim_end();
        let start = 25 - bottom - question.lines().count();
        let cursor = if provider == Cline { "4;3" } else { "24;1" };
        let frame = format!(
            "\x1b[?25l\x1b[2J\x1b[{start};1H{}\x1b[{cursor}H",
            question.replace('\n', "\r\n")
        );
        replay.ingest_output_at(frame.as_bytes(), later).unwrap();
        replay
            .expire_agent_runtime_state(later + Duration::from_secs(45))
            .unwrap();
        assert!(replay.terminal_dialog_open(), "{provider:?}");
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            0
        );
        let end = later + Duration::from_secs(46);
        replay.ingest_output_at(work.as_bytes(), end).unwrap();
        replay
            .ingest_output_at(screen(provider, &quiet.last().unwrap()).as_bytes(), end)
            .unwrap();
        replay
            .expire_agent_runtime_state(end + Duration::from_secs(2))
            .unwrap();
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            1
        );
    }
}

#[test]
fn a_finished_answer_beside_a_draft_and_the_submitted_draft_count_separately() {
    for provider in [Cline, Continue, CommandCode] {
        let mut replay = session(provider, "draft");
        let mut now = Instant::now();
        for (case, count) in [("draft", 1), ("plain", 2)] {
            submit(&mut replay);
            let mut typed = false;
            for frame in frames(provider).filter(|frame| frame.case == case) {
                if let Some(draft) = frame.draft
                    && !typed
                {
                    replay
                        .record_controller_draft_edit(
                            ControllerDraftEdit::inserted(draft),
                            ProgramStatusRead::Settled,
                        )
                        .unwrap();
                    typed = true;
                }
                replay
                    .ingest_output_at(screen(provider, &frame).as_bytes(), now)
                    .unwrap();
                assert!(replay.controller_rest(now).is_some(), "{provider:?} {case}");
            }
            now += Duration::from_secs(2);
            replay.expire_agent_runtime_state(now).unwrap();
            let state = replay.agent_runtime_state().unwrap();
            assert_eq!(state.activity, Waiting, "{provider:?} {case}");
            assert_eq!(state.turn_completed_count, count);
            assert_eq!(replay.has_unsubmitted_controller_draft(), case == "draft");
        }
    }
}

#[test]
fn an_unrecognized_screen_falls_back_to_thirty_seconds_from_the_last_work_row() {
    for provider in [Cline, Continue, CommandCode] {
        for missing in ["unknown", "pager", "split", "resize"] {
            let mut replay = session(provider, "plain");
            submit(&mut replay);
            let mut frame = frames(provider).next().unwrap();
            let work = screen(provider, &frame);
            let start = Instant::now();
            replay.ingest_output_at(work.as_bytes(), start).unwrap();
            let last = start + Duration::from_secs(20);
            replay.ingest_output_at(work.as_bytes(), last).unwrap();
            assert!(replay.controller_rest(last).is_some());
            let row = frame.rows.iter_mut().rev().find(|r| !r.is_empty()).unwrap();
            *row = "new status format";
            let unknown = screen(provider, &frame);
            let bytes = match missing {
                "unknown" => unknown.as_bytes(),
                "pager" => b"\x1b[2J\x1b[H(END)".as_slice(),
                "split" => b"\x1b[?2026h\x1b[2J".as_slice(),
                _ => {
                    replay.resize(30, 72).unwrap();
                    b"".as_slice()
                }
            };
            for delay in [0, 300, 700] {
                if !bytes.is_empty() {
                    replay
                        .ingest_output_at(bytes, last + Duration::from_millis(delay))
                        .unwrap();
                }
            }
            let expired = last + Duration::from_secs(1);
            replay.expire_agent_runtime_state(expired).unwrap();
            assert!(
                replay.controller_rest(expired).is_none(),
                "{provider:?} {missing}"
            );
            let due = last + Duration::from_secs(30);
            replay
                .expire_agent_runtime_state(due - Duration::from_millis(1))
                .unwrap();
            assert_eq!(replay.agent_runtime_state().unwrap().activity, Working);
            replay.expire_agent_runtime_state(due).unwrap();
            let state = replay.agent_runtime_state().unwrap();
            assert_eq!(state.activity, Waiting);
            assert_eq!(state.turn_completed_count, 0);
        }
    }
}

#[test]
fn resize_during_rest_requires_a_complete_repaint_and_a_fresh_rest() {
    for provider in [Cline, Continue, CommandCode] {
        let mut replay = session(provider, "resize");
        submit(&mut replay);
        let mut paints = frames(provider).filter(|f| f.case == "resize");
        let now = Instant::now();
        for frame in paints.by_ref().take(2) {
            let paint = screen(provider, &frame).replace("v1.100.3", "v9.0.0");
            replay.ingest_output_at(paint.as_bytes(), now).unwrap();
        }
        let old = replay.program_rest_deadline(now).unwrap();
        let end = paints.next().unwrap();
        let ("resize", at) = end.event.unwrap() else {
            panic!("missing resize")
        };
        replay.resize(24, end.width()).unwrap();
        assert!(replay.program_rest_deadline(now).is_none());
        let repainted = now + Duration::from_millis(end.ms - at);
        replay
            .ingest_output_at(screen(provider, &end).as_bytes(), repainted)
            .unwrap();
        replay.expire_agent_runtime_state(old).unwrap();
        assert_eq!(replay.agent_runtime_state().unwrap().activity, Working);
        replay
            .expire_agent_runtime_state(repainted + Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            1
        );
    }
}

#[test]
fn a_height_resize_without_output_keeps_a_still_visible_finish() {
    for provider in [Continue, CommandCode] {
        let mut replay = session(provider, "resize");
        submit(&mut replay);
        let now = Instant::now();
        for frame in frames(provider).filter(|f| f.case == "resize").take(2) {
            replay
                .ingest_output_at(screen(provider, &frame).as_bytes(), now)
                .unwrap();
        }
        let old = replay.program_rest_deadline(now).unwrap();
        replay.resize(30, 80).unwrap();
        assert!(replay.program_rest_deadline(now).is_none());
        replay
            .expire_agent_runtime_state(now + Duration::from_millis(500))
            .unwrap();
        replay.expire_agent_runtime_state(old).unwrap();
        assert_eq!(replay.agent_runtime_state().unwrap().activity, Working);
        for seconds in [2, 5] {
            replay
                .expire_agent_runtime_state(now + Duration::from_secs(seconds))
                .unwrap();
            let state = replay.agent_runtime_state().unwrap();
            assert_eq!(state.activity, Waiting, "{provider:?}");
            assert_eq!(state.turn_completed_count, 1);
        }
    }
}

#[test]
fn escape_at_a_command_code_approval_cancels_the_turn() {
    let mut replay = session(CommandCode, "approval-escape");
    submit(&mut replay);
    let start = Instant::now();
    let mut paints = frames(CommandCode).filter(|f| f.case == "approval-escape");
    let work = paints.next().unwrap();
    let at = |ms| start + Duration::from_millis(ms);
    replay
        .ingest_output_at(screen(CommandCode, &work).as_bytes(), at(work.ms))
        .unwrap();
    let dialog = include_str!("recorded/command-code-dialogs.txt")
        .split("\n---\n")
        .next()
        .unwrap()
        .replace('\n', "\r\n");
    let approval = format!("\x1b[2J\x1b[11;1H{dialog}\x1b[24;1H");
    replay
        .ingest_output_at(approval.as_bytes(), at(4043))
        .unwrap();
    assert!(replay.terminal_dialog_open());
    let mut now = start;
    for frame in paints {
        if let Some(("escape", ms)) = frame.event {
            replay
                .record_controller_interrupt_key_at(InterruptKey::Escape, at(ms))
                .unwrap();
            assert!(!replay.has_interrupt_request());
        }
        now = at(frame.ms);
        replay
            .ingest_output_at(screen(CommandCode, &frame).as_bytes(), now)
            .unwrap();
    }
    for seconds in [2, 45] {
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(seconds))
            .unwrap();
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.activity, Waiting);
        assert_eq!(state.turn_completed_count, 0);
    }
}

#[test]
fn only_cancel_keys_that_stop_work_suppress_completion() {
    for provider in [Cline, Continue, CommandCode] {
        replay_case(provider, "key-draft-esc");
        replay_case(provider, "key-draft-ctrl");
    }
    replay_case(CommandCode, "key-ctrl");
    replay_case(Cline, "picker");
}

#[test]
fn only_a_matching_launch_without_reports_can_use_the_screen() {
    for provider in [Cline, Continue, CommandCode] {
        let work = screen(provider, &frames(provider).next().unwrap());
        for other in [None, Some(AgentProvider::Goose)] {
            let mut replay = session(provider, "plain");
            replay.observe_provider_start(other, None);
            replay.ingest_output(work.as_bytes()).unwrap();
            assert_eq!(replay.agent_runtime_state().unwrap().activity, Waiting);
        }
        let mut replay = session(provider, "plain");
        replay
            .ingest_output(b"\x1b]7501;app=other:state=idle\x07")
            .unwrap();
        replay.ingest_output(work.as_bytes()).unwrap();
        assert_eq!(replay.agent_runtime_state().unwrap().activity, Waiting);

        let mut replay = session(provider, "plain");
        replay.ingest_output(work.as_bytes()).unwrap();
        assert_eq!(replay.agent_runtime_state().unwrap().activity, Working);
        let mut report = state_report(Working, AgentRuntimeAttention::None, false);
        report.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
        replay.apply_agent_state_report(report).unwrap();
        let end = frames(provider).find(|f| f.observation == "done").unwrap();
        replay
            .ingest_output(screen(provider, &end).as_bytes())
            .unwrap();
        replay
            .expire_agent_runtime_state(Instant::now() + Duration::from_secs(50))
            .unwrap();
        assert_eq!(replay.agent_runtime_state().unwrap().activity, Working);
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            0
        );
    }
}

#[test]
fn a_repaint_invalidates_rest_and_the_same_answer_never_counts_again() {
    let provider = CommandCode;
    let mut replay = session(provider, "plain");
    let work = screen(provider, &frames(provider).next().unwrap())
        .replace(
            "  ? for shortcuts",
            "  » permission bypass on [shift+tab]\r\n  ? for shortcuts",
        )
        .replace("[24;1H", "[25;1H");
    replay.resize(40, 80).unwrap();
    let end = frames(provider).find(|f| f.observation == "done").unwrap();
    let done = screen(provider, &end);
    let now = Instant::now();
    replay.ingest_output_at(work.as_bytes(), now).unwrap();
    replay.ingest_output_at(done.as_bytes(), now).unwrap();
    // A key pressed after the finish should not cancel the answer.
    replay.record_controller_interrupt_request().unwrap();
    let due = replay.program_rest_deadline(now).unwrap();
    replay
        .ingest_output_at(b"\x1b[?2026h\x1b[2J", due - Duration::from_millis(1))
        .unwrap();
    replay.expire_agent_runtime_state(due).unwrap();
    assert_eq!(replay.agent_runtime_state().unwrap().activity, Working);
    replay
        .ingest_output_at(format!("{done}\x1b[?2026l").as_bytes(), due)
        .unwrap();
    let end = replay.program_rest_deadline(due).unwrap();
    assert!(end > due);
    replay.expire_agent_runtime_state(end).unwrap();
    replay.ingest_output_at(done.as_bytes(), end).unwrap();
    replay
        .expire_agent_runtime_state(end + Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
    submit(&mut replay);
    replay.ingest_output_at(done.as_bytes(), end).unwrap();
    replay
        .expire_agent_runtime_state(end + Duration::from_secs(2))
        .unwrap();
    assert_eq!(replay.agent_runtime_state().unwrap().activity, Working);
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
}

#[test]
fn quiet_drawn_turn_ignores_the_clock_but_counts_command_output() {
    for provider in [Cline, CommandCode, Continue] {
        let mut replay = session(provider, "quiet");
        submit(&mut replay);
        let mut quiet = frames(provider).filter(|f| f.case == "quiet").skip(1);
        let first = screen(provider, &quiet.next().unwrap());
        let repaint = screen(provider, &quiet.next().unwrap());
        let result = screen(provider, &quiet.next().unwrap());
        let start = Instant::now();
        for seconds in (0..=3608).step_by(4) {
            let now = start + Duration::from_secs(seconds);
            let paint = match seconds {
                0 | 3604 => Some(&first),
                1800 => Some(&repaint),
                3608 => Some(&result),
                _ => None,
            };
            if let Some(text) = paint {
                replay.ingest_output_at(text.as_bytes(), now).unwrap();
            }
            super::agent_progress::sample(&mut replay, now, 0, 3);
            replay.expire_agent_runtime_state(now).unwrap();
            let state = replay.agent_runtime_state().unwrap();
            assert_eq!(state.activity, Working);
            assert_eq!(
                state.quiet_since_unix_ms.is_some(),
                matches!(seconds, 3600 | 3604),
                "{provider:?} {seconds}"
            );
        }
    }
}
