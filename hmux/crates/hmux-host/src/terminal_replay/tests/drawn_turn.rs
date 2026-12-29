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
        if case.ends_with("narrow") { 60 } else { 80 },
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
        Cline => (
            "\x1b[?1049h\x1b[?25h\x1b[?2004h",
            format!(
                "{border}\r\n❯ \x1b[90mAsk anything...\x1b[0m\r\n{border}\r\n gpt-4o ██████ (10) $0.00  ○ Plan ● Act (Tab)\r\n project\r\n ▶▶ Auto-approve all enabled (Shift+Tab)"
            ),
            (top + 2, 3),
        ),
        Continue => {
            let rule = "─".repeat(width - 2);
            let mut editor = format!("╭{rule}╮\r\n");
            let hints: &[&str] = if width == 60 {
                &[
                    "● ▋Ask anything, @ for context, / for slash commands, !",
                    "  for shell mode",
                ]
            } else {
                &["● ▋Ask anything, @ for context, / for slash commands, ! for shell mode"]
            };
            for hint in hints {
                editor.push_str(&format!(
                    "│ \x1b[90m{hint:<pad$}\x1b[0m│\r\n",
                    pad = width - 3
                ));
            }
            editor.push_str(&format!(
                "╰{rule}╯\r\n{:>pad$}",
                "◉ Continue CLI",
                pad = width - 2
            ));
            ("\x1b[?25l\x1b[?2004l", editor, (top + hints.len() + 4, 1))
        }
        CommandCode => (
            "\x1b[?25l\x1b[?2004h",
            format!(
                "{border}\r\n❯ \x1b[7mA\x1b[27;90msk your question...\x1b[0m\r\n{border}\r\n  fixture/model-a · v1.100.3\r\n  ? for shortcuts · taste off (byok)"
            ),
            (top + 9, 1),
        ),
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
            replay.expire_agent_runtime_state(now).unwrap();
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
        if frame.observation == "cancel" {
            replay.record_controller_interrupt_request().unwrap();
            assert!(!replay.has_interrupt_request());
        }
        replay
            .ingest_output_at(screen(provider, &frame).as_bytes(), now)
            .unwrap();
        replay.expire_agent_runtime_state(now).unwrap();
        read = true;
    }
    assert!(read);
    assert_eq!(queued, case == "queue");
    let clipped = provider == Cline && case == "scroll";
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
    let completed = !clipped && !case.starts_with("error") && !matches!(case, "cancel" | "resume");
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
    replay_case(CommandCode, "error-fast");
    replay_case(CommandCode, "error-narrow");
    for provider in [Cline, Continue, CommandCode] {
        for case in [
            "plain",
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
fn an_unrecognized_version_keeps_the_original_controller_deadline() {
    for provider in [Cline, Continue, CommandCode] {
        let mut replay = session(provider, "plain");
        submit(&mut replay);
        let mut frame = frames(provider).next().unwrap();
        if provider == CommandCode {
            let unknown = screen(provider, &frame).replace("v1.100.3", "v9.0.0");
            replay.ingest_output(unknown.as_bytes()).unwrap();
            assert!(replay.controller_rest(Instant::now()).is_none());
        }
        let row = frame.rows.iter_mut().rev().find(|r| !r.is_empty()).unwrap();
        *row = "new status format";
        let due = replay.working_deadline.unwrap().expires_at;
        replay
            .ingest_output_at(screen(provider, &frame).as_bytes(), Instant::now())
            .unwrap();
        replay
            .expire_agent_runtime_state(due - Duration::from_millis(1))
            .unwrap();
        assert_eq!(replay.agent_runtime_state().unwrap().activity, Working);
        replay.expire_agent_runtime_state(due).unwrap();
        assert_eq!(replay.agent_runtime_state().unwrap().activity, Waiting);
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            0
        );
    }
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
