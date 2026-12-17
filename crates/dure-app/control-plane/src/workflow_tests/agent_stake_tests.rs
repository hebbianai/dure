use super::agent_manager_tests::choose;
use super::child_result_delivery_tests::{BusyLead, exited_parent_session, manage_coordinator};
use super::inbox_digest_tests::worker_read;
use super::*;
use crate::child_result_delivery::{self, ChildResultDeliveries};
use dure_app::{AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore, AgentGoalWriter};

const OPERATION: &str = "agent_runtime.stake.inspect.v1";

async fn ask(state: &ServiceState, body: Value) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "stake", "", Value::Null);
    wire.operation = OPERATION.into();
    wire.expected.required_capabilities = vec![OPERATION.into()];
    wire.body = body;
    dispatch(state, &wire).await
}

async fn stake(state: &ServiceState, agent_id: &str) -> Value {
    ask(state, json!({ "schemaVersion": 1, "agentId": agent_id }))
        .await
        .unwrap()
}

fn at_stake(manages: usize, goal: Option<&str>, unread: u64) -> Value {
    json!({ "schemaVersion": 1, "manages": manages, "goal": goal, "unreadMessages": unread })
}

/// Stops the Agent for good, as removing it does.
async fn remove(state: &ServiceState, agent_id: &AgentIdV1) {
    let source = state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .unwrap()
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await
        .unwrap()
        .unwrap();
    let intent = AgentRuntimeCloseIntentV1 {
        schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
        operation_id: OperationIdV1::new("stake-removal").unwrap(),
        idempotency_key: "stake-removal-key".into(),
        source,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
        stopped_transition: None,
        requested_at_ms: now_ms().unwrap(),
    };
    state
        .store
        .admit_agent_runtime_removal(
            &intent,
            &dure_app::AgentRuntimeRemovalPlanV1 {
                checkout: None,
                managed_roots: Vec::new(),
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_chat_lead_counts_its_agents_its_goal_and_what_waits_in_its_queue() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-1", "work-2"]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    assert_eq!(stake(&state, lead_id.as_str()).await, at_stake(2, None, 0));

    // Its provider takes nothing mid-turn, so a result waits in the queue.
    lead.provider.lack_steering();
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    for (revision, status, name) in [
        (0, AgentGoalStatusV1::Active, "active"),
        (1, AgentGoalStatusV1::Paused, "paused"),
        (2, AgentGoalStatusV1::Complete, "complete"),
    ] {
        state
            .store
            .put_agent_goal(
                &AgentGoalPutRequestV1 {
                    schema_version: 1,
                    agent_id: lead_id.clone(),
                    expected_revision: revision,
                    idempotency_key: format!("stake-goal-{revision}"),
                    objective: "Fix three issues".into(),
                    status,
                    detail: None,
                },
                AgentGoalWriter::Person,
                20,
            )
            .await
            .unwrap();
        assert_eq!(
            stake(&state, lead_id.as_str()).await,
            at_stake(2, Some(name), 1)
        );
    }

    // A person moves one worker out and another Agent in, as in the Work view.
    let worker = lead.children[1].binding.agent_id.clone();
    choose(&state, &[worker.as_str()], json!({ "topLevel": true }))
        .await
        .unwrap();
    assert_eq!(stake(&state, lead_id.as_str()).await["manages"], 1);
    known_agent(&state, "agent-moved-in", "project-one").await;
    choose(
        &state,
        &["agent-moved-in"],
        json!({ "agentId": lead_id.as_str() }),
    )
    .await
    .unwrap();
    assert_eq!(stake(&state, lead_id.as_str()).await["manages"], 2);
    // A removed worker is nobody's any more.
    remove(&state, &lead.children[0].binding.agent_id).await;
    assert_eq!(stake(&state, lead_id.as_str()).await["manages"], 1);
}

#[tokio::test]
async fn a_terminal_agent_counts_the_messages_it_has_not_read_also_once_it_ended() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed]).await;
    manage_coordinator(&state).await;
    assert_eq!(stake(&state, "coordinator-1").await, at_stake(0, None, 0));
    // Enrolling the Session is not a Message.
    let (context, mut message) = prepare_exact_session_message(&state).await;
    assert_eq!(stake(&state, "coordinator-1").await, at_stake(0, None, 0));
    for id in ["stake-message-1", "stake-message-2"] {
        message["idempotencyKey"] = json!(id);
        message["interactionId"] = json!(id);
        invoke_orchestration(
            &state,
            id,
            "interaction.message.open.exact-session",
            message.clone(),
        )
        .await;
    }
    assert_eq!(stake(&state, "coordinator-1").await, at_stake(0, None, 2));
    let descriptor = state
        .hmux_identity
        .discovery_root
        .join("session-coordinator-session.json");
    fs::write(&descriptor, exited_parent_session().to_string()).unwrap();
    assert_eq!(stake(&state, "coordinator-1").await, at_stake(0, None, 2));
    fs::remove_file(&descriptor).unwrap();
    worker_read(&state, &context, "stake-read", &json!(0), 128, None).await;
    assert_eq!(stake(&state, "coordinator-1").await, at_stake(0, None, 0));
}

#[tokio::test]
async fn the_stake_of_an_unknown_agent_or_a_wrong_request_is_refused() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    for (body, code) in [
        (
            json!({ "schemaVersion": 1, "agentId": "agent-nobody" }),
            "agent_runtime_stake_agent_not_found",
        ),
        (
            json!({ "schemaVersion": 2, "agentId": "coordinator-1" }),
            "agent_runtime_stake_inspect_request_invalid",
        ),
        (
            json!({ "schemaVersion": 1, "agentId": "coordinator-1", "all": true }),
            "agent_runtime_stake_inspect_request_invalid",
        ),
    ] {
        assert_eq!(ask(&state, body).await.unwrap_err().code, code);
    }
}
