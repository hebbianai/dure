use super::*;
use std::fs;
use std::time::Duration;
use tempfile::TempDir;

#[tokio::test]
async fn independent_backend_scopes_do_not_share_provider_resource_names() {
    let first = Fixture::new(&success_script(), "true");
    let second = Fixture::new(&success_script(), "true");
    let a = first.call(first.create_request("task-42")).unwrap();
    let b = second.call(second.create_request("task-42")).unwrap();
    assert_ne!(a["environment"]["id"], b["environment"]["id"]);
    first
        .settled(a["environment"]["id"].as_str().unwrap())
        .await;
    second
        .settled(b["environment"]["id"].as_str().unwrap())
        .await;
}

#[cfg(unix)]
#[tokio::test]
async fn provider_child_inherits_the_operation_directory_capability() {
    let fixture = Fixture::new("true", "true");
    let script = format!(
        r#"python3 - <<'PY'
import os
target = os.stat(".")
found = False
# The child keeps the backend's descriptor number, which a busy test
# process can put past any fixed range.
for fd in map(int, os.listdir("/dev/fd")):
    if fd < 3:
        continue
    try:
        stat = os.fstat(fd)
        found = found or (stat.st_dev, stat.st_ino) == (target.st_dev, target.st_ino)
    except OSError:
        pass
assert found, "provider lost the operation lock at exec"
PY
status=$?
if [ "$status" != 0 ]; then exit "$status"; fi
{}"#,
        success_script()
    );
    fs::write(fixture.project.path().join("create.sh"), script).unwrap();
    let started = fixture
        .call(fixture.create_request("inherit-lock"))
        .unwrap();
    let record = fixture
        .settled(started["environment"]["id"].as_str().unwrap())
        .await;
    assert_eq!(record["status"], "running", "{record}");
}

#[tokio::test]
async fn captured_cleanup_survives_source_project_removal() {
    let fixture = Fixture::new("true", "true");
    fs::write(
        fixture.project.path().join("create.sh"),
        format!("touch owned-resource\n{}", success_script()),
    )
    .unwrap();
    fs::write(
        fixture.project.path().join("destroy.sh"),
        "rm -f owned-resource",
    )
    .unwrap();
    let started = fixture
        .call(fixture.create_request("source-removed"))
        .unwrap();
    let id = started["environment"]["id"].as_str().unwrap();
    let running = fixture.settled(id).await;
    let marker = Store::open(fixture.root.path())
        .unwrap()
        .workdir(id)
        .unwrap()
        .join("owned-resource");
    assert!(marker.exists());
    fs::remove_dir_all(fixture.project.path()).unwrap();
    fixture.transition(&running, "destroy", "cleanup").unwrap();
    assert_eq!(fixture.settled(id).await["status"], "destroyed");
    assert!(!marker.exists());
}

struct Fixture {
    root: TempDir,
    project: TempDir,
}

impl Fixture {
    fn new(create: &str, destroy: &str) -> Self {
        let fixture = Self {
            root: tempfile::tempdir().unwrap(),
            project: tempfile::tempdir().unwrap(),
        };
        fs::write(
            fixture.project.path().join("create.sh"),
            format!("cd \"$DURE_PROJECT_PATH\"\n{create}"),
        )
        .unwrap();
        fs::write(
            fixture.project.path().join("destroy.sh"),
            format!("cd \"$DURE_PROJECT_PATH\"\n{destroy}"),
        )
        .unwrap();
        fs::write(
            fixture.project.path().join("suspend.sh"),
            "cd \"$DURE_PROJECT_PATH\"\ntouch suspended",
        )
        .unwrap();
        fs::write(fixture.project.path().join("resume.sh"), success_script()).unwrap();
        fs::write(fixture.project.path().join(recipe::MANIFEST), json!({
            "schemaVersion": 1,
            "environments": [{"id":"test","name":"Test","create":"create.sh","destroy":"destroy.sh",
                "suspend":"suspend.sh","resume":"resume.sh"}],
        }).to_string()).unwrap();
        fixture
    }

    /// The project as a caller of the recipes names it.
    fn project_root(&self) -> std::path::PathBuf {
        recipe::project_root(self.project.path().to_str().unwrap()).unwrap()
    }

    fn call(&self, mut body: Value) -> Result<Value, &'static str> {
        body["schemaVersion"] = json!(1);
        dispatch(
            self.root.path(),
            &self.root.path().to_string_lossy(),
            "generation-a",
            &body,
        )
        .map_err(|error| error.code)
    }

    fn create_request(&self, key: &str) -> Value {
        let recipes = self
            .call(json!({"action":"recipes","projectPath":self.project.path()}))
            .unwrap();
        json!({"action":"create","projectPath":self.project.path(),"recipeId":"test",
            "recipeDigest":recipes["recipes"][0]["digest"],"name":"Workspace","idempotencyKey":key})
    }

    async fn settled(&self, id: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let list = self.call(json!({"action":"list"})).unwrap();
                let record = list["environments"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|record| record["id"] == id)
                    .unwrap()
                    .clone();
                if !["creating", "suspending", "resuming", "destroying"]
                    .contains(&record["status"].as_str().unwrap())
                {
                    return record;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }

    async fn call_when_available(&self, body: Value) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match self.call(body.clone()) {
                    Ok(result) => return result,
                    Err("environment_busy") => tokio::time::sleep(Duration::from_millis(10)).await,
                    Err(error) => panic!("admit fixture request: {error}"),
                }
            }
        })
        .await
        .unwrap()
    }

    fn transition(
        &self,
        record: &Value,
        operation: &str,
        key: &str,
    ) -> Result<Value, &'static str> {
        self.call(
            json!({"action":"transition","id":record["id"],"expectedRevision":record["revision"],
            "operation":operation,"idempotencyKey":key}),
        )
    }
}

fn result() -> Value {
    json!({"schemaVersion":1,"resourceId":"test-resource",
        "connection":{"host":"127.0.0.1","port":2222,"user":"developer","projectRoot":"/workspace"},
        "userData":{"providerToken":"private-test-value"}})
}

fn success_script() -> String {
    format!("printf '%s\\n' '{}'", result())
}

#[tokio::test]
async fn lifecycle_is_durable_idempotent_and_keeps_the_captured_cleanup() {
    let create = format!(
        "echo created >> calls\ntouch resource\n{}",
        success_script()
    );
    let fixture = Fixture::new(&create, "rm -f resource");
    let request = fixture.create_request("first");
    let started = fixture.call(request.clone()).unwrap();
    let id = started["environment"]["id"].as_str().unwrap();
    // The acknowledgement already has a durable pending record.
    let store = Store::open(fixture.root.path()).unwrap();
    assert_eq!(store.read(id).unwrap().unwrap().status, Status::Creating);
    assert!(fixture.call(request.clone()).is_ok());
    let running = fixture.settled(id).await;
    assert_eq!(running["status"], "running");
    assert!(!running.to_string().contains("private-test-value"));
    assert!(fixture.call(request).is_ok());
    assert_eq!(
        fs::read_to_string(fixture.project.path().join("calls")).unwrap(),
        "created\n"
    );

    assert_eq!(
        fixture.transition(&started["environment"], "suspend", "stale"),
        Err("environment_revision_changed")
    );
    fixture.transition(&running, "suspend", "sleep").unwrap();
    let suspended = fixture.settled(id).await;
    assert_eq!(suspended["status"], "suspended");
    assert!(fixture.project.path().join("suspended").exists());
    fixture.transition(&suspended, "resume", "wake").unwrap();
    let resumed = fixture.settled(id).await;
    assert_eq!(resumed["status"], "running");

    // Later edits to the repository must not replace the captured destructor.
    fs::write(fixture.project.path().join("destroy.sh"), "exit 99").unwrap();
    fixture.transition(&resumed, "destroy", "delete").unwrap();
    let destroyed = fixture.settled(id).await;
    assert_eq!(destroyed["status"], "destroyed");
    assert!(!fixture.project.path().join("resource").exists());
    assert!(fixture.transition(&resumed, "destroy", "delete").is_ok());
}

#[tokio::test]
async fn malformed_create_compensates_using_preallocated_id() {
    let fixture = Fixture::new(
        "touch \"$DURE_ENVIRONMENT_ID\"\nprintf 'not json'",
        "rm -f \"$DURE_ENVIRONMENT_ID\"",
    );
    let created = fixture.call(fixture.create_request("malformed")).unwrap();
    let id = created["environment"]["id"].as_str().unwrap();
    let final_record = fixture.settled(id).await;
    assert_eq!(final_record["status"], "destroyed");
    assert_eq!(final_record["error"], "environment_result_invalid");
    assert!(!fixture.project.path().join(id).exists());
}

#[tokio::test]
async fn failed_cleanup_is_retained_and_can_be_retried() {
    let fixture = Fixture::new(
        "touch resource; exit 8",
        "if [ ! -f retry ]; then touch retry; exit 9; fi; rm -f resource",
    );
    let created = fixture.call(fixture.create_request("cleanup")).unwrap();
    let id = created["environment"]["id"].as_str().unwrap();
    let failed = fixture.settled(id).await;
    assert_eq!(failed["status"], "cleanup_failed");
    assert!(fixture.project.path().join("resource").exists());
    fixture.transition(&failed, "destroy", "retry").unwrap();
    assert_eq!(fixture.settled(id).await["status"], "destroyed");
    assert!(!fixture.project.path().join("resource").exists());
}

#[tokio::test]
async fn changed_recipe_or_conflicting_request_never_provisions() {
    let fixture = Fixture::new(&success_script(), "true");
    let request = fixture.create_request("fenced");
    fs::write(fixture.project.path().join("create.sh"), "touch unintended").unwrap();
    assert_eq!(fixture.call(request), Err("environment_recipe_changed"));
    assert!(!fixture.project.path().join("unintended").exists());
    fs::write(fixture.project.path().join("create.sh"), success_script()).unwrap();
    let mut request = fixture.create_request("fenced");
    let started = fixture.call_when_available(request.clone()).await;
    request["name"] = json!("Other");
    assert_eq!(
        fixture.call(request),
        Err("environment_idempotency_conflict")
    );
    fixture
        .settled(started["environment"]["id"].as_str().unwrap())
        .await;
}

#[tokio::test]
async fn lock_prevents_recovery_of_live_operations_and_released_lock_recovers() {
    let fixture = Fixture::new(&success_script(), "true");
    let created = fixture.call(fixture.create_request("restart")).unwrap();
    let id = created["environment"]["id"].as_str().unwrap();
    fixture.settled(id).await;
    let store = Store::open(fixture.root.path()).unwrap();
    let lock = store.lock(id).unwrap();
    let mut record = store.read(id).unwrap().unwrap();
    record.status = Status::Destroying;
    store.write(&record).unwrap();
    assert_eq!(
        fixture.call(json!({"action":"list"})).unwrap()["environments"][0]["status"],
        "destroying"
    );
    assert_eq!(
        fixture.transition(&projection(&record), "destroy", "blocked"),
        Err("environment_busy")
    );
    drop(lock);
    // Recovery waits for the OS to report the release, as a later backend would.
    let recovered = fixture.settled(id).await;
    assert_eq!(recovered["status"], "cleanup_failed");
    assert_eq!(recovered["error"], "environment_operation_interrupted");
    fixture.transition(&recovered, "destroy", "retry").unwrap();
    assert_eq!(fixture.settled(id).await["status"], "destroyed");
}

#[test]
fn invalid_connections_and_escaping_scripts_are_rejected() {
    for (field, invalid) in [
        ("host", json!("-oProxyCommand=bad")),
        ("port", json!(0)),
        ("user", json!("bad user")),
        ("projectRoot", json!("relative")),
    ] {
        let mut value = result();
        value["connection"][field] = invalid;
        assert!(process::parse_result(value.to_string().as_bytes()).is_err());
    }
    #[cfg(unix)]
    {
        let fixture = Fixture::new("true", "true");
        let external = tempfile::NamedTempFile::new().unwrap();
        fs::remove_file(fixture.project.path().join("create.sh")).unwrap();
        std::os::unix::fs::symlink(external.path(), fixture.project.path().join("create.sh"))
            .unwrap();
        assert_eq!(
            recipe::catalog(&fixture.project_root()).unwrap_err(),
            recipe::RecipeError::recipe_field(
                "environment_script_outside_project",
                Some("test".into()),
                "environments.test.create",
            )
        );
    }
}

#[test]
fn duplicate_manifest_and_script_keys_are_rejected_without_echoing_values() {
    let fixture = Fixture::new("true", "true");
    for source in [
        r#"{"schemaVersion":2,"schemaVersion":1,"environments":[]}"#,
        r#"{"schemaVersion":1,"environments":[{"id":"test","name":"Test","create":"private.sh","create":"create.sh","destroy":"destroy.sh"}]}"#,
    ] {
        fs::write(fixture.project.path().join(recipe::MANIFEST), source).unwrap();
        assert_eq!(
            recipe::catalog(&fixture.project_root()).unwrap_err(),
            recipe::RecipeError::code("environment_recipe_invalid")
        );
    }
}

#[test]
fn recipe_validation_names_the_refused_recipe_and_field_without_leaking_values() {
    let fixture = Fixture::new("true", "true");
    let manifest_path = fixture.project.path().join(recipe::MANIFEST);

    // Bad schemaVersion names schemaVersion.
    fs::write(
        &manifest_path,
        json!({ "schemaVersion": 2, "environments": [] }).to_string(),
    )
    .unwrap();
    assert_eq!(
        recipe::catalog(&fixture.project_root()).unwrap_err(),
        recipe::RecipeError::field("environment_recipe_invalid", "schemaVersion")
    );

    // Suspend without resume names the missing field and recipe id.
    fs::write(
        &manifest_path,
        json!({
            "schemaVersion": 1,
            "environments": [{
                "id": "gpu-box",
                "name": "GPU Box",
                "create": "create.sh",
                "destroy": "destroy.sh",
                "suspend": "suspend.sh",
            }],
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        recipe::catalog(&fixture.project_root()).unwrap_err(),
        recipe::RecipeError::recipe_field(
            "environment_recipe_invalid",
            Some("gpu-box".into()),
            "environments.gpu-box.resume",
        )
    );

    // Missing script names the script field, never its secret-bearing path value.
    fs::write(
        &manifest_path,
        json!({
            "schemaVersion": 1,
            "environments": [{
                "id": "ssh-host",
                "name": "SSH Host",
                "create": "secret-token-value.sh",
                "destroy": "destroy.sh",
            }],
        })
        .to_string(),
    )
    .unwrap();
    let error = recipe::catalog(&fixture.project_root()).unwrap_err();
    assert_eq!(
        error,
        recipe::RecipeError::recipe_field(
            "environment_script_unavailable",
            Some("ssh-host".into()),
            "environments.ssh-host.create",
        )
    );
    let dispatched = dispatch_error(error);
    assert!(!format!("{dispatched:?}").contains("secret-token-value"));
}

#[cfg(unix)]
#[tokio::test]
async fn invalid_store_cannot_run_a_script() {
    let fixture = Fixture::new("touch unintended", "true");
    // Acquire the reviewed digest before replacing the service's data directory.
    let request = fixture.create_request("storage");
    let directory = fixture.root.path().join("workspace-environments");
    fs::remove_dir(&directory).unwrap();
    std::os::unix::fs::symlink(fixture.project.path(), directory).unwrap();
    assert_eq!(fixture.call(request), Err("environment_store_invalid"));
    assert!(!fixture.project.path().join("unintended").exists());
}

#[cfg(unix)]
#[test]
fn released_lock_is_not_extended_by_a_child_forked_before_exec() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).unwrap();
    let lock = store.lock("catalog").unwrap();
    // Any backend thread can fork while the lock is held. Until it execs, the
    // child shares the lock's open file description.
    // SAFETY: The child uses only async-signal-safe operations until _exit.
    let child = unsafe { libc::fork() };
    assert!(child >= 0);
    if child == 0 {
        // SAFETY: Both calls are async-signal-safe and the child never returns.
        unsafe {
            libc::sleep(30);
            libc::_exit(0);
        }
    }
    drop(lock);
    let relocked = store.lock("catalog").map(drop);
    // SAFETY: This positive PID is our unreaped child and waitpid accepts a null status.
    unsafe {
        libc::kill(child, libc::SIGKILL);
        libc::waitpid(child, std::ptr::null_mut(), 0);
    }
    assert_eq!(relocked, Ok(()));
}

#[test]
fn missing_git_refuses_create_before_recording_or_running_cleanup() {
    let fixture = Fixture::new("touch created", "touch destroyed");
    let mut body = fixture.create_request("no-shell");
    body["schemaVersion"] = json!(1);
    let root = fixture.root.path();
    let error = dispatch_with_shell(root, "scope", "generation", &body, |_| None).unwrap_err();
    assert_eq!(error.code, "environment_git_for_windows_missing");
    assert!(Store::open(root).unwrap().list().unwrap().is_empty());
}

#[cfg(windows)]
#[tokio::test]
async fn git_bash_limits_provider_output_and_keeps_diagnostics_private() {
    for (script, error) in [
        ("printf secret >&2; exit 27", "environment_create_exit_27"),
        ("yes secret", "environment_create_output_limit"),
    ] {
        let fixture = Fixture::new(script, "true");
        let started = fixture.call(fixture.create_request("limited")).unwrap();
        let record = fixture
            .settled(started["environment"]["id"].as_str().unwrap())
            .await;
        assert_eq!(record["error"], error);
        assert!(!record.to_string().contains("secret"));
    }
}

#[cfg(windows)]
#[tokio::test]
async fn operation_stays_locked_while_git_bash_runs() {
    let script = format!(
        "touch ready\nfor i in {{1..80}}; do test -f finish && break; sleep 0.1; done\n{}",
        success_script()
    );
    let fixture = Fixture::new(&script, "true");
    let started = fixture.call(fixture.create_request("locked")).unwrap();
    let id = started["environment"]["id"].as_str().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fixture.project.path().join("ready").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let store = Store::open(fixture.root.path()).unwrap();
    assert_eq!(store.lock(id).err(), Some("environment_busy"));
    fs::write(fixture.project.path().join("finish"), "").unwrap();
    assert_eq!(fixture.settled(id).await["status"], "running");
    assert!(store.lock(id).is_ok());
}
