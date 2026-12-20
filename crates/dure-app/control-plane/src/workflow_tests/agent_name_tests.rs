use tokio::time::Duration;

use super::agent_manager_tests::choose;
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
    wire.expected.required_capabilities = vec!["agent_name.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

/// A rename of `agent` to `name`, asked by `caller` (None for a person).
async fn rename(
    state: &ServiceState,
    agent: &str,
    name: &str,
    caller: Option<Value>,
) -> Result<Value, BackendDispatchError> {
    let mut body = json!({ "schemaVersion": 1, "agentId": agent, "name": name });
    if let Some(caller) = caller {
        body["caller"] = caller;
    }
    request(state, "agent_name.set", body).await
}

/// A Chat agent's tool shell, as its environment claims it.
fn agent_caller(agent: &str) -> Option<Value> {
    Some(json!({ "agentId": agent }))
}

async fn names(state: &ServiceState, agents: &[&str]) -> Value {
    let body = json!({ "schemaVersion": 1, "agentIds": agents });
    request(state, "agent_name.list", body).await.unwrap()["names"].clone()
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

/// What a person names an Agent every client reads back and hears of (#1978),
/// and a registration of the Agent again keeps it.
#[tokio::test]
async fn a_name_is_kept_read_back_and_announced_only_when_it_changes() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    let mut changes = state.agent_name_changes.feed_with_coalesce(Duration::ZERO);

    assert_eq!(
        rename(&state, "agent-a", "  서버 메시지 ", None)
            .await
            .unwrap(),
        json!({
            "schemaVersion": 1,
            "name": { "agentId": "agent-a", "name": "서버 메시지", "namedBy": "person" },
            "changed": true,
        })
    );
    assert_eq!(changes.next().await.unwrap(), named("agent-a"));
    let repeated = rename(&state, "agent-a", "서버 메시지", None)
        .await
        .unwrap();
    assert_eq!(repeated["changed"], false);
    rename(&state, "agent-b", "Phone messages", None)
        .await
        .unwrap();
    // The repeated one announced nothing: the next event is agent-b's.
    assert_eq!(changes.next().await.unwrap(), named("agent-b"));

    assert_eq!(
        names(&state, &["agent-b", "agent-a", "agent-unknown", "agent-a"]).await,
        json!([
            { "agentId": "agent-a", "name": "서버 메시지", "namedBy": "person" },
            { "agentId": "agent-b", "name": "Phone messages", "namedBy": "person" },
        ])
    );
    // The phone hub, alerts and Chat runtimes read the Agent record.
    let record = state
        .store
        .agent(&AgentIdV1::new("agent-b").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.display_name, "Phone messages");
}

/// `dure runs show "Phone messages"` finds the Agents somebody gave that name;
/// a handle selects by its Run instead.
#[tokio::test]
async fn a_given_name_finds_its_agents() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b", "agent-c"] {
        known_agent(&state, agent, "project-one").await;
    }
    for agent in ["agent-c", "agent-a"] {
        rename(&state, agent, "Phone messages", None).await.unwrap();
    }
    let find = |name: &str| json!({ "schemaVersion": 1, "name": name });
    let found = request(&state, "agent_name.list", find(" Phone messages "))
        .await
        .unwrap();
    assert_eq!(
        found["names"],
        json!([
            { "agentId": "agent-a", "name": "Phone messages", "namedBy": "person" },
            { "agentId": "agent-c", "name": "Phone messages", "namedBy": "person" },
        ])
    );
    let handle = request(&state, "agent_name.list", find("agent-b"))
        .await
        .unwrap();
    assert_eq!(handle["names"], json!([]));
}

/// An agent may rename itself and the Agents under it, never another agent's
/// or a name a person gave.
#[tokio::test]
async fn an_agent_renames_itself_and_the_agents_under_it() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-lead", "agent-worker", "agent-helper", "agent-other"] {
        known_agent(&state, agent, "project-one").await;
    }
    choose(
        &state,
        &["agent-worker"],
        json!({ "agentId": "agent-lead" }),
    )
    .await
    .unwrap();
    choose(
        &state,
        &["agent-helper"],
        json!({ "agentId": "agent-worker" }),
    )
    .await
    .unwrap();
    let lead = || agent_caller("agent-lead");
    for (agent, name) in [
        ("agent-lead", "Release lead"),
        ("agent-worker", "Phone messages"),
        ("agent-helper", "Phone message tests"),
    ] {
        let renamed = rename(&state, agent, name, lead()).await.unwrap();
        assert_eq!(renamed["name"]["namedBy"], "agent", "{agent}");
    }
    assert_eq!(
        refused(rename(&state, "agent-other", "Not mine", lead()).await),
        "agent_name_not_under_caller"
    );
    assert_eq!(
        refused(
            rename(
                &state,
                "agent-lead",
                "Above me",
                agent_caller("agent-worker")
            )
            .await
        ),
        "agent_name_not_under_caller",
        "a worker doesn't rename its lead"
    );
    assert_eq!(
        refused(
            rename(
                &state,
                "agent-worker",
                "Not yours",
                agent_caller("agent-nobody")
            )
            .await
        ),
        "agent_name_not_under_caller",
        "an agent this backend doesn't know manages none of its Agents"
    );

    rename(&state, "agent-worker", "Phone messages", None)
        .await
        .unwrap();
    assert_eq!(
        refused(rename(&state, "agent-worker", "Something else", lead()).await),
        "agent_name_named_by_person"
    );
    assert_eq!(
        names(&state, &["agent-worker", "agent-other"]).await,
        json!([
            { "agentId": "agent-other", "name": "agent-other" },
            { "agentId": "agent-worker", "name": "Phone messages", "namedBy": "person" },
        ])
    );
}

/// A Dure terminal pane names its Session, which no Agent is bound to: a
/// person types there.
#[tokio::test]
async fn a_session_no_agent_is_bound_to_renames_as_a_person() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    let pane =
        json!({ "session": { "sessionId": "session-shell", "workspaceId": "workspace-shell" } });
    let renamed = rename(&state, "agent-a", "Phone messages", Some(pane))
        .await
        .unwrap();
    assert_eq!(renamed["name"]["namedBy"], "person");
}

#[tokio::test]
async fn a_rename_that_cannot_be_kept_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    let longest = "가".repeat(dure_app::MAX_AGENT_NAME_CHARS);
    assert!(rename(&state, "agent-a", &longest, None).await.is_ok());
    for name in ["", "  ", "two\nlines", &format!("{longest}가")] {
        assert_eq!(
            refused(rename(&state, "agent-a", name, None).await),
            "agent_name_invalid",
            "{name:?}"
        );
    }
    assert_eq!(
        refused(rename(&state, "agent-unknown", "Phone messages", None).await),
        "agent_name_agent_not_found"
    );
    for body in [
        json!({ "schemaVersion": 2, "agentId": "agent-a", "name": "Phone messages" }),
        json!({ "schemaVersion": 1, "agentId": "agent-a" }),
        json!({ "schemaVersion": 1, "agentId": "agent-a", "name": "Kept", "initial": true,
                "caller": { "agentId": "agent-a" } }),
        json!({ "schemaVersion": 1, "agentId": "agent-a", "name": "Phone messages", "caller": {} }),
        json!({ "schemaVersion": 1, "agentId": "agent-a", "name": "Phone messages", "color": "red" }),
    ] {
        assert_eq!(
            refused(request(&state, "agent_name.set", body.clone()).await),
            "agent_name_request_invalid",
            "{body}"
        );
    }
    let too_many: Vec<_> = (0..=crate::agent_name::MAX_AGENTS)
        .map(|n| format!("agent-{n}"))
        .collect();
    for body in [
        json!({ "schemaVersion": 1, "agentIds": [] }),
        json!({ "schemaVersion": 1, "agentIds": too_many }),
        json!({ "schemaVersion": 1 }),
        json!({ "schemaVersion": 1, "agentIds": ["agent-a"], "name": "Phone messages" }),
        json!({ "schemaVersion": 1, "name": "two\nlines" }),
    ] {
        assert_eq!(
            refused(request(&state, "agent_name.list", body.clone()).await),
            "agent_name_request_invalid",
            "{body}"
        );
    }
}

/// The app hands over the names people gave there once: one counts where no
/// person named the Agent here, and the answer says what holds otherwise.
#[tokio::test]
async fn an_initial_name_gives_way_to_one_a_person_gave_here() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    rename(&state, "agent-a", "Given here", None).await.unwrap();
    rename(&state, "agent-b", "An agent's", agent_caller("agent-b"))
        .await
        .unwrap();
    let mut changes = state.agent_name_changes.feed_with_coalesce(Duration::ZERO);
    for (agent, holds, counts) in [
        ("agent-a", "Given here", false),
        ("agent-b", "Kept in the app", true),
    ] {
        let body = json!({ "schemaVersion": 1, "agentId": agent, "name": "Kept in the app",
                           "initial": true });
        assert_eq!(
            request(&state, "agent_name.set", body).await.unwrap(),
            json!({
                "schemaVersion": 1,
                "name": { "agentId": agent, "name": holds, "namedBy": "person" },
                "changed": counts,
            })
        );
    }
    assert_eq!(changes.next().await.unwrap(), named("agent-b"));
}
