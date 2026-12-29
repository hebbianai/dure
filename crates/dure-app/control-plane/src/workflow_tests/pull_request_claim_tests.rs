use super::{goal_runtime_fixture, orchestration_backend_request};
use crate::ServiceState;
use crate::pull_requests::{
    PassIo, PullRequestObserver, WATCH_WINDOW_MS, follow,
    tests::{MINUTE, ScriptedForge, T0, checked, pull_request},
};
use crate::workflow_launch::HmuxWorkflowSessionLauncher;
use dure_app::{AgentIdV1, DomainStore, WorkClaimPutRequestV1};
use dure_app::{OperationIdV1, PullRequestEventRecordV1, listed_pull_request_facts};
use dure_session_runtime::workflow_launch::started_hosts::Generation;
use dure_source_control::forge::MAX_HEAD_BRANCHES;
use serde_json::{Value, json};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

struct Fixture {
    root: TempDir,
    state: Arc<ServiceState>,
    db: SqlitePool,
    forge: ScriptedForge,
    observer: PullRequestObserver,
    dir: String,
}

impl Fixture {
    async fn new() -> Self {
        let (root, state) = goal_runtime_fixture().await;
        for args in [
            &["init", "-b", "main"][..],
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/trunk",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .current_dir(root.path())
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        let db = SqlitePool::connect_with(
            SqliteConnectOptions::new().filename(state.store.database_path()),
        )
        .await
        .unwrap();
        let dir = dure_git_checkout::locate_checkout(root.path())
            .unwrap()
            .git_common_dir;
        let fixture = Self {
            root,
            state: Arc::new(state),
            db,
            dir,
            forge: ScriptedForge::default(),
            observer: PullRequestObserver::default(),
        };
        fixture.run("coordinator-1", None).await;
        fixture
    }

    async fn run(&self, agent: &str, branch: Option<&str>) {
        let mut receipt =
            json!({"plan":{"agentId":agent,"request":{"worktree":{"kind":"project_root"}}}});
        if let Some(branch) = branch {
            receipt["plan"]["request"]["worktree"] = json!({"kind":"dedicated","branch":branch});
            receipt["checkoutRegistration"] =
                json!({"instance":{"gitCommonDir": self.dir, "canonicalPath":self.root.path()}});
        }
        sqlx::query("INSERT INTO agent_spawn_receipts (operation_id,idempotency_key,plan_token,state,last_sequence,receipt_json,created_at_ms,updated_at_ms)
            VALUES (?1,?1,'token','succeeded',1,?2,?3,?3)")
            .bind(format!("run-{agent}")).bind(receipt.to_string()).bind(T0)
            .execute(&self.db).await.unwrap();
    }

    async fn second_agent(&self, session: &str) {
        let store = &self.state.store;
        let first = AgentIdV1::new("coordinator-1").unwrap();
        let mut agent = store.agent(&first).await.unwrap().unwrap();
        agent.agent_id = AgentIdV1::new("second").unwrap();
        agent.display_name = "Reviewer".into();
        store.upsert_agent(&agent).await.unwrap();
        let mut binding = store
            .agent_checkpoint_binding_authority(&first)
            .await
            .unwrap()
            .unwrap();
        binding.binding.agent_id = agent.agent_id;
        binding.binding.session_id = session.into();
        binding.terminal_epoch = "second-terminal".into();
        store
            .upsert_agent_checkpoint_binding_authority(&binding)
            .await
            .unwrap();
    }

    async fn rebind(&self) {
        let agent = AgentIdV1::new("coordinator-1").unwrap();
        let mut binding = self
            .state
            .store
            .agent_checkpoint_binding_authority(&agent)
            .await
            .unwrap()
            .unwrap();
        binding.binding.session_id = "after".into();
        binding.binding.binding_generation += 1;
        binding.terminal_epoch = "after".into();
        self.state
            .store
            .upsert_agent_checkpoint_binding_authority(&binding)
            .await
            .unwrap();
    }

    async fn remove_agent(&self, agent: &str) {
        sqlx::query("INSERT OR IGNORE INTO agent_runtime_selections(agent_id,schema_version,provider_id,interaction_profile,revision,selection_json,updated_at_ms) VALUES (?1,1,'provider.codex','native_cli',1,'{}',1)").bind(agent).execute(&self.db).await.unwrap();
        sqlx::query(r#"INSERT INTO agent_runtime_closes(operation_id,idempotency_key,agent_id,state,journal_revision,record_json,removal_json,created_at_ms,updated_at_ms)
                VALUES ('remove','remove',?1,'stopped',2,'{"intent":{"source":{"revision":1}}}','{}',1,1)"#).bind(agent).execute(&self.db).await.unwrap();
    }

    fn claim(&self, branch: &str) -> Value {
        json!({"holder":"coordinator-session","sessionId":"coordinator-session","workspaceId":"coordinator-workspace","repository":self.dir,"branch":branch})
    }

    async fn put(&self, claim: Value, at: i64) {
        let request: WorkClaimPutRequestV1 =
            serde_json::from_value(json!({"schemaVersion":1, "claim":claim})).unwrap();
        self.state
            .store
            .put_work_claim(&request, at, None)
            .await
            .unwrap();
    }

    async fn wire_put(&self, body: Value) -> Value {
        let answer = super::request_over_test_connection(
            self.state.clone(),
            "work_claim.put",
            "work_claim.v1",
            body,
        )
        .await;
        assert_eq!(answer["kind"], crate::BACKEND_RESPONSE_KIND, "{answer}");
        answer["result"].clone()
    }

    // The client side of the test socket runs in this process.
    fn host(&mut self, agent: &str, generation: Generation) {
        let launcher =
            HmuxWorkflowSessionLauncher::new("/nowhere/runtime".into(), "/nowhere".into());
        let host = hmux_client::exact_local_process_generation(std::process::id()).unwrap();
        launcher.started_hosts().started(generation.clone(), host);
        launcher.started_hosts().give(agent, &generation);
        Arc::get_mut(&mut self.state)
            .unwrap()
            .credential_aware_workflow_launcher = Arc::new(launcher);
    }

    async fn host_chat(&mut self) {
        use super::agent_conversation_activity_tests::{host_chat_runtime, relay_of};

        let (chat, _) = super::child_result_delivery_tests::chat_agent(
            &self.state,
            "chat",
            "Writer",
            "conversation",
            "interaction",
        )
        .await;
        let session = relay_of(&chat.binding);
        self.host("chat", Generation::of(&session));
        host_chat_runtime(
            Arc::get_mut(&mut self.state).unwrap(),
            super::HostingChatRuntime {
                session,
                binding: chat.binding,
                recorded_relay: None,
                activity: super::ProviderActivity::Unreported,
            },
        );
    }

    async fn observe(&mut self, at: i64) {
        self.observer
            .wake(
                &PassIo {
                    reviews: Some(&self.state),
                    store: self.state.store.as_ref(),
                    forge: &self.forge,
                    observations: self.state.pull_requests.observations(),
                    exists: &|path| Path::new(path).is_dir(),
                },
                at,
            )
            .await
            .unwrap();
    }

    async fn wake(&mut self, at: i64) -> Vec<String> {
        self.observe(at).await;
        let requests = self.forge.requests();
        assert!(requests.len() <= 1);
        requests
            .into_iter()
            .flat_map(|(dir, branches)| {
                assert_eq!(dir, Path::new(&self.dir));
                assert!(branches.len() <= MAX_HEAD_BRANCHES);
                branches
            })
            .collect()
    }

    async fn history(&self) -> Vec<PullRequestEventRecordV1> {
        self.state
            .store
            .pull_request_events_of_runs(&[OperationIdV1::new("run-coordinator-1").unwrap()])
            .await
            .unwrap()
    }

    // Reopening rebuilds Run receipts from the journal. The fixture's
    // synthetic receipt has no journal, so read by the surviving agent.
    async fn agent_history(&self, agent: &str) -> Vec<PullRequestEventRecordV1> {
        self.state
            .store
            .pull_request_events_of_agent(&AgentIdV1::new(agent).unwrap())
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn every_claimed_branch_of_one_agent_is_watched_once() {
    let mut f = Fixture::new().await;
    let put = async |f: &Fixture, issue: &str, branch: &str, at| {
        let mut claim = f.claim(branch);
        claim["issue"] = json!(issue);
        let body = json!({"schemaVersion":1,"claim":claim,"keepOtherIssues":true});
        f.state
            .store
            .put_work_claim(&serde_json::from_value(body).unwrap(), at, None)
            .await
            .unwrap();
    };
    put(&f, "1", "one", T0).await;
    put(&f, "2", "two", T0).await;
    put(&f, "3", "one", T0 + 1).await;
    let mut watched = f.wake(T0 + MINUTE).await;
    watched.sort();
    assert_eq!(watched, ["one", "two"]);
    // Refreshing the second branch must not hide a merge since the last poll.
    put(&f, "2", "two", T0 + 130 * MINUTE).await;
    f.forge
        .show("two", pull_request(1, Some("2026-12-06T02:00:00Z")));
    f.wake(T0 + 131 * MINUTE).await;
    assert_eq!(f.history().await.len(), 2);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "a caller's agent isn't known yet (#1954)")]
async fn agent_process_must_still_match_the_live_generation_when_making_a_claim() {
    let mut f = Fixture::new().await;
    f.host(
        "coordinator-1",
        Generation::new(
            "coordinator-workspace",
            "coordinator-session",
            "coordinator-host",
            "coordinator-terminal",
        ),
    );
    let recorded = f
        .wire_put(json!({"schemaVersion":1, "claim":f.claim("before")}))
        .await;
    assert_eq!(recorded["claim"]["agentId"], "coordinator-1");
    f.rebind().await;
    let mut stale = f.claim("stale");
    stale["holder"] = json!("after");
    stale["sessionId"] = json!("after");
    let unplaced = f.wire_put(json!({"schemaVersion":1, "claim":stale})).await;
    assert_eq!(unplaced["recorded"], true);
    // The host proof is stale, but the new session still identifies the agent.
    assert_eq!(f.wake(crate::now_ms().unwrap()).await, ["stale"]);
    assert!(unplaced["claim"].get("agentId").is_none());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "a caller's agent isn't known yet (#1954)")]
async fn a_chat_claim_gets_its_pull_request_across_restart_and_end_until_removal() {
    let mut f = Fixture::new().await;
    f.host_chat().await;
    let result = f
        .wire_put(json!({"schemaVersion":1, "claim":{
            "repository":f.dir, "holder":"1290", "branch":"topic", "paths":[]
        }}))
        .await;
    assert_eq!(result["claim"]["agentId"], "chat");
    let now = crate::now_ms().unwrap();
    f.forge.show("topic", pull_request(12, None));
    assert_eq!(f.wake(now).await, ["topic"]);
    f.state =
        Arc::new(super::reopen_goal_runtime_fixture(&f.state, f.state.store.database_path()).await);
    f.observer = PullRequestObserver::default();
    sqlx::query(
        r#"INSERT INTO agent_runtime_closes(operation_id,idempotency_key,agent_id,state,
            journal_revision,record_json,created_at_ms,updated_at_ms)
            VALUES ('end','end','chat','stopped',2,'{"intent":{"source":{"revision":1}}}',1,1)"#,
    )
    .execute(&f.db)
    .await
    .unwrap();
    assert_eq!(f.wake(now + MINUTE).await, ["topic"]);
    let events = f.agent_history("chat").await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event.subject.agent_id.as_str(), "chat");
    assert_eq!(events[0].event.pull_request.number, 12);
    assert_eq!(events[0].event.source, dure_app::PullRequestSourceV1::Claim);
    sqlx::query("UPDATE agent_runtime_closes SET removal_json='{}' WHERE operation_id='end'")
        .execute(&f.db)
        .await
        .unwrap();
    assert!(f.wake(now + 2 * MINUTE).await.is_empty());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "a caller's agent isn't known yet (#1954)")]
async fn a_claim_cannot_impersonate_another_agent_even_with_its_exact_terminal_ids() {
    let mut f = Fixture::new().await;
    f.host_chat().await;
    f.put(f.claim("original"), T0).await;
    let mut claim = f.claim("topic");
    claim["holder"] = json!("coordinator-1");
    claim["agentId"] = json!("coordinator-1");
    let result = f
        .wire_put(json!({"schemaVersion":1, "claim":claim, "agentId":"coordinator-1"}))
        .await;
    assert_eq!(result["claim"]["agentId"], "chat");
    let rows = f
        .state
        .store
        .branch_claim_candidates(0, None)
        .await
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|(run, _)| (run.agent_id.as_str(), run.branch.as_str()))
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([("chat", "topic"), ("coordinator-1", "original")])
    );
}

#[tokio::test]
async fn an_unplaced_process_needs_a_matching_session_and_workspace() {
    let mut f = Fixture::new().await;
    let mut claim = f.claim("topic");
    claim["workspaceId"] = json!("elsewhere");
    claim["agentId"] = json!("coordinator-1");
    let result = f
        .wire_put(json!({"schemaVersion":1, "claim":claim,"agentId":"coordinator-1"}))
        .await;
    assert_eq!(result["recorded"], true);
    assert!(result["claim"].get("agentId").is_none());
    let rows = f.state.store.work_claims(Some(&f.dir)).await.unwrap().0;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].claim.session_id.as_deref(),
        Some("coordinator-session")
    );
    assert!(f.wake(crate::now_ms().unwrap()).await.is_empty());
}

#[tokio::test]
async fn a_terminal_without_a_host_proof_still_gets_its_branch_pull_request() {
    let mut f = Fixture::new().await;
    f.state =
        Arc::new(super::reopen_goal_runtime_fixture(&f.state, f.state.store.database_path()).await);
    let result = f
        .wire_put(json!({"schemaVersion":1, "claim":f.claim("topic")}))
        .await;
    assert_eq!(result["recorded"], true);
    f.forge.show("topic", pull_request(12, None));
    assert_eq!(f.wake(crate::now_ms().unwrap()).await, ["topic"]);
    assert!(result["claim"].get("agentId").is_none());
    let events = f.agent_history("coordinator-1").await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event.subject.agent_id.as_str(), "coordinator-1");
    assert_eq!(events[0].event.pull_request.number, 12);
    assert_eq!(events[0].event.pull_request.head_branch, "topic");
    assert_eq!(events[0].event.source, dure_app::PullRequestSourceV1::Claim);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "a caller's agent isn't known yet (#1954)")]
async fn run_issue_records_the_workers_session_without_replacing_the_launchers_branch() {
    let mut f = Fixture::new().await;
    f.host_chat().await;
    let mut claim = f.claim("topic");
    claim["issue"] = json!("1290");
    claim["holder"] = json!("launcher");
    let own = f.wire_put(json!({"schemaVersion":1, "claim":claim})).await;
    assert_eq!(own["claim"]["agentId"], "chat");
    claim["holder"] = claim["sessionId"].clone();
    claim.as_object_mut().unwrap().remove("branch");
    let worker = f.wire_put(json!({"schemaVersion":1, "claim":claim})).await;
    assert_eq!(worker["recorded"], true);
    assert!(worker["claim"].get("agentId").is_none());
    assert_eq!(f.state.store.work_claims(None).await.unwrap().0.len(), 2);
    assert_eq!(f.wake(crate::now_ms().unwrap()).await, ["topic"]);
    // An agent's own note is never part of the launcher's automatic claim.
    claim["note"] = json!("my work");
    let custom = f
        .wire_put(json!({"schemaVersion":1, "claim":claim, "dryRun":true}))
        .await;
    assert_eq!(custom["claim"]["agentId"], "chat");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "a caller's agent isn't known yet (#1954)")]
async fn terminal_then_chat_then_another_terminal_replace_one_agents_claim() {
    let mut f = Fixture::new().await;
    f.host_chat().await;
    sqlx::query(
        "INSERT INTO agent_runtime_session_history VALUES
         ('before','work','chat',1),('after','work','chat',2)",
    )
    .execute(&f.db)
    .await
    .unwrap();
    let terminal = |session: &str| {
        json!({"holder":session,"sessionId":session,"workspaceId":"work",
               "repository":f.dir,"branch":session,"issue":"1290"})
    };
    f.put(terminal("before"), T0).await;
    let mut body = json!({"schemaVersion":1, "dryRun":true, "claim":{
        "repository":f.dir,"holder":"chat","branch":"topic","issue":"1290"
    }});
    let preview = f.wire_put(body.clone()).await;
    assert_eq!(preview["overlaps"], json!([]));
    let rows = f.state.store.work_claims(None).await.unwrap().0;
    assert_eq!(rows[0].claim.holder, "before");
    body["dryRun"] = json!(false);
    let recorded = f.wire_put(body).await;
    assert_eq!(recorded["overlaps"], preview["overlaps"]);
    let rows = f.state.store.work_claims(None).await.unwrap().0;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].claim.holder, "chat");
    f.put(terminal("after"), crate::now_ms().unwrap()).await;
    let rows = f.state.store.work_claims(None).await.unwrap().0;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].claim.holder, "after");
    assert_eq!(f.wake(crate::now_ms().unwrap()).await, ["after"]);
}

#[tokio::test]
async fn a_claim_observes_an_existing_open_pr_once_across_restarts_and_keeps_its_history() {
    let mut f = Fixture::new().await;
    assert!(f.wake(T0).await.is_empty());
    f.put(f.claim("topic"), T0 + 70 * MINUTE).await;
    f.forge.show("topic", pull_request(12, None));
    assert_eq!(f.wake(T0 + 71 * MINUTE).await, ["topic"]);
    let history = f.history().await;
    assert_eq!(history.len(), 1);
    let facts = listed_pull_request_facts(&history, |_| true);
    assert_eq!(json!(facts)[0]["source"], "claim");
    assert_eq!(history[0].event.occurred_at_ms, T0 + 60 * MINUTE);
    f.observer = PullRequestObserver::default();
    f.forge
        .show("topic", pull_request(12, Some("2026-12-06T02:00:00Z")));
    f.wake(T0 + 121 * MINUTE).await;
    f.observer = PullRequestObserver::default();
    assert!(f.wake(T0 + 122 * MINUTE).await.is_empty());
    f.state
        .store
        .release_work_claim(&f.dir, "coordinator-session")
        .await
        .unwrap();
    assert!(f.wake(T0 + 123 * MINUTE).await.is_empty());
    assert_eq!(
        f.history()
            .await
            .iter()
            .map(|r| r.event.kind.code())
            .collect::<Vec<_>>(),
        ["pr.opened", "pr.merged"]
    );
}

#[tokio::test]
async fn a_run_wins_over_a_claim_in_one_bounded_rotation() {
    let mut f = Fixture::new().await;
    f.run("owner", Some("topic")).await;
    f.put(f.claim("topic"), T0 + 1).await;
    f.forge.show("topic", pull_request(7, None));
    assert_eq!(f.wake(T0 + 61 * MINUTE).await, ["topic"]);
    assert!(f.history().await.is_empty());
    let events = f
        .state
        .store
        .pull_request_events_of_agent(&AgentIdV1::new("owner").unwrap())
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        json!(listed_pull_request_facts(&events, |_| true))[0]["source"],
        "run"
    );
    for i in 0..MAX_HEAD_BRANCHES {
        f.run(&format!("other-{i}"), Some(&format!("topic-{i}")))
            .await;
    }
    f.put(f.claim("mine"), T0 + 62 * MINUTE).await;
    f.observer = PullRequestObserver::default();
    let first = f.wake(T0 + 62 * MINUTE).await;
    assert_eq!(first.len(), MAX_HEAD_BRANCHES);
    assert!(first.contains(&"mine".into()));
    let all: BTreeSet<_> = first
        .into_iter()
        .chain(f.wake(T0 + 63 * MINUTE).await)
        .collect();
    assert_eq!(all.len(), MAX_HEAD_BRANCHES + 2);
}

#[tokio::test]
async fn only_the_newest_claim_owns_new_events_and_the_switch_stays_personal() {
    let mut f = Fixture::new().await;
    f.second_agent("other").await;
    f.put(f.claim("topic"), T0).await;
    f.forge.show("topic", pull_request(12, None));
    f.wake(T0 + 61 * MINUTE).await;
    let mut claim = f.claim("topic");
    claim["holder"] = json!("other");
    claim["sessionId"] = json!("other");
    f.put(claim, T0 + 62 * MINUTE).await;
    let other = AgentIdV1::new("second").unwrap();
    f.state.store.follow_checks(&other, true).await.unwrap();
    f.forge.show("topic", checked("FAILURE", &"a".repeat(40)));
    assert_eq!(f.wake(T0 + 63 * MINUTE).await, ["topic"]);
    let pending = f
        .state
        .pull_requests
        .observations()
        .failures
        .pending(&f.state.store)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].agent, other);
    let events = f
        .state
        .store
        .pull_request_events_of_agent(&other)
        .await
        .unwrap();
    let facts = listed_pull_request_facts(&events, |s| s.agent_id == other);
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].number, 12);
    f.forge
        .show("topic", pull_request(12, Some("2026-12-06T02:00:00Z")));
    f.wake(T0 + 121 * MINUTE).await;
    let history = f.history().await;
    assert_eq!(
        history
            .iter()
            .map(|r| (r.event.kind.code(), r.event.subject.agent_id.as_str()))
            .collect::<Vec<_>>(),
        [
            ("pr.opened", "coordinator-1"),
            ("pr.opened", "second"),
            ("pr.checks", "second"),
            ("pr.merged", "second")
        ]
    );
}

#[tokio::test]
async fn branch_changes_start_a_new_watch_and_release_and_expiry_end_it() {
    let mut f = Fixture::new().await;
    f.put(f.claim("old"), T0).await;
    assert_eq!(f.wake(T0 + MINUTE).await, ["old"]);
    let changed = T0 + 130 * MINUTE;
    f.put(f.claim("new"), changed).await;
    f.forge
        .show("new", pull_request(1, Some("2026-12-06T02:00:00Z")));
    assert_eq!(f.wake(changed).await, ["new"]);
    assert!(f.history().await.is_empty());
    f.state
        .store
        .release_work_claim(&f.dir, "coordinator-session")
        .await
        .unwrap();
    assert!(f.wake(changed + MINUTE).await.is_empty());
    f.put(f.claim("again"), changed + 2 * MINUTE).await;
    assert_eq!(
        f.wake(changed + 2 * MINUTE + WATCH_WINDOW_MS).await,
        ["again"]
    );
    assert!(
        f.wake(changed + 13 * MINUTE + WATCH_WINDOW_MS)
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn only_a_unique_local_session_in_its_own_repository_can_add_a_branch() {
    let mut f = Fixture::new().await;
    for branch in ["(detached)", "trunk", "-x"] {
        f.put(f.claim(branch), T0).await;
        assert!(f.wake(T0).await.is_empty());
    }
    for field in ["branch", "sessionId", "workspaceId"] {
        let mut claim = f.claim("missing");
        claim["issue"] = json!("1290");
        claim.as_object_mut().unwrap().remove(field);
        f.put(claim, T0).await;
        assert!(f.wake(T0).await.is_empty());
    }
    let other = Fixture::new().await;
    let mut foreign = f.claim("foreign");
    foreign["repository"] = json!(other.dir);
    foreign["worktree"] = json!(other.root.path());
    f.put(foreign, T0).await;
    assert!(f.wake(T0).await.is_empty());
    f.put(f.claim("here"), T0).await;
    assert_eq!(f.wake(T0).await, ["here"]);
    f.second_agent("coordinator-session").await;
    assert!(f.wake(T0 + MINUTE).await.is_empty());
}

#[tokio::test]
async fn a_removed_agent_or_missing_folder_ends_the_watch_even_with_an_open_pr() {
    for missing in [true, false] {
        let mut f = Fixture::new().await;
        f.put(f.claim("topic"), T0).await;
        f.forge.show("topic", pull_request(12, None));
        assert_eq!(f.wake(T0 + 61 * MINUTE).await, ["topic"]);
        if missing {
            sqlx::query("UPDATE workspaces SET root_path=?1")
                .bind(f.root.path().join("gone").to_str())
                .execute(&f.db)
                .await
                .unwrap();
        } else {
            f.remove_agent("coordinator-1").await;
        }
        assert!(f.wake(T0 + 62 * MINUTE).await.is_empty());
    }
}

#[tokio::test]
async fn follow_accepts_a_claim_and_drops_the_failure_on_release_or_replacement() {
    for release in [true, false] {
        let mut f = Fixture::new().await;
        let now = crate::now_ms().unwrap();
        f.put(f.claim("topic"), now).await;
        let mut request = orchestration_backend_request(&f.state, "follow", "", Value::Null);
        request.operation = follow::GET.into();
        request.expected.required_capabilities = vec![follow::CAPABILITY.into()];
        request.body = json!({"schemaVersion":1,"agentId":"coordinator-1"});
        assert_eq!(
            follow::dispatch(&f.state, &request).await.unwrap()["canFollow"],
            true
        );
        request.operation = follow::SET.into();
        request.body["followChecks"] = json!(true);
        assert_eq!(
            follow::dispatch(&f.state, &request).await.unwrap()["followChecks"],
            true
        );
        f.forge.show("topic", checked("FAILURE", &"b".repeat(40)));
        assert_eq!(f.wake(now).await, ["topic"]);
        let due = f
            .state
            .pull_requests
            .observations()
            .failures
            .pending(&f.state.store)
            .await
            .unwrap();
        assert_eq!(due.len(), 1);
        let delivery = &due[0];
        assert!(
            f.state
                .pull_requests
                .observations()
                .failures
                .current(&f.state.store, delivery)
                .await
                .unwrap()
        );
        delivery.record(&f.state, "waiting").await.unwrap();
        if release {
            f.state
                .store
                .release_work_claim(&f.dir, "coordinator-session")
                .await
                .unwrap();
        } else {
            f.put(f.claim("different"), now + 1).await;
        }
        let failures = &f.state.pull_requests.observations().failures;
        assert!(!failures.current(&f.state.store, delivery).await.unwrap());
        failures.pass(&f.state).await.unwrap();
        assert_eq!(
            f.state
                .store
                .check_delivery(&delivery.url, &"b".repeat(40))
                .await
                .unwrap()
                .as_deref(),
            Some("withdrawn")
        );
    }
}

#[tokio::test]
async fn refreshing_the_same_branch_preserves_its_start_and_a_new_branch_uses_its_own() {
    let mut f = Fixture::new().await;
    f.put(f.claim("topic"), T0).await;
    assert_eq!(f.wake(T0).await, ["topic"]);
    f.put(f.claim("topic"), T0 + 130 * MINUTE).await;
    f.observer = PullRequestObserver::default();
    f.forge
        .show("topic", pull_request(1, Some("2026-12-06T02:00:00Z")));
    f.wake(T0 + 131 * MINUTE).await;
    assert_eq!(f.history().await.len(), 2);
    f.put(f.claim("next"), T0 + 132 * MINUTE).await;
    assert_eq!(f.wake(T0 + 141 * MINUTE).await, ["next"]);
}

#[tokio::test]
async fn a_run_after_a_claim_lists_and_follows_the_open_pull_request() {
    let mut f = Fixture::new().await;
    f.put(f.claim("topic"), T0).await;
    f.forge.show("topic", pull_request(12, None));
    f.wake(T0 + 61 * MINUTE).await;
    f.second_agent("other").await;
    f.run("second", Some("topic")).await;
    sqlx::query("UPDATE agent_spawn_receipts SET created_at_ms=?1, updated_at_ms=?1 WHERE planned_agent_id='second'")
        .bind(T0+62*MINUTE).execute(&f.db).await.unwrap();
    let agent = AgentIdV1::new("second").unwrap();
    f.state.store.follow_checks(&agent, true).await.unwrap();
    f.forge.show("topic", checked("FAILURE", &"a".repeat(40)));
    assert_eq!(f.wake(T0 + 63 * MINUTE).await, ["topic"]);
    let events = f
        .state
        .store
        .pull_request_events_of_agent(&agent)
        .await
        .unwrap();
    let facts = listed_pull_request_facts(&events, |s| s.agent_id == agent);
    assert_eq!(facts.len(), 1);
    assert_eq!(json!(facts)[0]["source"], "run");
    let failures = &f.state.pull_requests.observations().failures;
    let pending = failures.pending(&f.state.store).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].agent, agent);
    assert!(failures.current(&f.state.store, &pending[0]).await.unwrap());
}

#[tokio::test]
async fn a_claim_survives_rebinding_and_only_the_newest_session_branch_is_watched() {
    let mut f = Fixture::new().await;
    f.put(f.claim("before"), T0).await;
    f.rebind().await;
    assert_eq!(f.wake(T0 + MINUTE).await, ["before"]);
    let mut claim = f.claim("now");
    claim["holder"] = json!("after");
    claim["sessionId"] = json!("after");
    f.put(claim, T0 + 2 * MINUTE).await;
    assert_eq!(f.wake(T0 + 2 * MINUTE).await, ["now"]);
    let rows = f.state.store.work_claims(Some(&f.dir)).await.unwrap().0;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].claim.holder, "after");
}

#[tokio::test]
async fn a_claim_in_a_second_clone_cannot_replace_the_runs_answer() {
    let mut f = Fixture::new().await;
    let other = Fixture::new().await;
    f.second_agent("other").await;
    f.run("second", Some("topic")).await;
    sqlx::query("UPDATE agent_spawn_receipts SET receipt_json=json_set(receipt_json,
        '$.checkoutRegistration.instance.gitCommonDir',?1,'$.checkoutRegistration.instance.canonicalPath',?2)
        WHERE planned_agent_id='second'").bind(&other.dir).bind(other.root.path().to_str()).execute(&f.db).await.unwrap();
    let owner = AgentIdV1::new("second").unwrap();
    f.state.store.follow_checks(&owner, true).await.unwrap();
    f.forge.show("topic", checked("FAILURE", &"a".repeat(40)));
    f.observe(T0 + 61 * MINUTE).await;
    f.put(f.claim("topic"), T0 + 61 * MINUTE + 1).await;
    f.forge.show("topic", checked("SUCCESS", &"a".repeat(40)));
    f.observe(T0 + 61 * MINUTE + 2).await;
    assert_eq!(f.forge.requests().len(), 2);
    let due = f
        .state
        .pull_requests
        .observations()
        .failures
        .pending(&f.state.store)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].agent, owner);
}

#[tokio::test]
async fn a_git_read_error_does_not_end_a_claim_or_withdraw_its_message() {
    let mut f = Fixture::new().await;
    let now = crate::now_ms().unwrap();
    f.put(f.claim("topic"), now).await;
    let agent = AgentIdV1::new("coordinator-1").unwrap();
    f.state.store.follow_checks(&agent, true).await.unwrap();
    f.forge.show("topic", checked("FAILURE", &"a".repeat(40)));
    f.wake(now).await;
    let failures = &f.state.pull_requests.observations().failures;
    let due = failures.pending(&f.state.store).await.unwrap();
    assert_eq!(due.len(), 1);
    due[0].record(&f.state, "waiting").await.unwrap();
    let head = f.root.path().join(".git/HEAD");
    std::fs::rename(&head, head.with_extension("saved")).unwrap();
    assert!(failures.current(&f.state.store, &due[0]).await.unwrap());
    assert_eq!(f.wake(now + MINUTE).await, ["topic"]);
}

#[tokio::test]
async fn follow_reports_the_agent_without_a_run_that_took_over_the_claim() {
    let mut f = Fixture::new().await;
    let now = crate::now_ms().unwrap();
    f.put(f.claim("topic"), now - 1).await;
    f.second_agent("new").await;
    let mut claim = f.claim("topic");
    claim["sessionId"] = json!("new");
    claim["holder"] = json!("new");
    f.put(claim, now).await;
    f.state
        .store
        .follow_checks(&AgentIdV1::new("coordinator-1").unwrap(), true)
        .await
        .unwrap();
    f.wake(now).await;
    let mut request = orchestration_backend_request(&f.state, "follow", "", Value::Null);
    request.operation = follow::GET.into();
    request.body = json!({"schemaVersion":1,"agentId":"coordinator-1"});
    let answer = follow::dispatch(&f.state, &request).await.unwrap();
    assert_eq!(answer["canFollow"], false);
    assert_eq!(answer["followChecks"], true);
    assert_eq!(answer["claimedBy"], "Reviewer");
    request.body["agentId"] = json!("second");
    assert_eq!(
        follow::dispatch(&f.state, &request).await.unwrap()["canFollow"],
        true
    );
}

async fn release_after_rebinding(refresh: bool) {
    let mut f = Fixture::new().await;
    f.second_agent("other").await;
    let mut other = f.claim("separate");
    other["holder"] = json!("other");
    other["sessionId"] = json!("other");
    f.put(other, T0).await;
    f.put(f.claim("topic"), T0).await;
    f.rebind().await;
    if refresh {
        let mut claim = f.claim("topic");
        claim["holder"] = json!("after");
        claim["sessionId"] = json!("after");
        f.put(claim, T0 + MINUTE).await;
    }
    assert!(f.wake(T0 + 2 * MINUTE).await.contains(&"topic".to_string()));
    let released = f
        .state
        .store
        .release_work_claim(&f.dir, "after")
        .await
        .unwrap();
    assert_eq!(f.wake(T0 + 3 * MINUTE).await, ["separate"]);
    assert_eq!(released.unwrap().claim.branch.as_deref(), Some("topic"));
    let rows = f.state.store.work_claims(Some(&f.dir)).await.unwrap().0;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].claim.holder, "other");
}

#[tokio::test]
async fn releasing_a_refreshed_claim_cannot_revive_an_earlier_session() {
    release_after_rebinding(true).await;
}

#[tokio::test]
async fn a_rebound_session_can_release_its_claim_without_writing_it_again() {
    release_after_rebinding(false).await;
}

/// Otherwise the merge is never recorded, or an older Run on the branch gets
/// it, and its agent can be cleared away for a merge that wasn't its own.
#[tokio::test]
async fn a_removed_run_gets_the_merge_on_its_branch_unless_a_claim_holds_it() {
    for claimed_meanwhile in [false, true] {
        let mut f = Fixture::new().await;
        f.second_agent("owner").await;
        f.run("older", Some("topic")).await;
        sqlx::query(
            "UPDATE agent_spawn_receipts SET created_at_ms=?1 WHERE operation_id='run-older'",
        )
        .bind(T0 - MINUTE)
        .execute(&f.db)
        .await
        .unwrap();
        f.run("second", Some("topic")).await;
        f.forge.show("topic", pull_request(12, None));
        assert_eq!(f.wake(T0 + 61 * MINUTE).await, ["topic"]);
        f.remove_agent("second").await;
        if claimed_meanwhile {
            f.put(f.claim("topic"), T0 + 62 * MINUTE).await;
            assert_eq!(f.wake(T0 + 63 * MINUTE).await, ["topic"]);
            f.state
                .store
                .release_work_claim(&f.dir, "coordinator-session")
                .await
                .unwrap();
        }
        f.forge
            .show("topic", pull_request(12, Some("2026-12-06T02:00:00Z")));
        assert_eq!(f.wake(T0 + 121 * MINUTE).await, ["topic"]);
        let runs = ["run-second", "run-older"].map(|run| OperationIdV1::new(run).unwrap());
        let events = f
            .state
            .store
            .pull_request_events_of_runs(&runs)
            .await
            .unwrap();
        let of = |agent: &str| -> Vec<_> {
            events
                .iter()
                .filter(|record| record.event.subject.agent_id.as_str() == agent)
                .map(|record| record.event.kind.code())
                .collect()
        };
        assert_eq!(
            of("second"),
            ["pr.opened", "pr.merged"],
            "{claimed_meanwhile}"
        );
        assert!(of("older").is_empty());
    }
}

#[tokio::test]
async fn a_claim_takes_over_a_removed_runs_branch_without_losing_the_run_history() {
    let mut f = Fixture::new().await;
    f.second_agent("owner").await;
    f.run("second", Some("topic")).await;
    f.forge.show("topic", pull_request(12, None));
    assert_eq!(f.wake(T0 + 61 * MINUTE).await, ["topic"]);
    let owner = AgentIdV1::new("second").unwrap();
    let before = f
        .state
        .store
        .pull_request_events_of_agent(&owner)
        .await
        .unwrap();
    assert_eq!(before.len(), 1);
    f.remove_agent("second").await;
    f.put(f.claim("topic"), T0 + 62 * MINUTE).await;
    for minute in [63, 64] {
        assert_eq!(f.wake(T0 + minute * MINUTE).await, ["topic"]);
        let history = f.history().await;
        assert_eq!(history.len(), 2);
        assert_eq!(history[0], before[0]);
        assert_eq!(history[1].event.subject.agent_id.as_str(), "coordinator-1");
        assert_eq!(
            history[1].event.source,
            dure_app::PullRequestSourceV1::Claim
        );
        f.observer = PullRequestObserver::default();
    }
}

#[tokio::test]
async fn phone_pull_requests_include_claims_and_clear_an_old_heads_failure() {
    let mut f = Fixture::new().await;
    f.second_agent("other").await;
    f.run("second", Some("other")).await;
    f.put(f.claim("topic"), T0).await;
    let agents = ["coordinator-1", "second"];
    for (minute, answer, failed) in [
        (61, checked("FAILURE", &"a".repeat(40)), true),
        // No check event replaces the old failure on this push.
        (62, pull_request(12, None), false),
        (63, checked("PENDING", &"b".repeat(40)), false),
    ] {
        f.forge.show("topic", answer);
        assert!(
            f.wake(T0 + minute * MINUTE)
                .await
                .contains(&"topic".to_owned())
        );
        let rows = follow::statuses(&f.state, &agents).await.unwrap();
        let pr = rows["coordinator-1"].pull_request.as_ref().unwrap();
        assert_eq!((pr.number, pr.checks_failed), (12, failed));
        assert_eq!(rows["second"].following, Some(false));
        assert_eq!(rows["second"].pull_request, None);
        assert!(f.forge.requests().is_empty());
    }
}

#[tokio::test]
async fn follow_statuses_offer_active_claimed_branches_and_drop_taken_ones() {
    let switch = |following| dure_phone_hub::agent_follow_pr::PullRequestStatus {
        following: Some(following),
        pull_request: None,
    };
    let f = Fixture::new().await;
    f.second_agent("second-session").await;
    let first = AgentIdV1::new("coordinator-1").unwrap();
    let now = crate::now_ms().unwrap();

    assert!(
        follow::statuses(&f.state, &["coordinator-1", "second"])
            .await
            .unwrap()
            .is_empty()
    );

    f.put(f.claim("topic"), now).await;
    assert_eq!(
        follow::statuses(&f.state, &["coordinator-1", "second"])
            .await
            .unwrap(),
        std::collections::HashMap::from([("coordinator-1".into(), switch(false))])
    );
    follow::set_follow(&f.state, &first, true).await.unwrap();
    assert_eq!(
        follow::statuses(&f.state, &["coordinator-1", "second"])
            .await
            .unwrap(),
        std::collections::HashMap::from([("coordinator-1".into(), switch(true))])
    );

    let mut second_claim = f.claim("topic");
    second_claim["holder"] = json!("second-session");
    second_claim["sessionId"] = json!("second-session");
    f.put(second_claim, now + 1).await;
    assert_eq!(
        follow::statuses(&f.state, &["coordinator-1", "second"])
            .await
            .unwrap(),
        std::collections::HashMap::from([
            ("coordinator-1".into(), switch(true)),
            ("second".into(), switch(false)),
        ])
    );

    follow::set_follow(&f.state, &first, false).await.unwrap();
    assert_eq!(
        follow::statuses(&f.state, &["coordinator-1", "second"])
            .await
            .unwrap(),
        std::collections::HashMap::from([("second".into(), switch(false))])
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn pr_review_a_claim_without_a_run_uses_its_workspace_for_manual_and_automatic_review() {
    use crate::pull_requests::review::REVIEW;
    use dure_app_sqlite::pr_review::ProjectReader;
    use dure_source_control::forge::HeadRevision;
    for automatic in [false, true] {
        let mut f = Fixture::new().await;
        sqlx::query("DELETE FROM agent_spawn_receipts WHERE operation_id='run-coordinator-1'")
            .execute(&f.db)
            .await
            .unwrap();
        let agent = AgentIdV1::new("coordinator-1").unwrap();
        let workspace = f
            .state
            .store
            .agent(&agent)
            .await
            .unwrap()
            .unwrap()
            .workspace_id;
        let project = f
            .state
            .store
            .workspace(&workspace)
            .await
            .unwrap()
            .unwrap()
            .project_id;
        let reader = super::known_agent(&f.state, "finch", "reader-project").await;
        f.state.phone_hub.secrets.test().roots.insert(
            reader.as_str().into(),
            hmux_client::ProcessDescriptor {
                process_id: 20,
                start_marker: "start".into(),
            },
        );
        if automatic {
            f.state
                .store
                .set_project_reader(
                    project.as_str(),
                    Some(&ProjectReader {
                        id: reader.clone(),
                        name: "finch".into(),
                        backend: None,
                    }),
                )
                .await
                .unwrap();
        }
        let head = "a".repeat(40);
        let revision = HeadRevision {
            head_ref_oid: head.clone(),
            base_ref_name: "main".into(),
            base_ref_oid: "b".repeat(40),
            is_draft: false,
        };
        let mut pr = checked("SUCCESS", &head);
        pr.revision = Some(revision.clone());
        f.put(f.claim("agent/untrusted"), T0 + 70 * MINUTE).await;
        f.forge.show("agent/untrusted", pr);
        assert_eq!(f.wake(T0 + 71 * MINUTE).await, ["agent/untrusted"]);
        let history = f
            .state
            .store
            .pull_request_events_of_agent(&agent)
            .await
            .unwrap();
        let opening = &history[0].event.event_id;
        assert!(opening.starts_with("claim:"));
        if !automatic {
            let show =
                crate::pull_requests::tests::review_forge(Arc::get_mut(&mut f.state).unwrap());
            show("OPEN", revision);
            let mut wire = orchestration_backend_request(&f.state, "manual", "", Value::Null);
            wire.operation = REVIEW.into();
            wire.expected.required_capabilities = vec!["agent_runtime.pr_review.v1".into()];
            wire.body = json!({"schemaVersion":1,"agentId":agent,"readerId":reader,"number":12});
            let reply = crate::dispatch(&f.state, &wire).await.unwrap();
            assert_eq!(reply["state"], "waiting", "{reply}");
        }
        let q = f
            .state
            .store
            .review_at(opening, &head)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(q.reader, reader);
        assert_eq!(q.details.project.is_some(), automatic);
    }
}
