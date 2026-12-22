use super::*;

const CAPABILITY: &str = "agent_spawn.host_check.v1";

/// Plans a Codex Run with `permission` and asks this host about it.
async fn checked(state: &ServiceState, permission: &str) -> (Value, Value) {
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "host-check-project".into(),
        "Host check fixture".into(),
        repository
            .path()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let preview = preview_agent_spawn(
        state,
        &authority,
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "host-check",
            "projectId": "host-check-project",
            "providerId": "codex",
            "agentName": "worker",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
            "permissionOverride": permission,
        }),
    )
    .await
    .unwrap();
    let operation_id = preview["receipt"]["operationId"].clone();
    let answer = check(state, &operation_id).await.unwrap();
    (operation_id, answer)
}

async fn check(state: &ServiceState, operation_id: &Value) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "host-check", "", Value::Null);
    wire.operation = "agent_spawn.host_check".into();
    wire.expected.required_capabilities = vec![CAPABILITY.into()];
    wire.body = json!({ "schemaVersion": 1, "operationId": operation_id });
    dispatch(state, &wire).await
}

/// The check reads the planned Run by its operation and is advertised; a Run
/// it doesn't know is refused.
#[tokio::test]
async fn the_host_check_answers_for_a_planned_run_over_the_backend_wire() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    assert!(control_plane_capabilities().contains(&CAPABILITY.to_string()));
    // Codex runs without its sandbox here, so whether this host has one
    // doesn't matter.
    let (operation_id, answer) = checked(&state, "bypass_approvals").await;
    assert_eq!(
        answer,
        json!({ "schemaVersion": 1, "operationId": operation_id, "warnings": [] })
    );
    assert_eq!(
        check(&state, &json!("spawn-unknown"))
            .await
            .unwrap_err()
            .code,
        "agent_spawn_request_invalid"
    );
}

/// On Linux with a real Codex on PATH: set `DURE_LIVE_CODEX_SANDBOX` to
/// `available` or `unavailable`, as `codex sandbox -- true` says there.
#[tokio::test]
#[ignore = "requires Linux with Codex installed"]
async fn live_codex_sandbox() {
    let expected = match std::env::var("DURE_LIVE_CODEX_SANDBOX").unwrap().as_str() {
        "available" => json!([]),
        "unavailable" => json!(["codex_sandbox_unavailable"]),
        other => panic!("unknown expectation {other}"),
    };
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (_, answer) = checked(&state, "require_approvals").await;
    assert_eq!(answer["warnings"], expected);
}
