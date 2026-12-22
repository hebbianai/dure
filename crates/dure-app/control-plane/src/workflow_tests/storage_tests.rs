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
async fn reclaiming_an_outside_worktree_removes_only_dures_carried_antigravity_trust() {
    let (root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let disposable_home = root.path().canonicalize().unwrap();
    let dure_home = disposable_home.join("dure-trust-home");
    state.credential_profiles = Arc::new(
        crate::provider_credential_profile::ProviderCredentialProfileRegistry::with_platform_home(
            dure_home,
            Some(disposable_home.clone()),
            Arc::clone(&state.store),
        ),
    );
    let repository = crate::workspace_git::tests::repository().await;
    let repository_root = repository.path().canonicalize().unwrap();
    register_project(
        &state.projects_catalog_path,
        "app".into(),
        "app".into(),
        repository_root.to_string_lossy().into_owned(),
    )
    .unwrap();

    // Create a Dure-owned finished worktree outside the repository's main folder,
    // inside a private (0o700) user-owned parent directory.
    let outside_parent = disposable_home.join("private-worktrees");
    fs::create_dir(&outside_parent).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&outside_parent, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let outside = outside_parent.join("outside-reclaim");
    let spawn = OperationIdV1::new("spawn-outside-reclaim").unwrap();
    let creation = dure_git_checkout::prepare_git_checkout_creation(
        &repository_root,
        &outside,
        &spawn,
        &["HEAD"],
    )
    .unwrap()
    .expect("fresh outside path admits creation")
    .admit()
    .unwrap();
    git(
        &repository_root,
        &[
            "worktree",
            "add",
            "-b",
            "outside-reclaim",
            outside.to_str().unwrap(),
            "HEAD",
        ],
    );
    creation.activate().unwrap();
    dure_git_checkout::release_git_checkout_registration(
        &dure_git_checkout::capture_git_checkout_registration(&outside)
            .unwrap()
            .unwrap(),
        &spawn,
        &OperationIdV1::new("release-outside-reclaim").unwrap(),
    )
    .unwrap();

    // Seed agy settings in the disposable home with the repository and a user entry.
    let user_folder = disposable_home.join("user-own-project");
    fs::create_dir(&user_folder).unwrap();
    let settings = disposable_home.join(".gemini/antigravity-cli/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let initial = json!({
        "theme": "dark",
        "trustedWorkspaces": [repository_root, user_folder],
    });
    fs::write(
        &settings,
        format!("{}\n", serde_json::to_string_pretty(&initial).unwrap()),
    )
    .unwrap();

    let antigravity = ProviderIdV1::new("antigravity").unwrap();
    let default = AgentExecutionProfileV1::ProviderDefault;
    assert_eq!(
        state
            .credential_profiles
            .carry_repository_trust(&antigravity, &default, &outside)
            .await,
        Ok(true)
    );
    assert_eq!(
        state
            .credential_profiles
            .workspace_trusted(&antigravity, &default, &outside)
            .await,
        Ok(true)
    );

    let state = Arc::new(state);
    let inspected = storage_request(&state, "storage.inspect", json!({ "schemaVersion": 1 })).await;
    let instance = inspected["result"]["repositories"][0]["storage"]["checkouts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|checkout| {
            checkout["reclaim"]["instance"]["canonicalPath"] == outside.to_str().unwrap()
        })
        .unwrap()["reclaim"]["instance"]
        .clone();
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
    assert!(!outside.exists());

    // Only Dure's outside worktree entry was removed; repository, user entry, and theme remain.
    let after: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(after, initial);
}
