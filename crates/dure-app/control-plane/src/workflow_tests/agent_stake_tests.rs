use super::agent_manager_tests::choose;
use super::child_result_delivery_tests::{BusyLead, apply_registered_child, manage_coordinator};
use super::inbox_digest_tests::worker_read;
use super::*;
use crate::child_result_delivery::{self, ChildResultDeliveries};
use crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START;
use dure_app::{
    AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore, AgentGoalWriter,
    AgentSpawnJournalStateV1,
};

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

async fn terminal_close(state: &ServiceState, agent_id: &AgentIdV1) -> AgentRuntimeCloseIntentV1 {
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
    AgentRuntimeCloseIntentV1 {
        schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
        operation_id: OperationIdV1::new("stake-removal").unwrap(),
        idempotency_key: "stake-removal-key".into(),
        source,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
        stopped_transition: None,
        requested_at_ms: now_ms().unwrap(),
    }
}

/// Ends the terminal Agent's session and keeps the Agent, as
/// `dure stop --keep` does.
pub(super) async fn stop_and_keep(state: &ServiceState, agent_id: &AgentIdV1) {
    let intent = terminal_close(state, agent_id).await;
    state
        .store
        .admit_agent_runtime_close(&intent)
        .await
        .unwrap();
    finish_stop(state, agent_id).await;
}

/// Records that the Agent's close, or the removal that [`remove`] takes up,
/// stopped its runtime.
pub(super) async fn finish_stop(state: &ServiceState, agent_id: &AgentIdV1) {
    end_close(state, agent_id, AgentRuntimeCloseAdvanceV1::Stopped).await;
}

/// Records that the Agent's close, or the removal that [`remove`] takes up,
/// was refused before it stopped anything: the Agent runs on.
pub(super) async fn refuse_stop(state: &ServiceState, agent_id: &AgentIdV1) {
    end_close(
        state,
        agent_id,
        AgentRuntimeCloseAdvanceV1::source_retained(None),
    )
    .await;
}

async fn end_close(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    advance: AgentRuntimeCloseAdvanceV1,
) {
    let close = state
        .store
        .effective_agent_runtime_close(agent_id)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id: close.intent.operation_id,
            expected_journal_revision: close.journal_revision,
            advance,
            advanced_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
}

/// Takes up the Agent's removal. One that still runs is stopped by it next.
pub(super) async fn remove(state: &ServiceState, agent_id: &AgentIdV1) {
    // One that was stopped and kept is removed by the close it has.
    let intent = match state
        .store
        .effective_agent_runtime_close(agent_id)
        .await
        .unwrap()
    {
        Some(close) => close.intent,
        None => terminal_close(state, agent_id).await,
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

/// A worker whose brief the Host holds, as behind a first-run question, goes on
/// once a person answers, so its lead manages it. One whose provider never
/// started is nothing to lose.
#[tokio::test]
async fn a_worker_counts_from_its_start_whatever_its_launch_came_to() {
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture_with_delivery(
        vec![
            LaunchOutcome::Succeed,
            LaunchOutcome::Fail("provider_missing"),
        ],
        vec![DeliveryOutcome::Fail(WORKFLOW_PROMPT_HELD_FOR_START, true)],
    )
    .await;
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    // Claude's brief never rides its launch command: the Host is given it to type.
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        crate::fixture_programs::shell().to_str().unwrap(),
        false,
    ));
    for (name, expected) in [
        ("held", AgentSpawnJournalStateV1::PromptDeliveryUncertain),
        ("unstarted", AgentSpawnJournalStateV1::RetryRequired),
    ] {
        let run = apply_registered_child(
            &state,
            json!({
                "parentAgent": { "agentId": lead_id },
                "providerId": "claude",
                "agentName": name,
                "idempotencyKey": format!("stake-{name}"),
            }),
            Some("fix the issue"),
        )
        .await;
        assert_eq!(run.state, expected, "{name}");
    }
    assert_eq!(stake(&state, lead_id.as_str()).await, at_stake(1, None, 0));
}

/// An answer to the Agent's own question waits in the same inbox. The question
/// itself is the Agent's own record.
#[tokio::test]
async fn an_answer_the_agent_has_not_read_is_at_stake() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (context, session) = prepare_exact_session_run(&state).await;
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    manage_coordinator(&state).await;
    invoke_orchestration(
        &state,
        "stake-question",
        "interaction.open",
        json!({
            "schemaVersion": 1, "idempotencyKey": "stake-question",
            "writeCapability": context["interactionCapability"],
            "expectedDispatchRevision": context["dispatchRevision"], "openedAtMs": 1_200,
            "interaction": {
                "kind": "decision",
                "common": {
                    "id": "stake-question", "target": context["target"], "author": context["participant"],
                    "audience": { "grants": [context["coordinatorGrant"].clone()] },
                    "title": "Choose a scope", "descriptionMarkdown": "Select one."
                },
                "response": {
                    "kind": "select", "minSelections": 1, "maxSelections": 1,
                    "options": [{ "id": "local", "label": "Local" }, { "id": "remote", "label": "Remote" }]
                },
                "replyCapability": context["coordinatorReplyCapability"]
            }
        }),
    )
    .await;
    assert_eq!(stake(&state, agent_id.as_str()).await, at_stake(0, None, 0));
    invoke_orchestration(
        &state,
        "stake-answer",
        "interaction.decision.answer.exact-session",
        json!({
            "schemaVersion": 1, "session": session, "expectedDispatchRevision": 2,
            "expectedReplyCapability": context["coordinatorReplyCapability"],
            "idempotencyKey": "stake-answer", "interactionId": "stake-question", "expectedRevision": 1,
            "answer": { "kind": "select", "optionIds": ["local"] }, "answeredAtMs": 1_300
        }),
    )
    .await;
    assert_eq!(stake(&state, agent_id.as_str()).await, at_stake(0, None, 1));
    worker_read(&state, &context, "stake-answer-read", &json!(0), 128, None).await;
    assert_eq!(stake(&state, agent_id.as_str()).await, at_stake(0, None, 0));
}

#[tokio::test]
async fn a_terminal_agent_counts_the_messages_it_has_not_read() {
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

/// Stopping a Chat lead through `agent_runtime.stop` (what plain `dure stop`
/// calls) leaves it closed under Ended (`RuntimeStop`) with its manager,
/// children, open goal and queued unread Messages intact (#2424).
#[tokio::test]
async fn stopping_a_chat_lead_keeps_its_manager_children_goal_and_unread_messages() {
    let (_root, mut state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-1", "work-2"]).await;
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            lead.lead.binding.provider_id.clone(),
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: false,
                attach_count: Arc::new(AtomicUsize::new(0)),
                attach_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let lead_id = lead.lead.binding.agent_id.clone();
    known_agent(&state, "agent-director", "project-one").await;
    choose(
        &state,
        &[lead_id.as_str()],
        json!({ "agentId": "agent-director" }),
    )
    .await
    .unwrap();
    lead.provider.lack_steering();
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    state
        .store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: lead_id.clone(),
                expected_revision: 0,
                idempotency_key: "stop-keeps-goal".into(),
                objective: "Keep goal across stop".into(),
                status: AgentGoalStatusV1::Active,
                detail: None,
            },
            AgentGoalWriter::Person,
            20,
        )
        .await
        .unwrap();
    assert_eq!(
        stake(&state, lead_id.as_str()).await,
        at_stake(2, Some("active"), 1)
    );

    let mut wire = orchestration_backend_request(&state, "stop-chat-lead", "", Value::Null);
    wire.operation = "agent_runtime.stop".into();
    wire.expected.required_capabilities = vec!["agent_runtime.stop".into()];
    wire.body = json!({ "schemaVersion": 1, "agentId": lead_id.as_str() });
    let stopped = dispatch(&state, &wire).await.unwrap();
    assert_eq!(stopped, json!({ "schemaVersion": 1, "stopped": true }));

    assert!(matches!(
        crate::agent_runtime_projection::read_from(&state.store, &lead_id)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Closed {
            owner: dure_app::AgentRuntimeCloseOwnerV1::RuntimeStop,
            ..
        }
    ));
    assert_eq!(
        crate::agent_manager::manager_of(&state.store, &lead_id)
            .await
            .unwrap()
            .as_ref()
            .map(AgentIdV1::as_str),
        Some("agent-director")
    );
    assert_eq!(
        stake(&state, lead_id.as_str()).await,
        at_stake(2, Some("active"), 1)
    );
}
