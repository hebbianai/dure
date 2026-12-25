//! A schedule that sends its prompt to an agent that exists (#3508): which
//! clients save and read one, and for which agents it is saved.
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
    let body = check_in("check-in", &agent, true);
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

    // Sending is not built yet: when both are due, only the other one runs.
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    let runs = state.store.schedule_occurrences(None, 10).await.unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].schedule_id.as_str(), "every-minute");
    assert_eq!(launcher.requests().len(), 1);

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

    let end = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: chat.agent.clone(),
    };
    crate::agent_runtime_close_apply::apply(state, "end-the-agent", end)
        .await
        .unwrap();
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
