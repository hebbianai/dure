use tokio::time::Duration;

use super::agent_conversation_recovery_tests::{headless_chat_fixture, hibernate_and_stay_asleep};
use super::child_result_delivery_tests::{
    ChatConversation, chat_coordinator, report_child, spawn_linked_child,
};
use super::*;
use crate::agent_change_feed::AgentChangeEvent;
use dure_app::AgentTimelineLifecycleStateV1;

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

/// The count a chat Agent numbers its turns in, as the clients name it.
fn chat_count(chat: &ChatConversation) -> String {
    format!(
        "{}:{}",
        chat.binding.interaction_session_id.as_str(),
        chat.binding.timeline_epoch.as_str()
    )
}

/// Finishes one turn of the chat Agent and answers its row: the number the
/// clients count its finished turns by.
async fn finish_turn(state: &ServiceState, chat: &mut ChatConversation, id: &str) -> u64 {
    chat.commit(
        state,
        vec![chat.lifecycle(id, AgentTimelineLifecycleStateV1::TurnCompleted)],
    )
    .await;
    let finished = state
        .store
        .latest_agent_turn_completed(&chat.binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap()
        .sequence;
    u64::try_from(finished).unwrap()
}

/// The Dure lead's check on #2438: a mark past the turns the Agent has
/// finished is held to that number, so a client with a stale or wrong count
/// never marks a result read before it exists. A chat Agent's turns are its
/// conversation's, also once it stopped. A count it has left gains no
/// result, so a mark there is kept as asked.
#[tokio::test]
async fn a_chat_agents_mark_is_held_to_the_turns_it_finished() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut chat, _provider) = chat_coordinator(&state).await;
    let count = chat_count(&chat);

    // Before its first turn only its starting result can be read.
    let start = mark(&state, "chat-coordinator", &count, 9).await.unwrap();
    assert_eq!(start["mark"]["readThrough"], 0);
    let finished = finish_turn(&state, &mut chat, "completed-1").await;
    let held = mark(&state, "chat-coordinator", &count, finished + 5)
        .await
        .unwrap();
    assert_eq!(held["mark"]["readThrough"], finished);
    assert_eq!(held["changed"], true);

    let left = mark(&state, "chat-coordinator", "session-gone:timeline-gone", 4)
        .await
        .unwrap();
    assert_eq!(left["mark"]["readThrough"], 4);

    // A stopped chat Agent's last result can still be read, and its
    // conversation still holds the mark to the turns it finished.
    chat.stop(&state).await;
    let stopped = mark(&state, "chat-coordinator", &count, finished + 2)
        .await
        .unwrap();
    assert_eq!(stopped["mark"]["readThrough"], finished);
}

/// A hibernated (dormant) chat Agent can't gain turns until it wakes: its
/// last result can be read, held to the turns its conversation finished,
/// and a count it left is kept as asked.
#[tokio::test]
async fn a_hibernated_agents_result_can_be_read() {
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    hibernate_and_stay_asleep(&state, &binding, &runtime).await;
    let count = format!(
        "{}:{}",
        binding.interaction_session_id.as_str(),
        binding.timeline_epoch.as_str()
    );
    let agent = binding.agent_id.as_str();

    let held = mark(&state, agent, &count, 5).await.unwrap();
    assert_eq!(held["mark"]["readThrough"], 0);
    let left = mark(&state, agent, "session-gone:timeline-gone", 2)
        .await
        .unwrap();
    assert_eq!(left["mark"]["readThrough"], 2);
    for task in loops {
        task.abort();
    }
}

/// The same for a terminal Agent: its exact Host says how many turns it
/// finished in the Host generation the mark names, also once it exited. A
/// Host that is gone, or another generation, gains no turn there, so a mark
/// in it is kept as asked.
#[tokio::test]
async fn a_terminal_agents_mark_is_held_to_the_turns_its_host_finished() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = child.plan.agent_id.as_str().to_owned();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let count = authority.terminal_epoch.clone();

    report_child(&state, &authority, "ready", "waiting", ("none", None), "3");
    let held = mark(&state, &agent, &count, 7).await.unwrap();
    assert_eq!(held["mark"]["readThrough"], 3);
    report_child(&state, &authority, "ready", "waiting", ("none", None), "5");
    assert_eq!(
        mark(&state, &agent, &count, 7).await.unwrap()["mark"]["readThrough"],
        5
    );
    report_child(&state, &authority, "exited", "waiting", ("none", None), "6");
    assert_eq!(
        mark(&state, &agent, &count, 9).await.unwrap()["mark"]["readThrough"],
        6
    );
    let before = mark(&state, &agent, "terminal-before", 2).await.unwrap();
    assert_eq!(before["mark"]["readThrough"], 2);

    // The Host is gone: its count is over.
    std::fs::remove_file(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", authority.binding.session_id)),
    )
    .unwrap();
    assert_eq!(
        mark(&state, &agent, &count, 8).await.unwrap()["mark"]["readThrough"],
        8
    );
}

/// Issue #2056: a phone raises the mark of this backend's own agent through
/// its hub, with no app running. The hub offers it on the agent's row, the
/// backend keeps it, held to the turns the agent finished, and announces it
/// to the desktop; a repeated lower mark leaves the higher one.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_phone_raises_a_mark_through_the_hub_with_no_app() {
    use dure_hub_protocol::agent_read::{AgentReadRefusal, HubAgentReadResult};
    use dure_hub_protocol::hello::HubRequest;

    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut chat, _provider) = chat_coordinator(&state).await;
    let count = chat_count(&chat);
    let finished = finish_turn(&state, &mut chat, "completed-1").await;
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
        terminal_epoch: count.clone(),
        read_through,
    };

    // Nothing is marked for a phone that was removed as it asked.
    state.phone_hub.permit_nothing(true).await;
    let removed: HubAgentReadResult = phone.ask(mark(finished)).await;
    assert_eq!(removed.code, Some(AgentReadRefusal::Unavailable));
    let agent = [AgentIdV1::new(&listed[0].agent_id).unwrap()];
    assert_eq!(state.store.agent_read_marks(&agent).await.unwrap(), []);
    state.phone_hub.permit_nothing(false).await;

    // A phone whose count runs ahead is held to the turns finished.
    let raised: HubAgentReadResult = phone.ask(mark(finished + 3)).await;
    assert_eq!(raised, HubAgentReadResult::applied(finished));
    assert_eq!(
        changes.next().await.unwrap(),
        AgentChangeEvent::Changed(vec![AgentIdV1::new(&listed[0].agent_id).unwrap()])
    );
    let replayed: HubAgentReadResult = phone.ask(mark(finished - 1)).await;
    assert_eq!(replayed, HubAgentReadResult::applied(finished));
    assert_eq!(
        state
            .store
            .agent_read_marks(&[AgentIdV1::new(&listed[0].agent_id).unwrap()])
            .await
            .unwrap()[0]
            .read_through,
        finished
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
