#[path = "../../provider-runtime/src/fixture_files.rs"]
pub mod fixture_files;

#[path = "support/blocking_stream.rs"]
pub mod blocking_stream;

// Shared with the library's tests; this binary only writes scripts.
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;

use blocking_stream::BlockingStream;
use dure_app::{
    AgentIdV1, AgentRecordV1, DomainStore, OperationIdV1, ProjectIdV1, ProjectRecordV1,
    ProviderIdV1, RuntimeKindIdV1, SessionBindingRecordV1, WorkspaceIdV1, WorkspaceRecordV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_control_plane::agent_conversation_api::AgentConversationRuntimeRegistry;
use dure_control_plane::{
    ControlPlaneEndpoint, ServeOptions, control_plane_identity,
    prepare_with_agent_conversation_runtimes,
};
use fixture_executable::write_fixture_executable;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::oneshot;

const BACKEND_RESPONSE_KIND: &str = "dure.backend.response";

struct StorageServer {
    root: TempDir,
    person_home: PathBuf,
    endpoint: ControlPlaneEndpoint,
    server: Option<thread::JoinHandle<Result<(), dure_control_plane::ControlPlaneError>>>,
}

impl StorageServer {
    fn start() -> Self {
        Self::start_with_seed(|_, _| Box::pin(async {}))
    }

    fn start_with_seed<F>(seed: F) -> Self
    where
        F: FnOnce(
            SqliteDomainStore,
            PathBuf,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>,
    {
        let root = fixture_files::private_tempdir("dure-storage-api-");
        let root_path = root.path().to_path_buf();
        let backend_root = root_path.join("backend");
        let discovery_root = root_path.join("hmux-discovery");
        let person_home = root_path.join("person-home");
        for directory in [&backend_root, &discovery_root] {
            dure_private_files::create_private_directory(directory).unwrap();
        }
        fs::create_dir_all(&person_home).unwrap();
        let hmux = root_path.join("unused-hmux");
        write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");

        let database = backend_root.join("application-state.sqlite3");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let store = SqliteDomainStore::open(&database).await.unwrap();
            seed(store.clone(), root_path.clone()).await;
            store.close().await;
        });
        fixture_files::private_database(&database);

        let serve_root = root_path.clone();
        let serve_hmux = hmux.clone();
        let serve_discovery = discovery_root.clone();
        let serve_person_home = person_home.clone();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (server_error_tx, server_error_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap();
            let registry = Arc::new(AgentConversationRuntimeRegistry::default());
            let prepared = match runtime.block_on(prepare_with_agent_conversation_runtimes(
                ServeOptions {
                    home: serve_root,
                    hmux_bin: serve_hmux.clone(),
                    hmux_runtime_bin: serve_hmux,
                    hmux_discovery_root: serve_discovery,
                    claude_structured_runtime: None,
                    launch_executable: None,
                    expected_generation: None,
                    activation_source_generation: None,
                    staged: false,
                    person_home: Some(serve_person_home),
                },
                registry,
            )) {
                Ok(prepared) => prepared,
                Err(error) => {
                    let _ = server_error_tx.send(error.to_string());
                    return Err(error);
                }
            };
            let result = runtime.block_on(prepared.serve_with_publication(ready_tx));
            if let Err(error) = &result {
                let _ = server_error_tx.send(error.to_string());
            }
            result
        });
        let endpoint = match ready_rx.blocking_recv() {
            Ok(endpoint) => endpoint,
            Err(_) => panic!(
                "storage fixture control-plane failed: {}",
                server_error_rx
                    .recv()
                    .unwrap_or_else(|_| "server exited without an error".into())
            ),
        };
        Self {
            root,
            person_home,
            endpoint,
            server: Some(server),
        }
    }

    fn request(&self, operation: &str, capabilities: &[&str], body: Value) -> Value {
        let mut stream = BlockingStream::connect(&self.endpoint.socket_path).unwrap();
        let request = json!({
            "schemaVersion": 1,
            "apiVersion": "dure.backend-transport/v1",
            "kind": "dure.backend.request",
            "requestId": format!("storage-api-{operation}"),
            "operation": operation,
            "expected": {
                "backendId": self.endpoint.backend_id,
                "generation": self.endpoint.generation,
                "protocol": {
                    "minimum": { "major": 1, "minor": 0 },
                    "maximum": { "major": 1, "minor": 0 }
                },
                "requiredCapabilities": capabilities
            },
            "body": body
        });
        stream.write_all(format!("{request}\n").as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        serde_json::from_str(&response).unwrap()
    }

    fn storage(&self, operation: &str, body: Value) -> Value {
        self.request(operation, &["storage.v1"], body)
    }

    fn inspect_conversations(&self, body: Value) -> Value {
        self.request(
            "storage.conversations.inspect",
            &["storage.conversations.v1"],
            body,
        )
    }

    fn register_project(&self, id: &str, display_name: &str, root: &Path) {
        let registered = self.request(
            "projects.register",
            &["projects.register"],
            json!({
                "schemaVersion": 1,
                "projectId": id,
                "displayName": display_name,
                "root": root.to_string_lossy(),
            }),
        );
        assert_eq!(registered["kind"], BACKEND_RESPONSE_KIND, "{registered}");
    }
}

impl Drop for StorageServer {
    fn drop(&mut self) {
        let _ = self.request(
            "backend.shutdown",
            &[],
            json!({ "schemaVersion": 2, "mode": "stop" }),
        );
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

fn git(directory: &Path, arguments: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .status()
        .unwrap();
    assert!(status.success(), "git {arguments:?}");
}

fn repository() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    for arguments in [
        &["init"][..],
        &["config", "user.email", "fixture@example.test"],
        &["config", "user.name", "Fixture"],
        &["config", "commit.gpgsign", "false"],
        &["config", "core.autocrlf", "false"],
    ] {
        git(root.path(), arguments);
    }
    fs::write(root.path().join("README.md"), "fixture\n").unwrap();
    git(root.path(), &["add", "README.md"]);
    git(root.path(), &["commit", "-m", "fixture"]);
    root
}

fn active_worktree(repository: &Path, name: &str) -> (PathBuf, OperationIdV1) {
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
    (target, spawn)
}

/// A worktree the checkout authority created for a Run that has finished.
fn finished_worktree(repository: &Path, name: &str) -> PathBuf {
    let (target, spawn) = active_worktree(repository, name);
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

#[test]
fn storage_is_inspected_per_repository_and_finished_worktrees_reclaimed_over_the_wire() {
    let server = StorageServer::start();
    let repository = repository();
    let repository_root = dunce::canonicalize(repository.path()).unwrap();
    fs::create_dir(repository_root.join("docs")).unwrap();
    let plain = server.root.path().join("plain-folder");
    fs::create_dir(&plain).unwrap();
    for (id, path) in [
        ("app", repository_root.clone()),
        ("plain", dunce::canonicalize(&plain).unwrap()),
        ("app-docs", repository_root.join("docs")),
    ] {
        server.register_project(id, id, &path);
    }
    let finished = finished_worktree(&repository_root, "finished");

    let inspected = server.storage("storage.inspect", json!({ "schemaVersion": 1 }));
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

    let one = server.storage(
        "storage.inspect",
        json!({ "schemaVersion": 1, "projectId": "plain" }),
    );
    assert_eq!(one["result"]["repositories"].as_array().unwrap().len(), 1);
    let unknown = server.storage(
        "storage.inspect",
        json!({ "schemaVersion": 1, "projectId": "missing" }),
    );
    assert_eq!(unknown["error"]["code"], "backend_project_not_found");
    assert_eq!(unknown["error"]["details"]["disposition"], "terminal");
    let unsupported = server.storage("storage.inspect", json!({ "schemaVersion": 2 }));
    assert_eq!(unsupported["error"]["code"], "storage_request_invalid");

    let instance = offered["reclaim"]["instance"].clone();
    let empty = server.storage(
        "storage.reclaim",
        json!({ "schemaVersion": 1, "projectId": "app", "instances": [] }),
    );
    assert_eq!(empty["error"]["code"], "storage_request_invalid");
    let reclaimed = server.storage(
        "storage.reclaim",
        json!({ "schemaVersion": 1, "projectId": "app", "instances": [instance.clone()] }),
    );
    assert_eq!(reclaimed["kind"], BACKEND_RESPONSE_KIND, "{reclaimed}");
    assert_eq!(reclaimed["result"]["outcomes"][0]["outcome"], "removed");
    assert!(!finished.exists());
    git(
        &repository_root,
        &["rev-parse", "--verify", "--quiet", "refs/heads/finished"],
    );
    // Gone already: a repeated request removes nothing.
    let repeated = server.storage(
        "storage.reclaim",
        json!({ "schemaVersion": 1, "projectId": "app", "instances": [instance] }),
    );
    assert_eq!(repeated["result"]["outcomes"][0]["outcome"], "failed");
}

/// A host too large to measure within the client's time limit answers with
/// what it measured and the checkouts left over, none of them offered for
/// removal (#2372).
#[test]
fn an_inspection_past_its_time_limit_names_what_it_did_not_measure() {
    let server = StorageServer::start();
    let repository = repository();
    let repository_root = dunce::canonicalize(repository.path()).unwrap();
    server.register_project("app", "app", &repository_root);
    let finished = finished_worktree(&repository_root, "finished");
    let inspect = |time_limit_ms: u64| {
        let inspected = server.request(
            "storage.inspect",
            &["storage.time_limit.v1"],
            json!({ "schemaVersion": 1, "timeLimitMs": time_limit_ms }),
        );
        assert_eq!(inspected["kind"], BACKEND_RESPONSE_KIND, "{inspected}");
        inspected["result"]["repositories"][0]["storage"].clone()
    };

    let cut = inspect(0);
    assert!(cut["volume"]["freeBytes"].is_u64(), "{cut}");
    assert_eq!(cut["checkouts"], json!([]));
    let left = cut["unmeasured"].as_array().unwrap();
    assert_eq!(left.len(), 2, "{cut}");
    for (checkout, path) in left.iter().zip([&repository_root, &finished]) {
        assert_eq!(checkout["path"], json!(path.to_string_lossy()));
        assert_eq!(checkout["main"], path == &repository_root);
        assert_eq!(checkout["buildOutputAtLeastBytes"], 0);
    }
    let whole = inspect(120_000);
    assert_eq!(whole["checkouts"].as_array().unwrap().len(), 2, "{whole}");
    assert_eq!(whole["unmeasured"], Value::Null);

    // `storage.partial_build_output.v1` and `storage.reclaim_only.v1` are advertised
    // and accepted by `storage.inspect`.
    assert!(
        control_plane_identity()
            .capabilities
            .contains(&"storage.partial_build_output.v1"),
        "control plane must advertise storage.partial_build_output.v1"
    );
    assert!(
        control_plane_identity()
            .capabilities
            .contains(&"storage.reclaim_only.v1"),
        "control plane must advertise storage.reclaim_only.v1"
    );
    let negotiated = server.request(
        "storage.inspect",
        &["storage.partial_build_output.v1"],
        json!({ "schemaVersion": 1, "timeLimitMs": 120_000, "partialBuildOutput": true }),
    );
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

/// Long enough to list and check a few worktrees, which takes a busy Windows
/// machine more than two seconds.
fn storage_scan_limit() -> std::time::Duration {
    std::time::Duration::from_secs(if cfg!(windows) { 8 } else { 2 })
}

#[test]
fn a_status_deadline_returns_busy_worktrees_without_waiting_for_holder_names() {
    use std::time::{Duration, Instant};
    let server = StorageServer::start();
    let repo = repository();
    let root = dunce::canonicalize(repo.path()).unwrap();
    server.register_project("app", "app", &root);
    // Making one takes about three seconds on a busy Windows machine.
    let busy = if cfg!(windows) { 8 } else { 16 };
    for index in 0..busy {
        active_worktree(&root, &format!("busy-{index}"));
    }
    finished_worktree(&root, "slow");
    // Git runs this in a shell and appends arguments, which the last command takes.
    git(&root, &["config", "core.fsmonitor", "sleep 30; :"]);
    git(&root, &["config", "core.fsmonitorHookVersion", "2"]);
    let limit = storage_scan_limit();
    let start = Instant::now();
    let response = server.request(
        "storage.inspect",
        &["storage.time_limit.v1", "storage.partial_build_output.v1"],
        json!({ "schemaVersion": 1, "partialBuildOutput": true, "timeLimitMs": limit.as_millis() as u64 }),
    );
    assert!(start.elapsed() < limit + Duration::from_secs(4));
    let storage = &response["result"]["repositories"][0]["storage"];
    let entries = storage["checkouts"].as_array().unwrap();
    assert_eq!(entries.len(), busy + 1, "{storage}");
    for entry in &entries[1..] {
        assert_eq!(entry["reclaim"]["hold"], "in_use");
        assert!(entry["reclaim"].get("heldBy").is_none());
    }
    assert_eq!(storage["unmeasured"][0]["branch"], "slow");
}

#[test]
fn reclaim_only_keeps_a_finished_worktree_when_its_merge_check_runs_out_of_time() {
    use std::time::{Duration, Instant};
    let server = StorageServer::start();
    let repo = repository();
    let root = dunce::canonicalize(repo.path()).unwrap();
    server.register_project("app", "app", &root);
    git(&root, &["branch", "-M", "main"]);
    fs::write(root.join(".gitattributes"), "README.md merge=slow\n").unwrap();
    git(&root, &["add", ".gitattributes"]);
    git(&root, &["commit", "-m", "select merge driver"]);
    let finished = finished_worktree(&root, "finished");
    for (path, text) in [(&root, "main"), (&finished, "finished")] {
        fs::write(path.join("README.md"), text).unwrap();
        git(path, &["commit", "-am", text]);
    }
    // Force the label pass to outlast the scan without slowing status or listing.
    git(&root, &["config", "merge.slow.driver", "sleep 30"]);
    let limit = storage_scan_limit();
    let start = Instant::now();
    let result = server.request(
        "storage.inspect",
        &["storage.reclaim_only.v1", "storage.time_limit.v1"],
        json!({ "schemaVersion": 1, "reclaimOnly": true, "timeLimitMs": limit.as_millis() as u64 }),
    );
    assert_eq!(result["kind"], BACKEND_RESPONSE_KIND, "{result}");
    assert!(start.elapsed() < limit + Duration::from_secs(4));
    let storage = &result["result"]["repositories"][0]["storage"];
    let entry = &storage["checkouts"][1];
    assert_eq!(entry["branch"], "finished", "{storage}");
    assert_eq!(entry["reclaim"]["hold"], Value::Null);
    assert_eq!(entry["reclaim"].get("sizeBytes"), Some(&Value::Null));
    assert_eq!(entry["reclaimReason"], Value::Null);
    assert_eq!(entry["buildOutputIncomplete"], true);
    assert_eq!(storage["unmeasured"], Value::Null);
}

#[test]
fn conversation_storage_reads_cached_and_measures_under_disposable_home_only() {
    let server = StorageServer::start_with_seed(|store, root| {
        Box::pin(async move {
            let alpha_dir = root.join("proj-alpha");
            fs::create_dir_all(&alpha_dir).unwrap();
            let alpha = dunce::canonicalize(&alpha_dir).unwrap();
            let project = ProjectIdV1::new("alpha").unwrap();
            let workspace = WorkspaceIdV1::new("ws-alpha").unwrap();
            let agent = AgentIdV1::new("agent-alpha-old").unwrap();
            store
                .upsert_project(&ProjectRecordV1 {
                    project_id: project.clone(),
                    root_path: alpha.to_string_lossy().into_owned(),
                    display_name: "alpha".into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
            store
                .upsert_workspace(&WorkspaceRecordV1 {
                    workspace_id: workspace.clone(),
                    project_id: project,
                    root_path: alpha.to_string_lossy().into_owned(),
                    base_commit_sha: None,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
            store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: agent.clone(),
                    workspace_id: workspace,
                    provider_id: ProviderIdV1::new("claude").unwrap(),
                    display_name: "agent-alpha-old".into(),
                    created_at_ms: 10,
                    updated_at_ms: 10,
                })
                .await
                .unwrap();
            store
                .upsert_session_binding(&SessionBindingRecordV1 {
                    agent_id: agent,
                    runtime_kind_id: RuntimeKindIdV1::new("hmux").unwrap(),
                    session_id: "session-agent-alpha-old".into(),
                    provider_conversation_id: Some("old-conv".into()),
                    credential_reference_id: None,
                    binding_generation: 1,
                    bound_at_ms: 10,
                })
                .await
                .unwrap();
        })
    });
    let alpha = dunce::canonicalize(server.root.path().join("proj-alpha")).unwrap();
    server.register_project("alpha", "Alpha", &alpha);
    let alpha_key = dure_provider_profile::transcript::claude_project_key(alpha.to_str().unwrap());
    fs::create_dir_all(server.person_home.join(".claude/projects")).unwrap();
    fs::write(
        server.person_home.join(".claude/settings.json"),
        r#"{"cleanupPeriodDays": 21}"#,
    )
    .unwrap();
    let old_file = server
        .person_home
        .join(format!(".claude/projects/{alpha_key}/old-conv.jsonl"));
    fs::create_dir_all(old_file.parent().unwrap()).unwrap();
    fs::write(&old_file, vec![b'a'; 16_384]).unwrap();
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mtime = std::time::UNIX_EPOCH
        + std::time::Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
    fs::OpenOptions::new()
        .write(true)
        .open(&old_file)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(mtime))
        .unwrap();

    // Cached before first measure: returns live retention, null snapshot, no walk.
    let before = server.inspect_conversations(json!({ "schemaVersion": 1, "mode": "cached" }));
    assert_eq!(before["kind"], BACKEND_RESPONSE_KIND, "{before}");
    assert_eq!(before["result"]["oldCutoffDays"], 14);
    assert_eq!(
        before["result"]["retention"]["claude"]["cleanupPeriodDays"],
        21
    );
    assert_eq!(before["result"]["retention"]["claude"]["isDefault"], false);
    assert_eq!(before["result"]["snapshot"], Value::Null);

    // Measure once: returns sizes and persists snapshot.
    let measured = server.inspect_conversations(
        json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 30_000 }),
    );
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
    let cached = server.inspect_conversations(json!({ "schemaVersion": 1, "mode": "cached" }));
    assert_eq!(cached["result"]["snapshot"]["measuredAtMs"], measured_at);
    assert_eq!(cached["result"]["snapshot"]["fileCount"], 1);

    // Unknown projectId is rejected cleanly.
    let unknown = server.inspect_conversations(
        json!({ "schemaVersion": 1, "mode": "cached", "projectId": "no-such-project" }),
    );
    assert_eq!(unknown["error"]["code"], "backend_project_not_found");

    // Zero time limit stops early without failing the request, and keeps an
    // existing complete cached snapshot rather than replacing it with a partial one.
    let cut = server
        .inspect_conversations(json!({ "schemaVersion": 1, "mode": "measure", "timeLimitMs": 0 }));
    assert_eq!(cut["kind"], BACKEND_RESPONSE_KIND, "{cut}");
    assert_eq!(cut["result"]["snapshot"]["stoppedEarly"], true);
    let kept = server.inspect_conversations(json!({ "schemaVersion": 1, "mode": "cached" }));
    assert_eq!(kept["result"]["snapshot"]["stoppedEarly"], false);
    assert_eq!(kept["result"]["snapshot"]["measuredAtMs"], measured_at);
    assert_eq!(kept["result"]["snapshot"]["fileCount"], 1);
}

#[test]
fn storage_reclaim_keeps_ignored_files_unless_include_ignored_is_requested() {
    let server = StorageServer::start();
    let repository = repository();
    let repository_root = dunce::canonicalize(repository.path()).unwrap();
    fs::write(
        repository_root.join(".gitignore"),
        ".env\n.env.local\noutput/\n",
    )
    .unwrap();
    git(&repository_root, &["add", ".gitignore"]);
    git(&repository_root, &["commit", "-m", "ignore local files"]);
    server.register_project("app", "app", &repository_root);
    let worktree = finished_worktree(&repository_root, "has-env");
    fs::write(worktree.join(".env"), "TOKEN=secret\n").unwrap();
    fs::create_dir_all(worktree.join("output")).unwrap();
    fs::write(worktree.join("output/report.txt"), "kept\n").unwrap();

    let inspected = server.storage("storage.inspect", json!({ "schemaVersion": 1 }));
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
    let kept = server.storage(
        "storage.reclaim",
        json!({ "schemaVersion": 1, "projectId": "app", "instances": [instance.clone()] }),
    );
    assert_eq!(kept["result"]["outcomes"][0]["outcome"], "kept", "{kept}");
    assert_eq!(kept["result"]["outcomes"][0]["hold"], "ignored_files");
    assert!(worktree.join(".env").exists());

    // A second ignored file appearing after inspection invalidates the shown digest.
    fs::write(worktree.join(".env.local"), "SECOND=1\n").unwrap();
    let stale = server.storage(
        "storage.reclaim",
        json!({
            "schemaVersion": 1,
            "projectId": "app",
            "instances": [instance.clone()],
            "includeIgnored": [digest],
        }),
    );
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
    let removed = server.storage(
        "storage.reclaim",
        json!({
            "schemaVersion": 1,
            "projectId": "app",
            "instances": [instance],
            "includeIgnored": [updated_digest],
        }),
    );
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

#[test]
fn storage_reclaim_binds_ignored_digest_per_worktree_in_one_request() {
    let server = StorageServer::start();
    let repository = repository();
    let repository_root = dunce::canonicalize(repository.path()).unwrap();
    fs::write(repository_root.join(".gitignore"), ".env\noutput/\n").unwrap();
    git(&repository_root, &["add", ".gitignore"]);
    git(&repository_root, &["commit", "-m", "ignore local files"]);
    server.register_project("app", "app", &repository_root);

    // 1. Scan shows A with `.env`, and B with `.env` and `output/`.
    let worktree_a = finished_worktree(&repository_root, "wt-a");
    fs::write(worktree_a.join(".env"), "A=1\n").unwrap();
    let worktree_b = finished_worktree(&repository_root, "wt-b");
    fs::write(worktree_b.join(".env"), "B=1\n").unwrap();
    fs::create_dir_all(worktree_b.join("output")).unwrap();
    fs::write(worktree_b.join("output/report.txt"), "b\n").unwrap();

    let inspected = server.storage("storage.inspect", json!({ "schemaVersion": 1 }));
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
    let response = server.storage(
        "storage.reclaim",
        json!({
            "schemaVersion": 1,
            "projectId": "app",
            "instances": [instance_a, instance_b],
            "includeIgnored": [digest_a, digest_b],
        }),
    );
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
