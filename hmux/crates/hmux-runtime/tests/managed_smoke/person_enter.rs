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
        send_finished.recv_timeout(Duration::from_secs(15)),
        Ok(Ok(true)),
        "the send goes once the prompt is back, though no report follows"
    );
    sender.join().unwrap();
    let received = || fs::read_to_string(&fixture.received_prompt).unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(5);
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
