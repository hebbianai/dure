//! The real Run journal and Work store, with a completed native turn fixture.
use super::*;
use crate::agent_final_response::turn::Completed;
use crate::phone_hub::personal_replies::answer;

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
