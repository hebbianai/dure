//! A fresh brief whose Enter reached the program before its prompt took keys
//! (#2360). The program keeps the text it read that early but drops its
//! Enter, as Claude Code does, then shows its prompt at rest. The Host writes
//! that Enter again, once: the program takes the brief once, and its text is
//! never typed twice. A brief that reached a resting prompt is left alone.

use super::*;

const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";
/// Past the Host's wait for the brief's Enter and its tick.
const PAST_THE_WAIT: Duration = Duration::from_secs(12);

/// Keeps the text of a line typed before its prompt is up but drops its
/// Enter, then shows its prompt with that text on the line, reports itself at
/// rest, and takes the line at the next Enter.
fn typeahead_provider() -> String {
    format!(
        "stty -echo; \
         IFS= read -r early; \
         printf 'PROMPT> %s{IDLE}' \"$early\"; \
         IFS= read -r rest; \
         printf '%s%s\\n' \"$early\" \"$rest\" >> \"$1\"; \
         printf '\\r\\nAGENT_PROMPT_CONSUMED:%s%s\\r\\n' \"$early\" \"$rest\"; \
         while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
    )
}

/// Shows its prompt at rest first, then takes every line it reads.
fn resting_provider() -> String {
    format!(
        "stty -echo; printf 'READY{IDLE}'; \
         while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
    )
}

fn received(fixture: &UnixAgentPromptFixture) -> String {
    fs::read_to_string(&fixture.received_prompt).unwrap_or_default()
}

fn screen(fixture: &UnixAgentPromptFixture) -> String {
    let snapshot = fixture.created.session().read_screen(None).unwrap();
    String::from_utf8_lossy(&snapshot.repaint_bytes).into_owned()
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + PAST_THE_WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn sends_the_brief(fixture: &UnixAgentPromptFixture) {
    fixture.report_waiting_with_identity(None);
    let mut surface = fixture.surface();
    surface
        .send_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(5))
        .unwrap();
    let _ = surface.detach();
}

#[test]
fn a_brief_whose_enter_came_before_the_prompt_is_submitted_once() {
    let fixture =
        UnixAgentPromptFixture::with_provider_script("brief-early", &typeahead_provider());
    sends_the_brief(&fixture);
    wait_until("the prompt never showed the brief", || {
        screen(&fixture).contains("PROMPT> the brief")
    });
    assert_eq!(
        received(&fixture),
        "",
        "the program dropped the brief's Enter"
    );

    wait_until("the Host never wrote the brief's Enter", || {
        received(&fixture) == "the brief\n"
    });
    thread::sleep(PAST_THE_WAIT);
    assert_eq!(
        received(&fixture),
        "the brief\n",
        "the brief is taken once, its text never typed twice"
    );
    fixture.stop("brief-early");
}

#[test]
fn a_brief_that_reached_a_resting_prompt_gets_no_second_enter() {
    let fixture = UnixAgentPromptFixture::with_provider_script("brief-rested", &resting_provider());
    wait_until("the prompt never came up", || {
        screen(&fixture).contains("READY")
    });
    sends_the_brief(&fixture);
    wait_until("the brief never reached the program", || {
        received(&fixture) == "the brief\n"
    });
    // No provider report follows, as for a provider slow to report its turn:
    // the brief's Enter still waits, and the Host writes nothing more.
    thread::sleep(PAST_THE_WAIT);
    assert_eq!(received(&fixture), "the brief\n");
    fixture.stop("brief-rested");
}
