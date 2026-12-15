//! A first-run question the launch asked for, such as Claude Code's one-time
//! Code Mode question, which Claude 2.1.346 draws before it runs any hook or
//! reports any program status. The runtime reads the provider's own answer
//! from the account folder the launch selects; the Host raises the person's
//! wait while the provider stays silent past its grace, and only then.

use super::background_work::observe;
use super::*;

const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";
/// The Host's grace (`FIRST_RUN_PROMPT_GRACE`).
const GRACE: Duration = Duration::from_secs(8);
const YES: &str = r#"{"codeModeCaveatsAcceptedV1":true,"codeModeAutoModeCaveatAcceptedV1":true}"#;

/// Draws its question and says nothing else until `$1.answer` appears, then
/// reports its program status at rest, as Claude does once it is past the
/// question, and reads prompts.
fn questioning_provider() -> String {
    format!(
        "stty -echo; printf 'TURN_ON_FEATURE?\\r\\n'; \
         while [ ! -e \"$1.answer\" ]; do sleep 0.02; done; \
         printf '{IDLE}ANSWERED\\r\\n'; \
         while IFS= read -r prompt; do printf '%s\\n' \"$prompt\" >> \"$1\"; \
         printf 'AGENT_PROMPT_CONSUMED:%s\\r\\n' \"$prompt\"; done"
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

/// No false raise: an account that already said yes, or a provider that
/// reports its start within the grace, never waits on the person.
#[test]
fn an_answered_account_or_a_provider_that_speaks_first_is_never_raised() {
    let answered = tempfile::tempdir().unwrap();
    fs::write(answered.path().join(".claude.json"), YES).unwrap();
    let quiet = code_mode_launch("first-run-answered", answered.path());

    let unanswered = tempfile::tempdir().unwrap();
    let speaking = code_mode_launch("first-run-speaking", unanswered.path());
    speaking.report_waiting_with_identity(None);

    thread::sleep(GRACE + Duration::from_secs(3));
    assert_ne!(wait_of(&quiet), RAISED, "an answered account");
    assert_ne!(wait_of(&speaking), RAISED, "a provider that spoke first");
    quiet.stop("first-run-answered");
    speaking.stop("first-run-speaking");
}
