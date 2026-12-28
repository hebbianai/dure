use super::*;
use crate::agent_start_queue::{self, CAPABILITY};
use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, ProviderIdV1, ProviderLaunchDefaultV1,
    ProviderLaunchDefaultsPutRequestV1, ProviderLaunchPermissionModeV1,
};
use hmux_local_platform::processor_load::{MemoryPressure, ProcessorLoad};

fn queue_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
    required_capabilities: Vec<String>,
) -> BackendRequest {
    BackendRequest {
        schema_version: 1,
        api_version: BACKEND_PROTOCOL_API.into(),
        kind: BACKEND_REQUEST_KIND.into(),
        request_id: "req-queue-test".into(),
        operation: operation.into(),
        expected: ExpectedBackend {
            scope_id: None,
            backend_id: state.descriptor.backend_id.clone(),
            generation: state.descriptor.generation.clone(),
            protocol: ExpectedProtocol {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 0 },
            },
            required_capabilities,
        },
        body,
        connection: None,
        input_origin: None,
    }
}

async fn call(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    agent_start_queue::invoke(state, &authority, operation, &[CAPABILITY.into()], &body).await
}

fn start_body(key: &str, provider: &str, note: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "idempotencyKey": key,
        "note": note,
        "place": { "kind": "no_project" },
        "providerId": provider,
    })
}

fn write_claude_default_limit(home: &Path, now_secs: i64, used_percent: f64, resets_at_secs: i64) {
    fs::write(
        home.join("claude-usage-snapshots.json"),
        json!({
            "schemaVersion": 1,
            "snapshots": [{
                "credentialId": "default",
                "capturedAt": now_secs - 10,
                "attemptedAt": now_secs - 10,
                "error": null,
                "windows": [{
                    "id": "five_hour",
                    "kind": "five_hour",
                    "usedPercent": used_percent,
                    "resetsAt": resets_at_secs
                }]
            }]
        })
        .to_string(),
    )
    .unwrap();
}

async fn queue_backend(
    outcomes: Vec<LaunchOutcome>,
) -> (TempDir, ServiceState, FakeLauncher, FakePromptDeliverer) {
    let (root, mut state, launcher, deliverer) = new_agent_tests::backend_launching(outcomes).await;
    // Pin calm processor load and memory pressure so host state never makes tests flaky.
    state.start_queue.set_load_override(Some(ProcessorLoad {
        one_minute: Some(1.0),
        logical_cores: Some(8),
    }));
    state.start_queue.set_memory_override(Some(MemoryPressure {
        compressed_bytes: Some(8 * 1024 * 1024 * 1024),
        physical_memory_bytes: Some(48 * 1024 * 1024 * 1024),
        linux_full_avg10: None,
    }));
    // Clear any leftover system usage files by pointing credential profiles at the temp root.
    state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::new(
            root.path().to_path_buf(),
            state.store.clone(),
        ),
    );
    (root, state, launcher, deliverer)
}

#[tokio::test]
async fn queued_starts_wait_for_computer_room_and_prevent_terminal_stampede() {
    let (_root, state, launcher, _) =
        queue_backend(vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed]).await;
    // Cap working agents at 1 and simulate 1 busy terminal agent.
    let limit = call(
        &state,
        agent_start_queue::LIMIT_SET_OPERATION,
        json!({ "schemaVersion": 1, "maxWorking": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(limit["room"]["maxWorking"], 1);
    assert_eq!(limit["room"]["configuredMaxWorking"], 1);

    let busy = AgentIdV1::new("agent-busy-1").unwrap();
    state
        .start_queue
        .set_working_terminals_for_test([busy].into());

    let first = call(
        &state,
        agent_start_queue::ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-key-1",
            "start": start_body("q-key-1", "codex", "First task"),
        }),
    )
    .await
    .unwrap();
    assert_eq!(first["item"]["position"], 1);
    assert_eq!(first["item"]["waitReason"]["kind"], "computer_busy");
    assert_eq!(first["item"]["canStartNow"], true);

    let second = call(
        &state,
        agent_start_queue::ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-key-2",
            "start": start_body("q-key-2", "codex", "Second task"),
        }),
    )
    .await
    .unwrap();
    assert_eq!(second["item"]["position"], 2);
    let second_id = second["item"]["queueId"].as_str().unwrap().to_owned();

    // Tick while full starts nothing.
    let now = now_ms().unwrap();
    agent_start_queue::tick(&state, now).await.unwrap();
    assert_eq!(launcher.requests().len(), 0);

    // Move second item up ahead of first.
    let reordered = call(
        &state,
        agent_start_queue::REORDER_OPERATION,
        json!({ "schemaVersion": 1, "queueId": second_id, "move": "up" }),
    )
    .await
    .unwrap();
    assert_eq!(reordered["position"], 1);
    assert_eq!(reordered["items"][0]["queueId"], second_id);

    // Critical Hmux processor load (>2 waiting per core) holds starts even with 0 working agents.
    state
        .start_queue
        .set_working_terminals_for_test(BTreeSet::new());
    state.start_queue.set_load_override(Some(ProcessorLoad {
        one_minute: Some(17.0),
        logical_cores: Some(8),
    }));
    agent_start_queue::tick(&state, now + 1000).await.unwrap();
    assert_eq!(launcher.requests().len(), 0);
    let listed = call(
        &state,
        agent_start_queue::LIST_OPERATION,
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(listed["room"]["loadLevel"], "critical");
    assert_eq!(listed["items"][0]["waitReason"]["loadCritical"], true);

    // High macOS compressor share (>=45% of RAM) also holds starts even under calm CPU load.
    state.start_queue.set_load_override(Some(ProcessorLoad {
        one_minute: Some(1.0),
        logical_cores: Some(8),
    }));
    state.start_queue.set_memory_override(Some(MemoryPressure {
        compressed_bytes: Some(24 * 1024 * 1024 * 1024),
        physical_memory_bytes: Some(48 * 1024 * 1024 * 1024),
        linux_full_avg10: None,
    }));
    agent_start_queue::tick(&state, now + 1500).await.unwrap();
    assert_eq!(launcher.requests().len(), 0);
    let mem_listed = call(
        &state,
        agent_start_queue::LIST_OPERATION,
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(mem_listed["room"]["memoryLevel"], "critical");
    assert_eq!(mem_listed["items"][0]["waitReason"]["memoryCritical"], true);

    // Normal load + normal memory + room for 1 starts only the front item (moved up), AND a
    // second immediate tick before the next HostPass does NOT stampede past maxWorking=1.
    state.start_queue.set_memory_override(Some(MemoryPressure {
        compressed_bytes: Some(8 * 1024 * 1024 * 1024),
        physical_memory_bytes: Some(48 * 1024 * 1024 * 1024),
        linux_full_avg10: None,
    }));
    agent_start_queue::tick(&state, now + 2000).await.unwrap();
    agent_start_queue::tick(&state, now + 2100).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let remaining = call(
        &state,
        agent_start_queue::LIST_OPERATION,
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(remaining["items"].as_array().unwrap().len(), 1);
    assert_eq!(remaining["items"][0]["title"], "First task");
    assert_eq!(remaining["room"]["workingAgents"], 1);

    // Reset limit to Auto.
    let reset = call(
        &state,
        agent_start_queue::LIMIT_SET_OPERATION,
        json!({ "schemaVersion": 1, "maxWorking": null }),
    )
    .await
    .unwrap();
    assert!(reset["room"]["configuredMaxWorking"].is_null());
}

#[tokio::test]
async fn limited_claude_item_does_not_block_codex_item_and_disables_start_now() {
    let (root, state, launcher, _) =
        queue_backend(vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed]).await;
    let now_secs = now_ms().unwrap() / 1000;
    let reset_secs = now_secs + 3600;
    write_claude_default_limit(root.path(), now_secs, 100.0, reset_secs);

    let claude = call(
        &state,
        agent_start_queue::ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-claude-limit",
            "start": start_body("q-claude-limit", "claude", "Claude work"),
        }),
    )
    .await
    .unwrap();
    let claude_id = claude["item"]["queueId"].as_str().unwrap().to_owned();
    assert_eq!(claude["item"]["waitReason"]["kind"], "usage_limit");
    assert_eq!(claude["item"]["waitReason"]["providerId"], "claude");
    assert_eq!(
        claude["item"]["waitReason"]["resetsAtMs"],
        reset_secs * 1000
    );
    assert_eq!(claude["item"]["canStartNow"], false);

    // Start now refuses while login is at limit.
    let refused = call(
        &state,
        agent_start_queue::START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": claude_id }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "agent_start_queue_start_blocked");

    // Queue a Codex item behind it; tick skips the Claude-limited item and starts Codex.
    call(
        &state,
        agent_start_queue::ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-codex-ready",
            "start": start_body("q-codex-ready", "codex", "Codex work"),
        }),
    )
    .await
    .unwrap();
    agent_start_queue::tick(&state, now_secs * 1000)
        .await
        .unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let listed = call(
        &state,
        agent_start_queue::LIST_OPERATION,
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["queueId"], claude_id);

    // Once the reset time passes, Claude starts automatically.
    agent_start_queue::tick(&state, (reset_secs + 60) * 1000)
        .await
        .unwrap();
    assert_eq!(launcher.requests().len(), 2);
    let listed = call(
        &state,
        agent_start_queue::LIST_OPERATION,
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(listed["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn start_now_bypasses_computer_room_and_revoked_permissions_or_account_hold_item() {
    let (root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    // Set skip_permissions on codex, enqueue without explicit override (inherited),
    // then tighten settings back to default: item stays in line with permission_removed.
    let codex = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 0,
                idempotency_key: "defaults-skip".into(),
                defaults: [(
                    codex.clone(),
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::BypassApprovals),
                )]
                .into(),
            },
            100,
        )
        .await
        .unwrap();

    call(
        &state,
        agent_start_queue::LIMIT_SET_OPERATION,
        json!({ "schemaVersion": 1, "maxWorking": 1 }),
    )
    .await
    .unwrap();
    state
        .start_queue
        .set_working_terminals_for_test([AgentIdV1::new("agent-busy-2").unwrap()].into());

    let perm_item = call(
        &state,
        agent_start_queue::ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-perm-check",
            "start": start_body("q-perm-check", "codex", "Needs bypass"),
        }),
    )
    .await
    .unwrap();
    let perm_id = perm_item["item"]["queueId"].as_str().unwrap().to_owned();
    assert_eq!(perm_item["item"]["permissionMode"], "bypass_approvals");

    // Tighten defaults back to Default.
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 1,
                idempotency_key: "defaults-tighten".into(),
                defaults: [(
                    codex.clone(),
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::RequireApprovals),
                )]
                .into(),
            },
            200,
        )
        .await
        .unwrap();

    let listed = call(
        &state,
        agent_start_queue::LIST_OPERATION,
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(
        listed["items"][0]["waitReason"]["kind"],
        "permission_removed"
    );
    assert_eq!(listed["items"][0]["canStartNow"], false);

    // Enqueue a fixed-account item for a missing profile -> account_removed.
    let missing_acct = call(
        &state,
        agent_start_queue::ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-missing-acct",
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": "q-missing-acct",
                "note": "Pinned account work",
                "place": { "kind": "no_project" },
                "providerId": "codex",
                "executionProfile": AgentExecutionProfileV1::CredentialReference {
                    reference_id: "work".into(),
                    credential_generation: Some("gen-gone".into()),
                },
                "accountChoice": "fixed",
            },
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        missing_acct["item"]["waitReason"]["kind"],
        "account_removed"
    );
    assert_eq!(missing_acct["item"]["canStartNow"], false);

    // Enqueue a normal item waiting only on computer room, then Start now succeeds!
    let ready_item = call(
        &state,
        agent_start_queue::ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-start-now",
            "start": start_body("q-start-now", "codex", "Start me now"),
        }),
    )
    .await
    .unwrap();
    let ready_id = ready_item["item"]["queueId"].as_str().unwrap().to_owned();
    assert_eq!(ready_item["item"]["waitReason"]["kind"], "computer_busy");
    assert_eq!(ready_item["item"]["canStartNow"], true);

    let started = call(
        &state,
        agent_start_queue::START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": ready_id }),
    )
    .await
    .unwrap();
    assert!(started["started"]["receipt"]["plan"]["agentId"].is_string());
    assert_eq!(launcher.requests().len(), 1);

    // Remove the permission-blocked item.
    let removed = call(
        &state,
        agent_start_queue::REMOVE_OPERATION,
        json!({ "schemaVersion": 1, "queueId": perm_id }),
    )
    .await
    .unwrap();
    assert_eq!(removed["queueId"], perm_id);
    assert!(root.path().exists());
}

#[tokio::test]
async fn failed_launch_stays_in_queue_with_reason_and_get_returns_full_note() {
    let (_root, state, _, _) =
        queue_backend(vec![LaunchOutcome::Fail("provider_launch_failed")]).await;
    let long_note = format!("Audit module: {}", "x".repeat(400));
    let enqueued = call(
        &state,
        agent_start_queue::ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-fail-launch",
            "start": start_body("q-fail-launch", "codex", &long_note),
        }),
    )
    .await
    .unwrap();
    let queue_id = enqueued["item"]["queueId"].as_str().unwrap().to_owned();
    // List projects compact notePreview; get returns the full note.
    assert!(enqueued["item"].get("note").is_none());
    assert!(
        enqueued["item"]["notePreview"]
            .as_str()
            .unwrap()
            .ends_with('…')
    );
    let detail = call(
        &state,
        agent_start_queue::GET_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap();
    assert_eq!(detail["item"]["note"], long_note);

    // Start now fails cleanly instead of deleting the item or returning success.
    let err = call(
        &state,
        agent_start_queue::START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "agent_start_queue_start_blocked");
    let listed = call(
        &state,
        agent_start_queue::LIST_OPERATION,
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["waitReason"]["kind"], "start_blocked");
    assert_eq!(listed["items"][0]["canStartNow"], false);
}

#[tokio::test]
async fn capability_is_required_and_dispatch_routes_queue_operations() {
    let (_root, state, _, _) = queue_backend(vec![]).await;
    let authority = || BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let missing = dispatch_authorized(
        &state,
        authority(),
        &queue_request(
            &state,
            agent_start_queue::LIST_OPERATION,
            json!({ "schemaVersion": 1 }),
            Vec::new(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(missing.code, "backend_capability_required");

    let ok = dispatch_authorized(
        &state,
        authority(),
        &queue_request(
            &state,
            agent_start_queue::LIST_OPERATION,
            json!({ "schemaVersion": 1 }),
            vec![CAPABILITY.into()],
        ),
    )
    .await
    .unwrap();
    assert_eq!(ok["items"].as_array().unwrap().len(), 0);
}
