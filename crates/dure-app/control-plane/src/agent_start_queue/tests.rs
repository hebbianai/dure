use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::agent_start_queue;
use crate::host_pass::{
    HostPass,
    tests::{FakeHosts, RECOVERING, working},
};
use crate::provider_credential_profile::{
    NativeProviderCredentialProfileLaunchPreparer, ProviderCredentialLaunchFailureV1,
    ProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileRegistry,
};
use crate::provider_login_observation::{ProviderLoginObservationV1, StoredLoginV1};
use crate::service_fixture::{FakeLauncher, FakePromptDeliverer, LaunchOutcome};
use crate::workflow_tests::new_agent_tests;
use crate::{
    BACKEND_PROTOCOL_API, BACKEND_REQUEST_KIND, BackendDispatchError, BackendRequest,
    BackendRequestAuthority, ExpectedBackend, ExpectedProtocol, ProtocolVersion, ServiceState,
    dispatch_authorized, now_ms, provider_extension,
};
use dure_app::{
    AGENT_SPAWN_PROVIDER_CHOICE_CAPABILITY as PROVIDER_CHOICE_CAPABILITY,
    AGENT_START_QUEUE_CAPABILITY as CAPABILITY,
    AGENT_START_QUEUE_ENQUEUE_OPERATION as ENQUEUE_OPERATION,
    AGENT_START_QUEUE_GET_OPERATION as GET_OPERATION,
    AGENT_START_QUEUE_LIMIT_SET_OPERATION as LIMIT_SET_OPERATION,
    AGENT_START_QUEUE_LIST_OPERATION as LIST_OPERATION,
    AGENT_START_QUEUE_REMOVE_OPERATION as REMOVE_OPERATION,
    AGENT_START_QUEUE_REORDER_OPERATION as REORDER_OPERATION,
    AGENT_START_QUEUE_START_NOW_OPERATION as START_NOW_OPERATION, AgentExecutionProfileV1,
    AgentIdV1, AgentSpawnJournalStore, ProviderIdV1, ProviderLaunchDefaultV1,
    ProviderLaunchDefaultsPutRequestV1, ProviderLaunchPermissionModeV1,
};
use dure_hub_protocol::agent_spawn::{Ask, Failure};
use dure_phone_hub::agent_spawn::AgentSpawnBackend;
use dure_phone_hub::permission::{Asks, PhonePermission};
use hmux_local_platform::processor_load::{MemoryPressure, ProcessorLoad};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Isolates queue tests from host `$PATH` (`program_missing` stays false) and
/// host `$HOME` while keeping native usage-snapshot observation in the temp root.
struct QueueTestLaunchPreparer {
    delegate: NativeProviderCredentialProfileLaunchPreparer,
    /// Whether starts wait for the folder answer in the provider's record.
    reads_trust: bool,
}

impl QueueTestLaunchPreparer {
    fn new(home: &Path, reads_trust: bool) -> Self {
        Self {
            delegate: NativeProviderCredentialProfileLaunchPreparer::new(
                home.to_path_buf(),
                Some(home.to_path_buf()),
            ),
            reads_trust,
        }
    }
}

impl ProviderCredentialProfileLaunchPreparer for QueueTestLaunchPreparer {
    fn workspace_trusted(
        &self,
        provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        workspace: &Path,
    ) -> Result<bool, &'static str> {
        if !self.reads_trust {
            return Err("workspace_trust_unavailable");
        }
        self.delegate
            .workspace_trusted(provider_id, directory, workspace)
    }

    fn takes_folder_trust(&self, provider_id: &ProviderIdV1, directory: Option<&Path>) -> bool {
        self.reads_trust && self.delegate.takes_folder_trust(provider_id, directory)
    }

    fn platform_home(&self) -> Option<&Path> {
        self.delegate.platform_home()
    }

    fn check_links(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Result<(), ProviderCredentialLaunchFailureV1> {
        self.delegate.check_links(provider_id, directory)
    }

    fn prepare(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        ProviderCredentialLaunchFailureV1,
    > {
        self.delegate.prepare(provider_id, directory)
    }

    fn observe_login(
        &self,
        provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        reference_ids: &[String],
        observed_at_ms: i64,
    ) -> ProviderLoginObservationV1 {
        self.delegate
            .observe_login(provider_id, directory, reference_ids, observed_at_ms)
    }

    fn stored_login<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        environment: &'a hmux_client::ProviderStateEnvironment,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = StoredLoginV1> + Send + 'a>> {
        self.delegate.stored_login(provider_id, environment)
    }
}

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

async fn call_with_caps(
    state: &ServiceState,
    operation: &str,
    body: Value,
    required_capabilities: Vec<String>,
) -> Result<Value, BackendDispatchError> {
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let request = queue_request(state, operation, body, required_capabilities);
    agent_start_queue::invoke(state, &authority, &request).await
}

async fn call(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    call_with_caps(state, operation, body, vec![CAPABILITY.into()]).await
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
                "credentialId": null,
                "capturedAt": now_secs - 10,
                "attemptedAt": now_secs - 10,
                "error": null,
                "windows": [{
                    "id": "five_hour",
                    "kind": "fiveHour",
                    "usedPercent": used_percent,
                    "resetsAt": resets_at_secs
                }]
            }]
        })
        .to_string(),
    )
    .unwrap();
}

fn set_computer_load(state: &ServiceState, processor: ProcessorLoad, memory: MemoryPressure) {
    let load = hmux_local_platform::processor_load::ComputerLoad { processor, memory };
    state
        .start_queue
        .tracker
        .set_load_override(Some(dure_app::ObservedComputerLoad {
            logical_cores: load.processor.logical_cores,
            physical_memory_bytes: load.memory.physical_memory_bytes,
            load_level: load.processor.level(),
            memory_level: load.memory.level(),
            is_busy: load.is_busy(),
        }));
}

fn set_load(state: &ServiceState, load: Option<ProcessorLoad>) {
    let processor = load.unwrap_or(ProcessorLoad {
        one_minute: Some(1.0),
        logical_cores: Some(8),
    });
    let memory = state.start_queue.tracker.load_override().map_or(
        MemoryPressure {
            compressed_bytes: Some(8 * 1024 * 1024 * 1024),
            physical_memory_bytes: Some(48 * 1024 * 1024 * 1024),
            linux_full_avg10: None,
        },
        |prev| MemoryPressure {
            compressed_bytes: Some(if prev.memory_level == "critical" {
                24 * 1024 * 1024 * 1024
            } else {
                8 * 1024 * 1024 * 1024
            }),
            physical_memory_bytes: prev.physical_memory_bytes,
            linux_full_avg10: None,
        },
    );
    set_computer_load(state, processor, memory);
}

fn set_memory(state: &ServiceState, memory: Option<MemoryPressure>) {
    let processor = state.start_queue.tracker.load_override().map_or(
        ProcessorLoad {
            one_minute: Some(1.0),
            logical_cores: Some(8),
        },
        |prev| ProcessorLoad {
            one_minute: Some(if prev.load_level == "critical" {
                prev.logical_cores.unwrap_or(8) as f64 * 2.5
            } else {
                1.0
            }),
            logical_cores: prev.logical_cores,
        },
    );
    let memory = memory.unwrap_or(MemoryPressure {
        compressed_bytes: Some(8 * 1024 * 1024 * 1024),
        physical_memory_bytes: Some(48 * 1024 * 1024 * 1024),
        linux_full_avg10: None,
    });
    set_computer_load(state, processor, memory);
}

fn set_working_terminals(state: &ServiceState, agents: BTreeSet<AgentIdV1>) {
    if state.start_queue.tracker.replace_working_terminals(agents) {
        state.start_queue.wake.notify_one();
    }
}

async fn queue_backend(
    outcomes: Vec<LaunchOutcome>,
) -> (TempDir, ServiceState, FakeLauncher, FakePromptDeliverer) {
    let (root, mut state, launcher, deliverer) = new_agent_tests::backend_launching(outcomes).await;
    // Pin calm processor load and memory pressure so host state never makes tests flaky.
    set_load(
        &state,
        Some(ProcessorLoad {
            one_minute: Some(1.0),
            logical_cores: Some(8),
        }),
    );
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(8 * 1024 * 1024 * 1024),
            physical_memory_bytes: Some(48 * 1024 * 1024 * 1024),
            linux_full_avg10: None,
        }),
    );
    // Register codex and claude backed by the fixture executable matching FakeLauncher,
    // and isolate credential/usage observation to the temp root without touching host $PATH.
    let fixture_bin = root.path().join("codex-fixture");
    state.agent_providers = Arc::new(provider_extension::test_bundled_providers_registry(
        &["codex", "claude"],
        fixture_bin.to_str().unwrap(),
    ));
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.path().to_path_buf(),
        state.store.clone(),
        Arc::new(QueueTestLaunchPreparer::new(root.path(), false)),
    ));
    (root, state, launcher, deliverer)
}

fn show_terminal_work(hosts: &mut FakeHosts, name: &str, background_work: bool) {
    let mut runtime = working();
    runtime["terminal_epoch"] = format!("{name}-terminal").into();
    runtime["background_work"] = background_work.into();
    hosts.show(name, runtime);
}

async fn queue_with_eight_terminals(background_work: bool) -> (FakeHosts, FakeLauncher) {
    let (root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    // Keep the fixture's normal memory pressure on 48 GiB of RAM.
    set_load(
        &state,
        Some(ProcessorLoad {
            one_minute: Some(1.0),
            logical_cores: Some(16),
        }),
    );
    let mut hosts = FakeHosts::with_backend(root, state).await;
    for i in 0..8 {
        let name = format!("terminal-{i}");
        hosts.add(&name, RECOVERING).await;
        show_terminal_work(&mut hosts, &name, background_work);
    }
    read_terminals(&hosts.state).await;
    (hosts, launcher)
}

async fn read_terminals(state: &ServiceState) {
    HostPass::default()
        .read(state, &mut [&mut state.start_queue.reader()])
        .await
        .unwrap();
}

async fn enqueue_start(state: &ServiceState) -> Value {
    call(
        state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "next-start",
            "start": start_body("next-start", "claude", "Next task"),
        }),
    )
    .await
    .unwrap()
}

async fn list_queue(state: &ServiceState) -> Value {
    call(state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap()
}

async fn assert_next_tick_starts(state: &ServiceState, launcher: &FakeLauncher) {
    assert!(launcher.requests().is_empty());
    agent_start_queue::tick(state, now_ms().unwrap())
        .await
        .unwrap();
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(list_queue(state).await["items"], json!([]));
}

#[tokio::test]
async fn background_commands_after_eight_ended_turns_leave_room_for_a_start() {
    let (hosts, launcher) = queue_with_eight_terminals(true).await;
    let state = &hosts.state;
    let queued = enqueue_start(state).await;
    assert_eq!(queued["room"]["loadLevel"], "normal");
    assert_eq!(queued["room"]["memoryLevel"], "normal");
    assert_eq!(queued["room"]["maxWorking"], 8);
    assert_eq!(queued["room"]["workingAgents"], 0);
    assert_eq!(queued["item"]["position"], 1);

    assert_next_tick_starts(state, &launcher).await;
}

#[tokio::test]
async fn ending_one_of_eight_turns_wakes_the_queue_even_with_background_work() {
    use futures_util::FutureExt;

    let (mut hosts, launcher) = queue_with_eight_terminals(false).await;
    let queued = enqueue_start(&hosts.state).await;
    assert_eq!(queued["room"]["workingAgents"], 8);
    // Consume the enqueue notification so only the next pass can wake us.
    assert!(
        hosts
            .state
            .start_queue
            .wake
            .notified()
            .now_or_never()
            .is_some()
    );
    agent_start_queue::tick(&hosts.state, now_ms().unwrap())
        .await
        .unwrap();
    assert!(launcher.requests().is_empty());
    let waiting = list_queue(&hosts.state).await;
    assert_eq!(
        waiting["items"][0]["waitReason"],
        json!(dure_app::QueuedStartWaitReasonV1::ComputerBusy {
            working_agents: 8,
            max_working: 8,
            load_critical: false,
            memory_critical: false,
        })
    );

    show_terminal_work(&mut hosts, "terminal-0", true);
    let state = &hosts.state;
    assert!(state.start_queue.wake.notified().now_or_never().is_none());
    read_terminals(state).await;
    assert!(state.start_queue.wake.notified().now_or_never().is_some());
    assert_eq!(list_queue(state).await["room"]["workingAgents"], 7);
    assert_next_tick_starts(state, &launcher).await;
}

#[tokio::test]
async fn critical_memory_holds_starts_even_when_only_background_commands_run() {
    let (hosts, launcher) = queue_with_eight_terminals(true).await;
    let state = &hosts.state;
    set_memory(
        state,
        Some(MemoryPressure {
            compressed_bytes: Some(24 * 1024 * 1024 * 1024),
            physical_memory_bytes: Some(48 * 1024 * 1024 * 1024),
            linux_full_avg10: None,
        }),
    );
    enqueue_start(state).await;
    agent_start_queue::tick(state, now_ms().unwrap())
        .await
        .unwrap();
    assert!(launcher.requests().is_empty());
    let waiting = list_queue(state).await;
    assert_eq!(waiting["room"]["workingAgents"], 0);
    assert_eq!(waiting["room"]["memoryLevel"], "critical");
    assert_eq!(waiting["items"][0]["waitReason"]["memoryCritical"], true);
}

#[tokio::test]
async fn queued_starts_wait_for_computer_room_and_prevent_terminal_stampede() {
    let (_root, state, launcher, _) =
        queue_backend(vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed]).await;
    // Cap working agents at 1 and simulate 1 busy terminal agent.
    let limit = call(
        &state,
        LIMIT_SET_OPERATION,
        json!({ "schemaVersion": 1, "maxWorking": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(limit["room"]["maxWorking"], 1);
    assert_eq!(limit["room"]["configuredMaxWorking"], 1);

    let busy = AgentIdV1::new("agent-busy-1").unwrap();
    set_working_terminals(&state, [busy].into());

    let first = call(
        &state,
        ENQUEUE_OPERATION,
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
        ENQUEUE_OPERATION,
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
        REORDER_OPERATION,
        json!({ "schemaVersion": 1, "queueId": second_id, "move": "up" }),
    )
    .await
    .unwrap();
    assert_eq!(reordered["position"], 1);
    assert_eq!(reordered["items"][0]["queueId"], second_id);

    // Critical Hmux processor load (>2 waiting per core) holds starts even with 0 working agents.
    set_working_terminals(&state, BTreeSet::new());
    set_load(
        &state,
        Some(ProcessorLoad {
            one_minute: Some(17.0),
            logical_cores: Some(8),
        }),
    );
    agent_start_queue::tick(&state, now + 1000).await.unwrap();
    assert_eq!(launcher.requests().len(), 0);
    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(listed["room"]["loadLevel"], "critical");
    assert_eq!(listed["items"][0]["waitReason"]["loadCritical"], true);

    // High macOS compressor share (>=45% of RAM) also holds starts even under calm CPU load.
    set_load(
        &state,
        Some(ProcessorLoad {
            one_minute: Some(1.0),
            logical_cores: Some(8),
        }),
    );
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(24 * 1024 * 1024 * 1024),
            physical_memory_bytes: Some(48 * 1024 * 1024 * 1024),
            linux_full_avg10: None,
        }),
    );
    agent_start_queue::tick(&state, now + 1500).await.unwrap();
    assert_eq!(launcher.requests().len(), 0);
    let mem_listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(mem_listed["room"]["memoryLevel"], "critical");
    assert_eq!(mem_listed["items"][0]["waitReason"]["memoryCritical"], true);

    // Normal load + normal memory + room for 1 starts only the front item (moved up), AND a
    // second immediate tick before the next HostPass does NOT stampede past maxWorking=1.
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(8 * 1024 * 1024 * 1024),
            physical_memory_bytes: Some(48 * 1024 * 1024 * 1024),
            linux_full_avg10: None,
        }),
    );
    agent_start_queue::tick(&state, now + 2000).await.unwrap();
    agent_start_queue::tick(&state, now + 2100).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let remaining = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(remaining["items"].as_array().unwrap().len(), 1);
    assert_eq!(remaining["items"][0]["title"], "First task");
    assert_eq!(remaining["room"]["workingAgents"], 1);

    // Reset limit to Auto.
    let reset = call(
        &state,
        LIMIT_SET_OPERATION,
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
        ENQUEUE_OPERATION,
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
        START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": claude_id }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "agent_start_queue_start_blocked");

    // Queue a Codex item behind it; tick skips the Claude-limited item and starts Codex.
    call(
        &state,
        ENQUEUE_OPERATION,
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
    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["queueId"], claude_id);

    // Once the reset time passes, Claude starts automatically.
    agent_start_queue::tick(&state, (reset_secs + 60) * 1000)
        .await
        .unwrap();
    assert_eq!(launcher.requests().len(), 2);
    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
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
        LIMIT_SET_OPERATION,
        json!({ "schemaVersion": 1, "maxWorking": 1 }),
    )
    .await
    .unwrap();
    set_working_terminals(&state, [AgentIdV1::new("agent-busy-2").unwrap()].into());

    let perm_item = call(
        &state,
        ENQUEUE_OPERATION,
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

    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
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
        ENQUEUE_OPERATION,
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
        ENQUEUE_OPERATION,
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
        START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": ready_id }),
    )
    .await
    .unwrap();
    assert!(started["started"]["receipt"]["plan"]["agentId"].is_string());
    assert_eq!(launcher.requests().len(), 1);

    // Remove the permission-blocked item.
    let removed = call(
        &state,
        REMOVE_OPERATION,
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
        ENQUEUE_OPERATION,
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
        GET_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap();
    assert_eq!(detail["item"]["note"], long_note);

    // Start now fails cleanly instead of deleting the item or returning success.
    let err = call(
        &state,
        START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "agent_start_queue_start_blocked");
    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["waitReason"]["kind"], "start_blocked");
    // Launch failures stay held from automatic ticks while allowing manual Start now.
    assert_eq!(listed["items"][0]["canStartNow"], true);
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
            LIST_OPERATION,
            json!({ "schemaVersion": 1 }),
            Vec::new(),
        ),
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(missing.code, "backend_capability_required");

    let ok = dispatch_authorized(
        &state,
        authority(),
        &queue_request(
            &state,
            LIST_OPERATION,
            json!({ "schemaVersion": 1 }),
            vec![CAPABILITY.into()],
        ),
        None,
    )
    .await
    .unwrap();
    assert_eq!(ok["items"].as_array().unwrap().len(), 0);

    // Enqueueing providerId "auto" requires agent_spawn.provider_choice.v1 (#4605),
    // matching agent_start::supported, and leaves the queue untouched when omitted.
    let auto_without_cap = dispatch_authorized(
        &state,
        authority(),
        &queue_request(
            &state,
            ENQUEUE_OPERATION,
            json!({
                "schemaVersion": 1,
                "idempotencyKey": "q-auto-without-cap",
                "start": start_body("q-auto-without-cap", "auto", "Auto without cap"),
            }),
            vec![CAPABILITY.into()],
        ),
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(auto_without_cap.code, "backend_capability_required");
    let after = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(after["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn enqueue_rejects_missing_attachment_file_and_incomplete_host_pass_does_not_leak() {
    let (_root, state, _, _) = queue_backend(vec![]).await;
    let missing_file = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "queue-missing-attachment",
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": "queue-missing-attachment",
                "note": "Check attached spec",
                "attachments": ["/nonexistent/dure-queue-missing-attachment.txt"],
                "place": { "kind": "no_project" },
                "providerId": "codex",
                "permissionOverride": "require_approvals"
            }
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(missing_file.code, "agent_spawn_request_invalid");

    let unknown_field = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "queue-unknown-field",
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": "queue-unknown-field",
                "note": "Check new option",
                "place": { "kind": "no_project" },
                "providerId": "codex",
                "futureLaunchOption": true
            }
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(unknown_field.code, "agent_spawn_request_invalid");
    assert!(unknown_field.message.contains("futureLaunchOption"));
    assert!(unknown_field.message.contains("without waiting in line"));

    // Simulate an incomplete HostPass seeing a working agent, followed by a
    // complete pass seeing zero working agents; the stale agent must not leak.
    use crate::host_pass::HostReader;
    let mut reader = state.start_queue.reader();
    reader
        .seen
        .insert(AgentIdV1::new("agent-stale-pass").unwrap());
    reader.finish(false);
    reader.finish(true);
    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(listed["room"]["workingAgents"], 0);
}

#[tokio::test]
async fn launch_failure_with_login_code_holds_across_ticks_until_manual_start_now() {
    let (_root, state, launcher, _) = queue_backend(vec![
        LaunchOutcome::Fail("claude_conversation_credential_stale"),
        LaunchOutcome::Succeed,
    ])
    .await;

    let enqueued = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-login-launch-fail",
            "start": start_body("q-login-launch-fail", "codex", "Audit login retry"),
        }),
    )
    .await
    .unwrap();
    let queue_id = enqueued["item"]["queueId"].as_str().unwrap().to_owned();

    // First tick launches once; launch fails with a login code even though pre-launch check passed.
    agent_start_queue::tick(&state, 1_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);

    // Three more ticks must NOT relaunch the failed start.
    agent_start_queue::tick(&state, 20_000).await.unwrap();
    agent_start_queue::tick(&state, 40_000).await.unwrap();
    agent_start_queue::tick(&state, 60_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);

    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(listed["items"][0]["waitReason"]["kind"], "sign_in_required");
    assert_eq!(listed["items"][0]["canStartNow"], true);

    // Manual Start now retries on demand and removes the item on success.
    let started = call(
        &state,
        START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap();
    assert!(started["started"]["receipt"]["plan"]["agentId"].is_string());
    assert_eq!(launcher.requests().len(), 2);
    let after = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(after["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn unreadable_row_with_unknown_field_stays_in_place_while_other_items_proceed() {
    let (root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;

    // Seed an unreadable row (unknown field from a newer version) at position 1.
    let url = format!(
        "sqlite://{}",
        root.path().join("domain.sqlite").to_string_lossy()
    );
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    sqlx::query(
        r#"INSERT INTO agent_start_queue (
            queue_id, idempotency_key, position, created_at_ms, updated_at_ms,
            request_json, wait_reason_json
        ) VALUES ('queue-future01', 'k-future01', 1, 100, 100, ?1, NULL)"#,
    )
    .bind(r#"{"schemaVersion":1,"startBody":{"note":"From newer version"},"title":"From newer version","futureField":true}"#)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    // Enqueue a readable item behind it.
    let second = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-readable-second",
            "start": start_body("q-readable-second", "codex", "Normal queued work"),
        }),
    )
    .await
    .unwrap();
    let second_id = second["item"]["queueId"].as_str().unwrap().to_owned();

    // List and get work without failing on the unreadable row.
    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["queueId"], "queue-future01");
    assert_eq!(items[0]["unreadable"], true);
    assert_eq!(items[0]["canStartNow"], false);
    assert_eq!(items[1]["queueId"], second_id);

    let detail = call(
        &state,
        GET_OPERATION,
        json!({ "schemaVersion": 1, "queueId": "queue-future01" }),
    )
    .await
    .unwrap();
    assert_eq!(detail["item"]["unreadable"], true);

    // Reorder keeps the unreadable row intact in the line.
    let moved = call(
        &state,
        REORDER_OPERATION,
        json!({ "schemaVersion": 1, "queueId": second_id, "move": "up" }),
    )
    .await
    .unwrap();
    assert_eq!(moved["items"][0]["queueId"], second_id);
    assert_eq!(moved["items"][1]["queueId"], "queue-future01");

    // Start now refuses the unreadable row.
    let refused = call(
        &state,
        START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": "queue-future01" }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "agent_start_queue_start_blocked");

    // Tick launches the readable row and leaves the unreadable row in place.
    agent_start_queue::tick(&state, 5_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let remaining = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(remaining["items"].as_array().unwrap().len(), 1);
    assert_eq!(remaining["items"][0]["queueId"], "queue-future01");

    // Remove deletes the unreadable row cleanly.
    call(
        &state,
        REMOVE_OPERATION,
        json!({ "schemaVersion": 1, "queueId": "queue-future01" }),
    )
    .await
    .unwrap();
    let empty = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(empty["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn inherited_auto_edit_is_held_as_permission_removed_when_default_asks() {
    let (_root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    let codex = ProviderIdV1::new("codex").unwrap();

    // Start with wide default (BypassApprovals), and persist a queued start that
    // inherited `auto_edit` (narrower than SkipPermissions, wider than Default).
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 0,
                idempotency_key: "defaults-wide-auto-edit".into(),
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

    let queue_id = dure_app::QueueItemIdV1::new("queue-auto-edit").unwrap();
    let req = dure_app::QueuedStartRequestV1 {
        issue: None,
        schema_version: 1,
        start_body: json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-auto-edit",
            "note": "Inherited auto edit work",
            "place": { "kind": "no_project" },
            "providerId": "codex",
            "permissionOverride": "auto_edit"
        }),
        permission_inherited: true,
        source: dure_app::QueuedStartSourceV1::DesktopOrCli,
        title: "Inherited auto edit work".into(),
        project_name: None,
        account_name: None,
        notify: None,
        no_recovery: false,
        ephemeral: false,
        memory_only: false,
        hand_off: None,
        schedule: false,
    };
    state
        .store
        .enqueue_agent_start(&queue_id, "q-auto-edit", &req, None, 150)
        .await
        .unwrap();

    // Lower default back to RequireApprovals (Default): auto_edit is now wider than default.
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 1,
                idempotency_key: "defaults-tighten-auto-edit".into(),
                defaults: [(
                    codex,
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::RequireApprovals),
                )]
                .into(),
            },
            200,
        )
        .await
        .unwrap();

    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(
        listed["items"][0]["waitReason"]["kind"],
        "permission_removed"
    );
    assert_eq!(listed["items"][0]["canStartNow"], false);

    agent_start_queue::tick(&state, 300).await.unwrap();
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn auto_start_skips_sign_in_checks_without_room_and_caches_for_a_minute() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingSignInPreparer {
        delegate: NativeProviderCredentialProfileLaunchPreparer,
        checks: Arc<AtomicUsize>,
    }

    impl ProviderCredentialProfileLaunchPreparer for CountingSignInPreparer {
        fn platform_home(&self) -> Option<&Path> {
            self.delegate.platform_home()
        }

        fn prepare(
            &self,
            provider_id: &ProviderIdV1,
            directory: &Path,
        ) -> Result<
            dure_provider_profile::PreparedProviderProfileLaunch,
            ProviderCredentialLaunchFailureV1,
        > {
            self.delegate.prepare(provider_id, directory)
        }

        fn observe_login(
            &self,
            provider_id: &ProviderIdV1,
            directory: Option<&Path>,
            reference_ids: &[String],
            observed_at_ms: i64,
        ) -> ProviderLoginObservationV1 {
            self.delegate
                .observe_login(provider_id, directory, reference_ids, observed_at_ms)
        }

        fn login_signed_in<'a>(
            &'a self,
            _provider_id: &'a ProviderIdV1,
            _environment: &'a hmux_client::ProviderStateEnvironment,
            _observed_at_ms: i64,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>>
        {
            self.checks.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Some(false) })
        }
    }

    let (root, mut state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    let fixture_bin = root.path().join("codex-fixture");
    state.agent_providers = Arc::new(provider_extension::test_bundled_providers_registry(
        &["claude"],
        fixture_bin.to_str().unwrap(),
    ));
    let checks = Arc::new(AtomicUsize::new(0));
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.path().to_path_buf(),
        state.store.clone(),
        Arc::new(CountingSignInPreparer {
            delegate: NativeProviderCredentialProfileLaunchPreparer::new(
                root.path().to_path_buf(),
                Some(root.path().to_path_buf()),
            ),
            checks: Arc::clone(&checks),
        }),
    ));

    call(
        &state,
        LIMIT_SET_OPERATION,
        json!({ "schemaVersion": 1, "maxWorking": 1 }),
    )
    .await
    .unwrap();
    set_working_terminals(&state, [AgentIdV1::new("agent-busy-auto").unwrap()].into());

    let enqueued = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-auto-cached",
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": "q-auto-cached",
                "note": "Auto queued task",
                "place": { "kind": "no_project" },
                "providerId": "auto",
                "interactionPreference": "native_cli",
            },
        }),
        vec![CAPABILITY.into(), PROVIDER_CHOICE_CAPABILITY.into()],
    )
    .await
    .unwrap();
    let queue_id = enqueued["item"]["queueId"].as_str().unwrap().to_owned();
    assert_eq!(enqueued["item"]["waitReason"]["kind"], "computer_busy");
    assert_eq!(checks.load(Ordering::SeqCst), 0);

    // Ten ticks with no room on the computer must run zero sign-in checks.
    let now = now_ms().unwrap();
    let t_busy = now - 50_000;
    for i in 0..10 {
        agent_start_queue::tick(&state, t_busy + i * 2_000)
            .await
            .unwrap();
    }
    assert_eq!(checks.load(Ordering::SeqCst), 0);

    // With room open but no login free, ten ticks within a minute plus list run only one check.
    set_working_terminals(&state, BTreeSet::new());
    let t_room = now - 30_000;
    for i in 0..10 {
        agent_start_queue::tick(&state, t_room + i * 2_000)
            .await
            .unwrap();
    }
    assert_eq!(checks.load(Ordering::SeqCst), 1);

    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    assert_eq!(listed["items"][0]["waitReason"]["kind"], "sign_in_required");

    // Start now asks afresh even while the cached answer is still warm.
    let err = call(
        &state,
        START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "agent_start_queue_start_blocked");
    assert_eq!(checks.load(Ordering::SeqCst), 2);

    // Past the 1-minute cache TTL, a tick probes again.
    agent_start_queue::tick(&state, now_ms().unwrap() + 61_000)
        .await
        .unwrap();
    assert_eq!(checks.load(Ordering::SeqCst), 3);
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn auto_provider_checking_rechecks_before_launch_and_starts_once() {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct FlakyAutoPreparer {
        delegate: NativeProviderCredentialProfileLaunchPreparer,
        claude_answers: Mutex<VecDeque<Option<bool>>>,
    }

    impl ProviderCredentialProfileLaunchPreparer for FlakyAutoPreparer {
        fn platform_home(&self) -> Option<&Path> {
            self.delegate.platform_home()
        }

        fn prepare(
            &self,
            provider_id: &ProviderIdV1,
            directory: &Path,
        ) -> Result<
            dure_provider_profile::PreparedProviderProfileLaunch,
            ProviderCredentialLaunchFailureV1,
        > {
            self.delegate.prepare(provider_id, directory)
        }

        fn observe_login(
            &self,
            provider_id: &ProviderIdV1,
            directory: Option<&Path>,
            reference_ids: &[String],
            observed_at_ms: i64,
        ) -> ProviderLoginObservationV1 {
            let mut obs =
                self.delegate
                    .observe_login(provider_id, directory, reference_ids, observed_at_ms);
            if provider_id.as_str() == "claude" {
                obs.account = Some("claude-acct-1".into());
            }
            obs
        }

        fn login_signed_in<'a>(
            &'a self,
            provider_id: &'a ProviderIdV1,
            _environment: &'a hmux_client::ProviderStateEnvironment,
            _observed_at_ms: i64,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>>
        {
            let answer = if provider_id.as_str() == "claude" {
                self.claude_answers
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(Some(true))
            } else {
                None
            };
            Box::pin(async move {
                if answer.is_none() && provider_id.as_str() == "claude" {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    return Some(true);
                }
                answer
            })
        }
    }

    let (root, mut state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    let now = now_ms().unwrap();
    let now_secs = now / 1000;
    write_claude_default_limit(root.path(), now_secs, 10.0, now_secs + 3600);

    // Suggestion pre-check (`check_auto_room`) reuses the fresh Claude usage reading (#4845)
    // without calling `login_signed_in`, while `execute_queued_start` (`prepare`) probes it:
    // Call 1 (tick 1 start prepare): claude unconfirmed (timed out) -> agent_spawn_provider_checking
    //   without nextRoomAtMs (both codex and claude unconfirmed).
    // Call 2 (later tick after the brief recheck delay): claude confirmed -> starts by itself.
    let answers = VecDeque::from([None, Some(true)]);
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.path().to_path_buf(),
        state.store.clone(),
        Arc::new(FlakyAutoPreparer {
            delegate: NativeProviderCredentialProfileLaunchPreparer::new(
                root.path().to_path_buf(),
                Some(root.path().to_path_buf()),
            ),
            claude_answers: Mutex::new(answers),
        }),
    ));

    // Enqueue while busy so enqueue does not consume the scripted sign-in sequence.
    call(
        &state,
        LIMIT_SET_OPERATION,
        json!({ "schemaVersion": 1, "maxWorking": 1 }),
    )
    .await
    .unwrap();
    set_working_terminals(&state, [AgentIdV1::new("agent-busy-flaky").unwrap()].into());
    let enqueued = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-auto-flaky",
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": "q-auto-flaky",
                "note": "Retry auto when room returns",
                "place": { "kind": "no_project" },
                "providerId": "auto",
                "interactionPreference": "native_cli",
            },
        }),
        vec![CAPABILITY.into(), PROVIDER_CHOICE_CAPABILITY.into()],
    )
    .await
    .unwrap();
    let queue_id =
        dure_app::QueueItemIdV1::new(enqueued["item"]["queueId"].as_str().unwrap()).unwrap();

    // Free room; tick 1 hits agent_spawn_provider_checking without nextRoomAtMs during start.
    set_working_terminals(&state, BTreeSet::new());
    agent_start_queue::tick(&state, now).await.unwrap();
    assert_eq!(launcher.requests().len(), 0);
    let stored = state
        .store
        .queued_agent_start(&queue_id)
        .await
        .unwrap()
        .unwrap();
    let record = stored.as_ready().unwrap();
    assert_eq!(
        record.wait_reason,
        Some(dure_app::QueuedStartWaitReasonV1::StartBlocked {
            code: "agent_spawn_provider_checking".into(),
            from_launch: false,
        })
    );
    assert!(
        !record
            .wait_reason
            .as_ref()
            .unwrap()
            .is_held_launch_failure(now)
    );

    // A tick during the delay stays quiet. The next one rechecks the same request.
    agent_start_queue::tick(&state, now + 1_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 0);

    agent_start_queue::tick(&state, now + 15_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    agent_start_queue::tick(&state, now + 30_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let after = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(after["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn get_and_remove_return_restore_payload_for_undo_and_single_field_recovery() {
    let (root, state, _, _) = queue_backend(vec![]).await;
    call(
        &state,
        LIMIT_SET_OPERATION,
        json!({ "schemaVersion": 1, "maxWorking": 1 }),
    )
    .await
    .unwrap();
    set_working_terminals(
        &state,
        [AgentIdV1::new("agent-busy-restore").unwrap()].into(),
    );

    let attachment = root.path().join("a.txt");
    std::fs::write(&attachment, "trace").unwrap();
    let mut start = start_body("q-restore-1", "codex", "Keep every field on undo");
    start["name"] = json!("steady-owl");
    start["attachments"] = json!([attachment.to_string_lossy()]);
    let enqueued = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-restore-1",
            "start": start,
            "notify": "attention",
            "noRecovery": true,
        }),
    )
    .await
    .unwrap();
    let queue_id = enqueued["item"]["queueId"].as_str().unwrap().to_owned();

    // Raise provider default to BypassApprovals after enqueue: restore must NOT widen
    // the saved RequireApprovals permission when Undo or account/model recovery runs.
    let codex = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 0,
                idempotency_key: "defaults-widen-after-enqueue".into(),
                defaults: [(
                    codex,
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::BypassApprovals),
                )]
                .into(),
            },
            200,
        )
        .await
        .unwrap();

    let detail = call(
        &state,
        GET_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap();
    let restore = &detail["item"]["restore"];
    assert!(restore.get("issue").is_none());
    assert_eq!(restore["permissionInherited"], true);
    assert_eq!(restore["start"]["permissionOverride"], "require_approvals");
    assert_eq!(restore["start"]["note"], "Keep every field on undo");
    assert_eq!(restore["start"]["name"], "steady-owl");
    assert_eq!(restore["notify"], "attention");
    assert_eq!(restore["noRecovery"], true);

    let removed = call(
        &state,
        REMOVE_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap();
    assert_eq!(removed["restore"], *restore);

    // Undo re-enqueues using the returned restore payload with a fresh idempotency key
    // and keeps the original require_approvals mode instead of widening to BypassApprovals.
    let mut restored_start = removed["restore"]["start"].clone();
    restored_start["idempotencyKey"] = json!("q-restore-1-undo");
    let re_enqueued = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-restore-1-undo",
            "start": restored_start,
            "source": removed["restore"]["source"],
            "notify": removed["restore"]["notify"],
            "noRecovery": removed["restore"]["noRecovery"],
            "ephemeral": removed["restore"]["ephemeral"],
        }),
    )
    .await
    .unwrap();
    assert_eq!(re_enqueued["item"]["title"], "steady-owl");
    assert_eq!(re_enqueued["item"]["position"], 1);
    assert_eq!(re_enqueued["item"]["permissionMode"], "require_approvals");
}

#[tokio::test]
async fn start_now_after_folder_trust_block_retries_and_opens_folder_question() {
    struct UntrustedFolderPreparer {
        delegate: NativeProviderCredentialProfileLaunchPreparer,
    }

    impl ProviderCredentialProfileLaunchPreparer for UntrustedFolderPreparer {
        fn platform_home(&self) -> Option<&Path> {
            self.delegate.platform_home()
        }

        fn prepare(
            &self,
            provider_id: &ProviderIdV1,
            directory: &Path,
        ) -> Result<
            dure_provider_profile::PreparedProviderProfileLaunch,
            ProviderCredentialLaunchFailureV1,
        > {
            self.delegate.prepare(provider_id, directory)
        }

        fn takes_folder_trust(
            &self,
            _provider_id: &ProviderIdV1,
            _directory: Option<&Path>,
        ) -> bool {
            true
        }

        fn workspace_trusted(
            &self,
            _provider_id: &ProviderIdV1,
            _directory: Option<&Path>,
            _workspace: &Path,
        ) -> Result<bool, &'static str> {
            Ok(false)
        }
    }

    let (root, mut state, launcher, _) = queue_backend(vec![
        LaunchOutcome::Fail(crate::folder_questions::DECLINED),
        LaunchOutcome::Succeed,
    ])
    .await;
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.path().to_path_buf(),
        Arc::clone(&state.store),
        Arc::new(UntrustedFolderPreparer {
            delegate: NativeProviderCredentialProfileLaunchPreparer::new(
                root.path().to_path_buf(),
                Some(root.path().to_path_buf()),
            ),
        }),
    ));
    let folder = root.path().join("untrusted-project");
    fs::create_dir_all(&folder).unwrap();
    let folder_str = folder.canonicalize().unwrap().to_str().unwrap().to_owned();

    let mut start = start_body("q-folder-trust-1", "claude", "Check untrusted folder");
    start["place"] = json!({ "kind": "folder", "path": folder_str });
    let enqueued = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-folder-trust-1",
            "start": start,
        }),
    )
    .await
    .unwrap();
    let queue_id = enqueued["item"]["queueId"].as_str().unwrap().to_owned();

    // Without an app following folder questions, the first launch fails with
    // folder declined; automatic ticks hold it with trustRequired + canStartNow.
    agent_start_queue::tick(&state, 1_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    agent_start_queue::tick(&state, 30_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);

    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(
        listed["items"][0]["waitReason"]["kind"],
        "folder_unavailable"
    );
    assert_eq!(listed["items"][0]["waitReason"]["trustRequired"], true);
    assert_eq!(listed["items"][0]["canStartNow"], true);

    // Once the desktop app follows folder questions, pressing Start now retries
    // with a fresh attempt key and opens Dure's own folder trust question (#4448).
    let _app = state.folder_questions.changes().feed();
    let started = call(
        &state,
        START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap();
    assert_eq!(
        started["started"]["receipt"]["recovery"]["error_code"],
        crate::folder_questions::WAITING
    );
    let questions = crate::folder_questions::list(&state, &json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(questions["questions"].as_array().unwrap().len(), 1);
    let after = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(after["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn start_now_retries_after_terminal_launch_failure_and_disables_when_retries_exhausted() {
    let (_root, state, launcher, _) = queue_backend(vec![
        LaunchOutcome::Fail("runtime_boot_failed"),
        LaunchOutcome::Succeed,
    ])
    .await;
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };

    let enqueued = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-terminal-fail-retry",
            "start": start_body("q-terminal-fail-retry", "codex", "Retry after failed launch"),
        }),
    )
    .await
    .unwrap();
    let queue_id = enqueued["item"]["queueId"].as_str().unwrap().to_owned();

    // First tick fails and the run terminates (AgentSpawnJournalStateV1::Failed);
    // automatic ticks must hold it without looping.
    agent_start_queue::tick(&state, 1_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let receipt0 = state
        .store
        .agent_spawn_receipt_by_idempotency_key("q-terminal-fail-retry")
        .await
        .unwrap()
        .unwrap();
    crate::agent_spawn_discard::discard_as(
        &state,
        &authority,
        &receipt0.operation_id,
        "runtime_boot_failed",
    )
    .await
    .unwrap();
    let failed_receipt = state
        .store
        .agent_spawn_receipt_by_idempotency_key("q-terminal-fail-retry")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        failed_receipt.state,
        dure_app::AgentSpawnJournalStateV1::Failed
    );
    agent_start_queue::tick(&state, 30_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);

    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(listed["items"][0]["waitReason"]["kind"], "start_blocked");
    assert_eq!(listed["items"][0]["waitReason"]["fromLaunch"], true);
    assert_eq!(listed["items"][0]["canStartNow"], true);

    // Manual Start now allocates a fresh retry attempt key (-r1) and succeeds.
    let started = call(
        &state,
        START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap();
    assert!(started["started"]["receipt"]["plan"]["agentId"].is_string());
    assert_eq!(launcher.requests().len(), 2);
    let after = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(after["items"].as_array().unwrap().len(), 0);

    // Once all 9 attempts (0..=8) terminate in Failed, canStartNow turns off
    // and further Start now presses refuse before touching the launcher.
    let (_root2, state2, launcher2, _) = queue_backend(vec![
        LaunchOutcome::Fail("runtime_boot_failed"),
        LaunchOutcome::Fail("runtime_boot_failed"),
        LaunchOutcome::Fail("runtime_boot_failed"),
        LaunchOutcome::Fail("runtime_boot_failed"),
        LaunchOutcome::Fail("runtime_boot_failed"),
        LaunchOutcome::Fail("runtime_boot_failed"),
        LaunchOutcome::Fail("runtime_boot_failed"),
        LaunchOutcome::Fail("runtime_boot_failed"),
        LaunchOutcome::Fail("runtime_boot_failed"),
    ])
    .await;
    let authority2 = BackendRequestAuthority {
        backend_id: state2.descriptor.backend_id.clone(),
        generation: state2.descriptor.generation.clone(),
    };
    let enqueued2 = call(
        &state2,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-terminal-fail-exhaust",
            "start": start_body("q-terminal-fail-exhaust", "codex", "Exhaust retries"),
        }),
    )
    .await
    .unwrap();
    let queue_id2 = enqueued2["item"]["queueId"].as_str().unwrap().to_owned();
    for attempt in 0..9 {
        let err = call(
            &state2,
            START_NOW_OPERATION,
            json!({ "schemaVersion": 1, "queueId": queue_id2 }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "agent_start_queue_start_blocked");
        let attempt_key = if attempt == 0 {
            "q-terminal-fail-exhaust".to_owned()
        } else {
            format!("q-terminal-fail-exhaust-r{attempt}")
        };
        let receipt = state2
            .store
            .agent_spawn_receipt_by_idempotency_key(&attempt_key)
            .await
            .unwrap()
            .unwrap();
        crate::agent_spawn_discard::discard_as(
            &state2,
            &authority2,
            &receipt.operation_id,
            "runtime_boot_failed",
        )
        .await
        .unwrap();
    }
    assert_eq!(launcher2.requests().len(), 9);
    let exhausted = call(&state2, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(exhausted["items"][0]["waitReason"]["kind"], "start_blocked");
    assert_eq!(exhausted["items"][0]["canStartNow"], false);

    let refused = call(
        &state2,
        START_NOW_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id2 }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "agent_start_queue_start_blocked");
    assert_eq!(launcher2.requests().len(), 9);
}

#[tokio::test]
async fn undo_and_field_recovery_preserve_inherited_permission_when_default_tightens() {
    let (_root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    let codex = ProviderIdV1::new("codex").unwrap();

    // Queue while busy under an inherited BypassApprovals default.
    call(
        &state,
        LIMIT_SET_OPERATION,
        json!({ "schemaVersion": 1, "maxWorking": 1 }),
    )
    .await
    .unwrap();
    set_working_terminals(
        &state,
        [AgentIdV1::new("agent-busy-inherit").unwrap()].into(),
    );
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 0,
                idempotency_key: "defaults-wide-inherit".into(),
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

    let enqueued = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-inherit-undo",
            "start": start_body("q-inherit-undo", "codex", "Stay inherited after undo"),
        }),
    )
    .await
    .unwrap();
    let queue_id = enqueued["item"]["queueId"].as_str().unwrap().to_owned();

    // Remove and Undo with permissionInherited: true while default is still BypassApprovals.
    let removed = call(
        &state,
        REMOVE_OPERATION,
        json!({ "schemaVersion": 1, "queueId": queue_id }),
    )
    .await
    .unwrap();
    assert_eq!(removed["restore"]["permissionInherited"], true);
    assert_eq!(
        removed["restore"]["start"]["permissionOverride"],
        "bypass_approvals"
    );

    let mut restored_start = removed["restore"]["start"].clone();
    restored_start["idempotencyKey"] = json!("q-inherit-undo-restored");
    let restored = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-inherit-undo-restored",
            "start": restored_start,
            "permissionInherited": true,
            "source": removed["restore"]["source"],
        }),
    )
    .await
    .unwrap();
    assert_eq!(restored["item"]["permissionMode"], "bypass_approvals");

    // Tighten default to RequireApprovals and free room: the restored row must still be
    // held as permission_removed instead of starting with bypass_approvals.
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 1,
                idempotency_key: "defaults-tighten-after-undo".into(),
                defaults: [(
                    codex,
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::RequireApprovals),
                )]
                .into(),
            },
            200,
        )
        .await
        .unwrap();
    set_working_terminals(&state, BTreeSet::new());

    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(
        listed["items"][0]["waitReason"]["kind"],
        "permission_removed"
    );
    assert_eq!(listed["items"][0]["canStartNow"], false);

    // Late Try again with the saved bypass_approvals + permissionInherited: true is also held.
    let mut late_start = removed["restore"]["start"].clone();
    late_start["idempotencyKey"] = json!("q-inherit-undo-late");
    let late = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-inherit-undo-late",
            "start": late_start,
            "permissionInherited": true,
            "source": removed["restore"]["source"],
        }),
    )
    .await
    .unwrap();
    assert_eq!(late["item"]["waitReason"]["kind"], "permission_removed");
    assert_eq!(late["item"]["canStartNow"], false);

    agent_start_queue::tick(&state, 300).await.unwrap();
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn auto_queue_full_project_or_parent_set_does_not_block_unrestricted_project_behind_it() {
    queue_with_one_account_available(false).await;
}

#[tokio::test]
async fn keep_alone_excludes_the_only_available_queued_auto_login() {
    queue_with_one_account_available(true).await;
}

async fn queue_with_one_account_available(keep: bool) {
    use dure_app::{
        AgentRecordV1, DomainStore as _, PROVIDER_DEFAULT_ACCOUNT_ID_V1, ProjectAllowedAccountV1,
        ProjectAllowedAccountsRecordV1, ProjectIdV1, ProjectRecordV1, WorkspaceIdV1,
        WorkspaceRecordV1,
    };
    use dure_provider_profile::login_usage::UsageWindowV1;
    use dure_provider_profile::write_project_accounts;

    struct ProjectAutoPreparer {
        delegate: NativeProviderCredentialProfileLaunchPreparer,
    }

    impl ProviderCredentialProfileLaunchPreparer for ProjectAutoPreparer {
        fn platform_home(&self) -> Option<&Path> {
            self.delegate.platform_home()
        }

        fn prepare(
            &self,
            provider_id: &ProviderIdV1,
            directory: &Path,
        ) -> Result<
            dure_provider_profile::PreparedProviderProfileLaunch,
            ProviderCredentialLaunchFailureV1,
        > {
            self.delegate.prepare(provider_id, directory)
        }

        fn observe_login(
            &self,
            provider_id: &ProviderIdV1,
            directory: Option<&Path>,
            reference_ids: &[String],
            observed_at_ms: i64,
        ) -> ProviderLoginObservationV1 {
            let mut obs =
                self.delegate
                    .observe_login(provider_id, directory, reference_ids, observed_at_ms);
            obs.signed_in = Some(true);
            if provider_id.as_str() == "claude" {
                obs.account = Some("claude-acct-1".into());
                obs.group_identity = Some(r#"["claude-u1","claude-org1"]"#.into());
            } else if provider_id.as_str() == "codex" {
                obs.account = Some("codex-acct-1".into());
                obs.group_identity = Some(r#"["codex-u1","codex-org1"]"#.into());
                obs.usage.five_hour = Some(UsageWindowV1 {
                    used_percent: 10.0,
                    resets_at_ms: Some(observed_at_ms + 3_600_000),
                    captured_at_ms: observed_at_ms - 10_000,
                });
            }
            obs
        }

        fn login_signed_in<'a>(
            &'a self,
            _provider_id: &'a ProviderIdV1,
            _environment: &'a hmux_client::ProviderStateEnvironment,
            _observed_at_ms: i64,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>>
        {
            Box::pin(async { Some(true) })
        }
    }

    let (root, mut state, launcher, _) =
        queue_backend(vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed]).await;
    let now = now_ms().unwrap();
    let now_secs = now / 1000;
    let reset_secs = now_secs + 3600;
    // Claude default is full (100%); Codex default has room (10% used).
    write_claude_default_limit(root.path(), now_secs, 100.0, reset_secs);
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        root.path().to_path_buf(),
        state.store.clone(),
        Arc::new(ProjectAutoPreparer {
            delegate: NativeProviderCredentialProfileLaunchPreparer::new(
                root.path().to_path_buf(),
                Some(root.path().to_path_buf()),
            ),
        }),
    ));

    let dir_a = root.path().join("proj-a");
    let dir_b = root.path().join("proj-b");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    crate::service_fixture::trust_in_codex(&state.home, &dir_a);
    crate::service_fixture::trust_in_codex(&state.home, &dir_b);
    crate::project_catalog::register_project(
        &state.projects_catalog_path,
        "proj-a".into(),
        "Project A".into(),
        dunce::canonicalize(&dir_a)
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    crate::project_catalog::register_project(
        &state.projects_catalog_path,
        "proj-b".into(),
        "Project B".into(),
        dunce::canonicalize(&dir_b)
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();

    if keep {
        crate::project_accounts::keep_for(&state.home, "codex", "default", "proj-b");
    } else {
        // Restrict Project A to Claude default (which is full); leave Project B unrestricted.
        write_project_accounts(
            &state.home,
            &ProjectAllowedAccountsRecordV1 {
                schema_version: 1,
                project_id: ProjectIdV1::new("proj-a").unwrap(),
                accounts: vec![ProjectAllowedAccountV1 {
                    provider_id: ProviderIdV1::new("claude").unwrap(),
                    account_id: PROVIDER_DEFAULT_ACCOUNT_ID_V1.into(),
                    provider_identity: Some(r#"["claude-u1","claude-org1"]"#.into()),
                }],
                updated_at_ms: now,
            },
        )
        .unwrap();
    }
    // 1. Project A in front with a full set; Project B behind without a set.
    let item_a = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-auto-proj-a",
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": "q-auto-proj-a",
                "note": "Project A work",
                "place": { "kind": "project", "projectId": "proj-a" },
                "providerId": "auto",
                "interactionPreference": "native_cli",
            },
        }),
        vec![CAPABILITY.into(), PROVIDER_CHOICE_CAPABILITY.into()],
    )
    .await
    .unwrap();
    let item_a_id = item_a["item"]["queueId"].as_str().unwrap().to_owned();

    call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-auto-proj-b",
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": "q-auto-proj-b",
                "note": "Project B work",
                "place": { "kind": "project", "projectId": "proj-b" },
                "providerId": "auto",
                "interactionPreference": "native_cli",
            },
        }),
        vec![CAPABILITY.into(), PROVIDER_CHOICE_CAPABILITY.into()],
    )
    .await
    .unwrap();

    // Single tick: Project A waits on Claude's limit while Project B starts in the same pass.
    agent_start_queue::tick(&state, now).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["queueId"], item_a_id);
    assert_eq!(items[0]["waitReason"]["kind"], "usage_limit");
    assert_eq!(items[0]["waitReason"]["providerId"], "claude");

    if keep {
        return;
    }
    // 2. Parent in Project A targeting Project B in front; standalone Project B behind it.
    let parent_id = AgentIdV1::new("agent-parent-a").unwrap();
    let proj_a_id = ProjectIdV1::new("proj-a").unwrap();
    let ws_id = WorkspaceIdV1::new("ws-parent-a").unwrap();
    state
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: proj_a_id.clone(),
            root_path: dir_a.to_str().unwrap().into(),
            display_name: "Project A".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: ws_id.clone(),
            project_id: proj_a_id,
            root_path: dir_a.to_str().unwrap().into(),
            base_commit_sha: None,
            created_at_ms: 20,
            updated_at_ms: 20,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: parent_id.clone(),
            workspace_id: ws_id,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            display_name: "Parent A".into(),
            created_at_ms: 30,
            updated_at_ms: 30,
        })
        .await
        .unwrap();

    let helper_b = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-auto-helper-b",
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": "q-auto-helper-b",
                "note": "Helper in B from A",
                "place": { "kind": "project", "projectId": "proj-b" },
                "providerId": "auto",
                "interactionPreference": "native_cli",
                "parentAgent": { "agentId": parent_id.as_str() },
            },
        }),
        vec![CAPABILITY.into(), PROVIDER_CHOICE_CAPABILITY.into()],
    )
    .await
    .unwrap();
    let helper_b_id = helper_b["item"]["queueId"].as_str().unwrap().to_owned();

    call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "q-auto-standalone-b",
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": "q-auto-standalone-b",
                "note": "Standalone B work",
                "place": { "kind": "project", "projectId": "proj-b" },
                "providerId": "auto",
                "interactionPreference": "native_cli",
            },
        }),
        vec![CAPABILITY.into(), PROVIDER_CHOICE_CAPABILITY.into()],
    )
    .await
    .unwrap();

    // Single tick: helper inheriting Project A's full set waits, while standalone Project B starts.
    agent_start_queue::tick(&state, now + 1_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 2);
    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["queueId"], item_a_id);
    assert_eq!(items[1]["queueId"], helper_b_id);
    assert_eq!(items[1]["waitReason"]["kind"], "usage_limit");
    assert_eq!(items[1]["waitReason"]["providerId"], "claude");
}

async fn enqueue_issue(state: &ServiceState, root: &Path) -> dure_app::QueueItemIdV1 {
    let repo = dure_git_checkout::locate_checkout(root)
        .unwrap()
        .git_common_dir;
    crate::project_catalog::register_project(
        &state.projects_catalog_path,
        "issue-project".into(),
        "Issue project".into(),
        dunce::canonicalize(root).unwrap().to_str().unwrap().into(),
    )
    .unwrap();
    let request = serde_json::from_value(json!({"schemaVersion":1,"claim":{
        "repository":repo,"holder":"coordinator-1","issue":"8"
    }}))
    .unwrap();
    state
        .store
        .put_work_claim(&request, 1, Some(AgentIdV1::new("coordinator-1").unwrap()))
        .await
        .unwrap();
    set_load(
        state,
        Some(ProcessorLoad {
            one_minute: Some(40.0),
            logical_cores: Some(8),
        }),
    );
    let mut start = start_body("q-issue", "codex", "Secret task");
    start["place"] = json!({"kind":"project","projectId":"issue-project"});
    start["interactionPreference"] = json!("native_cli");
    start["parentAgent"] = json!({"agentId":"coordinator-1"});
    let result = call_with_caps(
        state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion":1,"idempotencyKey":"q-issue","issue":"8","start":start
        }),
        vec![CAPABILITY.into(), "work_claim.progress.v1".into()],
    )
    .await
    .unwrap();
    dure_app::QueueItemIdV1::new(result["item"]["queueId"].as_str().unwrap()).unwrap()
}

async fn issue_progress(state: &ServiceState) -> Value {
    let result = crate::work_claim::invoke(
        state,
        "work_claim.progress",
        &json!({"schemaVersion":1}),
        None,
    )
    .await
    .unwrap();
    assert!(!result.to_string().contains("Secret task"));
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    result["items"][0].clone()
}

#[tokio::test]
async fn progress_tracks_an_interrupted_queue_entry_and_the_worker_that_starts() {
    let (_root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    let root = crate::workspace_git::tests::repository().await;
    crate::service_fixture::trust_in_codex(&state.home, root.path());
    let repo = dure_git_checkout::locate_checkout(root.path())
        .unwrap()
        .git_common_dir;
    let id = enqueue_issue(&state, root.path()).await;
    let progress = || issue_progress(&state);
    let waiting = progress().await;
    assert_eq!(waiting["state"], "waiting_for_room", "{waiting}");
    assert_eq!(waiting["owner"], Value::Null);
    assert_eq!(
        waiting["evidence"][1],
        json!({"kind":"queued_start","queueId":id,"reason":"computer_busy","interrupted":false})
    );
    let login = dure_app::QueuedStartWaitReasonV1::SignInRequired {
        provider_id: Some("codex".into()),
        account_name: Some("private-login".into()),
        from_launch: false,
    };
    state
        .store
        .update_queued_agent_start_wait(&id, Some(&login), now_ms().unwrap())
        .await
        .unwrap();
    let blocked = progress().await;
    assert_eq!(blocked["evidence"][1]["reason"], "sign_in_required");
    assert!(!blocked.to_string().contains("private-login"));
    let reason = dure_app::QueuedStartWaitReasonV1::StartBlocked {
        code: "agent_spawn_failed".into(),
        from_launch: true,
    };
    state
        .store
        .update_queued_agent_start_wait(&id, Some(&reason), now_ms().unwrap())
        .await
        .unwrap();
    let stopped = progress().await;
    assert_eq!(stopped["state"], "no_worker", "{stopped}");
    assert_eq!(stopped["owner"], Value::Null);
    assert_eq!(stopped["evidence"][1]["interrupted"], true);
    assert!(launcher.requests().is_empty());
    set_load(&state, None);
    state
        .store
        .update_queued_agent_start_wait(&id, None, now_ms().unwrap())
        .await
        .unwrap();
    agent_start_queue::tick(&state, now_ms().unwrap())
        .await
        .unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let claims = state.store.work_claims(Some(&repo)).await.unwrap().0;
    assert_eq!(claims.len(), 2, "{claims:?}");
    let worker = claims
        .iter()
        .find(|c| c.claim.holder != "coordinator-1")
        .unwrap();
    assert_eq!(worker.claim.issue.as_deref(), Some("8"));
    assert_eq!(worker.claim.session_id.as_ref(), Some(&worker.claim.holder));
    assert!(worker.claim.workspace_id.is_some());
    assert!(state.store.queued_agent_starts().await.unwrap().is_empty());
    // The fake launcher starts no Host. A receipt alone cannot prove liveness.
    let started = progress().await;
    assert_eq!(started["state"], "unknown", "{started}");
    assert_eq!(started["owner"], Value::Null);
    assert!(
        started["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "run")
    );
    let agent = worker.agent_id.as_ref().unwrap();
    assert_running(&state, agent).await;
}

async fn assert_running(state: &ServiceState, agent: &AgentIdV1) {
    use dure_app::DomainStore;
    let auth = state
        .store
        .agent_checkpoint_binding_authority(agent)
        .await
        .unwrap()
        .unwrap();
    let mut runtime = crate::host_pass::tests::resting(1);
    runtime["terminal_epoch"] = json!(auth.terminal_epoch);
    runtime["activity"] = json!("working");
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(crate::service_fixture::PROBE_RECEIPT),
        json!({"results":[{
            "sessionId":auth.binding.session_id,"workspaceId":auth.runtime_workspace_id,
            "runnerPrincipal":auth.runner_principal,"runnerInstance":auth.runner_instance,
            "hostInstanceId":auth.host_instance_id,"channelEpoch":auth.channel_epoch,
            "terminalEpoch":auth.terminal_epoch,"status":"healthy","agentRuntimeState":runtime
        }]})
        .to_string(),
    )
    .unwrap();
    let running = issue_progress(state).await;
    assert_eq!(running["state"], "running", "{running}");
    assert_eq!(running["owner"], json!(agent));
}

#[tokio::test]
async fn an_unconfirmed_first_prompt_still_claims_the_queued_issue_once() {
    use dure_app::{AgentSpawnJournalStateV1, AgentStartQueueStore};
    let (_root, mut state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    state.credential_aware_workflow_launcher = Arc::new(new_agent_tests::StartedLauncher(
        launcher,
        crate::workflow_launch::LaunchPromptObservation::InputRequired(None),
    ));
    let root = crate::workspace_git::tests::repository().await;
    crate::service_fixture::trust_in_codex(&state.home, root.path());
    let id = enqueue_issue(&state, root.path()).await;
    let entry = state.store.queued_agent_start(&id).await.unwrap().unwrap();
    let item = entry.as_ready().unwrap();
    assert_eq!(issue_progress(&state).await["state"], "waiting_for_room");
    set_load(&state, None);
    agent_start_queue::tick(&state, now_ms().unwrap())
        .await
        .unwrap();
    let receipt = state
        .store
        .agent_spawn_receipt_by_idempotency_key("q-issue")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        receipt.state,
        AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    assert!(state.store.queued_agent_starts().await.unwrap().is_empty());
    assert_running(&state, &receipt.plan.agent_id).await;
    let claims = state.store.work_claims(None).await.unwrap().0;
    assert_eq!(claims.len(), 2);
    let worker = claims
        .iter()
        .find(|c| c.agent_id.as_ref() == Some(&receipt.plan.agent_id))
        .unwrap();
    assert_eq!(worker.claim.issue.as_deref(), Some("8"));
    let claim = &worker.claim;
    state
        .store
        .release_work_claim(&claim.repository, &claim.holder)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .finish_queued_agent_start(item, &receipt)
        .await
        .unwrap();
    assert_eq!(issue_progress(&state).await["state"], "no_worker");

    // Reconcile a receipt recorded before queue removal, after the worker
    // has already described its own work.
    state
        .store
        .enqueue_agent_start(&id, &item.idempotency_key, &item.request, None, 1)
        .await
        .unwrap();
    let mut specific = claim.clone();
    specific.paths.push("src/**".into());
    let request = serde_json::from_value(json!({"schemaVersion":1,"claim":specific})).unwrap();
    state
        .store
        .put_work_claim(&request, now_ms().unwrap(), worker.agent_id.clone())
        .await
        .unwrap();
    let claimed = state.store.work_claims(None).await.unwrap().0;
    agent_start_queue::tick(&state, now_ms().unwrap())
        .await
        .unwrap();
    assert!(state.store.queued_agent_starts().await.unwrap().is_empty());
    assert_eq!(state.store.work_claims(None).await.unwrap().0, claimed);
}

enum FolderStart {
    Automatic,
    StartNowThenRestart,
    Reconcile,
}

async fn folder_answer(outcome: &str, start: FolderStart, launch: LaunchOutcome) -> Value {
    use crate::folder_questions;
    use crate::service_fixture::{make_fixture_mutation_authority, reopen_fixture_service_state};

    let (_root, mut state, launcher, _) = queue_backend(vec![launch.clone()]).await;
    let root = crate::workspace_git::tests::repository().await;
    let id = enqueue_issue(&state, root.path()).await;
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
        state.home.clone(),
        state.store.clone(),
        Arc::new(QueueTestLaunchPreparer::new(&state.home, true)),
    ));
    let app = state.folder_questions.changes().feed();
    if matches!(start, FolderStart::StartNowThenRestart) {
        call(
            &state,
            START_NOW_OPERATION,
            json!({"schemaVersion":1,"queueId":id}),
        )
        .await
        .unwrap();
    } else {
        if matches!(start, FolderStart::Reconcile) {
            // The journal recorded the question before the queue could finish.
            let entry = state.store.queued_agent_start(&id).await.unwrap().unwrap();
            let request = &entry.as_ready().unwrap().request;
            let authority = BackendRequestAuthority {
                backend_id: state.descriptor.backend_id.clone(),
                generation: state.descriptor.generation.clone(),
            };
            crate::agent_start::start(
                &state,
                &authority,
                crate::agent_start::Source::DesktopOrCli,
                &request.start_body,
            )
            .await
            .unwrap();
        }
        set_load(&state, None);
        agent_start_queue::tick(&state, now_ms().unwrap())
            .await
            .unwrap();
    }
    let questions = folder_questions::list(&state, &json!({"schemaVersion":1}))
        .await
        .unwrap();
    assert_eq!(
        questions["questions"].as_array().unwrap().len(),
        1,
        "{questions}"
    );
    assert!(launcher.requests().is_empty());
    assert!(state.store.queued_agent_starts().await.unwrap().is_empty());
    let waiting = issue_progress(&state).await;
    assert_eq!(waiting["state"], "waiting_for_room", "{waiting}");
    assert_eq!(
        waiting["evidence"][1],
        json!({
            "kind":"queued_start","queueId":id,"reason":"folder_unavailable","interrupted":false
        })
    );
    assert_eq!(state.store.work_claims(None).await.unwrap().0.len(), 1);
    assert!(
        state
            .store
            .remove_queued_agent_start(&id)
            .await
            .unwrap()
            .is_none()
    );
    drop(app);
    if matches!(start, FolderStart::StartNowThenRestart) {
        state.phone_hub.shutdown().await;
        state.store.close().await;
        state.descriptor.generation = "restarted-generation".into();
        let (mut reopened, next) =
            reopen_fixture_service_state(&state, state.store.database_path()).await;
        make_fixture_mutation_authority(&mut reopened);
        reopened
            .phone_hub
            .host(std::sync::Weak::new())
            .await
            .unwrap();
        next.outcomes.lock().unwrap().push_back(launch);
        reopened.credential_aware_workflow_launcher = Arc::new(new_agent_tests::StartedLauncher(
            next,
            crate::workflow_launch::LaunchPromptObservation::TakenUp,
        ));
        state = reopened;
        folder_questions::forget_ended(&state).await.unwrap();
        assert_eq!(issue_progress(&state).await, waiting);
    }
    if outcome == "go_on" {
        crate::service_fixture::trust_in_codex(&state.home, root.path());
    }
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let body = json!({
        "schemaVersion":1, "operationId":questions["questions"][0]["operationId"], "outcome":outcome
    });
    let answer = folder_questions::settle(&state, &authority, &body)
        .await
        .unwrap();
    let receipt: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(answer["receipt"].clone()).unwrap();
    assert!(state.store.held_agent_starts().await.unwrap().is_empty());
    assert!(
        state
            .store
            .queued_issue_starts(None)
            .await
            .unwrap()
            .is_empty()
    );
    let claims = state.store.work_claims(None).await.unwrap().0;
    if answer["receipt"]["state"] == "succeeded" {
        assert_running(&state, &receipt.plan.agent_id).await;
        assert_eq!(claims.len(), 2);
    } else {
        assert_eq!(issue_progress(&state).await["state"], "no_worker");
        assert_eq!(claims.len(), 1);
    }
    folder_questions::settle_held(&state, &receipt)
        .await
        .unwrap();
    assert_eq!(state.store.work_claims(None).await.unwrap().0, claims);
    answer["receipt"].clone()
}

#[tokio::test]
async fn trusting_the_folder_starts_the_queued_issue_worker() {
    let receipt = folder_answer("go_on", FolderStart::Automatic, LaunchOutcome::Succeed).await;
    assert_eq!(receipt["state"], "succeeded");
}

#[tokio::test]
async fn reconciling_an_existing_folder_question_keeps_the_issue() {
    let receipt = folder_answer("go_on", FolderStart::Reconcile, LaunchOutcome::Succeed).await;
    assert_eq!(receipt["state"], "succeeded");
}

#[tokio::test]
async fn the_folder_question_keeps_the_issue_across_a_backend_restart() {
    let receipt = folder_answer(
        "go_on",
        FolderStart::StartNowThenRestart,
        LaunchOutcome::Succeed,
    )
    .await;
    assert_eq!(receipt["state"], "succeeded");
}

#[tokio::test]
async fn declining_the_folder_leaves_no_issue_worker() {
    let receipt = folder_answer("end", FolderStart::Automatic, LaunchOutcome::Succeed).await;
    assert_eq!(receipt["terminalCode"], crate::folder_questions::DECLINED);
}

#[tokio::test]
async fn a_failed_launch_after_trust_leaves_no_issue_worker() {
    let receipt = folder_answer(
        "go_on",
        FolderStart::Automatic,
        LaunchOutcome::Fail("launch_failed"),
    )
    .await;
    assert_eq!(
        receipt["recovery"]["error_code"], "launch_failed",
        "{receipt}"
    );
}

async fn ask_bridge(
    bridge: Arc<dyn AgentSpawnBackend>,
    kind: Ask,
    body: Value,
    permission: PhonePermission,
) -> Result<Value, Failure> {
    tokio::task::spawn_blocking(move || {
        bridge.request(
            kind,
            body,
            None,
            Duration::from_secs(30),
            if kind.is_write() {
                Asks::Writes(&permission)
            } else {
                Asks::Reads
            },
        )
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn queued_issue_is_restored_on_desktop_get_and_remove_only_in_the_enqueue_envelope() {
    let (_root, state, _, _) = queue_backend(vec![]).await;
    let root = crate::workspace_git::tests::repository().await;
    let id = enqueue_issue(&state, root.path()).await;
    let body = json!({"schemaVersion":1,"queueId":id});
    let detail = call(&state, GET_OPERATION, body.clone()).await.unwrap();
    let removed = call(&state, REMOVE_OPERATION, body).await.unwrap();
    assert_eq!(removed["restore"], detail["item"]["restore"]);
    assert_eq!(removed["restore"]["issue"], "8");
    assert!(removed["restore"]["start"].get("issue").is_none());
}

#[tokio::test]
async fn phone_queue_undo_restores_the_waiting_issue_without_sending_it_to_the_phone() {
    let (_root, state, _, _) = queue_backend(vec![]).await;
    let state = Arc::new(state);
    let root = crate::workspace_git::tests::repository().await;
    let id = enqueue_issue(&state, root.path()).await;
    let bridge: Arc<dyn AgentSpawnBackend> =
        Arc::new(crate::phone_hub::test_support::new_agents(&state));
    let ask = |kind, body| ask_bridge(Arc::clone(&bridge), kind, body, PhonePermission::always());
    let body = json!({"schemaVersion":1,"queueId":id});
    let detail = ask(Ask::QueueGet, body.clone()).await.unwrap();
    assert!(detail["item"].get("restore").is_none());
    assert!(detail["item"].get("issue").is_none());
    assert_eq!(issue_progress(&state).await["state"], "waiting_for_room");
    let removed = ask(Ask::QueueRemove, body).await.unwrap();
    assert!(removed.get("restore").is_none());
    assert!(removed.get("issue").is_none());
    assert_eq!(issue_progress(&state).await["state"], "no_worker");
    let undone = ask(
        Ask::QueueUndo,
        json!({"schemaVersion":1,"idempotencyKey":"undo-issue","undoToken":removed["undoToken"]}),
    )
    .await
    .unwrap();
    assert!(undone["item"].get("issue").is_none());
    assert!(undone["item"].get("restore").is_none());
    let progress = issue_progress(&state).await;
    assert_eq!(progress["state"], "waiting_for_room", "{progress}");
    assert_eq!(
        progress["evidence"][1]["queueId"],
        undone["item"]["queueId"]
    );
}

#[tokio::test]
async fn phone_queue_lists_gets_without_restore_reorders_removes_and_undoes_idempotently() {
    let (_root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    let state = Arc::new(state);
    assert!(crate::phone_hub::test_support::new_agents(&state).queue_offered());

    // Start with a looser provider default (`bypass_approvals`) before enqueueing an
    // inherited-permission item, then tighten it before phone Remove + Undo.
    let codex = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 0,
                idempotency_key: "phone-queue-defaults-wide".into(),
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

    // Enqueue two desktop items, the first with inherited permissions so we can
    // prove phone Undo preserves `permissionInherited` and never widens it.
    let mut queued_ids = Vec::new();
    for (idx, title) in ["First task", "Second task"].iter().enumerate() {
        let body = json!({
            "schemaVersion": 1,
            "idempotencyKey": format!("desktop-queue-{idx}"),
            "permissionInherited": idx == 0,
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": format!("desktop-queue-{idx}"),
                "note": format!("Do {title} carefully"),
                "name": title,
                "providerId": "codex",
                "place": { "kind": "no_project" },
            },
        });
        let enqueued = call(&state, ENQUEUE_OPERATION, body).await.unwrap();
        queued_ids.push(enqueued["item"]["queueId"].as_str().unwrap().to_string());
    }

    let bridge: Arc<dyn AgentSpawnBackend> =
        Arc::new(crate::phone_hub::test_support::new_agents(&state));

    // List returns both items in FIFO order.
    let listed = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueList,
        json!({ "schemaVersion": 1 }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["queueId"], queued_ids[0]);
    assert_eq!(items[1]["queueId"], queued_ids[1]);

    // Get returns full note and strips internal desktop `restore`.
    let detail = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueGet,
        json!({ "schemaVersion": 1, "queueId": queued_ids[0] }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(detail["item"]["note"], "Do First task carefully");
    assert!(detail["item"].get("restore").is_none());

    // Reorder moves second item to front.
    let moved = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueReorder,
        json!({ "schemaVersion": 1, "queueId": queued_ids[1], "move": "first" }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(moved["position"], 1);
    assert_eq!(moved["items"][0]["queueId"], queued_ids[1]);

    // Tighten provider default before removing the inherited-permission item (#1 is now #2).
    state
        .store
        .put_provider_launch_defaults(
            &ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 1,
                idempotency_key: "phone-queue-defaults-tight".into(),
                defaults: [(
                    codex,
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::RequireApprovals),
                )]
                .into(),
            },
            200,
        )
        .await
        .unwrap();

    // Remove item 0 (currently position 2) -> strips `restore`, returns `undoToken`.
    let removed = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueRemove,
        json!({ "schemaVersion": 1, "queueId": queued_ids[0] }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert!(removed.get("restore").is_none());
    let undo_token = removed["undoToken"].as_str().unwrap().to_string();

    // Lost-answer retry of the same Remove within the 10-minute window returns
    // the exact same answer and Undo token instead of losing the task.
    let removed_again = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueRemove,
        json!({ "schemaVersion": 1, "queueId": queued_ids[0] }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(removed_again, removed);

    // Revoked phone cannot Undo.
    let revoked = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::told_by(|| false),
    )
    .await
    .unwrap_err();
    assert_eq!(revoked.code, "phone_not_paired");

    // Undo restores the item, preserves `permissionInherited`, and does not widen permissions.
    let undone = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    let restored_id = undone["item"]["queueId"].as_str().unwrap().to_string();
    assert_eq!(undone["item"]["permissionMode"], "require_approvals");
    let stored = state
        .store
        .queued_agent_start(&dure_app::QueueItemIdV1::new(&restored_id).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(stored.as_ready().unwrap().request.permission_inherited);

    // Lost-answer retry with the EXACT SAME idempotencyKey converges idempotently.
    let retried = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(retried["item"]["queueId"], restored_id);

    // After a backend restart (fresh bridge with empty in-memory undo table),
    // retrying the same Undo answers from the persisted queue item itself.
    let restarted_bridge: Arc<dyn AgentSpawnBackend> =
        Arc::new(crate::phone_hub::test_support::new_agents(&state));
    let retried_after_restart = ask_bridge(
        Arc::clone(&restarted_bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(retried_after_restart["item"]["queueId"], restored_id);
    assert!(retried_after_restart["item"].get("restore").is_none());

    // A different idempotencyKey for the already-used undoToken is refused.
    let second_key = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-2", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap_err();
    assert_eq!(second_key.code, "agent_start_queue_not_found");

    // The un-tightened item (#2, originally captured under bypass_approvals) is
    // refused by Start now with `permission_removed`.
    let blocked = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueStartNow,
        json!({ "schemaVersion": 1, "queueId": queued_ids[1] }),
        PhonePermission::always(),
    )
    .await
    .unwrap_err();
    assert_eq!(blocked.code, "agent_start_queue_start_blocked");
    assert_eq!(
        blocked
            .details
            .as_ref()
            .and_then(|d| d.pointer("/waitReason/kind"))
            .and_then(Value::as_str),
        Some("permission_removed")
    );

    // Start now on the Undo'd item (tightened to require_approvals) launches
    // cleanly and returns a compact phone response without internal receipt blobs.
    let started = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueStartNow,
        json!({ "schemaVersion": 1, "queueId": restored_id }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(started["queueId"], restored_id);
    assert_eq!(started["alreadyStarted"], false);
    assert!(started["agentId"].as_str().is_some());
    assert!(started.get("started").is_none());
    assert_eq!(launcher.requests().len(), 1);

    // After the Undo'd item has already started AND the backend restarts, a late
    // Undo retry still converges as `alreadyStarted: true` instead of `not_found`.
    let late_retry = ask_bridge(
        restarted_bridge,
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(late_retry["alreadyStarted"], true);
    assert_eq!(late_retry["queueId"], restored_id);
    assert_eq!(late_retry["agentId"], started["agentId"]);
}

#[tokio::test]
async fn memory_guard_queues_only_when_memory_critical_ignores_load_and_unknown_and_paces_drain() {
    use dure_app::AGENT_START_QUEUE_MEMORY_GUARD_CAPABILITY as MEMORY_GUARD_CAP;

    const GIB: u64 = 1024 * 1024 * 1024;
    let (_root, state, launcher, _) =
        queue_backend(vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed]).await;
    let caps = vec![CAPABILITY.into(), MEMORY_GUARD_CAP.into()];

    // Missing capability is refused when `onlyWhenMemoryShort` is sent.
    let missing = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-no-cap",
            "onlyWhenMemoryShort": true,
            "start": start_body("mem-no-cap", "codex", "Need cap"),
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(missing.code, "backend_capability_required");

    // Load alone ("critical" CPU load, normal memory) MUST NOT hold an agent start.
    set_load(
        &state,
        Some(ProcessorLoad {
            one_minute: Some(47.0),
            logical_cores: Some(16),
        }),
    );
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(16 * GIB),
            physical_memory_bytes: Some(48 * GIB),
            linux_full_avg10: None,
        }),
    );
    let load_only = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-load-only",
            "onlyWhenMemoryShort": true,
            "start": start_body("mem-load-only", "codex", "Go under load"),
        }),
        caps.clone(),
    )
    .await
    .unwrap();
    assert_eq!(load_only["queued"], false);

    // Unreadable memory ("unknown") MUST let the start go ahead.
    set_memory(&state, Some(MemoryPressure::default()));
    let unreadable = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-unknown",
            "onlyWhenMemoryShort": true,
            "start": start_body("mem-unknown", "codex", "Go when unknown"),
        }),
        caps.clone(),
    )
    .await
    .unwrap();
    assert_eq!(unreadable["queued"], false);

    // Elevated memory (42%) MUST NOT hold the start.
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(20 * GIB),
            physical_memory_bytes: Some(48 * GIB),
            linux_full_avg10: None,
        }),
    );
    let elevated = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-elevated",
            "onlyWhenMemoryShort": true,
            "start": start_body("mem-elevated", "codex", "Go when elevated"),
        }),
        caps.clone(),
    )
    .await
    .unwrap();
    assert_eq!(elevated["queued"], false);

    // Queue one regular --when-room item first so automatic memory items sit at #2 and #3.
    let regular = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "regular-1",
            "start": start_body("regular-1", "codex", "Regular queued work"),
        }),
    )
    .await
    .unwrap();
    assert_eq!(regular["item"]["position"], 1);

    // Critical memory (50% compressor share): automatic agent starts wait in line.
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(24 * GIB),
            physical_memory_bytes: Some(48 * GIB),
            linux_full_avg10: None,
        }),
    );
    let queued_1 = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-auto-1",
            "onlyWhenMemoryShort": true,
            "start": start_body("mem-auto-1", "codex", "Wait for memory 1"),
        }),
        caps.clone(),
    )
    .await
    .unwrap();
    assert_eq!(queued_1["queued"], true);
    assert_eq!(queued_1["item"]["position"], 2);
    assert_eq!(queued_1["item"]["waitReason"]["kind"], "computer_busy");
    assert_eq!(queued_1["item"]["waitReason"]["memoryCritical"], true);
    assert!(queued_1["item"]["waitReason"].get("loadCritical").is_none());

    let queued_2 = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-auto-2",
            "onlyWhenMemoryShort": true,
            "start": start_body("mem-auto-2", "codex", "Wait for memory 2"),
        }),
        caps.clone(),
    )
    .await
    .unwrap();
    assert_eq!(queued_2["queued"], true);
    assert_eq!(queued_2["item"]["position"], 3);

    // Different prompt under the same idempotency key is refused.
    let conflict = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-auto-1",
            "onlyWhenMemoryShort": true,
            "start": start_body("mem-auto-1", "codex", "Different prompt"),
        }),
        caps.clone(),
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.code, "agent_spawn_idempotency_conflict");

    // While memory is still critical, tick launches nothing.
    let now = now_ms().unwrap();
    agent_start_queue::tick(&state, now).await.unwrap();
    assert_eq!(launcher.requests().len(), 0);

    // Now memory recovers, while CPU load stays critical (47 on 16 cores)!
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(16 * GIB),
            physical_memory_bytes: Some(48 * GIB),
            linux_full_avg10: None,
        }),
    );

    // Repeating the same key BEFORE tick launches it still returns the exact same place (#2).
    let retry_same = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-auto-1",
            "onlyWhenMemoryShort": true,
            "start": start_body("mem-auto-1", "codex", "Wait for memory 1"),
        }),
        caps.clone(),
    )
    .await
    .unwrap();
    assert_eq!(retry_same["queued"], true);
    assert_eq!(retry_same["item"]["queueId"], queued_1["item"]["queueId"]);
    assert_eq!(retry_same["item"]["position"], 2);

    // Tick under critical CPU load + normal memory: regular --when-room stays waiting for load,
    // while memory-only starts pace one per tick so they are never held by load alone.
    agent_start_queue::tick(&state, now + 1_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    let after_first_tick = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let remaining: Vec<&str> = after_first_tick["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["idempotencyKey"].as_str().unwrap())
        .collect();
    assert_eq!(remaining, vec!["regular-1", "mem-auto-2"]);

    // Once mem-auto-1 has started, repeating its key returns `queued: false` so CLI reads its receipt.
    let after_launch = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-auto-1",
            "onlyWhenMemoryShort": true,
            "start": start_body("mem-auto-1", "codex", "Wait for memory 1"),
        }),
        caps,
    )
    .await
    .unwrap();
    assert_eq!(after_launch["queued"], false);

    // Second tick under critical CPU load + normal memory starts mem-auto-2 too.
    agent_start_queue::tick(&state, now + 2_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 2);
}

#[tokio::test]
async fn memory_guard_names_up_to_three_resting_direct_reports_without_waking_them() {
    use dure_app::AGENT_START_QUEUE_MEMORY_GUARD_CAPABILITY as MEMORY_GUARD_CAP;

    const GIB: u64 = 1024 * 1024 * 1024;
    let (_root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed; 7]).await;
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };

    let spawn_one = |key: String, name: &'static str, parent: Option<String>| {
        let state = &state;
        let authority = &authority;
        async move {
            let mut body = json!({
                "schemaVersion": 1,
                "idempotencyKey": key,
                "note": format!("Work for {name}"),
                "name": name,
                "providerId": "codex",
                "place": { "kind": "no_project" },
                "permissionOverride": "require_approvals",
            });
            if let Some(parent_id) = parent {
                body["parentAgent"] = json!({ "agentId": parent_id });
                body["startedByAgent"] = json!(true);
            }
            let res = crate::agent_start::start(
                state,
                authority,
                crate::agent_start::Source::DesktopOrCli,
                &body,
            )
            .await
            .unwrap();
            AgentIdV1::new(res["receipt"]["plan"]["agentId"].as_str().unwrap()).unwrap()
        }
    };

    let lead = spawn_one("lead-key".into(), "lead", None).await;
    let other_lead = spawn_one("other-lead-key".into(), "other-lead", None).await;
    let mut own_reports = Vec::new();
    for (idx, name) in ["alpha", "beta", "gamma", "delta"].iter().enumerate() {
        let child = spawn_one(format!("own-{idx}"), name, Some(lead.as_str().to_owned())).await;
        crate::service_fixture::put_to_rest(&state, &child, &format!("rest-own-{idx}")).await;
        own_reports.push(child);
    }
    let unrelated = spawn_one(
        "other-report-key".into(),
        "outsider",
        Some(other_lead.as_str().to_owned()),
    )
    .await;
    crate::service_fixture::put_to_rest(&state, &unrelated, "rest-other").await;

    let launches_before = launcher.requests().len();

    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(25 * GIB),
            physical_memory_bytes: Some(48 * GIB),
            linux_full_avg10: None,
        }),
    );

    // Even with --no-parent (no parentAgent on `start`), `callerClaim` identifies
    // the caller so its own resting reports (capped at 3) are named without waking anyone.
    let queued = call_with_caps(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion": 1,
            "idempotencyKey": "mem-with-resting",
            "onlyWhenMemoryShort": true,
            "callerClaim": { "agentId": lead.as_str() },
            "start": start_body("mem-with-resting", "codex", "Audit metrics"),
        }),
        vec![CAPABILITY.into(), MEMORY_GUARD_CAP.into()],
    )
    .await
    .unwrap();
    assert_eq!(queued["queued"], true);
    let resting = queued["restingAgents"].as_array().unwrap();
    assert_eq!(resting.len(), 3, "capped at 3 resting reports: {queued}");
    let resting_ids: Vec<&str> = resting
        .iter()
        .map(|entry| entry["agentId"].as_str().unwrap())
        .collect();
    for id in &resting_ids {
        assert!(
            own_reports.iter().any(|own| own.as_str() == *id),
            "must only name caller's own reports: {id}"
        );
        assert_ne!(*id, unrelated.as_str());
    }
    // Reading resting agents must NEVER wake or end any agent.
    assert_eq!(launcher.requests().len(), launches_before);
    let listed_resting = crate::agent_runtime_resting::list(&state, &json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let still_resting: BTreeSet<&str> = listed_resting["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["agentId"].as_str())
        .collect();
    for child in &own_reports {
        assert!(
            still_resting.contains(child.as_str()),
            "{child} must stay resting"
        );
    }
}

#[tokio::test]
async fn memory_guard_queues_hand_off_and_completes_it_automatically_when_memory_clears() {
    queued_hand_off(false).await;
}

#[tokio::test]
async fn queued_hand_off_moves_two_workers_once_even_on_recovered_completion() {
    queued_hand_off(true).await;
}

async fn queued_hand_off(with_workers: bool) {
    use dure_app::AGENT_START_QUEUE_MEMORY_GUARD_CAPABILITY as MEMORY_GUARD_CAP;

    const GIB: u64 = 1024 * 1024 * 1024;
    let (root, state, launcher, _) =
        queue_backend(vec![LaunchOutcome::Succeed; 3 + usize::from(with_workers)]).await;
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let caller_res = crate::agent_start::start(
        &state,
        &authority,
        crate::agent_start::Source::DesktopOrCli,
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "handoff-caller",
            "note": "Coordinate work",
            "name": "caller",
            "providerId": "codex",
            "place": { "kind": "no_project" },
            "permissionOverride": "require_approvals",
        }),
    )
    .await
    .unwrap();
    let caller =
        AgentIdV1::new(caller_res["receipt"]["plan"]["agentId"].as_str().unwrap()).unwrap();
    let start_reporter = async |name: &'static str| {
        let reporter_res = crate::agent_start::start(
            &state,
            &authority,
            crate::agent_start::Source::DesktopOrCli,
            &json!({
                "schemaVersion": 1,
                "idempotencyKey": name,
                "note": "Report progress",
                "name": name,
                "providerId": "codex",
                "place": { "kind": "no_project" },
                "permissionOverride": "require_approvals",
                "parentAgent": { "agentId": caller.as_str() },
                "startedByAgent": true,
            }),
        )
        .await
        .unwrap();
        AgentIdV1::new(reporter_res["receipt"]["plan"]["agentId"].as_str().unwrap()).unwrap()
    };
    let reporter = start_reporter("reporter").await;
    let mut workers = Vec::new();
    if with_workers {
        workers.extend([reporter.clone(), start_reporter("worker").await]);
        workers.sort();
    }
    let before = 2 + usize::from(with_workers);

    let brief = "Take over invoice tests\nCheck currency rounding too";
    let mut hand_off_req = json!({
        "schemaVersion": 1,
        "caller": { "agentId": caller.as_str() },
        "retryKey": "ho-1",
        "reporters": [reporter.as_str()],
        "brief": brief,
    });
    if with_workers {
        hand_off_req["workers"] = json!(workers);
    }
    let reserved = crate::agent_compaction::hand_off::apply(&state, &hand_off_req)
        .await
        .unwrap();
    assert_eq!(reserved["state"], "start", "{reserved}");
    let key = reserved["key"].as_str().unwrap().to_string();

    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(25 * GIB),
            physical_memory_bytes: Some(48 * GIB),
            linux_full_avg10: None,
        }),
    );

    let mut body = json!({
        "schemaVersion": 1,
        "idempotencyKey": key,
        "onlyWhenMemoryShort": true,
        "callerClaim": { "agentId": caller.as_str() },
        "handOffReporters": [reporter.as_str()],
        "start": {
            "schemaVersion": 1,
            "idempotencyKey": key,
            "note": brief,
            "place": { "kind": "no_project" },
            "providerId": "codex",
            "permissionOverride": "require_approvals",
            "parentAgent": { "agentId": caller.as_str() },
            "startedByAgent": true,
        },
    });
    let mut caps = vec![CAPABILITY.into(), MEMORY_GUARD_CAP.into()];
    if with_workers {
        body["handOffWorkers"] = json!(workers);
        caps.push("agent_manager.notices.v1".into());
    }
    let queued = call_with_caps(&state, ENQUEUE_OPERATION, body.clone(), caps.clone())
        .await
        .unwrap();
    assert_eq!(queued["queued"], true);
    assert_eq!(queued["item"]["position"], 1);
    assert_eq!(launcher.requests().len(), before);
    let again = call_with_caps(&state, ENQUEUE_OPERATION, body, caps)
        .await
        .unwrap();
    assert_eq!(queued["item"]["queueId"], again["item"]["queueId"]);
    let queue_id = dure_app::queue_id_for_key(&authority.backend_id, &key).unwrap();
    let stored = state
        .store
        .queued_agent_start(&queue_id)
        .await
        .unwrap()
        .unwrap();
    let hand = stored
        .as_ready()
        .unwrap()
        .request
        .hand_off
        .as_ref()
        .unwrap();
    let mut expected = json!({"callerAgentId":caller, "summary":"Take over invoice tests", "reporters":[reporter]});
    if with_workers {
        expected["workers"] = json!(workers);
    }
    assert_eq!(serde_json::to_value(hand).unwrap(), expected);
    assert!(state.store.notice_parents().await.unwrap().is_empty());

    // Repeating the same hand-off while queued yields the same key & place.
    let reserved_again = crate::agent_compaction::hand_off::apply(&state, &hand_off_req)
        .await
        .unwrap();
    assert_eq!(reserved_again["state"], "start");
    assert_eq!(reserved_again["key"], key);

    // Interrupt queue deletion after both moves commit. Recovery must
    // replay the launch receipt without reapplying either move.
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        root.path().join("domain.sqlite").display()
    ))
    .await
    .unwrap();
    if with_workers {
        sqlx::query(
            "CREATE TRIGGER interrupt_finish BEFORE DELETE ON agent_start_queue
            WHEN (SELECT json_array_length(workers_json) FROM agent_hand_offs
                  WHERE request_key = OLD.idempotency_key) = 2
            BEGIN SELECT RAISE(ABORT, 'interrupted'); END",
        )
        .execute(&pool)
        .await
        .unwrap();
    }

    // Memory clears -> queue launches the child and completes the hand-off automatically.
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(12 * GIB),
            physical_memory_bytes: Some(48 * GIB),
            linux_full_avg10: None,
        }),
    );
    let now = now_ms().unwrap();
    agent_start_queue::tick(&state, now).await.unwrap();
    assert_eq!(launcher.requests().len(), before + 1);

    let recent = state.store.recent_hand_off(&caller, 0).await.unwrap();
    let (recipient, summary, _, count) = recent.expect("queued hand-off must complete on launch");
    assert_eq!(summary, "Take over invoice tests");

    assert_eq!(count, workers.len() as i64);
    let to = AgentIdV1::new(&recipient).unwrap();
    let routes = state.store.notice_parents().await.unwrap();
    for worker in &workers {
        assert_eq!(routes.get(worker), Some(&to));
    }
    if with_workers {
        // A recovered completion must respect a subsequent move by the person.
        crate::agent_manager::choose(&state,&json!({
            "schemaVersion":1,"caller":null,"agentIds":[reporter],"managerChoice":{"runParent":true}
        })).await.unwrap();
        assert!(
            state
                .store
                .queued_agent_start(&queue_id)
                .await
                .unwrap()
                .is_some()
        );
        sqlx::query("DROP TRIGGER interrupt_finish")
            .execute(&pool)
            .await
            .unwrap();
        agent_start_queue::tick(&state, now + 1).await.unwrap();
        assert_eq!(launcher.requests().len(), before + 1);
        assert!(
            state
                .store
                .queued_agent_start(&queue_id)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            state.store.hand_off_workers(&caller, &key).await.unwrap(),
            workers
        );
        assert!(
            !state
                .store
                .notice_parents()
                .await
                .unwrap()
                .contains_key(&reporter)
        );
    }

    let replayed = crate::agent_compaction::hand_off::apply(&state, &hand_off_req)
        .await
        .unwrap();
    assert_eq!(replayed["state"], "handed", "{replayed}");
    assert_eq!(replayed["agentId"], recipient);
    assert_eq!(replayed["replay"], true);
}

mod hand_off;

#[tokio::test]
async fn scheduled_run_waits_for_short_memory_while_manual_run_now_starts_immediately() {
    use dure_app::{ScheduleIdV1, ScheduleLaunchStateV1, SchedulePutRequestV1};

    const GIB: u64 = 1024 * 1024 * 1024;
    let (root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed; 3]).await;
    crate::workflow_tests::schedule_runtime_tests::prepare_project(&root, &state).await;

    let schedule_id = ScheduleIdV1::new("nightly-audit").unwrap();
    let put: SchedulePutRequestV1 = serde_json::from_value(json!({
        "schemaVersion": 1,
        "scheduleId": "nightly-audit",
        "expectedRevision": 0,
        "idempotencyKey": "sched-put-1",
        "name": "Nightly audit",
        "enabled": true,
        "expression": "* * * * *",
        "timezone": "UTC",
        "runTemplate": {
            "projectId": "project-1",
            "providerId": "codex",
            "permissionMode": "default",
            "worktree": { "kind": "project_root" },
            "prompt": "Run nightly checks",
        },
    }))
    .unwrap();
    state.store.put_schedule(&put, 60_000).await.unwrap();

    // Critical memory: automatic scheduled occurrence waits in `agent_start_queue`.
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(25 * GIB),
            physical_memory_bytes: Some(48 * GIB),
            linux_full_avg10: None,
        }),
    );
    crate::schedule_runtime::tick(&state, 120_000)
        .await
        .unwrap();
    assert_eq!(launcher.requests().len(), 0);
    let listed = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["title"], "Nightly audit");
    assert_eq!(items[0]["waitReason"]["kind"], "computer_busy");
    assert_eq!(items[0]["waitReason"]["memoryCritical"], true);
    let first_sched_key = items[0]["idempotencyKey"].as_str().unwrap().to_string();

    // Manual Run now (person start) launches IMMEDIATELY even while memory is critical.
    state
        .store
        .run_schedule_once(&schedule_id, 1, "manual-run-1", 121_000)
        .await
        .unwrap();
    crate::schedule_runtime::tick(&state, 121_000)
        .await
        .unwrap();
    assert_eq!(launcher.requests().len(), 1);

    // A second scheduled minute under critical memory also queues without being skipped
    // with `schedule_skipped_folder_question`.
    crate::schedule_runtime::tick(&state, 180_000)
        .await
        .unwrap();
    let listed2 = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let items2 = listed2["items"].as_array().unwrap();
    assert_eq!(items2.len(), 2);
    let second_queue_id = items2[1]["queueId"].as_str().unwrap().to_string();
    let second_sched_key = items2[1]["idempotencyKey"].as_str().unwrap().to_string();

    // Removing the second queued scheduled run marks it cancelled and omits `restore`.
    let removed = call(
        &state,
        REMOVE_OPERATION,
        json!({ "schemaVersion": 1, "queueId": second_queue_id }),
    )
    .await
    .unwrap();
    assert!(removed.get("restore").is_none());
    let (second_occ, _) = state
        .store
        .schedule_occurrence(&second_sched_key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second_occ.launch_state, ScheduleLaunchStateV1::Failed);
    assert_eq!(
        second_occ.error_code.as_deref(),
        Some(crate::schedule_runtime::REMOVED_FROM_QUEUE)
    );

    // Memory clears while CPU load is critical -> queue launches the remaining scheduled run!
    set_load(
        &state,
        Some(ProcessorLoad {
            one_minute: Some(47.0),
            logical_cores: Some(16),
        }),
    );
    set_memory(
        &state,
        Some(MemoryPressure {
            compressed_bytes: Some(14 * GIB),
            physical_memory_bytes: Some(48 * GIB),
            linux_full_avg10: None,
        }),
    );
    agent_start_queue::tick(&state, 181_000).await.unwrap();
    assert_eq!(launcher.requests().len(), 2);
    let (first_occ, _) = state
        .store
        .schedule_occurrence(&first_sched_key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first_occ.launch_state, ScheduleLaunchStateV1::Started);
    assert!(first_occ.operation_id.is_some());
    let empty = call(&state, LIST_OPERATION, json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    assert_eq!(empty["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn private_cloud_queue_entry_is_local_before_waiting() {
    let (_root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    let mut start = start_body("queued-local", "claude", "Check example.lan");
    start["worktree"] = json!({"kind":"cloud"});
    let queued = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion":1,"idempotencyKey":"queued-local","start":start
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        queued["placeNotice"]["why"],
        json!({"reason":"cloud_task_private","line":1,"kind":"private_host"})
    );
    let queued = state.store.queued_agent_starts().await.unwrap();
    let dure_app::QueuedStartEntryV1::Ready(entry) = &queued[0] else {
        panic!("unreadable queued start")
    };
    assert!(entry.request.start_body.get("worktree").is_none());
    assert_next_tick_starts(&state, &launcher).await;
}

#[tokio::test]
async fn private_cloud_legacy_queue_entry_stays_here_and_a_fixed_environment_fails_closed() {
    use dure_app::QueuedStartHost as _;
    let (_root, state, launcher, _) = queue_backend(vec![LaunchOutcome::Succeed]).await;
    let mut start = start_body("legacy-cloud", "codex", "Check example.lan");
    start["worktree"] = json!({"kind":"cloud","environmentId":"fixed"});
    let failure = call(
        &state,
        ENQUEUE_OPERATION,
        json!({
            "schemaVersion":1,"idempotencyKey":"legacy-cloud","start":start
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "cloud_task_private");
    assert!(state.store.queued_agent_starts().await.unwrap().is_empty());
    assert!(launcher.requests().is_empty());

    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let host = super::QueueHost {
        state: &state,
        authority: &authority,
    };
    start["worktree"] = json!({"kind":"cloud"});
    let result = host
        .start_agent(dure_app::QueuedStartSourceV1::DesktopOrCli, start)
        .await
        .unwrap();
    assert_eq!(result["placeNotice"]["why"]["reason"], "cloud_task_private");
    assert_eq!(
        result["receipt"]["plan"]["request"]["worktree"]["kind"],
        "project_root"
    );
    assert_eq!(launcher.requests().len(), 1);
}
