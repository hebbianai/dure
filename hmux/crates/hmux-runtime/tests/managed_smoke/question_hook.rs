//! Dure's published script hook, run as Claude runs it for a question
//! (#2359): it reports the question, goes on as the broker that waits for the
//! person's answers, and prints them for Claude, or nothing.
use super::*;
use std::io::{Read, Write};

/// A managed Claude in the turn that asks, and the hook it runs.
struct AskingClaude {
    fixture: UnixAgentPromptFixture,
    hook: std::path::PathBuf,
}

impl AskingClaude {
    fn new(name: &str, provider: &str) -> Self {
        Self::on_host(
            name,
            provider,
            std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        )
    }

    fn on_host(name: &str, provider: &str, runtime: &std::path::Path) -> Self {
        let identity = ProviderConversationIdentitySeed::new("claude", CONVERSATION).unwrap();
        let fixture =
            UnixAgentPromptFixture::with_launch(name, provider, runtime, "claude", |request| {
                request.with_conversation_identity(identity).unwrap()
            });
        let hook = fixture.marker("hook");
        let source = fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../src-tauri/resources/managed-claude-hook.py"),
        )
        .unwrap();
        let placeholder = "\"__DURE_HMUX_RUNTIME_EXECUTABLE__\"";
        assert!(source.contains(placeholder));
        let runtime = serde_json::to_string(env!("CARGO_BIN_EXE_hmux-runtime")).unwrap();
        write_fixture_executable(&hook, source.replacen(placeholder, &runtime, 1));
        let claude = Self { fixture, hook };
        let prompt = json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": CONVERSATION,
            "prompt_id": "turn-1",
            "prompt": "choose",
        });
        assert_eq!(printed(claude.runs(&prompt)), "");
        claude
    }

    /// `program` with the environment Claude gives a hook.
    fn command(&self, program: &std::path::Path) -> Command {
        let fence = &self.fixture.expected_fence;
        let mut command = Command::new(program);
        command
            .env("HMUX_SESSION_ID", &fence.session_id)
            .env("HMUX_WORKSPACE_ID", &fence.workspace_id)
            .env("HMUX_RUNNER_PRINCIPAL", &fence.runner_principal)
            .env("HMUX_RUNNER_INSTANCE", &fence.runner_instance)
            .env("HMUX_CHANNEL_EPOCH", fence.channel_epoch.to_string())
            .env("HMUX_HOST_INSTANCE_ID", &fence.host_instance_id)
            .env("HMUX_TERMINAL_EPOCH", &fence.terminal_epoch)
            .env("DURE_HOME", self.fixture.marker("dure-home"))
            .env(
                hmux_client::DISCOVERY_ROOT_ENV,
                &self.fixture.discovery_root,
            )
            .env_remove(MANAGED_REHOST_SOURCE_DISCOVERY_ROOT_ENV)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        command
    }

    /// Runs the hook for `event`, as this process's own child.
    fn runs(&self, event: &Value) -> Child {
        let mut hook = self
            .command(&self.hook)
            .args(["claude", "--managed-direct", "--terminal-events"])
            .spawn()
            .unwrap();
        let mut input = hook.stdin.take().unwrap();
        input.write_all(event.to_string().as_bytes()).unwrap();
        hook
    }

    /// The hook of `event`, once it waits for the answers, and the question's
    /// attention.
    fn asks(&self, event: &Value) -> (Child, String) {
        let hook = self.runs(event);
        wait_until_takes_answers(&self.fixture, true);
        (hook, self.fixture.projected_attention_id().unwrap())
    }
}

/// All that a hook prints until it ends, which it does without a failure.
fn printed(mut hook: Child) -> String {
    let mut stdout = hook.stdout.take().unwrap();
    let (sender, ended) = mpsc::channel();
    thread::spawn(move || {
        let mut printed = String::new();
        stdout.read_to_string(&mut printed).unwrap();
        let _ = sender.send(printed);
    });
    let Ok(printed) = ended.recv_timeout(STATE_WAIT) else {
        hook.kill().unwrap();
        hook.wait().unwrap();
        panic!("the hook did not end");
    };
    assert!(hook.wait().unwrap().success());
    printed
}

/// Claude's `PermissionRequest` for `questions`.
fn asked(questions: Value) -> Value {
    json!({
        "hook_event_name": "PermissionRequest",
        "session_id": CONVERSATION,
        "prompt_id": "turn-1",
        "tool_name": "AskUserQuestion",
        "tool_input": { "questions": questions },
    })
}

/// The question of `QUESTION_DIALOG_PROVIDER`.
fn which_database() -> Value {
    json!({
        "question": "Which database?",
        "header": "Database",
        "options": [
            { "label": "PostgreSQL", "description": "Relational" },
            { "label": "SQLite" },
        ],
        "multiSelect": false,
    })
}

/// It and one that takes several choices, which today's card can not answer.
fn two_questions() -> Value {
    asked(json!([which_database(), {
        "question": "어떤 검사?",
        "options": [{ "label": "린트, 빠르게" }, { "label": "Tests" }, { "label": "Types" }],
        "multiSelect": true,
    }]))
}

fn answers_to_both() -> Vec<AgentQuestionAnswer> {
    vec![
        answer("Which database?", &["SQLite"], None),
        answer("어떤 검사?", &["Types", "린트, 빠르게"], Some("문서도")),
    ]
}

const READER: &str =
    "stty -echo; while IFS= read -r line; do printf '%s\\n' \"$line\" >> \"$1\"; done";

/// The main conversation's question, and one that a background agent asks.
#[test]
fn a_persons_answers_reach_claude_as_its_hooks_output() {
    for (name, agent) in [
        ("hook-answers", None),
        ("hook-answers-background", Some("agent-1")),
    ] {
        let claude = AskingClaude::new(name, READER);
        let mut event = two_questions();
        if let Some(agent) = agent {
            event["agent_id"] = agent.into();
        }
        let (hook, attention_id) = claude.asks(&event);
        hand_over(&claude.fixture, &attention_id, &answers_to_both()).unwrap();

        let printed = printed(hook);
        assert_eq!(printed.lines().count(), 1, "{printed}");
        let mut updated = event["tool_input"].clone();
        updated["answers"] = json!({
            "Which database?": "SQLite",
            "어떤 검사?": "Types, \"린트, 빠르게\", 문서도",
        });
        assert_eq!(
            serde_json::from_str::<Value>(&printed).unwrap(),
            json!({ "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": { "behavior": "allow", "updatedInput": updated },
            }})
        );
        assert_eq!(received(&claude.fixture), "", "the terminal got no key");
        claude.fixture.stop(name);
    }
}

/// Today's card answers with a key, as before; the hook then says nothing.
#[test]
fn a_key_from_todays_card_answers_while_the_hook_waits() {
    let claude = AskingClaude::new("hook-key", QUESTION_DIALOG_PROVIDER);
    let fixture = &claude.fixture;
    fs::write(fixture.received_prompt.with_extension("open"), "").unwrap();
    wait_for_screen_text(fixture.created.session(), &["Which database?"]);
    let (hook, attention_id) = claude.asks(&asked(json!([which_database()])));
    TerminalSurfaceAttachment::answer_local_question(
        &LocalSessionCatalog::new(&fixture.discovery_root),
        &fixture.expected_fence,
        &attention_id,
        "Which database?",
        "SQLite",
        &[("1", "Digit1"), ("2", "Digit2")],
        STATE_WAIT,
        || true,
    )
    .expect("the key must reach the pending question");
    wait_for_screen_text(fixture.created.session(), &["QUESTION_ANSWER:2"]);
    assert_eq!(received(fixture), "2");
    assert_eq!(printed(hook), "");
    fixture.stop("hook-key");
}

/// A session that is stopped, and a Host that is killed.
#[test]
fn a_waiting_hook_prints_nothing_when_its_host_goes() {
    let claude = AskingClaude::new("hook-stopped", READER);
    let (hook, _) = claude.asks(&two_questions());
    claude.fixture.stop("hook-stopped");
    assert_eq!(printed(hook), "");

    let claude = AskingClaude::new("hook-host-killed", READER);
    let (hook, _) = claude.asks(&two_questions());
    let host = &claude.fixture.created.session().descriptor().host_process;
    assert_eq!(
        probe_local_process_generation(host).unwrap(),
        LocalProcessGenerationStatus::Live
    );
    let host_pid = libc::pid_t::try_from(host.process_id).unwrap();
    // SAFETY: the Host this test started, live as its exact generation.
    assert_eq!(unsafe { libc::kill(host_pid, libc::SIGKILL) }, 0);
    assert_eq!(printed(hook), "");
}

/// Nothing stays behind a hook that Claude kills, nor the hook behind a
/// Claude that is killed, and the question stays open in the terminal.
#[test]
fn a_question_takes_no_answers_once_its_hook_or_its_claude_is_gone() {
    let claude = AskingClaude::new("hook-killed", READER);
    let fixture = &claude.fixture;
    let (mut hook, attention_id) = claude.asks(&two_questions());
    hook.kill().unwrap();
    hook.wait().unwrap();
    wait_until_takes_answers(fixture, false);
    assert_eq!(
        hand_over(fixture, &attention_id, &answers_to_both()),
        Err("hmux_question_answers_not_taken".into())
    );
    assert_eq!(fixture.projected_attention_id(), Some(attention_id));

    // A shell stands for Claude: it starts the hook and is killed.
    let event = fixture.marker("event");
    fs::write(&event, two_questions().to_string()).unwrap();
    let mut started_by = claude
        .command(std::path::Path::new("/bin/sh"))
        .arg("-c")
        .arg(r#""$1" claude --managed-direct --terminal-events < "$2" & echo "$!"; read -r _"#)
        .arg("--")
        .args([&claude.hook, &event])
        .spawn()
        .unwrap();
    let mut output = BufReader::new(started_by.stdout.take().unwrap());
    let mut hook = String::new();
    output.read_line(&mut hook).unwrap();
    wait_until_takes_answers(fixture, true);
    started_by.kill().unwrap();
    started_by.wait().unwrap();
    // The hook holds this output until it ends, and prints nothing.
    let mut printed = String::new();
    output.read_to_string(&mut printed).unwrap();
    assert_eq!(printed, "", "hook {hook}");
    wait_until_takes_answers(fixture, false);
    fixture.stop("hook-killed");
}

/// An older Host takes the question and knows no wait, and a question that a
/// card can not show, or an approval, takes no answers: the hook ends as
/// before.
#[test]
fn a_hook_that_can_not_wait_ends_after_its_report() {
    let state = tempfile::tempdir().unwrap();
    let older = state.path().join("older-runtime");
    write_fixture_executable(
        &older,
        format!(
            "#!/bin/sh\nHMUX_RUNTIME_TEST_HOST_OMIT_CAPABILITIES={} exec '{}' \"$@\"\n",
            hmux_host::local_protocol::AGENT_QUESTION_WAIT_CAPABILITY,
            env!("CARGO_BIN_EXE_hmux-runtime"),
        ),
    );
    let claude = AskingClaude::on_host("hook-older-host", READER, &older);
    assert_eq!(printed(claude.runs(&two_questions())), "");
    assert!(claude.fixture.projected_attention_id().is_some());
    claude.fixture.stop("hook-older-host");

    let claude = AskingClaude::new("hook-no-wait", READER);
    let mut previewed = which_database();
    previewed["options"][0]["preview"] = "mockup".into();
    let mut approval = two_questions();
    approval["tool_name"] = "Bash".into();
    for event in [asked(json!([previewed])), approval] {
        assert_eq!(printed(claude.runs(&event)), "");
        assert!(claude.fixture.projected_attention_id().is_some());
        wait_until_takes_answers(&claude.fixture, false);
    }
    claude.fixture.stop("hook-no-wait");
}
