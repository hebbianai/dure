//! A first-run question the launch asked for, such as Claude Code's one-time
//! Code Mode question, which Claude 2.1.346 draws before it runs any hook or
//! reports any program status. The runtime reads the provider's own answer
//! from the account folder the launch selects; the Host raises the person's
//! wait while the provider stays silent past its grace, and only then.

use hmux_client::FreshAgentPromptDelivery;

use super::background_work::observe;
use super::held_fresh_prompt::{
    answer, assert_the_brief_then_the_send, reads_prompts, send_that_waits,
};
use super::*;

const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";
/// The Host's grace (`FIRST_RUN_PROMPT_GRACE`).
const GRACE: Duration = Duration::from_secs(8);
const YES: &str = r#"{"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":true}"#;

/// Draws its question and says nothing else until `$1.answer` appears, then
/// reports its program status at rest, as Claude does once it is past the
/// question, and reads prompts (`reads_prompts`).
fn questioning_provider() -> String {
    format!(
        "stty -echo; printf 'TURN_ON_FEATURE?\\r\\n'; \
         while [ ! -e \"$1.answer\" ]; do sleep 0.02; done; \
         printf '{IDLE}ANSWERED\\r\\n'; {}",
        reads_prompts()
    )
}

/// A Claude launch that asks for Code Mode on the account folder `account`.
/// The provider runs from a file named `claude`, so the Host's process scan
/// sees Claude start, which starts the grace, as it does for the real one.
fn code_mode_launch(label: &str, account: &std::path::Path) -> UnixAgentPromptFixture {
    let bin = account.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let provider = bin.join("claude");
    fs::write(&provider, questioning_provider()).unwrap();
    UnixAgentPromptFixture::with_launch(
        label,
        &format!("exec /bin/sh '{}' \"$1\"", provider.display()),
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "claude",
        |request| {
            request
                .with_provider_state_environment(
                    hmux_client::ProviderStateEnvironment::new(BTreeMap::from([(
                        "CLAUDE_CONFIG_DIR".to_owned(),
                        account.to_string_lossy().into_owned(),
                    )]))
                    .unwrap(),
                )
                .unwrap()
                .with_first_run_prompts(vec!["experimental_code_mode".into()])
                .unwrap()
        },
    )
}

/// The published wait: attention and the reason the Host raised it for.
fn wait_of(
    fixture: &UnixAgentPromptFixture,
) -> (
    hmux_client::AgentRuntimeAttention,
    Option<hmux_client::AgentInputReason>,
) {
    let snapshot = observe(
        &fixture.discovery_root,
        fixture.created.session().descriptor(),
    );
    let runtime = snapshot.agent_runtime_state.as_ref().unwrap();
    (runtime.attention, runtime.input_reason)
}

const RAISED: (
    hmux_client::AgentRuntimeAttention,
    Option<hmux_client::AgentInputReason>,
) = (
    hmux_client::AgentRuntimeAttention::InputRequired,
    Some(hmux_client::AgentInputReason::FirstRunPrompt),
);

fn wait_until_raised(fixture: &UnixAgentPromptFixture, raised: bool, within: Duration) {
    let deadline = Instant::now() + within;
    while (wait_of(fixture) == RAISED) != raised {
        assert!(
            Instant::now() < deadline,
            "the wait never became raised={raised}"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

/// An account that never said yes, and a provider silent past the grace:
/// the Host raises the wait, and the provider's first program status, once
/// the person answered, ends it.
#[test]
fn a_silent_provider_on_an_unanswered_account_waits_on_the_person_until_it_speaks() {
    let account = tempfile::tempdir().unwrap();
    let fixture = code_mode_launch("first-run-unanswered", account.path());
    wait_for_screen_text(fixture.created.session(), &["TURN_ON_FEATURE?"]);
    thread::sleep(GRACE - Duration::from_secs(3));
    assert_ne!(wait_of(&fixture), RAISED, "not before the grace");
    wait_until_raised(&fixture, true, Duration::from_secs(8));

    fs::write(fixture.marker("answer"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["ANSWERED"]);
    wait_until_raised(&fixture, false, Duration::from_secs(4));
    fixture.stop("first-run-unanswered");
}

/// No false raise: an account that already said yes, or a program that
/// comes to its prompt within the grace, never waits on the person.
#[test]
fn an_answered_account_or_a_program_at_its_prompt_is_never_raised() {
    let answered = tempfile::tempdir().unwrap();
    fs::write(answered.path().join(".claude.json"), YES).unwrap();
    let quiet = code_mode_launch("first-run-answered", answered.path());

    let unanswered = tempfile::tempdir().unwrap();
    let prompt = code_mode_launch("first-run-prompt", unanswered.path());
    answer(&prompt, "answer", "ANSWERED");

    thread::sleep(GRACE + Duration::from_secs(3));
    assert_ne!(wait_of(&quiet), RAISED, "an answered account");
    assert_ne!(wait_of(&prompt), RAISED, "a program at its prompt");
    quiet.stop("first-run-answered");
    prompt.stop("first-run-prompt");
}

/// A start report that comes while the question still shows, as an early
/// session start would (#2398), is no proof the question is gone: the Host
/// raises the wait after the grace, holds the brief and a `dure send` well
/// past the grace and through the person's slow answer, and lets them go
/// only once the program reports its status, the brief first.
#[test]
fn an_early_start_report_does_not_end_the_questions_hold() {
    let account = tempfile::tempdir().unwrap();
    let fixture = code_mode_launch("first-run-early-report", account.path());
    wait_for_screen_text(fixture.created.session(), &["TURN_ON_FEATURE?"]);
    fixture.report_waiting_with_identity(None);

    let mut surface = fixture.surface();
    assert!(matches!(
        surface
            .send_or_hold_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(1))
            .unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    let _ = surface.detach();
    let (sender, send_finished) = send_that_waits(&fixture, "the question", false);
    wait_until_raised(&fixture, true, GRACE + Duration::from_secs(4));
    assert!(
        send_finished.try_recv().is_err(),
        "the send still waits past the grace"
    );

    answer(&fixture, "answer", "ANSWERED");
    assert_the_brief_then_the_send(&fixture, sender, &send_finished);
    fixture.stop("first-run-early-report");
}

/// A `dure send` while the question shows: its draft-guarded write waits
/// instead of answering the question, and nothing reaches the terminal. Once
/// the person answered and the provider started, the brief the Host held is
/// written first and the send after it, each once.
#[test]
fn a_send_during_the_question_waits_and_follows_the_held_brief() {
    send_during_the_question("first-run-send", false);
}

/// The same with `--ignore-draft`, which goes over a draft but never into
/// the question (#2361).
#[test]
fn an_ignore_draft_send_during_the_question_waits_and_follows_the_held_brief() {
    send_during_the_question("first-run-send-over-draft", true);
}

fn send_during_the_question(label: &str, over_draft: bool) {
    let account = tempfile::tempdir().unwrap();
    let fixture = code_mode_launch(label, account.path());
    wait_for_screen_text(fixture.created.session(), &["TURN_ON_FEATURE?"]);

    let mut surface = fixture.surface();
    assert!(matches!(
        surface
            .send_or_hold_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(1))
            .unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    let _ = surface.detach();

    let (sender, send_finished) = send_that_waits(&fixture, "the question", over_draft);

    // The provider reports its start once it is past the question, as
    // Claude's session start does.
    answer(&fixture, "answer", "ANSWERED");
    fixture.report_waiting_with_identity(None);
    assert_the_brief_then_the_send(&fixture, sender, &send_finished);
    fixture.stop(label);
}

/// The person answers while the brief's own sender still waits for the
/// start: both writes wake on the provider's report, and the brief still
/// goes first. The sender waits at most the client's cap
/// (`MAX_AGENT_PROMPT_ADMISSION_WAIT_MS`); on a slow runner the brief may be
/// held by then, which goes first as well.
#[test]
fn a_send_during_the_question_follows_a_brief_its_sender_still_waits_with() {
    let account = tempfile::tempdir().unwrap();
    let fixture = code_mode_launch("first-run-send-waiting", account.path());
    wait_for_screen_text(fixture.created.session(), &["TURN_ON_FEATURE?"]);

    let mut surface = fixture.surface();
    let brief = thread::spawn(move || {
        let delivery = surface
            .send_or_hold_fresh_agent_prompt_confirmed("the brief".into(), Duration::from_secs(10))
            .map(drop)
            .map_err(|error| error.code().to_string());
        let _ = surface.detach();
        delivery
    });
    thread::sleep(Duration::from_millis(500));
    let (sender, send_finished) = send_that_waits(&fixture, "the question", false);

    // The provider reports its start once it is past the question, as
    // Claude's session start does.
    answer(&fixture, "answer", "ANSWERED");
    fixture.report_waiting_with_identity(None);
    assert_eq!(
        brief.join().unwrap(),
        Ok(()),
        "the brief is written or held"
    );
    assert_the_brief_then_the_send(&fixture, sender, &send_finished);
    fixture.stop("first-run-send-waiting");
}

const PROBE: &str = "\\033]7501;?\\007";
const BLOCKED_TRUST: &str =
    "\\033]7501;state=blocked:app=claude-code:kind=permission:msg=dHJ1c3QgdGhpcyBmb2xkZXI=\\007";
const CLEAR: &str = "\\033]7501;state=clear\\007";

fn blocking_trust_provider() -> String {
    format!(
        "stty -echo; printf '{PROBE}{BLOCKED_TRUST}TRUST_FOLDER?\\r\\n'; \
         while [ ! -e \"$1.answer\" ]; do sleep 0.02; done; \
         printf '{CLEAR}{IDLE}TRUSTED\\r\\n'; {}",
        reads_prompts()
    )
}

fn folder_trust_launch(
    label: &str,
    account: &std::path::Path,
    script: String,
) -> UnixAgentPromptFixture {
    let bin = account.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let provider = bin.join("claude");
    fs::write(&provider, script).unwrap();
    UnixAgentPromptFixture::with_launch(
        label,
        &format!("exec /bin/sh '{}' \"$1\"", provider.display()),
        std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        "claude",
        |request| {
            request
                .with_provider_state_environment(
                    hmux_client::ProviderStateEnvironment::new(BTreeMap::from([(
                        "CLAUDE_CONFIG_DIR".to_owned(),
                        account.to_string_lossy().into_owned(),
                    )]))
                    .unwrap(),
                )
                .unwrap()
                .with_first_run_prompts(vec!["workspace_trust".into()])
                .unwrap()
        },
    )
}

/// A silent provider in an untrusted folder is raised after the grace and
/// cleared once it reports its status; a trusted folder, or a provider that
/// speaks first, is never raised.
#[test]
fn folder_trust_raises_only_for_a_silent_provider_in_an_untrusted_folder() {
    let untrusted = tempfile::tempdir().unwrap();
    let silent = folder_trust_launch(
        "folder-trust-untrusted",
        untrusted.path(),
        questioning_provider(),
    );
    wait_for_screen_text(silent.created.session(), &["TURN_ON_FEATURE?"]);

    let trusted = tempfile::tempdir().unwrap();
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    fs::write(
        trusted.path().join(".claude.json"),
        serde_json::to_vec(&serde_json::json!({
            "projects": {
                cwd.to_str().unwrap(): { "hasTrustDialogAccepted": true }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let trusted_fixture = folder_trust_launch(
        "folder-trust-trusted",
        trusted.path(),
        questioning_provider(),
    );

    let speaks_account = tempfile::tempdir().unwrap();
    let speaks = folder_trust_launch(
        "folder-trust-speaks",
        speaks_account.path(),
        questioning_provider(),
    );
    answer(&speaks, "answer", "ANSWERED");

    thread::sleep(GRACE - Duration::from_secs(3));
    assert_ne!(wait_of(&silent), RAISED, "not before the grace");
    wait_until_raised(&silent, true, Duration::from_secs(8));
    assert_ne!(wait_of(&trusted_fixture), RAISED, "trusted folder");
    assert_ne!(wait_of(&speaks), RAISED, "provider that spoke first");

    answer(&silent, "answer", "ANSWERED");
    wait_until_raised(&silent, false, Duration::from_secs(4));

    silent.stop("folder-trust-untrusted");
    trusted_fixture.stop("folder-trust-trusted");
    speaks.stop("folder-trust-speaks");
}

/// A Claude build that reports its folder-trust dialog `blocked` sets the
/// first-run wait aside and shows `terminal_dialog` instead, then clears once
/// answered.
#[test]
fn a_blocked_trust_dialog_sets_the_first_run_wait_aside() {
    let account = tempfile::tempdir().unwrap();
    let fixture = folder_trust_launch(
        "folder-trust-blocked",
        account.path(),
        blocking_trust_provider(),
    );
    wait_for_screen_text(fixture.created.session(), &["TRUST_FOLDER?"]);
    thread::sleep(GRACE + Duration::from_secs(2));
    assert_eq!(
        wait_of(&fixture),
        (
            hmux_client::AgentRuntimeAttention::InputRequired,
            Some(hmux_client::AgentInputReason::TerminalDialog),
        ),
        "blocked trust dialog sets the first-run wait aside"
    );

    answer(&fixture, "answer", "TRUSTED");
    let deadline = Instant::now() + Duration::from_secs(4);
    while wait_of(&fixture) != (hmux_client::AgentRuntimeAttention::None, None) {
        assert!(Instant::now() < deadline, "wait never cleared after trust");
        thread::sleep(Duration::from_millis(100));
    }
    fixture.stop("folder-trust-blocked");
}
