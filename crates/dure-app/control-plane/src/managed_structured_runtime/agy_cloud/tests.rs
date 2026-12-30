use super::*;
use crate::agent_conversation::AgentConversationService;
use crate::fixture_executable::write_fixture_executable;
use crate::fixture_programs::absolute;
use crate::timeline_bridge_test_support::{conversation_with_reference, newest_page, turn_ends};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout};

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn both_clients_run_on_the_selected_account_and_never_the_host_default() {
    let provider = ProviderIdV1::new("antigravity").unwrap();
    let account = PathBuf::from(absolute("/fixture/login with spaces"));
    let login =
        crate::provider_credential_profile::test_support::account_environment(&provider, &account)
            .unwrap();
    for arg in ["--remote-agent", "agentview"] {
        let command = vec!["/fixture/agy".into(), arg.into()];
        assert!(
            terminal::account_command(command.clone(), &ProviderStateEnvironment::default())
                .is_err()
        );
        assert_eq!(
            terminal::account_command(command, &login).unwrap(),
            [
                "/usr/bin/env",
                "AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1",
                "/fixture/agy",
                "--gemini_dir",
                account.join(".gemini").to_str().unwrap(),
                arg
            ]
        );
    }
}

const ID: &str = "889433a9-049b-4b5a-af2f-8a8be49e0a34";

// A script substitutes only the PTY. FRAME polls a rendered viewport. All
// other input, including Escape and Ctrl+C, is recorded by the executable.
const CLI: &str = r#"#!/bin/sh
set -eu
if [ "$1" = --help ]; then echo '--remote-agent --project --conversation agentview'; exit 0; fi
id=889433a9-049b-4b5a-af2f-8a8be49e0a34
pwd -P >> folders
echo "$*" >> args
case "$*" in
  "--remote-agent --project=project_a"|"--remote-agent --project=project_a --conversation=$id") view=no; rm -f active canceled ;;
  "agentview --remote-agent $id") view=yes ;;
  *) exit 1 ;;
esac
mode=$(cat mode)
project=project_a
state=ready
count=0
while IFS= read -r input; do
  if [ "$input" != FRAME ]; then
    [ "$view" = no ] || exit 2
    printf '%s\n' "$input" >> writes
    case "$input" in
      /projects) state=resources ;;
      "$(printf '\033')") state=ready ;;
      "$(printf '\003')") touch canceled ;;
      *) touch active; if [ "$mode" = lost-receipt ]; then exit 0; fi ;;
    esac
    echo OK
    continue
  fi
  count=$((count+1))
  case "$mode" in
    fallback) if [ "$count" -gt 1 ]; then echo 'remote · CLI Project (host)'; continue; fi ;;
    missing) echo 'Project not found'; continue ;;
    trust) echo 'Do you trust the contents of this project?'; continue ;;
    consent) echo 'Accept terms to continue?'; continue ;;
    login) echo 'Sign in'; continue ;;
  esac
  if [ "$state" = resources ]; then
    repo=sample/repo
    if [ "$mode" = other ]; then repo=other/repo; fi
    if [ "$mode" = no-repo ]; then repo=; fi
    printf 'Selected remote project: %s|Name: Project A|Repository: %s|Esc to close\n' "$project" "$repo"
    continue
  fi
  if [ "$view" = yes ] && [ "$mode" = wrong-view ]; then project=other; fi
  header="Remote project: $project|Conversation: $id"
  if [ -e canceled ]; then echo "$header|Canceled"; continue; fi
  if [ -e active ]; then
    if [ "$mode" = lost ]; then exit 0; fi
    if [ -e finish ]; then
      if [ "$view" = no ]; then echo "$header|Assistant|Finished the tests|Completed"; else echo "$header|Completed"; fi
    else
      echo "$header|Working"
    fi
  elif [ "$view" = yes ]; then echo "$header|Idle"
  else echo "$header|>"; fi
done
"#;

pub(super) struct Fixture {
    child: Child,
    out: BufReader<ChildStdout>,
}
impl Fixture {
    pub(super) fn launch(cwd: &Path, command: Vec<String>) -> Result<Self, CommandError> {
        let mut child = Command::new(&command[0])
            .args(&command[1..])
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Ok(Self { child, out })
    }
    async fn exchange(&mut self, text: &str) -> Result<String, CommandError> {
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(format!("{text}\n").as_bytes())
            .await
            .map_err(|_| lost())?;
        let mut line = String::new();
        if self.out.read_line(&mut line).await.map_err(|_| lost())? == 0 {
            return Err(lost());
        }
        Ok(line.trim_end().replace('|', "\n"))
    }
    pub(super) async fn read(&mut self) -> Result<String, CommandError> {
        self.exchange("FRAME").await
    }
    pub(super) async fn send(
        &mut self,
        expected: String,
        input: Input,
    ) -> Result<(), CommandError> {
        assert_eq!(self.read().await?, expected);
        let bytes = match input {
            Input::Submit(s) => s,
            Input::Escape => "\x1b".into(),
            Input::Interrupt => "\x03".into(),
        };
        assert_eq!(self.exchange(&bytes).await?, "OK");
        Ok(())
    }
}

struct Pilot {
    dir: TempDir,
    remote: Remote,
    binding: AgentInteractionBindingV1,
    service: Arc<AgentConversationService<SqliteDomainStore>>,
}

impl Pilot {
    async fn new(mode: &str) -> Self {
        let (dir, service, binding) = conversation_with_reference("antigravity", None).await;
        let program = dir.path().join("agy");
        write_fixture_executable(
            &program,
            CLI.replace("pwd -P", crate::fixture_programs::PRINT_FOLDER),
        );
        std::fs::write(dir.path().join("mode"), mode).unwrap();
        for args in [
            vec!["init", "-q"],
            vec![
                "remote",
                "add",
                "origin",
                "https://github.com/sample/repo.git",
            ],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(dir.path())
                    .args(args)
                    .status()
                    .await
                    .unwrap()
                    .success()
            );
        }
        let journal = Arc::new(Journal::new(service.clone(), &binding).await.unwrap());
        journal.start_session().await.unwrap();
        let store = Arc::new(
            SqliteDomainStore::open(dir.path().join("domain.sqlite"))
                .await
                .unwrap(),
        );
        let workspace = super::super::agent_workspace(store.as_ref(), &binding)
            .await
            .unwrap();
        let mut project = store.project(&workspace.project_id).await.unwrap().unwrap();
        project.root_path = dunce::canonicalize(dir.path())
            .unwrap()
            .to_str()
            .unwrap()
            .into();
        store.upsert_project(&project).await.unwrap();
        let remote = Remote {
            launcher: Launcher::Fixture,
            program,
            store: store.clone(),
            project_id: workspace.project_id,
            project: "project_a".into(),
            first: AgentClientMessageIdV1::new("first").unwrap(),
            journal,
            active: Arc::default(),
            profiles: Arc::new(ProviderCredentialProfileRegistry::new(
                dir.path().into(),
                store,
            )),
        };
        Self {
            dir,
            service,
            binding,
            remote,
        }
    }
    fn intent(&self, id: &str) -> AgentStartTurnIntentV1 {
        AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: self.binding.interaction_session_id.clone(),
            runtime: self.binding.runtime.clone(),
            turn_id: AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
            input: format!("hello {id}"),
            requested_at_ms: now_ms().unwrap(),
        }
    }
    async fn page(&self) -> AgentTimelinePageV1 {
        newest_page(&self.service, &self.binding).await
    }
    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }
    async fn wait(&self, delivery: &str) -> AgentTimelinePageV1 {
        timeout(Duration::from_secs(10),async {
            loop {
                let page=self.page().await;
                if (delivery=="end" && page.active_turn.is_none()) || page.rows.iter().any(|row|matches!(
                    &row.item.body, AgentTimelineItemBodyV1::ProviderEvidence{namespace,kind,value}
                    if namespace=="antigravity" && kind=="cloud_delivery" && value["delivery"]==delivery
                )) {return page}
                sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap()
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn no_task_or_answer_on_fallback_missing_project_prompt_or_wrong_attachment() {
    for mode in [
        "fallback",
        "missing",
        "trust",
        "consent",
        "login",
        "other",
        "no-repo",
        "wrong-view",
    ] {
        let p = Pilot::new(mode).await;
        assert!(
            p.service
                .start_turn(&p.remote, &p.intent("first"), None)
                .await
                .is_err(),
            "{mode}"
        );
        let owner = matches!(mode, "trust" | "consent" | "login");
        let page = p
            .wait(if owner { "waiting_owner" } else { "blocked" })
            .await;
        assert!(page.binding.provider_conversation_ref.is_none());
        assert_eq!(
            p.file("writes"),
            match mode {
                "other" | "no-repo" => "/projects\n",
                "wrong-view" => "/projects\n\x1b\n",
                _ => "",
            },
            "{mode}"
        );
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn client_and_viewer_use_the_registered_project_even_with_a_linked_workspace() {
    let p = Pilot::new("ready").await;
    let root = dunce::canonicalize(p.dir.path()).unwrap();
    let store = p.remote.store.as_ref();
    let mut workspace = super::super::agent_workspace(store, &p.binding)
        .await
        .unwrap();
    let linked = ".worktrees/worker";
    for args in [
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-q",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "fixture",
        ],
        vec!["worktree", "add", "-q", "--detach", linked],
    ] {
        assert!(
            Command::new("git")
                .current_dir(&root)
                .args(["-c", "core.hooksPath=/dev/null"])
                .args(args)
                .status()
                .await
                .unwrap()
                .success()
        );
    }
    workspace.root_path = root.join(linked).to_str().unwrap().into();
    store.upsert_workspace(&workspace).await.unwrap();
    p.service
        .start_turn(&p.remote, &p.intent("first"), None)
        .await
        .unwrap();
    assert_eq!(
        p.file("folders"),
        format!("{}\n", crate::fixture_programs::printed(&root)).repeat(2)
    );
    assert!(!root.join(linked).join("args").exists());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_different_project_or_missing_root_never_falls_back_to_the_workspace() {
    for mismatch in [false, true] {
        let mut p = Pilot::new("ready").await;
        let store = p.remote.store.as_ref();
        let mut project = store.project(&p.remote.project_id).await.unwrap().unwrap();
        if mismatch {
            p.remote.project_id = ProjectIdV1::new("other").unwrap();
            project.project_id = p.remote.project_id.clone();
        } else {
            project.root_path = p.dir.path().join("missing").to_str().unwrap().into();
        }
        store.upsert_project(&project).await.unwrap();
        assert!(
            p.service
                .start_turn(&p.remote, &p.intent("first"), None)
                .await
                .is_err()
        );
        assert!(p.file("args").is_empty());
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn only_exact_remote_confirmation_completes_a_turn_and_resume_is_by_id() {
    let p = Pilot::new("complete").await;
    p.service
        .start_turn(&p.remote, &p.intent("first"), None)
        .await
        .unwrap();
    p.wait("working").await;
    std::fs::write(p.dir.path().join("finish"), "").unwrap();
    let page = p.wait("end").await;
    assert_eq!(turn_ends(&page), ["TurnCompleted"]);
    assert!(page.rows.iter().any(|row|matches!(&row.item.body,AgentTimelineItemBodyV1::Message{role:AgentTimelineMessageRoleV1::Assistant,markdown} if markdown=="Finished the tests")));
    assert_eq!(page.binding.provider_conversation_ref.as_deref(), Some(ID));
    std::fs::remove_file(p.dir.path().join("finish")).unwrap();
    p.service
        .start_turn(&p.remote, &p.intent("next"), None)
        .await
        .unwrap();
    assert_eq!(
        p.file("args"),
        format!(
            "--remote-agent --project=project_a\nagentview --remote-agent {ID}\n--remote-agent --project=project_a --conversation={ID}\nagentview --remote-agent {ID}\n"
        )
    );
    assert_eq!(
        p.file("writes"),
        "/projects\n\x1b\nhello first\n/projects\n\x1b\nhello next\n"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn losing_the_submit_receipt_never_authorizes_retry_or_stop() {
    let p = Pilot::new("lost-receipt").await;
    assert!(
        p.service
            .start_turn(&p.remote, &p.intent("first"), None)
            .await
            .is_err()
    );
    p.wait("unconfirmed").await;
    assert!(p.remote.stop_client().await.is_err());
    assert!(
        p.service
            .start_turn(&p.remote, &p.intent("next"), None)
            .await
            .is_err()
    );
    assert_eq!(p.file("writes").matches("hello").count(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_missing_login_generation_cannot_use_the_default_account() {
    let mut p = Pilot::new("ready").await;
    p.binding.execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "missing".into(),
        credential_generation: Some("generation-1".into()),
    };
    assert!(p.remote.login(&p.binding).await.is_err());
    assert!(p.file("args").is_empty());
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_lost_terminal_is_neither_a_result_nor_a_stop() {
    let p = Pilot::new("lost").await;
    p.service
        .start_turn(&p.remote, &p.intent("first"), None)
        .await
        .unwrap();
    let page = p.wait("unconfirmed").await;
    assert!(turn_ends(&page).is_empty());
    assert!(page.active_turn.is_some());
    assert!(p.remote.stop_client().await.is_err());
    assert_eq!(p.file("writes").matches("hello").count(), 1);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn ctrl_c_only_once_and_wait_for_remote_cancellation() {
    let p = Pilot::new("stop").await;
    let intent = p.intent("first");
    p.service
        .start_turn(&p.remote, &intent, None)
        .await
        .unwrap();
    let mut request = AgentInterruptTurnRequestV1 {
        schema_version: 1,
        interaction_session_id: p.binding.interaction_session_id.clone(),
        runtime: p.binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new("other").unwrap(),
        client_message_id: intent.client_message_id,
        interrupt_request_id: "interrupt".into(),
        requested_at_ms: now_ms().unwrap(),
    };
    assert!(p.remote.interrupt(Some(&request)).await.is_err());
    assert!(!p.file("writes").contains('\x03'));
    request.turn_id = intent.turn_id;
    p.remote.interrupt(Some(&request)).await.unwrap();
    assert!(p.remote.stop_client().await.is_err());
    assert_eq!(p.file("writes").matches('\x03').count(), 1);
    assert_eq!(turn_ends(&p.wait("end").await), ["TurnCanceled"]);
    p.remote.stop_client().await.unwrap();
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn commands_and_unbound_followups_never_launch() {
    let p = Pilot::new("ready").await;
    for text in ["/project", "!echo", "ok\n/exit", "hello\x1b"] {
        let mut intent = p.intent("first");
        intent.input = text.into();
        assert!(p.remote.start(&p.binding, &intent).await.is_err());
    }
    assert!(
        p.remote
            .start(&p.binding, &p.intent("second"))
            .await
            .is_err()
    );
    assert!(p.file("args").is_empty());
}

/// A cloud Agent's next turn on an account the person forgot still runs on
/// its folder (#3202).
#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn a_forgotten_account_keeps_serving_its_cloud_agents_turns() {
    let mut p = Pilot::new("ready").await;
    let (login, folder) = p
        .remote
        .profiles
        .forgotten_login_for_test("antigravity", "antigravity-work")
        .await;
    p.binding.execution_profile = login;
    let login = p.remote.login(&p.binding).await.unwrap();
    assert!(
        login
            .values()
            .values()
            .any(|value| std::path::Path::new(value) == folder),
        "{:?}",
        login.values()
    );
}
