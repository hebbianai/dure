//! A `dure send` waits while a person's Enter hasn't started a turn: a panel
//! no program reports may stand where the prompt was. It is typed once the
//! prompt is back.

use super::held_fresh_prompt::send_that_waits;
use super::*;

/// Opens a panel at the first line typed at its prompt, gives the panel the
/// next line, and takes every later one at its prompt. It reports no status.
const OPENS_A_PANEL: &str = "stty -echo; \
     prompt() { printf '\\033[H\\033[2J> '; }; \
     prompt; IFS= read -r command; \
     printf '\\033[H\\033[2JPANEL_FOR:%s' \"$command\"; \
     IFS= read -r chosen; printf 'panel:%s\\n' \"$chosen\" >> \"$1\"; prompt; \
     while IFS= read -r line; do printf 'prompt:%s\\n' \"$line\" >> \"$1\"; prompt; done";

/// The person types `line` and presses Enter; the program then shows `shown`.
fn enters(fixture: &UnixAgentPromptFixture, line: &str, shown: &str) {
    let mut person = fixture.writer();
    person
        .send_command_input_confirmed(line.into(), true, Duration::from_secs(5))
        .unwrap();
    person.detach().unwrap();
    wait_for_screen_text(fixture.created.session(), &[shown]);
}

fn send_while_a_panel_is_open(label: &str, over_draft: bool) {
    let fixture = UnixAgentPromptFixture::with_provider_script(label, OPENS_A_PANEL);
    fixture.report_waiting(label);
    wait_for_screen_text(fixture.created.session(), &[">"]);
    enters(&fixture, "/model", "PANEL_FOR:/model");

    let (sender, send_finished) = send_that_waits(&fixture, "the panel", over_draft);

    enters(&fixture, "2", ">");
    assert_eq!(
        send_finished.recv_timeout(STATE_WAIT),
        Ok(Ok(true)),
        "the send goes once the prompt is back, though no report follows"
    );
    sender.join().unwrap();
    let received = || fs::read_to_string(&fixture.received_prompt).unwrap_or_default();
    let deadline = Instant::now() + STATE_WAIT;
    while received().lines().count() < 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(received(), "panel:2\nprompt:the send\n");
    fixture.stop(label);
}

#[test]
fn a_send_waits_for_the_panel_the_persons_enter_opened() {
    send_while_a_panel_is_open("person-enter-send", false);
}

/// The same with `--ignore-draft`, which goes over a draft only.
#[test]
fn an_ignore_draft_send_waits_for_the_panel_the_persons_enter_opened() {
    send_while_a_panel_is_open("person-enter-send-over-draft", true);
}

/// The first turn starts behind a panel. Its nested view takes Enter and
/// both Escapes before the terminal shows its first prompt (#3757).
#[test]
fn a_send_reaches_the_first_prompt_after_a_nested_panel_closes() {
    let label = "first-panel";
    let fixture = UnixAgentPromptFixture::with_provider_script(
        label,
        r#"stty -echo
           printf '\033[?25lReview list\r\n  Enter to review, Esc to close\033[2;80H'
           IFS= read -r choice
           stty raw -echo
           printf '\033[H\033[2JDetails'
           dd bs=1 count=1 >/dev/null 2>&1
           printf '\033[H\033[2JReview list'
           dd bs=1 count=1 >/dev/null 2>&1
           stty -raw -echo
           printf '\033[H\033[2J\033[3;1H\033[1m›\033[22m \033[2mAsk a question\033[0m\033[3;3H\033[?25h'
           while IFS= read -r line; do printf 'RECEIVED:%s\r\n' "$line"; done"#,
    );
    fixture.report_waiting(label);
    assert_eq!(
        fixture.report(AgentStateReport {
            activity: hmux_client::AgentRuntimeActivity::Working,
            ..fixture.waiting_report(Some(label))
        }),
        AgentStateReportOutcome::Applied
    );
    let session = fixture.created.session();
    wait_for_screen_text(session, &["Enter to review"]);
    session.send_input(b"\r".to_vec()).unwrap();
    wait_for_screen_text(session, &["Details"]);
    session.send_input(b"\x1b".to_vec()).unwrap();
    wait_for_screen_text(session, &["Review list"]);
    let (sender, finished) = send_that_waits(&fixture, "the review list", false);
    session.send_input(b"\x1b".to_vec()).unwrap();
    wait_for_screen_text(session, &["Ask a question"]);
    fixture.report_identified_completion(label, "first-turn");
    assert_eq!(finished.recv_timeout(STATE_WAIT), Ok(Ok(true)));
    sender.join().unwrap();
    wait_for_screen_text(session, &["RECEIVED:the send"]);
    fixture.stop(label);
}

/// An idle Codex session with no learned prompt frame takes Enter inside a
/// panel, then closes back to a `» Ask Codex to do anything` prompt without
/// starting a new turn. A waiting send is delivered once the prompt settles
/// (#5131).
#[test]
fn a_send_reaches_a_guillemet_codex_prompt_after_a_panel_enter_at_rest() {
    use hmux_host::local_protocol::ProgramStatusState;

    let label = "codex-guillemet-panel";
    let fixture = UnixAgentPromptFixture::with_provider_script(
        label,
        r#"stty -echo
           printf '\033[H\033[2J\033[?25lSelect model\r\n\r\n> 1. Default\r\n  2. Opus\r\n'
           (while :; do printf '\033]7501;state=idle:app=codex\007'; sleep 0.2; done) & resting=$!
           IFS= read -r choice
           kill $resting; wait $resting 2>/dev/null
           stty raw -echo
           printf '\033[H\033[2JDetails\r\n  Esc to close\033[?25l'
           dd bs=1 count=1 >/dev/null 2>&1
           stty -raw -echo
           rule='────────────────────────────────────────────────────────────────────────────────'
           printf '\033[H\033[2J\033[10;1H%s\r\n\033[1m»\033[22m \033[2mAsk Codex to do anything\033[0m\r\n%s\r\n  a-model\033[11;3H\033[?25h' "$rule" "$rule"
           while IFS= read -r line; do printf 'RECEIVED:%s\r\n' "$line"; done"#,
    );
    let session = fixture.created.session();
    wait_for_screen_text(session, &["Select model"]);
    fixture.report_waiting(label);
    let deadline = Instant::now() + STATE_WAIT;
    loop {
        let surface = fixture.surface();
        let state = surface
            .initial_agent_runtime_state()
            .and_then(|runtime| runtime.program_status.as_ref())
            .map(|status| status.state);
        surface.detach().unwrap();
        if state == Some(ProgramStatusState::Idle) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the program never showed Idle: {state:?}"
        );
        thread::sleep(Duration::from_millis(50));
    }
    session.send_input(b"\r".to_vec()).unwrap();
    wait_for_screen_text(session, &["Details"]);
    let (sender, finished) = send_that_waits(&fixture, "the open panel", false);
    session.send_input(b"\x1b".to_vec()).unwrap();
    wait_for_screen_text(session, &["Ask Codex to do anything"]);
    assert_eq!(
        finished.recv_timeout(STATE_WAIT),
        Ok(Ok(true)),
        "send should deliver once the idle guillemet prompt settles"
    );
    sender.join().unwrap();
    wait_for_screen_text(session, &["RECEIVED:the send"]);
    fixture.stop(label);
}
