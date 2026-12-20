use super::agent_manager_tests::choose;
use super::*;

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

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The name somebody gave the Agent, if anybody did.
async fn given(state: &ServiceState, agent: &str) -> Option<String> {
    let agent_id = AgentIdV1::new(agent).unwrap();
    let names = state.store.given_agent_names(&[agent_id]).await.unwrap();
    names.into_iter().next().map(|(_, name)| name)
}

/// What a person names an Agent (#1978) its backend keeps. Its display name,
/// which other computers send to, stays the one it is registered by.
#[tokio::test]
async fn a_person_names_an_agent_in_plain_words() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    for changed in [true, false] {
        assert_eq!(
            rename(&state, "agent-a", "  서버 메시지 ", None)
                .await
                .unwrap(),
            json!({ "schemaVersion": 1, "name": "서버 메시지", "changed": changed })
        );
    }
    assert_eq!(
        given(&state, "agent-a").await.as_deref(),
        Some("서버 메시지")
    );
    let agent_id = AgentIdV1::new("agent-a").unwrap();
    let record = state.store.agent(&agent_id).await.unwrap().unwrap();
    assert_eq!(record.display_name, "agent-a");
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
        rename(&state, agent, name, lead()).await.unwrap();
        assert_eq!(given(&state, agent).await.as_deref(), Some(name));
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
        given(&state, "agent-worker").await.as_deref(),
        Some("Phone messages")
    );
    assert_eq!(given(&state, "agent-other").await, None);
}

/// A Dure terminal pane names its Session, which no Agent is bound to: a
/// person types there, so the Agent can't rename itself afterwards.
#[tokio::test]
async fn a_session_no_agent_is_bound_to_renames_as_a_person() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    let pane =
        json!({ "session": { "sessionId": "session-shell", "workspaceId": "workspace-shell" } });
    rename(&state, "agent-a", "Phone messages", Some(pane))
        .await
        .unwrap();
    assert_eq!(
        refused(rename(&state, "agent-a", "Mine", agent_caller("agent-a")).await),
        "agent_name_named_by_person"
    );
}

#[tokio::test]
async fn a_rename_that_cannot_be_kept_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    let longest = "가".repeat(dure_app::MAX_AGENT_NAME_CHARS);
    assert!(rename(&state, "agent-a", &longest, None).await.is_ok());
    for name in [
        "",
        "  ",
        "two\nlines",
        "one\u{2028}two",
        &format!("{longest}가"),
    ] {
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
        json!({ "schemaVersion": 1, "agentId": "agent-a", "name": "Phone messages", "caller": {} }),
        json!({ "schemaVersion": 1, "agentId": "agent-a", "name": "Phone messages", "color": "red" }),
    ] {
        assert_eq!(
            refused(request(&state, "agent_name.set", body.clone()).await),
            "agent_name_request_invalid",
            "{body}"
        );
    }
    assert_eq!(given(&state, "agent-a").await, Some(longest));
}
