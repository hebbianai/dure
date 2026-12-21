use super::*;
use dure_app::{
    AgentCompleteTurnEffectV1, AgentInputOriginV1, AgentInputReceiptV1, AgentNoticeSenderV1,
    AgentNoticeV1,
};
use sqlx::Row as _;

#[tokio::test]
async fn a_refused_drain_keeps_only_the_original_person_mark_and_sender() {
    for person in [false, true] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("refused-drain.sqlite")).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        let input = queued_input(1);
        let from = AgentNoticeSenderV1 {
            label: "build agent".into(),
            remote: None,
        };
        store
            .enqueue_agent_turn_from(
                &input,
                person.then_some(AgentInputOriginV1::Person),
                (!person).then_some(&from),
            )
            .await
            .unwrap();
        let prepared = store
            .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
            .await
            .unwrap()
            .unwrap();
        store
            .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: input.interaction_session_id.clone(),
                runtime: input.runtime.clone(),
                client_message_id: input.client_message_id.clone(),
                state: AgentTurnEffectStateV1::Failed,
                provider_receipt: Some(json!({"code": "turn_not_running"})),
                updated_at_ms: 201,
            })
            .await
            .unwrap();
        let page = tail(&store).await;
        assert_eq!(page.queued_inputs.inputs.len(), 1);
        let fallback = &page.queued_inputs.inputs[0];
        assert_eq!(fallback.client_message_id.as_str(), "queued-input-1-queued");
        assert_eq!(
            fallback.notice,
            (!person).then(|| AgentNoticeV1::remote_message(from))
        );
        let marked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_person_inputs")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(marked, if person { 2 } else { 0 });
        assert_eq!(prepared.intent.turn_id, start_turn().turn_id);
        for _ in 0..2 {
            assert!(
                store
                    .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 202)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        // The refused first row does not block a later eligible message.
        let second = queued_input(2);
        store.enqueue_agent_turn(&second, None).await.unwrap();
        let next = store
            .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 203)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(next.intent.client_message_id, second.client_message_id);
    }
}

#[tokio::test]
async fn a_recorded_drain_survives_restart_as_unconfirmed_without_replaying() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("unconfirmed-drain.sqlite");
    let store = provision(&path).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_input(1);
    store.enqueue_agent_turn(&input, None).await.unwrap();
    let prepared = store
        .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    store.close().await;
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert!(
        reopened
            .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 201)
            .await
            .unwrap()
            .is_none()
    );
    let effect = reopened
        .agent_input_effect(&input.interaction_session_id, &input.client_message_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, AgentTurnEffectStateV1::Prepared);
    assert_eq!(effect.intent, prepared.intent);
    let kept = reopened
        .inspect_agent_input(&input.interaction_session_id, &input.client_message_id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(kept, AgentInputReceiptV1::Queued { receipt }
        if receipt.intent.input == input.input && receipt.state == AgentQueuedTurnStateV1::Dispatched));
    let replay = reopened
        .record_agent_steer_intent(&prepared.intent, None)
        .await
        .unwrap();
    assert_eq!(replay.state, AgentTurnEffectStateV1::Uncertain);
    assert!(!replay.newly_prepared);
    let inputs = tail(&reopened)
        .await
        .rows
        .into_iter()
        .filter(|row| {
            row.item.client_message_id.as_ref() == Some(&input.client_message_id)
                && row.item.body.is_turn_input()
        })
        .count();
    assert_eq!(inputs, 1);
}

#[tokio::test]
async fn the_drain_selects_one_input_through_existing_indexes() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("drain-plan.sqlite")).await;
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::agent_queued_steer::NEXT_INPUT
    )))
    .bind(interaction_binding().interaction_session_id.as_str())
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    println!("{}", details.join("\n"));
    assert!(
        details
            .iter()
            .any(|line| line.contains("SEARCH queued USING INDEX agent_queued_turns_pending")),
        "{details:?}"
    );
    assert!(
        details
            .iter()
            .any(|line| line.contains("SEARCH failed USING INDEX")
                && line.contains("interaction_session_id=? AND client_message_id=?")),
        "{details:?}"
    );
    assert!(
        !details.iter().any(|line| line.starts_with("SCAN ")),
        "{details:?}"
    );
}
