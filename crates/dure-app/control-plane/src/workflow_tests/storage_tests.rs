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
