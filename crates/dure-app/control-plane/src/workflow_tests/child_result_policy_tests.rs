use tokio::time::Duration;

use super::*;
use crate::agent_change_feed::AgentChangeEvent;
use crate::agent_final_response;
use crate::child_result_delivery::{self, ChildParent, ChildResultDeliveries};
use crate::child_result_policy;
use dure_app::{
    AgentSpawnJournalReceiptV1, AgentSpawnParentV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1,
};

use super::child_result_delivery_tests::{
    ChatConversation, PARENT_SESSION, PARENT_WORKSPACE, move_child_to_chat, parent_message,
    parent_reads_inbox, report_child, spawn_child_linked_to, spawn_linked_child,
};

const POLICY_CAPABILITY: &str = "agent_spawn.child_result_delivery.policy.v1";
const RESPONSE_CAPABILITY: &str = "agent_runtime.final_response.read.v1";

pub(super) async fn set_policy(
    state: &ServiceState,
    child: &AgentSpawnJournalReceiptV1,
    notify: &str,
) {
    child_result_policy::invoke(
        state,
        child_result_policy::PUT_OPERATION,
        &json!({
            "schemaVersion": 1,
            "operationId": child.operation_id,
            "notify": notify,
        }),
    )
    .await
    .unwrap();
}

async fn tick(state: &ServiceState, deliveries: &mut ChildResultDeliveries) {
    child_result_delivery::tick(state, deliveries)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_runs_policy_and_its_childs_answer_are_read_over_the_backend_wire() {
    let (_root, mut state, _launcher, _prompt_deliverer) =
        fixture(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let (child, _repository) = spawn_linked_child(&state).await;
    let state = Arc::new(state);
    let request = |operation: &'static str, capability: &'static str, body: Value| {
        request_over_test_connection(Arc::clone(&state), operation, capability, body)
    };
    let run = child.operation_id.as_str();
    let agent = child.plan.agent_id.as_str();

    // A Run nobody set a policy for reports every outcome.
    let unset = request(
        child_result_policy::GET_OPERATION,
        POLICY_CAPABILITY,
        json!({ "schemaVersion": 1, "operationId": run }),
    )
    .await;
    assert_eq!(
        unset["result"],
        json!({
            "schemaVersion": 1,
            "operationId": run,
            "agentId": agent,
            "notify": "all",
            "updatedAtMs": null,
        }),
        "{unset}"
    );
    let set = request(
        child_result_policy::PUT_OPERATION,
        POLICY_CAPABILITY,
        json!({ "schemaVersion": 1, "operationId": run, "notify": "attention" }),
    )
    .await;
    assert_eq!(set["result"]["notify"], "attention", "{set}");
    assert!(set["result"]["updatedAtMs"].is_i64());
    let read = request(
        child_result_policy::GET_OPERATION,
        POLICY_CAPABILITY,
        json!({ "schemaVersion": 1, "operationId": run }),
    )
    .await;
    assert_eq!(read["result"], set["result"]);

    for (operation, body, code) in [
        (
            child_result_policy::GET_OPERATION,
            json!({ "schemaVersion": 1, "operationId": run, "notify": "none" }),
            "child_result_policy_request_invalid",
        ),
        (
            child_result_policy::PUT_OPERATION,
            json!({ "schemaVersion": 1, "operationId": run }),
            "child_result_policy_request_invalid",
        ),
        (
            child_result_policy::PUT_OPERATION,
            json!({ "schemaVersion": 1, "operationId": run, "notify": "final" }),
            "child_result_policy_request_invalid",
        ),
        (
            child_result_policy::PUT_OPERATION,
            json!({ "schemaVersion": 1, "operationId": "run-missing", "notify": "none" }),
            "child_result_policy_run_not_found",
        ),
    ] {
        let refused = request(operation, POLICY_CAPABILITY, body).await;
        assert_eq!(refused["kind"], BACKEND_ERROR_KIND, "{refused}");
        assert_eq!(refused["error"]["code"], code, "{refused}");
        assert_eq!(refused["error"]["details"]["disposition"], "terminal");
    }

    let answer = request(
        agent_final_response::READ_OPERATION,
        RESPONSE_CAPABILITY,
        json!({ "schemaVersion": 1, "agentId": agent }),
    )
    .await;
    assert_eq!(answer["result"]["agentId"], agent, "{answer}");
    assert_eq!(answer["result"]["interface"], "terminal");
}

#[tokio::test]
async fn a_run_without_a_parent_has_no_policy_to_set() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (child, _repository) = spawn_child_linked_to(&state, json!({})).await;
    let refused = child_result_policy::invoke(
        &state,
        child_result_policy::PUT_OPERATION,
        &json!({ "schemaVersion": 1, "operationId": child.operation_id, "notify": "none" }),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, "child_result_policy_parent_missing");
    assert_eq!(
        state
            .store
            .child_result_policy(&child.operation_id)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_parent_hears_only_the_outcomes_its_childs_policy_names() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let parent = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let epoch = authority.terminal_epoch.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);

    // Under attention, a finished turn is held back and a request is not.
    set_policy(&state, &child, "attention").await;
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    tick(&state, &mut deliveries).await;
    assert!(prompt_deliverer.requests().is_empty());
    report_child(
        &state,
        &authority,
        "ready",
        "working",
        ("approval_required", Some("attention-4")),
        "1",
    );
    tick(&state, &mut deliveries).await;
    let approval = child_result_delivery::interaction_id(
        &child.operation_id,
        &parent,
        &format!("approval_required:{epoch}:1:attention-4"),
    );
    assert_eq!(
        parent_message(&state, &context, &approval).await["common"]["title"],
        "fix-12 needs approval"
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);
    parent_reads_inbox(&state, &context, "read-approval").await;

    // Under none, nothing reaches the parent.
    set_policy(&state, &child, "none").await;
    report_child(
        &state,
        &authority,
        "ready",
        "working",
        ("approval_required", Some("attention-5")),
        "1",
    );
    tick(&state, &mut deliveries).await;
    report_child(&state, &authority, "ready", "waiting", ("none", None), "2");
    tick(&state, &mut deliveries).await;
    assert_eq!(prompt_deliverer.requests().len(), 1);

    // Back under all, the child's current outcome, held back until now,
    // reaches the parent once.
    set_policy(&state, &child, "all").await;
    tick(&state, &mut deliveries).await;
    tick(&state, &mut deliveries).await;
    let finished = child_result_delivery::interaction_id(
        &child.operation_id,
        &parent,
        &format!("turn_completed:{epoch}:2"),
    );
    assert_eq!(
        parent_message(&state, &context, &finished).await["common"]["title"],
        "fix-12 finished a turn"
    );
    assert_eq!(prompt_deliverer.requests().len(), 2);
}

/// A client that holds a child's request for its lead has to know when that
/// lead is told nothing, also once the policy changes (#4149).
#[tokio::test]
async fn an_agents_links_say_whether_its_run_tells_its_parent_nothing() {
    let (_root, state, _launcher, _prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = &child.plan.agent_id;
    let body = json!({ "schemaVersion": 1, "agentIds": [agent] });
    let mut changes = state
        .agent_manager_changes
        .feed_with_coalesce(Duration::ZERO);
    for (notify, not_told) in [
        (None, Value::Null),
        (Some("none"), json!([agent])),
        (Some("attention"), Value::Null),
        (Some("all"), Value::Null),
    ] {
        if let Some(notify) = notify {
            set_policy(&state, &child, notify).await;
            assert_eq!(
                changes.next().await.unwrap(),
                AgentChangeEvent::Changed(vec![agent.clone()])
            );
        }
        let links = crate::agent_manager::links(&state, &body).await.unwrap();
        assert_eq!(links["leadsNotTold"], not_told, "{notify:?}");
        assert!(links["links"][0]["runParent"].is_object(), "{links}");
    }
}

/// A policy that can't be read counts as a lead that is told nothing, and
/// takes none of the Agent's other facts with it (#4149).
#[tokio::test]
async fn an_unreadable_policy_leaves_the_agents_parent_and_name_readable() {
    let (_root, state, _launcher, _prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = &child.plan.agent_id;
    let body = json!({ "schemaVersion": 1, "agentIds": [agent] });
    let before = crate::agent_manager::links(&state, &body).await.unwrap();
    assert!(before["links"][0]["runParent"].is_object(), "{before}");
    assert!(before["names"].get(agent.as_str()).is_some(), "{before}");

    set_policy(&state, &child, "all").await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let broken = sqlx::query("UPDATE child_result_policies SET record_json = '{'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(broken.rows_affected(), 1);

    let mut expected = before;
    expected["leadsNotTold"] = json!([agent]);
    assert_eq!(
        crate::agent_manager::links(&state, &body).await.unwrap(),
        expected
    );
    assert_eq!(expected["unread"], json!([]));
}

/// `dure run --notify` records the same policy for a Run whose parent is an
/// agent of another computer (#3523).
#[tokio::test]
async fn an_agent_of_another_computer_hears_only_the_outcomes_the_policy_names() {
    use super::client_outbox_tests::{COMPUTER, outbox_request, read_body_accepting};
    let (_root, state, _launcher, _prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "agent-on-the-computer" } }),
    )
    .await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let left = || async {
        let body = read_body_accepting(0, &["child_result"]);
        let page = outbox_request(&state, "client_outbox.read", body)
            .await
            .unwrap();
        page["entries"].as_array().unwrap().clone()
    };
    // The read links the computer.
    assert!(left().await.is_empty());
    let mut deliveries = ChildResultDeliveries::new(&state);
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    for (notify, outcomes) in [("none", 0), ("attention", 0), ("all", 1)] {
        set_policy(&state, &child, notify).await;
        tick(&state, &mut deliveries).await;
        assert_eq!(left().await.len(), outcomes, "{notify}");
    }
    assert_eq!(left().await[0]["content"]["outcome"], "turn_completed");
}

#[tokio::test]
async fn a_chat_childs_whole_answer_is_read_from_its_conversation_even_once_stopped() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = child.plan.agent_id.clone();
    let read = |agent: &AgentIdV1| {
        let state = &state;
        let body = json!({ "schemaVersion": 1, "agentId": agent });
        async move { agent_final_response::read(state, &body).await }
    };
    let binding = move_child_to_chat(&state, &agent).await;
    let mut chat = ChatConversation {
        binding,
        sequence: 0,
    };
    // A conversation that never finished a turn has no answer yet.
    assert_eq!(
        read(&agent).await.unwrap(),
        json!({
            "schemaVersion": 1,
            "agentId": agent,
            "interface": "chat",
            "response": null,
            "truncated": false,
        })
    );

    let answer = format!(
        "Fixed #12 in https://github.com/hebbianai/dure/pull/77.\n\n{}",
        "The race came from a stale cursor. ".repeat(40)
    );
    chat.commit(
        &state,
        vec![
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.message("answer-1", AgentTimelineMessageRoleV1::Assistant, &answer),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    let read_back = read(&agent).await.unwrap();
    assert_eq!(read_back["response"], answer.as_str());
    assert_eq!(read_back["truncated"], false);

    chat.stop(&state).await;
    assert_eq!(read(&agent).await.unwrap()["response"], answer.as_str());

    let missing = read(&AgentIdV1::new("agent-missing").unwrap())
        .await
        .unwrap_err();
    assert_eq!(missing.code, "agent_final_response_agent_not_found");
}
