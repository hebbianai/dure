use dure_backend_client::local_stream::LocalStream;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::{Duration, timeout};

use super::*;

async fn turn_request(state: &Arc<ServiceState>, operation: &str, body: Value) -> Value {
    request_over_test_connection(Arc::clone(state), operation, "heavy_turn.v1", body).await
}

struct TurnClient {
    reader: BufReader<LocalStream>,
    served: tokio::task::JoinHandle<io::Result<()>>,
}

impl TurnClient {
    async fn open(state: &Arc<ServiceState>, request_id: &str, body: Value) -> (Self, Value) {
        let request = json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": BACKEND_REQUEST_KIND,
            "requestId": request_id,
            "operation": "heavy_turn.acquire",
            "expected": {
                "backendId": state.descriptor.backend_id,
                "generation": state.descriptor.generation,
                "protocol": {
                    "minimum": { "major": 1, "minor": 0 },
                    "maximum": { "major": 1, "minor": 0 }
                },
                "requiredCapabilities": ["heavy_turn.v1", "backend.connection.persistent"]
            },
            "body": body,
            "connection": { "mode": "persistent_v1" }
        });
        let (client, server) = crate::fixture_stream::pair().await;
        let served = tokio::spawn(handle_connection(Arc::clone(state), server.into()));
        let mut reader = BufReader::new(client);
        reader
            .get_mut()
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        timeout(Duration::from_secs(5), reader.read_line(&mut line))
            .await
            .expect("initial turn response")
            .unwrap();
        let first: Value = serde_json::from_str(&line).unwrap();
        (Self { reader, served }, first)
    }

    async fn next_frame(&mut self) -> Value {
        let mut line = String::new();
        timeout(Duration::from_secs(5), self.reader.read_line(&mut line))
            .await
            .expect("next turn frame")
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    async fn close(self) {
        drop(self.reader);
        self.served.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn heavy_turns_run_in_fifo_order_and_release_when_connection_drops() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.heavy_turns = Arc::new(crate::heavy_turn::HeavyTurns::with_hardware(
        crate::heavy_turn::HardwareProfile {
            logical_cores: Some(4),
            physical_memory_bytes: Some(8 * 1024 * 1024 * 1024),
        },
        Some(1),
    ));
    let state = Arc::new(state);

    let (first, first_reply) = TurnClient::open(
        &state,
        "req-1",
        json!({ "schemaVersion": 1, "command": "cargo test", "holder": "worker-1" }),
    )
    .await;
    assert_eq!(first_reply["kind"], BACKEND_RESPONSE_KIND, "{first_reply}");
    assert_eq!(first_reply["result"]["state"], "granted");
    let first_id = first_reply["result"]["turnId"].as_str().unwrap().to_owned();

    // A nested turn using the active outer turn ID runs immediately without queuing.
    let (nested, nested_reply) = TurnClient::open(
        &state,
        "req-nested",
        json!({
            "schemaVersion": 1,
            "command": "pnpm test",
            "parentTurnId": first_id,
        }),
    )
    .await;
    assert_eq!(nested_reply["result"]["state"], "inherited");
    assert_eq!(nested_reply["result"]["turnId"], first_id);
    nested.close().await;

    let (mut second, second_reply) = TurnClient::open(
        &state,
        "req-2",
        json!({ "schemaVersion": 1, "command": "pnpm test", "holder": "worker-2" }),
    )
    .await;
    assert_eq!(second_reply["result"]["state"], "waiting");
    assert_eq!(second_reply["result"]["position"], 1);
    assert_eq!(second_reply["result"]["ahead"], 1);
    assert_eq!(second_reply["result"]["running"][0]["holder"], "worker-1");

    let (third, third_reply) = TurnClient::open(
        &state,
        "req-3",
        json!({ "schemaVersion": 1, "command": "vitest", "holder": "worker-3" }),
    )
    .await;
    assert_eq!(third_reply["result"]["state"], "waiting");
    assert_eq!(third_reply["result"]["position"], 2);
    assert_eq!(third_reply["result"]["ahead"], 2);

    // Inspect running and waiting via heavy_turn.list.
    let listed = turn_request(&state, "heavy_turn.list", json!({ "schemaVersion": 1 })).await;
    assert_eq!(listed["kind"], BACKEND_RESPONSE_KIND, "{listed}");
    assert_eq!(listed["result"]["limit"], 1);
    assert_eq!(listed["result"]["running"].as_array().unwrap().len(), 1);
    assert_eq!(listed["result"]["waiting"].as_array().unwrap().len(), 2);

    // Waiter #3 cancels before its turn: it leaves the queue cleanly.
    third.close().await;
    let listed = turn_request(&state, "heavy_turn.list", json!({ "schemaVersion": 1 })).await;
    assert_eq!(listed["result"]["waiting"].as_array().unwrap().len(), 1);

    // Holder #1 disconnects (exits/crashes): waiter #2 is promoted immediately.
    first.close().await;
    let granted = second.next_frame().await;
    assert_eq!(granted["kind"], "dure.backend.event", "{granted}");
    assert_eq!(granted["event"]["topic"], "heavy_turn.granted");
    assert_eq!(granted["event"]["turnId"], second_reply["result"]["turnId"]);

    second.close().await;
    let empty = turn_request(&state, "heavy_turn.list", json!({ "schemaVersion": 1 })).await;
    assert_eq!(empty["result"]["running"], json!([]));
    assert_eq!(empty["result"]["waiting"], json!([]));
}

#[tokio::test]
async fn heavy_turn_configure_persists_wakes_waiters_and_never_stops_running_turns() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.heavy_turns = Arc::new(
        crate::heavy_turn::HeavyTurns::with_hardware_and_load_for_test(
            crate::heavy_turn::HardwareProfile {
                logical_cores: Some(12),
                physical_memory_bytes: Some(24 * 1024 * 1024 * 1024),
            },
            None,
            Arc::new(|| Some(1.0)),
        ),
    );
    let state = Arc::new(state);

    // Lowering the limit to 1 while 2 are running keeps both running.
    let (first, first_reply) = TurnClient::open(
        &state,
        "req-a",
        json!({ "schemaVersion": 1, "command": "build-1" }),
    )
    .await;
    let (second, second_reply) = TurnClient::open(
        &state,
        "req-b",
        json!({ "schemaVersion": 1, "command": "build-2" }),
    )
    .await;
    assert_eq!(first_reply["result"]["state"], "granted");
    assert_eq!(second_reply["result"]["state"], "granted");

    let lowered = turn_request(
        &state,
        "heavy_turn.configure",
        json!({ "schemaVersion": 1, "limit": 1 }),
    )
    .await;
    assert_eq!(lowered["kind"], BACKEND_RESPONSE_KIND, "{lowered}");
    assert_eq!(lowered["result"]["limit"], 1);
    assert_eq!(lowered["result"]["configuredLimit"], 1);
    assert_eq!(lowered["result"]["runningCount"], 2);

    // Reloading from disk keeps the configured limit.
    let reloaded =
        crate::heavy_turn::HeavyTurns::load(state.canonical_descriptor_path.parent().unwrap());
    let (mut third, third_reply) = TurnClient::open(
        &state,
        "req-c",
        json!({ "schemaVersion": 1, "command": "build-3" }),
    )
    .await;
    assert_eq!(third_reply["result"]["state"], "waiting");

    // Raising the limit to 3 immediately promotes the waiting command.
    let raised = turn_request(
        &state,
        "heavy_turn.configure",
        json!({ "schemaVersion": 1, "limit": 3 }),
    )
    .await;
    assert_eq!(raised["result"]["limit"], 3);
    let granted = third.next_frame().await;
    assert_eq!(granted["event"]["topic"], "heavy_turn.granted");

    // Resetting to null restores the automatic hardware default.
    let reset = turn_request(
        &state,
        "heavy_turn.configure",
        json!({ "schemaVersion": 1, "limit": null }),
    )
    .await;
    assert_eq!(reset["result"]["configuredLimit"], Value::Null);
    assert_eq!(reset["result"]["limit"], 2);

    let reloaded_auto =
        crate::heavy_turn::HeavyTurns::load(state.canonical_descriptor_path.parent().unwrap());
    assert_eq!(reloaded.snapshot()["configuredLimit"], 1);
    assert_eq!(reloaded.snapshot()["limit"], 1);
    assert_eq!(reloaded_auto.snapshot()["configuredLimit"], Value::Null);
    assert!(
        reloaded_auto.snapshot()["limit"].as_u64().unwrap() >= 1
            && reloaded_auto.snapshot()["limit"].as_u64().unwrap()
                <= reloaded_auto.snapshot()["defaultLimit"].as_u64().unwrap()
    );

    first.close().await;
    second.close().await;
    third.close().await;
}

#[tokio::test]
async fn heavy_turn_resolves_caller_agent_name_and_rejects_invalid_requests() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    known_agent(&state, "agent-builder", "project-one").await;
    let state = Arc::new(state);

    let rename = request_over_test_connection(
        Arc::clone(&state),
        "agent_name.set",
        "agent_name.v1",
        json!({ "schemaVersion": 1, "agentId": "agent-builder", "name": "Build Worker" }),
    )
    .await;
    assert_eq!(rename["kind"], BACKEND_RESPONSE_KIND, "{rename}");

    let (client, reply) = TurnClient::open(
        &state,
        "req-named",
        json!({
            "schemaVersion": 1,
            "command": "cargo test",
            "caller": { "agentId": "agent-builder" },
        }),
    )
    .await;
    assert_eq!(reply["result"]["state"], "granted");
    let listed = turn_request(&state, "heavy_turn.list", json!({ "schemaVersion": 1 })).await;
    assert_eq!(listed["result"]["running"][0]["agentId"], "agent-builder");
    assert_eq!(listed["result"]["running"][0]["holder"], "Build Worker");
    client.close().await;

    for (op, body, expected_code) in [
        (
            "heavy_turn.list",
            json!({ "schemaVersion": 2 }),
            "request_invalid",
        ),
        (
            "heavy_turn.configure",
            json!({ "schemaVersion": 1, "limit": 0 }),
            "request_invalid",
        ),
        (
            "heavy_turn.configure",
            json!({ "schemaVersion": 1, "limit": 65 }),
            "request_invalid",
        ),
        (
            "heavy_turn.acquire",
            json!({ "schemaVersion": 1, "command": "pnpm test" }),
            "agent_conversation_subscription_requires_persistent_connection",
        ),
    ] {
        let refused = turn_request(&state, op, body).await;
        assert_eq!(refused["kind"], BACKEND_ERROR_KIND, "{refused}");
        assert_eq!(refused["error"]["code"], expected_code);
        assert_eq!(refused["error"]["details"]["disposition"], "terminal");
    }
}

#[tokio::test]
async fn inherited_turns_bypass_turn_slots_and_staged_backend_reloads_policy_on_authority() {
    // Part 1: inherited nested turns bypass the long-lived turn_slots pool.
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    state.heavy_turns = Arc::new(crate::heavy_turn::HeavyTurns::with_hardware(
        crate::heavy_turn::HardwareProfile {
            logical_cores: Some(4),
            physical_memory_bytes: Some(8 * 1024 * 1024 * 1024),
        },
        Some(1),
    ));
    state.turn_slots = Arc::new(tokio::sync::Semaphore::new(1));
    let state = Arc::new(state);

    let (first, first_reply) = TurnClient::open(
        &state,
        "req-slot-1",
        json!({ "schemaVersion": 1, "command": "cargo test" }),
    )
    .await;
    assert_eq!(first_reply["result"]["state"], "granted");
    let first_id = first_reply["result"]["turnId"].as_str().unwrap().to_owned();

    // Even with zero turn_slots left, a nested turn inherits immediately and closes cleanly.
    let (nested, nested_reply) = TurnClient::open(
        &state,
        "req-slot-nested",
        json!({
            "schemaVersion": 1,
            "command": "pnpm test",
            "parentTurnId": first_id,
        }),
    )
    .await;
    assert_eq!(
        nested_reply["kind"], BACKEND_RESPONSE_KIND,
        "{nested_reply}"
    );
    assert_eq!(nested_reply["result"]["state"], "inherited");
    assert_eq!(nested_reply["result"]["turnId"], first_id);
    nested.close().await;

    // A non-inherited waiter still respects turn_slots capacity and does not leak a queued entry.
    let (saturated, saturated_reply) = TurnClient::open(
        &state,
        "req-slot-full",
        json!({ "schemaVersion": 1, "command": "vitest" }),
    )
    .await;
    assert_eq!(
        saturated_reply["kind"], BACKEND_ERROR_KIND,
        "{saturated_reply}"
    );
    assert_eq!(
        saturated_reply["error"]["code"],
        "backend_subscription_capacity"
    );
    saturated.close().await;
    let listed = turn_request(&state, "heavy_turn.list", json!({ "schemaVersion": 1 })).await;
    assert_eq!(listed["result"]["waiting"], json!([]));

    first.close().await;
    let (after_release, after_reply) = TurnClient::open(
        &state,
        "req-slot-after",
        json!({ "schemaVersion": 1, "command": "cargo test" }),
    )
    .await;
    assert_eq!(after_reply["result"]["state"], "granted");
    after_release.close().await;

    // Part 2: a staged backend loaded before the outgoing generation persists a new limit
    // reloads the policy file once it takes mutation authority.
    let (_staged_root, mut staged, _, _) = fixture(Vec::new()).await;
    let root = staged
        .canonical_descriptor_path
        .parent()
        .unwrap()
        .to_path_buf();
    staged.heavy_turns = Arc::new(crate::heavy_turn::HeavyTurns::load(&root));
    assert!(!staged.is_mutation_authority());

    // Simulate the outgoing generation persisting a limit change while this backend is staged.
    crate::private_record::write(
        &root.join("heavy-turn-policy-v1.json"),
        &json!({ "schemaVersion": 1, "limit": 5 }),
    )
    .unwrap();

    // Before authority, backend admission rejects heavy_turn.list with `recovering`,
    // and HeavyTurns itself does not sync persisted policy until mutation authority holds.
    let staged_ref = Arc::new(staged);
    let before = turn_request(
        &staged_ref,
        "heavy_turn.list",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(before["kind"], BACKEND_ERROR_KIND, "{before}");
    assert_eq!(before["error"]["code"], "recovering");
    staged_ref.heavy_turns.sync_policy_if_authority(&staged_ref);
    assert_eq!(
        staged_ref.heavy_turns.snapshot()["configuredLimit"],
        Value::Null
    );
    let mut staged = Arc::try_unwrap(staged_ref).ok().expect("sole Arc owner");

    // Once activated as mutation authority, the persisted limit is loaded on first use.
    make_fixture_mutation_authority(&mut staged);
    let activated = Arc::new(staged);
    let after = turn_request(&activated, "heavy_turn.list", json!({ "schemaVersion": 1 })).await;
    assert_eq!(after["kind"], BACKEND_RESPONSE_KIND, "{after}");
    assert_eq!(after["result"]["configuredLimit"], 5);
    assert_eq!(after["result"]["limit"], 5);
}

#[test]
fn critical_host_load_caps_auto_limit_to_one_until_load_eases() {
    use crate::heavy_turn::{HardwareProfile, HeavyTurns, TurnInfo, TurnSession, load_level_for};
    use std::sync::atomic::{AtomicBool, Ordering};
    const GIB: u64 = 1024 * 1024 * 1024;
    let hardware = HardwareProfile {
        logical_cores: Some(12),
        physical_memory_bytes: Some(24 * GIB),
    };
    assert_eq!(load_level_for(hardware, Some(12.0)), "normal");
    assert_eq!(load_level_for(hardware, Some(24.0)), "elevated");
    assert_eq!(load_level_for(hardware, Some(24.1)), "critical");
    assert_eq!(load_level_for(hardware, None), "unknown");

    let busy = Arc::new(AtomicBool::new(true));
    let reader_flag = Arc::clone(&busy);
    let turns = Arc::new(HeavyTurns::with_hardware_and_load_for_test(
        hardware,
        None,
        Arc::new(move || {
            Some(if reader_flag.load(Ordering::Relaxed) {
                30.0
            } else {
                6.0
            })
        }),
    ));
    let info = |cmd: &str, now: i64| TurnInfo {
        turn_id: String::new(),
        agent_id: None,
        holder: None,
        command: cmd.into(),
        cwd: None,
        enqueued_at_ms: now,
        started_at_ms: None,
        position: None,
    };
    let (first, _first_session) = turns.enter(info("cargo test", 100), None);
    assert_eq!(first["state"], "granted");
    assert_eq!(first["limit"], 1);

    let (second, second_session) = turns.enter(info("pnpm test", 101), None);
    assert_eq!(second["state"], "waiting");
    assert_eq!(second["hostBusy"], true);
    assert_eq!(second["loadLevel"], "critical");
    let Some(TurnSession::Waiting { mut grant_rx, .. }) = second_session else {
        panic!("second turn must wait under critical load");
    };
    assert!(grant_rx.try_recv().is_err());

    busy.store(false, Ordering::Relaxed);
    turns.poll_busy_promotion();
    assert!(grant_rx.try_recv().is_ok());
}

#[test]
fn entering_turn_promotes_waiters_immediately_once_critical_load_clears() {
    use crate::heavy_turn::{HardwareProfile, HeavyTurns, TurnInfo, TurnSession};
    use std::sync::atomic::{AtomicBool, Ordering};
    const GIB: u64 = 1024 * 1024 * 1024;
    let hardware = HardwareProfile {
        logical_cores: Some(18),
        physical_memory_bytes: Some(36 * GIB),
    };
    assert_eq!(dure_app::default_heavy_turn_limit(hardware), 3);
    let busy = Arc::new(AtomicBool::new(true));
    let reader_flag = Arc::clone(&busy);
    let turns = Arc::new(HeavyTurns::with_hardware_and_load_for_test(
        hardware,
        None,
        Arc::new(move || {
            Some(if reader_flag.load(Ordering::Relaxed) {
                45.0
            } else {
                6.0
            })
        }),
    ));
    let info = |cmd: &str, now: i64| TurnInfo {
        turn_id: String::new(),
        agent_id: None,
        holder: None,
        command: cmd.into(),
        cwd: None,
        enqueued_at_ms: now,
        started_at_ms: None,
        position: None,
    };
    let (first, _first_session) = turns.enter(info("build-1", 100), None);
    assert_eq!(first["state"], "granted");
    let (second, second_session) = turns.enter(info("build-2", 101), None);
    assert_eq!(second["state"], "waiting");
    let Some(TurnSession::Waiting { mut grant_rx, .. }) = second_session else {
        panic!("second turn must wait under critical load");
    };

    busy.store(false, Ordering::Relaxed);
    let (third, _third_session) = turns.enter(info("build-3", 102), None);
    assert!(grant_rx.try_recv().is_ok());
    assert_eq!(third["state"], "granted");
    assert_eq!(third["limit"], 3);
}

#[test]
fn nested_turn_inherits_active_turn_and_stale_parent_does_not() {
    use crate::heavy_turn::{HardwareProfile, HeavyTurns, TurnInfo};
    const GIB: u64 = 1024 * 1024 * 1024;
    let turns = Arc::new(HeavyTurns::with_hardware(
        HardwareProfile {
            logical_cores: Some(4),
            physical_memory_bytes: Some(8 * GIB),
        },
        Some(1),
    ));
    let info = |command: &str, now: i64| TurnInfo {
        turn_id: String::new(),
        agent_id: None,
        holder: None,
        command: command.into(),
        cwd: None,
        enqueued_at_ms: now,
        started_at_ms: None,
        position: None,
    };
    let (reply, outer_session) = turns.enter(info("cargo test", 100), None);
    let outer_id = reply["turnId"].as_str().unwrap().to_owned();
    assert_eq!(reply["state"], "granted");

    let (nested, nested_session) = turns.enter(info("inner", 101), Some(&outer_id));
    assert_eq!(nested["state"], "inherited");
    assert_eq!(nested["turnId"], outer_id);
    assert!(nested_session.is_none());

    let (stale, stale_session) = turns.enter(info("other", 102), Some("turn-stale"));
    assert_eq!(stale["state"], "waiting");
    drop(stale_session);
    drop(outer_session);

    let (fresh, _) = turns.enter(info("later", 200), Some(&outer_id));
    assert_eq!(fresh["state"], "granted");
    assert_ne!(fresh["turnId"], outer_id);
}
