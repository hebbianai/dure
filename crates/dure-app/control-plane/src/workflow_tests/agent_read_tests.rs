use tokio::time::Duration;

use super::*;
use crate::agent_change_feed::AgentChangeEvent;

/// One request over the backend wire, as a client sends it.
async fn read_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["agent_read.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

async fn mark(
    state: &ServiceState,
    agent: &str,
    terminal_epoch: &str,
    read_through: u64,
) -> Result<Value, BackendDispatchError> {
    read_request(
        state,
        "agent_read.mark",
        json!({
            "schemaVersion": 1,
            "agentId": agent,
            "terminalEpoch": terminal_epoch,
            "readThrough": read_through,
        }),
    )
    .await
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Issue #2056: a mark a client writes is kept, read back and announced to
/// the clients that show it. A replayed lower mark keeps the higher one and
/// announces nothing; a mark in another turn count is that count's own.
#[tokio::test]
async fn a_mark_is_kept_read_back_and_announced_only_when_it_rises() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    let mut changes = state.agent_read_changes.feed_with_coalesce(Duration::ZERO);

    assert_eq!(
        mark(&state, "agent-a", "terminal-1", 3).await.unwrap(),
        json!({
            "schemaVersion": 1,
            "mark": { "agentId": "agent-a", "terminalEpoch": "terminal-1", "readThrough": 3 },
            "changed": true,
        })
    );
    assert_eq!(
        changes.next().await.unwrap(),
        AgentChangeEvent::Changed(vec![AgentIdV1::new("agent-a").unwrap()])
    );
    assert_eq!(
        mark(&state, "agent-a", "terminal-1", 2).await.unwrap(),
        json!({
            "schemaVersion": 1,
            "mark": { "agentId": "agent-a", "terminalEpoch": "terminal-1", "readThrough": 3 },
            "changed": false,
        })
    );
    mark(&state, "agent-b", "session-b:timeline-1", 1)
        .await
        .unwrap();
    // The lower mark announced nothing: the next event is agent-b's.
    assert_eq!(
        changes.next().await.unwrap(),
        AgentChangeEvent::Changed(vec![AgentIdV1::new("agent-b").unwrap()])
    );

    let marks = read_request(
        &state,
        "agent_read.marks",
        json!({ "schemaVersion": 1, "agentIds": ["agent-a", "agent-b", "agent-a"] }),
    )
    .await
    .unwrap();
    assert_eq!(
        marks,
        json!({
            "schemaVersion": 1,
            "marks": [
                { "agentId": "agent-a", "terminalEpoch": "terminal-1", "readThrough": 3 },
                { "agentId": "agent-b", "terminalEpoch": "session-b:timeline-1", "readThrough": 1 },
            ],
        })
    );
}

/// An Agent the backend does not know is refused, and so is a request that
/// is not one; neither stores or announces anything.
#[tokio::test]
async fn an_unknown_agent_or_a_bad_request_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    assert_eq!(
        refused(mark(&state, "agent-unknown", "terminal-1", 1).await),
        "agent_read_agent_not_found"
    );
    assert_eq!(
        refused(mark(&state, "agent-a", "", 1).await),
        "agent_read_request_invalid"
    );
    assert_eq!(
        refused(mark(&state, "agent-a", "terminal-1", 1 << 53).await),
        "agent_read_request_invalid"
    );
    let too_many: Vec<String> = (0..=crate::agent_read::MAX_AGENTS)
        .map(|index| format!("agent-{index}"))
        .collect();
    for body in [
        json!({ "schemaVersion": 1, "agentIds": [] }),
        json!({ "schemaVersion": 2, "agentIds": ["agent-a"] }),
        json!({ "schemaVersion": 1, "agentIds": too_many }),
        json!({ "schemaVersion": 1, "agentIds": ["agent-a"], "since": 1 }),
    ] {
        assert_eq!(
            refused(read_request(&state, "agent_read.marks", body.clone()).await),
            "agent_read_request_invalid",
            "{body}"
        );
    }
    assert_eq!(
        read_request(
            &state,
            "agent_read.marks",
            json!({ "schemaVersion": 1, "agentIds": ["agent-a", "agent-unknown"] }),
        )
        .await
        .unwrap(),
        json!({ "schemaVersion": 1, "marks": [] })
    );
}

/// Issue #2056: a phone raises the mark of this backend's own agent through
/// its hub, with no app running. The hub offers it on the agent's row, the
/// backend keeps it and announces it to the desktop, and a repeated lower
/// mark leaves the higher one.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_raises_a_mark_through_the_hub_with_no_app() {
    use dure_hub_protocol::agent_read::{AgentReadRefusal, HubAgentReadResult};
    use dure_hub_protocol::hello::HubRequest;

    let (_root, state, _, _) = fixture(Vec::new()).await;
    let _conversation = super::child_result_delivery_tests::chat_coordinator(&state).await;
    let (state, phone) = super::phone_hub_chat_tests::hosted(state).await;
    let mut changes = state.agent_read_changes.feed_with_coalesce(Duration::ZERO);

    let listed = phone.catalog().await.chat_sessions;
    assert_eq!(listed.len(), 1);
    assert!(
        listed[0].mark_read,
        "the hub offers a mark on its own agent"
    );
    let mark = |read_through: u64| HubRequest::MarkAgentReadV1 {
        agent_id: listed[0].agent_id.clone(),
        terminal_epoch: "session-1:timeline-1".into(),
        read_through,
    };

    let raised: HubAgentReadResult = phone.ask(mark(2)).await;
    assert_eq!(raised, HubAgentReadResult::applied(2));
    assert_eq!(
        changes.next().await.unwrap(),
        AgentChangeEvent::Changed(vec![AgentIdV1::new(&listed[0].agent_id).unwrap()])
    );
    let replayed: HubAgentReadResult = phone.ask(mark(1)).await;
    assert_eq!(replayed, HubAgentReadResult::applied(2));
    assert_eq!(
        state
            .store
            .agent_read_marks(&[AgentIdV1::new(&listed[0].agent_id).unwrap()])
            .await
            .unwrap()[0]
            .read_through,
        2
    );

    let unknown: HubAgentReadResult = phone
        .ask(HubRequest::MarkAgentReadV1 {
            agent_id: "agent-elsewhere".into(),
            terminal_epoch: "terminal-1".into(),
            read_through: 1,
        })
        .await;
    assert_eq!(unknown.code, Some(AgentReadRefusal::AgentUnknown));
}
