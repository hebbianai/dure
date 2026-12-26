//! The real Run journal and Work store, with a completed native turn fixture.
use super::*;
use crate::agent_final_response::turn::Completed;
use crate::phone_hub::personal_replies::answer;

#[tokio::test]
async fn taking_the_first_note_wakes_reply_discovery_after_launch() {
    use dure_team::id::{AgentRef, ClientId, HomeId};
    use futures_util::FutureExt as _;

    let root = tempfile::tempdir().unwrap();
    let lock = crate::phone_hub::test_support::host_lock(root.path());
    let workspace = crate::team::PersonalWorkspace::open(
        crate::team::TeamHome::personal_in(root.path()),
        &lock,
        crate::team::system_clock(),
        false,
        |_, _| crate::team::SecretState::Unknown,
        |_, _| {},
    );
    let opened = workspace.opened().await.unwrap();
    let home = HomeId::new("initial-note-home").unwrap();
    let agent = AgentRef::new("initial-note-agent").unwrap();
    let client = ClientId::new("start-initial-note").unwrap();
    let kept = opened
        .keep_start_note(
            &home,
            agent.clone(),
            "First note".into(),
            "Prepare the release".into(),
            Vec::new(),
            client.clone(),
        )
        .await
        .unwrap();
    assert!(matches!(kept, crate::team::Decided::Done(_)));
    let wake = workspace.route_wake();
    assert!(wake.notified().now_or_never().is_some());
    assert!(wake.notified().now_or_never().is_none());

    // Discovery may already have run while no runtime existed. Taking the
    // held input must wake discovery again, without another delivery.
    let before = opened.start_note(client.clone()).await.unwrap();
    opened
        .finish_start_note(&home, client.clone(), dure_team::host::Settlement::Taken)
        .await
        .unwrap();
    assert!(wake.notified().now_or_never().is_some());
    assert_eq!(opened.start_note(client).await.unwrap(), before);
    assert!(
        opened
            .pending(&home, None, 20, Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        crate::phone_hub::personal_replies::discover(&opened, &home)
            .await
            .unwrap(),
        std::collections::BTreeSet::from([agent])
    );
    assert!(wake.notified().now_or_never().is_none());
    workspace.close().await;
}

#[tokio::test]
async fn the_first_run_answer_returns_to_its_kept_note_without_redelivering_it() {
    let (_root, state, launcher, deliverer) = backend().await;
    let sent = start(&state, note("initial-reply", json!({"kind":"no_project"})))
        .await
        .unwrap();
    let receipt: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(sent["receipt"].clone()).unwrap();
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    let launches = launcher.requests().len();
    let deliveries = deliverer.requests().len();
    let mut turn = Completed {
        key: "native:first-provider-prompt-id".into(),
        started_at_ms: Some(receipt.created_at_ms),
        finished_at_ms: Some(receipt.updated_at_ms + 1),
        inputs: Vec::new(),
        inputs_complete: true,
        response: Some("The release notes are ready.".into()),
        chat_turn_id: None,
        initial_prompt_digest: None,
    };
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap(),
        "a later turn cannot inherit the initial note"
    );
    turn.initial_prompt_digest = Some(dure_app::AgentSpawnPromptDigestV1::sha256("another prompt"));
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    turn.initial_prompt_digest = receipt.plan.request.prompt_digest.clone();
    assert!(
        answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    assert!(
        crate::phone_hub::personal_replies::answers_a_work_message(
            &state,
            &receipt.plan.agent_id,
            &turn,
        )
        .await
        .unwrap(),
        "answer alerts still recognize the Work input after it was answered"
    );
    drop(opened);
    state.phone_hub.shutdown().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    let kept = messages(&state, sent["conversation"]["conversation"].clone()).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1]["body"], "The release notes are ready.");
    assert_eq!(launcher.requests().len(), launches);
    assert_eq!(deliverer.requests().len(), deliveries);
}
