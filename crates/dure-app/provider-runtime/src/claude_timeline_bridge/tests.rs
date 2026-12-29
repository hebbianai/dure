include!("fixtures/transport.rs");

/// hebbianai/dure#2836: a background task ended after its turn, and Claude
/// began a turn by itself to work on what it returned. In the order the SDK
/// Host records it, the turn ends, the task reports, Claude's own turn starts
/// and then ends: the conversation reads working until that turn ends, a
/// person's message steers it, and its answer is the conversation's latest.
#[tokio::test]
async fn a_turn_claude_began_by_itself_runs_and_its_answer_is_the_latest() {
    use crate::agent_conversation_outcome::ConversationOutcome;

    let temp_dir = TempDir::new().unwrap();
    let store = fixture_with_provider_ref(&temp_dir.path().join("domain.sqlite"), None).await;
    let bridge = bridge_over(&store);
    let session = AgentInteractionSessionIdV1::new("interaction-claude").unwrap();
    let intent = |turn: &str, id: &str| AgentStartTurnIntentV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session.clone(),
        runtime: runtime(),
        turn_id: AgentTurnIdV1::new(turn).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
        input: format!("input for {id}"),
        requested_at_ms: 10,
    };
    let answer = |sequence: i64, message: &str, text: &str| {
        [
            claude_event(
                sequence,
                "assistant_delta",
                json!({
                    "blockIndex": 0,
                    "parentToolUseId": null,
                    "providerMessageId": message,
                    "text": text,
                }),
            ),
            claude_event(
                sequence + 1,
                "assistant_message_completed",
                json!({
                    "blockCount": 1,
                    "parentToolUseId": null,
                    "providerMessageId": message,
                    "providerSessionId": "session-claude-1",
                }),
            ),
        ]
    };
    let ended = |sequence: i64, id: &str| {
        claude_event(
            sequence,
            "turn_completed",
            json!({ "clientMessageId": id, "result": null }),
        )
    };
    let reading = async || ConversationOutcome::from_page(&tail(&store).await);

    bridge
        .ingest_pushed(&claude_event(
            1,
            "initialized",
            json!({ "providerSessionId": null }),
        ))
        .await
        .unwrap();
    store
        .record_agent_turn_intent(&intent("turn-1", "turn-1"), None)
        .await
        .unwrap();
    bridge
        .ingest_pushed(&claude_session_initialized(2))
        .await
        .unwrap();
    for event in answer(3, "message-1", "I started the build in the background.") {
        bridge.ingest_pushed(&event).await.unwrap();
    }
    bridge.ingest_pushed(&ended(5, "turn-1")).await.unwrap();
    assert!(!reading().await.activity.working);

    bridge
        .ingest_pushed(&claude_event(
            6,
            "turn_started",
            json!({ "clientMessageId": "provider-turn-1" }),
        ))
        .await
        .unwrap();
    let running = reading().await;
    assert!(
        running.activity.working,
        "Claude works on what the task returned"
    );
    assert_eq!(
        tail(&store)
            .await
            .active_turn
            .map(|turn| turn.client_message_id.as_str().to_owned())
            .as_deref(),
        Some("provider-turn-1")
    );
    assert!(
        store
            .record_agent_turn_intent(&intent("turn-2", "turn-2"), None)
            .await
            .is_err(),
        "a person's message does not start a second turn"
    );
    store
        .record_agent_steer_intent(&intent("provider-turn-1", "turn-2"), None)
        .await
        .expect("a person's message steers Claude's turn");
    for event in answer(7, "message-own", "The build passed.") {
        bridge.ingest_pushed(&event).await.unwrap();
    }
    bridge
        .ingest_pushed(&ended(9, "provider-turn-1"))
        .await
        .unwrap();

    let finished = reading().await;
    assert!(!finished.activity.working);
    assert_eq!(
        finished
            .turn_completed
            .and_then(|turn| turn.final_response)
            .as_deref(),
        Some("The build passed."),
        "a parent hears the answer of the last turn"
    );
}
