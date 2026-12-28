//! A schedule that sends its prompt to an agent that exists (#3508): which
//! clients save and read one and its occurrences, for which agents it is
//! saved, and what it does once its agent has ended.
use super::*;
use schedule_runtime::ScheduleForm;

/// A client that names the capability, as one that reads such a schedule does.
fn knows() -> ScheduleForm {
    ScheduleForm::of(&["schedule.agent_target_v1".to_owned()])
}

fn check_in(schedule: &str, agent: &AgentIdV1, enabled: bool) -> Value {
    json!({
        "schemaVersion": 1, "scheduleId": schedule, "expectedRevision": 0,
        "idempotencyKey": format!("{schedule}-create"), "name": "Check-in", "enabled": enabled,
        "expression": "* * * * *", "timezone": "UTC",
        "agentPrompt": { "agentId": agent, "prompt": "How is it going?" },
    })
}

async fn answered(
    state: &ServiceState,
    form: ScheduleForm,
    operation: &str,
    body: &Value,
) -> Value {
    schedule_runtime::invoke(state, form, operation, body)
        .await
        .unwrap()
}

/// Ends the agent, as `dure stop --keep` does.
async fn end(state: &ServiceState, agent: &AgentIdV1) {
    let end = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
    };
    crate::agent_runtime_close_apply::apply(state, "end-the-agent", end)
        .await
        .unwrap();
}

async fn refused(
    state: &ServiceState,
    form: ScheduleForm,
    operation: &str,
    body: &Value,
) -> String {
    schedule_runtime::invoke(state, form, operation, body)
        .await
        .unwrap_err()
        .code
}

/// A client from before this target accepts only a schedule with a template:
/// it goes on listing those, and is told by name about one it can't read
/// before anything changes.
#[tokio::test]
async fn only_a_client_that_knows_the_target_saves_and_reads_such_a_schedule() {
    let (root, state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    prepare_schedule(&root, &state).await;
    let agent = known_agent(&state, "agent-1", "project-one").await;
    let older = ScheduleForm::default();
    let body = check_in("check-in", &agent, false);
    assert_eq!(
        refused(&state, older, "schedule.put", &body).await,
        "schedule_request_invalid"
    );
    let created = answered(&state, knows(), "schedule.put", &body).await;
    assert_eq!(created["schedule"]["agentPrompt"], body["agentPrompt"]);
    assert!(created["schedule"].get("runTemplate").is_none());

    let list = json!({ "schemaVersion": 1, "maxItems": 10 });
    let listed = |answer: Value| {
        let schedules = answer["schedules"].as_array().unwrap().clone();
        let id = |schedule: &Value| schedule["scheduleId"].as_str().unwrap().to_owned();
        schedules.iter().map(id).collect::<Vec<_>>()
    };
    assert_eq!(
        listed(answered(&state, older, "schedule.list", &list).await),
        ["every-minute"]
    );
    assert_eq!(
        listed(answered(&state, knows(), "schedule.list", &list).await),
        ["check-in", "every-minute"]
    );

    let show = json!({ "schemaVersion": 1, "scheduleId": "check-in" });
    assert_eq!(
        refused(&state, older, "schedule.show", &show).await,
        "schedule_agent_target_unsupported"
    );
    assert_eq!(
        answered(&state, knows(), "schedule.show", &show).await["schedule"],
        created["schedule"]
    );

    let delete = json!({ "schemaVersion": 1, "scheduleId": "check-in", "expectedRevision": 1,
        "idempotencyKey": "check-in-delete" });
    assert_eq!(
        refused(&state, older, "schedule.delete", &delete).await,
        "schedule_agent_target_unsupported"
    );
    let kept = answered(&state, knows(), "schedule.show", &show).await;
    assert_eq!(kept["schedule"], created["schedule"]);

    // It is off, so only the other one runs when both are due. It can't be
    // turned on for an agent this backend never ran, which has nowhere to
    // take a prompt.
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let runs = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].schedule_id.as_str(), "every-minute");
    assert_eq!(launcher.requests().len(), 1);
    let mut on = check_in("check-in", &agent, true);
    on["expectedRevision"] = json!(1);
    on["idempotencyKey"] = json!("check-in-on");
    assert_eq!(
        refused(&state, knows(), "schedule.put", &on).await,
        "schedule_agent_not_found"
    );

    let deleted = answered(&state, knows(), "schedule.delete", &delete).await;
    assert!(deleted["schedule"]["deletedAtMs"].is_number());
}

/// A schedule is saved for an agent this backend has that has not ended. One
/// that is off sends nothing, so the schedule an ended agent had is still
/// saved as paused.
#[tokio::test]
async fn a_schedule_is_saved_only_for_an_agent_it_could_send_to() {
    let chat = conversation::chat_agent().await;
    let state = &chat.state;
    let stranger = AgentIdV1::new("never-here").unwrap();
    assert_eq!(
        refused(
            state,
            knows(),
            "schedule.put",
            &check_in("stranger", &stranger, true)
        )
        .await,
        "schedule_agent_not_found"
    );
    let running = check_in("check-in", &chat.agent, true);
    answered(state, knows(), "schedule.put", &running).await;

    end(state, &chat.agent).await;
    let again = check_in("after-the-end", &chat.agent, true);
    assert_eq!(
        refused(state, knows(), "schedule.put", &again).await,
        "schedule_agent_ended"
    );
    let mut paused = check_in("check-in", &chat.agent, false);
    paused["expectedRevision"] = json!(1);
    paused["idempotencyKey"] = json!("check-in-pause");
    let saved = answered(state, knows(), "schedule.put", &paused).await;
    assert_eq!(saved["schedule"]["enabled"], false);
    assert_eq!(saved["schedule"]["agentPrompt"], running["agentPrompt"]);
}

/// A client from before this target reads no occurrence of such a schedule
/// and asks for none. One that knows it reads which agent each prompt goes
/// to and, while the prompt waits, how that agent stands.
#[tokio::test]
async fn only_a_client_that_knows_the_target_reads_and_asks_for_its_occurrences() {
    let chat = conversation::chat_agent().await;
    let state = &chat.state;
    let older = ScheduleForm::default();
    let body = check_in("check-in", &chat.agent, true);
    answered(state, knows(), "schedule.put", &body).await;
    schedule_runtime::tick(state, 120_000).await.unwrap();

    let all = json!({ "schemaVersion": 1, "maxItems": 10, "includeRuntime": true });
    let listed = async |form| answered(state, form, "schedule.occurrences", &all).await;
    assert_eq!(listed(older).await["occurrences"], json!([]));
    let read = listed(knows()).await;
    let waiting = &read["occurrences"][0];
    assert_eq!(read["occurrences"].as_array().unwrap().len(), 1);
    assert_eq!(waiting["agentId"], json!(chat.agent));
    assert_eq!(waiting["launchState"], "pending");
    assert_eq!(
        waiting["runtime"]["conversation"]["activity"], "working",
        "its prompt is in the conversation's queue: {waiting}"
    );

    let one = json!({ "schemaVersion": 1, "idempotencyKey": waiting["idempotencyKey"] });
    assert_eq!(
        refused(state, older, "schedule.inspect", &one).await,
        "schedule_agent_target_unsupported"
    );
    let inspected = answered(state, knows(), "schedule.inspect", &one).await;
    assert_eq!(inspected["occurrence"]["agentId"], json!(chat.agent));

    let now = json!({ "schemaVersion": 1, "scheduleId": "check-in", "expectedRevision": 1,
        "idempotencyKey": "check-in-now" });
    assert_eq!(
        refused(state, older, "schedule.run_once", &now).await,
        "schedule_agent_target_unsupported"
    );
    let asked = answered(state, knows(), "schedule.run_once", &now).await;
    assert_eq!(asked["occurrence"]["agentId"], json!(chat.agent));
    // The one that waits stands for it too.
    schedule_runtime::tick(state, 120_001).await.unwrap();
    let merged = answered(
        state,
        knows(),
        "schedule.inspect",
        &json!({
        "schemaVersion": 1, "idempotencyKey": "check-in-now" }),
    )
    .await;
    assert_eq!(merged["occurrence"]["errorCode"], "schedule_prompt_merged");
}

/// A stop that was asked for has ended nothing yet, and can still be refused:
/// the agent runs on, so its schedule stays on and the prompt waits.
#[tokio::test]
async fn a_stop_that_has_not_stopped_the_agent_leaves_its_schedule_on() {
    use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_unwaited};
    let chat = conversation::chat_agent().await;
    let state = &chat.state;
    let body = check_in("check-in", &chat.agent, true);
    answered(state, knows(), "schedule.put", &body).await;
    let (observed, _) = read_unwaited(state, &chat.agent).await.unwrap();
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = observed
    else {
        panic!("the agent runs")
    };
    state
        .store
        .admit_agent_runtime_close(&dure_app::AgentRuntimeCloseIntentV1 {
            schema_version: dure_app::AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            operation_id: dure_app::OperationIdV1::new("stop-asked-for").unwrap(),
            idempotency_key: "stop-asked-for-key".into(),
            source: *selection,
            source_authority: *authority,
            stopped_transition: None,
            requested_at_ms: crate::now_ms().unwrap(),
        })
        .await
        .unwrap();

    schedule_runtime::tick(state, 120_000).await.unwrap();
    let waiting = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(
        waiting[0].launch_state,
        dure_app::ScheduleLaunchStateV1::Pending
    );
    let show = json!({ "schemaVersion": 1, "scheduleId": "check-in" });
    let on = answered(state, knows(), "schedule.show", &show).await;
    assert_eq!(on["schedule"]["enabled"], true);
}

/// An agent that was ended takes no prompt again, and a schedule never starts
/// it (#3249): the schedule turns itself off, and its occurrence says why.
#[tokio::test]
async fn a_schedule_whose_agent_was_ended_turns_itself_off_and_says_why() {
    let chat = conversation::chat_agent().await;
    let state = &chat.state;
    let body = check_in("check-in", &chat.agent, true);
    answered(state, knows(), "schedule.put", &body).await;
    end(state, &chat.agent).await;

    schedule_runtime::tick(state, 120_000).await.unwrap();
    let ended = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(ended[0].error_code.as_deref(), Some("schedule_agent_ended"));
    let show = json!({ "schemaVersion": 1, "scheduleId": "check-in" });
    let off = answered(state, knows(), "schedule.show", &show).await;
    assert_eq!(off["schedule"]["enabled"], false);
    assert_eq!(off["schedule"]["revision"], 2);
    assert_eq!(off["schedule"]["agentPrompt"], body["agentPrompt"]);

    // Off, it is due no more.
    schedule_runtime::tick(state, 180_000).await.unwrap();
    let after = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(after, ended);
}

#[tokio::test]
async fn an_ended_agent_explains_why_a_schedule_with_a_reserved_prompt_stopped() {
    let chat = conversation::chat_agent().await;
    let state = &chat.state;
    let body = check_in("check-in", &chat.agent, true);
    answered(state, knows(), "schedule.put", &body).await;
    schedule_runtime::tick(state, 120_000).await.unwrap();
    let binding = state
        .agent_conversations
        .service()
        .binding_for_agent(&chat.agent)
        .await
        .unwrap()
        .unwrap();
    let answer =
        crate::workflow_tests::deliver_input_tests::reserve_for_withdrawal(state, &binding, false)
            .await;
    end(state, &chat.agent).await;
    schedule_runtime::tick(state, 120_001).await.unwrap();
    let ended = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].error_code.as_deref(), Some("schedule_agent_ended"));
    let kept = state
        .agent_conversations
        .kept(&binding.interaction_session_id, &answer.client_message_id)
        .await
        .unwrap();
    assert!(
        matches!(kept, Some(dure_app::AgentInputReceiptV1::Turn {receipt})
        if receipt.state == dure_app::AgentTurnEffectStateV1::Uncertain)
    );
}

/// A prompt that waited in the queue of an agent that was then ended is
/// taken back, so that no later turn starts with one its occurrence says
/// was not sent.
#[tokio::test]
async fn a_prompt_that_waited_for_an_agent_that_ended_is_taken_back() {
    let chat = conversation::chat_agent().await;
    let state = &chat.state;
    let body = check_in("check-in", &chat.agent, true);
    answered(state, knows(), "schedule.put", &body).await;
    let queued = async || {
        let conversations = state.agent_conversations.service();
        let binding = conversations.binding_for_agent(&chat.agent).await;
        let binding = binding.unwrap().expect("the agent's conversation");
        let page = crate::agent_conversation_outcome::read_tail(&state.store, &binding, 1).await;
        let page = page.unwrap().expect("its conversation as it is now");
        page.queued_inputs.inputs.len()
    };
    schedule_runtime::tick(state, 120_000).await.unwrap();
    assert_eq!(queued().await, 1);
    end(state, &chat.agent).await;

    schedule_runtime::tick(state, 120_001).await.unwrap();
    assert_eq!(queued().await, 0);
    let ended = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(ended[0].error_code.as_deref(), Some("schedule_agent_ended"));
}
