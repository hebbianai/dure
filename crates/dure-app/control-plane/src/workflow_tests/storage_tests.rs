use super::agent_stake_tests::{remove, stop_and_keep};
use super::child_result_delivery_tests::{register_child_project, spawn_registered_child};
use super::*;

mod app_answers;

async fn storage_request(state: &Arc<ServiceState>, operation: &str, body: Value) -> Value {
    request_over_test_connection(Arc::clone(state), operation, "storage.v1", body).await
}

fn git(directory: &std::path::Path, arguments: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .status()
        .unwrap();
    assert!(status.success(), "git {arguments:?}");
}

/// A worktree the checkout authority created for a Run that has finished.
fn finished_worktree(repository: &std::path::Path, name: &str) -> std::path::PathBuf {
    fs::create_dir_all(repository.join(".worktrees")).unwrap();
    let target = repository.join(".worktrees").join(name);
    let spawn = OperationIdV1::new(format!("spawn-{name}")).unwrap();
    let creation =
        dure_git_checkout::prepare_git_checkout_creation(repository, &target, &spawn, &["HEAD"])
            .unwrap()
            .expect("a fresh path admits creation")
            .admit()
            .unwrap();
    git(
        repository,
        &[
            "worktree",
            "add",
            "-b",
            name,
            target.to_str().unwrap(),
            "HEAD",
        ],
    );
    creation.activate().unwrap();
    dure_git_checkout::release_git_checkout_registration(
        &dure_git_checkout::capture_git_checkout_registration(&target)
            .unwrap()
            .unwrap(),
        &spawn,
        &OperationIdV1::new(format!("release-{name}")).unwrap(),
    )
    .unwrap();
    target
}

/// A worktree in use says who holds it, by the claims on it, and that a stopped
/// Agent still does, so a person who wants the space back knows whom to remove
/// (#2424). A holder that is no Agent is counted: removing the Agents alone
/// would not free the worktree.
#[tokio::test]
async fn a_worktree_in_use_names_the_agents_that_hold_it() {
    let (_root, mut state, _launcher, _prompt_deliverer) =
        fixture(vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let _repository = register_child_project(&state).await;
    let worker = spawn_registered_child(
        &state,
        json!({
            "agentName": "worker",
            "idempotencyKey": "storage-worker",
            "worktree": { "kind": "dedicated", "branch": "worker" },
        }),
    )
    .await;
    let run = spawn_registered_child(
        &state,
        json!({
            "agentName": "lead",
            "worktree": { "kind": "dedicated", "branch": "lead" },
        }),
    )
    .await;
    let lead = run.plan.agent_id.clone();
    let state = Arc::new(state);
    let inspect = async || {
        let inspected =
            storage_request(&state, "storage.inspect", json!({ "schemaVersion": 1 })).await;
        let checkouts = &inspected["result"]["repositories"][0]["storage"]["checkouts"];
        assert_eq!(checkouts[0]["reclaim"], Value::Null, "{inspected}");
        let lead_checkout = checkouts
            .as_array()
            .unwrap()
            .iter()
            .find(|checkout| checkout["branch"] == "lead")
            .unwrap();
        assert_eq!(lead_checkout["reclaim"]["hold"], "in_use", "{inspected}");
        lead_checkout["reclaim"].clone()
    };
    let held = async || inspect().await["heldBy"].clone();
    let by_lead = |stopped: bool, more: u64| {
        json!({
            "agents": [{ "agentId": lead.as_str(), "name": "lead", "stopped": stopped }],
            "more": more,
        })
    };
    assert_eq!(held().await, by_lead(false, 0));
    stop_and_keep(&state, &lead).await;
    assert_eq!(held().await, by_lead(true, 0));

    // An Agent that works in the same folder without a claim holds nothing.
    let record = state.store.agent(&lead).await.unwrap().unwrap();
    state
        .store
        .upsert_agent(&dure_app::AgentRecordV1 {
            agent_id: AgentIdV1::new("agent-visitor").unwrap(),
            display_name: "visitor".into(),
            ..record
        })
        .await
        .unwrap();
    assert_eq!(held().await, by_lead(true, 0));

    // A shell's claim, which no Agent has.
    let checkout = std::path::PathBuf::from(
        inspect().await["instance"]["canonicalPath"]
            .as_str()
            .unwrap(),
    );
    let shell = OperationIdV1::new("shell-claim").unwrap();
    let registration = dure_git_checkout::claim_git_checkout_registration(&checkout, &shell, None)
        .unwrap()
        .unwrap();
    assert_eq!(held().await, by_lead(true, 1));

    // Another Agent whose Run took this checkout too is named beside it.
    dure_git_checkout::claim_git_checkout_registration(&checkout, &worker.operation_id, None)
        .unwrap()
        .unwrap();
    let worker_entry =
        json!({ "agentId": worker.plan.agent_id.as_str(), "name": "worker", "stopped": false });
    let both = held().await;
    assert_eq!(both["more"], 1);
    let agents = both["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 2);
    assert!(agents.contains(&by_lead(true, 0)["agents"][0]), "{both}");
    assert!(agents.contains(&worker_entry), "{both}");

    // A removed Agent is named no more, but while its claim is still there it
    // still holds the worktree.
    remove(&state, &lead).await;
    assert_eq!(held().await, json!({ "agents": [worker_entry], "more": 2 }));
    dure_git_checkout::release_git_checkout_registration(
        &registration,
        &shell,
        &OperationIdV1::new("shell-release").unwrap(),
    )
    .unwrap();
}

#[tokio::test]
async fn reclaim_only_skips_agent_names_and_kept_build_output() {
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let repository = register_child_project(&state).await;
    let root = dunce::canonicalize(repository.path()).unwrap();
    let run = spawn_registered_child(
        &state,
        json!({ "worktree": { "kind": "dedicated", "branch": "busy" } }),
    )
    .await;
    let retained = finished_worktree(&root, "retained");
    dure_git_checkout::retain_working_directory(&retained, &run.operation_id).unwrap();
    finished_worktree(&root, "done");
    for path in [&root, &retained] {
        fs::create_dir(path.join("target")).unwrap();
        fs::write(path.join("target/artifact"), [1; 4096]).unwrap();
    }
    let state = Arc::new(state);
    let full = storage_request(&state, "storage.inspect", json!({ "schemaVersion": 1 })).await;
    let preview = storage_request(
        &state,
        "storage.inspect",
        json!({
            "schemaVersion": 1, "reclaimOnly": true, "timeLimitMs": 30_000
        }),
    )
    .await;
    dure_git_checkout::release_working_directory(&run.operation_id).unwrap();
    let by_branch = |response: &Value, branch: &str| {
        response["result"]["repositories"][0]["storage"]["checkouts"]
            .as_array()
            .unwrap_or_else(|| panic!("{response}"))
            .iter()
            .find(|entry| entry["branch"] == branch)
            .unwrap()
            .clone()
    };
    for branch in ["retained", "busy"] {
        assert_eq!(
            by_branch(&full, branch)["reclaim"]["heldBy"]["agents"][0]["agentId"],
            run.plan.agent_id.as_str()
        );
        let entry = by_branch(&preview, branch);
        assert_eq!(entry["reclaim"]["hold"], "in_use");
        assert!(entry["reclaim"].get("heldBy").is_none());
        assert_eq!(entry["buildOutputBytes"], 0);
    }
    assert!(
        by_branch(&full, "retained")["buildOutputBytes"]
            .as_u64()
            .unwrap()
            >= 4096
    );
    let done = by_branch(&preview, "done");
    assert_eq!(done["reclaim"]["hold"], Value::Null);
    assert!(done["reclaim"]["sizeBytes"].is_u64());
}

#[tokio::test]
async fn naming_uses_the_scanned_claims_and_stops_at_the_deadline() {
    use dure_git_checkout::GitCheckoutScan;
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let repo = register_child_project(&state).await;
    let run = spawn_registered_child(
        &state,
        json!({ "worktree": { "kind": "dedicated", "branch": "busy" } }),
    )
    .await;
    let root = dunce::canonicalize(repo.path()).unwrap();
    let retained = finished_worktree(&root, "retained");
    dure_git_checkout::retain_working_directory(&retained, &run.operation_id).unwrap();
    let scan = GitCheckoutScan::new(None, &|| false);
    let (storage, claims) = scan
        .list_checkouts(&root, &[])
        .unwrap()
        .measure_for_inspection(scan, false)
        .unwrap();
    dure_git_checkout::release_working_directory(&run.operation_id).unwrap();
    // The retained claim no longer exists. Only the snapshot can name this Agent.
    let mut repositories = [json!({ "storage": storage })];
    let expired = GitCheckoutScan::new(Some(std::time::Instant::now()), &|| false);
    crate::storage_api::name_holders(&state, &mut repositories, &claims, expired).await;
    let entries = &repositories[0]["storage"]["checkouts"];
    assert!(
        entries
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["reclaim"].get("heldBy").is_none())
    );
    crate::storage_api::name_holders(&state, &mut repositories, &claims, scan).await;
    let entries = repositories[0]["storage"]["checkouts"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    for entry in &entries[1..] {
        assert_eq!(
            entry["reclaim"]["heldBy"]["agents"][0]["agentId"],
            run.plan.agent_id.as_str()
        );
    }
}

/// An Agent that rests goes on in its worktree once it wakes, so it holds it
/// as one that runs does (#3928): `dure storage reclaim` never offers it.
#[tokio::test]
async fn a_resting_agent_keeps_its_worktree() {
    let (_root, mut state, _launcher, _prompt_deliverer) =
        fixture(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let _repository = register_child_project(&state).await;
    let run = spawn_registered_child(
        &state,
        json!({ "worktree": { "kind": "dedicated", "branch": "rests" } }),
    )
    .await;
    let agent = &run.plan.agent_id;
    put_to_rest(&state, agent, "rest-in-worktree").await;
    let state = Arc::new(state);
    let inspected = storage_request(&state, "storage.inspect", json!({ "schemaVersion": 1 })).await;
    let checkouts = &inspected["result"]["repositories"][0]["storage"]["checkouts"];
    let checkouts = checkouts.as_array().unwrap();
    let worktree = checkouts.iter().find(|one| one["branch"] == "rests");
    let reclaim = &worktree.unwrap()["reclaim"];
    assert_eq!(reclaim["hold"], "in_use", "{inspected}");
    assert_eq!(reclaim["heldBy"]["agents"][0]["agentId"], agent.as_str());
}

#[tokio::test]
async fn reclaiming_a_worktree_takes_back_only_the_trust_dure_added() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let folder = crate::workspace_git::tests::repository().await;
    let repository = dunce::canonicalize(folder.path()).unwrap();
    register_project(
        &state.projects_catalog_path,
        "app".into(),
        "app".into(),
        repository.to_string_lossy().into_owned(),
    )
    .unwrap();
    let trust = worktree_trust::agy_trusting(&mut state, root.path(), &repository);
    let worktree = finished_worktree(&repository, "trusted");
    trust.carry(&state, &worktree).await;

    let state = Arc::new(state);
    let inspected = storage_request(&state, "storage.inspect", json!({ "schemaVersion": 1 })).await;
    let checkouts = &inspected["result"]["repositories"][0]["storage"]["checkouts"];
    let instance = checkouts
        .as_array()
        .unwrap()
        .iter()
        .map(|checkout| &checkout["reclaim"]["instance"])
        .find(|instance| instance["canonicalPath"] == worktree.to_str().unwrap())
        .unwrap();
    let reclaimed = storage_request(
        &state,
        "storage.reclaim",
        json!({ "schemaVersion": 1, "projectId": "app", "instances": [instance] }),
    )
    .await;
    assert_eq!(
        reclaimed["result"]["outcomes"][0]["outcome"], "removed",
        "{reclaimed}"
    );
    trust.assert_as_before();
}

async fn seed_recorded_conversation(
    state: &ServiceState,
    project_id: &str,
    root_path: &Path,
    agent_id: &str,
    provider: &str,
    conversation_id: &str,
) {
    let project = ProjectIdV1::new(project_id).unwrap();
    let workspace = WorkspaceIdV1::new(format!("ws-{project_id}")).unwrap();
    let agent = AgentIdV1::new(agent_id).unwrap();
    let root = root_path.to_string_lossy().into_owned();
    state
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: project.clone(),
            root_path: root.clone(),
            display_name: project_id.into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: workspace.clone(),
            project_id: project,
            root_path: root,
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent.clone(),
            workspace_id: workspace,
            provider_id: ProviderIdV1::new(provider).unwrap(),
            display_name: agent_id.into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_session_binding(&SessionBindingRecordV1 {
            agent_id: agent,
            runtime_kind_id: dure_app::RuntimeKindIdV1::new("hmux").unwrap(),
            session_id: format!("session-{agent_id}"),
            provider_conversation_id: Some(conversation_id.into()),
            credential_reference_id: None,
            binding_generation: 1,
            bound_at_ms: 10,
        })
        .await
        .unwrap();
}

struct ConversationStorageFixture {
    root: TempDir,
    state: Arc<ServiceState>,
    _launcher: FakeLauncher,
    _prompt_deliverer: FakePromptDeliverer,
    home: PathBuf,
    alpha: PathBuf,
    alpha_key: String,
    now_secs: u64,
}

impl ConversationStorageFixture {
    async fn new(allow_desktop: bool, recheck_bundles: Option<usize>) -> Self {
        let (root, mut state, launcher, prompt_deliverer) = fixture(Vec::new()).await;
        make_fixture_mutation_authority(&mut state);
        if allow_desktop {
            state.storage_inspection.set_test_allow_desktop_caller(true);
        }
        if let Some(bundles) = recheck_bundles {
            state.storage_inspection.set_test_recheck_bundles(bundles);
        }
        let home = root.path().join("person-home");
        fs::create_dir_all(home.join(".claude/projects")).unwrap();
        state.account_usage.set_person_home(Some(home.clone()));
        let alpha_dir = root.path().join("proj-alpha");
        fs::create_dir_all(&alpha_dir).unwrap();
        let alpha = dunce::canonicalize(&alpha_dir).unwrap();
        register_project(
            &state.projects_catalog_path,
            "alpha".into(),
            "Alpha".into(),
            alpha.to_string_lossy().into_owned(),
        )
        .unwrap();
        let alpha_key =
            dure_provider_profile::transcript::claude_project_key(alpha.to_str().unwrap());
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        Self {
            root,
            state: Arc::new(state),
            _launcher: launcher,
            _prompt_deliverer: prompt_deliverer,
            home,
            alpha,
            alpha_key,
            now_secs,
        }
    }

    fn write_dated(&self, path: &Path, bytes: usize, age_secs: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'a'; bytes]).unwrap();
        let mtime = std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(self.now_secs.saturating_sub(age_secs));
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(mtime))
            .unwrap();
    }

    fn write_alpha_claude(&self, conv_id: &str, bytes: usize, age_days: u64) -> PathBuf {
        let path = self.home.join(format!(
            ".claude/projects/{}/{conv_id}.jsonl",
            self.alpha_key
        ));
        self.write_dated(&path, bytes, age_days * 86_400);
        path
    }

    async fn seed_alpha_claude(&self, agent_id: &str, conv_id: &str) {
        seed_recorded_conversation(
            &self.state,
            "alpha",
            &self.alpha,
            agent_id,
            "claude",
            conv_id,
        )
        .await;
    }

    async fn seed_two_old_alpha_claude(&self) -> (PathBuf, PathBuf) {
        self.seed_alpha_claude("ag-1", "conv-1").await;
        self.seed_alpha_claude("ag-2", "conv-2").await;
        (
            self.write_alpha_claude("conv-1", 8_192, 20),
            self.write_alpha_claude("conv-2", 8_192, 20),
        )
    }

    async fn cached(&self) -> Value {
        request_over_test_connection(
            Arc::clone(&self.state),
            "storage.conversations.inspect",
            "storage.conversations.v1",
            json!({ "schemaVersion": 1, "mode": "cached" }),
        )
        .await
    }

    async fn measure(&self) -> (Value, i64) {
        let measured = request_over_test_connection(
            Arc::clone(&self.state),
            "storage.conversations.inspect",
            "storage.conversations.v1",
            json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
        )
        .await;
        let at = measured["result"]["snapshot"]["measuredAtMs"]
            .as_i64()
            .unwrap();
        (measured, at)
    }

    async fn remove(&self, body: Value) -> Value {
        request_over_test_connection(
            Arc::clone(&self.state),
            "storage.conversations.remove",
            "storage.conversations.remove.v1",
            body,
        )
        .await
    }

    fn spawn_remove(&self, body: Value) -> tokio::task::JoinHandle<Value> {
        tokio::spawn(request_over_test_connection(
            Arc::clone(&self.state),
            "storage.conversations.remove",
            "storage.conversations.remove.v1",
            body,
        ))
    }
}

fn alpha_remove_body(measured_at: i64, expected: u64) -> Value {
    json!({
        "schemaVersion": 1,
        "projectId": "alpha",
        "measuredAtMs": measured_at,
        "expectedConversations": expected,
        "providers": ["claude"],
        "timeLimitMs": 30_000
    })
}

#[tokio::test]
#[cfg_attr(windows, ignore = "old conversations can't be removed yet (#1954)")]
async fn conversation_storage_remove_deletes_only_old_unprotected_project_files_and_updates_snapshot()
 {
    let fx = ConversationStorageFixture::new(true, None).await;
    let beta_dir = fx.root.path().join("proj-beta");
    fs::create_dir_all(&beta_dir).unwrap();
    let beta = dunce::canonicalize(&beta_dir).unwrap();
    register_project(
        &fx.state.projects_catalog_path,
        "beta".into(),
        "Beta".into(),
        beta.to_string_lossy().into_owned(),
    )
    .unwrap();
    for (agent, conv) in [
        ("ag-a-old", "old-conv"),
        ("ag-a-recent", "recent-conv"),
        ("ag-a-old-2", "old-conv-2"),
    ] {
        fx.seed_alpha_claude(agent, conv).await;
    }
    seed_recorded_conversation(&fx.state, "beta", &beta, "ag-b-old", "claude", "beta-old").await;

    let key_beta = dure_provider_profile::transcript::claude_project_key(beta.to_str().unwrap());
    let alpha_old = fx.write_alpha_claude("old-conv", 16_384, 20);
    let alpha_old_sub = fx.home.join(format!(
        ".claude/projects/{}/old-conv/subagents/agent-1.jsonl",
        fx.alpha_key
    ));
    let alpha_recent = fx.write_alpha_claude("recent-conv", 16_384, 2);
    let alpha_memory = fx
        .home
        .join(format!(".claude/projects/{}/memory/MEM.md", fx.alpha_key));
    let beta_old = fx
        .home
        .join(format!(".claude/projects/{key_beta}/beta-old.jsonl"));
    let other_old = fx.home.join(".claude/projects/-outside/other-old.jsonl");
    for (path, days) in [
        (&alpha_old_sub, 20),
        (&alpha_memory, 30),
        (&beta_old, 20),
        (&other_old, 20),
    ] {
        fx.write_dated(path, 16_384, days * 86_400);
    }

    assert!(
        crate::control_plane_identity()
            .capabilities
            .contains(&"storage.conversations.remove.v1")
    );

    let (before, measured_at) = fx.measure().await;
    assert_eq!(before["result"]["snapshot"]["fileCount"], 5);

    let mut other_body = alpha_remove_body(measured_at, 1);
    other_body["projectId"] = json!("other");
    assert_eq!(
        fx.remove(other_body).await["error"]["code"],
        "backend_project_not_found"
    );

    let removed = fx.remove(alpha_remove_body(measured_at, 1)).await;
    assert_eq!(removed["kind"], BACKEND_RESPONSE_KIND, "{removed}");
    assert_eq!(removed["result"]["projectId"], "alpha");
    assert_eq!(removed["result"]["removedConversations"], 1);
    assert_eq!(removed["result"]["removedFiles"], 2);
    assert!(removed["result"]["freedBytes"].as_u64().unwrap() >= 32_768);
    assert_eq!(removed["result"]["keptConversations"], 0);
    assert_eq!(removed["result"]["failedConversations"], 0);
    assert_eq!(removed["result"]["errors"], json!([]));

    assert!(!alpha_old.exists());
    assert!(!alpha_old_sub.exists());
    assert!(alpha_recent.exists());
    assert!(alpha_memory.exists());
    assert!(beta_old.exists());
    assert!(other_old.exists());

    let cached = fx.cached().await;
    assert_eq!(cached["result"]["snapshot"]["fileCount"], 3);
    let alpha_row = cached["result"]["snapshot"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["projectId"] == "alpha")
        .expect("alpha recent conversation remains");
    assert_eq!(alpha_row["oldBytes"], 0);
    assert_eq!(alpha_row["oldConversationCount"], 0);

    // Removing with `timeLimitMs: 0` deletes old files and clears stale cache.
    let alpha_old_2 = fx.write_alpha_claude("old-conv-2", 16_384, 20);
    let (_, remeasured_at) = fx.measure().await;
    let mut cut_body = alpha_remove_body(remeasured_at, 1);
    cut_body["timeLimitMs"] = json!(0);
    let cut_remove = fx.remove(cut_body).await;
    assert_eq!(cut_remove["kind"], BACKEND_RESPONSE_KIND, "{cut_remove}");
    assert_eq!(cut_remove["result"]["removedConversations"], 1);
    assert!(!alpha_old_2.exists());
    assert_eq!(cut_remove["result"]["snapshot"]["stoppedEarly"], true);
    assert_eq!(fx.cached().await["result"]["snapshot"], Value::Null);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "old conversations can't be removed yet (#1954)")]
async fn conversation_storage_remove_binds_measurement_time_count_providers_and_rejects_stopped_early()
 {
    let fx = ConversationStorageFixture::new(true, None).await;
    let codex_uuid = "019a0b1c-2d3e-7f40-8123-456789abcdef";
    fx.seed_alpha_claude("ag-claude-old", "claude-old").await;
    fx.seed_alpha_claude("ag-claude-borderline", "claude-borderline")
        .await;
    seed_recorded_conversation(
        &fx.state,
        "alpha",
        &fx.alpha,
        "ag-codex-old",
        "codex",
        codex_uuid,
    )
    .await;

    let now_ms = i64::try_from(fx.now_secs).unwrap() * 1000;
    let claude_old = fx.write_alpha_claude("claude-old", 8_192, 20);
    let claude_borderline = fx.home.join(format!(
        ".claude/projects/{}/claude-borderline.jsonl",
        fx.alpha_key
    ));
    let codex_old = fx.home.join(format!(
        ".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{codex_uuid}.jsonl"
    ));
    fx.write_dated(&claude_borderline, 8_192, 14 * 86_400 + 4 * 3_600);
    fx.write_dated(&codex_old, 8_192, 20 * 86_400);

    // 1. Persisted stopped-early snapshot refuses removal.
    let partial = crate::conversation_storage::ConversationStorageSnapshotV1 {
        schema_version: 1,
        measured_at_ms: now_ms - 60_000,
        stopped_early: true,
        elapsed_ms: 30_000,
        total_bytes: 8_192,
        file_count: 1,
        old_bytes: 8_192,
        old_conversation_count: 1,
        ..Default::default()
    };
    crate::conversation_storage::save_snapshot(&fx.state, &partial).unwrap();
    assert_eq!(
        fx.remove(alpha_remove_body(partial.measured_at_ms, 1))
            .await["error"]["code"],
        "storage_request_invalid"
    );
    assert!(claude_old.exists());
    crate::conversation_storage::clear_snapshot(&fx.state);

    // 2. Measurement older than 24 hours is rejected.
    assert_eq!(
        fx.remove(alpha_remove_body(now_ms - 25 * 3_600 * 1000, 1))
            .await["error"]["code"],
        "storage_request_invalid"
    );

    // 3. Under-counted expectedConversations refuses before deleting anything.
    let measured_16h_ago = now_ms - 16 * 3_600 * 1000;
    let mut over_body = alpha_remove_body(measured_16h_ago, 1);
    over_body["providers"] = json!(["claude", "codex"]);
    assert_eq!(
        fx.remove(over_body).await["error"]["code"],
        "storage_request_invalid"
    );
    assert!(claude_old.exists());
    assert!(codex_old.exists());

    // 4. Only `claude-old` matches `measured_16h_ago` + `["claude"]`.
    let bound = fx.remove(alpha_remove_body(measured_16h_ago, 1)).await;
    assert_eq!(bound["kind"], BACKEND_RESPONSE_KIND, "{bound}");
    assert_eq!(bound["result"]["removedConversations"], 1);
    assert!(!claude_old.exists());
    assert!(claude_borderline.exists());
    assert!(codex_old.exists());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "old conversations can't be removed yet (#1954)")]
async fn conversation_storage_remove_rereads_protection_between_batches_and_keeps_resumed_agent() {
    let fx = ConversationStorageFixture::new(true, Some(1)).await;
    let (first, second) = fx.seed_two_old_alpha_claude().await;
    let (_, measured_at) = fx.measure().await;

    let (reached_rx, release_tx) = fx
        .state
        .storage_inspection
        .install_test_between_batches_barrier();
    let remove_task = fx.spawn_remove(alpha_remove_body(measured_at, 2));
    reached_rx.await.unwrap();
    fx.state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new("ag-2").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 20,
        })
        .await
        .unwrap();
    release_tx.send(()).unwrap();

    let result = remove_task.await.unwrap();
    assert_eq!(result["kind"], BACKEND_RESPONSE_KIND, "{result}");
    assert_eq!(result["result"]["removedConversations"], 1);
    assert_eq!(result["result"]["keptConversations"], 1);
    assert!(!first.exists());
    assert!(second.exists());
}

#[tokio::test]
async fn conversation_storage_remove_refuses_non_desktop_ssh_gateway_agent_descendant_and_internal_dispatch()
 {
    let fx = ConversationStorageFixture::new(false, None).await;
    fx.seed_alpha_claude("ag-1", "conv-1").await;
    let old_file = fx.write_alpha_claude("conv-1", 8_192, 20);
    let (_, measured_at) = fx.measure().await;
    let body = alpha_remove_body(measured_at, 1);

    desktop_refusals(
        &fx.state,
        "storage.conversations.remove",
        "storage.conversations.remove.v1",
        body,
        || assert!(old_file.exists()),
    )
    .await;
}

pub(super) async fn desktop_refusals(
    state: &Arc<ServiceState>,
    op: &str,
    cap: &str,
    body: Value,
    unchanged: impl Fn(),
) {
    let refused = "backend_operation_unavailable";
    let send = async |caps: &[&str]| {
        let req = test_request(state, op, caps, body.clone());
        let reply: Value =
            serde_json::from_slice(&exchange_over_test_connection(state.clone(), &req).await)
                .unwrap();
        assert_eq!(reply["error"]["code"], refused, "{reply}");
        unchanged();
    };
    state
        .storage_inspection
        .set_test_allow_desktop_caller(false);
    send(&[cap]).await;
    let internal = serde_json::from_value(test_request(state, op, &[cap], body.clone())).unwrap();
    assert_eq!(dispatch(state, &internal).await.unwrap_err().code, refused);
    unchanged();
    state.storage_inspection.set_test_allow_desktop_caller(true);
    send(&[cap, "backend.transport.ssh_gateway"]).await;
    send(&[]).await;
    // A caller process descended from a live agent session is refused.
    let self_pid = std::process::id();
    {
        let mut f = state.phone_hub.secrets.test();
        f.roots.insert(
            "agent-host".into(),
            hmux_client::ProcessDescriptor {
                process_id: 999_999,
                start_marker: "host-start".into(),
            },
        );
        f.parents = Some([(self_pid, 999_999)].into());
    }
    send(&[cap]).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "old conversations can't be removed yet (#1954)")]
async fn conversation_storage_remove_stops_between_conversations_on_time_limit_and_drops_cache_before_first_unlink()
 {
    let fx = ConversationStorageFixture::new(true, Some(1)).await;
    let (first, second) = fx.seed_two_old_alpha_claude().await;
    let (_, measured_at) = fx.measure().await;
    assert!(crate::conversation_storage::load_snapshot(&fx.state).is_some());

    let (reached_rx, release_tx) = fx
        .state
        .storage_inspection
        .install_test_between_batches_barrier();
    let mut body = alpha_remove_body(measured_at, 2);
    body["removeTimeLimitMs"] = json!(200);
    let remove_task = fx.spawn_remove(body);
    reached_rx.await.unwrap();
    assert!(crate::conversation_storage::load_snapshot(&fx.state).is_none());
    assert!(!first.exists());
    assert!(second.exists());
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    release_tx.send(()).unwrap();

    let result = remove_task.await.unwrap();
    assert_eq!(result["kind"], BACKEND_RESPONSE_KIND, "{result}");
    assert_eq!(result["result"]["removedConversations"], 1);
    assert_eq!(result["result"]["remainingConversations"], 1);
    assert_eq!(result["result"]["unverifiedTerminals"], false);
    assert!(!first.exists());
    assert!(second.exists());
    assert_eq!(result["result"]["snapshot"]["oldConversationCount"], 1);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "old conversations can't be removed yet (#1954)")]
async fn conversation_storage_protects_ended_agent_with_active_managed_child() {
    let fx = ConversationStorageFixture::new(true, None).await;
    fx.seed_alpha_claude("ag-parent", "conv-parent").await;
    fx.seed_alpha_claude("ag-free", "conv-free").await;
    native_session_lookup_tests::seed_native_owner(
        &fx.state,
        "ag-child",
        "session-child",
        "workspace-child",
    )
    .await;
    fx.state
        .store
        .put_agent_manager_choices(&[dure_app::AgentManagerChoiceRecordV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new("ag-child").unwrap(),
            manager_choice: dure_app::AgentManagerChoiceV1::Agent(
                AgentIdV1::new("ag-parent").unwrap(),
            ),
            updated_at_ms: 10,
        }])
        .await
        .unwrap();

    let parent_file = fx.write_alpha_claude("conv-parent", 8_192, 20);
    let free_file = fx.write_alpha_claude("conv-free", 8_192, 20);
    let (measured, measured_at) = fx.measure().await;
    assert_eq!(measured["kind"], BACKEND_RESPONSE_KIND, "{measured}");
    assert_eq!(measured["result"]["snapshot"]["oldConversationCount"], 1);

    let removed = fx.remove(alpha_remove_body(measured_at, 1)).await;
    assert_eq!(removed["kind"], BACKEND_RESPONSE_KIND, "{removed}");
    assert_eq!(removed["result"]["removedConversations"], 1);
    assert!(parent_file.exists());
    assert!(!free_file.exists());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "old conversations can't be removed yet (#1954)")]
async fn conversation_storage_remove_reports_unverified_terminals_without_deleting_or_dropping_cache()
 {
    let fx = ConversationStorageFixture::new(true, None).await;
    fx.seed_alpha_claude("ag-1", "conv-1").await;
    let old_file = fx.write_alpha_claude("conv-1", 8_192, 20);
    let sessions_dir = fx.home.join(".claude/sessions");
    let (measured, measured_at) = fx.measure().await;
    assert_eq!(measured["result"]["snapshot"]["oldConversationCount"], 1);

    fs::create_dir_all(&sessions_dir).unwrap();
    let pid = std::process::id();
    let session_file = sessions_dir.join(format!("{pid}.json"));
    fs::write(&session_file, "{ malformed").unwrap();

    let blocked = fx.remove(alpha_remove_body(measured_at, 1)).await;
    assert_eq!(blocked["kind"], BACKEND_RESPONSE_KIND, "{blocked}");
    assert_eq!(blocked["result"]["unverifiedTerminals"], true, "{blocked}");
    assert_eq!(blocked["result"]["removedConversations"], 0);
    assert_eq!(blocked["result"]["keptConversations"], 0);
    assert_eq!(blocked["result"]["remainingConversations"], 0);
    assert!(old_file.exists());
    assert!(crate::conversation_storage::load_snapshot(&fx.state).is_some());

    fs::write(
        &session_file,
        format!(r#"{{"pid":{pid},"sessionId":"conv-1"}}"#),
    )
    .unwrap();
    let (live, _) = fx.measure().await;
    assert_eq!(live["kind"], BACKEND_RESPONSE_KIND, "{live}");
    assert_eq!(live["result"]["snapshot"]["oldConversationCount"], 0);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "old conversations can't be removed yet (#1954)")]
async fn conversation_storage_remove_stops_without_deleting_when_discovery_hits_time_limit() {
    let fx = ConversationStorageFixture::new(true, None).await;
    fx.seed_alpha_claude("ag-1", "conv-1").await;
    let old_file = fx.write_alpha_claude("conv-1", 8_192, 20);
    let (measured, measured_at) = fx.measure().await;
    assert_eq!(measured["result"]["snapshot"]["oldConversationCount"], 1);

    let mut body = alpha_remove_body(measured_at, 1);
    body["removeTimeLimitMs"] = json!(0);
    let timed_out = fx.remove(body).await;
    assert_eq!(timed_out["kind"], BACKEND_RESPONSE_KIND, "{timed_out}");
    assert_eq!(timed_out["result"]["removedConversations"], 0);
    assert_eq!(timed_out["result"]["remainingConversations"], 1);
    assert_eq!(timed_out["result"]["failedConversations"], 0);
    assert!(old_file.exists());
    assert!(crate::conversation_storage::load_snapshot(&fx.state).is_some());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "old conversations can't be removed yet (#1954)")]
async fn conversation_storage_remove_reports_partial_progress_and_error_when_mid_removal_protection_fails()
 {
    let fx = ConversationStorageFixture::new(true, Some(1)).await;
    let (first, second) = fx.seed_two_old_alpha_claude().await;
    let (_, measured_at) = fx.measure().await;

    let (reached_rx, release_tx) = fx
        .state
        .storage_inspection
        .install_test_between_batches_barrier();
    let remove_task = fx.spawn_remove(alpha_remove_body(measured_at, 2));
    reached_rx.await.unwrap();
    let discovery_root = &fx.state.hmux_identity.discovery_root;
    let _ = fs::remove_dir_all(discovery_root);
    fs::write(discovery_root, b"not-a-directory").unwrap();
    release_tx.send(()).unwrap();

    let result = remove_task.await.unwrap();
    assert_eq!(result["kind"], BACKEND_RESPONSE_KIND, "{result}");
    assert_eq!(result["result"]["removedConversations"], 1);
    assert_eq!(result["result"]["remainingConversations"], 1);
    assert!(!result["result"]["errors"].as_array().unwrap().is_empty());
    assert!(!first.exists());
    assert!(second.exists());
}

#[test]
fn a_dropped_request_cancels_its_walk() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let cancel = Arc::new(AtomicBool::new(false));
    drop(crate::storage_api::CancelOnDrop(Arc::clone(&cancel)));
    assert!(cancel.load(Ordering::Relaxed));
}

#[tokio::test(start_paused = true)]
async fn one_backend_inspects_one_at_a_time_and_waits_for_no_other_backend() {
    let walks = crate::storage_api::InspectionWalk::default();
    let walking = walks.turn().await.expect("nothing walks yet");
    assert!(walks.turn().await.is_none(), "the walk before it goes on");
    assert!(
        crate::storage_api::InspectionWalk::default()
            .turn()
            .await
            .is_some()
    );
    drop(walking);
    assert!(walks.turn().await.is_some());
}

#[test]
fn a_repository_registered_twice_is_measured_once_in_catalog_order() {
    let projects = ["app", "tools", "app-docs", "plain", "loose"]
        .map(|id| (id, PathBuf::from(format!("/projects/{id}"))));
    let grouped = crate::storage_api::by_repository(projects.into(), |root| match root.to_str() {
        Some("/projects/app" | "/projects/app-docs") => Some("/repos/a.git".into()),
        Some("/projects/tools") => Some("/repos/b.git".into()),
        _ => None,
    });
    assert_eq!(
        grouped,
        vec![
            (vec!["app", "app-docs"], PathBuf::from("/projects/app")),
            (vec!["tools"], PathBuf::from("/projects/tools")),
            (vec!["plain"], PathBuf::from("/projects/plain")),
            (vec!["loose"], PathBuf::from("/projects/loose")),
        ],
        "a folder outside any repository is never merged with another"
    );
}

#[test]
fn stopped_phase_two_walk_adapts_shape_for_legacy_and_opt_in_callers() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    fs::create_dir_all(&root).unwrap();
    let root = dunce::canonicalize(root).unwrap();
    git(&root, &["init", "-b", "main"]);
    git(&root, &["config", "user.name", "Dure Test"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    fs::write(root.join("README.md"), "hello\n").unwrap();
    fs::write(root.join(".gitignore"), "target/\n").unwrap();
    git(&root, &["add", "README.md", ".gitignore"]);
    git(&root, &["commit", "-m", "initial"]);

    // Create build output on main so Phase 2c has work to stop on.
    let main_target = root.join("target");
    fs::create_dir_all(&main_target).unwrap();
    for index in 0..16 {
        fs::write(
            main_target.join(format!("obj-{index}.bin")),
            vec![1_u8; 512],
        )
        .unwrap();
    }
    let _wt = finished_worktree(&root, "clean");

    // Find a stop limit where Phase 1 finishes (unmeasured is empty) and at
    // least one checkout's build-output walk is incomplete.
    let listing = dure_git_checkout::list_checkouts(&root, &[]).unwrap();
    let stopped_walk = (1..120usize)
        .find_map(|limit| {
            let calls = AtomicUsize::new(0);
            let measured = listing
                .measure(|| calls.fetch_add(1, Ordering::Relaxed) >= limit)
                .unwrap();
            (measured.unmeasured.is_empty()
                && measured
                    .checkouts
                    .iter()
                    .any(|entry| entry.build_output_incomplete))
            .then_some(measured)
        })
        .expect(
            "expected a Phase 2 stop where unmeasured is empty and build_output_incomplete is true",
        );

    // Opt-in caller (`storage.partial_build_output.v1`): keeps checked
    // worktrees in `checkouts` with `buildOutputIncomplete: true` and empty `unmeasured`.
    let opt_in = serde_json::to_value(crate::storage_api::adapt_storage_for_caller(
        stopped_walk.clone(),
        true,
    ))
    .unwrap();
    assert_eq!(opt_in["unmeasured"], Value::Null, "{opt_in}");
    let opt_in_checkouts = opt_in["checkouts"].as_array().unwrap();
    assert_eq!(opt_in_checkouts.len(), 2, "{opt_in}");
    assert!(
        opt_in_checkouts
            .iter()
            .any(|entry| entry["buildOutputIncomplete"] == Value::Bool(true)),
        "opt-in response must carry buildOutputIncomplete: {opt_in}"
    );

    // Legacy caller (without opt-in): incomplete entries move to `unmeasured`
    // and no entry in `checkouts` serializes `buildOutputIncomplete`.
    let legacy = serde_json::to_value(crate::storage_api::adapt_storage_for_caller(
        stopped_walk,
        false,
    ))
    .unwrap();
    let legacy_unmeasured = legacy["unmeasured"].as_array().unwrap();
    assert!(
        !legacy_unmeasured.is_empty(),
        "legacy response must move incomplete checkouts to unmeasured: {legacy}"
    );
    let legacy_checkouts = legacy["checkouts"].as_array().unwrap();
    assert_eq!(
        legacy_checkouts.len() + legacy_unmeasured.len(),
        2,
        "no checkout may be dropped: {legacy}"
    );
    for entry in legacy_checkouts {
        assert!(
            entry.get("buildOutputIncomplete").is_none(),
            "legacy response must never serialize buildOutputIncomplete: {legacy}"
        );
    }
}

#[tokio::test]
async fn failed_claims_read_surfaces_repository_error_instead_of_unmeasured_timeout() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let repo = register_child_project(&state).await;
    let root = dunce::canonicalize(repo.path()).unwrap();
    let _wt = finished_worktree(&root, "clean");
    let broken_ref = root.join(".git/refs/dure/checkout-use/v1/broken");
    fs::create_dir_all(broken_ref.parent().unwrap()).unwrap();
    fs::write(&broken_ref, "1111111111111111111111111111111111111111\n").unwrap();

    let state = Arc::new(state);
    let response = storage_request(
        &state,
        "storage.inspect",
        json!({ "schemaVersion": 1, "reclaimOnly": true, "timeLimitMs": 30_000 }),
    )
    .await;
    let entry = &response["result"]["repositories"][0];
    assert!(
        entry.get("storage").is_none(),
        "failed claims read must not return empty/unmeasured storage: {response}"
    );
    let code = entry["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("expected repository error: {response}"));
    assert_ne!(
        code, "worktree_scan_stopped",
        "non-timeout claims read failure must not blame timeout: {response}"
    );
}
