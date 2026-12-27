//! A fresh agent's brief its sender left with the Host
//! (`hold_until_admitted`): it outlasts the sender's wait, is written once
//! the agent's start converges, at most once and never into a dialog, and
//! the person's own prompt ends it unwritten. A `dure send` meanwhile waits
//! and goes after it.

use std::sync::mpsc;

use hmux_client::{FreshAgentPromptDelivery, FreshPromptLetGoReason, FreshPromptProjection};

use super::*;

const BLOCKED: &str = "\\033]7501;state=blocked:kind=question:app=fixture\\007";
const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";
const WORKING: &str = "\\033]7501;state=working:app=fixture\\007";
const DONE: &str = "\\033]7501;state=done:app=fixture\\007";
/// How long the provider takes to report a prompt it read taken up.
pub(super) const TAKES_IT_UP_AFTER: Duration = Duration::from_secs(3);

/// Draws a dialog and reports it open once `$1.open` appears, reads nothing
/// until `$1.close` appears, reports it closed, then reads prompts.
fn dialog_provider() -> String {
    format!(
        "stty -echo; \
         while [ ! -e \"$1.open\" ]; do sleep 0.02; done; \
         printf 'DIALOG_OPEN{BLOCKED}\\r\\n'; \
         while [ ! -e \"$1.close\" ]; do sleep 0.02; done; \
         printf '{IDLE}DIALOG_CLOSED\\r\\n'; {}",
        reads_prompts()
    )
}

/// Reads prompts into `$1`, and reports each taken up, its work and then its
/// rest, `TAKES_IT_UP_AFTER` after it read it: Claude reports its work only
/// once it took the prompt up.
pub(super) fn reads_prompts() -> String {
    format!(
        "while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; {}; done",
        takes_it_up()
    )
}

/// Reports the prompt it just read taken up, `TAKES_IT_UP_AFTER` later.
pub(super) fn takes_it_up() -> String {
    format!(
        "sleep {}; printf '{WORKING}{DONE}'",
        TAKES_IT_UP_AFTER.as_secs()
    )
}

/// The brief sent with its hold, waiting at most `wait` for the start.
fn send_or_hold(
    surface: &mut TerminalSurfaceAttachment,
    prompt: &str,
    wait: Duration,
) -> Result<FreshAgentPromptDelivery, hmux_client::TerminalAgentPromptError> {
    surface.send_or_hold_fresh_agent_prompt_confirmed(prompt.into(), wait)
}

fn received(fixture: &UnixAgentPromptFixture) -> String {
    fs::read_to_string(&fixture.received_prompt).unwrap_or_default()
}

/// Waits until the Host tells a new reader `expected` of the brief left with
/// it.
fn wait_for_fresh_prompt(
    fixture: &UnixAgentPromptFixture,
    expected: Option<FreshPromptProjection>,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let surface = fixture.surface();
        let said = surface
            .initial_agent_runtime_state()
            .and_then(|state| state.fresh_prompt);
        let _ = surface.detach();
        if said == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the Host says {said:?} of the brief instead of {expected:?}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// A `dure send` from its own writer while the provider shows `what`, over
/// the person's draft or not (`--ignore-draft`): its guarded write waits,
/// unfinished, and nothing reaches the terminal. Its outcome comes back on
/// the channel returned.
pub(super) fn send_that_waits(
    fixture: &UnixAgentPromptFixture,
    what: &str,
    over_draft: bool,
) -> (thread::JoinHandle<()>, mpsc::Receiver<Result<bool, String>>) {
    let (sender, send_finished) = send_in_own_writer(fixture, over_draft);
    assert!(
        send_finished.recv_timeout(Duration::from_secs(2)).is_err(),
        "the send waits while {what} shows"
    );
    assert_eq!(received(fixture), "", "nothing reaches {what}");
    (sender, send_finished)
}

/// A `dure send` from its own writer, its draft-guarded write waiting 20 s
/// at most; its outcome comes back on the channel returned.
pub(super) fn guarded_send(
    fixture: &UnixAgentPromptFixture,
) -> (thread::JoinHandle<()>, mpsc::Receiver<Result<bool, String>>) {
    send_in_own_writer(fixture, false)
}

/// The same, over the person's unsubmitted draft (`--ignore-draft`) or not.
fn send_in_own_writer(
    fixture: &UnixAgentPromptFixture,
    over_draft: bool,
) -> (thread::JoinHandle<()>, mpsc::Receiver<Result<bool, String>>) {
    let mut writer = fixture.writer();
    let (send_done, send_finished) = mpsc::channel();
    let sender = thread::spawn(move || {
        let (draft_wait, timeout) = (Duration::from_secs(20), Duration::from_secs(40));
        let sent = if over_draft {
            writer.send_over_draft_command_input_confirmed(
                "the send".into(),
                true,
                draft_wait,
                timeout,
            )
        } else {
            writer.send_draft_guarded_command_input_confirmed(
                "the send".into(),
                true,
                draft_wait,
                timeout,
            )
        };
        let outcome = sent
            .map(|receipt| receipt.draft_guarded())
            .map_err(|error| error.code().to_string());
        let _ = send_done.send(outcome);
        let _ = writer.detach();
    });
    (sender, send_finished)
}

/// The person answers what the provider shows: `marker` lets it go on, and
/// it prints `shown` once it has.
pub(super) fn answer(fixture: &UnixAgentPromptFixture, marker: &str, shown: &str) {
    fs::write(fixture.marker(marker), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &[shown]);
}

/// The send was written, guarded, after the brief, once the provider
/// reported the brief taken up, and each reached the provider once.
pub(super) fn assert_the_brief_then_the_send(
    fixture: &UnixAgentPromptFixture,
    sender: thread::JoinHandle<()>,
    send_finished: &mpsc::Receiver<Result<bool, String>>,
) {
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:the brief"],
    );
    assert!(
        send_finished.recv_timeout(TAKES_IT_UP_AFTER / 3).is_err(),
        "the send waits until the provider reports the brief taken up"
    );
    assert_eq!(received(fixture), "the brief\n");
    assert_eq!(
        send_finished.recv_timeout(Duration::from_secs(15)),
        Ok(Ok(true)),
        "the send is written, guarded, once the provider took the brief up"
    );
    sender.join().unwrap();
    wait_for_screen_text(
        fixture.created.session(),
        &[
            "AGENT_PROMPT_CONSUMED:the brief",
            "AGENT_PROMPT_CONSUMED:the send",
        ],
    );
    thread::sleep(Duration::from_millis(300));
    assert_eq!(received(fixture), "the brief\nthe send\n");
}

/// The program keeps its dialog open past the sender's wait: the Host holds
/// the brief, answers a repeat of it as held, refuses another brief, and
/// writes the held one once the program reports the dialog closed.
#[test]
fn a_held_brief_outlasts_its_wait_and_is_written_once_the_dialog_closes() {
    let fixture = UnixAgentPromptFixture::with_provider_script("held-dialog", &dialog_provider());
    fixture.report_waiting_with_identity(None);
    fs::write(fixture.marker("open"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["DIALOG_OPEN"]);

    wait_for_fresh_prompt(&fixture, None);
    let mut surface = fixture.surface();
    let wait = Duration::from_secs(1);
    assert!(matches!(
        send_or_hold(&mut surface, "the brief", wait).unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    assert!(
        matches!(
            send_or_hold(&mut surface, "the brief", wait).unwrap(),
            FreshAgentPromptDelivery::Held(_)
        ),
        "the same brief sent again is the held one"
    );
    let other = send_or_hold(&mut surface, "another brief", wait)
        .expect_err("another brief cannot take the held one's place");
    assert_eq!(other.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(other.delivery_state(), "not_written");
    let _ = surface.detach();
    assert_eq!(received(&fixture), "", "nothing is typed into the dialog");
    wait_for_fresh_prompt(&fixture, Some(FreshPromptProjection::HELD));

    fs::write(fixture.marker("close"), b"").unwrap();
    wait_for_screen_text(
        fixture.created.session(),
        &["DIALOG_CLOSED", "AGENT_PROMPT_CONSUMED:the brief"],
    );
    thread::sleep(Duration::from_millis(300));
    assert_eq!(received(&fixture), "the brief\n");
    wait_for_fresh_prompt(&fixture, Some(FreshPromptProjection::WRITTEN));
    fixture.stop("held-dialog");
}

/// A `dure send` while a dialog the program reports open holds the brief,
/// as Claude Code's folder-trust question does: the send waits too, and once
/// the dialog closes the brief is written first and the send after it.
#[test]
fn a_send_during_a_dialog_follows_the_held_brief() {
    send_during_a_dialog("held-send", false);
}

/// The same with `--ignore-draft`, which goes over a draft but never into a
/// dialog (#2361).
#[test]
fn an_ignore_draft_send_during_a_dialog_follows_the_held_brief() {
    send_during_a_dialog("held-send-over-draft", true);
}

fn send_during_a_dialog(label: &str, over_draft: bool) {
    let fixture = UnixAgentPromptFixture::with_provider_script(label, &dialog_provider());
    fixture.report_waiting_with_identity(None);
    answer(&fixture, "open", "DIALOG_OPEN");

    let mut surface = fixture.surface();
    assert!(matches!(
        send_or_hold(&mut surface, "the brief", Duration::from_secs(1)).unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    let _ = surface.detach();
    let (sender, send_finished) = send_that_waits(&fixture, "the dialog", over_draft);

    answer(&fixture, "close", "DIALOG_CLOSED");
    assert_the_brief_then_the_send(&fixture, sender, &send_finished);
    fixture.stop(label);
}

/// `--ignore-draft` goes over text the person typed but has not submitted,
/// at once: its text joins that draft and its Enter sends both (#2361).
#[test]
fn an_ignore_draft_send_goes_over_the_persons_draft() {
    let fixture = UnixAgentPromptFixture::with_provider_script("over-draft", &dialog_provider());
    fixture.report_waiting_with_identity(None);
    answer(&fixture, "open", "DIALOG_OPEN");
    answer(&fixture, "close", "DIALOG_CLOSED");

    let mut person = fixture.writer();
    person
        .send_command_input_confirmed("half ".into(), false, Duration::from_secs(5))
        .unwrap();
    let _ = person.detach();
    // A whole-guard send is held by that draft: it is the person's.
    let mut guarded = fixture.writer();
    let held = guarded
        .send_draft_guarded_command_input_confirmed(
            "the send".into(),
            true,
            Duration::from_millis(500),
            Duration::from_secs(5),
        )
        .expect_err("a guarded send waits for the person's draft");
    assert_eq!(held.code(), "hmux_input_draft_pending");
    let _ = guarded.detach();
    let (sender, send_finished) = send_in_own_writer(&fixture, true);
    assert_eq!(
        send_finished.recv_timeout(Duration::from_secs(10)),
        Ok(Ok(true)),
        "a guarded write over the draft goes at once"
    );
    sender.join().unwrap();
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:half the send"],
    );
    assert_eq!(received(&fixture), "half the send\n");
    fixture.stop("over-draft");
}

/// A provider that has not reported itself ready, as Claude Code behind its
/// folder-trust prompt, holds the brief until its first report.
#[test]
fn a_held_brief_waits_for_the_providers_first_report() {
    let fixture = UnixAgentPromptFixture::new("held-unreported");
    let mut surface = fixture.surface();
    assert!(matches!(
        send_or_hold(&mut surface, "the brief", Duration::from_secs(1)).unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    let _ = surface.detach();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(received(&fixture), "");

    fixture.report_waiting_with_identity(None);
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:the brief"],
    );
    assert_eq!(received(&fixture), "the brief\n");
    fixture.stop("held-unreported");
}

/// A prompt the person submits in the terminal before the agent reported
/// anything takes the agent's first turn, which the provider's first report
/// shows: the held brief is dropped, never typed after it.
#[test]
fn the_persons_own_prompt_ends_a_held_brief_unwritten() {
    let fixture = UnixAgentPromptFixture::new("held-person");
    let mut surface = fixture.surface();
    assert!(matches!(
        send_or_hold(&mut surface, "the brief", Duration::from_secs(1)).unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    let _ = surface.detach();

    let mut writer = fixture.writer();
    writer
        .send_command_input_confirmed("my own".into(), true, Duration::from_secs(5))
        .unwrap();
    let _ = writer.detach();
    wait_for_screen_text(fixture.created.session(), &["AGENT_PROMPT_CONSUMED:my own"]);
    thread::sleep(Duration::from_millis(300));

    // The turn the person's prompt began, then its end.
    assert_eq!(
        fixture.report(AgentStateReport {
            activity: hmux_client::AgentRuntimeActivity::Working,
            working_ttl_ms: Some(60_000),
            ..fixture.waiting_report(None)
        }),
        AgentStateReportOutcome::Applied
    );
    fixture.report_waiting_with_identity(None);
    thread::sleep(Duration::from_secs(1));
    assert_eq!(received(&fixture), "my own\n");
    wait_for_fresh_prompt(
        &fixture,
        Some(FreshPromptProjection::let_go(
            FreshPromptLetGoReason::PersonPrompt,
        )),
    );
    fixture.stop("held-person");
}
