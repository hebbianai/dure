use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;

use serde_json::json;
use tempfile::TempDir;

use super::*;

const NOW: i64 = 1_798_000_000_000;

fn refusal(at: i64) -> Refusal {
    Refusal {
        at,
        release: "0.0.0",
        operation: "start",
        stage: Stage::Plan,
        reason: "agent_spawn_project_not_found".into(),
        asked_by: AskedBy::Unknown,
        link: Some(link("key")),
    }
}

fn write(root: &Path, at: i64) -> Result<(), ControlPlaneError> {
    append(root, at, &refusal(at))
}

/// A backend's folder, and its file of refusals.
fn backend() -> (TempDir, PathBuf) {
    let root = crate::fixture_files::private_root();
    let path = root.path().join(LOGS_DIRECTORY).join(FILE);
    (root, path)
}

fn times(path: &Path) -> Vec<i64> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap()["at"]
                .as_i64()
                .unwrap()
        })
        .collect()
}

#[test]
fn a_line_holds_codes_and_a_link_in_the_owners_own_file() {
    let (root, path) = backend();
    write(root.path(), NOW).unwrap();
    let line: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        line,
        json!({
            "at": NOW, "release": "0.0.0", "operation": "start", "stage": "plan",
            "reason": "agent_spawn_project_not_found", "askedBy": "unknown",
            // `cli/lib/refusal-records.mjs` has to make the same link.
            "link": "aa9332a108bf4a39354a7b6027154eca",
        })
    );
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    #[cfg(windows)]
    dure_private_files::assert_owner_regular_file(&path).unwrap();
}

#[test]
fn a_line_goes_after_thirty_days_and_a_broken_one_at_once() {
    let (root, path) = backend();
    write(root.path(), NOW - KEPT_MS - 1).unwrap();
    write(root.path(), NOW - KEPT_MS).unwrap();
    let mut file = owner_append_file(&path).unwrap();
    file.write_all(b"{\"at\":17").unwrap();
    write(root.path(), NOW).unwrap();
    assert_eq!(times(&path), [NOW - KEPT_MS, NOW]);
    make_room(&path, NOW + KEPT_MS + 1, 0).unwrap();
    assert!(!path.exists());
}

#[test]
fn a_full_file_lets_its_older_half_go() {
    let (root, path) = backend();
    write(root.path(), NOW).unwrap();
    let line = fs::read(&path).unwrap();
    let full = MAX_BYTES / line.len();
    fs::write(&path, line.repeat(full)).unwrap();
    write(root.path(), NOW + 1).unwrap();
    let kept = times(&path);
    assert!(kept.len() > full / 3 && kept.len() <= full / 2 + 1);
    assert_eq!(kept.last(), Some(&(NOW + 1)));
}

#[test]
fn a_reason_is_a_listed_code_and_never_other_text() {
    let named = |code: &str| reason(&BackendDispatchError::from(code));
    assert_eq!(
        named("agent_spawn_project_not_found").as_deref(),
        Some("agent_spawn_project_not_found")
    );
    for listed in [
        "recovering",
        "team_not_hosted",
        "provider_launch_defaults_conflict",
    ] {
        assert_eq!(named(listed).as_deref(), Some(listed));
    }
    for other in [
        "someone",
        "agent_spawn_/home/someone",
        "No such file /home/someone",
    ] {
        assert_eq!(named(other).as_deref(), Some("other"));
    }
    assert_eq!(named("backend_request_deadline_exceeded"), None);
    let preflight = |check| {
        reason(&BackendDispatchError::provider_preflight(
            "agent_spawn_provider_preflight_failed",
            check,
        ))
    };
    assert_eq!(
        preflight("provider_runtime_integration_unavailable").as_deref(),
        Some("provider_runtime_integration_unavailable")
    );
    assert_eq!(
        preflight("model_selection_unsupported").as_deref(),
        Some("model_selection_unsupported")
    );
    assert_eq!(
        preflight("someone").as_deref(),
        Some("agent_spawn_provider_preflight_failed")
    );
}

#[test]
fn who_asked_comes_from_the_key_and_then_from_the_parent() {
    let asked = |operation: &str, body: Value| match AskedStart::of(operation, &body)?.request {
        Request::Key(_, asked_by) => Some(asked_by),
        Request::Planned(_) => None,
    };
    let start = agent_start::OPERATION;
    let new = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let parent = json!({"agentId": "agent-lead"});
    assert_eq!(
        asked(start, json!({"idempotencyKey": new, "parentClaim": parent})),
        Some(AskedBy::Person)
    );
    assert_eq!(
        asked(
            start,
            json!({"idempotencyKey": "run-1", "parentClaim": parent})
        ),
        Some(AskedBy::Agent)
    );
    assert_eq!(
        asked(
            "agent_spawn.preview",
            json!({"idempotencyKey": "run-1", "parent": null})
        ),
        Some(AskedBy::Unknown)
    );
    assert!(AskedStart::of("agent_spawn.status", &json!({"idempotencyKey": new})).is_none());
    assert!(AskedStart::of(start, &json!({})).is_none());
}
