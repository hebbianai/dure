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

#[tokio::test]
async fn an_agent_says_what_its_latest_turn_ran_on_and_whether_it_is_set_to_that() {
    let (opus, sonnet) = ("claude-opus-5-6", "claude-sonnet-5-6");
    for (selected, turns, ran, differs) in [
        (
            None,
            &[Turn::Reply(sonnet), Turn::Reply(opus)][..],
            Some(opus),
            false,
        ),
        (
            Some("claude-opus-5-6[1m]"),
            &[Turn::Reply(opus)][..],
            Some(opus),
            false,
        ),
        (Some(sonnet), &[Turn::Reply(opus)][..], Some(opus), true),
        (
            Some("sonnet"),
            &[Turn::Reply(opus), Turn::Limit("Opus")][..],
            Some(opus),
            true,
        ),
        (Some(opus), &[][..], None, false),
    ] {
        let (root, _destination, state) = claude_agent(selected).await;
        record_turns(root.path(), turns);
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

#[tokio::test]
async fn a_turn_from_before_the_selection_does_not_differ_from_it() {
    let (root, _destination, state) = claude_agent(Some("claude-sonnet-5-6")).await;
    let at = "1970-01-01T00:00:00.000Z";
    append_records(
        root.path(),
        &[
            json!({"type": "assistant", "timestamp": at, "effort": "high",
            "message": {"role": "assistant", "model": "claude-opus-5-6", "content": "Done"}}),
        ],
    );
    let answer = listed(&state, json!(["coordinator-1"])).await.unwrap();
    let agent = &answer["agents"][0];
    assert_eq!(
        agent["latestTurn"],
        json!({"model": "claude-opus-5-6", "effort": "high", "atMs": 0})
    );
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
