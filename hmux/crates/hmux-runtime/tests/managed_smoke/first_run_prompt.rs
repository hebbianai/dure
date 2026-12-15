//! A first-run prompt a launcher predicted from provider state, such as
//! Claude Code's one-time Code Mode question, which Claude 2.1.346 draws
//! before it runs any hook or reports any program status. The Host keeps the
//! person's wait only until the provider says anything of its own.

use super::background_work::observe;
use super::*;

const IDLE: &str = "\\033]7501;state=idle:app=fixture\\007";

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

fn first_run_prompt(fixture: &UnixAgentPromptFixture) -> AgentStateReport {
    AgentStateReport {
        attention: hmux_client::AgentRuntimeAttention::InputRequired,
        startup_gate: Some(hmux_client::AgentStartupGate::FirstRunPrompt),
        ..fixture.waiting_report(None)
    }
}

fn attention(fixture: &UnixAgentPromptFixture) -> hmux_client::AgentRuntimeAttention {
    let snapshot = observe(
        &fixture.discovery_root,
        fixture.created.session().descriptor(),
    );
    let runtime = snapshot.agent_runtime_state.as_ref().unwrap();
    assert_eq!(runtime.startup_gate, None, "the kind is never published");
    runtime.attention
}

fn wait_for_attention(
    fixture: &UnixAgentPromptFixture,
    expected: hmux_client::AgentRuntimeAttention,
) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while attention(fixture) != expected {
        assert!(
            Instant::now() < deadline,
            "attention never became {expected:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

/// The prediction stands as a plain `input_required` while the provider is
/// silent, and its first program status ends it.
#[test]
fn the_providers_first_program_status_ends_a_predicted_first_run_prompt() {
    let fixture =
        UnixAgentPromptFixture::with_provider_script("first-run-status", &questioning_provider());
    wait_for_screen_text(fixture.created.session(), &["TURN_ON_FEATURE?"]);
    assert_eq!(
        fixture.report(first_run_prompt(&fixture)),
        AgentStateReportOutcome::Applied
    );
    assert_eq!(
        attention(&fixture),
        hmux_client::AgentRuntimeAttention::InputRequired
    );

    fs::write(fixture.marker("answer"), b"").unwrap();
    wait_for_screen_text(fixture.created.session(), &["ANSWERED"]);
    wait_for_attention(&fixture, hmux_client::AgentRuntimeAttention::None);

    // A prediction that arrives after the provider spoke changes nothing.
    assert_eq!(
        fixture.report(first_run_prompt(&fixture)),
        AgentStateReportOutcome::NoOp
    );
    assert_eq!(
        attention(&fixture),
        hmux_client::AgentRuntimeAttention::None
    );
    fixture.stop("first-run-status");
}

/// A provider whose program status the Host does not see ends the
/// prediction with its first report, however late: its session start.
#[test]
fn a_late_session_start_ends_a_predicted_first_run_prompt() {
    let fixture = UnixAgentPromptFixture::new("first-run-session-start");
    assert_eq!(
        fixture.report(first_run_prompt(&fixture)),
        AgentStateReportOutcome::Applied
    );
    assert_eq!(
        attention(&fixture),
        hmux_client::AgentRuntimeAttention::InputRequired
    );
    thread::sleep(Duration::from_millis(500));
    fixture.report_waiting_with_identity(None);
    assert_eq!(
        attention(&fixture),
        hmux_client::AgentRuntimeAttention::None
    );
    fixture.stop("first-run-session-start");
}
