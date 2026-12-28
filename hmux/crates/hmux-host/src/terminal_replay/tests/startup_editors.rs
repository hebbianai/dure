//! Linux PTY excerpts with cursor coordinates, blank margins and paste mode restored.
use super::paste_submit::ready_in_pane;
use super::*;

fn draw(replay: &mut TerminalReplay, rows: &str, cursor: (u16, u16), now: Instant) {
    let (row, col) = cursor;
    let rows = rows.replace('\n', "\r\n");
    let screen = format!("\x1b[?2004h\x1b[H\x1b[2J{rows}\x1b[{row};{col}H");
    replay.ingest_output_at(screen.as_bytes(), now).unwrap();
}

fn pending(replay: &TerminalReplay) {
    assert!(replay.sender_editor_pending());
    assert!(replay.startup_editor_pending());
    assert!(replay.input_reserved_within(DraftGuardScope::Whole));
    assert!(!replay.input_reserved_within(DraftGuardScope::OverDraft));
    assert!(!replay.input_reserved_for_person());
    assert_eq!(
        replay.agent_prompt_admission(&AgentPromptTarget::FreshAgent),
        AgentPromptAdmission::Pending
    );
}

fn accepts(replay: &mut TerminalReplay) {
    assert!(!replay.sender_editor_pending());
    assert!(!replay.startup_editor_pending());
    assert!(!replay.input_reserved_within(DraftGuardScope::Whole));
    assert!(
        replay
            .prepare_agent_prompt(&AgentPromptTarget::FreshAgent)
            .is_some()
    );
    assert!(replay.deferred_paste(&"x".repeat(3000)).is_none());
    replay
        .record_written_submit(
            SubmitWrite::Brief,
            ProgramStatusRead::Settled,
            None,
            Some("one"),
        )
        .unwrap();
    assert!(!replay.claim_resubmit(Instant::now() + Duration::from_secs(5)));
    assert!(!replay.sent_message_untaken(Instant::now()));
    assert!(replay.sender_editor().is_none());
}

const PROGRAMS: [&str; 4] = ["kimi", "oh-my-pi", "copilot", "pi"];

// Linux PTY writes at 80×24 and 40×15. Omit color, animation and probes,
// mask the temporary directory, and keep the programs' cursor movement.
pub(super) fn recorded(name: &str) -> String {
    let writes: std::collections::HashMap<String, Vec<String>> =
        serde_json::from_str(include_str!("recorded/startup-questions.json")).unwrap();
    writes[name].concat()
}

#[test]
fn an_answer_to_a_startup_question_is_not_a_prompt() {
    for question in [
        "\x1b]7501;state=blocked:kind=auth\x07Trust?".to_owned(),
        recorded("copilot-40"),
    ] {
        let mut replay = ready_in_pane("copilot", 40, 15, false);
        replay.observe_direct_agent_launch();
        let now = Instant::now();
        replay.ingest_output_at(question.as_bytes(), now).unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        draw(&mut replay, "\x1b]7501;state=idle\x07starting", (1, 1), now);
        assert!(replay.sender_editor_pending());
    }
}

#[test]
fn startup_questions_keep_the_keys_where_the_program_left_the_cursor() {
    let now = Instant::now();
    let mut missed = Vec::new();
    for agent in PROGRAMS {
        for (width, height) in [(40, 15), (80, 24)] {
            let name = format!("{agent}-{width}");
            let mut replay = ready_in_pane(agent, width, height, false);
            replay
                .ingest_output_at(recorded(&name).as_bytes(), now)
                .unwrap();
            replay.follow_startup_editor(now + Duration::from_secs(60));
            if !replay.sender_editor_pending()
                || !replay.input_reserved_within(DraftGuardScope::OverDraft)
            {
                missed.push(name);
            }
        }
    }
    assert!(missed.is_empty(), "{missed:?}");
}

#[test]
fn a_numbered_copilot_draft_allows_ignore_draft_after_startup() {
    let mut replay = ready_in_pane("copilot", 40, 15, false);
    replay
        .ingest_output(recorded("ready-40").as_bytes())
        .unwrap();
    assert!(!replay.sender_editor_pending());
    super::line_steps::types(&mut replay, "1. fix the bug");
    replay
        .ingest_output(recorded("draft-40").as_bytes())
        .unwrap();
    assert!(replay.has_unsubmitted_controller_draft());
    assert!(replay.input_reserved_within(DraftGuardScope::Whole));
    assert!(!replay.input_reserved_within(DraftGuardScope::OverDraft));
}

#[test]
fn a_title_and_clear_share_the_loading_wait_but_do_not_age_an_unknown_layout() {
    let now = Instant::now();
    for agent in PROGRAMS {
        for (screen, end) in [("", 15), ("custom layout", 13)] {
            let mut replay = ready_in_pane(agent, 40, 15, false);
            replay.ingest_output_at(b"\x1b]0;title\x07", now).unwrap();
            replay
                .ingest_output_at(b"\x1b[2J", now + Duration::from_secs(4))
                .unwrap();
            assert!(replay.sender_editor_pending());
            if !screen.is_empty() {
                replay
                    .ingest_output_at(screen.as_bytes(), now + Duration::from_secs(10))
                    .unwrap();
            }
            let deadline = now + Duration::from_secs(end);
            replay.follow_startup_editor(deadline - Duration::from_millis(1));
            assert!(replay.sender_editor_pending());
            replay.follow_startup_editor(deadline);
            accepts(&mut replay);
        }
    }
}

#[test]
fn login_without_a_kimi_model_leaves_the_picker_to_the_person() {
    let mut replay = ready_in_pane("kimi", 40, 15, false);
    let now = Instant::now();
    let rule = "─".repeat(38);
    let footer = format!(" ~/project\n{:>39}", "context: 0%");
    super::line_steps::types(&mut replay, "/login");
    draw(
        &mut replay,
        &format!(" │ > /login{:>28}│\n ╰{rule}\n{footer}", ""),
        (1, 12),
        now,
    );
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.sender_editor_pending());
    let picker = format!(
        " {rule}\n  Select a platform\n  ↑↓ navigate · Enter select · Esc c...\n\n   ❯ Kimi Code (kimi.com/code)\n     Kimi Code (kimi.ai/code)\n\n {rule}\n{footer}"
    );
    draw(&mut replay, &picker, (8, 40), now);
    replay.follow_startup_editor(now + Duration::from_secs(60));
    assert!(replay.input_reserved_within(DraftGuardScope::Whole));
    assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
}

#[test]
fn a_new_agent_does_not_inherit_a_shell_submit_or_the_previous_editor() {
    let mut replay = ready_in_pane("pi", 40, 15, false);
    let inspect = AgentIdentityObservation::process_inspection;
    let pi = inspect(Some(AgentProvider::Pi));
    replay.observe_agent_identity(pi.clone()).unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    replay.observe_agent_identity(pi).unwrap();
    assert!(!replay.sender_editor_pending());
    replay
        .observe_agent_identity(inspect(Some(AgentProvider::Copilot)))
        .unwrap();
    assert!(replay.sender_editor_pending());
    replay.observe_agent_identity(inspect(None)).unwrap();
    super::line_steps::types(&mut replay, "kimi");
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.sender_editor_pending());
    replay
        .observe_agent_identity(inspect(Some(AgentProvider::Kimi)))
        .unwrap();
    assert!(replay.sender_editor_pending());
}

#[test]
fn agent_start_resets_an_early_submit_even_with_the_same_identity() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .observe_agent_identity(AgentIdentityObservation::managed_launch(
            AgentProvider::Kimi,
        ))
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    assert!(replay.sender_editor_pending());
}

#[test]
fn animation_does_not_restart_the_loading_or_unknown_wait() {
    let rule = "─".repeat(40);
    for (agent, layout, cursor, seconds) in [
        (
            "kimi",
            "\n\n  ⠋ Preparing Kimi Code…".to_owned(),
            (15, 1),
            15,
        ),
        (
            "copilot",
            format!("{rule}\n❯\n{rule}\n ● Loading: 3 skills"),
            (2, 3),
            15,
        ),
        (
            "copilot",
            format!("{rule}\n❯ [file]\n{rule}\n ● Loading:"),
            (2, 10),
            15,
        ),
        ("pi", "⠋ Custom layout".to_owned(), (1, 1), 3),
    ] {
        let mut replay = ready_in_pane(agent, 40, 15, false);
        let now = Instant::now();
        draw(&mut replay, &layout, cursor, now);
        let end = now + Duration::from_secs(seconds);
        draw(
            &mut replay,
            &layout.replace('⠋', "⠹").replace('●', "◎"),
            cursor,
            end - Duration::from_millis(1),
        );
        assert!(replay.sender_editor_pending(), "{agent}");
        replay.follow_startup_editor(end);
        accepts(&mut replay);
    }
}

#[test]
fn a_persons_first_submit_ends_startup_even_without_provider_events() {
    for provider in PROGRAMS {
        for write in [SubmitWrite::OrdinaryText, SubmitWrite::OrdinaryEnter] {
            let mut replay = replay_with_limits(TerminalReplayLimits::default());
            replay
                .observe_agent_identity(AgentIdentityObservation::managed_launch(
                    AgentProvider::from_id(provider).unwrap(),
                ))
                .unwrap();
            replay
                .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                    AgentRuntimeStateSource::ProcessLifecycle,
                ))
                .unwrap();
            if write == SubmitWrite::OrdinaryEnter {
                super::line_steps::types(&mut replay, "first");
                let now = Instant::now();
                draw(&mut replay, "first", (1, 6), now);
                replay.follow_startup_editor(now + Duration::from_secs(60));
                assert!(replay.sender_editor_pending());
                assert!(replay.input_reserved_within(DraftGuardScope::Whole));
                assert!(!replay.input_reserved_within(DraftGuardScope::OverDraft));
            }
            replay
                .record_controller_submit(write, ProgramStatusRead::Settled)
                .unwrap();
            draw(&mut replay, "different layout", (1, 1), Instant::now());
            assert!(!replay.sender_editor_pending(), "{provider}");
            assert!(replay.sender_editor().is_none());
            assert!(
                !replay.input_reserved_within(DraftGuardScope::Whole),
                "{provider}"
            );
        }
    }
}

#[test]
fn a_provider_turn_ends_startup_even_after_it_returns_to_idle() {
    for provider in PROGRAMS {
        let mut replay = ready_in_pane(provider, 80, 24, true);
        assert!(!replay.sender_editor_pending());
        assert!(replay.sender_editor().is_none());
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        assert!(replay.sender_editor().is_none());
        assert!(!replay.input_reserved_within(DraftGuardScope::Whole));
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::exited())
            .unwrap();
        let now = Instant::now();
        replay.expire_agent_runtime_state(now).unwrap();
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(10))
            .unwrap();
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        assert!(replay.sender_editor_pending());
    }
}

#[test]
fn a_turn_report_need_not_acknowledge_an_input_to_end_startup() {
    for completed in [true, false] {
        let mut replay = ready_in_pane("pi", 40, 15, false);
        let mut report = state_report(
            if completed {
                AgentRuntimeActivity::Waiting
            } else {
                AgentRuntimeActivity::Working
            },
            AgentRuntimeAttention::None,
            completed,
        );
        report.background_work = !completed;
        replay.apply_agent_state_report(report).unwrap();
        assert!(!replay.sender_editor_pending());
    }
}

#[test]
fn a_resumed_transcript_is_not_a_dialog_and_the_grace_only_runs_once() {
    let rule = "─".repeat(40);
    for provider in PROGRAMS {
        let mut replay = ready_in_pane(provider, 40, 15, false);
        let now = Instant::now();
        let rows = format!("What next?\n❯ 1. item\n{rule}\n\n{rule}\n~/project\ncustom footer");
        draw(&mut replay, &rows, (4, 1), now);
        replay
            .expire_agent_runtime_state(now + Duration::from_millis(2999))
            .unwrap();
        assert!(replay.sender_editor_pending());
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(3))
            .unwrap();
        assert!(!replay.sender_editor_pending());
        assert!(replay.sender_editor().is_none());
        draw(
            &mut replay,
            "another theme",
            (1, 1),
            now + Duration::from_secs(4),
        );
        accepts(&mut replay);
    }
}

#[test]
fn pi_keeps_a_brief_behind_a_reported_trust_question() {
    let mut replay = ready_in_pane("pi", 40, 15, false);
    replay.observe_direct_agent_launch();
    let now = Instant::now();
    let rule = "─".repeat(40);
    replay
        .ingest_output_at(recorded("pi-40").as_bytes(), now)
        .unwrap();
    replay
        .ingest_output_at(b"\x1b]7501;state=blocked:kind=auth\x07", now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(10))
        .unwrap();
    assert!(replay.sender_editor_pending());
    assert!(replay.input_reserved_within(DraftGuardScope::OverDraft));
    let key = AgentPromptKey::of(b"brief");
    assert_eq!(replay.hold_fresh_prompt(key), FreshPromptHold::Started);
    assert_eq!(
        replay.agent_prompt_admission(&AgentPromptTarget::FreshAgent),
        AgentPromptAdmission::Pending
    );
    let ready = now + Duration::from_secs(11);
    draw(
        &mut replay,
        &format!(
            "\x1b]7501;state=idle\x07Welcome\n{rule}\n\n{rule}\n~/project\n0.0%/128k (auto)                 model-a"
        ),
        (3, 1),
        ready,
    );
    replay
        .expire_agent_runtime_state(ready + Duration::from_secs(2))
        .unwrap();
    assert!(
        replay
            .prepare_agent_prompt(&AgentPromptTarget::FreshAgent)
            .is_some()
    );
}

#[test]
fn pi_keeps_a_slow_brief_but_refuses_a_zero_context_window() {
    let key = AgentPromptKey::of(b"brief");
    let mut slow = ready_in_pane("pi", 40, 15, false);
    let now = Instant::now();
    slow.expire_agent_runtime_state(now).unwrap();
    slow.expire_agent_runtime_state(now + Duration::from_secs(10))
        .unwrap();
    assert!(slow.startup_editor_pending());
    assert_eq!(slow.hold_fresh_prompt(key), FreshPromptHold::Started);
    let mut missing = ready_in_pane("pi", 40, 15, false);
    let rule = "─".repeat(40);
    draw(
        &mut missing,
        &format!("{rule}\n\n{rule}\n~/project\n0.0%/0 (auto)                    unknown"),
        (2, 1),
        now,
    );
    missing
        .expire_agent_runtime_state(now + Duration::from_secs(60))
        .unwrap();
    assert_eq!(missing.hold_fresh_prompt(key), FreshPromptHold::Unavailable);
}

#[test]
fn kimi_needs_a_model_before_the_first_byte() {
    for (w, h) in [(80, 24), (40, 15)] {
        let mut replay = ready_in_pane("kimi", w, h, false);
        let now = Instant::now();
        draw(
            &mut replay,
            "\x1b[?25l  ⠋ Preparing Kimi Code…",
            (h, 1),
            now,
        );
        pending(&replay);
        let rule = "─".repeat(usize::from(w - 4));
        let box_rows = format!(
            " ╭{rule}╮\n │ >{}│\n ╰{rule}╯",
            " ".repeat(usize::from(w - 6))
        );
        let screen =
            |footer: &str| format!("{}{}\n{footer}", "\n".repeat(usize::from(h - 5)), box_rows);
        let cursor = (h - 3, 6);
        draw(&mut replay, &screen(""), cursor, now);
        pending(&replay);
        let missing = format!(
            " ~/project\n{:>width$}",
            "context: 0%",
            width = usize::from(w - 1)
        );
        draw(&mut replay, &screen(&missing), cursor, now);
        pending(&replay);
        let refused = if w == 80 {
            "   Error: LLM not set, send \"/login\" to login"
        } else {
            "   Error: LLM not set, send \"/login\" to\n login"
        };
        draw(
            &mut replay,
            &format!(
                "{refused}{}",
                &screen(&missing)[refused.lines().count() - 1..]
            ),
            cursor,
            now,
        );
        replay.follow_startup_editor(now + Duration::from_secs(60));
        pending(&replay);
        assert_eq!(
            replay.hold_fresh_prompt(AgentPromptKey::of(b"one")),
            FreshPromptHold::Unavailable
        );
        // A custom footer may omit the model or put the directory first.
        draw(&mut replay, &screen(" ~/project"), cursor, now);
        pending(&replay);
        replay.follow_startup_editor(now + Duration::from_secs(3));
        accepts(&mut replay);
        for counter in ["usage 0%", "context: 0%", "context: 0% (0/125k)"] {
            let mut replay = ready_in_pane("kimi", w, h, false);
            let custom = format!(
                " ~/project  model-a\n{counter:>width$}",
                width = usize::from(w - 1)
            );
            draw(&mut replay, &screen(&custom), cursor, now);
            pending(&replay);
            replay.follow_startup_editor(now + Duration::from_secs(3));
            accepts(&mut replay);
        }
        let mut replay = ready_in_pane("kimi", w, h, false);
        draw(&mut replay, &screen(" model-a  ~/project"), cursor, now);
        assert!(!replay.sender_editor_pending());
        draw(&mut replay, &screen(&missing), cursor, now);
        assert!(replay.sender_editor().is_none());
        assert!(!replay.sender_editor_pending());
        let mut replay = ready_in_pane("kimi", w, h, false);
        let ready = format!(
            " model-a  ~/project\n{:>width$}",
            "context: 0% (0/125k)",
            width = usize::from(w - 1)
        );
        replay.ingest_output(b"\x1b[?2026h").unwrap();
        draw(&mut replay, &screen(&ready), cursor, now);
        pending(&replay);
        replay.ingest_output(b"\x1b[?2026l").unwrap();
        accepts(&mut replay);
    }
}

#[test]
fn omp_waits_for_live_usage_even_if_the_first_bar_names_the_model() {
    for (w, h, top, live, empty) in [
        (
            80,
            24,
            " π > ⦸ model-a > 📁 ~/project ▶─────────────────────────────────╎───┃──────128K─",
            " π > ⦸ model-a > 📁 ~/project ▶────8%───────────────────────────╎───┃──────128K─",
            "╰─                                                  ⇧⇥ to change thinking effort",
        ),
        (
            40,
            15,
            " π > ⦸ model-a > 📁 ~/project ▶───┃128K─",
            " π > ⦸ model-a > 📁 …project ▶─8%─┃128K─",
            "╰─          ⇧⇥ to change thinking effort",
        ),
    ] {
        let mut replay = ready_in_pane("oh-my-pi", w, h, false);
        let now = Instant::now();
        draw(&mut replay, "\n╰─", (2, 4), now);
        pending(&replay);
        replay.follow_startup_editor(now + Duration::from_secs(3));
        accepts(&mut replay);
        let mut replay = ready_in_pane("oh-my-pi", w, h, false);
        draw(&mut replay, &format!("{top}\n{empty}"), (2, 4), now);
        pending(&replay);
        draw(
            &mut replay,
            &format!("{live}\n╰─ Test-00-before"),
            (2, 18),
            now,
        );
        pending(&replay);
        draw(&mut replay, &format!("{live}\n╰─   person"), (2, 4), now);
        pending(&replay);
        let ready = now + Duration::from_secs(2);
        draw(&mut replay, &format!("{live}\n{empty}"), (2, 4), ready);
        replay.follow_startup_editor(ready + Duration::from_secs(2));
        accepts(&mut replay);
    }
}

#[test]
fn omp_resumed_suggestion_is_not_a_draft_at_the_start_of_the_line() {
    let mut replay = ready_in_pane("oh-my-pi", 80, 24, false);
    let now = Instant::now();
    let bar = " π > ⦸ model-a > 📁 ~/project ▶─0.0%────────────────────────────╎───┃──────128K─";
    draw(
        &mut replay,
        &format!("{bar}\n╰─ Probe complete."),
        (2, 4),
        now,
    );
    replay.follow_startup_editor(now + Duration::from_secs(2));
    pending(&replay);
    replay.follow_startup_editor(now + Duration::from_secs(3));
    accepts(&mut replay);
    let mut replay = ready_in_pane("oh-my-pi", 80, 24, false);
    draw(
        &mut replay,
        &format!("{bar}\n╰─ \x1b[38;2;141;148;163mProbe complete.\x1b[39m"),
        (2, 4),
        now,
    );
    replay.follow_startup_editor(now + Duration::from_secs(2));
    accepts(&mut replay);
}

#[test]
fn copilot_needs_the_model_beside_the_mode_instead_of_the_loading_spinner() {
    for (w, h, loading, signed_out, mode) in [
        (
            80,
            24,
            " ● Loading: 3 skills                                                     gpt-4o",
            " ← open sidebar · Interactive · Manual Approval · / commands · tab next tab",
            " Interactive · Manual Approval · @ files/sessions · # issues             gpt-4o",
        ),
        (
            40,
            15,
            " ◉ Loading: 3 skills",
            " Interactive · Manual Approval · / co…",
            " Interactive · Manual Approval   gpt-4o",
        ),
    ] {
        let mut replay = ready_in_pane("copilot", w, h, false);
        let now = Instant::now();
        let rule = "─".repeat(w.into());
        let rows = |body: &str, footer: &str| {
            format!(
                "{}{rule}\n❯{body}\n{rule}\n{footer}",
                "\n".repeat(usize::from(h - 4))
            )
        };
        draw(
            &mut replay,
            " [Current]  Sessions   Issues  →",
            (1, 33),
            now,
        );
        pending(&replay);
        for footer in [loading, signed_out] {
            draw(&mut replay, &rows("", footer), (h - 2, 3), now);
            pending(&replay);
        }
        replay.follow_startup_editor(now + Duration::from_secs(3));
        accepts(&mut replay);
        let mut replay = ready_in_pane("copilot", w, h, false);
        let notice = if w == 80 {
            " ! Managed account policy is still loading. Please wait a moment and try\n   again."
        } else {
            "   loading. Please wait a moment and   ┃\n   try again.                          ┃"
        };
        draw(
            &mut replay,
            &format!("{notice}{}", &rows(" Test-00-before", mode)[1..]),
            (h - 2, 17),
            now,
        );
        pending(&replay);
        draw(&mut replay, &rows("", mode), (h - 2, 3), now);
        draw(&mut replay, &rows(" [file]", loading), (h - 2, 3), now);
        accepts(&mut replay);
    }
}

#[test]
fn pi_first_paint_has_the_editor_and_model_before_the_submit_handler() {
    for (w, h, header) in [
        (
            80,
            24,
            " ▀▀█  v1.12.0\n █▀ █ escape interrupt · ctrl+c/ctrl+d clear/exit · / commands · ! bash ·",
        ),
        (
            40,
            15,
            " Warning: fd not found. Offline mode\n enabled, skipping download.",
        ),
    ] {
        let mut replay = ready_in_pane("pi", w, h, false);
        let now = Instant::now();
        let rule = "─".repeat(w.into());
        let rows = |above: &str, body: &str, status: &str, model: &str| {
            format!(
                "\x1b[?25l{above}{}{rule}\n{body}\n{rule}\n~/project\n{status:<width$}{model}",
                "\n".repeat(usize::from(h - 5) - above.lines().count().saturating_sub(1)),
                width = usize::from(w) - model.len()
            )
        };
        let configured = |above, body| rows(above, body, "0.0%/128k (auto)", "model-a");
        let cursor = (h - 3, 1);
        draw(
            &mut replay,
            &rows(header, "", "0.0%/0 (auto)", "unknown"),
            cursor,
            now,
        );
        replay.follow_startup_editor(now + Duration::from_secs(60));
        pending(&replay);
        draw(
            &mut replay,
            &rows(header, "", "0.0%/0 (auto)", "model-a"),
            cursor,
            now,
        );
        replay.follow_startup_editor(now + Duration::from_secs(2));
        pending(&replay);
        replay.follow_startup_editor(now + Duration::from_secs(3));
        accepts(&mut replay);
        let mut replay = ready_in_pane("pi", w, h, false);
        draw(&mut replay, &configured("", ""), cursor, now);
        pending(&replay);
        draw(
            &mut replay,
            &configured(" Startup is still in progress", "Test-16-before"),
            (h - 3, 15),
            now,
        );
        pending(&replay);
        draw(&mut replay, &configured(header, ""), cursor, now);
        replay.follow_startup_editor(now + Duration::from_secs(2));
        accepts(&mut replay);
    }
}
