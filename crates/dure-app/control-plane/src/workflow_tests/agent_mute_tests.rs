use tokio::time::Duration;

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

/// What one client sets, every other hears of and reads (#2247).
#[tokio::test]
async fn a_mute_is_kept_read_back_and_announced_only_when_it_changes() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b", "agent-c"] {
        known_agent(&state, agent, "project-one").await;
    }
    let mut changes = state.agent_mute_changes.feed_with_coalesce(Duration::ZERO);
    let named = |agent: &str| AgentChangeEvent::Changed(vec![AgentIdV1::new(agent).unwrap()]);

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

/// What a client kept from before answers with what holds here now.
#[tokio::test]
async fn an_initial_mute_gives_way_to_one_set_here() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    set(&state, "agent-a", false).await.unwrap();
    let body = json!({ "schemaVersion": 1, "agentId": "agent-a", "muted": true, "initial": true });
    assert_eq!(
        request(&state, "agent_mute.set", body).await.unwrap(),
        json!({
            "schemaVersion": 1,
            "mute": { "agentId": "agent-a", "muted": false },
            "changed": false,
        })
    );
}

#[tokio::test]
async fn an_unknown_agent_or_a_bad_request_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    assert_eq!(
        refused(set(&state, "agent-unknown", true).await),
        "agent_mute_agent_not_found"
    );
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
