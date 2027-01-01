//! What an Agent's latest turn ran on, beside what the Agent is set to (#4181).
use super::*;

mod handover;
mod terminal_load;
mod waiting_messages;

// Each step of a handover waits on the heap: several in one scenario filled
// the test's 2 MiB stack.
fn ask<'a>(
    state: &'a ServiceState,
    body: &'a Value,
) -> impl Future<Output = Result<Value, BackendDispatchError>> + 'a {
    Box::pin(crate::agent_compaction::handover::ask(state, body))
}

fn advance<'a>(
    state: &'a ServiceState,
    id: &'a AgentIdV1,
) -> impl Future<Output = Result<(), BackendDispatchError>> + 'a {
    Box::pin(crate::agent_compaction::handover::advance(state, id))
}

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

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_terminal_move_without_a_selection_launches_on_the_last_model_used() {
    let (root, _destination, mut state, launcher) =
        setup_provider(vec![LaunchOutcome::Succeed], "claude").await;
    append_records(root.path(), &turn(NOW, NOW, "claude-opus-5-6"));
    // The provider reports the new model only on the answer.
    let model = "claude-sonnet-5-6";
    let [prompt, mut reply] = turn(NOW, NOW, model);
    reply.as_object_mut().unwrap().remove("requestedModel");
    append_records(root.path(), &[prompt, reply]);

    let plan = preview(&state, "move-after-model-change").await.unwrap()["plan"].clone();
    assert!(plan["source"]["model"].is_null());
    write_provider_inspection(&state, "claude", CONVERSATION, "exited", Some(&plan), None);
    repin(&mut state);
    apply(&state, plan).await.unwrap();
    let requests = launcher.requests();
    assert_eq!(requests.len(), 1);
    let args = &requests[0].provider_arguments;
    for expected in [["--model", model], ["--effort", "high"]] {
        assert!(args.windows(2).any(|pair| pair == expected), "{args:?}");
    }
}

#[tokio::test]
async fn a_late_answer_keeps_the_last_model_unless_a_newer_pick_replaced_it() {
    let model = "claude-sonnet-5-6";
    let picked = "claude-haiku-5-5";
    for (change, expected) in [
        (Relaunch::PermissionOnly, model),
        (Relaunch::Picked(picked), picked),
    ] {
        let (root, _destination, state) = claude_agent(None).await;
        let before = "1970-01-01T00:00:01.000Z";
        let after = "1970-01-01T00:00:03.000Z";
        append_records(root.path(), &turn(before, before, "claude-opus-5-6"));
        append_records(root.path(), &turn(before, before, model));
        let [prompt, answer] = turn(before, after, model);
        append_records(root.path(), &[prompt]);
        relaunched_with(&state, change, 2_000).await;
        assert_eq!(next_model(&state).await.as_deref(), Some(expected));
        append_records(root.path(), &[answer]);
        assert_eq!(next_model(&state).await.as_deref(), Some(expected));
        append_records(root.path(), &turn(after, after, model));
        assert_eq!(next_model(&state).await.as_deref(), Some(model));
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
    assert_eq!(
        next_model(&state).await.as_deref(),
        Some("claude-sonnet-5-6")
    );
}

async fn next_model(state: &ServiceState) -> Option<String> {
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let selection = state
        .store
        .agent_runtime_selection(&id)
        .await
        .unwrap()
        .unwrap();
    agent_runtime_transition_apply::successor_model(state, &selection).await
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

fn boundary(end: i64, duration_ms: i64) -> Value {
    let at = chrono::DateTime::from_timestamp_millis(end)
        .unwrap()
        .to_rfc3339();
    json!({
        "type":"system","subtype":"compact_boundary","timestamp":at,
        "compactMetadata":{"durationMs":duration_ms}
    })
}

#[tokio::test]
async fn agent_load_follows_the_bound_file_and_keeps_the_window_over_local_midnight() {
    use crate::agent_compaction::{OPERATION, run_loop};
    let (root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let state = std::sync::Arc::new(state);
    let now = crate::now_ms().unwrap();
    let mut request = orchestration_backend_request(&state, "load", "", Value::Null);
    assert_eq!(OPERATION, "agent_runtime.load.v1");
    request.operation = OPERATION.into();
    request.expected.required_capabilities = vec![OPERATION.into()];
    request.body =
        json!({"schemaVersion":1, "agentId":"coordinator-1","dayStartMs":now - 25 * 60_000});
    append_records(root.path(), &[boundary(now - 26 * 60_000, 25 * 60_000)]);
    let first = dispatch(&state, &request).await.unwrap();
    assert_eq!(first["load"]["heldUpSeconds"], 1500);
    assert_eq!(first["load"]["todayCompactionCount"], 0);
    assert!(first["load"].get("line").is_none());
    assert!(first["load"].get("episode").is_none());

    let mut feed = state.agent_runtime_changes.feed();
    let worker = tokio::spawn(run_loop(state.clone()));
    append_records(root.path(), &[boundary(now, 24 * 60_000)]);
    tokio::time::timeout(std::time::Duration::from_secs(5), feed.next())
        .await
        .unwrap()
        .unwrap();
    let answer = dispatch(&state, &request).await.unwrap();
    let fact = &answer["load"];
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
            "canHandover",
            "line",
            "long",
            "compactionCount",
            "todayCompactionCount",
            "todayHeldUpSeconds",
            "heldUpSeconds",
            "toldAgent",
            "episode",
            "untilMs",
        ])
    );
    assert_eq!(fact["heldUpSeconds"], 2940);
    assert_eq!(fact["todayCompactionCount"], 1);
    assert_eq!(fact["todayHeldUpSeconds"], 1440);
    assert!(fact["episode"].as_str().is_some_and(|key| !key.is_empty()));
    // An app that shows no handover sends the line's own ID. That must not
    // cancel one or delete a kept text.
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let handover = json!({"schemaVersion":1,"agentId":id,"action":"handover"});
    ask(&state, &handover).await.unwrap();
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    request.body["hideEpisode"] = fact["episode"].clone();
    for step in [
        dure_app_sqlite::ContextStep::Waiting,
        dure_app_sqlite::ContextStep::Uncertain("Work remains.".into()),
    ] {
        job.step = step;
        state.store.keep_context_action(&job, None).await.unwrap();
        let both = dispatch(&state, &request).await.unwrap();
        assert_eq!(both["load"]["episode"], fact["episode"]);
        assert_ne!(both["load"]["handover"]["episode"], fact["episode"]);
        assert!(both["load"]["handover"]["episode"].is_string());
        assert!(state.store.context_action(&id).await.unwrap().is_some());
    }
    state.store.finish_context_action(&id).await.unwrap();
    let hidden = dispatch(&state, &request).await.unwrap();
    assert!(hidden["load"].get("line").is_none());
    assert_eq!(hidden["load"]["episode"], fact["episode"]);
    request.body["future"] = json!(true);
    assert!(dispatch(&state, &request).await.is_err());
    worker.abort();
}

#[tokio::test]
async fn agent_load_reuses_the_runtime_inspection_error_on_a_bad_clock() {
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
    append_records(root.path(), &[boundary(now, 20)]);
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
    append_records(root.path(), &[boundary(crate::now_ms().unwrap(), 20)]);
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
        let stop = boundary(now - hours * 3_600_000, 20);
        append_records(root.path(), &vec![stop.clone(); 6]);
        if hours == ages[0] {
            append_records(
                root.path(),
                &[
                    json!({"type":"user","timestamp":stop["timestamp"],"message":{"role":"user",
                "content":"Dure · coordinator-1\n\nDure: you may have too much to do. In the last 3 hours you compacted 6 times."}}),
                ],
            );
        }
    }
    let body = json!({"schemaVersion":1,"agentId":"coordinator-1","dayStartMs":now});
    let answer = crate::agent_compaction::read(&state, &body).await.unwrap();
    assert_eq!(answer["load"]["line"], "often");
    assert_eq!(answer["load"]["toldAgent"], true);
}

async fn open_question() -> (TempDir, TempDir, ServiceState) {
    let (root, destination, mut state) = claude_agent(None).await;
    write_restart_inspection(
        &mut state,
        "claude",
        json!({"activity":"working","attention":"input_required","attention_id":"question-1"}),
        false,
        None,
    );
    (root, destination, state)
}

#[tokio::test]
async fn compaction_open_question_blocks_neither_another_agent_nor_its_own_view() {
    let (root, _destination, mut state) = open_question().await;
    let path = &state.hmux_identity.executable_path;
    let script = crate::fixture_programs::script_at(path);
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
    let boundary = boundary(now, 20);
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
    let (_root, _destination, state) = open_question().await;
    crate::agent_compaction::checks::check_no_terminal_pause(
        &state,
        &AgentIdV1::new("coordinator-1").unwrap(),
    )
    .await;
}

#[tokio::test]
async fn handover_joins_the_same_pending_request_and_rejects_untrusted_text() {
    let (_root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let mut request = orchestration_backend_request(&state, "handover", "", Value::Null);
    request.operation = "agent_runtime.reduce_context.v1".into();
    request.expected.required_capabilities = vec![request.operation.clone()];
    request.body = json!({"schemaVersion":1,"agentId":"coordinator-1","action":"handover"});
    let first = dispatch(&state, &request).await.unwrap();
    assert_eq!(first["state"], "waiting");
    assert_eq!(dispatch(&state, &request).await.unwrap(), first);
    request.body["text"] = json!("/clear");
    assert!(dispatch(&state, &request).await.is_err());
}

#[tokio::test]
async fn handover_never_retypes_an_uncertain_terminal_write_or_takes_an_earlier_answer() {
    use dure_app_sqlite::ContextStep;
    let (root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let body = json!({"schemaVersion":1,"agentId":id,"action":"handover"});
    append_records(root.path(), &turn(NOW, NOW, "opus"));
    write_restart_inspection(
        &mut state,
        "claude",
        json!({"activity":"working"}),
        false,
        None,
    );
    ask(&state, &body).await.unwrap();
    advance(&state, &id).await.unwrap();
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    assert_eq!(job.step, ContextStep::Waiting);
    job.step = ContextStep::Writing {
        turns: 1,
        offset: 0,
    };
    state.store.keep_context_action(&job, None).await.unwrap();
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    advance(&state, &id).await.unwrap();
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        ContextStep::Failed("interrupted".into())
    );
    ask(&state, &body).await.unwrap();
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    job.step = ContextStep::Writing {
        turns: 0,
        offset: 0,
    };
    state.store.keep_context_action(&job, None).await.unwrap();
    advance(&state, &id).await.unwrap();
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        ContextStep::Failed("unconfirmed".into())
    );
    ask(&state, &body).await.unwrap();
    write_restart_inspection_for(&mut state, "claude", json!({}), false, None, "different");
    advance(&state, &id).await.unwrap();
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        ContextStep::Failed("changed".into())
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn terminal_handover_recovers_the_saved_answer_across_stop_commit_and_first_prompt() {
    let (_root, _destination, state, deliverer, id, message) =
        switched_terminal(json!({}), [DeliveryOutcome::Succeed]).await;
    advance(&state, &id).await.unwrap();
    advance(&state, &id).await.unwrap();
    assert_eq!(deliverer.requests().len(), 1);
    assert_eq!(deliverer.requests()[0].handoff, message);
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}

type SwitchedTerminal = (
    TempDir,
    TempDir,
    ServiceState,
    FakePromptDeliverer,
    AgentIdV1,
    String,
);

fn switched_terminal(
    target: Value,
    outcomes: impl IntoIterator<Item = DeliveryOutcome>,
) -> impl Future<Output = SwitchedTerminal> {
    switch_with_handover(target, outcomes, false)
}

fn switch_with_handover(
    target: Value,
    outcomes: impl IntoIterator<Item = DeliveryOutcome>,
    from_phone: bool,
) -> impl Future<Output = SwitchedTerminal> {
    Box::pin(switch_terminal(target, outcomes, from_phone))
}

async fn switch_terminal(
    target: Value,
    outcomes: impl IntoIterator<Item = DeliveryOutcome>,
    from_phone: bool,
) -> SwitchedTerminal {
    use crate::agent_compaction::handover::prompt;
    use dure_app_sqlite::ContextStep;
    let (root, _destination, mut state, launcher) =
        setup_provider(vec![LaunchOutcome::Succeed], "claude").await;
    make_fixture_mutation_authority(&mut state);
    let deliverer = FakePromptDeliverer::new(outcomes);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    write_restart_inspection(&mut state, "claude", json!({}), false, None);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    if from_phone {
        let result = Box::pin(crate::agent_compaction::phone::act(
            &state,
            &id,
            "device",
            dure_hub_protocol::agent_context::ContextRequest::Handover {
                action_id: "press".into(),
            },
            &dure_phone_hub::permission::PhonePermission::always(),
        ))
        .await
        .unwrap();
        assert_eq!(
            result,
            dure_hub_protocol::agent_context::ContextOutcome::Accepted
        );
    } else {
        ask(
            &state,
            &json!({"schemaVersion":1,"agentId":id,"action":"handover"}),
        )
        .await
        .unwrap();
    }
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    let path = root.path().join(format!(
        ".claude/projects/original-project/{CONVERSATION}.jsonl"
    ));
    let offset = fs::metadata(&path).unwrap().len();
    job.step = ContextStep::Writing { turns: 1, offset };
    state.store.keep_context_action(&job, None).await.unwrap();
    append_records(
        root.path(),
        &[
            json!({"type":"user","uuid":"asked","timestamp":NOW,"message":{"role":"user","content":prompt(&job)}}),
            json!({"type":"system","subtype":"compact_boundary","timestamp":NOW,"compactMetadata":{"trigger":"auto"}}),
            json!({"type":"user","isCompactSummary":true,"message":{"role":"user","content":"Earlier work"}}),
            json!({"type":"assistant","uuid":"wrote","timestamp":NOW,"message":{"role":"assistant","content":"Work remains.","stop_reason":"end_turn"}}),
        ],
    );
    write_restart_inspection(
        &mut state,
        "claude",
        json!({"turn_completed_count":"2"}),
        false,
        None,
    );
    advance(&state, &id).await.unwrap();
    let kept = state.store.context_action(&id).await.unwrap().unwrap();
    let ContextStep::Ready(message) = kept.step else {
        panic!("expected durable answer, got {:?}", kept.step)
    };
    assert!(message.ends_with("\n\nWork remains."));
    let admitted = active_switch(&state).await.unwrap();
    assert_eq!(admitted.intent.idempotency_key, job.key);
    assert!(deliverer.requests().is_empty());
    advance(&state, &id).await.unwrap();
    assert!(launcher.requests().is_empty());
    write_restart_inspection_for(
        &mut state,
        "claude",
        json!({"target":target}),
        false,
        Some(&admitted.intent.operation_id),
        "019f0000-0000-7000-8000-000000000190",
    );
    let stopped = state
        .store
        .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: admitted.updated_at_ms,
        })
        .await
        .unwrap();
    let outcome = agent_runtime_transition_apply::drive_locked(&state, stopped, None)
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
    ));
    let launches = launcher.requests();
    assert_eq!(launches.len(), 1);
    assert!(launches[0].provider_conversation_ref.is_none());
    assert!(
        !launches[0]
            .provider_arguments
            .iter()
            .any(|v| v.contains(CONVERSATION) || v.contains("Work remains."))
    );
    assert!(
        state
            .store
            .context_holds_terminal(&launches[0].session_id, None)
            .await
            .unwrap()
    );

    (root, _destination, state, deliverer, id, message)
}

async fn missed_handover(target: Value, uncertain: bool, attempts: usize) {
    let (_root, _destination, state, deliverer, id, message) = switched_terminal(
        target,
        vec![DeliveryOutcome::Fail("workflow_prompt_provider_busy", uncertain); 5],
    )
    .await;
    for _ in 0..5 {
        advance(&state, &id).await.unwrap();
    }
    assert_eq!(deliverer.requests().len(), attempts);
    // An attempted prompt can still be confirmed on a later tick. Watching
    // for that confirmation must not fence any other message.
    let job = state.store.context_action(&id).await.unwrap().unwrap();
    assert!(
        !state
            .store
            .context_holds_terminal(job.terminal.as_deref().unwrap(), None)
            .await
            .unwrap()
    );
    assert_eq!(
        state.store.context_actions().await.unwrap().contains(&id),
        attempts > 0
    );
    let reply = ask(
        &state,
        &json!({"schemaVersion":1,"agentId":id,"action":"handover"}),
    )
    .await
    .unwrap();
    assert_eq!(reply["state"], "uncertain");
    assert!(
        serde_json::to_string(&state.store.context_action(&id).await.unwrap())
            .unwrap()
            .contains("Work remains.")
    );
    assert!(deliverer.requests().iter().all(|r| r.handoff == message));
    let load = json!({"schemaVersion":1,"agentId":id,"dayStartMs":crate::now_ms().unwrap(),"hideEpisode":reply["episode"]});
    crate::agent_compaction::read(&state, &load).await.unwrap();
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_a_person_typed_first() {
    missed_handover(json!({"agentRuntimeState":{"terminal_epoch":"worker-terminal","revision":"1",
        "observed_through_output_seq":"0","lifecycle":"running","activity":"waiting","attention":"none",
        "source":"provider_event","fresh_prompt":{"state":"let_go","reason":"person_prompt"}}}),false,0).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_lost_receipt_is_never_retyped() {
    missed_handover(json!({}), true, 1).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_stops_after_three_certain_refusals() {
    missed_handover(json!({}), false, 3).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_early_process_exit_releases_messages() {
    missed_handover(json!({"lifecycle":"exited","health":"exited"}), false, 0).await;
}

#[tokio::test]
async fn handover_native_input_operation_keeps_the_persons_message() {
    let (_root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let mut run = existing_session_run_body();
    run["session"]["providerId"] = json!("claude");
    invoke_orchestration(&state, "managed-inbox", "run.create", run).await;
    let body = json!({"schemaVersion":1,"agentId":"coordinator-1","action":"handover"});
    ask(&state, &body).await.unwrap();
    let mut request = orchestration_backend_request(&state, "hold-input", "", Value::Null);
    request.operation = "agent_runtime.native.input".into();
    request.expected.required_capabilities.clear();
    request.body = json!({"schemaVersion":1,"agentId":"coordinator-1","text":"After the handover","keepDuringHandover":true,
        "expectedSelectionRevision":1,"expectedTerminalEpoch":"coordinator-terminal"});
    let receipt = dispatch(&state, &request).await.unwrap();
    assert_eq!(receipt["receipt"]["state"], "kept_in_inbox");
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM workflow_interactions WHERE record_json LIKE '%After the handover%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    pool.close().await;
    assert_eq!(count, 1);
}

#[tokio::test]
async fn handover_direct_input_mixed_into_the_turn_keeps_the_source() {
    use crate::agent_compaction::handover::prompt;
    use dure_app_sqlite::ContextStep;
    let (root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    ask(
        &state,
        &json!({"schemaVersion":1,"agentId":id,"action":"handover"}),
    )
    .await
    .unwrap();
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    let path = root.path().join(format!(
        ".claude/projects/original-project/{CONVERSATION}.jsonl"
    ));
    job.step = ContextStep::Writing {
        turns: 1,
        offset: fs::metadata(path).unwrap().len(),
    };
    state.store.keep_context_action(&job, None).await.unwrap();
    append_records(
        root.path(),
        &[
            json!({"type":"user","uuid":"asked","timestamp":NOW,"message":{"role":"user","content":prompt(&job)}}),
            json!({"type":"user","uuid":"person","timestamp":NOW,"message":{"role":"user","content":"Another task"}}),
            json!({"type":"assistant","uuid":"wrote","timestamp":NOW,"message":{"role":"assistant","content":"Wrong","stop_reason":"end_turn"}}),
        ],
    );
    write_restart_inspection(
        &mut state,
        "claude",
        json!({"turn_completed_count":"2"}),
        false,
        None,
    );
    advance(&state, &id).await.unwrap();
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        ContextStep::Failed("interleaved".into())
    );
    assert!(active_switch(&state).await.is_none());
}

#[tokio::test]
async fn handover_an_unreachable_host_cannot_hold_the_inbox_forever() {
    let (_root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    ask(
        &state,
        &json!({"schemaVersion":1,"agentId":id,"action":"handover"}),
    )
    .await
    .unwrap();
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    job.progress_at_ms = crate::now_ms().unwrap() - 600_000;
    state.store.keep_context_action(&job, None).await.unwrap();
    write_session_inspections(&state, &Value::Null, &Value::Null);
    advance(&state, &id).await.unwrap();
    assert!(state.store.context_actions().await.unwrap().is_empty());
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        dure_app_sqlite::ContextStep::Failed("unconfirmed".into())
    );
}

#[tokio::test]
async fn handover_terminal_waits_out_an_approval() {
    wait_for_terminal_rest(json!({"attention":"approval_required","attention_id":"approval-1"}))
        .await;
}

#[tokio::test]
async fn handover_terminal_waits_out_background_work() {
    wait_for_terminal_rest(json!({"background_work":true})).await;
}

async fn wait_for_terminal_rest(activity: Value) {
    use crate::agent_compaction::handover::TEST_CLOCK;
    let (_root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    write_restart_inspection(&mut state, "claude", activity, false, None);
    let body = json!({"schemaVersion":1,"agentId":id,"action":"handover"});
    let receipt = ask(&state, &body).await.unwrap();
    TEST_CLOCK
        .scope(crate::now_ms().unwrap() + 601_000, advance(&state, &id))
        .await
        .unwrap();
    let job = state.store.context_action(&id).await.unwrap().unwrap();
    assert_eq!(job.step, dure_app_sqlite::ContextStep::Waiting);
    assert_eq!(receipt["state"], "waiting");
    assert!(job.waiting);
    let load = json!({"schemaVersion":1,"agentId":id,"dayStartMs":crate::now_ms().unwrap()});
    assert_eq!(
        crate::agent_compaction::read(&state, &load).await.unwrap()["load"]["handover"]["state"],
        "waiting"
    );
    assert!(
        state
            .store
            .context_holds_terminal("coordinator-session", None)
            .await
            .unwrap()
    );
}

async fn ready_terminal() -> (TempDir, TempDir, ServiceState, AgentIdV1) {
    let (root, destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    ask(
        &state,
        &json!({"schemaVersion":1,"agentId":id,"action":"handover"}),
    )
    .await
    .unwrap();
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    job.step = dure_app_sqlite::ContextStep::Ready("Saved answer".into());
    state.store.keep_context_action(&job, None).await.unwrap();
    (root, destination, state, id)
}

#[tokio::test]
async fn handover_ready_before_admission_times_out_when_the_selection_cannot_be_read() {
    use crate::agent_compaction::handover::TEST_CLOCK;
    let (_root, _destination, state, id) = ready_terminal().await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE agent_runtime_selections SET selection_json = '{'")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    assert!(
        crate::agent_runtime_projection::read_locked(&state, &id)
            .await
            .is_err()
    );
    TEST_CLOCK
        .scope(crate::now_ms().unwrap() + 601_000, advance(&state, &id))
        .await
        .unwrap();
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        dure_app_sqlite::ContextStep::Failed("unconfirmed".into())
    );
    assert!(active_switch(&state).await.is_none());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_admitted_with_exited_source_leaves_recovery_in_charge() {
    admitted_source(Some(source_inspection("claude", "exited", None))).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_admitted_with_unreadable_source_leaves_recovery_in_charge() {
    admitted_source(Some(Value::Null)).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_admitted_with_live_source_retires_only_after_rest() {
    admitted_source(None).await;
}

async fn admitted_source(source: Option<Value>) {
    use crate::agent_compaction::handover::TEST_CLOCK;
    use dure_app_sqlite::ContextStep;
    let (_root, _destination, mut state, id) = ready_terminal().await;
    advance(&state, &id).await.unwrap();
    let journal = active_switch(&state).await.unwrap();
    assert_eq!(
        journal.state,
        dure_app::AgentRuntimeTransitionStateV1::Admitted
    );
    if let Some(source) = &source {
        write_session_inspections(&state, source, &Value::Null);
        state.hmux_identity = resolve_hmux_toolchain_identity(
            &state.hmux_identity.executable_path,
            &state.hmux_identity.runtime_executable_path,
            &state.hmux_identity.discovery_root,
        )
        .unwrap();
    } else {
        write_restart_inspection(
            &mut state,
            "claude",
            json!({"background_work":true}),
            false,
            None,
        );
    }
    let later = journal.updated_at_ms + 601_000;
    TEST_CLOCK.scope(later, advance(&state, &id)).await.unwrap();
    assert_eq!(active_switch(&state).await.as_ref(), Some(&journal));
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        ContextStep::Ready("Saved answer".into())
    );
    if source.is_none() {
        write_restart_inspection(&mut state, "claude", json!({}), false, None);
        TEST_CLOCK
            .scope(later + 601_000, advance(&state, &id))
            .await
            .unwrap();
        assert!(active_switch(&state).await.is_some());
        TEST_CLOCK
            .scope(later + 1_202_000, advance(&state, &id))
            .await
            .unwrap();
        assert!(active_switch(&state).await.is_none());
        assert_eq!(
            state.store.context_action(&id).await.unwrap().unwrap().step,
            ContextStep::Failed("unconfirmed".into())
        );
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn handover_an_older_backend_resumed_the_same_terminal_conversation() {
    let (_root, _destination, mut state, deliverer, id, _) =
        switched_terminal(json!({}), [DeliveryOutcome::Succeed]).await;
    let job = state.store.context_action(&id).await.unwrap().unwrap();
    let journal = state
        .store
        .agent_runtime_transition_by_idempotency_key(&job.key)
        .await
        .unwrap()
        .unwrap();
    write_restart_inspection(
        &mut state,
        "claude",
        json!({}),
        false,
        Some(&journal.intent.operation_id),
    );
    advance(&state, &id).await.unwrap();
    assert!(deliverer.requests().is_empty());
    assert_eq!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        dure_app_sqlite::ContextStep::Failed("changed".into())
    );
}
