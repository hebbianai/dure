use super::*;
use crate::agent_conversation_api::{
    AgentConversationApi, AgentConversationRuntimeRegistry, DELIVER_INPUT_OPERATION,
};
use crate::fixture_executable::write_fixture_executable;
use crate::timeline_bridge_test_support::{
    conversation_with_reference, newest_page, turn_boundaries,
};
use std::{fs, path::Path, time::Duration};
use tokio::time::{sleep, timeout};

fn fixture(dir: &Path, name: &str, script: &str) -> PathBuf {
    let path = dir.join(name);
    write_fixture_executable(&path, format!("#!/bin/sh\nset -eu\n{script}\n"));
    path
}

#[tokio::test]
async fn claude_cloud_reattach_recovers_an_abandoned_background_steer() {
    if crate::timeline_bridge_test_support::leave_inputs().await {
        return;
    }
    use crate::timeline_bridge_test_support::{abandon_inputs, assert_cloud_steer_unconfirmed};

    let (dir, service, binding) = conversation_with_reference("claude", None).await;
    let path = dir.path().join("domain.sqlite");
    abandon_inputs(&path, &binding).await;
    let journal = Journal::new(service.clone(), &binding).await.unwrap();
    let monitor = Monitor::new(journal, dir.path().into(), Forge::on_path(), &binding);
    let commands = ClaudeCloud {
        program: dir.path().join("unused"),
        profiles: Arc::new(ProviderCredentialProfileRegistry::new(
            dir.path().into(),
            Arc::new(SqliteDomainStore::open(&path).await.unwrap()),
        )),
        first_message: intent(&binding, "first").client_message_id,
        monitor: Mutex::new(monitor),
    };
    let registry = AgentConversationRuntimeRegistry::default();
    registry
        .register_attached(&service, &binding, Arc::new(commands))
        .await
        .unwrap();
    assert_cloud_steer_unconfirmed(&service, &binding).await;
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Claude's cloud needs a terminal, which Dure can't open on Windows yet (#1954)"
)]
async fn refuses_prompts_and_mismatched_links() {
    let dir = tempfile::tempdir().unwrap();
    let prompt = fixture(
        dir.path(),
        "trust",
        "echo 'Yes, I trust this folder'; read -r answer",
    );
    assert_eq!(
        cli::launch(Command::new(prompt), "hello")
            .await
            .unwrap_err()
            .code,
        "cloud_claude_trust"
    );
    let wrong = fixture(
        dir.path(),
        "wrong",
        r#"
echo 'Created cloud session: hello'
echo 'View: https://claude.ai/code/session_sample'
echo 'Resume with: claude --teleport session_other'
"#,
    );
    assert_eq!(
        cli::launch(Command::new(wrong), "hello")
            .await
            .unwrap_err()
            .code,
        "agent_conversation_turn_unconfirmed"
    );
    // A task's title can say what a refusal says.
    let titled = fixture(
        dir.path(),
        "titled",
        r#"
echo "Created cloud session: Fix the 'Not logged in' error"
sleep 0.3
echo 'View: https://claude.ai/code/session_sample'
echo 'Resume with: claude --teleport session_sample'
"#,
    );
    assert_eq!(
        cli::launch(Command::new(titled), "hello").await.unwrap(),
        "session_sample"
    );
}

#[tokio::test]
async fn refuses_an_old_client_and_an_unacknowledged_send() {
    let dir = tempfile::tempdir().unwrap();
    let old = fixture(dir.path(), "old", "echo '--remote'");
    assert_eq!(cli::check(&old).await.unwrap_err().code, "cloud_claude_old");
    let send = fixture(
        dir.path(),
        "send",
        r#"
cat >/dev/null
echo '{"ok":true,"session_id":"session_other","url":"https://claude.ai/code/session_other"}'
"#,
    );
    assert_eq!(
        cli::send(Command::new(&send), "session_sample", "hello")
            .await
            .unwrap_err()
            .code,
        "agent_conversation_turn_unconfirmed"
    );
    for invalid in [
        "",
        "--local",
        "cse_",
        "session_sample?x",
        "session_sample/other",
    ] {
        assert_eq!(
            cli::send(Command::new(&send), invalid, "hello")
                .await
                .unwrap_err()
                .code,
            "cloud_claude_session"
        );
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn repo(dir: &Path) -> String {
    fs::create_dir(dir).unwrap();
    git(dir, &["init", "-b", "main"]);
    git(dir, &["commit", "--allow-empty", "-m", "initial"]);
    git(
        dir,
        &["remote", "add", "origin", "git@github.com:sample/repo.git"],
    );
    git(dir, &["rev-parse", "HEAD"])
}

fn snapshot(dir: &Path, main: &str, branch: &str, pull: Option<u64>, fork: bool) {
    let oid = "a".repeat(40);
    let head = (!branch.is_empty()).then(|| json!({"target":{"oid":oid}}));
    let nodes: Vec<Value>=pull.into_iter().map(|number|json!({"number":number,"headRefName":branch,"headRefOid":oid,"isCrossRepository":fork})).collect();
    let response = json!({"data":{"repository":{
        "main":{"target":{"oid":main}},"nameWithOwner":"sample/repo","head":head,
        "pullRequests":{"nodes":nodes}
    }}});
    fs::write(dir.join("snapshot"), response.to_string()).unwrap();
}

#[tokio::test]
async fn requires_clean_pushed_main_and_ignores_fork_pull_requests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let head = repo(&root);
    assert_eq!(
        trusted(&root, Some(dir.path())).await.unwrap_err().code,
        "cloud_claude_trust"
    );
    assert!(!dir.path().join(".claude.json").exists());
    let forge = Forge::at(fixture(dir.path(), "gh", "cat ../snapshot"));
    let branch = "claude/dure-sample";
    snapshot(dir.path(), &head, "", None, false);
    assert_eq!(
        github::verify(&root, &forge, branch).await.unwrap(),
        "sample/repo"
    );
    fs::write(root.join("local"), "unpublished").unwrap();
    assert!(github::verify(&root, &forge, branch).await.is_err());
    fs::remove_file(root.join("local")).unwrap();
    git(&root, &["switch", "-c", "feature"]);
    assert!(github::verify(&root, &forge, branch).await.is_err());
    git(&root, &["commit", "--allow-empty", "-m", "local only"]);
    git(&root, &["switch", "main"]);
    assert!(github::verify(&root, &forge, branch).await.is_err());
    git(
        &root,
        &["update-ref", "refs/remotes/origin/feature", "feature"],
    );
    assert!(github::verify(&root, &forge, branch).await.is_ok());
    snapshot(dir.path(), &"b".repeat(40), "", None, false);
    assert!(github::verify(&root, &forge, branch).await.is_err());
    snapshot(dir.path(), &head, branch, Some(9), true);
    assert!(github::verify(&root, &forge, branch).await.is_err());
    let (_, result) = github::read(&root, &forge, "sample/repo", branch)
        .await
        .unwrap();
    assert_eq!(
        result.unwrap().link("sample/repo", branch),
        "https://github.com/sample/repo/tree/claude/dure-sample"
    );
    // Merged PRs can outlive their branches.
    snapshot(dir.path(), &head, branch, Some(8), false);
    let file = dir.path().join("snapshot");
    let mut response: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    response["data"]["repository"]["head"] = Value::Null;
    fs::write(file, response.to_string()).unwrap();
    let (_, result) = github::read(&root, &forge, "sample/repo", branch)
        .await
        .unwrap();
    assert_eq!(
        result.unwrap().link("sample/repo", branch),
        "https://github.com/sample/repo/pull/8"
    );
    for url in [
        "https://github.example/sample/repo",
        "https://secret@github.com/sample/repo",
        "https://github.com/sample/repo?x=1",
    ] {
        git(&root, &["remote", "set-url", "origin", url]);
        assert!(github::verify(&root, &forge, "main").await.is_err());
    }
}

fn intent(binding: &AgentInteractionBindingV1, id: &str) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
        input: format!("message {id}"),
        requested_at_ms: now_ms().unwrap(),
    }
}

#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Claude's cloud needs a terminal, which Dure can't open on Windows yet (#1954)"
)]
async fn launch_queue_reattach_and_confirm_only_a_new_github_result() {
    let (dir, service, binding) = conversation_with_reference("claude", None).await;
    let cwd = dir.path().join("repo");
    let root = cwd.clone();
    let head = repo(&cwd);
    snapshot(dir.path(), &head, "", None, false);
    let forge = Forge::at(fixture(
        dir.path(),
        "gh",
        r#"
case "$*" in *repos/sample/repo*) echo private; exit;; esac
case "$*" in *"owner=sample"*"repo=repo"*"head=refs/heads/claude/dure-"*) ;; *) exit 2;; esac
if [ -r /proc/$$/stat ]; then cut -d ' ' -f 19 /proc/$$/stat; else ps -o nice= -p $$; fi >> ../nice
cat ../snapshot
"#,
    ));
    let priorities = || -> Vec<i32> {
        fs::read_to_string(dir.path().join("nice"))
            .unwrap()
            .lines()
            .map(|line| line.trim().parse().unwrap())
            .collect()
    };
    let program = fixture(
        dir.path(),
        "claude",
        r#"
if [ "$1" = --help ]; then echo '--cloud [description|session_id|url]'; exit; fi
test "$1 $2 $3" = "--setting-sources project --strict-mcp-config"
shift 3
if [ "$1" = --cloud ]; then
  test -t 0 && test -t 1 || exit 1
  printf '%s\n' "$2" >> ../launch
  printf '\033[32mCreated cloud session: hello\033[0m\n'
  echo 'View: https://claude.ai/code/cse_fixture?source=cli'
  echo 'Resume with: claude --teleport cse_fixture'
else
  test "$*" = "-p --cloud cse_fixture --output-format json"
  cat >> ../followups
  if [ -f ../lost ]; then exit 1; fi
  echo '{"ok":true,"session_id":"cse_fixture","url":"https://claude.ai/code/cse_fixture"}'
fi
"#,
    );
    let journal = Journal::new(service.clone(), &binding).await.unwrap();
    journal.start_session().await.unwrap();
    let monitor = Monitor::new(journal, cwd.clone(), forge.clone(), &binding);
    let branch = monitor.branch.clone();
    let first = intent(&binding, "first");
    let provider = ClaudeCloud {
        program,
        profiles: Arc::new(ProviderCredentialProfileRegistry::new(
            dir.path().into(),
            Arc::new(
                SqliteDomainStore::open(dir.path().join("domain.sqlite"))
                    .await
                    .unwrap(),
            ),
        )),
        first_message: first.client_message_id.clone(),
        monitor: Mutex::new(monitor),
    };
    let receipt = service.start_turn(&provider, &first, None).await.unwrap();
    assert_eq!(receipt.provider_receipt.unwrap()["delivery"], "sent");
    let launch = fs::read_to_string(dir.path().join("launch")).unwrap();
    let asked = format!(
        "Whenever you change files of the repository in this conversation, and unless the user says not to publish them: commit them and push the commit to the branch {branch} of sample/repo. Push to no other branch, never force a push, and open a pull request only if the user asks for one. When you push, do it once, after the work for every message you have by then is done.\n\n{}\n",
        first.input
    );
    assert_eq!(launch, asked);
    let page = newest_page(&service, &binding).await;
    // The conversation says what Dure added.
    let added = AgentCloudPushRequestV1 {
        branch: branch.clone(),
        repository: AgentCloudRepositoryV1::Private,
        allowed: false,
    }
    .into_body();
    let says = |page: &AgentTimelinePageV1| {
        let rows = page.rows.iter();
        rows.filter(|row| row.item.body == added).count()
    };
    assert_eq!(says(&page), 1);
    assert_eq!(
        page.binding.provider_conversation_ref.as_deref(),
        Some("cse_fixture")
    );
    assert_eq!(turn_boundaries(&page), ["TurnStarted"]);
    let interrupt = AgentInterruptTurnRequestV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id.clone(),
        runtime: binding.runtime.clone(),
        turn_id: first.turn_id.clone(),
        client_message_id: first.client_message_id.clone(),
        interrupt_request_id: "stop".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    assert_eq!(
        provider
            .interrupt_turn(&page.binding, &interrupt)
            .await
            .unwrap_err()
            .code,
        "cloud_claude_stop"
    );
    snapshot(dir.path(), &head, &branch, None, false);
    let provider = Arc::new(provider);
    let registry = Arc::new(AgentConversationRuntimeRegistry::default());
    registry
        .register(page.binding.clone(), provider.clone())
        .unwrap();
    let api = AgentConversationApi::new(service.clone(), registry);
    let request = |intent: &AgentStartTurnIntentV1| {
        json!({
            "schemaVersion":1, "interactionSessionId":intent.interaction_session_id,
            "turnId":intent.turn_id, "clientMessageId":intent.client_message_id,
            "input":intent.input, "requestedAtMs":intent.requested_at_ms,
        })
    };
    let steer = intent(&binding, "steer");
    for _ in 0..2 {
        let receipt = api
            .dispatch(DELIVER_INPUT_OPERATION, &request(&steer))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receipt["delivery"], "queued");
        assert_eq!(
            receipt["input"]["receipt"]["providerReceipt"]["delivery"],
            "queued"
        );
    }
    assert_eq!(
        fs::read_to_string(dir.path().join("followups")).unwrap(),
        steer.input
    );
    // Someone waits on a start and on a message: both ask GitHub undelayed.
    let waited_on = priorities();
    assert!(waited_on.len() >= 2 && waited_on.iter().all(|nice| *nice < 19));
    let journal = Journal::new(service.clone(), &page.binding).await.unwrap();
    let mut monitor = Monitor::new(journal, cwd, forge, &page.binding);
    monitor.interval = Duration::from_millis(20);
    *provider.monitor.lock().await = monitor;
    provider
        .monitor
        .lock()
        .await
        .restore(&page.binding)
        .await
        .unwrap();
    sleep(Duration::from_millis(250)).await;
    assert_eq!(
        turn_boundaries(&newest_page(&service, &binding).await),
        ["TurnStarted"]
    );
    // GitHub over SSH, served by a repository beside the project.
    let github = dir.path().join("github");
    repo(&github);
    git(&github, &["checkout", "-q", "-b", &branch]);
    git(&github, &["commit", "--allow-empty", "-m", "cloud work"]);
    let pushed = git(&github, &["rev-parse", "HEAD"]);
    let ssh = fixture(
        dir.path(),
        "ssh",
        &format!("exec git upload-pack '{}'", github.display()),
    );
    git(&root, &["config", "core.sshCommand", ssh.to_str().unwrap()]);
    git(&root, &["config", "ssh.variant", "simple"]);
    snapshot(dir.path(), &head, &branch, Some(7), false);
    let file = dir.path().join("snapshot");
    let observed = fs::read_to_string(&file).unwrap();
    fs::write(&file, observed.replace(&"a".repeat(40), &pushed)).unwrap();
    let page = timeout(Duration::from_secs(60), async {
        loop {
            let page = newest_page(&service, &binding).await;
            if page.active_turn.is_none() {
                break page;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(turn_boundaries(&page), ["TurnStarted", "TurnCompleted"]);
    let watched = priorities().split_off(waited_on.len());
    assert!(!watched.is_empty() && watched.iter().all(|nice| *nice == 19));
    assert!(page.rows.iter().any(|row| matches!(
        &row.item.body,
        AgentTimelineItemBodyV1::Message {role: AgentTimelineMessageRoleV1::Assistant, markdown}
        if markdown == "<https://github.com/sample/repo/pull/7>"
    )));
    assert_eq!(
        page.rows
            .iter()
            .find_map(|row| AgentCloudResultV1::read(&row.item.body)),
        Some(AgentCloudResultV1 {
            branch: branch.clone(),
            commit: pushed.clone(),
            state: AgentCloudResultStateV1::Here,
            address_warning: None,
        })
    );
    assert_eq!(git(&root, &["rev-parse", &branch]), pushed);
    // A branch that came back doesn't keep the next cloud agent from starting.
    snapshot(dir.path(), &head, "", None, false);
    let github = Forge::at(fixture(dir.path(), "gh-main", "cat ../snapshot"));
    github::verify(&root, &github, "main").await.unwrap();
    snapshot(dir.path(), &head, &branch, Some(7), false);
    let again = intent(&binding, "again");
    service
        .start_turn(provider.as_ref(), &again, None)
        .await
        .unwrap();
    sleep(Duration::from_millis(250)).await;
    let page = newest_page(&service, &binding).await;
    assert!(page.active_turn.is_some());
    assert_eq!(says(&page), 1);
    assert_eq!(
        fs::read_to_string(dir.path().join("launch")).unwrap(),
        launch
    );
    fs::write(dir.path().join("lost"), "").unwrap();
    let lost = intent(&binding, "lost");
    for _ in 0..2 {
        let receipt = api
            .dispatch(DELIVER_INPUT_OPERATION, &request(&lost))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receipt["delivery"], "unconfirmed");
    }
    assert_eq!(
        fs::read_to_string(dir.path().join("followups")).unwrap(),
        format!("{}{}{}", steer.input, again.input, lost.input)
    );
}

/// Claude may have started all the same, so the conversation says what it was
/// told. Others see this repository, so that is no push by default.
#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Claude's cloud needs a terminal, which Dure can't open on Windows yet (#1954)"
)]
async fn an_unconfirmed_start_still_says_what_dure_added() {
    let (dir, service, binding) = conversation_with_reference("claude", None).await;
    let cwd = dir.path().join("repo");
    let head = repo(&cwd);
    snapshot(dir.path(), &head, "", None, false);
    let forge = Forge::at(fixture(
        dir.path(),
        "gh",
        r#"case "$*" in *repos/sample/repo*) echo public;; *) cat ../snapshot;; esac"#,
    ));
    let program = fixture(
        dir.path(),
        "claude",
        r#"
if [ "$1" = --help ]; then echo '--cloud [description|session_id|url]'; exit; fi
shift 3
printf '%s\n' "$2" > ../launch
"#,
    );
    let journal = Journal::new(service.clone(), &binding).await.unwrap();
    journal.start_session().await.unwrap();
    let monitor = Monitor::new(journal, cwd, forge, &binding);
    let branch = monitor.branch.clone();
    let first = intent(&binding, "first");
    let provider = ClaudeCloud {
        program,
        profiles: Arc::new(ProviderCredentialProfileRegistry::new(
            dir.path().into(),
            Arc::new(
                SqliteDomainStore::open(dir.path().join("domain.sqlite"))
                    .await
                    .unwrap(),
            ),
        )),
        first_message: first.client_message_id.clone(),
        monitor: Mutex::new(monitor),
    };
    let _ = service.start_turn(&provider, &first, None).await;
    let launch = fs::read_to_string(dir.path().join("launch")).unwrap();
    assert!(launch.contains("Commit as noreply@anthropic.com"));
    assert!(launch.contains("git log"));
    assert!(
        launch.starts_with("Only publish what the user asks for."),
        "{launch}"
    );
    let added = AgentCloudPushRequestV1 {
        branch,
        repository: AgentCloudRepositoryV1::Public,
        allowed: false,
    }
    .into_body();
    let page = newest_page(&service, &binding).await;
    assert_eq!(page.binding.provider_conversation_ref, None);
    assert!(page.rows.iter().any(|row| row.item.body == added));
}

/// A cloud Agent's next turn on an account the person forgot still runs on
/// its folder (#3202).
#[tokio::test]
async fn a_forgotten_account_keeps_serving_its_cloud_agents_turns() {
    let (dir, service, mut binding) = conversation_with_reference("claude", None).await;
    let journal = Journal::new(service.clone(), &binding).await.unwrap();
    let monitor = Monitor::new(
        journal,
        dir.path().into(),
        Forge::at(dir.path().join("gh")),
        &binding,
    );
    let provider = ClaudeCloud {
        program: dir.path().join("claude"),
        profiles: Arc::new(ProviderCredentialProfileRegistry::new(
            dir.path().into(),
            Arc::new(
                SqliteDomainStore::open(dir.path().join("domain.sqlite"))
                    .await
                    .unwrap(),
            ),
        )),
        first_message: AgentClientMessageIdV1::new("first").unwrap(),
        monitor: Mutex::new(monitor),
    };
    let (login, folder) = provider
        .profiles
        .forgotten_login_for_test("claude", "claude-work")
        .await;
    binding.execution_profile = login;
    let command = provider.command(&binding).await.unwrap();
    assert!(
        command
            .as_std()
            .get_envs()
            .any(|(_, value)| value == Some(folder.as_os_str())),
        "{command:?}"
    );
}

async fn mark_effect_from_previous_backend(path: &Path, client_message_id: &str) {
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE agent_turn_effects \
         SET provider_receipt_json = json_object('owner', 'previous') \
         WHERE client_message_id = ?1",
    )
    .bind(client_message_id)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
}

fn push_cloud_commit(
    dir: &Path,
    github: &Path,
    head: &str,
    branch: &str,
    pull: Option<u64>,
    message: &str,
) -> String {
    git(github, &["commit", "--allow-empty", "-m", message]);
    let pushed = git(github, &["rev-parse", "HEAD"]);
    snapshot(dir, head, branch, pull, false);
    let file = dir.join("snapshot");
    let observed = fs::read_to_string(&file).unwrap();
    fs::write(&file, observed.replace(&"a".repeat(40), &pushed)).unwrap();
    pushed
}

fn unconfirmed_errors(page: &AgentTimelinePageV1, turn_id: &AgentTurnIdV1) -> usize {
    page.rows
        .iter()
        .filter(|row| {
            row.item.turn_id.as_ref() == Some(turn_id)
                && matches!(
                    &row.item.body,
                    AgentTimelineItemBodyV1::Error { code, .. }
                        if code == AGENT_INPUT_UNCONFIRMED_ERROR_CODE
                )
        })
        .count()
}

/// If Dure ends while sending a follow-up message that opened a new Claude
/// Cloud turn, the next backend marks delivery unconfirmed, never sends it
/// again, and follows GitHub from the pre-send baseline (#4541).
#[tokio::test]
#[cfg_attr(
    windows,
    ignore = "Claude's cloud needs a terminal, which Dure can't open on Windows yet (#1954)"
)]
async fn interrupted_followup_start_follows_github_and_marks_unconfirmed() {
    let (dir, service, binding) = conversation_with_reference("claude", None).await;
    let db_path = dir.path().join("domain.sqlite");
    let store = Arc::new(SqliteDomainStore::open(&db_path).await.unwrap());
    let cwd = dir.path().join("repo");
    let head = repo(&cwd);
    snapshot(dir.path(), &head, "", None, false);
    let forge = Forge::at(fixture(
        dir.path(),
        "gh",
        r#"
case "$*" in *repos/sample/repo*) echo private; exit;; esac
cat ../snapshot
"#,
    ));
    let program = fixture(
        dir.path(),
        "claude",
        r#"
if [ "$1" = --help ]; then echo '--cloud [description|session_id|url]'; exit; fi
shift 3
if [ "$1" = --cloud ]; then
  printf '\033[32mCreated cloud session: hello\033[0m\n'
  echo 'View: https://claude.ai/code/cse_fixture?source=cli'
  echo 'Resume with: claude --teleport cse_fixture'
else
  cat >> ../followups
  if [ -f ../hold ]; then
    : > ../sending
    sleep 30
  fi
  echo '{"ok":true,"session_id":"cse_fixture","url":"https://claude.ai/code/cse_fixture"}'
fi
"#,
    );
    let journal = Journal::new(service.clone(), &binding).await.unwrap();
    journal.start_session().await.unwrap();
    let mut monitor = Monitor::new(journal, cwd.clone(), forge.clone(), &binding);
    monitor.interval = Duration::from_millis(20);
    let branch = monitor.branch.clone();
    let first = intent(&binding, "first");
    let provider = Arc::new(ClaudeCloud {
        program: program.clone(),
        profiles: Arc::new(ProviderCredentialProfileRegistry::new(
            dir.path().into(),
            store.clone(),
        )),
        first_message: first.client_message_id.clone(),
        monitor: Mutex::new(monitor),
    });
    service
        .start_turn(provider.as_ref(), &first, None)
        .await
        .unwrap();
    let github = dir.path().join("github");
    repo(&github);
    git(&github, &["checkout", "-q", "-b", &branch]);
    let ssh = fixture(
        dir.path(),
        "ssh",
        &format!("exec git upload-pack '{}'", github.display()),
    );
    git(&cwd, &["config", "core.sshCommand", ssh.to_str().unwrap()]);
    git(&cwd, &["config", "ssh.variant", "simple"]);
    let sha1 = push_cloud_commit(dir.path(), &github, &head, &branch, Some(7), "turn 1");
    let page = timeout(Duration::from_secs(60), async {
        loop {
            let page = newest_page(&service, &binding).await;
            if page.active_turn.is_none() {
                break page;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(git(&cwd, &["rev-parse", &branch]), sha1);

    // Part A: no pre-send cloud_watch row (e.g. upgrade from an earlier backend
    // that exited mid-send). Turn 2 is open in the timeline with a prepared
    // effect owned by the previous backend.
    let second = intent(&page.binding, "second");
    store.record_agent_turn_intent(&second, None).await.unwrap();
    mark_effect_from_previous_backend(&db_path, second.client_message_id.as_str()).await;

    let journal = Journal::new(service.clone(), &page.binding).await.unwrap();
    let mut monitor = Monitor::new(journal, cwd.clone(), forge.clone(), &page.binding);
    monitor.interval = Duration::from_millis(20);
    monitor.restore(&page.binding).await.unwrap();
    let restored = Arc::new(ClaudeCloud {
        program: program.clone(),
        profiles: Arc::new(ProviderCredentialProfileRegistry::new(
            dir.path().into(),
            store.clone(),
        )),
        first_message: first.client_message_id.clone(),
        monitor: Mutex::new(monitor),
    });
    let registry = Arc::new(AgentConversationRuntimeRegistry::default());
    registry
        .register_attached(&service, &page.binding, restored.clone())
        .await
        .unwrap();
    let api = AgentConversationApi::new(service.clone(), registry.clone());
    let replay = json!({
        "schemaVersion": 1,
        "interactionSessionId": second.interaction_session_id,
        "turnId": second.turn_id,
        "clientMessageId": second.client_message_id,
        "input": second.input,
        "requestedAtMs": second.requested_at_ms,
    });
    let receipt = api
        .dispatch(DELIVER_INPUT_OPERATION, &replay)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt["delivery"], "unconfirmed");
    assert!(!dir.path().join("followups").exists());
    let after_restore = newest_page(&service, &binding).await;
    assert_eq!(unconfirmed_errors(&after_restore, &second.turn_id), 1);
    assert!(after_restore.active_turn.is_some());

    // Turn 1's commit/PR must not falsely close Turn 2.
    sleep(Duration::from_millis(200)).await;
    assert!(newest_page(&service, &binding).await.active_turn.is_some());

    // Once Claude Cloud pushes Turn 2's commit and PR, the restored monitor
    // brings the branch and closes Turn 2.
    let sha2 = push_cloud_commit(dir.path(), &github, &head, &branch, Some(8), "turn 2");
    let completed = timeout(Duration::from_secs(60), async {
        loop {
            let page = newest_page(&service, &binding).await;
            if page.active_turn.is_none() {
                break page;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(git(&cwd, &["rev-parse", &branch]), sha2);
    assert!(completed.rows.iter().any(|row| matches!(
        &row.item.body,
        AgentTimelineItemBodyV1::Message { role: AgentTimelineMessageRoleV1::Assistant, markdown }
            if markdown == "<https://github.com/sample/repo/pull/8>"
    )));

    // Part B: an intervening push/PR exists on GitHub before Turn 3 starts,
    // then the backend ends mid-cli::send. The persisted pre-send watch keeps
    // that intervening commit from falsely completing Turn 3.
    let _intervening =
        push_cloud_commit(dir.path(), &github, &head, &branch, Some(9), "intervening");
    fs::write(dir.path().join("hold"), "").unwrap();
    let third = intent(&completed.binding, "third");
    let send_service = service.clone();
    let send_provider = restored.clone();
    let send_intent = third.clone();
    let in_flight = tokio::spawn(async move {
        let _ = send_service
            .start_turn(send_provider.as_ref(), &send_intent, None)
            .await;
    });
    timeout(Duration::from_secs(10), async {
        while !dir.path().join("sending").exists() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    in_flight.abort();
    let _ = in_flight.await;
    fs::remove_file(dir.path().join("hold")).unwrap();
    mark_effect_from_previous_backend(&db_path, third.client_message_id.as_str()).await;

    let journal = Journal::new(service.clone(), &completed.binding)
        .await
        .unwrap();
    let mut monitor = Monitor::new(journal, cwd.clone(), forge.clone(), &completed.binding);
    monitor.interval = Duration::from_millis(20);
    monitor.restore(&completed.binding).await.unwrap();
    // Restoring a second time must not duplicate the unconfirmed notice.
    monitor.restore(&completed.binding).await.unwrap();
    let restored_third = Arc::new(ClaudeCloud {
        program: program.clone(),
        profiles: Arc::new(ProviderCredentialProfileRegistry::new(
            dir.path().into(),
            store.clone(),
        )),
        first_message: first.client_message_id.clone(),
        monitor: Mutex::new(monitor),
    });
    let third_registry = Arc::new(AgentConversationRuntimeRegistry::default());
    third_registry
        .register_attached(&service, &completed.binding, restored_third)
        .await
        .unwrap();
    let third_api = AgentConversationApi::new(service.clone(), third_registry);
    let third_replay = json!({
        "schemaVersion": 1,
        "interactionSessionId": third.interaction_session_id,
        "turnId": third.turn_id,
        "clientMessageId": third.client_message_id,
        "input": third.input,
        "requestedAtMs": third.requested_at_ms,
    });
    let third_receipt = third_api
        .dispatch(DELIVER_INPUT_OPERATION, &third_replay)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(third_receipt["delivery"], "unconfirmed");
    assert_eq!(
        fs::read_to_string(dir.path().join("followups")).unwrap(),
        third.input
    );
    let after_third_restore = newest_page(&service, &binding).await;
    assert_eq!(unconfirmed_errors(&after_third_restore, &third.turn_id), 1);

    // Intervening commit/PR #9 must not falsely close Turn 3.
    sleep(Duration::from_millis(200)).await;
    assert!(newest_page(&service, &binding).await.active_turn.is_some());

    // Turn 3's own push closes Turn 3.
    let sha3 = push_cloud_commit(dir.path(), &github, &head, &branch, Some(10), "turn 3");
    let finished = timeout(Duration::from_secs(60), async {
        loop {
            let page = newest_page(&service, &binding).await;
            if page.active_turn.is_none() {
                break page;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(git(&cwd, &["rev-parse", &branch]), sha3);
    assert!(finished.rows.iter().any(|row| matches!(
        &row.item.body,
        AgentTimelineItemBodyV1::Message { role: AgentTimelineMessageRoleV1::Assistant, markdown }
            if markdown == "<https://github.com/sample/repo/pull/10>"
    )));
}

/// If Dure ends while sending the very first Claude Cloud message before any
/// hosted session ID was recorded, the next backend marks delivery unconfirmed
/// and closes the turn so stopping the agent is not blocked forever (#4541).
#[tokio::test]
async fn interrupted_initial_launch_closes_turn_as_unconfirmed() {
    let (dir, service, binding) = conversation_with_reference("claude", None).await;
    let db_path = dir.path().join("domain.sqlite");
    let store = Arc::new(SqliteDomainStore::open(&db_path).await.unwrap());
    let journal = Journal::new(service.clone(), &binding).await.unwrap();
    journal.start_session().await.unwrap();
    let first = intent(&binding, "first");
    store.record_agent_turn_intent(&first, None).await.unwrap();
    mark_effect_from_previous_backend(&db_path, first.client_message_id.as_str()).await;

    let journal = Journal::new(service.clone(), &binding).await.unwrap();
    let mut monitor = Monitor::new(
        journal,
        dir.path().into(),
        Forge::at(dir.path().join("unused-gh")),
        &binding,
    );
    monitor.restore(&binding).await.unwrap();
    let commands = Arc::new(ClaudeCloud {
        program: dir.path().join("unused-claude"),
        profiles: Arc::new(ProviderCredentialProfileRegistry::new(
            dir.path().into(),
            store,
        )),
        first_message: first.client_message_id.clone(),
        monitor: Mutex::new(monitor),
    });
    let registry = Arc::new(AgentConversationRuntimeRegistry::default());
    registry
        .register_attached(&service, &binding, commands)
        .await
        .unwrap();

    let page = newest_page(&service, &binding).await;
    assert_eq!(page.active_turn, None);
    assert_eq!(
        turn_boundaries(&page),
        ["TurnStarted", "TurnFailed provider_error"]
    );
    assert_eq!(unconfirmed_errors(&page, &first.turn_id), 1);
    let failure_id = page.latest_failure.as_ref().unwrap().item_id.clone();
    assert_eq!(
        failed_turn_only_message(
            &page.rows,
            &page.live_text,
            &failure_id,
            &InputShownOnce::default()
        ),
        None
    );

    let api = AgentConversationApi::new(service.clone(), registry);
    let replay = json!({
        "schemaVersion": 1,
        "interactionSessionId": first.interaction_session_id,
        "turnId": first.turn_id,
        "clientMessageId": first.client_message_id,
        "input": first.input,
        "requestedAtMs": first.requested_at_ms,
    });
    let receipt = api
        .dispatch(DELIVER_INPUT_OPERATION, &replay)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt["delivery"], "unconfirmed");
}
