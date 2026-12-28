use super::agent_stake_tests::{remove, stop_and_keep};
use super::child_result_delivery_tests::{register_child_project, spawn_registered_child};
use super::*;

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

fn ids(projects: &Value) -> Vec<&str> {
    projects
        .as_array()
        .unwrap()
        .iter()
        .map(|project| project["id"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn storage_is_inspected_per_repository_and_finished_worktrees_reclaimed_over_the_wire() {
    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let repository = crate::workspace_git::tests::repository().await;
    let repository_root = repository.path().canonicalize().unwrap();
    fs::create_dir(repository_root.join("docs")).unwrap();
    let plain = root.path().join("plain-folder");
    fs::create_dir(&plain).unwrap();
    for (id, path) in [
        ("app", repository_root.clone()),
        ("plain", plain.canonicalize().unwrap()),
        ("app-docs", repository_root.join("docs")),
    ] {
        register_project(
            &state.projects_catalog_path,
            id.into(),
            id.into(),
            path.to_string_lossy().into_owned(),
        )
        .unwrap();
    }
    let finished = finished_worktree(&repository_root, "finished");
    let state = Arc::new(state);

    let inspected = storage_request(&state, "storage.inspect", json!({ "schemaVersion": 1 })).await;
    assert_eq!(inspected["kind"], BACKEND_RESPONSE_KIND, "{inspected}");
    let repositories = inspected["result"]["repositories"].as_array().unwrap();
    assert_eq!(
        repositories.len(),
        2,
        "one entry per repository: {inspected}"
    );
    assert_eq!(ids(&repositories[0]["projects"]), vec!["app", "app-docs"]);
    let storage = &repositories[0]["storage"];
    assert_eq!(storage["checkouts"][0]["main"], true);
    let offered = &storage["checkouts"][1];
    assert_eq!(offered["branch"], "finished");
    assert_eq!(offered["reclaim"]["hold"], Value::Null);
    assert_eq!(offered["reclaimReason"], "merged");
    assert!(storage["volume"]["freeBytes"].is_u64());
    assert_eq!(ids(&repositories[1]["projects"]), vec!["plain"]);
    assert!(repositories[1]["error"]["code"].is_string(), "{inspected}");

    let one = storage_request(
        &state,
        "storage.inspect",
        json!({ "schemaVersion": 1, "projectId": "plain" }),
    )
    .await;
    assert_eq!(one["result"]["repositories"].as_array().unwrap().len(), 1);
    let unknown = storage_request(
        &state,
        "storage.inspect",
        json!({ "schemaVersion": 1, "projectId": "missing" }),
    )
    .await;
    assert_eq!(unknown["error"]["code"], "backend_project_not_found");
    assert_eq!(unknown["error"]["details"]["disposition"], "terminal");
    let unsupported =
        storage_request(&state, "storage.inspect", json!({ "schemaVersion": 2 })).await;
    assert_eq!(unsupported["error"]["code"], "storage_request_invalid");

    let instance = offered["reclaim"]["instance"].clone();
    let empty = storage_request(
        &state,
        "storage.reclaim",
        json!({ "schemaVersion": 1, "projectId": "app", "instances": [] }),
    )
    .await;
    assert_eq!(empty["error"]["code"], "storage_request_invalid");
    let reclaimed = storage_request(
        &state,
        "storage.reclaim",
        json!({ "schemaVersion": 1, "projectId": "app", "instances": [instance.clone()] }),
    )
    .await;
    assert_eq!(reclaimed["kind"], BACKEND_RESPONSE_KIND, "{reclaimed}");
    assert_eq!(reclaimed["result"]["outcomes"][0]["outcome"], "removed");
    assert!(!finished.exists());
    git(
        &repository_root,
        &["rev-parse", "--verify", "--quiet", "refs/heads/finished"],
    );
    // Gone already: a repeated request removes nothing.
    let repeated = storage_request(
        &state,
        "storage.reclaim",
        json!({ "schemaVersion": 1, "projectId": "app", "instances": [instance] }),
    )
    .await;
    assert_eq!(repeated["result"]["outcomes"][0]["outcome"], "failed");
}

/// A host too large to measure within the client's time limit answers with
/// what it measured and the checkouts left over, none of them offered for
/// removal (#2372).
#[tokio::test]
async fn an_inspection_past_its_time_limit_names_what_it_did_not_measure() {
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let repository = crate::workspace_git::tests::repository().await;
    let repository_root = repository.path().canonicalize().unwrap();
    register_project(
        &state.projects_catalog_path,
        "app".into(),
        "app".into(),
        repository_root.to_string_lossy().into_owned(),
    )
    .unwrap();
    let finished = finished_worktree(&repository_root, "finished");
    let state = Arc::new(state);
    let inspect = async |time_limit_ms: u64| {
        let inspected = request_over_test_connection(
            Arc::clone(&state),
            "storage.inspect",
            "storage.time_limit.v1",
            json!({ "schemaVersion": 1, "timeLimitMs": time_limit_ms }),
        )
        .await;
        assert_eq!(inspected["kind"], BACKEND_RESPONSE_KIND, "{inspected}");
        inspected["result"]["repositories"][0]["storage"].clone()
    };

    let cut = inspect(0).await;
    assert!(cut["volume"]["freeBytes"].is_u64(), "{cut}");
    assert_eq!(cut["checkouts"], json!([]));
    let left = cut["unmeasured"].as_array().unwrap();
    assert_eq!(left.len(), 2, "{cut}");
    for (checkout, path) in left.iter().zip([&repository_root, &finished]) {
        assert_eq!(checkout["path"], json!(path.to_string_lossy()));
        assert_eq!(checkout["main"], path == &repository_root);
        assert_eq!(checkout["buildOutputAtLeastBytes"], 0);
    }
    let whole = inspect(120_000).await;
    assert_eq!(whole["checkouts"].as_array().unwrap().len(), 2, "{whole}");
    assert_eq!(whole["unmeasured"], Value::Null);

    // `storage.partial_build_output.v1` is advertised and accepted by `storage.inspect`.
    assert!(
        crate::control_plane_identity()
            .capabilities
            .contains(&"storage.partial_build_output.v1"),
        "control plane must advertise storage.partial_build_output.v1"
    );
    let negotiated = request_over_test_connection(
        Arc::clone(&state),
        "storage.inspect",
        "storage.partial_build_output.v1",
        json!({ "schemaVersion": 1, "timeLimitMs": 120_000, "partialBuildOutput": true }),
    )
    .await;
    assert_eq!(negotiated["kind"], BACKEND_RESPONSE_KIND, "{negotiated}");
    assert_eq!(
        negotiated["result"]["repositories"][0]["storage"]["checkouts"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "{negotiated}"
    );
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
    let repository = folder.path().canonicalize().unwrap();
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
    live: bool,
) {
    let project = ProjectIdV1::new(project_id).unwrap();
    let workspace = WorkspaceIdV1::new(format!("ws-{project_id}")).unwrap();
    let agent = AgentIdV1::new(agent_id).unwrap();
    let provider_id = ProviderIdV1::new(provider).unwrap();
    state
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: project.clone(),
            root_path: root_path.to_string_lossy().into_owned(),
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
            root_path: root_path.to_string_lossy().into_owned(),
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
            provider_id: provider_id.clone(),
            display_name: agent_id.into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_session_binding(&SessionBindingRecordV1 {
            agent_id: agent.clone(),
            runtime_kind_id: dure_app::RuntimeKindIdV1::new("hmux").unwrap(),
            session_id: format!("session-{agent_id}"),
            provider_conversation_id: Some(conversation_id.into()),
            credential_reference_id: None,
            binding_generation: 1,
            bound_at_ms: 10,
        })
        .await
        .unwrap();
    if live {
        state
            .store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: agent,
                provider_id,
                interaction_profile: AgentInteractionProfileV1::NativeCli,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                permission_mode: ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 10,
            })
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn conversation_storage_reads_cached_and_measures_under_disposable_home_only() {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    fs::write(
        disposable_home.join(".claude/settings.json"),
        r#"{"cleanupPeriodDays": 21}"#,
    )
    .unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let repo_dir = root.path().join("proj-alpha");
    fs::create_dir_all(&repo_dir).unwrap();
    let repo_canonical = dunce::canonicalize(&repo_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        repo_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    seed_recorded_conversation(
        &state,
        "alpha",
        &repo_canonical,
        "agent-alpha-old",
        "claude",
        "old-conv",
        false,
    )
    .await;

    let key =
        dure_provider_profile::transcript::claude_project_key(repo_canonical.to_str().unwrap());
    let old_file = disposable_home.join(format!(".claude/projects/{key}/old-conv.jsonl"));
    fs::create_dir_all(old_file.parent().unwrap()).unwrap();
    fs::write(&old_file, vec![b'a'; 16_384]).unwrap();
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let old_time = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
    fs::OpenOptions::new()
        .write(true)
        .open(&old_file)
        .unwrap()
        .set_times(FileTimes::new().set_modified(old_time))
        .unwrap();

    let state = Arc::new(state);
    let ask = |body: Value| {
        request_over_test_connection(
            Arc::clone(&state),
            "storage.conversations.inspect",
            "storage.conversations.v1",
            body,
        )
    };

    // Cached before first measure: returns live retention, null snapshot, no walk.
    let before = ask(json!({ "schemaVersion": 1, "mode": "cached" })).await;
    assert_eq!(before["kind"], BACKEND_RESPONSE_KIND, "{before}");
    assert_eq!(before["result"]["oldCutoffDays"], 14);
    assert_eq!(
        before["result"]["retention"]["claude"]["cleanupPeriodDays"],
        21
    );
    assert_eq!(before["result"]["retention"]["claude"]["isDefault"], false);
    assert_eq!(before["result"]["snapshot"], Value::Null);

    // Measure once: returns sizes and persists snapshot.
    let measured = ask(json!({
        "schemaVersion": 1,
        "mode": "measure",
        "timeLimitMs": 30_000
    }))
    .await;
    assert_eq!(measured["kind"], BACKEND_RESPONSE_KIND, "{measured}");
    let snap = &measured["result"]["snapshot"];
    assert_eq!(snap["stoppedEarly"], false);
    assert_eq!(snap["fileCount"], 1);
    assert_eq!(snap["oldConversationCount"], 1);
    assert_eq!(snap["projects"][0]["projectId"], "alpha");
    assert_eq!(snap["projects"][0]["displayName"], "Alpha");
    let measured_at = snap["measuredAtMs"].as_i64().unwrap();
    assert!(measured_at > 0);

    // Cached after measure: returns the persisted snapshot without walking again.
    let cached = ask(json!({ "schemaVersion": 1, "mode": "cached" })).await;
    assert_eq!(cached["result"]["snapshot"]["measuredAtMs"], measured_at);
    assert_eq!(cached["result"]["snapshot"]["fileCount"], 1);

    // Unknown projectId is rejected cleanly.
    let unknown = ask(json!({
        "schemaVersion": 1,
        "mode": "cached",
        "projectId": "no-such-project"
    }))
    .await;
    assert_eq!(unknown["error"]["code"], "backend_project_not_found");

    // Zero time limit stops early without failing the request, and keeps an
    // existing complete cached snapshot rather than replacing it with a partial one.
    let cut = ask(json!({
        "schemaVersion": 1,
        "mode": "measure",
        "timeLimitMs": 0
    }))
    .await;
    assert_eq!(cut["kind"], BACKEND_RESPONSE_KIND, "{cut}");
    assert_eq!(cut["result"]["snapshot"]["stoppedEarly"], true);
    let kept = ask(json!({ "schemaVersion": 1, "mode": "cached" })).await;
    assert_eq!(kept["result"]["snapshot"]["stoppedEarly"], false);
    assert_eq!(kept["result"]["snapshot"]["measuredAtMs"], measured_at);
    assert_eq!(kept["result"]["snapshot"]["fileCount"], 1);
}

#[tokio::test]
async fn conversation_storage_remove_deletes_only_old_unprotected_project_files_and_updates_snapshot()
 {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.storage_inspection.set_test_allow_desktop_caller(true);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let alpha_dir = root.path().join("proj-alpha");
    let beta_dir = root.path().join("proj-beta");
    fs::create_dir_all(&alpha_dir).unwrap();
    fs::create_dir_all(&beta_dir).unwrap();
    let alpha_canonical = dunce::canonicalize(&alpha_dir).unwrap();
    let beta_canonical = dunce::canonicalize(&beta_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        alpha_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    register_project(
        &state.projects_catalog_path,
        "beta".into(),
        "Beta".into(),
        beta_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    for (proj, dir, agent_id, conv_id) in [
        ("alpha", &alpha_canonical, "ag-a-old", "old-conv"),
        ("alpha", &alpha_canonical, "ag-a-recent", "recent-conv"),
        ("alpha", &alpha_canonical, "ag-a-old-2", "old-conv-2"),
        ("beta", &beta_canonical, "ag-b-old", "beta-old"),
    ] {
        seed_recorded_conversation(&state, proj, dir, agent_id, "claude", conv_id, false).await;
    }

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let write_dated = |path: &Path, age_days: u64| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'a'; 16_384]).unwrap();
        let mtime = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(age_days * 86_400));
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
    };

    let key_alpha =
        dure_provider_profile::transcript::claude_project_key(alpha_canonical.to_str().unwrap());
    let key_beta =
        dure_provider_profile::transcript::claude_project_key(beta_canonical.to_str().unwrap());
    let alpha_old = disposable_home.join(format!(".claude/projects/{key_alpha}/old-conv.jsonl"));
    let alpha_old_sub = disposable_home.join(format!(
        ".claude/projects/{key_alpha}/old-conv/subagents/agent-1.jsonl"
    ));
    let alpha_recent =
        disposable_home.join(format!(".claude/projects/{key_alpha}/recent-conv.jsonl"));
    let alpha_memory = disposable_home.join(format!(".claude/projects/{key_alpha}/memory/MEM.md"));
    let beta_old = disposable_home.join(format!(".claude/projects/{key_beta}/beta-old.jsonl"));
    let other_old = disposable_home.join(".claude/projects/-outside/other-old.jsonl");

    write_dated(&alpha_old, 20);
    write_dated(&alpha_old_sub, 20);
    write_dated(&alpha_recent, 2);
    write_dated(&alpha_memory, 30);
    write_dated(&beta_old, 20);
    write_dated(&other_old, 20);

    // Control plane must advertise `storage.conversations.remove.v1`.
    assert!(
        crate::control_plane_identity()
            .capabilities
            .contains(&"storage.conversations.remove.v1")
    );

    let state = Arc::new(state);
    let remove = |body: Value| {
        request_over_test_connection(
            Arc::clone(&state),
            "storage.conversations.remove",
            "storage.conversations.remove.v1",
            body,
        )
    };
    let inspect = |body: Value| {
        request_over_test_connection(
            Arc::clone(&state),
            "storage.conversations.inspect",
            "storage.conversations.v1",
            body,
        )
    };

    // Measure first so a complete cached snapshot exists on disk.
    let before =
        inspect(json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 })).await;
    assert_eq!(before["result"]["snapshot"]["fileCount"], 5);
    let measured_at = before["result"]["snapshot"]["measuredAtMs"]
        .as_i64()
        .unwrap();

    // Unregistered projects (and Other folders) are rejected.
    let unknown = remove(json!({
        "schemaVersion": 1,
        "projectId": "other",
        "measuredAtMs": measured_at,
        "expectedConversations": 1,
        "providers": ["claude"]
    }))
    .await;
    assert_eq!(unknown["error"]["code"], "backend_project_not_found");

    // Remove old conversations for `alpha` only.
    let removed = remove(json!({
        "schemaVersion": 1,
        "projectId": "alpha",
        "measuredAtMs": measured_at,
        "expectedConversations": 1,
        "providers": ["claude"],
        "timeLimitMs": 30_000
    }))
    .await;
    assert_eq!(removed["kind"], BACKEND_RESPONSE_KIND, "{removed}");
    assert_eq!(removed["result"]["projectId"], "alpha");
    assert_eq!(removed["result"]["removedConversations"], 1);
    assert_eq!(removed["result"]["removedFiles"], 2);
    assert!(removed["result"]["freedBytes"].as_u64().unwrap() >= 32_768);
    assert_eq!(removed["result"]["keptConversations"], 0);
    assert_eq!(removed["result"]["failedConversations"], 0);
    assert_eq!(removed["result"]["errors"], json!([]));

    // Alpha's old bundle is gone; recent, memory, beta, and Other folders stay.
    assert!(!alpha_old.exists());
    assert!(!alpha_old_sub.exists());
    assert!(alpha_recent.exists());
    assert!(alpha_memory.exists());
    assert!(beta_old.exists());
    assert!(other_old.exists());

    // Persisted snapshot on disk immediately reflects the post-removal counts.
    let cached = inspect(json!({ "schemaVersion": 1, "mode": "cached" })).await;
    assert_eq!(cached["result"]["snapshot"]["fileCount"], 3);
    let alpha_row = cached["result"]["snapshot"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["projectId"] == "alpha")
        .expect("alpha recent conversation remains");
    assert_eq!(alpha_row["oldBytes"], 0);
    assert_eq!(alpha_row["oldConversationCount"], 0);

    // Removing with `timeLimitMs: 0` deletes old files and clears the stale
    // cached snapshot rather than persisting an empty 0-file stopped-early cache.
    let alpha_old_2 =
        disposable_home.join(format!(".claude/projects/{key_alpha}/old-conv-2.jsonl"));
    write_dated(&alpha_old_2, 20);
    let remeasured =
        inspect(json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 })).await;
    let remeasured_at = remeasured["result"]["snapshot"]["measuredAtMs"]
        .as_i64()
        .unwrap();
    let cut_remove = remove(json!({
        "schemaVersion": 1,
        "projectId": "alpha",
        "measuredAtMs": remeasured_at,
        "expectedConversations": 1,
        "providers": ["claude"],
        "timeLimitMs": 0
    }))
    .await;
    assert_eq!(cut_remove["kind"], BACKEND_RESPONSE_KIND, "{cut_remove}");
    assert_eq!(cut_remove["result"]["removedConversations"], 1);
    assert!(!alpha_old_2.exists());
    assert_eq!(cut_remove["result"]["snapshot"]["stoppedEarly"], true);
    let after_cut = inspect(json!({ "schemaVersion": 1, "mode": "cached" })).await;
    assert_eq!(after_cut["result"]["snapshot"], Value::Null);
}

#[tokio::test]
async fn conversation_storage_remove_binds_measurement_time_count_providers_and_rejects_stopped_early()
 {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.storage_inspection.set_test_allow_desktop_caller(true);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let alpha_dir = root.path().join("proj-alpha");
    fs::create_dir_all(&alpha_dir).unwrap();
    let alpha_canonical = dunce::canonicalize(&alpha_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        alpha_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();

    let codex_uuid = "019a0b1c-2d3e-7f40-8123-456789abcdef";
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-claude-old",
        "claude",
        "claude-old",
        false,
    )
    .await;
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-claude-borderline",
        "claude",
        "claude-borderline",
        false,
    )
    .await;
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-codex-old",
        "codex",
        codex_uuid,
        false,
    )
    .await;

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let now_ms = i64::try_from(now_secs).unwrap() * 1000;
    let write_with_age_secs = |path: &Path, age_secs: u64| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'a'; 8_192]).unwrap();
        let mtime = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(age_secs));
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
    };

    let key =
        dure_provider_profile::transcript::claude_project_key(alpha_canonical.to_str().unwrap());
    let claude_old = disposable_home.join(format!(".claude/projects/{key}/claude-old.jsonl"));
    // 14 days + 4 hours old NOW, so 13 days + 12 hours old when measured 16 hours ago!
    let claude_borderline =
        disposable_home.join(format!(".claude/projects/{key}/claude-borderline.jsonl"));
    let codex_old = disposable_home.join(format!(
        ".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{codex_uuid}.jsonl"
    ));
    write_with_age_secs(&claude_old, 20 * 86_400);
    write_with_age_secs(&claude_borderline, 14 * 86_400 + 4 * 3_600);
    write_with_age_secs(&codex_old, 20 * 86_400);

    let state = Arc::new(state);
    let remove = |body: Value| {
        request_over_test_connection(
            Arc::clone(&state),
            "storage.conversations.remove",
            "storage.conversations.remove.v1",
            body,
        )
    };

    // 1. A persisted snapshot that stopped early refuses removal completely.
    let partial_snapshot = crate::conversation_storage::ConversationStorageSnapshotV1 {
        schema_version: 1,
        measured_at_ms: now_ms - 60_000,
        stopped_early: true,
        elapsed_ms: 30_000,
        total_bytes: 8_192,
        file_count: 1,
        old_bytes: 8_192,
        old_conversation_count: 1,
        helper_bytes: 0,
        projects: vec![],
        other: None,
        providers_without_cleanup: vec![],
    };
    crate::conversation_storage::save_snapshot(&state, &partial_snapshot).unwrap();
    let refused_partial = remove(json!({
        "schemaVersion": 1,
        "projectId": "alpha",
        "measuredAtMs": partial_snapshot.measured_at_ms,
        "expectedConversations": 1,
        "providers": ["claude"]
    }))
    .await;
    assert_eq!(refused_partial["error"]["code"], "storage_request_invalid");
    assert!(claude_old.exists());
    crate::conversation_storage::clear_snapshot(&state);

    // 2. A measurement older than 24 hours is rejected as stale.
    let too_old = remove(json!({
        "schemaVersion": 1,
        "projectId": "alpha",
        "measuredAtMs": now_ms - 25 * 3_600 * 1000,
        "expectedConversations": 1,
        "providers": ["claude"]
    }))
    .await;
    assert_eq!(too_old["error"]["code"], "storage_request_invalid");

    // 3. Passing `expectedConversations: 1` when 2 old Claude+Codex conversations
    //    match refuses BEFORE deleting anything.
    let measured_16h_ago = now_ms - 16 * 3_600 * 1000;
    let over_count = remove(json!({
        "schemaVersion": 1,
        "projectId": "alpha",
        "measuredAtMs": measured_16h_ago,
        "expectedConversations": 1,
        "providers": ["claude", "codex"]
    }))
    .await;
    assert_eq!(over_count["error"]["code"], "storage_request_invalid");
    assert!(claude_old.exists());
    assert!(codex_old.exists());

    // 4. Requesting only `["claude"]` at `measured_16h_ago` with
    //    `expectedConversations: 1` removes ONLY `claude-old`:
    //    - `claude-borderline` was <14d old at `measured_16h_ago`, so it stays!
    //    - `codex-old` is from a provider the person did not agree to, so it stays!
    let bound = remove(json!({
        "schemaVersion": 1,
        "projectId": "alpha",
        "measuredAtMs": measured_16h_ago,
        "expectedConversations": 1,
        "providers": ["claude"],
        "timeLimitMs": 30_000
    }))
    .await;
    assert_eq!(bound["kind"], BACKEND_RESPONSE_KIND, "{bound}");
    assert_eq!(bound["result"]["removedConversations"], 1);
    assert!(!claude_old.exists());
    assert!(
        claude_borderline.exists(),
        "file that crossed 14d only after measuredAtMs must stay"
    );
    assert!(
        codex_old.exists(),
        "provider not named in confirmation must stay"
    );
}

#[tokio::test]
async fn conversation_storage_remove_rereads_protection_between_batches_and_keeps_resumed_agent() {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.storage_inspection.set_test_allow_desktop_caller(true);
    state.storage_inspection.set_test_recheck_bundles(1);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let alpha_dir = root.path().join("proj-alpha");
    fs::create_dir_all(&alpha_dir).unwrap();
    let alpha_canonical = dunce::canonicalize(&alpha_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        alpha_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-1",
        "claude",
        "conv-1",
        false,
    )
    .await;
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-2",
        "claude",
        "conv-2",
        false,
    )
    .await;

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let key =
        dure_provider_profile::transcript::claude_project_key(alpha_canonical.to_str().unwrap());
    let first = disposable_home.join(format!(".claude/projects/{key}/conv-1.jsonl"));
    let second = disposable_home.join(format!(".claude/projects/{key}/conv-2.jsonl"));
    for path in [&first, &second] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'a'; 8_192]).unwrap();
        let mtime = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
    }

    let state = Arc::new(state);
    let measured = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.inspect",
        "storage.conversations.v1",
        json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
    )
    .await;
    let measured_at = measured["result"]["snapshot"]["measuredAtMs"]
        .as_i64()
        .unwrap();

    // Pause right after batch #1 (`conv-1`), resume `ag-2` (`conv-2`) in SQLite,
    // then let batch #2 run: `conv-2` must be kept on disk!
    let (reached_rx, release_tx) = state
        .storage_inspection
        .install_test_between_batches_barrier();
    let remove_task = tokio::spawn(request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.remove",
        "storage.conversations.remove.v1",
        json!({
            "schemaVersion": 1,
            "projectId": "alpha",
            "measuredAtMs": measured_at,
            "expectedConversations": 2,
            "providers": ["claude"],
            "timeLimitMs": 30_000
        }),
    ));
    reached_rx.await.unwrap();
    state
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
    assert!(!first.exists(), "conv-1 was removed in batch 1");
    assert!(
        second.exists(),
        "conv-2 was kept after mid-removal SQLite protection refresh"
    );
}

#[tokio::test]
async fn conversation_storage_remove_refuses_non_desktop_ssh_gateway_agent_descendant_and_internal_dispatch()
 {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let alpha_dir = root.path().join("proj-alpha");
    fs::create_dir_all(&alpha_dir).unwrap();
    let alpha_canonical = dunce::canonicalize(&alpha_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        alpha_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-1",
        "claude",
        "conv-1",
        false,
    )
    .await;

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let key =
        dure_provider_profile::transcript::claude_project_key(alpha_canonical.to_str().unwrap());
    let old_file = disposable_home.join(format!(".claude/projects/{key}/conv-1.jsonl"));
    fs::create_dir_all(old_file.parent().unwrap()).unwrap();
    fs::write(&old_file, vec![b'a'; 8_192]).unwrap();
    let mtime = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
    fs::OpenOptions::new()
        .write(true)
        .open(&old_file)
        .unwrap()
        .set_times(FileTimes::new().set_modified(mtime))
        .unwrap();

    let state = Arc::new(state);
    let measured = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.inspect",
        "storage.conversations.v1",
        json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
    )
    .await;
    let measured_at = measured["result"]["snapshot"]["measuredAtMs"]
        .as_i64()
        .unwrap();
    let body = json!({
        "schemaVersion": 1,
        "projectId": "alpha",
        "measuredAtMs": measured_at,
        "expectedConversations": 1,
        "providers": ["claude"]
    });

    // 1. Default non-desktop process connecting over the local socket is refused.
    let non_desktop = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.remove",
        "storage.conversations.remove.v1",
        body.clone(),
    )
    .await;
    assert_eq!(
        non_desktop["error"]["code"],
        "backend_operation_unavailable"
    );
    assert!(old_file.exists());

    // 2. Internal dispatch_authorized (no verified local socket) is refused.
    let internal_req: BackendRequest = serde_json::from_value(test_request(
        &state,
        "storage.conversations.remove",
        &["storage.conversations.remove.v1"],
        body.clone(),
    ))
    .unwrap();
    let internal_err = dispatch(&state, &internal_req).await.unwrap_err();
    assert_eq!(internal_err.code, "backend_operation_unavailable");
    assert!(old_file.exists());

    // 3. Even with desktop caller allowed in fixture, SSH gateway requests are refused.
    state.storage_inspection.set_test_allow_desktop_caller(true);
    let ssh_request = test_request(
        &state,
        "storage.conversations.remove",
        &[
            "storage.conversations.remove.v1",
            "backend.transport.ssh_gateway",
        ],
        body.clone(),
    );
    let ssh_response: Value = serde_json::from_slice(
        &exchange_over_test_connection(Arc::clone(&state), &ssh_request).await,
    )
    .unwrap();
    assert_eq!(
        ssh_response["error"]["code"],
        "backend_operation_unavailable"
    );
    assert!(old_file.exists());

    // 4. A caller process descended from a live agent session is refused.
    let self_pid = std::process::id();
    {
        let mut fixture = state.phone_hub.secrets.test();
        fixture.roots.insert(
            "agent-host".into(),
            hmux_client::ProcessDescriptor {
                process_id: 999_999,
                start_marker: "host-start".into(),
            },
        );
        fixture.parents = Some([(self_pid, 999_999)].into());
    }
    let from_agent = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.remove",
        "storage.conversations.remove.v1",
        body,
    )
    .await;
    assert_eq!(from_agent["error"]["code"], "backend_operation_unavailable");
    assert!(old_file.exists());
}

#[tokio::test]
async fn conversation_storage_remove_stops_between_conversations_on_time_limit_and_drops_cache_before_first_unlink()
 {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.storage_inspection.set_test_allow_desktop_caller(true);
    state.storage_inspection.set_test_recheck_bundles(1);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let alpha_dir = root.path().join("proj-alpha");
    fs::create_dir_all(&alpha_dir).unwrap();
    let alpha_canonical = dunce::canonicalize(&alpha_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        alpha_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-1",
        "claude",
        "conv-1",
        false,
    )
    .await;
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-2",
        "claude",
        "conv-2",
        false,
    )
    .await;

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let key =
        dure_provider_profile::transcript::claude_project_key(alpha_canonical.to_str().unwrap());
    let first = disposable_home.join(format!(".claude/projects/{key}/conv-1.jsonl"));
    let second = disposable_home.join(format!(".claude/projects/{key}/conv-2.jsonl"));
    for path in [&first, &second] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'a'; 8_192]).unwrap();
        let mtime = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
    }

    let state = Arc::new(state);
    let measured = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.inspect",
        "storage.conversations.v1",
        json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
    )
    .await;
    let measured_at = measured["result"]["snapshot"]["measuredAtMs"]
        .as_i64()
        .unwrap();
    assert!(
        crate::conversation_storage::load_snapshot(&state).is_some(),
        "cached snapshot exists before removal starts"
    );

    let (reached_rx, release_tx) = state
        .storage_inspection
        .install_test_between_batches_barrier();
    let remove_task = tokio::spawn(request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.remove",
        "storage.conversations.remove.v1",
        json!({
            "schemaVersion": 1,
            "projectId": "alpha",
            "measuredAtMs": measured_at,
            "expectedConversations": 2,
            "providers": ["claude"],
            "removeTimeLimitMs": 200,
            "timeLimitMs": 30_000
        }),
    ));
    reached_rx.await.unwrap();
    assert!(
        crate::conversation_storage::load_snapshot(&state).is_none(),
        "cached snapshot must be dropped before the first file is unlinked"
    );
    assert!(!first.exists(), "batch 1 removed conv-1");
    assert!(second.exists(), "conv-2 waits for batch 2");
    tokio::time::sleep(Duration::from_millis(250)).await;
    release_tx.send(()).unwrap();

    let result = remove_task.await.unwrap();
    assert_eq!(result["kind"], BACKEND_RESPONSE_KIND, "{result}");
    assert_eq!(result["result"]["removedConversations"], 1);
    assert_eq!(result["result"]["remainingConversations"], 1);
    assert_eq!(result["result"]["unverifiedTerminals"], false);
    assert!(!first.exists());
    assert!(
        second.exists(),
        "removal must stop cleanly between conversations after removeTimeLimitMs"
    );
    assert_eq!(result["result"]["snapshot"]["oldConversationCount"], 1);
}

#[tokio::test]
async fn conversation_storage_protects_ended_agent_with_active_managed_child() {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.storage_inspection.set_test_allow_desktop_caller(true);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let alpha_dir = root.path().join("proj-alpha");
    fs::create_dir_all(&alpha_dir).unwrap();
    let alpha_canonical = dunce::canonicalize(&alpha_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        alpha_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    // Ended parent agent with an old conversation + an active child put under
    // it, alongside an ended sibling agent with no managed children.
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-parent",
        "claude",
        "conv-parent",
        false,
    )
    .await;
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-free",
        "claude",
        "conv-free",
        false,
    )
    .await;
    native_session_lookup_tests::seed_native_owner(
        &state,
        "ag-child",
        "session-child",
        "workspace-child",
    )
    .await;
    state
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

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let key =
        dure_provider_profile::transcript::claude_project_key(alpha_canonical.to_str().unwrap());
    let parent_file = disposable_home.join(format!(".claude/projects/{key}/conv-parent.jsonl"));
    let free_file = disposable_home.join(format!(".claude/projects/{key}/conv-free.jsonl"));
    for path in [&parent_file, &free_file] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'a'; 8_192]).unwrap();
        let mtime = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
    }

    let state = Arc::new(state);
    let measured = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.inspect",
        "storage.conversations.v1",
        json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
    )
    .await;
    assert_eq!(measured["kind"], BACKEND_RESPONSE_KIND, "{measured}");
    assert_eq!(
        measured["result"]["snapshot"]["oldConversationCount"], 1,
        "ended agent managing an active child must stay protected while ended sibling counts as old"
    );

    let measured_at = measured["result"]["snapshot"]["measuredAtMs"]
        .as_i64()
        .unwrap();
    let removed = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.remove",
        "storage.conversations.remove.v1",
        json!({
            "schemaVersion": 1,
            "projectId": "alpha",
            "measuredAtMs": measured_at,
            "expectedConversations": 1,
            "providers": ["claude"],
            "timeLimitMs": 30_000
        }),
    )
    .await;
    assert_eq!(removed["kind"], BACKEND_RESPONSE_KIND, "{removed}");
    assert_eq!(removed["result"]["removedConversations"], 1);
    assert!(
        parent_file.exists(),
        "ended agent with active managed child must not be deleted"
    );
    assert!(!free_file.exists(), "ended sibling with no children goes");
}

#[tokio::test]
async fn conversation_storage_remove_reports_unverified_terminals_without_deleting_or_dropping_cache()
 {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.storage_inspection.set_test_allow_desktop_caller(true);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let alpha_dir = root.path().join("proj-alpha");
    fs::create_dir_all(&alpha_dir).unwrap();
    let alpha_canonical = dunce::canonicalize(&alpha_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        alpha_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-1",
        "claude",
        "conv-1",
        false,
    )
    .await;

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let key =
        dure_provider_profile::transcript::claude_project_key(alpha_canonical.to_str().unwrap());
    let old_file = disposable_home.join(format!(".claude/projects/{key}/conv-1.jsonl"));
    fs::create_dir_all(old_file.parent().unwrap()).unwrap();
    fs::write(&old_file, vec![b'a'; 8_192]).unwrap();
    let mtime = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
    fs::OpenOptions::new()
        .write(true)
        .open(&old_file)
        .unwrap()
        .set_times(FileTimes::new().set_modified(mtime))
        .unwrap();

    let state = Arc::new(state);
    let measured = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.inspect",
        "storage.conversations.v1",
        json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
    )
    .await;
    let measured_at = measured["result"]["snapshot"]["measuredAtMs"]
        .as_i64()
        .unwrap();
    assert_eq!(measured["result"]["snapshot"]["oldConversationCount"], 1);

    // Malformed session file for a live PID fails closed on Claude inspection:
    // removal must return unverifiedTerminals = true with 0 kept/removed,
    // without deleting files or dropping the cached snapshot.
    let sessions_dir = disposable_home.join(".claude/sessions");
    fs::create_dir_all(&sessions_dir).unwrap();
    let pid = std::process::id();
    let session_file = sessions_dir.join(format!("{pid}.json"));
    fs::write(&session_file, "{ malformed").unwrap();

    let blocked = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.remove",
        "storage.conversations.remove.v1",
        json!({
            "schemaVersion": 1,
            "projectId": "alpha",
            "measuredAtMs": measured_at,
            "expectedConversations": 1,
            "providers": ["claude"],
            "timeLimitMs": 30_000
        }),
    )
    .await;
    assert_eq!(blocked["kind"], BACKEND_RESPONSE_KIND, "{blocked}");
    assert_eq!(blocked["result"]["unverifiedTerminals"], true, "{blocked}");
    assert_eq!(blocked["result"]["removedConversations"], 0);
    assert_eq!(blocked["result"]["keptConversations"], 0);
    assert_eq!(blocked["result"]["remainingConversations"], 0);
    assert!(old_file.exists());
    assert!(
        crate::conversation_storage::load_snapshot(&state).is_some(),
        "cached snapshot stays when nothing was removed"
    );

    // Replacing the malformed file with a valid live Claude session record
    // protects `conv-1` during measurement too (Decision 2).
    fs::write(
        &session_file,
        format!(r#"{{"pid":{pid},"sessionId":"conv-1"}}"#),
    )
    .unwrap();
    let live_measured = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.inspect",
        "storage.conversations.v1",
        json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
    )
    .await;
    assert_eq!(
        live_measured["kind"], BACKEND_RESPONSE_KIND,
        "{live_measured}"
    );
    assert_eq!(
        live_measured["result"]["snapshot"]["oldConversationCount"], 0,
        "live external Claude session must stay protected in measurement"
    );
}

#[tokio::test]
async fn conversation_storage_remove_stops_without_deleting_when_discovery_hits_time_limit() {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.storage_inspection.set_test_allow_desktop_caller(true);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let alpha_dir = root.path().join("proj-alpha");
    fs::create_dir_all(&alpha_dir).unwrap();
    let alpha_canonical = dunce::canonicalize(&alpha_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        alpha_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-1",
        "claude",
        "conv-1",
        false,
    )
    .await;

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let key =
        dure_provider_profile::transcript::claude_project_key(alpha_canonical.to_str().unwrap());
    let old_file = disposable_home.join(format!(".claude/projects/{key}/conv-1.jsonl"));
    fs::create_dir_all(old_file.parent().unwrap()).unwrap();
    fs::write(&old_file, vec![b'a'; 8_192]).unwrap();
    let mtime = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
    fs::OpenOptions::new()
        .write(true)
        .open(&old_file)
        .unwrap()
        .set_times(FileTimes::new().set_modified(mtime))
        .unwrap();

    let state = Arc::new(state);
    let measured = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.inspect",
        "storage.conversations.v1",
        json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
    )
    .await;
    let measured_at = measured["result"]["snapshot"]["measuredAtMs"]
        .as_i64()
        .unwrap();
    assert_eq!(measured["result"]["snapshot"]["oldConversationCount"], 1);

    // Exhaust the shared removal time budget during the initial discovery walk:
    // nothing is deleted, cached snapshot stays, and response reports remaining.
    let timed_out = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.remove",
        "storage.conversations.remove.v1",
        json!({
            "schemaVersion": 1,
            "projectId": "alpha",
            "measuredAtMs": measured_at,
            "expectedConversations": 1,
            "providers": ["claude"],
            "removeTimeLimitMs": 0,
            "timeLimitMs": 30_000
        }),
    )
    .await;
    assert_eq!(timed_out["kind"], BACKEND_RESPONSE_KIND, "{timed_out}");
    assert_eq!(timed_out["result"]["removedConversations"], 0);
    assert_eq!(timed_out["result"]["remainingConversations"], 1);
    assert_eq!(timed_out["result"]["failedConversations"], 0);
    assert!(old_file.exists());
    assert!(
        crate::conversation_storage::load_snapshot(&state).is_some(),
        "cached snapshot stays when discovery stops before any file is unlinked"
    );
}

#[tokio::test]
async fn conversation_storage_remove_reports_partial_progress_and_error_when_mid_removal_protection_fails()
 {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.storage_inspection.set_test_allow_desktop_caller(true);
    state.storage_inspection.set_test_recheck_bundles(1);
    let disposable_home = root.path().join("person-home");
    fs::create_dir_all(disposable_home.join(".claude/projects")).unwrap();
    state
        .account_usage
        .set_person_home(Some(disposable_home.clone()));

    let alpha_dir = root.path().join("proj-alpha");
    fs::create_dir_all(&alpha_dir).unwrap();
    let alpha_canonical = dunce::canonicalize(&alpha_dir).unwrap();
    register_project(
        &state.projects_catalog_path,
        "alpha".into(),
        "Alpha".into(),
        alpha_canonical.to_string_lossy().into_owned(),
    )
    .unwrap();
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-1",
        "claude",
        "conv-1",
        false,
    )
    .await;
    seed_recorded_conversation(
        &state,
        "alpha",
        &alpha_canonical,
        "ag-2",
        "claude",
        "conv-2",
        false,
    )
    .await;

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let key =
        dure_provider_profile::transcript::claude_project_key(alpha_canonical.to_str().unwrap());
    let first = disposable_home.join(format!(".claude/projects/{key}/conv-1.jsonl"));
    let second = disposable_home.join(format!(".claude/projects/{key}/conv-2.jsonl"));
    for path in [&first, &second] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'a'; 8_192]).unwrap();
        let mtime = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(mtime))
            .unwrap();
    }

    let state = Arc::new(state);
    let measured = request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.inspect",
        "storage.conversations.v1",
        json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
    )
    .await;
    let measured_at = measured["result"]["snapshot"]["measuredAtMs"]
        .as_i64()
        .unwrap();

    // Pause after batch #1 removes `conv-1`, then corrupt the Hmux discovery
    // root into a regular file so batch #2's protection read fails.
    let (reached_rx, release_tx) = state
        .storage_inspection
        .install_test_between_batches_barrier();
    let remove_task = tokio::spawn(request_over_test_connection(
        Arc::clone(&state),
        "storage.conversations.remove",
        "storage.conversations.remove.v1",
        json!({
            "schemaVersion": 1,
            "projectId": "alpha",
            "measuredAtMs": measured_at,
            "expectedConversations": 2,
            "providers": ["claude"],
            "timeLimitMs": 30_000
        }),
    ));
    reached_rx.await.unwrap();
    let discovery_root = &state.hmux_identity.discovery_root;
    let _ = fs::remove_dir_all(discovery_root);
    fs::write(discovery_root, b"not-a-directory").unwrap();
    release_tx.send(()).unwrap();

    let result = remove_task.await.unwrap();
    assert_eq!(result["kind"], BACKEND_RESPONSE_KIND, "{result}");
    assert_eq!(result["result"]["removedConversations"], 1);
    assert_eq!(result["result"]["remainingConversations"], 1);
    let errors = result["result"]["errors"].as_array().unwrap();
    assert!(
        !errors.is_empty(),
        "mid-removal protection failure must be reported beside partial progress"
    );
    assert!(!first.exists(), "conv-1 was already removed in batch 1");
    assert!(
        second.exists(),
        "conv-2 must stay untouched once batch 2 protection read failed"
    );
}

#[tokio::test]
async fn storage_reclaim_keeps_ignored_files_unless_include_ignored_is_requested() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let repository = crate::workspace_git::tests::repository().await;
    let repository_root = repository.path().canonicalize().unwrap();
    fs::write(
        repository_root.join(".gitignore"),
        ".env\n.env.local\noutput/\n",
    )
    .unwrap();
    git(&repository_root, &["add", ".gitignore"]);
    git(&repository_root, &["commit", "-m", "ignore local files"]);
    register_project(
        &state.projects_catalog_path,
        "app".into(),
        "app".into(),
        repository_root.to_string_lossy().into_owned(),
    )
    .unwrap();
    let worktree = finished_worktree(&repository_root, "has-env");
    fs::write(worktree.join(".env"), "TOKEN=secret\n").unwrap();
    fs::create_dir_all(worktree.join("output")).unwrap();
    fs::write(worktree.join("output/report.txt"), "kept\n").unwrap();
    let state = Arc::new(state);

    let inspected = storage_request(&state, "storage.inspect", json!({ "schemaVersion": 1 })).await;
    let checkout = &inspected["result"]["repositories"][0]["storage"]["checkouts"][1];
    assert_eq!(checkout["reclaim"]["hold"], "ignored_files", "{inspected}");
    assert_eq!(
        checkout["reclaim"]["ignoredFiles"]["entries"],
        json!([".env", "output/"])
    );
    assert_eq!(checkout["reclaim"]["ignoredFiles"]["more"], 0);
    let digest = checkout["reclaim"]["ignoredFiles"]["digest"]
        .as_str()
        .expect("digest is a string")
        .to_owned();
    assert_eq!(digest.len(), 64);
    assert!(checkout["reclaim"]["sizeBytes"].is_u64());
    let instance = checkout["reclaim"]["instance"].clone();

    // Plain reclaim without includeIgnored keeps it.
    let kept = storage_request(
        &state,
        "storage.reclaim",
        json!({ "schemaVersion": 1, "projectId": "app", "instances": [instance.clone()] }),
    )
    .await;
    assert_eq!(kept["result"]["outcomes"][0]["outcome"], "kept", "{kept}");
    assert_eq!(kept["result"]["outcomes"][0]["hold"], "ignored_files");
    assert!(worktree.join(".env").exists());

    // A second ignored file appearing after inspection invalidates the shown digest.
    fs::write(worktree.join(".env.local"), "SECOND=1\n").unwrap();
    let stale = storage_request(
        &state,
        "storage.reclaim",
        json!({
            "schemaVersion": 1,
            "projectId": "app",
            "instances": [instance.clone()],
            "includeIgnored": [digest],
        }),
    )
    .await;
    assert_eq!(stale["result"]["outcomes"][0]["outcome"], "kept", "{stale}");
    assert_eq!(stale["result"]["outcomes"][0]["hold"], "ignored_files");
    assert_eq!(
        stale["result"]["outcomes"][0]["ignoredFiles"]["entries"],
        json!([".env", ".env.local"])
    );
    assert_eq!(stale["result"]["outcomes"][0]["ignoredFiles"]["more"], 1);
    let updated_digest = stale["result"]["outcomes"][0]["ignoredFiles"]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(worktree.join(".env.local").exists());

    // Opt-in includeIgnored with the current digest removes it and keeps its branch.
    let removed = storage_request(
        &state,
        "storage.reclaim",
        json!({
            "schemaVersion": 1,
            "projectId": "app",
            "instances": [instance],
            "includeIgnored": [updated_digest],
        }),
    )
    .await;
    assert_eq!(
        removed["result"]["outcomes"][0]["outcome"], "removed",
        "{removed}"
    );
    assert!(!worktree.exists());
    git(
        &repository_root,
        &["rev-parse", "--verify", "--quiet", "refs/heads/has-env"],
    );
}

#[tokio::test]
async fn storage_reclaim_binds_ignored_digest_per_worktree_in_one_request() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let repository = crate::workspace_git::tests::repository().await;
    let repository_root = repository.path().canonicalize().unwrap();
    fs::write(repository_root.join(".gitignore"), ".env\noutput/\n").unwrap();
    git(&repository_root, &["add", ".gitignore"]);
    git(&repository_root, &["commit", "-m", "ignore local files"]);
    register_project(
        &state.projects_catalog_path,
        "app".into(),
        "app".into(),
        repository_root.to_string_lossy().into_owned(),
    )
    .unwrap();

    // 1. Scan shows A with `.env`, and B with `.env` and `output/`.
    let worktree_a = finished_worktree(&repository_root, "wt-a");
    fs::write(worktree_a.join(".env"), "A=1\n").unwrap();
    let worktree_b = finished_worktree(&repository_root, "wt-b");
    fs::write(worktree_b.join(".env"), "B=1\n").unwrap();
    fs::create_dir_all(worktree_b.join("output")).unwrap();
    fs::write(worktree_b.join("output/report.txt"), "b\n").unwrap();
    let state = Arc::new(state);

    let inspected = storage_request(&state, "storage.inspect", json!({ "schemaVersion": 1 })).await;
    let checkouts = inspected["result"]["repositories"][0]["storage"]["checkouts"]
        .as_array()
        .expect("checkouts array");
    let find_branch = |branch: &str| {
        checkouts
            .iter()
            .find(|checkout| checkout["branch"].as_str() == Some(branch))
            .unwrap_or_else(|| panic!("missing branch {branch} in {inspected}"))
    };
    let checkout_a = find_branch("wt-a");
    let checkout_b = find_branch("wt-b");
    let digest_a = checkout_a["reclaim"]["ignoredFiles"]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let digest_b = checkout_b["reclaim"]["ignoredFiles"]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let instance_a = checkout_a["reclaim"]["instance"].clone();
    let instance_b = checkout_b["reclaim"]["instance"].clone();

    // 2. Meanwhile `output/` appears in A as well, so A now has the exact same
    //    ignored names as B.
    fs::create_dir_all(worktree_a.join("output")).unwrap();
    fs::write(worktree_a.join("output/new.txt"), "unseen\n").unwrap();

    // 3. One request carries both worktrees and both shown digests. B's digest
    //    must not authorize A: A stays with its new names, and B goes.
    let response = storage_request(
        &state,
        "storage.reclaim",
        json!({
            "schemaVersion": 1,
            "projectId": "app",
            "instances": [instance_a, instance_b],
            "includeIgnored": [digest_a, digest_b],
        }),
    )
    .await;
    let outcome_a = &response["result"]["outcomes"][0];
    let outcome_b = &response["result"]["outcomes"][1];
    assert_eq!(outcome_a["outcome"], "kept", "{response}");
    assert_eq!(outcome_a["hold"], "ignored_files", "{response}");
    assert_eq!(
        outcome_a["ignoredFiles"]["entries"],
        json!([".env", "output/"])
    );
    assert_eq!(outcome_a["ignoredFiles"]["more"], 0);
    assert!(worktree_a.join("output/new.txt").exists());
    assert_eq!(outcome_b["outcome"], "removed", "{response}");
    assert!(!worktree_b.exists());
    git(
        &repository_root,
        &["rev-parse", "--verify", "--quiet", "refs/heads/wt-b"],
    );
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
    let root = root.canonicalize().unwrap();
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
            let measured = listing.measure(|| calls.fetch_add(1, Ordering::Relaxed) >= limit);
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
