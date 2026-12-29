//! A dialog the agent's program reports open (OSC 7501 `blocked`): sends
//! never answer it, even while its bytes still sit in the PTY, the person's
//! key that answers it is no unsent draft, and the settle that reads those
//! bytes never wedges a managed stop.

use std::sync::mpsc;

use super::*;

const BLOCKED: &str = "\\033]7501;state=blocked:kind=question:app=fixture\\007";
const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";

/// Draws a dialog and reports it open once `$1.open` appears, writes
/// `$1.drawn`, reports it closed once `$1.close` appears and writes
/// `$1.closed`, then reads prompts as the agent-prompt fixture does. It reads nothing while the dialog is
/// open, so a prompt written then would wait in the PTY and be consumed
/// after the dialog closes.
fn dialog_provider() -> String {
    format!(
        "stty -echo; \
         while [ ! -e \"$1.open\" ]; do sleep 0.02; done; \
         printf 'DIALOG_OPEN{BLOCKED}\\r\\n'; : > \"$1.drawn\"; \
         while [ ! -e \"$1.close\" ]; do sleep 0.02; done; \
         printf '{IDLE}DIALOG_CLOSED\\r\\n'; : > \"$1.closed\"; \
         while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
    )
}

/// Draws a dialog and reports it open once `$1.open` appears, takes one line
/// as the person's answer, reports the dialog closed, then reads prompts.
fn answered_dialog_provider() -> String {
    format!(
        "stty -echo; \
         while [ ! -e \"$1.open\" ]; do sleep 0.02; done; \
         printf 'DIALOG_OPEN{BLOCKED}\\r\\n'; \
         IFS= read -r answer; \
         printf '{IDLE}DIALOG_CLOSED\\r\\n'; \
         while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
    )
}

/// Draws a dialog and reports it open once `$1.open` appears, takes one key
/// as the person's answer, as a dialog whose options answer to their digit
/// does, reports the dialog closed with that key, then reads prompts.
fn key_answered_dialog_provider() -> String {
    format!(
        "stty -echo; \
         while [ ! -e \"$1.open\" ]; do sleep 0.02; done; \
         printf 'DIALOG_OPEN{BLOCKED}\\r\\n'; \
         stty raw -echo; answer=$(dd bs=1 count=1 2>/dev/null); stty -raw -echo; \
         printf '{IDLE}DIALOG_CLOSED:%s\\r\\n' \"$answer\"; \
         while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
    )
}

/// Reports `status` once `$1.open` appears and reads prompts throughout, as
/// an agent does whose turn ended with something left to review.
fn reporting_prompt_provider(status: &str) -> String {
    format!(
        "stty -echo; \
         while [ ! -e \"$1.open\" ]; do sleep 0.02; done; \
         printf 'TURN_ENDED{status}\\r\\n'; \
         while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
    )
}

/// A runtime that hands each test hook's marker path to the Host it starts.
fn hooked_runtime(
    directory: &std::path::Path,
    hooks: &[(&str, &std::path::Path)],
) -> std::path::PathBuf {
    let wrapper = directory.join("hooked-runtime");
    let exports = hooks
        .iter()
        .map(|(name, marker)| format!("export {name}='{}'\n", marker.display()))
        .collect::<String>();
    write_fixture_executable(
        &wrapper,
        format!(
            "#!/bin/sh\n{exports}exec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_hmux-runtime")
        ),
    );
    wrapper
}

/// A fresh agent's one-shot brief waits out a dialog the program reports
/// open instead of answering it, and is written once the program reports it
/// closed, within the brief's own budget.
#[test]
fn a_fresh_brief_waits_for_a_dialog_the_program_reports_open() {
    let fixture = UnixAgentPromptFixture::with_provider_script("fresh-dialog", &dialog_provider());
    fixture.report_waiting_with_identity(None);
    fs::write(fixture.marker("open"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_OPEN"]);

    let mut surface = fixture.surface();
    let sender = thread::spawn(move || {
        let outcome =
            surface.send_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(10));
        let _ = surface.detach();
        outcome
    });
    thread::sleep(Duration::from_millis(500));
    assert!(
        !sender.is_finished(),
        "the brief must wait while the program reports its dialog open"
    );

    fs::write(fixture.marker("close"), b"").unwrap();
    sender
        .join()
        .unwrap()
        .expect("the brief is written once the program reports the dialog closed");
    wait_for_screen_text(
        fixture.created.session(),
        &["DIALOG_CLOSED", "AGENT_PROMPT_CONSUMED:the brief"],
    );
    assert_eq!(
        fs::read_to_string(&fixture.received_prompt).unwrap(),
        "the brief\n"
    );
    fixture.stop("fresh-dialog");
}

/// A key batch that ends in Enter (`dure send-keys … y Enter`) is one
/// draft-guarded write: it never types into a dialog the program reports
/// open, and a batch that waits is written whole once the program reports
/// it closed.
#[test]
fn a_guarded_key_batch_waits_out_a_dialog_the_program_reports_open() {
    let fixture = UnixAgentPromptFixture::with_provider_script("guarded-keys", &dialog_provider());
    fixture.report_waiting_with_identity(None);
    fs::write(fixture.marker("open"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_OPEN"]);
    let keys = || {
        [("y", "KeyY"), ("Enter", "Enter")]
            .map(|(key, code)| terminal_state_protocol::KeyInputIntent {
                key: key.into(),
                code: code.into(),
                modifiers: 0,
                repeat: false,
            })
            .to_vec()
    };

    let mut surface = fixture.writer();
    assert!(surface.supports_draft_guarded_keys(&keys()));
    let Err(refused) =
        surface.send_draft_guarded_keys_confirmed(keys(), Duration::ZERO, Duration::from_secs(3))
    else {
        panic!("keys with Enter must not answer the program's dialog")
    };
    assert_eq!(refused.code(), "hmux_input_draft_pending");
    assert_eq!(refused.delivery_state(), "not_written");

    let sender = thread::spawn(move || {
        let outcome = surface
            .send_draft_guarded_keys_confirmed(
                keys(),
                Duration::from_secs(10),
                Duration::from_secs(15),
            )
            .map(|_| ())
            .map_err(|error| error.code().to_string());
        let _ = surface.detach();
        outcome
    });
    thread::sleep(Duration::from_millis(500));
    assert!(
        !sender.is_finished(),
        "the batch waits while the program reports its dialog open"
    );
    fs::write(fixture.marker("close"), b"").unwrap();
    sender
        .join()
        .unwrap()
        .expect("the batch is written once the program reports the dialog closed");
    wait_for_screen_text(
        fixture.created.session(),
        &["DIALOG_CLOSED", "AGENT_PROMPT_CONSUMED:y"],
    );
    assert_eq!(
        fs::read_to_string(&fixture.received_prompt).unwrap(),
        "y\n",
        "the refused batch never reached the program, and the written one arrived whole"
    );
    fixture.stop("guarded-keys");
}

/// The person answers the dialog in the terminal (an arrow, then Enter)
/// while a fresh brief waits it out. Those keys begin no conversation, so the
/// brief keeps its one attempt and is written once the program rests.
#[test]
fn a_fresh_brief_outlasts_the_keys_that_answer_the_dialog() {
    let fixture =
        UnixAgentPromptFixture::with_provider_script("fresh-answer", &answered_dialog_provider());
    fixture.report_waiting_with_identity(None);
    fs::write(fixture.marker("open"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_OPEN"]);

    let mut surface = fixture.surface();
    let sender = thread::spawn(move || {
        let outcome =
            surface.send_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(10));
        let _ = surface.detach();
        outcome
    });
    thread::sleep(Duration::from_millis(300));
    let session = fixture.created.session();
    session.send_input(b"\x1b[B".to_vec()).unwrap();
    thread::sleep(Duration::from_millis(100));
    session.send_input(b"\r".to_vec()).unwrap();
    sender
        .join()
        .unwrap()
        .expect("the brief is written once the answered dialog closes");
    wait_for_screen_text(
        fixture.created.session(),
        &["DIALOG_CLOSED", "AGENT_PROMPT_CONSUMED:the brief"],
    );
    assert_eq!(
        fs::read_to_string(&fixture.received_prompt).unwrap(),
        "the brief\n"
    );
    fixture.stop("fresh-answer");
}

/// The person answers the dialog with one key, as Claude Code's permission
/// dialog takes `1` for its first option (#1585). The dialog took that key,
/// so once the program reports the dialog closed nothing of the person's is
/// unsent: a prompt to the running conversation is admitted and arrives on
/// its own.
#[test]
fn a_key_that_answers_the_dialog_is_no_unsent_draft() {
    let fixture =
        UnixAgentPromptFixture::with_provider_script("key-answer", &key_answered_dialog_provider());
    let conversation_id = "conversation-key-answer";
    fixture.report_waiting(conversation_id);
    let expected = ProviderConversationIdentitySeed::new("codex", conversation_id).unwrap();
    fs::write(fixture.marker("open"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_OPEN"]);

    fixture.created.session().send_input(b"1".to_vec()).unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_CLOSED:1"]);
    let mut surface = fixture.surface();
    surface
        .send_existing_idle_agent_prompt_confirmed(
            "after the answer".into(),
            &expected,
            Duration::from_secs(3),
        )
        .expect("the key the dialog took holds no prompt back");
    surface.detach().unwrap();
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:after the answer"],
    );
    assert_eq!(
        fs::read_to_string(&fixture.received_prompt).unwrap(),
        "after the answer\n"
    );
    fixture.stop("key-answer");
}

/// Antigravity reports an artifact left to review as `blocked`, though the
/// agent is at its prompt (#2652). Once its hook names the turn's end, a
/// prompt to its conversation is admitted. Without that, or from another
/// program, the same words hold it back.
#[test]
fn a_review_left_open_holds_no_prompt_back_once_its_turn_asks_for_nothing() {
    for (name, app, names_turn, admitted) in [
        ("open-review", "antigravity", true, true),
        ("untold-review", "antigravity", false, false),
        ("other-review", "fixture", true, false),
    ] {
        let status =
            format!("\\033]7501;state=blocked:kind=permission:app={app}:msg=QXBwcm92ZSBwbGFu\\007");
        let fixture =
            UnixAgentPromptFixture::with_provider_script(name, &reporting_prompt_provider(&status));
        fixture.report_waiting(name);
        let expected = ProviderConversationIdentitySeed::new("codex", name).unwrap();
        fs::write(fixture.marker("open"), b"").unwrap();
        wait_for_screen_text(fixture.created.session(), &["TURN_ENDED"]);
        if names_turn {
            fixture.report_identified_completion(name, "turn-1");
            // An identified completion settles before the agent is idle.
            thread::sleep(Duration::from_millis(500));
        }

        let mut surface = fixture.surface();
        let outcome = surface.send_existing_idle_agent_prompt_confirmed(
            "the next turn".into(),
            &expected,
            Duration::from_secs(3),
        );
        surface.detach().unwrap();
        if admitted {
            outcome.expect("a review of a turn that asks for nothing holds no prompt back");
            wait_for_screen_text(
                fixture.created.session(),
                &["AGENT_PROMPT_CONSUMED:the next turn"],
            );
        } else {
            let refused = outcome.expect_err("a dialog must refuse the prompt");
            assert_eq!(refused.code(), "hmux_agent_prompt_runtime_changed");
            assert_eq!(refused.delivery_state(), "not_written");
        }
        fixture.stop(name);
    }
}

/// Antigravity's menu at a usage limit opens by itself below its prompt, with
/// a purchase selected, and its program reports `error`, not a dialog (#1925).
/// No message is typed into it; the same message goes in once it is closed.
#[test]
fn a_message_never_reaches_a_menu_the_program_reports_nothing_of() {
    let error = "\\033]7501;state=error:app=antigravity\\007";
    let rule = "─".repeat(80);
    let script = format!(
        "stty -echo; \
         while [ ! -e \"$1.open\" ]; do sleep 0.02; done; \
         printf '\\033[2J\\033[H{error}{rule}\\r\\n>\\r\\n{rule}\\r\\nQuota limit reached\\r\\n\\r\\n> Add AI credits\\r\\n  Not now\\r\\n\\r\\nKeyboard: enter Select  esc Close'; \
         while [ ! -e \"$1.close\" ]; do sleep 0.02; done; \
         printf '\\033[2J\\033[H{error}MENU_CLOSED\\r\\n'; \
         while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
    );
    let label = "limit-menu";
    let fixture = UnixAgentPromptFixture::with_launch(
        label,
        &script,
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "antigravity",
        |request| request,
    );
    let mut report = fixture.waiting_report(Some(label));
    report.conversation_identity.as_mut().unwrap().provider_id = "antigravity".into();
    report.attention = hmux_client::AgentRuntimeAttention::Error;
    assert_eq!(fixture.report(report), AgentStateReportOutcome::Applied);
    let expected = ProviderConversationIdentitySeed::new("antigravity", label).unwrap();
    let send = |message: &str| {
        let mut surface = fixture.surface();
        let outcome = surface.send_existing_idle_agent_prompt_confirmed(
            message.into(),
            &expected,
            Duration::from_secs(3),
        );
        surface.detach().unwrap();
        outcome
    };

    fs::write(fixture.marker("open"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["esc Close"]);
    let refused = send("into the menu").expect_err("the menu must refuse the message");
    assert_eq!(refused.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(refused.delivery_state(), "not_written");

    fs::write(fixture.marker("close"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["MENU_CLOSED"]);
    send("after the menu").expect("the message goes in once the menu is closed");
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:after the menu"],
    );
    assert_eq!(
        fs::read_to_string(&fixture.received_prompt).unwrap(),
        "after the menu\n"
    );
    fixture.stop(label);
}

/// Codex 0.180.0 opens a startup model migration menu without reporting OSC
/// 7501 `blocked` when a superseded model comes from the user's own config
/// (#5173). The Host raises `input_required`, refuses `dure send` (normal and
/// `--ignore-draft`) so nothing confirms option 1, and lets a waiting send
/// through once the person answers `2` without leaving `2` as a draft.
#[test]
fn a_codex_model_migration_menu_raises_input_required_and_holds_dure_send_until_answered() {
    let script = concat!(
        "stty -echo -icanon min 1 time 0; ",
        "printf '\\033[2J\\033[H\\r\\n  Meet GPT-6 Sol\\r\\n\\r\\n",
        "  Our latest Sol is more intelligent.\\r\\n\\r\\n",
        "› 1. Try new model\\r\\n  2. Use existing model\\r\\n\\r\\n",
        "  enter/esc confirm · ctrl+c quit'; ",
        "choice=$(dd bs=1 count=1 2>/dev/null); ",
        "if [ \"$choice\" = \"2\" ]; then printf 'KEPT_EXISTING_MODEL\\n' >> \"$1\"; ",
        "else printf 'UNEXPECTED_CHOICE:%s\\n' \"$choice\" >> \"$1\"; fi; ",
        "stty icanon; ",
        "printf '\\033]7501;state=idle:app=codex\\007\\033[2J\\033[H",
        "› Ask Codex to do anything\\r\\n'; ",
        "while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; ",
        "printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done",
    );
    let label = "codex-migration";
    let fixture = UnixAgentPromptFixture::with_launch(
        label,
        script,
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "codex",
        |request| request,
    );
    // Matches codex-native-driver reporting ready on `initialize`.
    assert_eq!(
        fixture.report(fixture.waiting_report(None)),
        AgentStateReportOutcome::Applied
    );
    wait_for_screen_text(fixture.created.session(), &["Use existing model"]);

    let descriptor = fixture.created.session().descriptor();
    let deadline = Instant::now() + STATE_WAIT;
    let raised = loop {
        let state = super::background_work::observe(&fixture.discovery_root, descriptor)
            .agent_runtime_state
            .unwrap();
        if state.attention == hmux_client::AgentRuntimeAttention::InputRequired
            || Instant::now() >= deadline
        {
            break state;
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        raised.attention,
        hmux_client::AgentRuntimeAttention::InputRequired
    );
    assert_eq!(
        raised.input_reason,
        Some(hmux_client::AgentInputReason::TerminalDialog)
    );

    // Both normal `dure send` and `--ignore-draft` refuse without writing a byte.
    let mut writer = fixture.writer();
    let refused = writer
        .send_draft_guarded_command_input_confirmed(
            "into migration".into(),
            true,
            Duration::ZERO,
            Duration::from_secs(5),
        )
        .expect_err("draft-guarded send must refuse while migration menu is open");
    assert_eq!(refused.code(), "hmux_input_draft_pending");
    assert_eq!(refused.delivery_state(), "not_written");

    let refused_over_draft = writer
        .send_over_draft_command_input_confirmed(
            "into migration".into(),
            true,
            Duration::ZERO,
            Duration::from_secs(5),
        )
        .expect_err("--ignore-draft must still refuse while migration menu is open");
    assert_eq!(refused_over_draft.code(), "hmux_input_draft_pending");
    assert_eq!(refused_over_draft.delivery_state(), "not_written");

    // Start a waiting guarded send, then answer `2` as the person.
    let (done_tx, done_rx) = mpsc::channel();
    let sender = thread::spawn(move || {
        let outcome = writer
            .send_draft_guarded_command_input_confirmed(
                "after the menu".into(),
                true,
                Duration::from_secs(10),
                Duration::from_secs(15),
            )
            .map(|receipt| receipt.draft_guarded());
        let _ = done_tx.send(outcome);
        let _ = writer.detach();
    });
    thread::sleep(Duration::from_millis(200));
    fixture.created.session().send_input(b"2".to_vec()).unwrap();

    let delivered = done_rx
        .recv_timeout(STATE_WAIT)
        .expect("waiting guarded send must deliver once the migration menu closes")
        .expect("guarded send must succeed after answering 2");
    sender.join().unwrap();
    assert!(delivered);
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:after the menu"],
    );
    assert_eq!(
        fs::read_to_string(&fixture.received_prompt).unwrap(),
        "KEPT_EXISTING_MODEL\nafter the menu\n"
    );
    let settled = super::background_work::observe(&fixture.discovery_root, descriptor)
        .agent_runtime_state
        .unwrap();
    assert_eq!(settled.attention, hmux_client::AgentRuntimeAttention::None);
    assert_eq!(settled.input_reason, None);
    fixture.stop(label);
}

/// Real Antigravity 1.6.4 screen fixture: draws `/model` on `$1.model`, draws
/// the real 1.6.4 quota-limit menu (with `> Add AI credits` selected) on
/// `$1.limit`, writes `$1.browser_opened` if Enter or text arrives while the
/// limit menu is open, records `$1.arrow_seen` on an arrow key without closing
/// the menu, closes the menu cleanly ONLY on bare Escape (`0x1b`) with nothing
/// chosen, then reads subsequent prompts line-by-line into `$1`.
fn antigravity_164_limit_menu_script() -> String {
    let python = crate::published_process::python3();
    let body = r#"
import os, select, sys, termios, time, tty

base = sys.argv[1]
fd = sys.stdin.fileno()
saved = termios.tcgetattr(fd)
rule = "\u2500" * 80
err = "\x1b]7501;state=error:app=antigravity\x07"

model_menu = "\r\n".join([
    "Switch Model",
    "",
    "  Search:",
    "          " + "\u2500" * 20,
    "",
    "> Gemini 4 Neon     (current \u00b7 512K)",
    "  Gemini 4 Carbon",
    "",
    "Keyboard: \u2191/\u2193 Navigate  \u2190/\u2192 Effort  enter Select  esc Go Back",
    "",
    "                                                            Gemini 4 Neon \u00b7 high",
])
limit_menu = "\r\n".join([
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
    "Keyboard: \u2191/\u2193 Navigate  enter Select  esc Close",
    "",
    "                                                       auto \u00b7 Gemini Neon \u00b7 high",
])
at_rest = "? for shortcuts                                             Gemini 4 Neon \u00b7 high"

def draw(below):
    sys.stdout.write(f"\x1b[2J\x1b[H{err}\r\n{rule}\r\n>\r\n{rule}\r\n{below}\x1b[3;3H")
    sys.stdout.flush()

def touch(suffix, content=""):
    with open(f"{base}.{suffix}", "w") as handle:
        handle.write(content)

try:
    tty.setraw(fd)
    draw(at_rest)
    shown_model = False
    while not os.path.exists(f"{base}.limit"):
        if not shown_model and os.path.exists(f"{base}.model"):
            shown_model = True
            draw(model_menu)
        time.sleep(0.02)
    draw(limit_menu)
    menu_bytes = bytearray()
    while True:
        chunk = os.read(fd, 64)
        if not chunk:
            sys.exit(0)
        menu_bytes.extend(chunk)
        touch("menu_bytes", menu_bytes.hex())
        if chunk == b"\x1b":
            ready, _, _ = select.select([fd], [], [], 0.06)
            if not ready:
                break
            chunk += os.read(fd, 64)
            menu_bytes.extend(chunk[1:])
            touch("menu_bytes", menu_bytes.hex())
        if b"\x1b[B" in chunk or b"\x1b[A" in chunk:
            touch("arrow_seen")
            continue
        if b"\r" in chunk or b"\n" in chunk:
            touch("browser_opened", "selected-add-ai-credits")
            continue
        touch("text_typed", chunk.hex())

    draw(at_rest)
    touch("menu_closed")
    buf = bytearray()
    while True:
        chunk = os.read(fd, 256)
        if not chunk:
            break
        buf.extend(chunk)
        while b"\r" in buf or b"\n" in buf:
            idx = min(i for i in (buf.find(b"\r"), buf.find(b"\n")) if i >= 0)
            line = buf[:idx].decode("utf-8", "replace")
            del buf[:idx + 1]
            if line:
                with open(base, "a") as out:
                    out.write(line + "\n")
                sys.stdout.write(f"AGENT_PROMPT_CONSUMED:{line}\r\n")
                sys.stdout.flush()
finally:
    termios.tcsetattr(fd, termios.TCSADRAIN, saved)
"#;
    format!(
        "exec '{python}' -c '{}' \"$1\"",
        body.replace('\'', "'\\''")
    )
}

/// Real Antigravity 1.6.4 screen test (#5049): `/model` never opens the limit
/// menu or accepts Escape; the real 1.6.4 `"Quota limit reached"` menu refuses
/// prompts, closes cleanly on bare Escape alone (choosing nothing and opening
/// no browser), clears `limit_menu_since_unix_ms`, and lets waiting messages
/// go in strictly in order.
#[test]
fn antigravity_164_limit_menu_closes_with_escape_only_and_never_opens_browser() {
    let label = "agy-164-limit-menu";
    let script = antigravity_164_limit_menu_script();
    let fixture = UnixAgentPromptFixture::with_launch(
        label,
        &script,
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "antigravity",
        |request| request,
    );
    let mut report = fixture.waiting_report(Some(label));
    report.conversation_identity.as_mut().unwrap().provider_id = "antigravity".into();
    report.attention = hmux_client::AgentRuntimeAttention::Error;
    assert_eq!(fixture.report(report), AgentStateReportOutcome::Applied);
    let expected = ProviderConversationIdentitySeed::new("antigravity", label).unwrap();
    let descriptor = fixture.created.session().descriptor().clone();
    let catalog = LocalSessionCatalog::new(&fixture.discovery_root);
    let fence = descriptor.fence().unwrap();
    let limit_menu_since = || {
        super::background_work::observe(&fixture.discovery_root, &descriptor)
            .agent_runtime_state
            .unwrap()
            .limit_menu_since_unix_ms
    };
    let send = |message: &str| {
        let mut surface = fixture.surface();
        let outcome = surface.send_existing_idle_agent_prompt_confirmed(
            message.into(),
            &expected,
            Duration::from_secs(3),
        );
        surface.detach().unwrap();
        outcome
    };

    // 1. `/model` menu is never dismissed as a limit menu.
    fs::write(fixture.marker("model"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["esc Go Back"]);
    assert_eq!(limit_menu_since(), None);
    assert_eq!(
        hmux_client::dismiss_local_limit_menu(
            &catalog,
            &fence,
            Duration::from_secs(3),
            Duration::from_secs(2),
        )
        .unwrap(),
        hmux_client::LimitMenuDismissOutcome::Refused(
            hmux_client::DismissLimitMenuRefusal::NotOpen
        )
    );

    // 2. Real 1.6.4 `"Quota limit reached"` menu publishes `limit_menu_since_unix_ms`
    // and refuses agent prompts without choosing anything.
    fs::write(fixture.marker("limit"), b"").unwrap();
    wait_for_screen_text(
        fixture.created.session(),
        &["Wait until quota resets 9:38 PM", "esc Close"],
    );
    let deadline = Instant::now() + STATE_WAIT;
    while limit_menu_since().is_none() {
        assert!(
            Instant::now() < deadline,
            "Host never published limit_menu_since_unix_ms for 1.6.4 limit menu"
        );
        thread::sleep(Duration::from_millis(25));
    }
    let refused = send("must not buy credits").expect_err("limit menu must refuse prompts");
    assert_eq!(refused.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(refused.delivery_state(), "not_written");
    assert!(!fixture.marker("browser_opened").exists());

    // 3. Guarded dismiss writes ONLY bare Escape (0x1b), closes the menu,
    // selects nothing, and opens no browser.
    let outcome = hmux_client::dismiss_local_limit_menu(
        &catalog,
        &fence,
        Duration::from_secs(3),
        Duration::from_secs(3),
    )
    .unwrap();
    assert_eq!(outcome, hmux_client::LimitMenuDismissOutcome::Closed);
    wait_for_path(&fixture.marker("menu_closed"));
    assert_eq!(
        fs::read_to_string(fixture.marker("menu_bytes")).unwrap(),
        "1b",
        "dismiss must write only bare Escape, never Enter or text"
    );
    assert!(
        !fixture.marker("browser_opened").exists(),
        "Add AI credits must never be selected"
    );
    assert!(!fixture.marker("text_typed").exists());
    assert_eq!(limit_menu_since(), None);

    // 4. Waiting messages now go in strictly in order.
    send("first after reset").expect("first message goes in after Escape closes menu");
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:first after reset"],
    );
    let mut after_first = fixture.waiting_report(Some(label));
    after_first
        .conversation_identity
        .as_mut()
        .unwrap()
        .provider_id = "antigravity".into();
    after_first.turn_completed = true;
    assert_eq!(
        fixture.report(after_first),
        AgentStateReportOutcome::Applied
    );
    send("second after reset").expect("second message goes in after the first");
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:second after reset"],
    );
    assert_eq!(
        fs::read_to_string(&fixture.received_prompt).unwrap(),
        "first after reset\nsecond after reset\n"
    );
    fixture.stop(label);
}

/// Real Antigravity 1.6.4 screen test (#5049): once a person types a key into
/// the limit menu (e.g. moving selection with ArrowDown), the Host refuses to
/// press Escape during the 60-second quiet window and leaves the menu untouched.
#[test]
fn antigravity_164_limit_menu_refuses_escape_while_person_is_active() {
    let label = "agy-164-person-active";
    let script = antigravity_164_limit_menu_script();
    let fixture = UnixAgentPromptFixture::with_launch(
        label,
        &script,
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "antigravity",
        |request| request,
    );
    let mut report = fixture.waiting_report(Some(label));
    report.conversation_identity.as_mut().unwrap().provider_id = "antigravity".into();
    report.attention = hmux_client::AgentRuntimeAttention::Error;
    assert_eq!(fixture.report(report), AgentStateReportOutcome::Applied);
    let descriptor = fixture.created.session().descriptor().clone();
    let catalog = LocalSessionCatalog::new(&fixture.discovery_root);
    let fence = descriptor.fence().unwrap();

    fs::write(fixture.marker("limit"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["esc Close"]);

    // Person navigates inside the menu.
    fixture
        .created
        .session()
        .send_input(b"\x1b[B".to_vec())
        .unwrap();
    wait_for_path(&fixture.marker("arrow_seen"));

    let outcome = hmux_client::dismiss_local_limit_menu(
        &catalog,
        &fence,
        Duration::from_secs(3),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(
        outcome,
        hmux_client::LimitMenuDismissOutcome::Refused(
            hmux_client::DismissLimitMenuRefusal::PersonActive
        )
    );
    assert!(!fixture.marker("menu_closed").exists());
    assert!(!fixture.marker("browser_opened").exists());
    assert_eq!(
        fs::read_to_string(fixture.marker("menu_bytes")).unwrap(),
        "1b5b42",
        "only the person's ArrowDown reached the menu; no Escape was written"
    );
    fixture.stop(label);
}

/// The program closed its dialog and reported rest, but the Host's output
/// reader has not applied that yet, so the Host still sees the dialog. The
/// person's Up and Enter then reach the program's prompt and may start a
/// turn, so they must not count as the dialog's answer. The person's write
/// settles first, and the waiting brief is refused instead of being typed
/// into that turn.
#[test]
fn keys_after_a_dialog_closed_unseen_are_not_its_answer() {
    let hooks = tempfile::tempdir().unwrap();
    let hold = hooks.path().join("output.hold");
    let runtime = hooked_runtime(
        hooks.path(),
        &[("HMUX_RUNTIME_TEST_PTY_OUTPUT_HOLD_MARKER", &hold)],
    );
    let fixture =
        UnixAgentPromptFixture::with_runtime("closed-unseen", &dialog_provider(), &runtime);
    fixture.report_waiting_with_identity(None);
    fs::write(fixture.marker("open"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_OPEN"]);

    let mut surface = fixture.surface();
    let sender = thread::spawn(move || {
        let outcome =
            surface.send_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(10));
        let _ = surface.detach();
        outcome
    });
    thread::sleep(Duration::from_millis(300));
    fs::write(&hold, b"hold").unwrap();
    fs::write(fixture.marker("close"), b"").unwrap();
    wait_for_path(&fixture.marker("closed"));
    let session = fixture.created.session();
    session.send_input(b"\x1b[A".to_vec()).unwrap();
    thread::sleep(Duration::from_millis(100));
    session.send_input(b"\r".to_vec()).unwrap();
    fs::remove_file(&hold).unwrap();

    let refused = sender
        .join()
        .unwrap()
        .expect_err("keys after the dialog closed start the person's turn");
    assert_eq!(refused.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(refused.delivery_state(), "not_written");
    wait_for_screen_text(fixture.created.session(), &["DIALOG_CLOSED"]);
    thread::sleep(Duration::from_millis(200));
    assert!(
        !fs::read_to_string(&fixture.received_prompt)
            .unwrap_or_default()
            .contains("the brief"),
        "the brief never reached the person's turn"
    );
    fixture.stop("closed-unseen");
}

/// A dialog nobody closes holds a fresh brief until its budget runs out. It
/// is then refused as a wait that ran out, never later, and nothing reaches
/// the program.
#[test]
fn a_fresh_brief_behind_a_dialog_that_never_closes_ends_at_its_budget() {
    let fixture = UnixAgentPromptFixture::with_provider_script("fresh-never", &dialog_provider());
    fixture.report_waiting_with_identity(None);
    fs::write(fixture.marker("open"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_OPEN"]);

    // The client keeps a margin of its timeout for the receipt, a second from
    // a timeout of four seconds up, and gives the Host the rest as the
    // brief's wait.
    let timeout = Duration::from_secs(4);
    let budget = timeout - hmux_client::agent_prompt_receipt_margin(timeout);
    let mut surface = fixture.surface();
    let started = Instant::now();
    let refused = surface
        .send_fresh_agent_prompt_confirmed("must not answer the dialog".into(), timeout)
        .expect_err("a dialog that never closes must refuse the brief");
    let elapsed = started.elapsed();
    // The Host's own refusal, not the client giving up on its receipt: a
    // Host that held the brief past the client's timeout would leave the
    // client to report its own timeout instead, on any runner.
    assert_eq!(refused.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(refused.delivery_state(), "not_written");
    surface.detach().unwrap();
    assert!(
        elapsed >= budget,
        "refused after {elapsed:?} for a {budget:?} wait"
    );
    fs::write(fixture.marker("close"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_CLOSED"]);
    thread::sleep(Duration::from_millis(200));
    assert!(
        !fixture.received_prompt.exists(),
        "the refused brief never reached the program"
    );
    fixture.stop("fresh-never");
}

/// The program drew its dialog and reported it, but the Host's output reader
/// has not run yet: the bytes still sit in the PTY. A prompt to the running
/// conversation reads them before it decides, so it is refused instead of
/// answering the dialog, and is written once the program reports it closed.
#[test]
fn an_agent_prompt_reads_a_dialog_still_pending_in_the_pty_before_it_writes() {
    let hooks = tempfile::tempdir().unwrap();
    let hold = hooks.path().join("output.hold");
    let runtime = hooked_runtime(
        hooks.path(),
        &[("HMUX_RUNTIME_TEST_PTY_OUTPUT_HOLD_MARKER", &hold)],
    );
    let fixture =
        UnixAgentPromptFixture::with_runtime("pending-dialog", &dialog_provider(), &runtime);
    let conversation_id = "conversation-pending-dialog";
    fixture.report_waiting(conversation_id);
    let expected = ProviderConversationIdentitySeed::new("codex", conversation_id).unwrap();

    fs::write(&hold, b"hold").unwrap();
    fs::write(fixture.marker("open"), b"").unwrap();
    wait_for_path(&fixture.marker("drawn"));
    let mut surface = fixture.surface();
    let refused = surface
        .send_existing_idle_agent_prompt_confirmed(
            "must not answer the dialog".into(),
            &expected,
            Duration::from_secs(3),
        )
        .expect_err("a dialog still unread in the PTY must refuse the prompt");
    assert_eq!(refused.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(refused.delivery_state(), "not_written");
    surface.detach().unwrap();

    fs::remove_file(&hold).unwrap();
    fs::write(fixture.marker("close"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_CLOSED"]);
    let mut surface = fixture.surface();
    surface
        .send_existing_idle_agent_prompt_confirmed(
            "after the dialog".into(),
            &expected,
            Duration::from_secs(3),
        )
        .expect("the prompt is admitted once the program reports the dialog closed");
    surface.detach().unwrap();
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:after the dialog"],
    );
    assert_eq!(
        fs::read_to_string(&fixture.received_prompt).unwrap(),
        "after the dialog\n",
        "the refused prompt never reached the program"
    );
    fixture.stop("pending-dialog");
}

/// A guarded send settles output the reader has not applied yet, and the
/// terminal model fails on it. That failure retires viewport attachments,
/// which takes the attach gate. A conversation-fenced stop holds that gate
/// while it waits for the input frame, so the send reports the failure only
/// after it releases the frame, and both return.
#[test]
fn a_settle_that_stops_the_terminal_model_never_wedges_a_fenced_stop() {
    let hooks = tempfile::tempdir().unwrap();
    let hold = hooks.path().join("output.hold");
    let pause = hooks.path().join("read.pause");
    let fault = hooks.path().join("mutation.fault");
    let runtime = hooked_runtime(
        hooks.path(),
        &[
            ("HMUX_RUNTIME_TEST_PTY_OUTPUT_HOLD_MARKER", &hold),
            (
                "HMUX_RUNTIME_TEST_PTY_READ_BEFORE_INGEST_PAUSE_MARKER",
                &pause,
            ),
            ("HMUX_RUNTIME_TEST_TERMINAL_MUTATION_FAULT_MARKER", &fault),
        ],
    );
    let fixture = UnixAgentPromptFixture::with_runtime(
        "settle-stop",
        "stty -echo; while [ ! -e \"$1.go\" ]; do sleep 0.02; done; \
         printf 'UNREAD_OUTPUT\\r\\n'; : > \"$1.written\"; exec sleep 120",
        &runtime,
    );
    let conversation_id = "conversation-settle-stop";
    fixture.report_waiting(conversation_id);
    let mut viewport = TerminalSurfaceAttachment::from_connection(
        fixture
            .created
            .session()
            .connect_with_options(TerminalSurfaceAttachment::connection_options(
                TerminalSurfaceAccess::ReadOnly,
                None,
            ))
            .unwrap(),
    )
    .unwrap();
    let mut agent = fixture.writer();

    // The provider writes while the output reader is held, then the guarded
    // send's settle reads those bytes and pauses before applying them.
    fs::write(&hold, b"hold").unwrap();
    fs::write(fixture.marker("go"), b"").unwrap();
    wait_for_path(&fixture.marker("written"));
    fs::write(&fault, b"fail-next-mutation").unwrap();
    fs::write(pause.with_extension("arm"), b"arm").unwrap();
    let (send_done, send_finished) = mpsc::channel();
    let sender = thread::spawn(move || {
        let outcome = agent
            .send_draft_guarded_command_input_confirmed(
                "lane report".into(),
                true,
                Duration::ZERO,
                Duration::from_secs(20),
            )
            .map(|receipt| receipt.draft_guarded())
            .map_err(|error| error.code().to_string());
        let _ = send_done.send(outcome);
        let _ = agent.detach();
    });
    wait_for_path(&pause);
    fs::remove_file(&hold).unwrap();

    // The fenced stop takes the attach gate and waits behind the paused send.
    let descriptor = fixture.created.session().descriptor().clone();
    let stopper = ManagedSessionStopper::new(&fixture.runtime, &fixture.cwd)
        .with_discovery_root(&fixture.discovery_root);
    let (stop_done, stop_finished) = mpsc::channel();
    let stop = thread::spawn(move || {
        let outcome = stopper
            .stop(
                exact_managed_stop_request("settle-stop-fenced", &descriptor)
                    .with_expected_conversation(
                        ManagedStopConversationFence::new(
                            "codex",
                            Some(conversation_id.to_string()),
                        )
                        .unwrap(),
                    )
                    .unwrap(),
            )
            .map(|receipt| receipt.outcome())
            .map_err(|error| error.to_string());
        let _ = stop_done.send(outcome);
    });
    thread::sleep(Duration::from_secs(1));
    fs::write(pause.with_extension("release"), b"release").unwrap();

    let sent = send_finished
        .recv_timeout(STATE_WAIT)
        .expect("the guarded send wedged behind the fenced stop");
    let stopped = stop_finished
        .recv_timeout(STATE_WAIT)
        .expect("the fenced stop wedged behind the guarded send");
    sender.join().unwrap();
    stop.join().unwrap();
    // The send held the PTY I/O lock from its settle through its write, so
    // the stop's termination came after it. Every surface is a viewport
    // attachment, so the failure retired the sender's own as well and its
    // receipt may not have arrived: either way, the send returned.
    assert!(
        matches!(
            sent.as_ref().map_err(String::as_str),
            Ok(true) | Err("hmux_terminal_input_outcome_unknown")
        ),
        "{sent:?}"
    );
    assert_eq!(stopped, Ok(ManagedStopOutcome::Stopped));
    assert!(
        !fault.exists(),
        "the terminal model failed on the settled read"
    );
    // The settle's report ran once the frame was released: it retired the
    // viewport attachment, for good, with its reason.
    let retirement = loop {
        if let Err(error) = viewport.read_event() {
            break error;
        }
    };
    assert!(
        matches!(
            retirement,
            hmux_client::ClientError::HostRefused {
                code: hmux_client::HostErrorCode::TransportClosed,
                ..
            }
        ),
        "{retirement}"
    );
}

/// The output reader holds the input frame while it applies what the provider
/// wrote. A stop that needs an idle provider doesn't wait for that frame: the
/// Host refuses it as a changed runtime, though a client that looks again
/// reads the same state as before. Once the frame is free, the stop goes
/// through at a fresh reading (#4040).
#[test]
fn an_idle_stop_is_refused_while_the_output_reader_holds_the_input_frame() {
    let hooks = tempfile::tempdir().unwrap();
    let pause = hooks.path().join("read.pause");
    let runtime = hooked_runtime(
        hooks.path(),
        &[(
            "HMUX_RUNTIME_TEST_PTY_READ_BEFORE_INGEST_PAUSE_MARKER",
            &pause,
        )],
    );
    let fixture = UnixAgentPromptFixture::with_runtime(
        "held-frame-stop",
        "stty -echo; while [ ! -e \"$1.go\" ]; do sleep 0.02; done; \
         printf 'LATE_OUTPUT\\r\\n'; exec sleep 120",
        &runtime,
    );
    fixture.report_waiting("conversation-held-frame-stop");
    let descriptor = fixture.created.session().descriptor().clone();
    let read = || {
        let observer = LocalSessionObserver::connect(
            &LocalSessionCatalog::new(&fixture.discovery_root),
            &SessionSelector::new(
                &descriptor.session_id,
                Some(descriptor.workspace_id.clone()),
            ),
            ObserverAttachOptions::default(),
        )
        .unwrap();
        let snapshot = observer.attachment().initial_snapshot.clone();
        observer.detach().unwrap();
        let state = snapshot.agent_runtime_state.unwrap();
        ManagedStopQuiescenceFence::new(
            state.terminal_epoch,
            state.revision.parse().unwrap(),
            snapshot.sequence_through.parse().unwrap(),
        )
        .unwrap()
    };
    let stop = |stop_id: &str, fence: ManagedStopQuiescenceFence| {
        ManagedSessionStopper::new(&fixture.runtime, &fixture.cwd)
            .with_discovery_root(&fixture.discovery_root)
            .stop(
                exact_managed_stop_request(stop_id, &descriptor)
                    .with_expected_quiescence(fence)
                    .unwrap(),
            )
    };

    let idle = read();
    fs::write(pause.with_extension("arm"), b"arm").unwrap();
    fs::write(fixture.marker("go"), b"").unwrap();
    wait_for_path(&pause);
    let refused = stop("held-frame-refused", idle.clone()).unwrap_err();
    assert_eq!(read(), idle, "nothing changed for whoever looks again");
    assert!(refused.is_definitive_managed_stop_refusal(), "{refused}");
    assert_eq!(
        refused.managed_stop_refusal_reason(),
        Some(hmux_client::ManagedStopRefusalReason::RuntimeChanged),
        "{refused}"
    );

    fs::write(pause.with_extension("release"), b"release").unwrap();
    wait_for_screen_text(fixture.created.session(), &["LATE_OUTPUT"]);
    let stopped = stop("held-frame-free", read()).unwrap();
    assert_eq!(stopped.outcome(), ManagedStopOutcome::Stopped);
}
