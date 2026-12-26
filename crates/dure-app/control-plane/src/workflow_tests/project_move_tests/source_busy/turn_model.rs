//! What an Agent's latest turn ran on, beside what the Agent is set to (#4181).
use super::*;

async fn listed(state: &ServiceState, agents: Value) -> Result<Value, BackendDispatchError> {
    let mut request = orchestration_backend_request(state, "turn-models", "", Value::Null);
    request.operation = "agent_runtime.turn_model.list".into();
    request.expected.required_capabilities.clear();
    request.body = json!({"schemaVersion": 1, "agentIds": agents});
    dispatch(state, &request).await
}

async fn claude_agent(selected: Option<&str>) -> (TempDir, TempDir, ServiceState) {
    let (root, destination, mut state, _launcher) = setup_provider_running(
        Vec::new(),
        "claude",
        AgentInteractionProfileV1::NativeCli,
        selected,
        CONVERSATION,
    )
    .await;
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    (root, destination, state)
}

/// Claude's records of a prompt and the reply of `model` to it.
fn turn(asked_at: &str, replied_at: &str, model: &str) -> [Value; 2] {
    [
        json!({"type": "user", "timestamp": asked_at, "message": {"role": "user", "content": "Go"}}),
        json!({"type": "assistant", "timestamp": replied_at, "requestedModel": model, "effort": "high",
            "message": {"role": "assistant", "model": model, "content": "Done"}}),
    ]
}

/// Long after the fixture's selection was made.
const NOW: &str = "2026-12-26T10:00:00.000Z";

#[tokio::test]
async fn an_agent_says_what_its_latest_turn_ran_on_and_whether_it_is_set_to_that() {
    let (opus, sonnet) = ("claude-opus-5-6", "claude-sonnet-5-6");
    for (selected, turns, ran, differs) in [
        (None, vec![sonnet, opus], Some(opus), false),
        (Some("claude-opus-5-6[1m]"), vec![opus], Some(opus), false),
        (Some(sonnet), vec![opus], Some(opus), true),
        (Some("sonnet"), vec![sonnet, opus], Some(opus), true),
        (Some(opus), vec![], None, false),
    ] {
        let (root, _destination, state) = claude_agent(selected).await;
        for model in turns {
            append_records(root.path(), &turn(NOW, NOW, model));
        }
        // Claude's own message about a limit is no turn.
        record_turns(root.path(), &[Turn::Limit("Opus")]);
        let answer = listed(&state, json!(["coordinator-1", "nobody-1"]))
            .await
            .unwrap();
        let agents = answer["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 1, "an unknown Agent is left out: {answer}");
        let agent = &agents[0];
        assert_eq!(agent["agentId"], "coordinator-1");
        assert_eq!(agent["selected"]["model"], json!(selected));
        assert_eq!(agent["latestTurn"]["model"], json!(ran), "{selected:?}");
        assert_eq!(agent["latestTurn"]["atMs"].is_i64(), ran.is_some());
        assert_eq!(agent["differs"], differs, "{selected:?}: {agent}");
    }
}

/// A model picked while the Agent works reaches its next call only.
#[tokio::test]
async fn a_reply_to_a_prompt_from_before_the_selection_does_not_differ_from_it() {
    let (root, _destination, state) = claude_agent(Some("claude-sonnet-5-6")).await;
    append_records(
        root.path(),
        &turn("1970-01-01T00:00:00.000Z", NOW, "claude-opus-5-6"),
    );
    let answer = listed(&state, json!(["coordinator-1"])).await.unwrap();
    let agent = &answer["agents"][0];
    assert_eq!(agent["latestTurn"]["model"], "claude-opus-5-6");
    assert_eq!(agent["latestTurn"]["effort"], "high");
    assert_eq!(agent["differs"], false);
}

#[tokio::test]
async fn a_request_for_too_many_agents_is_refused() {
    let (_root, _destination, state) = claude_agent(None).await;
    let error = listed(&state, json!(vec!["coordinator-1"; 1025])).await;
    assert_eq!(
        error.unwrap_err().code,
        "agent_runtime_inspect_request_invalid"
    );
}
