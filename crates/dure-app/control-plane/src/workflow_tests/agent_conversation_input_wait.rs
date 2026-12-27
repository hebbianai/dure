use super::*;
use dure_app::{AgentTimelineItemBodyV1, AgentTimelineMutationV1};

const INSPECT: &str = "agent_conversation.inspect_input";
const WAIT: &str = "agent_conversation.inspect_input.wait.v1";

async fn inspect(chat: &Chat, id: &str, capability: &str) -> Value {
    let response = request_over_test_connection(
        chat.state.clone(), INSPECT, capability,
        json!({"schemaVersion":1,"interactionSessionId":chat.conversation.binding.interaction_session_id,
               "clientMessageId":id}),
    ).await;
    assert_eq!(
        response["kind"], BACKEND_RESPONSE_KIND,
        "{}",
        response["error"]
    );
    response["result"].clone()
}

#[tokio::test]
async fn agent_queue_wait_matches_the_input_the_real_drain_takes() {
    use AgentPendingRequestKindV1::{Permission, Question};
    let turn = json!({"kind":"turn"});
    let question = json!({"kind":"question"});
    let earlier = json!({"kind":"earlier","count":2});
    // An open request names the action that unblocks the turn. A steer can
    // join it even then, without answering it. Otherwise the whole queue
    // waits for that turn before position in the queue matters.
    for (running, steers, request, ahead, expected) in [
        (false, false, None, 0, None),
        (false, false, None, 2, Some(earlier.clone())),
        (false, false, Some(Question), 0, Some(question.clone())),
        (
            false,
            false,
            Some(Permission),
            0,
            Some(json!({"kind":"permission"})),
        ),
        (true, false, None, 0, Some(turn.clone())),
        (true, false, None, 2, Some(turn)),
        (true, false, Some(Question), 2, Some(question)),
        (true, true, Some(Permission), 0, None),
        (true, true, None, 2, Some(earlier)),
    ] {
        let mut chat = if running {
            Chat::working().await
        } else {
            Chat::idle().await
        };
        chat.provider
            .lacks_steering
            .store(!steers, Ordering::SeqCst);
        if let Some(kind) = request {
            let ask = chat.conversation.ask("request", kind);
            chat.conversation.commit(&chat.state, vec![ask]).await;
        }
        for id in (0..ahead)
            .map(|n| format!("ahead-{n}"))
            .chain(["target".to_owned()])
        {
            chat.state
                .store
                .enqueue_agent_turn(&chat.intent(&id, TEXT), None)
                .await
                .unwrap();
        }
        let before = chat.page().await;
        let answer = inspect(&chat, "target", WAIT).await;
        assert_eq!(answer.get("wait"), expected.as_ref());
        assert_eq!(chat.page().await, before);
        assert!(chat.provider.heard().is_empty());
        let taken = chat
            .state
            .agent_conversations
            .start_queued_turn(&chat.conversation.binding)
            .await
            .unwrap();
        assert_eq!(
            taken.as_ref().map(|r| r.intent.client_message_id.as_str()),
            match &expected {
                None => Some("target"),
                Some(wait) if wait["kind"] == "earlier" => Some("ahead-0"),
                _ => None,
            }
        );
    }
}

#[tokio::test]
async fn the_wait_form_does_not_echo_the_input_or_the_request() {
    let mut chat = Chat::idle().await;
    assert_eq!(chat.delivered("first").await, went("started", "first"));
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    let mut ask = chat
        .conversation
        .ask("request", AgentPendingRequestKindV1::Question);
    if let AgentTimelineMutationV1::PutPending { request } = &mut ask {
        request.payload = json!({"question": "private question"});
    }
    chat.conversation.commit(&chat.state, vec![ask]).await;
    chat.state
        .store
        .enqueue_agent_turn(&chat.intent("next", TEXT), None)
        .await
        .unwrap();
    for id in ["first", "next"] {
        let answer = inspect(&chat, id, WAIT).await;
        assert!(!answer.to_string().contains(TEXT));
        assert!(!answer.to_string().contains("private question"));
    }
}

#[tokio::test]
async fn only_the_negotiated_read_reports_a_wait_and_it_clears_before_dispatch() {
    let mut chat = Chat::working().await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    let receipt = chat
        .state
        .store
        .enqueue_agent_turn(&chat.intent("target", TEXT), None)
        .await
        .unwrap();
    let legacy = json!({"schemaVersion":1,"input":{"kind":"queued","receipt":receipt}});
    assert_eq!(
        serde_json::to_vec(&inspect(&chat, "target", INSPECT).await).unwrap(),
        serde_json::to_vec(&legacy).unwrap()
    );
    assert_eq!(
        inspect(&chat, "target", WAIT).await["wait"],
        json!({"kind":"turn"})
    );
    let end = chat
        .conversation
        .lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted);
    chat.conversation.commit(&chat.state, vec![end]).await;
    assert!(inspect(&chat, "target", WAIT).await.get("wait").is_none());
    chat.state
        .store
        .cancel_queued_agent_turn(
            &AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: receipt.intent.interaction_session_id,
                client_message_id: receipt.intent.client_message_id,
                notice_revision: None,
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    chat.state
        .store
        .enqueue_agent_turn(&chat.intent("other", TEXT), None)
        .await
        .unwrap();
    assert!(inspect(&chat, "target", WAIT).await.get("wait").is_none());
}

#[tokio::test]
async fn prompt_take_up_tracks_the_turns_own_prompt_and_its_steer_until_the_turn_ends() {
    let mut chat = Chat::idle().await;
    assert_eq!(chat.delivered("first").await, went("started", "first"));
    assert_eq!(chat.delivered("second").await, went("steered", "second"));
    for (id, state) in [
        ("first", "waiting"),
        ("second", "waiting"),
        ("first", "started"),
    ] {
        let mut row = chat.conversation.row(
            &format!("{id}-{state}"),
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.claude".into(),
                kind: dure_app::AGENT_PROMPT_STATE_EVIDENCE_KIND_V1.into(),
                value: json!({"state":state}),
            },
        );
        if let AgentTimelineMutationV1::Append { item } = &mut row {
            item.client_message_id = Some(AgentClientMessageIdV1::new(id).unwrap());
            item.turn_id = None;
        }
        chat.conversation.commit(&chat.state, vec![row]).await;
        assert_eq!(
            inspect(&chat, id, WAIT).await.get("wait").cloned(),
            (state == "waiting").then(|| json!({"kind":"not_taken_up"}))
        );
    }
    assert_eq!(
        inspect(&chat, "second", WAIT).await["wait"]["kind"],
        "not_taken_up"
    );
    let mut end = chat
        .conversation
        .lifecycle("end", AgentTimelineLifecycleStateV1::TurnCompleted);
    if let AgentTimelineMutationV1::Append { item } = &mut end {
        item.client_message_id = Some(AgentClientMessageIdV1::new("first").unwrap());
        item.turn_id = Some(AgentTurnIdV1::new("turn-first").unwrap());
    }
    chat.conversation.commit(&chat.state, vec![end]).await;
    assert!(inspect(&chat, "second", WAIT).await.get("wait").is_none());
}

/// A provider that died in its turn leaves the turn and its open request
/// behind. Neither ends by itself, so the queued input waits for neither.
#[tokio::test]
async fn a_queued_input_waits_for_nothing_a_gone_provider_left_behind() {
    let mut chat = Chat::working().await;
    chat.provider.lacks_steering.store(true, Ordering::SeqCst);
    let binding = chat.conversation.binding.clone();
    chat.state
        .store
        .enqueue_agent_turn(&chat.intent("target", TEXT), None)
        .await
        .unwrap();
    assert_eq!(
        inspect(&chat, "target", WAIT).await["wait"],
        json!({"kind":"turn"})
    );
    let ask = chat
        .conversation
        .ask("request", AgentPendingRequestKindV1::Question);
    chat.conversation.commit(&chat.state, vec![ask]).await;
    assert_eq!(
        inspect(&chat, "target", WAIT).await["wait"],
        json!({"kind":"question"})
    );
    assert!(
        chat.state
            .agent_conversation_runtimes
            .retire(&binding.interaction_session_id, &binding.runtime)
            .unwrap()
    );
    let answer = inspect(&chat, "target", WAIT).await;
    assert_eq!(answer["input"]["receipt"]["state"], "queued");
    assert!(answer.get("wait").is_none(), "{answer}");
}

#[tokio::test]
async fn the_wait_form_keeps_why_the_provider_refused_the_input() {
    let chat = Chat::idle().await;
    *chat.provider.refusal.lock().unwrap() = Some("usage_limit");
    assert_eq!(chat.delivered("refused").await, went("refused", "refused"));
    let answer = inspect(&chat, "refused", WAIT).await;
    assert_eq!(
        answer["input"]["receipt"]["providerReceipt"],
        json!({"errorCode": "usage_limit", "errorDetail": "the provider did not take it"})
    );
    assert!(!answer.to_string().contains(TEXT));
}
