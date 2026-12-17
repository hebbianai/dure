use super::agent_stake_tests::{remove, stop_and_keep};
use super::child_result_delivery_tests::{register_child_project, spawn_registered_child};
use super::native_session_lookup_tests::bind_native;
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

/// A worktree in use says who has it, and that a stopped Agent still does, so
/// a person who wants the space back knows whom to remove (#2424).
#[tokio::test]
async fn a_worktree_in_use_names_the_agents_that_have_it() {
    let (_root, mut state, _launcher, _prompt_deliverer) =
        fixture(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let _repository = register_child_project(&state).await;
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
    let held = async || {
        let inspected =
            storage_request(&state, "storage.inspect", json!({ "schemaVersion": 1 })).await;
        let checkouts = &inspected["result"]["repositories"][0]["storage"]["checkouts"];
        assert_eq!(checkouts[0]["reclaim"], Value::Null, "{inspected}");
        assert_eq!(checkouts[1]["reclaim"]["hold"], "in_use", "{inspected}");
        checkouts[1]["reclaim"]["heldBy"].clone()
    };
    assert_eq!(
        held().await,
        json!({ "agents": [{ "name": "lead", "stopped": false }], "more": 0 })
    );

    stop_and_keep(&state, &lead).await;
    assert_eq!(
        held().await,
        json!({ "agents": [{ "name": "lead", "stopped": true }], "more": 0 })
    );

    // More Agents in the same folder than one line names are counted.
    let record = state.store.agent(&lead).await.unwrap().unwrap();
    for index in 0..9 {
        let agent_id = AgentIdV1::new(format!("agent-{index}")).unwrap();
        state
            .store
            .upsert_agent(&dure_app::AgentRecordV1 {
                agent_id: agent_id.clone(),
                display_name: format!("helper-{index}"),
                ..record.clone()
            })
            .await
            .unwrap();
        bind_native(&state, agent_id.clone(), agent_id.as_str(), "shared", None).await;
        state
            .store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id,
                provider_id: record.provider_id.clone(),
                interaction_profile: AgentInteractionProfileV1::NativeCli,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                permission_mode: ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
    }
    let many = held().await;
    assert_eq!(many["agents"].as_array().unwrap().len(), 8);
    assert_eq!(many["more"], 2);

    // A removed Agent has nothing any more.
    remove(&state, &lead).await;
    let others = held().await;
    assert_eq!(others["more"], 1);
    assert!(
        others["agents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|agent| agent["name"] != "lead")
    );
}
