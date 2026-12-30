use super::*;
use crate::agent_compaction::{read, report_current_for_test};
use std::io::Write;

fn input(provider: &str, at: i64, text: &str) -> Value {
    let timestamp = chrono::DateTime::from_timestamp_millis(at)
        .unwrap()
        .to_rfc3339();
    if provider == "claude" {
        json!({"type":"user","uuid":format!("prompt-{at}"),"timestamp":timestamp,
            "message":{"role":"user","content":text}})
    } else {
        json!({"type":"event_msg","timestamp":timestamp,
            "payload":{"type":"user_message","message":text}})
    }
}

fn append(root: &TempDir, provider: &str, lines: &[Value]) {
    if provider == "claude" {
        append_records(root.path(), lines);
    } else {
        let path = root
            .path()
            .join(format!(".codex/sessions/rollout-{CONVERSATION}.jsonl"));
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
    }
}

#[tokio::test]
async fn terminal_load_counts_turn_inputs_once_and_remembers_the_notice() {
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) =
            setup_provider_mode(vec![], provider, AgentInteractionProfileV1::NativeCli).await;
        write_restart_inspection(
            &mut state,
            provider,
            json!({"activity":"working"}),
            false,
            None,
        );
        let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let now = crate::now_ms().unwrap() - 1000;
        let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":now});
        let mut lines: Vec<_> = (0..45).map(|n| {
            let text = match n {
                0..30 => "[dure send · from planner · label ops] check",
                30..40 => "builder finished a turn\n\nYour child Run **builder** finished a turn and is waiting for more work.",
                _ => "Go",
            };
            input(provider, now + n, text)
        }).collect();
        lines.push(lines[0].clone());
        append(&root, provider, &lines);
        let load = &read(&state, &body).await.unwrap()["load"];
        assert_eq!(load["messageCount"], 45, "{provider}: {load}");
        assert!(load.get("line").is_none());
        report_current_for_test(&state, &id).await;
        assert!(deliverer.requests().is_empty());
        append(
            &root,
            provider,
            &[input(
                provider,
                now + 45,
                "Dure inbox message: abc123\nRead and acknowledge it with the installed dure-orchestration tools.",
            )],
        );
        let load = &read(&state, &body).await.unwrap()["load"];
        assert_eq!(load["messageCount"], 46);
        assert_eq!(load["line"], "messages");
        assert_eq!(
            load["senders"],
            json!([{"kind":"agent","name":"planner","count":30},
            {"kind":"agent","name":"builder","count":10}])
        );
        report_current_for_test(&state, &id).await;
        let notice = &deliverer.requests()[0].handoff;
        assert!(
            notice.contains(
                "you got 46 messages: 30 from planner, 10 from builder and 6 from others."
            )
        );
        append(
            &root,
            provider,
            &[
                input(provider, now + 46, notice),
                input(provider, now + 47, "Next"),
            ],
        );
        state.compactions = Default::default();
        state.typed_messages = Default::default();
        let again = &read(&state, &body).await.unwrap()["load"];
        assert_eq!(again["messageCount"], 47);
        assert_eq!(again["toldAgent"], true);
        report_current_for_test(&state, &id).await;
        assert_eq!(deliverer.requests().len(), 1);
    }
}

#[tokio::test]
async fn terminal_load_leaves_a_draft_alone_and_retries_in_a_running_turn() {
    use crate::agent_compaction::checks::{draft_refusal, running_again};
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) =
            setup_provider_mode(vec![], provider, AgentInteractionProfileV1::NativeCli).await;
        let now = crate::now_ms().unwrap() - 360_000;
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":now});
        let busy = json!({"activity":"working"});
        write_restart_inspection(&mut state, provider, busy.clone(), true, None);
        let deliverer = FakePromptDeliverer::new([
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
            DeliveryOutcome::Succeed,
        ]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        let lines: Vec<_> = (0..46).map(|n| input(provider, now + n, "Go")).collect();
        append(&root, provider, &lines);
        assert_eq!(
            read(&state, &body).await.unwrap()["load"]["line"],
            "messages"
        );
        draft_refusal(&state, &id).await;
        assert_eq!(
            read(&state, &body).await.unwrap()["load"]["toldAgent"],
            false
        );
        assert_eq!(deliverer.requests().len(), 1);
        write_restart_inspection(&mut state, provider, busy, false, None);
        running_again(&state, &id).await;
        let requests = deliverer.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].delivery_idempotency_key,
            requests[1].delivery_idempotency_key
        );
        assert!(requests.iter().all(|r| matches!(&r.intent,
            dure_app::WorkflowPromptDeliveryIntentV1::AgentMessage {provider_conversation_id, ..}
                if provider_conversation_id == CONVERSATION)));
        assert_eq!(
            read(&state, &body).await.unwrap()["load"]["toldAgent"],
            true
        );
    }
}

#[tokio::test]
async fn terminal_load_follows_codex_compactions_without_inventing_a_duration() {
    let (root, _destination, mut state, _) =
        setup_provider_mode(vec![], "codex", AgentInteractionProfileV1::NativeCli).await;
    make_fixture_mutation_authority(&mut state);
    write_restart_inspection(
        &mut state,
        "codex",
        json!({"activity":"working"}),
        false,
        None,
    );
    let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    let now = crate::now_ms().unwrap() - 1000;
    let stop = |n: i64| {
        json!({"type":"compacted","timestamp":boundary(now+n, 0)["timestamp"],
        "payload":{"message":"summary","replacement_history":[]}})
    };
    append(&root, "codex", &(0..5).map(stop).collect::<Vec<_>>());
    let state = Arc::new(state);
    let mut feed = state.agent_runtime_changes.feed();
    let worker = tokio::spawn(crate::agent_compaction::run_loop(state.clone()));
    let timeout = std::time::Duration::from_secs(8);
    tokio::time::timeout(timeout, feed.next())
        .await
        .unwrap()
        .unwrap();
    assert!(deliverer.requests().is_empty());
    append(&root, "codex", &[stop(5)]);
    tokio::time::timeout(timeout, async {
        while deliverer.requests().is_empty() {
            feed.next().await.unwrap();
        }
    })
    .await
    .unwrap();
    worker.abort();
    let notices = deliverer.requests();
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0]
            .handoff
            .contains("you compacted 6 times. Every step")
    );
}

#[tokio::test]
async fn terminal_load_switches_message_sources_without_resetting_the_episode() {
    for provider in ["claude", "codex"] {
        let (root, _destination, state, _) = setup_provider_mode(
            vec![],
            provider,
            AgentInteractionProfileV1::StructuredProtocol,
        )
        .await;
        let now = crate::now_ms().unwrap() - 1000;
        let lines: Vec<_> = (0..46).map(|n| input(provider, now + n, "Go")).collect();
        append(&root, provider, &lines);
        let id = AgentIdV1::new("coordinator-1").unwrap();
        crate::agent_compaction::checks::switch_message_sources(&state, &id).await;
    }
}

#[tokio::test]
async fn terminal_load_replays_an_earlier_crossing_after_five_hours() {
    for provider in ["claude", "codex"] {
        let (root, _destination, mut state, _) =
            setup_provider_mode(vec![], provider, AgentInteractionProfileV1::NativeCli).await;
        write_restart_inspection(
            &mut state,
            provider,
            json!({"activity":"working"}),
            false,
            None,
        );
        let now = crate::now_ms().unwrap() - 1000;
        let first = now - 5 * 3_600_000;
        let mut lines: Vec<_> = (0..46).map(|n| input(provider, first + n, "Go")).collect();
        lines.push(input(provider, first + 46, "Dure · coordinator-1\n\nDure: you may have too much to do. In the last 3 hours you got 46 messages: 46 from others."));
        lines.extend((0..46).map(|n| input(provider, now + n, "Go")));
        append(&root, provider, &lines);
        let id = AgentIdV1::new("coordinator-1").unwrap();
        let body = json!({"schemaVersion":1,"agentId":id,"dayStartMs":now});
        let load = &read(&state, &body).await.unwrap()["load"];
        assert_eq!(load["messageCount"], 46);
        assert_eq!(load["line"], "messages");
        assert_eq!(load["toldAgent"], true);
        report_current_for_test(&state, &id).await;
    }
}
