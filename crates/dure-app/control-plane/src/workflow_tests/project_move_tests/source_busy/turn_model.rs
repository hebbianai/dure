//! What an Agent's latest turn ran on, beside what the Agent is set to (#4181).
use super::*;

async fn listed(state: &ServiceState, agents: Value) -> Result<Value, BackendDispatchError> {
    let mut request = orchestration_backend_request(state, "turn-models", "", Value::Null);
    request.operation = "agent_runtime.turn_model.list".into();
    request.expected.required_capabilities.clear();
    request.body = json!({"schemaVersion": 1, "agents": agents});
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
        let answer = listed(
            &state,
            json!([{"agentId": "coordinator-1"}, {"agentId": "nobody-1"}]),
        )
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
    let answer = listed(&state, json!([{"agentId": "coordinator-1"}]))
        .await
        .unwrap();
    let agent = &answer["agents"][0];
    assert_eq!(agent["latestTurn"]["model"], "claude-opus-5-6");
    assert_eq!(agent["latestTurn"]["effort"], "high");
    assert_eq!(agent["differs"], false);
}

/// The answer is kept while the conversation's file stays as it was read, and
/// read again once it changes.
#[tokio::test]
async fn an_unchanged_conversation_is_not_read_again() {
    let (root, _destination, state) = claude_agent(None).await;
    append_records(root.path(), &turn(NOW, NOW, "claude-opus-5-6"));
    let ran = async || {
        let answer = listed(&state, json!([{"agentId": "coordinator-1"}]))
            .await
            .unwrap();
        answer["agents"][0]["latestTurn"]["model"].clone()
    };
    assert_eq!(ran().await, "claude-opus-5-6");
    let path = root.path().join(format!(
        ".claude/projects/original-project/{CONVERSATION}.jsonl"
    ));
    let read_at = fs::metadata(&path).unwrap().modified().unwrap();
    let other = fs::read_to_string(&path)
        .unwrap()
        .replace("claude-opus-5-6", "claude-opus-5-5");
    fs::write(&path, other).unwrap();
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(read_at).unwrap();
    assert_eq!(ran().await, "claude-opus-5-6");
    append_records(root.path(), &turn(NOW, NOW, "claude-sonnet-5-6"));
    assert_eq!(ran().await, "claude-sonnet-5-6");
}

/// A caller that has just asked the Host says which conversation it runs. It
/// is then read, though the Host would name another, and only from the
/// Agent's own account.
#[tokio::test]
async fn the_conversation_a_caller_names_is_read_without_asking_the_host() {
    let (root, _destination, state) = claude_agent(None).await;
    append_records(root.path(), &turn(NOW, NOW, "claude-opus-5-6"));
    let named = "019f0000-0000-7000-8000-000000004181";
    let write = |folder: &str, conversation: &str| {
        let project = root.path().join(folder);
        fs::create_dir_all(&project).unwrap();
        let records = turn(NOW, NOW, "claude-sonnet-5-6").map(|record| format!("{record}\n"));
        fs::write(
            project.join(format!("{conversation}.jsonl")),
            records.concat(),
        )
        .unwrap();
    };
    write(".claude/projects/original-project", named);
    let elsewhere = "019f0000-0000-7000-8000-000000004182";
    write(
        ".dure/accounts/claude-other/projects/original-project",
        elsewhere,
    );
    let own = "coordinator-session";
    for (session, conversation, ran) in [
        (own, named, json!("claude-sonnet-5-6")),
        // The Agent runs in another Session, so its own Host is asked.
        ("another-session", named, json!("claude-opus-5-6")),
        (own, elsewhere, Value::Null),
        (own, "../original-project/x", Value::Null),
    ] {
        let running = json!({"sessionId": session, "conversationId": conversation});
        let agent = json!({"agentId": "coordinator-1", "running": running});
        let answer = listed(&state, json!([agent])).await.unwrap();
        assert_eq!(
            answer["agents"][0]["latestTurn"]["model"], ran,
            "{session} {conversation}"
        );
    }
}

#[tokio::test]
async fn a_request_for_too_many_agents_is_refused() {
    let (_root, _destination, state) = claude_agent(None).await;
    let error = listed(
        &state,
        json!(vec![json!({"agentId": "coordinator-1"}); 1025]),
    )
    .await;
    assert_eq!(
        error.unwrap_err().code,
        "agent_runtime_inspect_request_invalid"
    );
}

#[tokio::test]
async fn compaction_follows_the_bound_file_and_keeps_the_window_over_local_midnight() {
    use crate::agent_compaction::{OPERATION, run_loop};
    let (root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let state = std::sync::Arc::new(state);
    let now = crate::now_ms().unwrap();
    let append = |end, ms: i64| {
        let at = chrono::DateTime::from_timestamp_millis(end)
            .unwrap()
            .to_rfc3339();
        append_records(
            root.path(),
            &[json!({
                "type":"system","subtype":"compact_boundary","timestamp":at,
                "compactMetadata":{"durationMs":ms}
            })],
        );
    };
    let mut request = orchestration_backend_request(&state, "compaction", "", Value::Null);
    request.operation = OPERATION.into();
    request.expected.required_capabilities = vec![OPERATION.into()];
    request.body =
        json!({"schemaVersion":1, "agentId":"coordinator-1","dayStartMs":now - 25 * 60_000});
    append(now - 26 * 60_000, 25 * 60_000);
    let first = dispatch(&state, &request).await.unwrap();
    assert_eq!(first["compaction"]["figureSeconds"], 1500);
    assert_eq!(first["compaction"]["todayCount"], 0);
    assert!(first["compaction"].get("line").is_none());

    let mut feed = state.agent_runtime_changes.feed();
    let worker = tokio::spawn(run_loop(state.clone()));
    append(now, 24 * 60_000);
    tokio::time::timeout(std::time::Duration::from_secs(5), feed.next())
        .await
        .unwrap()
        .unwrap();
    let answer = dispatch(&state, &request).await.unwrap();
    let fact = &answer["compaction"];
    assert_eq!(fact["line"], "long");
    let keys: std::collections::BTreeSet<_> = fact
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        std::collections::BTreeSet::from([
            "line",
            "long",
            "compactionCount",
            "todayCount",
            "todaySeconds",
            "figureSeconds",
            "toldAgent",
            "episode",
            "untilMs",
        ])
    );
    assert_eq!(fact["figureSeconds"], 2940);
    assert_eq!(fact["todayCount"], 1);
    assert_eq!(fact["todaySeconds"], 1440);
    request.body["hideEpisode"] = fact["episode"].clone();
    let hidden = dispatch(&state, &request).await.unwrap();
    assert!(hidden["compaction"].get("line").is_none());
    worker.abort();
}

#[tokio::test]
async fn compaction_reuses_the_runtime_inspection_error_on_a_bad_clock() {
    let (_root, _destination, state) = claude_agent(None).await;
    let error = crate::agent_compaction::read(
        &state,
        &json!({"schemaVersion":1,"agentId":"coordinator-1","dayStartMs":0}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "agent_runtime_inspect_request_invalid");
}

#[tokio::test]
async fn compaction_start_pass_follows_unmanaged_terminals_without_a_view() {
    let (root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let now = crate::now_ms().unwrap();
    append_records(
        root.path(),
        &[json!({"type":"system","subtype":"compact_boundary",
        "timestamp":chrono::DateTime::from_timestamp_millis(now).unwrap().to_rfc3339(),
        "compactMetadata":{"durationMs":20}})],
    );
    let state = std::sync::Arc::new(state);
    let mut feed = state.agent_runtime_changes.feed();
    let worker = tokio::spawn(crate::agent_compaction::run_loop(state.clone()));
    tokio::time::timeout(std::time::Duration::from_secs(8), feed.next())
        .await
        .unwrap()
        .unwrap();
    worker.abort();
}

#[tokio::test]
async fn compaction_restart_recognizes_the_typed_notice_in_claudes_record() {
    terminal_restart(AgentInteractionProfileV1::NativeCli, &[5, 3, 1]).await;
    terminal_restart(AgentInteractionProfileV1::NativeCli, &[10, 8, 6, 4, 2]).await;
}

#[tokio::test]
async fn compaction_chat_recovers_a_receipt_from_its_former_terminal() {
    terminal_restart(AgentInteractionProfileV1::StructuredProtocol, &[5, 3, 1]).await;
}

#[tokio::test]
async fn compaction_startup_limits_cold_reads_as_well_as_binding() {
    let (root, _destination, state) = claude_agent(None).await;
    append_records(
        root.path(),
        &[json!({"type":"system","subtype":"compact_boundary",
        "timestamp":chrono::DateTime::from_timestamp_millis(crate::now_ms().unwrap()).unwrap().to_rfc3339(),"compactMetadata":{"durationMs":20}})],
    );
    crate::agent_compaction::checks::check_cold_permit(
        &state,
        AgentIdV1::new("coordinator-1").unwrap(),
    )
    .await;
}

async fn terminal_restart(mode: AgentInteractionProfileV1, ages: &[i64]) {
    let (root, _destination, mut state, _) = setup_provider_mode(Vec::new(), "claude", mode).await;
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    let now = crate::now_ms().unwrap();
    for &hours in ages {
        let at = chrono::DateTime::from_timestamp_millis(now - hours * 3_600_000)
            .unwrap()
            .to_rfc3339();
        let boundary = json!({"type":"system","subtype":"compact_boundary","timestamp":at,"compactMetadata":{"durationMs":20}});
        append_records(root.path(), &vec![boundary; 6]);
        if hours == ages[0] {
            append_records(
                root.path(),
                &[
                    json!({"type":"user","timestamp":at,"message":{"role":"user",
                "content":"Dure · coordinator-1\n\nDure: you may have too much to do. In the last 3 hours you compacted 6 times."}}),
                ],
            );
        }
    }
    let body = json!({"schemaVersion":1,"agentId":"coordinator-1","dayStartMs":now});
    let answer = crate::agent_compaction::read(&state, &body).await.unwrap();
    assert_eq!(answer["compaction"]["line"], "often");
    assert_eq!(answer["compaction"]["toldAgent"], true);
}

#[tokio::test]
async fn compaction_open_question_blocks_neither_another_agent_nor_its_own_view() {
    let (root, _destination, mut state) = claude_agent(None).await;
    write_restart_inspection(
        &mut state,
        "claude",
        json!({"activity":"working","attention":"input_required","attention_id":"question-1"}),
        false,
        None,
    );
    let path = &state.hmux_identity.executable_path;
    let script = fs::read_to_string(path).unwrap();
    let gate = root.path().join("block");
    let calls = root.path().join("calls");
    write_fixture_executable(
        path,
        format!(
            "#!/bin/sh\necho attempt >> '{}'\nwhile test -f '{}'; do sleep 0.05; done\n{}",
            calls.display(),
            gate.display(),
            script
        ),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    make_fixture_mutation_authority(&mut state);
    let now = crate::now_ms().unwrap();
    let boundary = json!({"type":"system","subtype":"compact_boundary","timestamp":chrono::DateTime::from_timestamp_millis(now).unwrap().to_rfc3339(),"compactMetadata":{"durationMs":20}});
    append_records(root.path(), &vec![boundary.clone(); 5]);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let state = std::sync::Arc::new(state);
    let mut feed = state.agent_runtime_changes.feed();
    state.compactions.runtime_changed(&id);
    let worker = tokio::spawn(crate::agent_compaction::run_loop(state.clone()));
    let wait = std::time::Duration::from_secs(8);
    tokio::time::timeout(wait, feed.next())
        .await
        .unwrap()
        .unwrap();
    let attempts = || fs::read_to_string(&calls).unwrap().lines().count();
    let before = attempts();
    fs::write(&gate, "").unwrap();
    append_records(root.path(), std::slice::from_ref(&boundary));
    tokio::time::timeout(wait, async {
        while attempts() == before {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    crate::agent_compaction::verify_unblocked_for_test(&state, &id).await;
    fs::remove_file(&gate).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let after = attempts();
    append_records(root.path(), &[boundary]);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(attempts(), after);
    worker.abort();
}

#[tokio::test]
async fn compaction_an_open_question_starts_no_pause() {
    let (_root, _destination, mut state) = claude_agent(None).await;
    write_restart_inspection(
        &mut state,
        "claude",
        json!({"activity":"working","attention":"input_required","attention_id":"question-1"}),
        false,
        None,
    );
    crate::agent_compaction::checks::check_no_terminal_pause(
        &state,
        &AgentIdV1::new("coordinator-1").unwrap(),
    )
    .await;
}
