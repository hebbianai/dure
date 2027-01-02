//! What a start that Dure kept on this computer is told and gets (#5704).
//! `scripts/dure-run-place.test.mjs` gives the CLI these same answers.
use super::*;

const KEY: &str = "kept-start";

/// The answer named `name` in `kept_places.json`, with `commit` for the commit
/// of the folder that the start was asked from.
fn answer(name: &str, commit: &str) -> Value {
    let answers: Value = serde_json::from_str(include_str!("kept_places.json")).unwrap();
    let placeholder = answers["folderCommit"].as_str().unwrap();
    let text = answers[name]["destination"].to_string();
    serde_json::from_str(&text.replace(placeholder, commit)).unwrap()
}

fn read(folder: &Path, arguments: &[&str]) -> String {
    let done = std::process::Command::new("git")
        .args(arguments)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(done.status.success(), "{arguments:?}");
    String::from_utf8(done.stdout).unwrap().trim().to_owned()
}

pub(super) fn head(folder: &Path) -> String {
    read(folder, &["rev-parse", "HEAD"])
}

fn commit(folder: &Path, name: &str) {
    fs::write(folder.join(name), name).unwrap();
    git(folder, &["add", name]);
    git(folder, &["commit", "-qm", name]);
}

/// A published project whose person lets Codex Cloud take its tasks.
async fn project(state: &ServiceState) -> (TempDir, PathBuf) {
    let repository = register_child_project(state).await;
    let folder = dunce::canonicalize(repository.path()).unwrap();
    let origin = "https://github.com/owner/name";
    git(&folder, &["remote", "add", "origin", origin]);
    git(&folder, &["config", "user.name", "Dure QA"]);
    git(&folder, &["config", "user.email", "qa@example.invalid"]);
    git(&folder, &["config", "commit.gpgsign", "false"]);
    fs::write(folder.join(".git/info/exclude"), ".worktrees/\n").unwrap();
    publish_main(&folder);
    choose_cloud(state);
    (repository, folder)
}

fn choose_cloud(state: &ServiceState) {
    let grant = dure_provider_profile::CloudUseGrant {
        repository: "owner/name".into(),
        clouds: vec!["codex".into()],
        at_ms: 1,
    };
    dure_provider_profile::allow_cloud_use(state.credential_profiles.dure_home(), grant).unwrap();
}

fn take_back(state: &ServiceState) {
    let home = state.credential_profiles.dure_home();
    dure_provider_profile::take_back_cloud_use(home, "owner/name").unwrap();
}

fn another_checkout(folder: &Path) -> PathBuf {
    let own = folder.join(".worktrees/own");
    let path = own.to_str().unwrap();
    git(folder, &["worktree", "add", "-q", "-b", "own", path]);
    own
}

fn from(folder: &Path) -> Value {
    json!({ "kind": "current_directory", "path": folder })
}

/// What `dure run` asks; `unnamed` for a start that names no place.
async fn asked(state: &ServiceState, key: &str, folder: &Path, unnamed: bool) -> Value {
    let login = json!({ "kind": "provider_default" });
    let mut more = json!({ "place": from(folder) });
    if unnamed {
        more["onlyIfChosen"] = json!(true);
    }
    ask_place(state, key, "codex", &login, more).await
}

/// What `dure run` sends after that answer, with `more` on top.
fn body(key: &str, folder: &Path, more: Value) -> Value {
    let mut body = json!({ "schemaVersion": 1, "idempotencyKey": key, "note": "Review my change",
        "providerId": "codex", "interactionPreference": "native_cli", "place": from(folder) });
    let fields = more.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(fields);
    body
}

async fn start(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let source = crate::agent_start::Source::DesktopOrCli;
    crate::agent_start::start(state, &authority, source, body).await
}

fn worktree(started: &Value) -> &Value {
    &started["receipt"]["plan"]["request"]["worktree"]
}

#[tokio::test]
async fn a_repeat_finds_the_start_that_dure_kept_here() {
    let (_root, state, launcher, _) = backend().await;
    let (_repository, folder) = project(&state).await;
    commit(&folder, "unpushed");
    assert_eq!(asked(&state, KEY, &folder, true).await, answer("kept", ""));
    let first = start(&state, &body(KEY, &folder, json!({}))).await.unwrap();
    assert_eq!(first["receipt"]["state"], "succeeded", "{first}");
    assert_eq!(worktree(&first)["kind"], "dedicated");

    let again = async || {
        for unnamed in [true, false] {
            let told = asked(&state, KEY, &folder, unnamed).await;
            assert_eq!(told, answer("repeated", ""), "unnamed: {unnamed}");
        }
        let second = start(&state, &body(KEY, &folder, json!({}))).await.unwrap();
        assert_eq!(
            second["receipt"]["operationId"],
            first["receipt"]["operationId"]
        );
        assert_eq!(worktree(&second), worktree(&first));
        assert_eq!(launcher.requests().len(), 1);
    };
    again().await;
    take_back(&state);
    again().await;
    choose_cloud(&state);
    commit(&folder, "later");
    fs::write(folder.join("changed"), "changed").unwrap();
    again().await;
    // Now the cloud could take a new start.
    fs::remove_file(folder.join("changed")).unwrap();
    publish_main(&folder);
    again().await;

    let changed = body(KEY, &folder, json!({ "note": "Something else" }));
    let refused = start(&state, &changed).await.unwrap_err();
    assert_eq!(refused.code, "agent_spawn_idempotency_conflict");
    assert_eq!(launcher.requests().len(), 1);
}

/// Also once the repository's setting would keep or send a new one.
#[tokio::test]
async fn a_start_with_a_place_of_its_own_stays_an_ordinary_one() {
    for chosen in [
        json!({ "kind": "project_root" }),
        json!({ "kind": "dedicated", "branch": "agent/fix" }),
    ] {
        let (_root, state, launcher, _) = backend().await;
        let (_repository, folder) = project(&state).await;
        take_back(&state);
        let sent = body(KEY, &folder, json!({ "worktree": chosen }));
        let first = start(&state, &sent).await.unwrap();
        for commits in [false, true] {
            if commits {
                commit(&folder, "unpushed");
            }
            choose_cloud(&state);
            assert_eq!(
                asked(&state, KEY, &folder, true).await,
                answer("ordinary", "")
            );
            take_back(&state);
            assert_eq!(
                asked(&state, KEY, &folder, true).await,
                answer("ordinary", "")
            );
        }
        let second = start(&state, &sent).await.unwrap();
        assert_eq!(
            second["receipt"]["operationId"],
            first["receipt"]["operationId"]
        );
        assert_eq!(launcher.requests().len(), 1);
    }
}

/// It has no plan yet, and the cloud must not get its task a second time.
#[tokio::test]
async fn a_repeat_finds_the_start_that_waits_in_line() {
    use dure_app::{
        AGENT_START_QUEUE_CAPABILITY as CAPABILITY,
        AGENT_START_QUEUE_ENQUEUE_OPERATION as ENQUEUE_OPERATION,
        AGENT_START_QUEUE_MEMORY_GUARD_CAPABILITY as MEMORY_GUARD,
    };
    let (_root, state, launcher, _) = backend().await;
    let (_repository, folder) = project(&state).await;
    let own = another_checkout(&folder);
    commit(&own, "mine");
    state
        .start_queue
        .tracker
        .set_load_override(Some(dure_app::ObservedComputerLoad {
            logical_cores: Some(8),
            physical_memory_bytes: Some(1),
            load_level: "normal",
            memory_level: "critical",
            is_busy: true,
        }));
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let capabilities = [CAPABILITY.to_owned(), MEMORY_GUARD.to_owned()];
    let wait = async |key: &str, more: Value| {
        let body = json!({ "schemaVersion": 1, "idempotencyKey": key, "onlyWhenMemoryShort": true,
            "start": body(key, &own, more) });
        crate::agent_start_queue::invoke_operation(
            &state,
            &authority,
            ENQUEUE_OPERATION,
            &capabilities,
            &body,
        )
        .await
        .unwrap()
    };
    let base = head(&own);
    let first = wait(KEY, json!({ "baseCommitSha": base })).await;
    assert_eq!(first["queued"], true, "{first}");
    wait("plain", json!({})).await;
    wait(
        "ordinary",
        json!({ "worktree": { "kind": "project_root" } }),
    )
    .await;

    commit(&own, "later");
    for on in [true, false] {
        if !on {
            take_back(&state);
        }
        let told = asked(&state, KEY, &own, true).await;
        assert_eq!(told, answer("waiting", &base), "on: {on}");
        let plain = asked(&state, "plain", &own, true).await;
        assert_eq!(plain, answer("repeated", ""));
        let ordinary = asked(&state, "ordinary", &own, true).await;
        assert_eq!(ordinary, answer("ordinary", ""));
    }
    let again = wait(KEY, json!({ "baseCommitSha": base })).await;
    assert_eq!(again["item"]["queueId"], first["item"]["queueId"]);
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn a_task_kept_for_its_folder_starts_from_that_folders_commit() {
    let (_root, state, launcher, _) = backend().await;
    let (_repository, folder) = project(&state).await;
    let own = another_checkout(&folder);
    commit(&own, "mine");
    let base = head(&own);
    let told = asked(&state, KEY, &own, true).await;
    assert_eq!(told, answer("folderCommits", &base));
    fs::write(own.join("changed"), "changed").unwrap();
    let told = asked(&state, KEY, &own, true).await;
    assert_eq!(told, answer("folderChanges", &base));
    // Work that is only in the project's folder isn't what the caller has.
    commit(&folder, "theirs");
    let told = asked(&state, KEY, &own, true).await;
    assert_eq!(told, answer("folderChanges", &base));
    assert_eq!(asked(&state, KEY, &folder, true).await, answer("kept", ""));

    let sent = body(KEY, &own, json!({ "baseCommitSha": base }));
    let first = start(&state, &sent).await.unwrap();
    assert_eq!(first["receipt"]["state"], "succeeded", "{first}");
    assert_eq!(worktree(&first)["base_commit_sha"], json!(base));
    let branch = worktree(&first)["branch"].as_str().unwrap();
    assert_eq!(read(&folder, &["rev-parse", branch]), base);

    // A repeat keeps the first start's base, whichever one it names.
    commit(&own, "later");
    let told = asked(&state, KEY, &own, true).await;
    assert_eq!(told, answer("repeated", ""));
    for more in [json!({}), json!({ "baseCommitSha": head(&own) })] {
        let second = start(&state, &body(KEY, &own, more)).await.unwrap();
        assert_eq!(worktree(&second), worktree(&first));
    }
    assert_eq!(launcher.requests().len(), 1);
}

#[tokio::test]
async fn a_task_kept_for_another_reason_starts_from_the_project() {
    let (_root, state, _, _) = backend().await;
    let (_repository, folder) = project(&state).await;
    let own = another_checkout(&folder);
    // Nothing is only in that folder, and no cloud is set up here.
    let told = asked(&state, KEY, &own, true).await;
    assert_eq!(told["kind"], "here");
    assert_eq!(told["why"].get("baseCommitSha"), None, "{told}");
    // Whoever names the cloud is asked about the project's folder alone.
    commit(&own, "mine");
    let told = asked(&state, KEY, &own, false).await;
    assert_eq!(told["kind"], "here");
    assert_eq!(told["why"].get("baseCommitSha"), None, "{told}");
    let started = start(&state, &body(KEY, &own, json!({}))).await.unwrap();
    assert_eq!(worktree(&started)["base_commit_sha"], json!(head(&folder)));

    // Another repository in the project's folder has commits of its own.
    let other = folder.join(".worktrees/other");
    fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q"]);
    git(&other, &["config", "user.name", "Dure QA"]);
    git(&other, &["config", "user.email", "qa@example.invalid"]);
    git(&other, &["config", "commit.gpgsign", "false"]);
    commit(&other, "foreign");
    let told = asked(&state, "other", &other, true).await;
    assert_eq!(told, answer("kept", ""));
}

#[tokio::test]
async fn a_start_takes_only_a_whole_commit_of_its_project() {
    let (_root, state, launcher, _) = backend().await;
    let (_repository, folder) = project(&state).await;
    let whole = head(&folder);
    for base in [&whole[..12], "HEAD", "main", &"a".repeat(40)] {
        let sent = body("bad", &folder, json!({ "baseCommitSha": base }));
        let refused = start(&state, &sent).await.unwrap_err();
        assert_eq!(refused.code, "agent_spawn_worktree_base_invalid", "{base}");
    }
    // A place that names its own checkout has no use for it.
    for worktree in [
        json!({ "kind": "project_root" }),
        json!({ "kind": "cloud" }),
        json!({ "kind": "dedicated", "branch": "agent/fix" }),
    ] {
        let more = json!({ "baseCommitSha": whole, "worktree": worktree });
        let refused = start(&state, &body("bad", &folder, more))
            .await
            .unwrap_err();
        assert_eq!(refused.code, "agent_spawn_request_invalid");
    }
    assert!(launcher.requests().is_empty());
}

/// Whoever asks for the cloud gets it, and hears what it doesn't have.
#[tokio::test]
async fn a_cloud_start_says_what_the_cloud_lacks_of_its_folder() {
    let (root, mut state, _, _) = backend().await;
    let (_repository, folder) = project(&state).await;
    install_codex_chat(&root, &mut state, CODEX);
    register_legacy_test_credential(&root, &state).await;
    let account = state
        .credential_profiles
        .registered_reference(&ProviderIdV1::new("codex").unwrap(), "acc-test")
        .await
        .unwrap();
    let login = json!({ "kind": "credential_reference",
        "reference_id": account.profile().reference_id,
        "credential_generation": account.profile().credential_generation });
    let worked = json!({ "worktree": { "kind": "cloud", "environmentId": "ws~asenvcfg_saved" },
        "executionProfile": login, "interactionPreference": null });
    apply_registered_child(&state, worked, Some("First")).await;
    let asked = async |folder: &Path| {
        let more = json!({ "place": from(folder) });
        ask_place(&state, KEY, "codex", &login, more).await
    };
    let mut lacking = answer("cloudFromFolder", "");
    lacking["executionProfile"] = login.clone();
    let own = another_checkout(&folder);
    let told = asked(&own).await;
    assert_eq!(told["kind"], "cloud", "{told}");
    assert_eq!(told.get("unsent"), None);
    commit(&own, "mine");
    fs::write(own.join("changed"), "changed").unwrap();
    assert_eq!(asked(&own).await, lacking);
    // Codex Cloud starts from the default branch, so a push elsewhere isn't
    // enough.
    git(&own, &["update-ref", "refs/remotes/origin/own", "HEAD"]);
    assert_eq!(asked(&own).await, lacking);
    assert_eq!(asked(&folder).await.get("unsent"), None);
}

/// Claude's cloud takes no project while a branch here has unpublished commits.
#[tokio::test]
async fn a_task_that_claudes_cloud_cannot_take_starts_from_its_folders_commit() {
    let (_root, mut state, _, _) = backend().await;
    let (_repository, folder) = project(&state).await;
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    let claude = ProviderIdV1::new("claude").unwrap();
    runtimes
        .register(
            claude,
            Arc::new(crate::workflow_tests::project_accounts_tests::CloudPreflightRuntime),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let login = json!({ "kind": "provider_default" });
    let asked = async |folder: &Path| {
        let more = json!({ "place": from(folder) });
        ask_place(&state, KEY, "claude", &login, more).await
    };
    let own = another_checkout(&folder);
    commit(&own, "mine");
    assert_eq!(asked(&own).await, answer("folderCommits", &head(&own)));
    // From the project's folder, somebody else's branch is the reason.
    let why = json!({ "reason": "setup", "code": "cloud_claude_checkout" });
    assert_eq!(asked(&folder).await["why"], why);
}

#[tokio::test]
async fn a_repository_without_a_commit_runs_in_its_folder() {
    let (_root, state, launcher, _) = backend().await;
    let repository = register_child_project(&state).await;
    let folder = dunce::canonicalize(repository.path()).unwrap();
    fs::remove_dir_all(folder.join(".git")).unwrap();
    git(&folder, &["init", "-q", "-b", "main"]);
    let origin = "https://github.com/owner/name";
    git(&folder, &["remote", "add", "origin", origin]);
    choose_cloud(&state);
    let told = asked(&state, KEY, &folder, true).await;
    assert_eq!(told["kind"], "here");
    let sent = body(KEY, &folder, json!({}));
    let first = start(&state, &sent).await.unwrap();
    assert_eq!(worktree(&first), &json!({ "kind": "project_root" }));
    assert_eq!(first["receipt"]["state"], "succeeded", "{first}");

    // Its first commit gives the same start no worktree later.
    git(&folder, &["config", "user.name", "Dure QA"]);
    git(&folder, &["config", "user.email", "qa@example.invalid"]);
    git(&folder, &["config", "commit.gpgsign", "false"]);
    commit(&folder, "first");
    assert_eq!(
        asked(&state, KEY, &folder, true).await,
        answer("ordinary", "")
    );
    for more in [json!({}), json!({ "worktree": { "kind": "project_root" } })] {
        let second = start(&state, &body(KEY, &folder, more)).await.unwrap();
        assert_eq!(
            second["receipt"]["operationId"],
            first["receipt"]["operationId"]
        );
    }
    assert_eq!(launcher.requests().len(), 1);

    // A HEAD that Git can't read is no repository without a commit.
    fs::write(folder.join(".git/refs/heads/main"), "broken\n").unwrap();
    let refused = start(&state, &body("broken", &folder, json!({}))).await;
    assert_eq!(
        refused.unwrap_err().code,
        "agent_spawn_worktree_base_invalid"
    );
}
