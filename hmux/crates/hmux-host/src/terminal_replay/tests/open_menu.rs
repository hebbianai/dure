//! A menu the program opens below its prompt and reports nothing of. The
//! screens are agy 1.6.4's (#1925): at a usage limit it opens one by itself,
//! with "Add AI credits" selected, and reports `error` or still `working`.
use super::emptied_line::presses_uncounted_key;
use super::line_steps::{draws, ticks_for};
use super::*;

const PROVIDER: &str = "antigravity";
const FAILED: &str = "\x1b]7501;state=error:app=antigravity\x07";
const WORKING: &str = "\x1b]7501;state=working:app=antigravity\x07";
const RULE: &str =
    "────────────────────────────────────────────────────────────────────────────────";

const LIMIT_MENU: &[&str] = &[
    "Antigravity CLI  quota limit reached",
    "Quota limit reached  (Google AI Ultra)",
    "You are subscribed to the best Google AI plan.",
    "",
    "> Add AI credits",
    "  Purchase top-up credits in your browser",
    "  Switch model",
    "  Continue with another available model (/model)",
    "  Not now",
    "  Wait until quota resets 9:38 PM",
    "",
    "Keyboard: ↑/↓ Navigate  enter Select  esc Close",
    "",
    "                                                       auto · Gemini Neon · high",
];
const MODEL_MENU: &[&str] = &[
    "Switch Model",
    "",
    "  Search:",
    "          ────────────────────",
    "",
    "> Gemini 4 Neon     (current · 512K)",
    "  Gemini 4 Carbon",
    "",
    "Keyboard: ↑/↓ Navigate  ←/→ Effort  enter Select  esc Go Back",
    "",
    "                                                            Gemini 4 Neon · high",
];
const COMPLETIONS: &[&str] = &[
    "> /model               Set a model, or run a single prompt on another model",
    "  /permissions         Manage tool permissions",
    "  ↑/↓ Navigate · enter Select · tab Complete",
    "esc to cancel                                               Gemini 4 Neon · high",
];
const AT_REST: &[&str] =
    &["? for shortcuts                                             Gemini 4 Neon · high"];

/// The screen with `below` under agy's prompt, and the cursor in the prompt.
fn screen(above: &str, below: &[&str]) -> String {
    let rows = below.join("\r\n");
    format!("\x1b[2J\x1b[H{above}\r\n{RULE}\r\n>\r\n{RULE}\r\n{rows}\x1b[3;3H")
}

/// An agent whose turn failed at its prompt, with its program's menus known.
fn stopped() -> TerminalReplay {
    let mut replay = TerminalReplay::new(fence(), 24, 80, TerminalReplayLimits::default()).unwrap();
    replay.read_program_status_with(ProgramStatusAdapter {
        is_open_review: |_| false,
        ends_turn: |_| false,
        silenced: false,
        menu_row: |provider| (provider == PROVIDER).then_some("Keyboard: "),
    });
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            PROVIDER,
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ))
        .unwrap();
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::Error,
            false,
        ))
        .unwrap();
    replay
}

fn admission(replay: &TerminalReplay) -> AgentPromptAdmission {
    replay.agent_prompt_admission(&AgentPromptTarget::ExistingConversation {
        expected_provider_id: PROVIDER.into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: false,
        limit_hold_until_unix_ms: None,
    })
}

fn holds_guarded_writes(replay: &TerminalReplay) -> bool {
    replay.input_reserved_within(DraftGuardScope::OverDraft)
}

#[test]
fn nothing_is_written_into_a_menu_until_it_closes() {
    for menu in [LIMIT_MENU, MODEL_MENU] {
        for status in [FAILED, WORKING] {
            let mut replay = stopped();
            replay
                .ingest_output(screen("", AT_REST).as_bytes())
                .unwrap();
            assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
            assert!(!holds_guarded_writes(&replay));

            replay
                .ingest_output(format!("{status}{}", screen("", menu)).as_bytes())
                .unwrap();
            assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
            assert!(holds_guarded_writes(&replay));
            // The failure stays what every view reads, and the agent may
            // still be stopped, as a move to another account does.
            let state = replay.agent_runtime_state().unwrap();
            assert_eq!(state.attention, AgentRuntimeAttention::Error);
            assert!(replay.is_stop_boundary());

            replay
                .ingest_output(format!("{FAILED}{}", screen("", AT_REST)).as_bytes())
                .unwrap();
            assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
            assert!(!holds_guarded_writes(&replay));
        }
    }
}

/// Its prompt has the keys while it completes a line, and an answer that
/// quotes the row stands above the prompt.
#[test]
fn a_list_of_completions_and_a_quoted_row_are_no_menu() {
    for shown in [
        screen("", COMPLETIONS),
        screen("Keyboard: ↑/↓ Navigate  enter Select", AT_REST),
    ] {
        let mut replay = stopped();
        replay.ingest_output(shown.as_bytes()).unwrap();
        assert!(!holds_guarded_writes(&replay));
        assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
    }
}

/// The person closes the menu before the Host knows the prompt from a line
/// they typed there: no key they pressed in it counts as unsent text.
#[test]
fn keys_that_close_a_menu_hold_no_message() {
    for enter in [false, true] {
        let mut replay = stopped();
        draws(&mut replay, screen("", LIMIT_MENU).as_bytes());
        presses_uncounted_key(&mut replay);
        replay.record_controller_key_input();
        if enter {
            replay
                .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
                .unwrap();
        } else {
            replay.record_controller_interrupt_request().unwrap();
        }
        assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
        draws(&mut replay, screen("", AT_REST).as_bytes());
        ticks_for(&mut replay, Duration::from_secs(20));
        assert_eq!(
            admission(&replay),
            AgentPromptAdmission::Eligible,
            "closed with Enter: {enter}"
        );
    }
}

/// The Host presses Enter itself for a message left on the line.
#[test]
fn the_hosts_own_enter_never_reaches_a_menu() {
    let mut replay = stopped();
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        ))
        .unwrap();
    draws(&mut replay, screen("", AT_REST).as_bytes());
    assert!(replay.enter_reaches_agents_line());
    draws(&mut replay, screen("", MODEL_MENU).as_bytes());
    assert!(!replay.enter_reaches_agents_line());
}

#[test]
fn another_providers_screen_holds_nothing() {
    let mut replay = stopped();
    replay
        .observe_agent_identity(
            AgentIdentityObservation::process_inspection(Some(AgentProvider::Codex))
                .current_until(Instant::now() + Duration::from_secs(2)),
        )
        .unwrap();
    replay
        .ingest_output(screen("", LIMIT_MENU).as_bytes())
        .unwrap();
    assert!(!holds_guarded_writes(&replay));
}
