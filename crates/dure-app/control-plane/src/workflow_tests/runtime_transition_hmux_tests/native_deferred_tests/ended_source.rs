use super::*;

/// Resume on the desktop comes here once a Resume has failed: the Session has
/// already ended by itself, and nothing is left to stop.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn runtime_deferred_wakes_a_source_that_already_ended() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(
        root.path().join("codex-fixture"),
        "#!/bin/sh\nuntil [ -e \"$0.end\" ]; do sleep 0.1; done\n",
    );
    let end = root.path().join("codex-fixture.end");
    let hmux = RealHmux::install(root, &mut state);
    make_fixture_mutation_authority(&mut state);
    let agent_id = AgentIdV1::new("ended-native-agent").unwrap();
    let source = launch(&state, &hmux, "ended-native-source").await;
    bind_source(&state, &agent_id, &source).await;
    let original = hmux.session(&source);

    std::fs::write(&end, "").unwrap();
    RealHmux::assert_exited(&original).await;
    std::fs::remove_file(&end).unwrap();

    let body = json!({ "schemaVersion": 1, "agentId": agent_id, "expectedSourceRevision": 1 });
    let asleep = call(&state, "hibernate", "sleep-ended", body)
        .await
        .unwrap();
    assert_eq!(asleep["stage"], "source_stopped", "{asleep}");
    assert_eq!(asleep["deferredTarget"]["state"], "waiting");
    assert_eq!(hmux.requests().len(), 1, "sleeping launches nothing");

    let wake = json!({ "schemaVersion": 1, "agentId": agent_id,
        "operationId": asleep["operationId"],
        "expectedJournalRevision": asleep["journalRevision"],
        "expectedProviderConversationRef": CONVERSATION });
    let awake = call(&state, "wake", "wake-ended", wake).await.unwrap();
    assert_eq!(awake["state"], "stable", "{awake}");
    assert_eq!(awake["receipt"]["providerConversationRef"], CONVERSATION);
    assert_eq!(hmux.requests().len(), 2);
    assert_eq!(
        hmux.requests()[1].provider_conversation_ref.as_deref(),
        Some(CONVERSATION)
    );
    call(
        &state,
        "stop",
        "close-ended",
        json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await
    .unwrap();
}
