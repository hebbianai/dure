use super::*;
#[cfg(windows)]
use crate::fixture_executable::windows_script;
use crate::fixture_executable::write_fixture_executable;
use crate::timeline_bridge_test_support::{
    conversation_with_reference, newest_page, turn_boundaries,
};
use cloud::repository::Repository;
use tempfile::TempDir;

fn request(branch: &str, repository: &Repository, allowed: bool) -> String {
    result::request(
        branch,
        &cloud::push_request::push_request(
            branch,
            repository,
            allowed,
            &ProviderIdV1::new("codex").unwrap(),
        ),
    )
}

fn unknown() -> Repository {
    Repository {
        name: None,
        seen_by: AgentCloudRepositoryV1::Unknown,
        account: None,
    }
}

const THREAD: &str = "889433a9-049b-4b5a-af2f-8a8be49e0a34";

fn fixture(dir: &TempDir, script: &str) -> PathBuf {
    let cli = dir.path().join("codex");
    write_fixture_executable(&cli, format!("#!/bin/sh\nset -eu\n{script}\n"));
    cli
}

/// `cli` as npm installs Codex: a script for Node that starts the program.
#[cfg(windows)]
fn installed_by_npm(dir: &TempDir, cli: &Path) -> PathBuf {
    let script = dir
        .path()
        .join("npm/node_modules/@openai/codex/bin/codex.js");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    // Node starts no program whose name has no extension.
    let program = script.with_file_name("codex.exe");
    windows_script::put(&program, &std::fs::read(cli).unwrap());
    // Codex gets the console's Ctrl+C itself, and its script waits for it.
    let starts = format!(
        r#"
const child = require("child_process").spawn({}, process.argv.slice(2), {{ stdio: "inherit" }});
process.on("SIGINT", () => {{}});
child.on("exit", (code) => process.exit(code ?? 1));
"#,
        json!(program)
    );
    std::fs::write(&script, starts).unwrap();
    script
}

#[cfg(windows)]
#[tokio::test]
async fn npms_codex_is_cloud_capable_too() {
    let dir = TempDir::new().unwrap();
    for (version, refused) in [("0.178.9", Some("cloud_cli_old")), ("0.179.0", None)] {
        let cli = fixture(&dir, &format!("echo codex-cli {version}"));
        let checked = check(&installed_by_npm(&dir, &cli)).await;
        assert_eq!(
            checked.err().map(|error| error.code),
            refused.map(Into::into)
        );
    }
}

#[tokio::test]
async fn requires_a_cloud_capable_codex() {
    let dir = TempDir::new().unwrap();
    assert_eq!(
        check(&dir.path().join("absent")).await.unwrap_err().code,
        "cloud_cli_missing"
    );
    for version in ["0.178.9", "0.179.0-alpha.1", "unknown"] {
        let old = fixture(&dir, &format!("echo codex-cli {version}"));
        assert_eq!(check(&old).await.unwrap_err().code, "cloud_cli_old");
    }
    for version in ["0.179.0", "0.180.0", "1.0.0"] {
        check(&fixture(&dir, &format!("echo codex-cli {version}")))
            .await
            .unwrap();
    }
}

async fn client(script: &str) -> (TempDir, CodexCloud, AgentInteractionBindingV1) {
    let (temp, service, binding) = conversation_with_reference("codex", None).await;
    let program = fixture(
        &temp,
        &format!(
            r#"
if [ "$1" = --version ]; then echo codex-cli 0.179.0; exit 0; fi
echo "$*" >> args
cat >> prompts
{script}
"#
        ),
    );
    let provider = CodexCloud::new(
        program,
        temp.path().into(),
        Arc::new(ProviderCredentialProfileRegistry::new(
            temp.path().into(),
            Arc::new(
                SqliteDomainStore::open(temp.path().join("domain.sqlite"))
                    .await
                    .unwrap(),
            ),
        )),
        Some("ws~asenvcfg_saved".into()),
        AgentClientMessageIdV1::new("first").unwrap(),
        service,
    );
    (temp, provider, binding)
}

fn intent(binding: &AgentInteractionBindingV1, id: &str) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
        input: format!("hello {id}\n"),
        requested_at_ms: now_ms().unwrap(),
    }
}

async fn finished(
    provider: &CodexCloud,
    binding: &AgentInteractionBindingV1,
) -> AgentTimelinePageV1 {
    timeout(Duration::from_secs(5), async {
        loop {
            let page = newest_page(&provider.service, binding).await;
            if page.active_turn.is_none() {
                return page;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn text_and_links_reach_work_and_the_next_input_resumes_the_returned_uuid() {
    let (temp, provider, binding) = client(&format!(r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}","thread_url":"https://chatgpt.com/c/thread"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"item.completed","item":{{"type":"agent_message","phase":"commentary","text":"Looking"}}}}'
echo '{{"type":"item.completed","item":{{"type":"agent_message","phase":"final_answer","text":"Done"}}}}'
echo '{{"type":"turn.completed","pr_url":"https://github.com/sample/repo/pull/1"}}'
"#)).await;
    assert!(!provider.steers());
    provider
        .service
        .start_turn(&provider, &intent(&binding, "first"), None)
        .await
        .unwrap();
    let page = finished(&provider, &binding).await;
    assert_eq!(turn_boundaries(&page), ["TurnStarted", "TurnCompleted"]);
    assert!(page.rows.iter().any(|row| matches!(&row.item.body, AgentTimelineItemBodyV1::Reasoning { text } if text == "Looking")));
    let messages = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown,
            } => Some(markdown.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        messages,
        [
            "<https://chatgpt.com/c/thread>",
            "Done",
            "<https://github.com/sample/repo/pull/1>"
        ]
    );
    assert_eq!(
        page.binding.provider_conversation_ref.as_deref(),
        Some(THREAD)
    );
    provider
        .service
        .start_turn(&provider, &intent(&binding, "again"), None)
        .await
        .unwrap();
    finished(&provider, &binding).await;
    assert_eq!(
        std::fs::read_to_string(temp.path().join("args")).unwrap(),
        format!(
            "exec --cloud --json --env ws~asenvcfg_saved -\nexec --cloud --json resume {THREAD} -\n"
        )
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("prompts")).unwrap(),
        format!(
            "hello first\n\n\n{}hello again\n",
            request(&cloud::result_branch(&binding), &unknown(), false)
        )
    );
}

#[tokio::test]
async fn rejects_unconfirmed_turns_and_never_restarts_a_thread_without_its_id() {
    for (script, code) in [
        ("exit 0", "cloud_turn_failed"),
        ("echo 'Not signed in' >&2; exit 0", "cloud_sign_in"),
        (
            r#"echo '{"type":"error","message":"Environment not published"}'"#,
            "cloud_environment_unavailable",
        ),
        (
            r#"echo '{"type":"thread.started","thread_id":"unsafe"}'"#,
            "cloud_not_resumable",
        ),
        (r#"echo '{"type":"turn.started"}'"#, "cloud_not_resumable"),
    ] {
        let (temp, mut provider, binding) = client(script).await;
        provider.environment_id = None;
        let error = provider
            .start(&binding, &intent(&binding, "first"))
            .await
            .unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(
            provider
                .start(&binding, &intent(&binding, "again"))
                .await
                .unwrap_err()
                .code,
            "cloud_not_resumable"
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("args")).unwrap(),
            "exec --cloud --json -\n"
        );
    }
}

/// Codex refused the task before it had a thread. Once the person has done the
/// step, their next message begins it, with the task that never arrived.
#[tokio::test]
async fn a_message_after_the_missing_step_begins_the_refused_task() {
    let (temp, provider, binding) = client(&format!(
        r#"
if [ ! -e step-done ]; then rm prompts; echo 'Not signed in' >&2; exit 1; fi
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"turn.completed"}}'
"#
    ))
    .await;
    let mut again = intent(&binding, "again");
    again.input = "hello first\n".into();
    for refused in [intent(&binding, "first"), again] {
        provider
            .service
            .start_turn(&provider, &refused, None)
            .await
            .unwrap_err();
        let page = finished(&provider, &binding).await;
        assert_cloud_detail(&page, "cloud_sign_in", "Sign in to Codex");
    }
    std::fs::write(temp.path().join("step-done"), "").unwrap();
    for id in ["go-on", "later"] {
        provider
            .service
            .start_turn(&provider, &intent(&binding, id), None)
            .await
            .unwrap();
        finished(&provider, &binding).await;
    }
    assert_eq!(
        std::fs::read_to_string(temp.path().join("prompts")).unwrap(),
        format!(
            "hello first\n\n\nhello go-on\n\n\n{}hello later\n",
            request(&cloud::result_branch(&binding), &unknown(), false)
        )
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("args")).unwrap(),
        format!(
            "{}exec --cloud --json resume {THREAD} -\n",
            "exec --cloud --json --env ws~asenvcfg_saved -\n".repeat(3)
        )
    );
}

/// Somebody else ended the client, so Codex may have the message. On Windows an
/// ended program has an exit code too, like one that refused.
#[cfg(unix)]
#[tokio::test]
async fn a_killed_client_proves_nothing_and_never_starts_again() {
    let (temp, mut provider, binding) = client("kill -9 $$").await;
    provider.environment_id = None;
    let error = provider
        .start(&binding, &intent(&binding, "first"))
        .await
        .unwrap_err();
    assert_eq!(
        (error.code.as_str(), error.never_sent),
        ("cloud_turn_failed", false)
    );
    let again = provider
        .start(&binding, &intent(&binding, "again"))
        .await
        .unwrap_err();
    assert_eq!(again.code, "cloud_not_resumable");
    assert_eq!(
        std::fs::read_to_string(temp.path().join("args")).unwrap(),
        "exec --cloud --json -\n"
    );
}

/// Only what proves that Codex has nothing of the first message lets its task
/// go on elsewhere.
#[tokio::test]
async fn a_refusal_is_proven_only_when_codex_surely_has_nothing() {
    let thread = format!(r#"echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'"#);
    let limit = r#"echo '{"type":"error","message":"You hit your usage limit"}'"#;
    let failed = r#"echo '{"type":"turn.failed","error":{"message":"Usage limit reached"}}'"#;
    let environment = r#"echo '{"type":"error","message":"Environment not published"}'"#;
    let unknown = r#"echo '{"type":"error","message":"Something broke"}'"#;
    let started = r#"echo '{"type":"turn.started"}'"#;
    for (script, code, proven) in [
        (
            "echo 'Not signed in' >&2; exit 1".into(),
            "cloud_sign_in",
            true,
        ),
        (
            "echo 'Not signed in' >&2; exit 0".into(),
            "cloud_sign_in",
            false,
        ),
        ("exit 1".into(), "cloud_start_refused", true),
        ("exit 0".into(), "cloud_turn_failed", false),
        (environment.into(), "cloud_environment_unavailable", true),
        (unknown.into(), "cloud_turn_failed", false),
        (format!("{limit}\n{failed}"), "usage_limit", true),
        (format!("{thread}\n{limit}\n{failed}"), "usage_limit", true),
        (format!("{thread}\n{failed}"), "usage_limit", true),
        // Codex went on after it said so, or may still.
        (
            format!("{thread}\n{limit}\n{started}"),
            "usage_limit",
            false,
        ),
        (format!("{limit}\nexec sleep 30"), "usage_limit", false),
        // The message may already have been submitted.
        (
            format!("{thread}\n{environment}"),
            "cloud_environment_unavailable",
            false,
        ),
    ] {
        let (_temp, provider, binding) = client(&script).await;
        let error = provider
            .start(&binding, &intent(&binding, "first"))
            .await
            .unwrap_err();
        assert_eq!(
            (error.code.as_str(), error.never_sent),
            (code, proven),
            "{script}"
        );
    }
}

#[tokio::test]
async fn a_message_that_could_not_be_launched_begins_later() {
    let (temp, mut provider, binding) = client(&format!(
        r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"turn.completed"}}'
"#
    ))
    .await;
    provider.cwd = temp.path().join("gone");
    provider
        .service
        .start_turn(&provider, &intent(&binding, "first"), None)
        .await
        .unwrap_err();
    provider.cwd = temp.path().into();
    provider
        .service
        .start_turn(&provider, &intent(&binding, "again"), None)
        .await
        .unwrap();
    finished(&provider, &binding).await;
    let prompts = std::fs::read_to_string(temp.path().join("prompts")).unwrap();
    assert!(prompts.starts_with("hello first\n\n\nhello again\n"));
}

/// One message that Codex may have is enough: nothing begins a second thread.
#[tokio::test]
async fn a_refused_message_does_not_excuse_one_that_codex_may_have() {
    let (temp, provider, binding) = client(
        r#"
if [ -e refused ]; then exit 0; fi
touch refused
echo 'Not signed in' >&2; exit 1
"#,
    )
    .await;
    for id in ["first", "unclear", "again"] {
        provider
            .service
            .start_turn(&provider, &intent(&binding, id), None)
            .await
            .unwrap_err();
    }
    assert_cloud_detail(
        &finished(&provider, &binding).await,
        "cloud_not_resumable",
        "cloud thread ID",
    );
    let args = std::fs::read_to_string(temp.path().join("args")).unwrap();
    assert_eq!(args.lines().count(), 2);
}

#[tokio::test]
async fn losing_a_started_turn_reports_only_the_client_exit() {
    let [failed, ended] = if cfg!(windows) {
        ["exit code: 17", "exit code: 0"]
    } else {
        ["exit status: 17", "exit status: 0"]
    };
    for (end, reason) in [
        ("exit 17", failed),
        ("exit 0", ended),
        (
            "echo 'Unauthorized private@example.org' >&2",
            "cloud_sign_in",
        ),
        (
            r#"echo '{"type":"error","message":"Rate limit for private@example.org sk-secret","thread_url":"https://chatgpt.com/c/private"}'"#,
            "rate_limit",
        ),
    ] {
        let (temp, provider, binding) = client(&format!(
            r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
{end}
"#
        ))
        .await;
        let first = intent(&binding, "first");
        let receipt = provider
            .service
            .start_turn(&provider, &first, None)
            .await
            .unwrap();
        assert_eq!(receipt.state, AgentTurnEffectStateV1::Accepted);
        let page = finished(&provider, &binding).await;
        assert!(page.latest_failure.is_none(), "{end}");
        assert!(page.queued_inputs.inputs.is_empty());
        let outcome = crate::agent_conversation_outcome::ConversationOutcome::from_page(&page);
        assert!(outcome.turn_completed.is_none() && outcome.exit_to_report().is_none());
        assert!(outcome.client_exit.is_none() && outcome.activity.working);
        let text = serde_json::to_string(&page.rows).unwrap();
        assert!(
            text.contains(reason) && text.contains("may still be working"),
            "{text}"
        );
        assert!(!text.contains("Check the thread in Codex"));
        assert!(!text.contains("private") && !text.contains("sk-secret"));
        assert_eq!(
            cloud::without_push_request(
                &std::fs::read_to_string(temp.path().join("prompts")).unwrap()
            ),
            first.input
        );
    }
}

#[tokio::test]
async fn a_turn_lost_before_its_thread_id_does_not_say_to_ask_again() {
    let (_temp, provider, binding) = client("while [ -f args ]; do sleep 0.05; done").await;
    let first = intent(&binding, "first");
    let turn = tokio::select! {
        _ = provider.service.start_turn(&provider, &first, None) => {
            panic!("the turn was confirmed without a thread")
        }
        turn = async {
            loop {
                if let Some(turn) = newest_page(&provider.service, &binding).await.active_turn {
                    return turn;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        } => turn,
    };
    let journal = Journal::new(provider.service.clone(), &binding)
        .await
        .unwrap();
    lost_client(
        &journal,
        &turn,
        None,
        "Dure restarted while the turn was running.",
        false,
        true,
    )
    .await
    .unwrap();
    let page = newest_page(&provider.service, &binding).await;
    assert!(page.active_turn.is_none());
    let text = serde_json::to_string(&page.rows).unwrap();
    assert!(text.contains("Start a new agent to go on."), "{text}");
    assert!(!text.contains("before asking again"), "{text}");
}

#[tokio::test]
async fn an_error_does_not_hide_the_terminal_event() {
    for (end, expected) in [
        (r#"{"type":"turn.completed"}"#, "TurnCompleted"),
        (
            r#"{"type":"turn.failed","error":{"message":"Usage limit reached"}}"#,
            "TurnFailed usage_limit",
        ),
    ] {
        let (_temp, provider, binding) = client(&format!(
            r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"error","message":"Reconnecting"}}'
echo '{{"type":"item.completed","item":{{"type":"agent_message","text":"After reconnect"}}}}'
echo '{end}'
"#
        ))
        .await;
        provider
            .service
            .start_turn(&provider, &intent(&binding, "first"), None)
            .await
            .unwrap();
        let page = finished(&provider, &binding).await;
        assert_eq!(turn_boundaries(&page), ["TurnStarted", expected]);
        assert_eq!(page.rows.iter().filter(|row| matches!(&row.item.body,
            AgentTimelineItemBodyV1::Message { markdown, .. } if markdown == "After reconnect"
        )).count(), 1);
    }
}

#[tokio::test]
async fn failed_cloud_turns_keep_their_reason_and_identify_the_detail() {
    for (message, reason, expected_code, words) in [
        (
            "Unauthorized",
            "authentication_failed",
            "cloud_sign_in",
            "Sign in to Codex",
        ),
        (
            "Unpublished environment",
            "provider_error",
            "cloud_environment_unavailable",
            "environment ID",
        ),
        (
            "Unknown failure",
            "provider_error",
            "cloud_turn_failed",
            "Check the thread",
        ),
        (
            "Usage limit reached",
            "usage_limit",
            "cloud_usage_limit",
            "reached its Codex usage limit",
        ),
        (
            "Rate limit exceeded",
            "rate_limit",
            "cloud_rate_limit",
            "is rate limiting this account",
        ),
    ] {
        let (_temp, provider, binding) = client(&format!(
            r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"turn.failed","error":{{"message":"{message}"}}}}'
"#
        ))
        .await;
        provider
            .service
            .start_turn(&provider, &intent(&binding, "first"), None)
            .await
            .unwrap();
        let page = finished(&provider, &binding).await;
        assert_eq!(
            turn_boundaries(&page),
            ["TurnStarted", &format!("TurnFailed {reason}")]
        );
        assert_cloud_detail(&page, expected_code, words);
    }
}

fn assert_cloud_detail(page: &AgentTimelinePageV1, expected_code: &str, words: &str) {
    let [.., error, failed] = page.rows.as_slice() else {
        panic!("missing failure")
    };
    assert!(
        matches!(&error.item.body, AgentTimelineItemBodyV1::Error { code, message }
        if code == expected_code && message.contains(words)),
        "{:?}",
        error.item.body
    );
    assert!(
        failed_turn_only_message(
            &page.rows,
            &[],
            &failed.item.item_id,
            &dure_app::InputShownOnce::default()
        )
        .is_some()
    );
}

#[tokio::test]
async fn a_missing_cli_is_recorded_on_the_follow_up() {
    cli_failure_on_follow_up("cloud_cli_missing", "Install Codex CLI").await;
}

#[tokio::test]
async fn an_old_cli_is_recorded_on_the_follow_up() {
    cli_failure_on_follow_up("cloud_cli_old", "Update Codex CLI").await;
}

async fn cli_failure_on_follow_up(code: &str, words: &str) {
    let (temp, provider, binding) = client(&format!(
        r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"turn.completed"}}'
"#
    ))
    .await;
    provider
        .service
        .start_turn(&provider, &intent(&binding, "first"), None)
        .await
        .unwrap();
    let page = finished(&provider, &binding).await;
    assert_eq!(turn_boundaries(&page), ["TurnStarted", "TurnCompleted"]);
    if code == "cloud_cli_missing" {
        std::fs::remove_file(&provider.program).unwrap();
    } else {
        fixture(&temp, "echo codex-cli 0.178.9");
    }
    provider
        .service
        .start_turn(&provider, &intent(&binding, "again"), None)
        .await
        .unwrap_err();
    let page = finished(&provider, &binding).await;
    assert_eq!(
        turn_boundaries(&page),
        [
            "TurnStarted",
            "TurnCompleted",
            "TurnStarted",
            "TurnFailed provider_error"
        ]
    );
    assert_cloud_detail(&page, code, words);
}

#[tokio::test]
async fn a_missing_thread_id_reaches_the_failed_turn_before_acknowledgment_and_on_resume() {
    let (_temp, provider, binding) = client(r#"echo '{"type":"turn.started"}'"#).await;
    for id in ["first", "again"] {
        provider
            .service
            .start_turn(&provider, &intent(&binding, id), None)
            .await
            .unwrap_err();
        let page = finished(&provider, &binding).await;
        assert_eq!(
            page.latest_failure.as_ref().unwrap().reason,
            AgentTurnFailureReasonV1::ProviderError
        );
        assert_cloud_detail(&page, "cloud_not_resumable", "cloud thread ID");
    }
}

/// Has this test program send Ctrl+C, as the backend's own does.
#[cfg(windows)]
pub(super) fn send_ctrl_c_with(sender: &mut Command, process: u32) {
    sender
        .args([
            "--exact",
            "managed_structured_runtime::codex_cloud::tests::sends_ctrl_c",
        ])
        .env(CTRL_C_TO, process.to_string());
}

#[cfg(windows)]
const CTRL_C_TO: &str = "CODEX_CLOUD_TEST_CTRL_C_TO";

#[cfg(windows)]
#[test]
fn sends_ctrl_c() {
    if let Ok(process) = std::env::var(CTRL_C_TO) {
        hebbian_bounded_process::console_interrupt::send_ctrl_c(process.parse().unwrap()).unwrap();
    }
}

/// A client whose turn runs until Ctrl+C, which it answers.
#[cfg(unix)]
fn runs_until_ctrl_c() -> String {
    format!(
        r#"
trap 'echo interrupted > stopped; exit 130' INT
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
while true; do sleep 0.05; done
"#
    )
}

/// Git's shell doesn't answer Ctrl+C without a terminal, so a program does.
#[cfg(windows)]
fn runs_until_ctrl_c() -> String {
    let program = std::env::current_exe().unwrap();
    format!(
        r"
{RUNS_UNTIL_CTRL_C}=1 '{}' --exact managed_structured_runtime::codex_cloud::tests::waits_for_ctrl_c --nocapture |
    grep --line-buffered '^{{'
exit 130
",
        program.to_str().unwrap().replace('\\', "/")
    )
}

#[cfg(windows)]
const RUNS_UNTIL_CTRL_C: &str = "CODEX_CLOUD_TEST_RUNS_UNTIL_CTRL_C";

#[cfg(windows)]
#[test]
fn waits_for_ctrl_c() {
    if std::env::var_os(RUNS_UNTIL_CTRL_C).is_none() {
        return;
    }
    // Git's shell has the programs it starts ignore Ctrl+C, so this one waits
    // where it doesn't. It ends with its shell when none comes.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    hebbian_bounded_process::console_interrupt::spawn_receiving_ctrl_c(|_| {
        let mut ctrl_c = tokio::signal::windows::ctrl_c()?;
        // The test runner's own words may stand on the line before.
        println!("\n{}", json!({"type":"thread.started","thread_id":THREAD}));
        println!("{}", json!({"type":"turn.started"}));
        runtime.block_on(ctrl_c.recv());
        std::fs::write("stopped", "interrupted")
    })
    .unwrap();
}

#[tokio::test]
async fn stop_sends_ctrl_c_to_only_the_matching_cli() {
    let (temp, provider, binding) = client(&runs_until_ctrl_c()).await;
    stops_with_ctrl_c(temp, provider, binding).await;
}

#[cfg(windows)]
#[tokio::test]
async fn stop_reaches_the_codex_behind_npms_script() {
    let (temp, mut provider, binding) = client(&runs_until_ctrl_c()).await;
    provider.program = installed_by_npm(&temp, &provider.program);
    stops_with_ctrl_c(temp, provider, binding).await;
}

async fn stops_with_ctrl_c(
    temp: TempDir,
    provider: CodexCloud,
    binding: AgentInteractionBindingV1,
) {
    let first = intent(&binding, "first");
    provider
        .service
        .start_turn(&provider, &first, None)
        .await
        .unwrap();
    let mut request = AgentInterruptTurnRequestV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new("another").unwrap(),
        client_message_id: first.client_message_id,
        interrupt_request_id: "interrupt".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    assert!(provider.interrupt(Some(&request)).await.is_err());
    request.turn_id = first.turn_id;
    provider
        .service
        .interrupt_turn(&provider, &request)
        .await
        .unwrap();
    assert_eq!(
        turn_boundaries(&finished(&provider, &binding).await),
        ["TurnStarted", "TurnCanceled"]
    );
    assert!(temp.path().join("stopped").exists());
    assert!(
        !serde_json::to_string(&newest_page(&provider.service, &binding).await.rows)
            .unwrap()
            .contains("may still be working")
    );
}

/// Its output is still open here, as while Dure brings the turn's branch.
#[tokio::test]
async fn a_turn_whose_client_has_ended_is_stopped_too() {
    let (temp, provider, binding) = client(&format!(
        r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
sleep 3 &
echo ended > ended
exit 1
"#
    ))
    .await;
    let first = intent(&binding, "first");
    provider
        .service
        .start_turn(&provider, &first, None)
        .await
        .unwrap();
    while !temp.path().join("ended").exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    provider.interrupt(None).await.unwrap();
    assert_eq!(
        turn_boundaries(&finished(&provider, &binding).await),
        ["TurnStarted", "TurnCanceled"]
    );
}

#[test]
fn cloud_ids_carry_the_scope_but_never_urls_or_secrets() {
    for id in ["ws~asenvcfg_saved", "asenvcfg_personal"] {
        assert!(valid_environment(id));
    }
    for id in [
        "",
        "~asenvcfg_a",
        "asenvcfg_",
        "asenvcfg_base",
        "ws~asenvcfg_base",
        "https://example.org/asenvcfg_1",
        "sk-fake",
        "Bearer token",
        "a~b~asenvcfg_x",
        &format!("asenvcfg_{}", "x".repeat(256)),
    ] {
        assert!(!valid_environment(id));
    }
}

#[tokio::test]
async fn a_changed_login_never_falls_back_to_the_default() {
    let (temp, provider, mut binding) = client("exit 1").await;
    binding.execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "missing".into(),
        credential_generation: Some("generation-1".into()),
    };
    binding.provider_conversation_ref = Some(THREAD.into());
    assert_eq!(
        provider
            .command(&binding, false, &mut Clients::default())
            .await
            .unwrap_err()
            .code,
        crate::provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable.code()
    );
    assert!(!temp.path().join("args").exists());
}

/// A cloud Agent's next turn on an account the person forgot still runs on
/// its folder (#3202).
#[tokio::test]
async fn a_forgotten_account_keeps_serving_its_cloud_agents_turns() {
    let (_temp, provider, mut binding) = client("exit 1").await;
    let (login, folder) = provider
        .profiles
        .forgotten_login_for_test("codex", "codex-work")
        .await;
    binding.execution_profile = login;
    let command = provider
        .command(&binding, true, &mut Clients::default())
        .await
        .unwrap();
    assert!(
        command
            .as_std()
            .get_envs()
            .any(|(_, value)| value == Some(folder.as_os_str())),
        "{command:?}"
    );
}

/// The account's folder is its own, and only the sign-in in it isn't.
#[cfg(windows)]
#[tokio::test]
async fn no_turn_starts_on_a_sign_in_that_others_may_change() {
    let (_temp, provider, mut binding) = client("exit 1").await;
    let (login, folder) = provider
        .profiles
        .forgotten_login_for_test("codex", "codex-work")
        .await;
    binding.execution_profile = login;
    let sign_in = folder.join("auth.json");
    std::fs::write(&sign_in, "sign-in").unwrap();
    dure_backend_client::test_support::grant_everyone(&sign_in, "M");
    let refused = provider
        .command(&binding, true, &mut Clients::default())
        .await
        .unwrap_err();
    assert!(
        format!("{refused:?}").contains("auth.json in codex-work"),
        "{refused:?}"
    );
}

#[tokio::test]
async fn only_a_refusal_before_start_can_mean_the_cloud_thread_is_busy() {
    let (_temp, provider, mut binding) =
        client("echo 'Error: remote thread already has an active turn' >&2; exit 1").await;
    binding.provider_conversation_ref = Some(THREAD.into());
    let (_tx, rx) = oneshot::channel();
    let error = provider
        .start_reserved(
            &binding,
            &intent(&binding, "again"),
            ReservedInput::Direct,
            rx,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "cloud_thread_busy");
}

#[tokio::test]
async fn an_active_turn_error_after_start_does_not_requeue_the_message() {
    let (_temp, provider, binding) = client(&format!(
        r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"error","message":"remote thread already has an active turn"}}'
echo '{{"type":"turn.failed","error":{{"message":"remote thread already has an active turn"}}}}'
"#
    ))
    .await;
    provider
        .service
        .start_turn(&provider, &intent(&binding, "first"), None)
        .await
        .unwrap();
    let page = finished(&provider, &binding).await;
    assert_eq!(
        turn_boundaries(&page),
        ["TurnStarted", "TurnFailed provider_error"]
    );
    assert_cloud_detail(&page, "cloud_turn_failed", "Check the thread");
    assert!(page.queued_inputs.inputs.is_empty());
}

#[tokio::test]
async fn an_automatic_turn_keeps_the_normal_cloud_failure_row() {
    let (_dir, mut provider, binding) = client(&format!(
        r#"
if [ "$4" = resume ]; then echo 'Error: remote thread already has an active turn' >&2; exit 1; fi
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"turn.completed"}}'
"#
    ))
    .await;
    provider
        .service
        .start_turn(&provider, &intent(&binding, "first"), None)
        .await
        .unwrap();
    let page = finished(&provider, &binding).await;
    // As for goal, recovery and Continue, the service has already journaled the start.
    let goal = intent(&page.binding, "goal");
    provider.first_message = goal.client_message_id.clone();
    let error = provider
        .service
        .start_turn(&provider, &goal, None)
        .await
        .unwrap_err();
    let crate::agent_conversation::AgentConversationErrorV1::Provider(error) = error else {
        panic!("expected provider failure")
    };
    assert_eq!(error.code, "cloud_turn_failed");
    assert_cloud_detail(
        &newest_page(&provider.service, &binding).await,
        "cloud_turn_failed",
        "Check the thread",
    );
}

fn cloud_results(page: &AgentTimelinePageV1) -> Vec<AgentCloudResultV1> {
    page.rows
        .iter()
        .filter_map(|row| AgentCloudResultV1::read(&row.item.body))
        .collect()
}

/// The agent pushes from the cloud, here from a clone, names its commit, and
/// is corrected once. The branch is in the project before the turn reads as
/// finished, so whoever waits for the turn finds it.
#[tokio::test]
async fn the_branch_an_agent_pushed_is_in_the_project_when_its_turn_ends() {
    let (temp, provider, binding) = client(&format!(
        r#"
branch=$(sed -n 's/^Branch `\(.*\)` at `COMMIT`.*/\1/p' prompts)
export GIT_CONFIG_GLOBAL=/dev/null GIT_AUTHOR_NAME=a GIT_AUTHOR_EMAIL=a@example.com
export GIT_COMMITTER_NAME=a GIT_COMMITTER_EMAIL=a@example.com
git -C cloud commit -q --allow-empty -m work
git -C cloud push -q origin "HEAD:refs/heads/$branch"
commit=$(git -C cloud rev-parse HEAD)
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
printf '{{"type":"item.completed","item":{{"type":"agent_message","phase":"final_answer","text":"Done.\\n\\nBranch `%s` at `%s`"}}}}\n' "$branch" "$commit"
echo '{{"type":"turn.completed"}}'
"#
    ))
    .await;
    let git = |arguments: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(temp.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{arguments:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "--bare", "origin.git"]);
    git(&["init", "-q", "."]);
    git(&["init", "-q", "cloud"]);
    let origin = temp.path().join("origin.git");
    for repository in [".", "cloud"] {
        git(&[
            "-C",
            repository,
            "remote",
            "add",
            "origin",
            origin.to_str().unwrap(),
        ]);
    }
    let branch = cloud::result_branch(&binding);
    for (at, id) in ["first", "again"].into_iter().enumerate() {
        provider
            .service
            .start_turn(&provider, &intent(&binding, id), None)
            .await
            .unwrap();
        let page = finished(&provider, &binding).await;
        let pushed = git(&["-C", "cloud", "rev-parse", "HEAD"]);
        assert_eq!(git(&["rev-parse", &format!("refs/heads/{branch}")]), pushed);
        let results = cloud_results(&page);
        assert_eq!(results.len(), at + 1);
        // The second tip still includes the first commit. Warn only about the new one.
        let value = serde_json::to_value(&results[at]).unwrap();
        assert_eq!(
            value["addressWarning"],
            json!({
                "repository":"unknown","count":1,"commits":[pushed]
            })
        );
        assert!(!value.to_string().contains('@'));
        assert!(!results[at].summary().contains('@'));
        assert!(!format!("{:?}", results[at]).contains('@'));
        assert_eq!(
            results[at],
            AgentCloudResultV1 {
                branch: branch.clone(),
                commit: pushed.clone(),
                state: AgentCloudResultStateV1::Here,
                address_warning: Some(AgentCloudAddressWarningV1 {
                    repository: AgentCloudRepositoryV1::Unknown,
                    commits: vec![pushed],
                    count: 1,
                }),
            }
        );
        let outcome = crate::agent_conversation_outcome::ConversationOutcome::from_page(&page);
        let turn = outcome.turn_completed.unwrap();
        assert_eq!(
            turn.cloud_result,
            results.last().map(AgentCloudResultV1::summary)
        );
        assert!(turn.final_response.unwrap().starts_with("Done."));
    }
}

#[tokio::test]
async fn an_answer_without_a_pushed_commit_says_nothing_about_a_branch() {
    let (_temp, provider, binding) = client(&format!(
        r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"item.completed","item":{{"type":"agent_message","text":"Nothing to change."}}}}'
echo '{{"type":"turn.completed"}}'
"#
    ))
    .await;
    provider
        .service
        .start_turn(&provider, &intent(&binding, "first"), None)
        .await
        .unwrap();
    assert!(cloud_results(&finished(&provider, &binding).await).is_empty());
}

/// The backend stopped between the answer and the branch. The turn had
/// finished, so nobody is told that the agent may still be working.
#[tokio::test]
async fn a_turn_whose_answer_names_its_commit_is_finished_after_a_restart() {
    let (_temp, provider, binding) = client("while [ -f args ]; do sleep 0.05; done").await;
    let first = intent(&binding, "first");
    let turn = tokio::select! {
        _ = provider.service.start_turn(&provider, &first, None) => {
            panic!("the turn was confirmed without a thread")
        }
        turn = async {
            loop {
                if let Some(turn) = newest_page(&provider.service, &binding).await.active_turn {
                    return turn;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        } => turn,
    };
    let journal = Journal::new(provider.service.clone(), &binding)
        .await
        .unwrap();
    let (branch, commit) = (cloud::result_branch(&binding), "a".repeat(40));
    // The last answer counts when an earlier one named a commit too.
    let answers = [&"b".repeat(40), &commit].map(|commit| AgentTimelineItemBodyV1::Message {
        role: AgentTimelineMessageRoleV1::Assistant,
        markdown: format!("Done.\n\nBranch `{branch}` at `{commit}`"),
    });
    append(&journal, &turn, answers).await.unwrap();
    close_interrupted(&journal, &binding, &turn, None, "Dure restarted.", true)
        .await
        .unwrap();
    let page = newest_page(&provider.service, &binding).await;
    assert_eq!(turn_boundaries(&page), ["TurnStarted", "TurnCompleted"]);
    assert_eq!(
        cloud_results(&page),
        [AgentCloudResultV1 {
            branch,
            commit,
            state: AgentCloudResultStateV1::NotFetched,
            address_warning: None,
        }]
    );
}

/// The rule of #4429 for each repository: only a private one is asked for a
/// push by default, and the conversation always says what Dure added.
#[tokio::test]
async fn only_a_private_repository_is_asked_for_a_push_by_default() {
    use AgentCloudRepositoryV1::{Internal, Private, Public, Unknown};
    let github = Some("git@github.com:sample/repo.git");
    for (origin, gh, order, seen_by) in [
        (github, "echo private", "Fix it.", Private),
        (github, "echo private", "Fix it. Don't publish.", Private),
        (github, "echo public", "Fix it.", Public),
        (github, "echo public", "Fix it and push it.", Public),
        (github, "echo internal", "Fix it.", Internal),
        (github, "exit 1", "Fix it.", Unknown),
        (
            Some("https://example.test/sample/repo"),
            "echo private",
            "Fix it.",
            Unknown,
        ),
        (None, "echo private", "Fix it.", Unknown),
    ] {
        let name = (origin == github).then(|| "sample/repo".to_owned());
        let repository = Repository {
            name,
            seen_by,
            account: None,
        };
        let (temp, mut provider, binding) = client(&format!(
            r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"turn.completed"}}'
"#
        ))
        .await;
        let git = |arguments: &[&str]| {
            let status = std::process::Command::new("git")
                .current_dir(temp.path())
                .args(arguments)
                .status();
            assert!(status.unwrap().success(), "{arguments:?}");
        };
        git(&["init", "-q", "."]);
        if let Some(origin) = origin {
            git(&["remote", "add", "origin", origin]);
        }
        let program = temp.path().join("gh");
        write_fixture_executable(
            &program,
            format!("#!/bin/sh\necho \"$*\" > gh.args\n{gh}\n"),
        );
        provider.forge = Forge::at(program);
        let mut first = intent(&binding, "first");
        first.input = order.into();
        provider
            .service
            .start_turn(&provider, &first, None)
            .await
            .unwrap();
        let page = finished(&provider, &binding).await;

        let branch = cloud::result_branch(&binding);
        let request = request(&branch, &repository, false);
        assert_eq!(
            std::fs::read_to_string(temp.path().join("prompts")).unwrap(),
            format!("{order}\n\n{request}")
        );
        let by_default = seen_by == Private;
        if by_default {
            assert_eq!(
                request,
                format!(
                    "Whenever you change files of the repository in this conversation, and unless the user says not to publish them: commit them and push the commit to the branch {branch} of sample/repo. Push to no other branch, never force a push, and open a pull request only if the user asks for one. Then end your answer with this line, with the full commit ID that you pushed:\nBranch `{branch}` at `COMMIT`"
                )
            );
        } else {
            assert!(request.contains("Commit as noreply@openai.com"));
            assert!(request.contains("git log"));
        }
        assert_eq!(
            request.contains("unless the user says not to publish"),
            by_default
        );
        assert_eq!(
            request.contains("Only publish what the user asks for"),
            !by_default
        );
        assert!(request.contains(&branch) && request.contains("never force a push"));
        if repository.name.is_some() {
            assert!(request.contains("sample/repo"));
            assert_eq!(
                std::fs::read_to_string(temp.path().join("gh.args"))
                    .unwrap()
                    .trim(),
                "api --hostname github.com repos/sample/repo --jq [.visibility, .permissions.push] | @tsv"
            );
        }
        let added = AgentCloudPushRequestV1 {
            branch,
            repository: seen_by,
            allowed: false,
        }
        .into_body();
        assert_eq!(
            page.rows
                .iter()
                .filter(|row| row.item.body == added)
                .count(),
            1
        );
        // It stands in the turn, before anything the agent says.
        let at = |body: &dyn Fn(&AgentTimelineItemBodyV1) -> bool| {
            page.rows
                .iter()
                .position(|row| body(&row.item.body))
                .unwrap()
        };
        assert!(
            at(&|body| *body == added)
                > at(&|body| matches!(
                    body,
                    AgentTimelineItemBodyV1::Message {
                        role: AgentTimelineMessageRoleV1::User,
                        ..
                    }
                ))
        );
    }
}

/// The thread keeps what Dure added, so every thread that can be resumed says
/// so, also when its first turn never began.
#[tokio::test]
async fn a_thread_whose_first_turn_never_began_still_says_what_dure_added() {
    let (_temp, provider, binding) = client(&format!(
        r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.failed","error":{{"message":"No capacity"}}}}'
"#
    ))
    .await;
    let first = intent(&binding, "first");
    let _ = provider.service.start_turn(&provider, &first, None).await;
    let page = newest_page(&provider.service, &binding).await;
    assert_eq!(
        page.binding.provider_conversation_ref.as_deref(),
        Some(THREAD)
    );
    let added = AgentCloudPushRequestV1 {
        branch: cloud::result_branch(&binding),
        repository: AgentCloudRepositoryV1::Unknown,
        allowed: false,
    }
    .into_body();
    assert_eq!(
        page.rows
            .iter()
            .filter(|row| row.item.body == added)
            .count(),
        1
    );
}

fn in_public_repository(temp: &TempDir, provider: &mut CodexCloud) {
    for arguments in [
        &["init", "-q", "."][..],
        &["remote", "add", "origin", "git@github.com:sample/repo.git"],
    ] {
        let status = std::process::Command::new("git")
            .current_dir(temp.path())
            .args(arguments)
            .status();
        assert!(status.unwrap().success());
    }
    let program = temp.path().join("gh");
    write_fixture_executable(&program, "#!/bin/sh\necho public\n");
    provider.forge = Forge::at(program);
}

/// Changes that a turn left in the cloud are the person's to bring here; a
/// turn that pushed, or changed nothing, has nothing to ask about (#4429).
#[tokio::test]
async fn a_turn_that_left_its_changes_in_the_cloud_says_so() {
    for (answer, waits) in [
        ("Fixed.\\n\\nChanges not pushed.", true),
        ("The tests already pass.", false),
    ] {
        let (temp, mut provider, binding) = client(&format!(
            r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
printf '%s\n' '{{"type":"item.completed","item":{{"type":"agent_message","phase":"final_answer","text":"{answer}"}}}}'
echo '{{"type":"turn.completed"}}'
"#
        ))
        .await;
        in_public_repository(&temp, &mut provider);
        let first = intent(&binding, "first");
        provider
            .service
            .start_turn(&provider, &first, None)
            .await
            .unwrap();
        let page = finished(&provider, &binding).await;
        let waiting = AgentCloudChangesWaitingV1 {
            branch: cloud::result_branch(&binding),
            repository: AgentCloudRepositoryV1::Public,
            name: Some("sample/repo".into()),
        };
        let said: Vec<_> = page
            .rows
            .iter()
            .filter_map(|row| AgentCloudChangesWaitingV1::read(&row.item.body))
            .collect();
        assert_eq!(said, if waits { vec![waiting] } else { vec![] });
        assert_eq!(cloud_results(&page), []);
    }
}

/// The person's yes for a repository asks for a push as a private one does, in
/// that repository alone, and the chat says that they chose it (#4429).
#[tokio::test]
async fn a_repository_the_person_allowed_is_asked_for_a_push() {
    use AgentCloudRepositoryV1::{Internal, Public};

    // The repository is public now: a yes for a company's own asks again.
    for (yes, told, allowed) in [
        ("Sample/Repo", Public, true),
        ("sample/repo", Internal, false),
        ("sample/other", Public, false),
    ] {
        let (temp, mut provider, binding) = client(&format!(
            r#"
echo '{{"type":"thread.started","thread_id":"{THREAD}"}}'
echo '{{"type":"turn.started"}}'
echo '{{"type":"turn.completed"}}'
"#
        ))
        .await;
        in_public_repository(&temp, &mut provider);
        dure_provider_profile::allow_cloud_push(
            provider.profiles.dure_home(),
            dure_provider_profile::CloudPushGrant {
                repository: yes.into(),
                seen_by: told,
                at_ms: 1,
            },
        )
        .unwrap();
        let first = intent(&binding, "first");
        provider
            .service
            .start_turn(&provider, &first, None)
            .await
            .unwrap();
        let page = finished(&provider, &binding).await;
        let prompt = std::fs::read_to_string(temp.path().join("prompts")).unwrap();
        assert_eq!(
            prompt.contains("unless the user says not to publish"),
            allowed,
            "{yes}"
        );
        let added = AgentCloudPushRequestV1 {
            branch: cloud::result_branch(&binding),
            repository: AgentCloudRepositoryV1::Public,
            allowed,
        }
        .into_body();
        assert!(page.rows.iter().any(|row| row.item.body == added), "{yes}");
    }
}
