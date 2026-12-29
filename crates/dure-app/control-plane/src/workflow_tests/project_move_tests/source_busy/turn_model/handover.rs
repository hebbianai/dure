use super::*;
use crate::agent_compaction::handover::TEST_CLOCK;
use dure_app_sqlite::ContextStep;

const FRESH: &str = "019f0000-0000-7000-8000-000000000190";

async fn report_prompt(state: &mut ServiceState, id: &AgentIdV1, prompt: &str) {
    let job = state.store.context_action(id).await.unwrap().unwrap();
    let journal = state
        .store
        .agent_runtime_transition_by_idempotency_key(&job.key)
        .await
        .unwrap()
        .unwrap();
    let runtime = json!({"terminal_epoch":"worker-terminal","revision":"1",
        "observed_through_output_seq":"0","lifecycle":"running","activity":"waiting",
        "attention":"none","source":"provider_event","fresh_prompt":{"state":prompt}});
    write_restart_inspection_for(
        state,
        "claude",
        json!({"target":{"agentRuntimeState":runtime}}),
        false,
        Some(&journal.intent.operation_id),
        FRESH,
    );
}

fn resend(id: &AgentIdV1, key: &str) -> Value {
    json!({"schemaVersion":1,"agentId":id,"action":"resend","episode":format!("{key}-first")})
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn startup_dialog_outlasts_the_limit_then_the_host_writes_once() {
    startup_dialog(false).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn resend_while_a_startup_dialog_is_open_keeps_only_the_hosts_copy() {
    startup_dialog(true).await;
}

async fn startup_dialog(press: bool) {
    let (_root, _destination, mut state, deliverer, id, message) = switched_terminal(
        json!({}),
        [
            DeliveryOutcome::Fail(crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    advance(&state, &id).await.unwrap();
    report_prompt(&mut state, &id, "held").await;
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    let later = job.progress_at_ms + 601_000;
    if press {
        // A previous backend already showed the button. The click reaches
        // this one before it has observed what the Host still holds.
        job.step = ContextStep::Uncertain(message.clone());
        state.store.keep_context_action(&job, None).await.unwrap();
        TEST_CLOCK
            .scope(later, ask(&state, &resend(&id, &job.key)))
            .await
            .unwrap();
    } else {
        TEST_CLOCK.scope(later, advance(&state, &id)).await.unwrap();
    }
    let load = json!({"schemaVersion":1,"agentId":id,"dayStartMs":crate::now_ms().unwrap()});
    let read = crate::agent_compaction::read(&state, &load).await.unwrap();
    assert_eq!(read["load"]["handover"]["state"], "starting");
    assert_eq!(read["load"]["handover"]["episode"], job.key);
    assert!(read["load"].get("episode").is_none());
    assert!(
        state
            .store
            .context_holds_terminal(job.terminal.as_deref().unwrap(), None)
            .await
            .unwrap()
    );
    report_prompt(&mut state, &id, "written").await;
    advance(&state, &id).await.unwrap();
    advance(&state, &id).await.unwrap();
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    assert_eq!(deliverer.requests().len(), 1);
    assert_eq!(deliverer.requests()[0].handoff, message);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_uncertain_written_prompt_finishes_without_a_click() {
    let (_root, _destination, mut state, deliverer, id, _) = switched_terminal(
        json!({}),
        [DeliveryOutcome::Fail("workflow_prompt_provider_busy", true)],
    )
    .await;
    advance(&state, &id).await.unwrap();
    assert!(matches!(
        state.store.context_action(&id).await.unwrap().unwrap().step,
        ContextStep::Uncertain(_)
    ));
    state.compactions = Default::default();
    state.compactions.restore_actions(&state).await;
    assert!(state.compactions.watches_for_test(&id));
    report_prompt(&mut state, &id, "written").await;
    advance(&state, &id).await.unwrap();
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    assert_eq!(deliverer.requests().len(), 1);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn reading_a_previously_uncertain_prompt_checks_the_host_before_offering_resend() {
    let (_root, _destination, mut state, deliverer, id, _) = switched_terminal(
        json!({}),
        [DeliveryOutcome::Fail("workflow_prompt_provider_busy", true)],
    )
    .await;
    advance(&state, &id).await.unwrap();
    let load = json!({"schemaVersion":1,"agentId":id,"dayStartMs":crate::now_ms().unwrap()});
    report_prompt(&mut state, &id, "held").await;
    let read = crate::agent_compaction::read(&state, &load).await.unwrap();
    assert_eq!(read["load"]["handover"]["state"], "starting");
    report_prompt(&mut state, &id, "written").await;
    advance(&state, &id).await.unwrap();
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    assert_eq!(deliverer.requests().len(), 1);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn resend_without_a_dispatch_types_only_once() {
    let (_root, _destination, state, deliverer, id, message) = switched_terminal(
        json!({}),
        [
            DeliveryOutcome::Fail("workflow_prompt_provider_busy", true),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    advance(&state, &id).await.unwrap();
    let job = state.store.context_action(&id).await.unwrap().unwrap();
    let request = resend(&id, &job.key);
    assert_eq!(ask(&state, &request).await.unwrap()["state"], "queued");
    assert!(ask(&state, &request).await.is_err());
    let sent = deliverer.requests();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1].handoff,
        format!("Message from the person\n\n{message}")
    );
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn messages_without_a_dispatch_follow_the_handover_once_in_order() {
    let (_root, _destination, state, deliverer, id, message) = switched_terminal(
        json!({}),
        [
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    for text in ["First", "Second"] {
        let mut request = orchestration_backend_request(&state, text, "", Value::Null);
        request.operation = "agent_runtime.native.input".into();
        request.expected.required_capabilities.clear();
        request.body = json!({"schemaVersion":1,"agentId":id,"text":text,"keepDuringHandover":true,
            "expectedSelectionRevision":2,"expectedTerminalEpoch":"worker-terminal"});
        let receipt = dispatch(&state, &request).await.unwrap();
        assert_eq!(receipt["receipt"]["state"], "kept_in_inbox");
        // An app that can't read that receipt would send the text again.
        request.body["text"] = json!("From a released app");
        request
            .body
            .as_object_mut()
            .unwrap()
            .remove("keepDuringHandover");
        assert_eq!(
            dispatch(&state, &request).await.unwrap_err().code,
            "agent_runtime_native_not_idle"
        );
        assert!(deliverer.requests().is_empty());
    }
    for _ in 0..4 {
        advance(&state, &id).await.unwrap();
    }
    let sent = deliverer.requests();
    assert_eq!(sent.len(), 3, "a refused text is kept by its sender alone");
    assert_eq!(sent[0].handoff, message);
    assert_eq!(sent[1].handoff, "Message from the person\n\nFirst");
    assert_eq!(sent[2].handoff, "Message from the person\n\nSecond");
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}

/// A message no terminal can take, or one too many, is refused while its
/// sender still has it. Those kept already go on after the handover.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_message_that_cannot_be_kept_is_refused_and_blocks_none() {
    let kept = 20;
    let (_root, _destination, state, deliverer, id, _) = switched_terminal(
        json!({}),
        std::iter::repeat_with(|| DeliveryOutcome::Succeed).take(kept + 1),
    )
    .await;
    let title = "Message from the person\n\n";
    let fits = "a".repeat(32 * 1024 - title.len());
    let send = async |text: String| {
        let mut request = orchestration_backend_request(&state, "message", "", Value::Null);
        request.operation = "agent_runtime.native.input".into();
        request.expected.required_capabilities.clear();
        request.body = json!({"schemaVersion":1,"agentId":id,"text":text,"keepDuringHandover":true,
            "expectedSelectionRevision":2,"expectedTerminalEpoch":"worker-terminal"});
        dispatch(&state, &request).await
    };
    let refused = "agent_runtime_native_not_idle";
    assert_eq!(send(format!("{fits}a")).await.unwrap_err().code, refused);
    send(fits.clone()).await.unwrap();
    for number in 1..kept {
        send(format!("Message {number}")).await.unwrap();
    }
    assert_eq!(send("one too many".into()).await.unwrap_err().code, refused);
    for _ in 0..kept + 3 {
        advance(&state, &id).await.unwrap();
    }
    let sent = deliverer.requests();
    assert_eq!(sent.len(), kept + 1);
    assert_eq!(sent[1].handoff, format!("{title}{fits}"));
    for sent in &sent {
        sent.validate().unwrap();
    }
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}

#[tokio::test]
async fn canceling_a_handover_preserves_input_across_a_refusal_and_restart() {
    let (_root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let deliverer = FakePromptDeliverer::new([
        DeliveryOutcome::Fail("workflow_prompt_provider_busy", false),
        DeliveryOutcome::Succeed,
        DeliveryOutcome::Succeed,
    ]);
    state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
    let receipt = ask(
        &state,
        &json!({"schemaVersion":1,"agentId":id,"action":"handover"}),
    )
    .await
    .unwrap();
    for text in ["One", "Two"] {
        let mut request = orchestration_backend_request(&state, text, "", Value::Null);
        request.operation = "agent_runtime.native.input".into();
        request.expected.required_capabilities.clear();
        request.body = json!({"schemaVersion":1,"agentId":id,"text":text,"keepDuringHandover":true,
            "expectedSelectionRevision":1,"expectedTerminalEpoch":"coordinator-terminal"});
        let receipt = dispatch(&state, &request).await.unwrap();
        assert_eq!(receipt["receipt"]["state"], "kept_in_inbox");
    }
    assert!(deliverer.requests().is_empty());
    let cancel = json!({"schemaVersion":1,"agentId":id,"dayStartMs":crate::now_ms().unwrap(),"hideEpisode":receipt["episode"]});
    crate::agent_compaction::read(&state, &cancel)
        .await
        .unwrap();
    assert!(
        !state
            .store
            .context_holds_terminal("coordinator-session", None)
            .await
            .unwrap()
    );
    assert_eq!(
        advance(&state, &id).await.unwrap_err().code,
        "workflow_prompt_provider_busy"
    );
    state.compactions = Default::default();
    state.compactions.restore_actions(&state).await;
    assert!(state.compactions.watches_for_test(&id));
    advance(&state, &id).await.unwrap();
    advance(&state, &id).await.unwrap();
    advance(&state, &id).await.unwrap();
    let sent = deliverer.requests();
    assert_eq!(sent.len(), 3);
    assert_eq!(
        sent[0].delivery_idempotency_key,
        sent[1].delivery_idempotency_key
    );
    assert_eq!(sent[1].handoff, "Message from the person\n\nOne");
    assert_eq!(sent[2].handoff, "Message from the person\n\nTwo");
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn resend_rechecks_a_written_prompt_even_when_the_button_is_stale() {
    let (_root, _destination, mut state, deliverer, id, _) = switched_terminal(
        json!({}),
        [
            DeliveryOutcome::Fail("workflow_prompt_provider_busy", true),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    advance(&state, &id).await.unwrap();
    let job = state.store.context_action(&id).await.unwrap().unwrap();
    report_prompt(&mut state, &id, "written").await;
    ask(&state, &resend(&id, &job.key)).await.unwrap();
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    assert_eq!(deliverer.requests().len(), 1);
}

#[tokio::test]
async fn phone_context_holds_only_accepted_terminal_text_and_locks_direct_writes() {
    use crate::phone_hub::terminal_prompt;
    use dure_hub_protocol::conversation::{AgentPromptState, ConversationRefusal};
    use dure_phone_hub::{conversation::PromptRequest, permission::PhonePermission};
    let (_root, _dest, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let ask_body = json!({"schemaVersion":1,"agentId":id,"action":"handover"});
    let request = PromptRequest {
        workspace_id: "workspace".into(),
        session_id: "coordinator-session".into(),
        expected_terminal_epoch: "coordinator-terminal".into(),
        expected_conversation_id: Some(CONVERSATION.into()),
        text: "fixture".into(),
        attachments: vec![],
        keep_during_handover: true,
    };
    let permission = PhonePermission::always();
    let mut request = request;
    let owner =
        crate::agent_runtime_session_lookup::session_owners(&state, &request.session_id, None, 2)
            .await
            .unwrap()
            .pop()
            .unwrap();
    request.workspace_id = owner.runtime_workspace_id;
    let direct = terminal_prompt(&state, &request, &permission)
        .await
        .unwrap();
    // No handover starts under a message on its way to the terminal.
    let early = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        ask(&state, &ask_body),
    );
    assert!(early.await.is_err());
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    drop(direct);
    // Without a handover the Host alone judges the terminal, as before.
    let bound = std::mem::replace(
        &mut request.expected_terminal_epoch,
        "newer-terminal".into(),
    );
    assert!(terminal_prompt(&state, &request, &permission).await.is_ok());
    request.expected_terminal_epoch = bound;
    // Another operation can hold the agent for minutes; its terminal still takes
    // messages. Once a handover waits, the text goes back instead.
    let taken = state.agent_operations.acquire(&id).await;
    assert!(terminal_prompt(&state, &request, &permission).await.is_ok());
    drop(taken);
    ask(&state, &ask_body).await.unwrap();
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    let taken = state.agent_operations.acquire(&id).await;
    let reply = terminal_prompt(&state, &request, &permission)
        .await
        .err()
        .unwrap();
    assert_eq!(reply.state, AgentPromptState::Refused);
    assert_eq!(reply.code, Some(ConversationRefusal::Unavailable));
    drop(taken);
    for step in [
        ContextStep::Waiting,
        ContextStep::Writing {
            turns: 0,
            offset: 0,
        },
        ContextStep::Ready("fixture".into()),
        ContextStep::Starting("fixture".into()),
        ContextStep::Draining,
        ContextStep::Failed("changed".into()),
        ContextStep::Uncertain("fixture".into()),
    ] {
        job.step = step;
        state.store.keep_context_action(&job, None).await.unwrap();
        let (load, _) = crate::agent_compaction::phone::reading(&state, &id)
            .await
            .unwrap();
        let status = load.and_then(|load| load.handover);
        let expected = match job.step {
            ContextStep::Waiting => Some("waiting"),
            ContextStep::Writing { .. } | ContextStep::Ready(_) => Some("writing"),
            ContextStep::Starting(_) => Some("starting"),
            ContextStep::Draining => None,
            ContextStep::Failed(_) => Some("failed"),
            ContextStep::Uncertain(_) => Some("uncertain"),
        };
        assert_eq!(status.as_ref().map(|h| h.state.as_str()), expected);
        if let Some(status) = status {
            assert_eq!(status.reason.is_some(), expected == Some("failed"));
            assert_eq!(
                status.episode.ends_with("-first"),
                expected == Some("uncertain")
            );
        }
        for accessible in [false, true] {
            request.keep_during_handover = accessible;
            let reply = terminal_prompt(&state, &request, &permission)
                .await
                .err()
                .unwrap();
            if accessible {
                assert_eq!(reply.state, AgentPromptState::Waiting);
            } else {
                assert_eq!(reply.state, AgentPromptState::Refused);
                assert_eq!(reply.code, Some(ConversationRefusal::Unavailable));
            }
        }
        let kept = state.store.context_action(&id).await.unwrap().unwrap();
        assert_eq!(kept.messages.len(), job.messages.len() + 1);
        job = kept;
    }
    for step in [
        ContextStep::Failed("changed".into()),
        ContextStep::Uncertain("fixture".into()),
    ] {
        job.step = step;
        job.messages.clear();
        state.store.keep_context_action(&job, None).await.unwrap();
        for accessible in [false, true] {
            request.keep_during_handover = accessible;
            assert!(terminal_prompt(&state, &request, &permission).await.is_ok());
        }
    }
    job.step = ContextStep::Waiting;
    state.store.keep_context_action(&job, None).await.unwrap();
    let denied = PhonePermission::told_by(|| false);
    assert_eq!(
        terminal_prompt(&state, &request, &denied)
            .await
            .err()
            .unwrap()
            .state,
        AgentPromptState::Refused
    );
    request.attachments.push("attachment".into());
    assert_eq!(
        terminal_prompt(&state, &request, &permission)
            .await
            .err()
            .unwrap()
            .code,
        Some(ConversationRefusal::Unavailable)
    );
    request.attachments.clear();
    request.text = "a".repeat(32 * 1024);
    assert_eq!(
        terminal_prompt(&state, &request, &permission)
            .await
            .err()
            .unwrap()
            .state,
        AgentPromptState::Refused
    );
    assert_eq!(state.store.context_action(&id).await.unwrap().unwrap(), job);
    request.text = "fixture".into();
    for _ in 0..20 {
        assert_eq!(
            terminal_prompt(&state, &request, &permission)
                .await
                .err()
                .unwrap()
                .state,
            AgentPromptState::Waiting
        );
    }
    assert_eq!(
        terminal_prompt(&state, &request, &permission)
            .await
            .err()
            .unwrap()
            .code,
        Some(ConversationRefusal::Unavailable)
    );
    assert_eq!(
        state
            .store
            .context_action(&id)
            .await
            .unwrap()
            .unwrap()
            .messages
            .len(),
        20
    );
}

#[tokio::test]
async fn phone_context_start_key_outlives_a_cancel_an_end_and_a_backend_restart() {
    use crate::agent_compaction::phone;
    use dure_hub_protocol::agent_context::{ContextOutcome::*, ContextRequest::*};
    use dure_phone_hub::permission::PhonePermission;
    let (_root, _dest, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let press = async |state: &ServiceState, request| {
        phone::act(state, &id, "device", request, &PhonePermission::always())
            .await
            .unwrap()
    };
    let start = |action_id: &str| Handover {
        action_id: action_id.into(),
    };
    assert_eq!(press(&state, start("one")).await, Accepted);
    let job = state.store.context_action(&id).await.unwrap().unwrap();
    assert_eq!(press(&state, Cancel { episode: job.key }).await, Accepted);
    state.compactions = Default::default();
    assert_eq!(press(&state, start("one")).await, Accepted);
    assert!(state.store.context_action(&id).await.unwrap().is_none());

    let compact = Compact {
        action_id: "two".into(),
    };
    assert_eq!(press(&state, compact.clone()).await, Accepted);
    state.store.finish_context_action(&id).await.unwrap();
    state.compactions = Default::default();
    assert_eq!(press(&state, compact).await, Accepted);
    assert!(state.store.context_action(&id).await.unwrap().is_none());

    assert_eq!(press(&state, start("three")).await, Accepted);
    assert!(state.store.context_action(&id).await.unwrap().is_some());
}

#[tokio::test]
async fn phone_context_long_line_has_independent_dismissal_and_no_sender_data() {
    use crate::agent_compaction::phone;
    use dure_hub_protocol::agent_context::{ContextOutcome::*, ContextRequest::Dismiss};
    use dure_phone_hub::permission::PhonePermission;
    let (root, _destination, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let now = crate::now_ms().unwrap();
    append_records(root.path(), &[boundary(now - 1, 3_000_000)]);
    let (load, until) = phone::reading(&state, &id).await.unwrap();
    let load = load.unwrap();
    assert!(load.can_handover && load.can_compact);
    assert!(until > now);
    let line = load.line.unwrap();
    assert_eq!(line.held_up_seconds, 3000);
    let denied = PhonePermission::told_by(|| false);
    assert_eq!(
        phone::act(
            &state,
            &id,
            "d",
            dure_hub_protocol::agent_context::ContextRequest::Handover {
                action_id: "press".into()
            },
            &denied
        )
        .await
        .unwrap(),
        Refused
    );
    assert!(state.store.context_action(&id).await.unwrap().is_none());
    let hide = async |episode: String| {
        phone::act(
            &state,
            &id,
            "d",
            Dismiss { episode },
            &PhonePermission::always(),
        )
        .await
        .unwrap()
    };
    assert_eq!(hide("old".into()).await, Stale);
    assert_eq!(
        phone::reading(&state, &id)
            .await
            .unwrap()
            .0
            .unwrap()
            .line
            .as_ref(),
        Some(&line)
    );
    assert_eq!(hide(line.episode.clone()).await, Accepted);
    assert!(phone::reading(&state, &id).await.unwrap().0.is_none());
    assert_eq!(hide(line.episode).await, Stale);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn phone_context_follows_the_rebound_terminal_among_desktop_messages_once() {
    use crate::phone_hub::terminal_prompt;
    use dure_hub_protocol::conversation::AgentPromptState;
    use dure_phone_hub::{conversation::PromptRequest, permission::PhonePermission};
    let (_root, _destination, state, deliverer, id, message) =
        switch_with_handover(json!({}), vec![DeliveryOutcome::Succeed; 4], true).await;
    let job = state.store.context_action(&id).await.unwrap().unwrap();
    let session = job.terminal.unwrap();
    let owner = crate::agent_runtime_session_lookup::session_owners(&state, &session, None, 2)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(owner.binding.agent_id, id);
    assert_ne!(session, "coordinator-session");
    let request = PromptRequest {
        workspace_id: owner.runtime_workspace_id,
        session_id: session,
        text: "two".into(),
        expected_terminal_epoch: "worker-terminal".into(),
        expected_conversation_id: Some(FRESH.into()),
        attachments: vec![],
        keep_during_handover: true,
    };
    for text in ["one", "three"] {
        let mut desktop = orchestration_backend_request(&state, text, "", Value::Null);
        desktop.operation = "agent_runtime.native.input".into();
        desktop.expected.required_capabilities.clear();
        desktop.body = json!({"schemaVersion":1,"agentId":id,"text":text,"keepDuringHandover":true,
            "expectedSelectionRevision":2,"expectedTerminalEpoch":"worker-terminal"});
        dispatch(&state, &desktop).await.unwrap();
        if text == "one" {
            assert_eq!(
                terminal_prompt(&state, &request, &PhonePermission::always())
                    .await
                    .err()
                    .unwrap()
                    .state,
                AgentPromptState::Waiting
            );
        }
    }
    // None is typed under a phone's message on its way to the terminal.
    let writing =
        crate::agent_compaction::handover::hold_starts(&state, std::slice::from_ref(&id)).await;
    for _ in 0..3 {
        let step = advance(&state, &id);
        let _ = tokio::time::timeout(std::time::Duration::from_millis(300), step).await;
    }
    assert!(deliverer.requests().iter().all(|r| r.handoff == message));
    drop(writing);
    for _ in 0..6 {
        advance(&state, &id).await.unwrap();
    }
    let sent = deliverer.requests();
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[0].handoff, message);
    for (item, text) in sent[1..].iter().zip(["one", "two", "three"]) {
        assert_eq!(item.handoff, format!("Message from the person\n\n{text}"));
    }
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn phone_context_resend_only_for_the_uncertain_first_prompt() {
    use crate::agent_compaction::phone;
    use dure_hub_protocol::agent_context::{ContextOutcome::*, ContextRequest::Resend};
    use dure_phone_hub::permission::PhonePermission;
    let (_root, _destination, state, deliverer, id, _) = switched_terminal(
        json!({}),
        [
            DeliveryOutcome::Fail("workflow_prompt_provider_busy", true),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    advance(&state, &id).await.unwrap();
    let status = phone::reading(&state, &id)
        .await
        .unwrap()
        .0
        .unwrap()
        .handover
        .unwrap();
    assert_eq!(status.state, "uncertain");
    let press = async |episode| {
        phone::act(
            &state,
            &id,
            "device",
            Resend { episode },
            &PhonePermission::always(),
        )
        .await
        .unwrap()
    };
    assert_eq!(
        press(status.episode.strip_suffix("-first").unwrap().into()).await,
        Stale
    );
    assert_eq!(press(status.episode.clone()).await, Accepted);
    assert_eq!(press(status.episode).await, Stale);
    assert_eq!(deliverer.requests().len(), 2);
}

#[tokio::test]
async fn phone_context_compact_failure_can_be_dismissed_and_does_not_restart() {
    use crate::agent_compaction::phone;
    use dure_hub_protocol::agent_context::{ContextOutcome::*, ContextRequest::*};
    use dure_phone_hub::permission::PhonePermission;
    let (root, _dest, mut state) = claude_agent(None).await;
    make_fixture_mutation_authority(&mut state);
    let id = AgentIdV1::new("coordinator-1").unwrap();
    let now = crate::now_ms().unwrap();
    let stops: Vec<_> = (1..=6)
        .rev()
        .map(|i| boundary(now - i * 60_000, 1_000))
        .collect();
    append_records(root.path(), &stops);
    assert!(phone::reading(&state, &id).await.unwrap().0.is_none());
    let press = async |request| {
        phone::act(&state, &id, "device", request, &PhonePermission::always())
            .await
            .unwrap()
    };
    let start = Compact {
        action_id: "press".into(),
    };
    assert_eq!(press(start.clone()).await, Accepted);
    let mut job = state.store.context_action(&id).await.unwrap().unwrap();
    let load = phone::reading(&state, &id).await.unwrap().0.unwrap();
    assert!(load.line.is_none());
    assert!(load.handover.unwrap().compact);
    job.revision += 1;
    state.store.keep_context_action(&job, None).await.unwrap();
    advance(&state, &id).await.unwrap();
    let failed = phone::reading(&state, &id)
        .await
        .unwrap()
        .0
        .unwrap()
        .handover
        .unwrap();
    assert_eq!(failed.state, "failed");
    assert!(failed.compact);
    assert_eq!(
        press(Dismiss {
            episode: failed.episode
        })
        .await,
        Accepted
    );
    assert_eq!(press(start).await, Accepted);
    assert!(state.store.context_action(&id).await.unwrap().is_none());
}
