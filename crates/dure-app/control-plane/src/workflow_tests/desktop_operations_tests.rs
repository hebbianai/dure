use super::*;
use crate::backend_log::event::LogField;

#[tokio::test]
async fn projection_deadline_identifies_the_agent_lock_only_in_the_log() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let agent = AgentIdV1::new("agent-0123456789abcdef0123456789abcdef").unwrap();
    tokio::time::pause();
    let _busy = state.agent_operations.acquire(&agent).await;
    let operation = "agent_runtime.projection.inspect";
    let _ = backend_log::take_recorded();
    let response = request_over_test_connection(
        Arc::new(state),
        operation,
        operation,
        json!({ "schemaVersion": 1, "agentId": agent }),
    )
    .await;
    assert_eq!(
        response["error"]["code"],
        "backend_request_deadline_exceeded"
    );
    assert!(!response.to_string().contains("agent_lock"));
    assert!(!response.to_string().contains(agent.as_str()));
    assert!(!response.to_string().contains("desktop_operations_tests.rs"));
    let events = backend_log::take_recorded();
    let deadline = events
        .iter()
        .find(|event| event.name() == "request_deadline_exceeded")
        .unwrap();
    assert_eq!(deadline.field("operation"), Some(&json!(operation)));
    assert_eq!(deadline.field("step"), Some(&json!("agent_lock")));
    assert_eq!(deadline.field("agent"), Some(&json!(agent)));
    assert!(deadline.field("held_ms").and_then(Value::as_u64).unwrap() >= 20_000);
    assert!(
        deadline
            .field("holder")
            .and_then(Value::as_str)
            .is_some_and(|place| place.contains("desktop_operations_tests.rs:"))
    );
}

#[tokio::test]
async fn activity_deadline_identifies_the_snapshot_read_only_in_the_log() {
    use crate::backend_log::event::RequestStep;
    use tokio::io::{AsyncBufReadExt, BufReader};
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let operation = crate::agent_conversation_activity::SUBSCRIBE_OPERATION;
    let mut request = test_request(
        &state,
        operation,
        &[
            "agent_conversation.activity.v1",
            "backend.connection.persistent",
        ],
        json!({ "schemaVersion": 1 }),
    );
    request["connection"] = json!({ "mode": "persistent_v1" });
    let (client, server) = crate::fixture_stream::pair().await;
    let _ = backend_log::take_recorded();
    tokio::time::pause();
    crate::agent_conversation_api::serve_subscription(
        Arc::new(state),
        BufReader::new(server),
        serde_json::from_value(request).unwrap(),
        |_, _| crate::request_execution::during(RequestStep::ActivityPage, std::future::pending()),
        |_, _, _, (): (), _| async { panic!("a timed out subscription cannot stream") },
    )
    .await
    .unwrap();
    let mut line = String::new();
    BufReader::new(client).read_line(&mut line).await.unwrap();
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        response["error"]["code"],
        "backend_request_deadline_exceeded"
    );
    assert!(!line.contains("activity_page"));
    let events = backend_log::take_recorded();
    let deadline = events
        .iter()
        .find(|event| event.name() == "request_deadline_exceeded")
        .unwrap();
    assert_eq!(deadline.field("step"), Some(&json!("activity_page")));
    assert_eq!(deadline.field("holder"), Some(&Value::Null));
}

#[test]
fn deadline_names_cover_other_clients_and_only_known_operations() {
    for operation in [
        "agent_conversation.activity.subscribe",
        "agent_runtime.projection.inspect",
        "agent_unfinished.list",
        "orchestration.invoke",
        "schedule.run_once",
        "apps.list",
        "agent_spawn.queue.list",
    ] {
        assert_eq!(
            crate::deadline_operation::named(operation).value(),
            operation
        );
    }
    for unknown in ["unknown.secret.path", "schedule.private", "apps.list\n"] {
        assert_eq!(crate::deadline_operation::named(unknown).value(), "other");
    }
}

/// The desktop's list of what it sends here (`operation_capability.rs`).
const LIST: &str =
    include_str!("../../../../../src-tauri/src/dure_backend_transport/operations.json");

/// Each is sent once, as the desktop sends it: under its name, asking for the
/// capability the list gives it. The body is empty, so an operation answers
/// that it can't read it. None may be one this backend does not have.
#[tokio::test]
async fn this_backend_has_every_operation_the_desktop_sends() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    // The desktop answers a notice only to a backend that told it one.
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    let list: BTreeMap<String, BTreeMap<String, String>> = serde_json::from_str(LIST).unwrap();
    let mut sent = 0;
    for (sender, operations) in list {
        for (operation, capability) in operations {
            let name = format!("{sender}: {operation}");
            assert_eq!(
                crate::deadline_operation::named(&operation).value(),
                operation,
                "{name}"
            );
            let mut request =
                orchestration_backend_request(&state, &format!("desktop-{sent}"), "", Value::Null);
            request.operation = operation;
            request.expected.required_capabilities = vec![capability];
            request.body = json!({});
            let answer = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                dispatch(&state, &request),
            )
            .await
            .unwrap_or_else(|_| panic!("{name} did not answer"));
            if let Err(error) = answer {
                // The last one would mean that nothing was asked of the
                // operation: each has a refusal of its own for such a body.
                let not_asked = [
                    "backend_operation_unsupported",
                    "backend_expectation_mismatch",
                    "backend_request_invalid",
                ];
                assert!(
                    !not_asked.contains(&error.code.as_str()),
                    "{name}: {}",
                    error.code
                );
            }
            sent += 1;
        }
    }
    assert!(sent > 80, "{sent}");
}

/// Dure Tag's names, retired in #2969. An app or CLI from before then may
/// still ask for them, so they never come back with another meaning: this
/// backend advertises neither, and refuses the Slack operation as it refuses
/// any capability it doesn't have.
#[tokio::test]
async fn dure_tags_retired_names_are_refused_and_never_advertised() {
    for retired in ["plugin.slack", "slack.connector.v1"] {
        assert!(
            !control_plane_capabilities()
                .iter()
                .any(|name| name == retired),
            "{retired}"
        );
    }
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let mut request = orchestration_backend_request(&state, "desktop-dure-tag", "", Value::Null);
    request.operation = "slack.connector".into();
    request.expected.required_capabilities = vec!["slack.connector.v1".into()];
    request.body = json!({ "schemaVersion": 1, "kind": "list" });
    let refused = dispatch(&state, &request)
        .await
        .err()
        .map(|error| error.code);
    assert_eq!(refused.as_deref(), Some("backend_expectation_mismatch"));
}
