use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::{Duration, timeout};

use super::*;
use crate::agent_change_feed::AgentChangeEvent;

/// One request over the backend wire, as a client sends it.
async fn request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["agent_mute.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

async fn set(
    state: &ServiceState,
    agent: &str,
    muted: bool,
) -> Result<Value, BackendDispatchError> {
    let body = json!({ "schemaVersion": 1, "agentId": agent, "muted": muted });
    request(state, "agent_mute.set", body).await
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn named(agent: &str) -> AgentChangeEvent {
    AgentChangeEvent::Changed(vec![AgentIdV1::new(agent).unwrap()])
}

/// What one client sets, every other hears of and reads (#2247).
#[tokio::test]
async fn a_mute_is_kept_read_back_and_announced_only_when_it_changes() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b", "agent-c"] {
        known_agent(&state, agent, "project-one").await;
    }
    let mut changes = state.agent_mutes.feed();

    assert_eq!(
        set(&state, "agent-a", true).await.unwrap(),
        json!({
            "schemaVersion": 1,
            "mute": { "agentId": "agent-a", "muted": true },
            "changed": true,
        })
    );
    assert_eq!(changes.next().await.unwrap(), named("agent-a"));
    let repeated = set(&state, "agent-a", true).await.unwrap();
    assert_eq!(repeated["changed"], false);
    set(&state, "agent-b", true).await.unwrap();
    // The repeated one announced nothing: the next event is agent-b's.
    assert_eq!(changes.next().await.unwrap(), named("agent-b"));
    set(&state, "agent-b", false).await.unwrap();

    let body =
        json!({ "schemaVersion": 1, "agentIds": ["agent-b", "agent-a", "agent-c", "agent-a"] });
    assert_eq!(
        request(&state, "agent_mute.list", body).await.unwrap(),
        json!({
            "schemaVersion": 1,
            // One that was lifted is named too; one nobody set is not.
            "mutes": [
                { "agentId": "agent-a", "muted": true },
                { "agentId": "agent-b", "muted": false },
            ],
        })
    );
}

/// What a client kept from before counts where nobody has set it, and answers
/// with what holds here otherwise. Others hear only of the one that counted.
#[tokio::test]
async fn an_initial_mute_gives_way_to_one_set_here() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    set(&state, "agent-a", false).await.unwrap();
    let mut changes = state.agent_mutes.feed();
    for (agent, counts) in [("agent-a", false), ("agent-b", true)] {
        let body = json!({ "schemaVersion": 1, "agentId": agent, "muted": true, "initial": true });
        assert_eq!(
            request(&state, "agent_mute.set", body).await.unwrap(),
            json!({
                "schemaVersion": 1,
                "mute": { "agentId": agent, "muted": counts },
                "changed": counts,
            })
        );
    }
    assert_eq!(changes.next().await.unwrap(), named("agent-b"));
}

/// A phone or a window stops waiting while the store is busy, and the store
/// takes the write after that. The others hear of it all the same: asking again
/// finds nothing to change, so nobody else would tell them.
#[tokio::test]
async fn a_mute_whose_caller_left_is_still_announced() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let agent_id = known_agent(&state, "agent-a", "project-one").await;
    let mut changes = state.agent_mutes.feed();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let busy = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let mute = dure_app::AgentMuteV1 {
        agent_id: agent_id.clone(),
        muted: true,
    };
    timeout(
        Duration::from_millis(50),
        state.agent_mutes.set(mute.clone(), false),
    )
    .await
    .expect_err("the store is busy");
    busy.rollback().await.unwrap();

    let heard = timeout(Duration::from_secs(10), changes.next()).await;
    assert_eq!(heard.expect("announced").unwrap(), named("agent-a"));
    let held = state.store.agent_mutes_of(&[agent_id]).await.unwrap();
    assert_eq!(held, [mute]);
}

/// The whole way over the backend's socket, as the app and the CLI take it.
#[tokio::test]
async fn a_subscriber_hears_of_a_mute_over_its_connection() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    let state = Arc::new(state);
    let request = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": BACKEND_REQUEST_KIND,
        "requestId": "mutes",
        "operation": "agent_mute.changes.subscribe",
        "expected": {
            "backendId": state.descriptor.backend_id,
            "generation": state.descriptor.generation,
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": ["agent_mute.v1", "backend.connection.persistent"]
        },
        "body": { "schemaVersion": 1 },
        "connection": { "mode": "persistent_v1" }
    });
    let (client, server) = UnixStream::pair().unwrap();
    let served = tokio::spawn(handle_connection(Arc::clone(&state), server));
    let mut client = BufReader::new(client);
    let source = format!("{request}\n");
    client.get_mut().write_all(source.as_bytes()).await.unwrap();
    let mut accepted = String::new();
    client.read_line(&mut accepted).await.unwrap();
    assert!(accepted.contains("\"mutes\""), "{accepted}");

    set(&state, "agent-a", true).await.unwrap();
    let mut event = String::new();
    timeout(Duration::from_secs(10), client.read_line(&mut event))
        .await
        .expect("it hears of the change")
        .unwrap();
    assert!(
        event.contains("agent_mute.changes") && event.contains("agent-a"),
        "{event}"
    );
    drop(client);
    served.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_unknown_agent_or_a_bad_request_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    assert_eq!(
        refused(set(&state, "agent-unknown", true).await),
        "agent_mute_agent_not_found"
    );
    // One named twice counts once.
    let mut repeated = vec!["agent-a"; crate::agent_mute::MAX_AGENTS + 1];
    repeated.push("agent-unknown");
    let body = json!({ "schemaVersion": 1, "agentIds": repeated });
    let none = request(&state, "agent_mute.list", body).await.unwrap();
    assert_eq!(none["mutes"], json!([]));
    let too_many: Vec<String> = (0..=crate::agent_mute::MAX_AGENTS)
        .map(|index| format!("agent-{index}"))
        .collect();
    for (operation, body) in [
        (
            "agent_mute.set",
            json!({ "schemaVersion": 2, "agentId": "agent-a", "muted": true }),
        ),
        (
            "agent_mute.set",
            json!({ "schemaVersion": 1, "agentId": "agent-a" }),
        ),
        (
            "agent_mute.list",
            json!({ "schemaVersion": 1, "agentIds": [] }),
        ),
        (
            "agent_mute.list",
            json!({ "schemaVersion": 1, "agentIds": too_many }),
        ),
    ] {
        assert_eq!(
            refused(request(&state, operation, body.clone()).await),
            "agent_mute_request_invalid",
            "{operation} {body}"
        );
    }
}
