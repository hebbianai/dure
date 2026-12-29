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
    after_a_turn(AgentRuntimeAttention::Error)
}

fn after_a_turn(attention: AgentRuntimeAttention) -> TerminalReplay {
    let mut replay = TerminalReplay::new(fence(), 24, 80, TerminalReplayLimits::default()).unwrap();
    replay.read_program_status_with(ProgramStatusAdapter {
        is_open_review: |_| false,
        ends_turn: |_| false,
        controller_turn: |_, _| None,
        silenced: false,
        menu_row: |provider| (provider == PROVIDER).then_some("Keyboard: "),
        limit_menu_heading: |provider| (provider == PROVIDER).then_some("Quota limit reached"),
        startup_dialog: |_| None,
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
            attention,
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

/// The person picks a row and closes the menu before the Host knows the
/// prompt from a line they typed there: no key they pressed in it counts as
/// unsent text.
#[test]
fn keys_that_close_a_menu_hold_no_message() {
    let mut replay = stopped();
    draws(&mut replay, screen("", LIMIT_MENU).as_bytes());
    presses_uncounted_key(&mut replay);
    replay.record_controller_key_input();
    replay.record_controller_interrupt_request().unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    draws(&mut replay, screen("", AT_REST).as_bytes());
    ticks_for(&mut replay, Duration::from_secs(20));
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// The Host presses Enter itself for a message left on the line.
#[test]
fn the_hosts_own_enter_never_reaches_a_menu() {
    let mut replay = after_a_turn(AgentRuntimeAttention::None);
    draws(&mut replay, screen("", AT_REST).as_bytes());
    assert!(replay.enter_reaches_agents_line(None));
    draws(&mut replay, screen("", MODEL_MENU).as_bytes());
    assert!(!replay.enter_reaches_agents_line(None));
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
    assert!(!replay.limit_menu_open());
}

#[test]
fn only_the_limit_menu_publishes_limit_menu_open_and_admits_escape() {
    use crate::local_protocol::DismissLimitMenuRefusal;

    let mut replay = stopped();
    let now = Instant::now();
    replay
        .ingest_output(screen("", AT_REST).as_bytes())
        .unwrap();
    assert!(
        replay
            .agent_runtime_state()
            .unwrap()
            .limit_menu_since_unix_ms
            .is_none()
    );
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(ProgramStatusRead::Settled, now),
        Err(DismissLimitMenuRefusal::NotOpen)
    );

    // `/model` opens a menu (`menu_open` holds keys) but is never dismissed.
    let model = replay
        .ingest_output(screen("", MODEL_MENU).as_bytes())
        .unwrap();
    assert!(model.agent_runtime_state.is_none());
    assert!(
        replay
            .agent_runtime_state()
            .unwrap()
            .limit_menu_since_unix_ms
            .is_none()
    );
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(ProgramStatusRead::Settled, now),
        Err(DismissLimitMenuRefusal::NotOpen)
    );

    // The 1.6.4 quota-limit menu publishes `limit_menu_since_unix_ms` and admits Escape.
    let opened = replay
        .ingest_output(screen("", LIMIT_MENU).as_bytes())
        .unwrap();
    let opened_since = opened
        .agent_runtime_state
        .as_ref()
        .unwrap()
        .limit_menu_since_unix_ms;
    assert!(opened_since.is_some());
    assert_eq!(
        replay
            .agent_runtime_state()
            .unwrap()
            .limit_menu_since_unix_ms,
        opened_since
    );
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(ProgramStatusRead::Settled, now),
        Ok(())
    );

    // Writing Escape starts a brief cooldown against double-Escape.
    replay.record_limit_menu_dismiss_written_at(now);
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(
            ProgramStatusRead::Settled,
            now + Duration::from_secs(1)
        ),
        Err(DismissLimitMenuRefusal::Cooldown)
    );
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(
            ProgramStatusRead::Settled,
            now + Duration::from_secs(6)
        ),
        Ok(())
    );

    // Closing the menu republishes `limit_menu_since_unix_ms: None` immediately.
    let closed = replay
        .ingest_output(screen("", AT_REST).as_bytes())
        .unwrap();
    assert!(
        closed
            .agent_runtime_state
            .as_ref()
            .unwrap()
            .limit_menu_since_unix_ms
            .is_none()
    );
    assert!(
        replay
            .agent_runtime_state()
            .unwrap()
            .limit_menu_since_unix_ms
            .is_none()
    );
}

#[test]
fn typing_into_the_limit_menu_blocks_escape_for_one_minute() {
    use crate::local_protocol::DismissLimitMenuRefusal;

    let mut replay = stopped();
    let t0 = Instant::now();
    // Typing at the prompt before the limit menu opens does not block dismiss.
    replay
        .ingest_output(screen("", AT_REST).as_bytes())
        .unwrap();
    replay.record_controller_key_input_at(t0);
    replay
        .ingest_output(screen("", LIMIT_MENU).as_bytes())
        .unwrap();
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(
            ProgramStatusRead::Settled,
            t0 + Duration::from_secs(1)
        ),
        Ok(())
    );

    // Typing inside the limit menu blocks Escape for 60 seconds.
    let typed = t0 + Duration::from_secs(2);
    replay.record_controller_key_input_at(typed);
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(
            ProgramStatusRead::Settled,
            typed + LIMIT_MENU_PERSON_QUIET - Duration::from_millis(1)
        ),
        Err(DismissLimitMenuRefusal::PersonActive)
    );
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(
            ProgramStatusRead::Settled,
            typed + LIMIT_MENU_PERSON_QUIET
        ),
        Ok(())
    );
}

#[test]
fn quoted_limit_menu_above_the_prompt_is_not_a_limit_menu() {
    let mut replay = stopped();
    let quoted = "Quota limit reached\r\nKeyboard: ↑/↓ Navigate  enter Select  esc Close";
    replay
        .ingest_output(screen(quoted, AT_REST).as_bytes())
        .unwrap();
    assert!(!replay.limit_menu_open());
    assert!(
        replay
            .agent_runtime_state()
            .unwrap()
            .limit_menu_since_unix_ms
            .is_none()
    );
}

#[test]
fn ruleless_viewport_and_alternate_screen_are_not_limit_menus() {
    use crate::local_protocol::DismissLimitMenuRefusal;

    let mut replay = stopped();
    let now = Instant::now();
    let raw = format!("\x1b[2J\x1b[H{}", LIMIT_MENU.join("\r\n"));
    replay.ingest_output(raw.as_bytes()).unwrap();
    // Without a prompt rule above it, `menu_open` still holds sender writes,
    // while `limit_menu_open` refuses to press Escape.
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    assert!(holds_guarded_writes(&replay));
    assert!(
        !replay.limit_menu_open(),
        "without a prompt rule above it, viewport text is not a dismissible limit menu"
    );
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(ProgramStatusRead::Settled, now),
        Err(DismissLimitMenuRefusal::NotOpen)
    );

    // Alternate screen (pager/editor) showing a prompt rule and limit menu text:
    // still holds sender writes, never dismissed by Dure.
    let alt = format!("\x1b[?1049h{}", screen("", LIMIT_MENU));
    replay.ingest_output(alt.as_bytes()).unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    assert!(holds_guarded_writes(&replay));
    assert!(!replay.limit_menu_open());
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(ProgramStatusRead::Settled, now),
        Err(DismissLimitMenuRefusal::NotOpen)
    );
}

/// In a short pane (14 rows or fewer with the 1.6.4 limit menu), the prompt
/// rule scrolls out of view. Sender prompts and guarded writes must still be
/// held so nothing types into "Add AI credits", while Escape is refused as
/// `NotOpen` because no prompt rule proves the menu region.
#[test]
fn short_pane_limit_menu_without_rule_holds_writes_and_refuses_escape() {
    use crate::local_protocol::DismissLimitMenuRefusal;

    let mut replay = TerminalReplay::new(fence(), 12, 80, TerminalReplayLimits::default()).unwrap();
    replay.read_program_status_with(ProgramStatusAdapter {
        is_open_review: |_| false,
        ends_turn: |_| false,
        controller_turn: |_, _| None,
        silenced: false,
        menu_row: |provider| (provider == PROVIDER).then_some("Keyboard: "),
        limit_menu_heading: |provider| (provider == PROVIDER).then_some("Quota limit reached"),
        startup_dialog: |_| None,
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
        .ingest_output(screen("", LIMIT_MENU).as_bytes())
        .unwrap();

    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    assert!(holds_guarded_writes(&replay));
    assert!(!replay.limit_menu_open());
    assert!(
        replay
            .agent_runtime_state()
            .unwrap()
            .limit_menu_since_unix_ms
            .is_none()
    );
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(ProgramStatusRead::Settled, Instant::now()),
        Err(DismissLimitMenuRefusal::NotOpen)
    );
}

#[test]
fn synchronized_update_and_open_dialog_block_dismiss_while_person_key_still_records() {
    use crate::local_protocol::DismissLimitMenuRefusal;

    let mut replay = stopped();
    let t0 = Instant::now();
    replay
        .ingest_output(screen("", LIMIT_MENU).as_bytes())
        .unwrap();
    assert!(
        replay
            .agent_runtime_state()
            .unwrap()
            .limit_menu_since_unix_ms
            .is_some()
    );

    // Mid-synchronized-update redraw: clear screen without finishing sync update.
    replay.ingest_output(b"\x1b[?2026h\x1b[2J\x1b[H").unwrap();
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(ProgramStatusRead::Settled, t0),
        Err(DismissLimitMenuRefusal::NotOpen)
    );
    // Person key during synchronized update still starts the 60s quiet window.
    replay.record_controller_key_input_at(t0);
    // End synchronized update with the limit menu redrawn.
    replay
        .ingest_output(format!("{}\x1b[?2026l", screen("", LIMIT_MENU)).as_bytes())
        .unwrap();
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(
            ProgramStatusRead::Settled,
            t0 + Duration::from_secs(10)
        ),
        Err(DismissLimitMenuRefusal::PersonActive)
    );

    // Once quiet, a program-reported dialog (`blocked`) still refuses Escape.
    let after_quiet = t0 + LIMIT_MENU_PERSON_QUIET + Duration::from_secs(1);
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(ProgramStatusRead::Settled, after_quiet),
        Ok(())
    );
    replay
        .ingest_output(b"\x1b]7501;state=blocked:kind=question:app=antigravity\x07")
        .unwrap();
    assert_eq!(
        replay.dismiss_limit_menu_admitted_at(ProgramStatusRead::Settled, after_quiet),
        Err(DismissLimitMenuRefusal::NotOpen)
    );
}
