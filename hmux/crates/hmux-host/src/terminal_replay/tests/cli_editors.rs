//! Cline 3.0.77, Continue 1.5.47 and Command Code 1.100.3 in a Linux PTY.
//! Restore the cursor and private modes omitted from the plain screen excerpts.
use super::line_steps::draws;
use super::paste_submit::ready;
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
                    "╭{border}╮\n│ ● {:34} │\n│   {:34} │\n│   {:34} │\n╰{border}╯\n   ◉ Continue CLI",
                    "one", "two", "three"
                ),
                (7, 1),
            )
        }
        _ => frame(
            provider,
            &format!("{rule}\n❯ one\ntwo\nthree\n{rule}"),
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
        rows.push_str(&format!("│ {lead} {line:95}│\n"));
    }
    rows.push_str(&format!("╰{rule}╯\n  ◉ Continue CLI"));
    draws(&mut replay, &frame("continue", &rows, (11, 1)));
    assert_eq!(
        replay.deferred_enter(id, Instant::now() + SETTLE),
        Some(true)
    );
}
