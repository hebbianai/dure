//! A fresh brief whose Enter reached the program before its prompt took keys
//! (#2360). The program keeps the text it read that early but drops its
//! Enter, as Claude Code does, then shows its prompt at rest. The Host writes
//! that Enter again, once: the program takes the brief once, and its text is
//! never typed twice. A brief that reached a resting prompt is left alone.
//!
//! A `dure send` waits behind such an Enter (#2361): typed while the Enter is
//! unread, its text would join the brief's line, its own Enter could be
//! dropped too, and its keys would leave the brief to the person. The Host's
//! Enter reaches the program at rest, and the send waits on until the
//! program reports the brief taken up. The Host's bound (10 s, from the
//! Host's Enter or, for a program that never comes to rest, from the brief)
//! lets the send go when nothing reports.

use super::held_fresh_prompt::{TAKES_IT_UP_AFTER, guarded_send, reads_prompts, takes_it_up};
use super::*;

const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";
/// Past the Host's wait for the brief's Enter and its tick.
const PAST_THE_WAIT: Duration = Duration::from_secs(12);

/// Keeps the text of a line typed before its prompt is up but drops its
/// Enter, then shows its prompt with that text on the line, reports itself at
/// rest, and takes the line at the next Enter. It reports each line it took
/// taken up a while later (`takes_it_up`), as Claude reports work.
fn typeahead_provider() -> String {
    format!(
        "stty -echo; \
         IFS= read -r early; \
         printf 'PROMPT> %s{IDLE}' \"$early\"; \
         IFS= read -r rest; \
         printf '%s%s\\n' \"$early\" \"$rest\" >> \"$1\"; \
         printf '\\r\\nAGENT_PROMPT_CONSUMED:%s%s\\r\\n' \"$early\" \"$rest\"; \
         {}; {}",
        takes_it_up(),
        reads_prompts()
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

/// Takes every line it reads, and never reports a status.
fn silent_provider() -> &'static str {
    "stty -echo; \
     while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
     printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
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

/// Claude reported itself ready before its prompt took keys, and a `dure
/// send` comes right after the brief: it waits while the brief's Enter is
/// unread, the Host writes that Enter once, the program takes the brief
/// once, and once it reports the brief taken up the send is typed and taken
/// once, on a line of its own, with nothing left on the line.
#[test]
fn a_send_waits_behind_a_brief_whose_enter_came_before_the_prompt() {
    let fixture =
        UnixAgentPromptFixture::with_provider_script("brief-early-send", &typeahead_provider());
    sends_the_brief(&fixture);
    let (sender, send_finished) = guarded_send(&fixture);
    assert!(
        send_finished.recv_timeout(Duration::from_secs(1)).is_err(),
        "the send waits behind the brief's unread Enter"
    );
    // The Host's Enter comes after the rest and `BRIEF_SUBMIT_SETTLE` (3 s),
    // on a tick, and the program takes the brief.
    wait_until("the Host's Enter never submitted the brief", || {
        received(&fixture) == "the brief\n"
    });
    assert!(
        send_finished.recv_timeout(TAKES_IT_UP_AFTER / 3).is_err(),
        "the send waits until the program reports the brief taken up"
    );
    assert_eq!(received(&fixture), "the brief\n");
    // Its report comes `TAKES_IT_UP_AFTER` after it took the brief; the
    // Host's bound would let the send go only 10 s after the Host's Enter.
    assert_eq!(
        send_finished.recv_timeout(Duration::from_secs(6)),
        Ok(Ok(true)),
        "the program's report of the brief lets the send go, well before the bound"
    );
    sender.join().unwrap();
    wait_until("the program never took the brief and the send", || {
        received(&fixture) == "the brief\nthe send\n"
    });
    thread::sleep(PAST_THE_WAIT);
    assert_eq!(
        received(&fixture),
        "the brief\nthe send\n",
        "the Host wrote the brief's Enter once, and nothing more"
    );
    fixture.stop("brief-early-send");
}

/// A program that never comes to rest keeps a sender out only for the
/// Host's bound: the send waits, then goes as before, well within its own
/// wait, with no deadlock.
#[test]
fn a_send_waits_behind_an_unread_enter_only_so_long() {
    let fixture =
        UnixAgentPromptFixture::with_provider_script("brief-never-rests", silent_provider());
    sends_the_brief(&fixture);
    wait_until("the brief never reached the program", || {
        received(&fixture) == "the brief\n"
    });
    let (sender, send_finished) = guarded_send(&fixture);
    assert!(
        send_finished.recv_timeout(Duration::from_secs(2)).is_err(),
        "the send waits behind the brief's unread Enter"
    );
    assert_eq!(
        send_finished.recv_timeout(Duration::from_secs(15)),
        Ok(Ok(true)),
        "the send goes once the bound lapsed, before its own 20 s wait ends"
    );
    sender.join().unwrap();
    wait_until("the send never reached the program", || {
        received(&fixture) == "the brief\nthe send\n"
    });
    fixture.stop("brief-never-rests");
}
