use super::*;
use dure_app::{AgentCancelQueuedTurnV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore};

#[path = "agent_queued_steer_tests.rs"]
mod steers;

#[path = "agent_unconfirmed_input_tests.rs"]
mod unconfirmed;

fn queued_input(index: usize) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new(format!("queued-turn-{index}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("queued-input-{index}")).unwrap(),
        input: format!("Human instruction {index}"),
        ..start_turn()
    }
}

fn cancel(intent: &AgentStartTurnIntentV1) -> AgentCancelQueuedTurnV1 {
    AgentCancelQueuedTurnV1 {
        schema_version: 1,
        interaction_session_id: intent.interaction_session_id.clone(),
        client_message_id: intent.client_message_id.clone(),
        notice_revision: None,
    }
}

/// Dure's instructions around a message sent in Work are longer than a
/// preview, so a preview of the whole input would never reach the person's
/// words (#3559). The agent is still given all of it.
#[tokio::test]
async fn a_queued_work_message_is_previewed_by_the_persons_words() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../../testdata/work-message-v1.json")).unwrap();
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("queue-work-message.sqlite")).await;
    let mut input = queued_input(1);
    input.input = vectors["messages"][0]["prompt"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(input.input.find("> ").unwrap() > 512);
    store.enqueue_agent_turn(&input, None).await.unwrap();
    assert_eq!(
        tail(&store).await.queued_inputs.inputs[0].preview,
        "Which one?"
    );
    let canceled = store
        .cancel_queued_agent_turn(&cancel(&input), 130)
        .await
        .unwrap();
    assert_eq!(canceled.intent.input, input.input);
}

/// Dure's words around a message it gives an agent again are the agent's
/// (#3633): the queue shows the message, however long. The agent is still
/// given all of it.
#[tokio::test]
async fn a_queued_notice_that_gives_a_message_again_is_previewed_by_the_message() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("queue-cut-notice.sqlite")).await;
    let long = "long ".repeat(2000);
    for (index, message) in ["Run the tests on Windows too.", &long]
        .into_iter()
        .enumerate()
    {
        let mut input = queued_input(index);
        input.input = dure_app::cut_notice_with_messages(&[message]);
        store.enqueue_agent_turn(&input, None).await.unwrap();
        let shown: String = message.chars().take(512).collect();
        assert_eq!(tail(&store).await.queued_inputs.inputs[0].preview, shown);
        let canceled = store
            .cancel_queued_agent_turn(&cancel(&input), 130)
            .await
            .unwrap();
        assert_eq!(canceled.intent.input, input.input);
    }
    // The messages of a turn that held more than one, a blank line between
    // two.
    let mut input = queued_input(2);
    input.input = dure_app::cut_notice_with_messages(&["Run the tests.", "Then push."]);
    store.enqueue_agent_turn(&input, None).await.unwrap();
    assert_eq!(
        tail(&store).await.queued_inputs.inputs[0].preview,
        "Run the tests.\n\nThen push."
    );
}

#[tokio::test]
async fn many_valid_queued_inputs_do_not_overflow_a_conversation_response() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("queue-page.sqlite")).await;
    for index in 0..70 {
        let mut input = queued_input(index);
        input.input = "한글 입력 ".repeat(4000);
        store.enqueue_agent_turn(&input, None).await.unwrap();
    }
    let encoded = serde_json::to_vec(&tail(&store).await).unwrap();
    // Exercise the existing native transport's 2 MiB response boundary.
    assert!(encoded.len() < 2 * 1024 * 1024, "{} bytes", encoded.len());
    let first = tail(&store).await.queued_inputs;
    assert_eq!(first.inputs.len(), 64);
    assert!(
        first
            .inputs
            .iter()
            .all(|input| input.preview.chars().count() == 512)
    );
    let rest = store
        .read_queued_agent_turns(&first.interaction_session_id, first.next_after.unwrap())
        .await
        .unwrap();
    assert_eq!(rest.inputs.len(), 6);
    assert!(rest.next_after.is_none());
    let identities = first
        .inputs
        .into_iter()
        .chain(rest.inputs)
        .map(|input| input.client_message_id)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(identities.len(), 70);
    let canceled = store
        .cancel_queued_agent_turn(&cancel(&queued_input(69)), 500)
        .await
        .unwrap();
    assert_eq!(canceled.intent.input, "한글 입력 ".repeat(4000));
}

#[tokio::test]
async fn queued_input_cannot_bypass_its_execution_claim() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("queue.sqlite")).await;
    let input = queued_input(1);
    store.enqueue_agent_turn(&input, None).await.unwrap();
    assert!(matches!(
        store.record_agent_turn_intent(&input, None).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    assert!(tail(&store).await.active_turn.is_none());
    assert_eq!(tail(&store).await.queued_inputs.inputs.len(), 1);
}

#[tokio::test]
async fn accepted_queue_survives_reopen_and_has_one_execution_claim() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("queue.sqlite");
    let store = provision(&path).await;
    let first = queued_input(1);
    let second = queued_input(2);
    let accepted = store.enqueue_agent_turn(&first, None).await.unwrap();
    store.enqueue_agent_turn(&second, None).await.unwrap();
    assert!(tail(&store).await.active_turn.is_none());
    let cursor = tail(&store).await.final_cursor;
    assert_eq!(
        store.enqueue_agent_turn(&first, None).await.unwrap(),
        accepted
    );
    assert_eq!(tail(&store).await.final_cursor, cursor);
    let mut conflicting = first.clone();
    conflicting.input = "changed input".into();
    assert!(matches!(
        store.enqueue_agent_turn(&conflicting, None).await,
        Err(DomainStoreErrorV1::IdempotencyConflict { .. })
    ));
    store.close().await;

    let left = SqliteDomainStore::open(&path).await.unwrap();
    let right = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        tail(&left)
            .await
            .queued_inputs
            .inputs
            .iter()
            .map(|item| &item.client_message_id)
            .collect::<Vec<_>>(),
        vec![&first.client_message_id, &second.client_message_id]
    );
    let (a, b) = tokio::join!(
        left.prepare_queued_agent_turn(&first.interaction_session_id, &first.runtime, 200),
        right.prepare_queued_agent_turn(&first.interaction_session_id, &first.runtime, 200),
    );
    let claims = [a.unwrap(), b.unwrap()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    assert_eq!(claims.len(), 1);
    assert!(claims[0].newly_prepared);
    assert_eq!(
        claims[0].intent,
        AgentStartTurnIntentV1 {
            requested_at_ms: 200,
            ..first.clone()
        }
    );
    assert_eq!(
        tail(&right).await.active_turn.unwrap().turn_id,
        first.turn_id
    );
    assert_eq!(
        tail(&right).await.queued_inputs.inputs[0].preview,
        second.input
    );
    assert!(matches!(
        right.cancel_queued_agent_turn(&cancel(&first), 300).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    assert_eq!(
        right.enqueue_agent_turn(&first, None).await.unwrap().state,
        AgentQueuedTurnStateV1::Dispatched
    );

    left.close().await;
    right.close().await;
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert!(
        reopened
            .prepare_queued_agent_turn(&first.interaction_session_id, &first.runtime, 200)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reopened
            .record_agent_turn_intent(&claims[0].intent, None)
            .await
            .unwrap()
            .state,
        AgentTurnEffectStateV1::Uncertain
    );
}

#[tokio::test]
async fn cancellation_is_durable_and_runtime_replacement_preserves_accepted_input() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("queue.sqlite")).await;
    let first = queued_input(1);
    let second = queued_input(2);
    store.enqueue_agent_turn(&first, None).await.unwrap();
    store.enqueue_agent_turn(&second, None).await.unwrap();
    let canceled = store
        .cancel_queued_agent_turn(&cancel(&first), 130)
        .await
        .unwrap();
    assert_eq!(canceled.state, AgentQueuedTurnStateV1::Canceled);
    assert_eq!(
        store
            .cancel_queued_agent_turn(&cancel(&first), 140)
            .await
            .unwrap(),
        canceled
    );
    assert_eq!(
        store.enqueue_agent_turn(&first, None).await.unwrap(),
        canceled
    );
    assert!(matches!(
        store.record_agent_turn_intent(&first, None).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: 1,
            interaction_session_id: second.interaction_session_id.clone(),
            expected_binding_revision: 1,
            source: runtime(1),
            source_execution_profile: interaction_binding().execution_profile,
            target: runtime(2),
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some("conversation-1".into()),
            replaced_at_ms: 150,
            target_provider_id: None,
        })
        .await
        .unwrap();
    assert_eq!(
        store.enqueue_agent_turn(&second, None).await.unwrap().state,
        AgentQueuedTurnStateV1::Queued
    );
    assert!(
        store
            .prepare_queued_agent_turn(&second.interaction_session_id, &runtime(1), 200)
            .await
            .is_err()
    );
    let prepared = store
        .prepare_queued_agent_turn(&second.interaction_session_id, &runtime(2), 200)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(prepared.intent.input, second.input);
    assert_eq!(prepared.intent.client_message_id, second.client_message_id);
    assert_eq!(prepared.intent.runtime, runtime(2));
    assert_eq!(prepared.intent.requested_at_ms, 200);
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
}

#[tokio::test]
async fn schema_48_adds_queue_without_changing_existing_conversation_effects() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("queue-migration.sqlite");
    let store = provision(&path).await;
    let prior = start_turn();
    store.record_agent_turn_intent(&prior, None).await.unwrap();
    let before = tail(&store).await;
    store.close().await;
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    sqlx::query("DROP TABLE agent_queued_turns")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("UPDATE store_metadata SET schema_version = 48, min_reader_version = 48, min_writer_version = 48 WHERE singleton = 1")
        .execute(&mut connection).await.unwrap();
    connection.close().await.unwrap();

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(tail(&migrated).await, before);
    let replay = migrated
        .record_agent_turn_intent(&prior, None)
        .await
        .unwrap();
    assert_eq!(replay.state, AgentTurnEffectStateV1::Uncertain);
    assert!(!replay.newly_prepared);
    let input = queued_input(1);
    migrated.enqueue_agent_turn(&input, None).await.unwrap();
    assert_eq!(
        tail(&migrated).await.queued_inputs.inputs[0].preview,
        input.input
    );
    assert!(
        migrated
            .prepare_queued_agent_turn(&input.interaction_session_id, &input.runtime, 200)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn input_inspection_reads_original_receipts_without_execution_or_mutation() {
    use dure_app::{AgentCompleteTurnEffectV1, AgentInputReceiptV1};
    let root = TempDir::new().unwrap();
    let path = root.path().join("input-inspection.sqlite");
    let store = provision(&path).await;
    let direct = start_turn();
    assert_eq!(
        store
            .inspect_agent_input(&direct.interaction_session_id, &direct.client_message_id)
            .await
            .unwrap(),
        None
    );
    let prepared = store.record_agent_turn_intent(&direct, None).await.unwrap();
    assert!(prepared.newly_prepared);
    let queued = queued_input(4);
    let admission = store.enqueue_agent_turn(&queued, None).await.unwrap();
    let before = tail(&store).await;
    for _ in 0..2 {
        let AgentInputReceiptV1::Turn { receipt } = store
            .inspect_agent_input(&direct.interaction_session_id, &direct.client_message_id)
            .await
            .unwrap()
            .unwrap()
        else {
            panic!("expected effect");
        };
        assert!(!receipt.newly_prepared);
        assert_eq!(receipt.state, AgentTurnEffectStateV1::Prepared);
        assert_eq!(receipt.intent, direct);
        assert_eq!(
            store
                .inspect_agent_input(&queued.interaction_session_id, &queued.client_message_id)
                .await
                .unwrap(),
            Some(AgentInputReceiptV1::Queued {
                receipt: admission.clone()
            })
        );
    }
    assert_eq!(tail(&store).await, before);
    let accepted = store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: direct.interaction_session_id.clone(),
            runtime: direct.runtime.clone(),
            client_message_id: direct.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({"accepted": true})),
            updated_at_ms: 200,
        })
        .await
        .unwrap();
    let canceled = store
        .cancel_queued_agent_turn(&cancel(&queued), 201)
        .await
        .unwrap();
    store.close().await;
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        reopened
            .inspect_agent_input(&direct.interaction_session_id, &direct.client_message_id)
            .await
            .unwrap(),
        Some(AgentInputReceiptV1::Turn { receipt: accepted })
    );
    assert_eq!(
        reopened
            .inspect_agent_input(&queued.interaction_session_id, &queued.client_message_id)
            .await
            .unwrap(),
        Some(AgentInputReceiptV1::Queued { receipt: canceled })
    );
    let unknown = AgentInteractionSessionIdV1::new("missing-session").unwrap();
    assert!(matches!(
        reopened
            .inspect_agent_input(&unknown, &direct.client_message_id)
            .await,
        Err(DomainStoreErrorV1::NotFound { .. })
    ));
    assert!(matches!(
        reopened.read_queued_agent_turns(&unknown, 0).await,
        Err(DomainStoreErrorV1::NotFound { .. })
    ));
    reopened.close().await;
}

#[tokio::test]
async fn a_legacy_queue_claim_cannot_hide_or_resubmit_an_unanswered_cloud_attempt() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("rollback.sqlite")).await;
    let input = queued_input(1);
    let session = &input.interaction_session_id;
    store.enqueue_agent_turn(&input, None).await.unwrap();
    let attempt = store
        .prepare_queued_agent_turn_with_admission(session, &input.runtime, 120, true, None)
        .await
        .unwrap()
        .unwrap();
    assert!(attempt.newly_prepared);
    assert_eq!(attempt.intent.client_message_id, input.client_message_id);
    // Replay the pre-admission backend's two operations inside its original
    // transaction. It records dispatch first, then prepares the queued intent.
    let mut tx = store.pool.begin().await.unwrap();
    crate::agent_queue::record_state_on(
        &mut tx,
        &interaction_binding(),
        &input,
        AgentQueuedTurnStateV1::Dispatched,
        130,
    )
    .await
    .unwrap();
    let result = crate::agent_timeline::record_turn_intent_on(
        &mut tx,
        &AgentStartTurnIntentV1 {
            requested_at_ms: 130,
            ..input.clone()
        },
    )
    .await;
    match result {
        Ok(receipt) => {
            assert!(!receipt.newly_prepared, "a rollback must not send again");
            tx.commit().await.unwrap();
        }
        Err(DomainStoreErrorV1::IdempotencyConflict { .. }) => tx.rollback().await.unwrap(),
        Err(error) => panic!("unexpected claim failure: {error}"),
    }
    let page = tail(&store).await;
    assert_eq!(
        page.queued_inputs.inputs.len(),
        1,
        "a rollback must keep the input visible"
    );
    assert_eq!(
        page.queued_inputs.inputs[0].client_message_id,
        input.client_message_id
    );
    assert!(
        store
            .prepare_queued_agent_turn(session, &input.runtime, 140)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn handover_has_a_durable_place_even_without_a_chat_binding() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("handover.sqlite");
    let store = provision(&path).await;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(asked_at_ms) FROM agent_context_actions")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn an_ended_context_action_leaves_only_its_key() {
    use crate::{ContextAction, ContextStep};
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("ended.sqlite")).await;
    let id = AgentIdV1::new("agent-ended").unwrap();
    let action = ContextAction {
        asked_at_ms: 1,
        progress_at_ms: 1,
        attempts: 0,
        waiting: false,
        agent: id.clone(),
        revision: 1,
        conversation: "conversation".into(),
        chat: None,
        terminal: Some("terminal".into()),
        key: "handover-key".into(),
        compact: false,
        earlier: Default::default(),
        messages: Default::default(),
        step: ContextStep::Starting("the summary".into()),
    };
    store.keep_context_action(&action, None).await.unwrap();
    store.finish_context_action(&id).await.unwrap();
    assert!(store.context_action(&id).await.unwrap().is_none());
    assert!(store.context_actions().await.unwrap().is_empty());
    assert!(!store.context_queues_input(&id, "terminal").await.unwrap());
    assert_eq!(
        store.latest_context_key(&id).await.unwrap().as_deref(),
        Some("handover-key")
    );
    let record: String = sqlx::query_scalar("SELECT record_json FROM agent_context_actions")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(record, "{}");
    store.keep_context_action(&action, None).await.unwrap();
    assert_eq!(
        store.context_action(&id).await.unwrap().as_ref(),
        Some(&action)
    );
}

#[tokio::test]
async fn handover_survives_each_queue_boundary_and_preserves_later_input() {
    use crate::ContextStep;
    let root = TempDir::new().unwrap();
    let path = root.path().join("ordered.sqlite");
    let store = provision(&path).await;
    let old = interaction_binding();
    let request = queued_input(2);
    let session = &old.interaction_session_id;
    let id = &old.agent_id;
    let mut action = handover_job();
    store
        .enqueue_agent_turn(&queued_input(1), None)
        .await
        .unwrap();
    store
        .keep_context_action(&action, Some(&request))
        .await
        .unwrap();
    for i in [3, 4] {
        store
            .enqueue_agent_turn(&queued_input(i), None)
            .await
            .unwrap();
    }
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.context_actions().await.unwrap(),
        std::slice::from_ref(id)
    );
    assert_eq!(
        store.context_action(id).await.unwrap(),
        Some(action.clone())
    );
    assert_eq!(
        tail(&store)
            .await
            .queued_inputs
            .inputs
            .iter()
            .map(|i| i.client_message_id.clone())
            .collect::<Vec<_>>(),
        (1..=4)
            .map(|i| queued_input(i).client_message_id)
            .collect::<Vec<_>>()
    );
    store
        .cancel_queued_agent_turn(&cancel(&queued_input(1)), 150)
        .await
        .unwrap();
    let claim = store
        .prepare_queued_agent_turn(session, &old.runtime, 160)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claim.intent.client_message_id, request.client_message_id);
    assert!(
        store
            .prepare_queued_agent_steer(session, &old.runtime, 169)
            .await
            .unwrap()
            .is_none()
    );
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    action.step = ContextStep::Ready("A handover".into());
    store.keep_context_action(&action, None).await.unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.context_action(id).await.unwrap(),
        Some(action.clone())
    );
    let mut next = replacement(1, 2, 1, 200);
    next.provider_conversation_ref = None;
    let target = store
        .replace_agent_interaction_runtime(&next)
        .await
        .unwrap();
    assert_ne!(target.timeline_epoch, old.timeline_epoch);
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert!(
        store
            .prepare_queued_agent_turn(session, &runtime(2), 210)
            .await
            .unwrap()
            .is_none()
    );
    let mut first = queued_input(5);
    first.client_message_id = AgentClientMessageIdV1::new(format!("{}-first", action.key)).unwrap();
    first.runtime = runtime(2);
    first.requested_at_ms = 215;
    action.step = ContextStep::Starting(first.input.clone());
    store
        .keep_context_action(&action, Some(&first))
        .await
        .unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert!(
        store
            .cancel_queued_agent_turn(&cancel(&first), 219)
            .await
            .is_err()
    );
    assert_eq!(
        store
            .prepare_queued_agent_turn(session, &runtime(2), 220)
            .await
            .unwrap()
            .unwrap()
            .intent
            .input,
        first.input
    );
    assert_eq!(
        tail(&store)
            .await
            .queued_inputs
            .inputs
            .iter()
            .map(|i| i.client_message_id.clone())
            .collect::<Vec<_>>(),
        [
            queued_input(3).client_message_id,
            queued_input(4).client_message_id
        ]
    );
}

#[tokio::test]
async fn a_move_to_a_terminal_withdraws_only_the_check_input_still_queued() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("check-move.sqlite")).await;
    let binding = interaction_binding();
    for head in ["first", "second"] {
        let mut input = queued_input(usize::from(head == "first"));
        input.client_message_id = AgentClientMessageIdV1::new(format!("pr-checks-{head}")).unwrap();
        store
            .record_check_delivery(&binding.agent_id, "url", head, "waiting")
            .await
            .unwrap();
        store
            .queue_check_delivery("url", head, input.client_message_id.as_str())
            .await
            .unwrap();
        store.enqueue_agent_turn(&input, None).await.unwrap();
        if head == "first" {
            store
                .cancel_queued_agent_turn(&cancel(&input), 130)
                .await
                .unwrap();
        }
    }
    let mut transaction = store.pool.begin().await.unwrap();
    crate::agent_queue::cancel_pending_on(&mut transaction, &binding, 140)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    assert_eq!(
        store
            .check_delivery("url", "first")
            .await
            .unwrap()
            .as_deref(),
        Some("queued")
    );
    assert_eq!(
        store
            .check_delivery("url", "second")
            .await
            .unwrap()
            .as_deref(),
        Some("withdrawing")
    );
}

fn handover_job() -> crate::ContextAction {
    use crate::{ContextAction, ContextStep};
    let old = interaction_binding();
    let request = queued_input(2);
    let session = &old.interaction_session_id;
    let id = &old.agent_id;
    ContextAction {
        asked_at_ms: 100,
        progress_at_ms: 100,
        attempts: 0,
        waiting: false,
        agent: id.clone(),
        revision: 1,
        conversation: "conversation-1".into(),
        chat: Some(session.clone()),
        terminal: None,
        key: request.client_message_id.to_string(),
        compact: false,
        earlier: Default::default(),
        messages: Default::default(),
        step: ContextStep::Waiting,
    }
}

#[tokio::test]
async fn handover_unknown_step_or_field_releases_the_queue() {
    for patch in [r#"{"step":"Future"}"#, r#"{"future":true}"#] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("future.sqlite")).await;
        let job = handover_job();
        store
            .keep_context_action(&job, Some(&queued_input(2)))
            .await
            .unwrap();
        store
            .enqueue_agent_turn(&queued_input(3), None)
            .await
            .unwrap();
        sqlx::query("UPDATE agent_context_actions SET record_json=json_patch(record_json,?1)")
            .bind(patch)
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(store.context_action(&job.agent).await.unwrap().is_none());
        assert!(store.context_actions().await.unwrap().is_empty());
        let next = store
            .prepare_queued_agent_turn(job.chat.as_ref().unwrap(), &runtime(1), 170)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            next.intent.client_message_id,
            queued_input(3).client_message_id
        );
    }
}

#[tokio::test]
async fn an_unreadable_handover_still_hands_on_a_persons_messages() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("messages.sqlite");
    let store = provision(&path).await;
    let mut job = handover_job();
    job.chat = None;
    job.terminal = Some("terminal-1".into());
    job.messages = [("one", "First"), ("two", "Second")]
        .map(|(id, text)| (id.into(), text.into()))
        .into();
    store.keep_context_action(&job, None).await.unwrap();
    sqlx::query(
        "UPDATE agent_context_actions SET record_json=json_set(record_json,'$.step','Future')",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    // The worker starts from this list after a restart.
    assert_eq!(
        store.context_actions().await.unwrap(),
        std::slice::from_ref(&job.agent)
    );
    // Readers that find it together must all see the messages: a worker that
    // saw none would stop watching.
    let (left, other) = tokio::join!(
        store.context_action(&job.agent),
        store.context_action(&job.agent)
    );
    let left = left.unwrap().unwrap();
    assert_eq!(other.unwrap().as_ref(), Some(&left));
    assert_eq!(left.step, crate::ContextStep::Draining);
    assert_eq!(left.messages, job.messages);
    assert_eq!(left.terminal, job.terminal);
    assert_eq!(store.context_action(&job.agent).await.unwrap(), Some(left));
    assert!(
        !store
            .context_holds_terminal("terminal-1", None)
            .await
            .unwrap()
    );
    assert!(
        store
            .context_queues_input(&job.agent, "terminal-1")
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn a_damaged_handover_record_stops_nothing() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("damaged.sqlite")).await;
    let mut job = handover_job();
    job.chat = None;
    job.terminal = Some("terminal-1".into());
    store.keep_context_action(&job, None).await.unwrap();
    sqlx::query("UPDATE agent_context_actions SET record_json='{'")
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(
        !store
            .context_holds_terminal("terminal-1", Some("receipt"))
            .await
            .unwrap()
    );
    assert!(
        !store
            .context_queues_input(&job.agent, "terminal-1")
            .await
            .unwrap()
    );
    assert!(!store.cancel_waiting_context_action(&job).await.unwrap());
    let rebind = crate::agent_queue::context::REBIND_TERMINAL;
    sqlx::query(rebind)
        .bind("terminal-2")
        .bind(job.agent.as_str())
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(store.context_action(&job.agent).await.unwrap().is_none());
    assert!(store.context_actions().await.unwrap().is_empty());
}

#[tokio::test]
async fn handover_failure_withdraws_the_unread_copy_too() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("copy.sqlite")).await;
    let mut job = handover_job();
    store
        .keep_context_action(&job, Some(&queued_input(2)))
        .await
        .unwrap();
    let mut copy = queued_input(4);
    copy.client_message_id =
        AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(&job.key)).unwrap();
    store.enqueue_agent_turn(&copy, None).await.unwrap();
    store
        .enqueue_agent_turn(&queued_input(3), None)
        .await
        .unwrap();
    job.step = crate::ContextStep::Failed("interrupted".into());
    store.keep_context_action(&job, None).await.unwrap();
    let inputs = tail(&store).await.queued_inputs.inputs;
    assert_eq!(inputs.len(), 1);
    assert_eq!(
        inputs[0].client_message_id,
        queued_input(3).client_message_id
    );
}

/// The record as the first backend with handovers reads it (#4785), for the
/// samples below. It refuses a field it doesn't know.
#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct FirstRecord {
    asked_at_ms: i64,
    progress_at_ms: i64,
    attempts: u8,
    waiting: bool,
    agent: dure_app::AgentIdV1,
    revision: i64,
    conversation: String,
    chat: Option<dure_app::AgentInteractionSessionIdV1>,
    terminal: Option<String>,
    key: String,
    compact: bool,
    earlier: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::collections::VecDeque::is_empty")]
    messages: std::collections::VecDeque<(String, String)>,
    step: crate::ContextStep,
}

/// What the first backend with handovers stored while a message waited behind
/// one that may not have arrived.
const FIRST_RECORD: &str = r#"{"asked_at_ms":100,"progress_at_ms":120,"attempts":1,"waiting":false,"agent":"agent-1","revision":2,"conversation":"old","chat":null,"terminal":"terminal-1","key":"handover-1","compact":false,"earlier":["receipt-1"],"messages":[["message-1","First"]],"step":{"Uncertain":"The handover"}}"#;

#[test]
fn a_waiting_record_reads_the_same_in_the_first_version_and_in_this_one() {
    let mut read: crate::ContextAction = serde_json::from_str(FIRST_RECORD).unwrap();
    assert_eq!(read.messages, [("message-1".into(), "First".into())]);
    assert_eq!(read.meant_for(), None);
    assert!(read.earlier.unconfirmed.is_empty());
    assert!(read.earlier.receipts.contains("receipt-1"));
    // Without anything new to say, the record stays as that version wrote it.
    assert_eq!(serde_json::to_string(&read).unwrap(), FIRST_RECORD);

    read.earlier.meant_for = Some("new".into());
    read.earlier.unconfirmed = ["Zero", "Another"]
        .map(|text| crate::UnconfirmedMessage {
            id: format!("message-{text}"),
            text: text.into(),
            conversation: Some("new".into()),
            elsewhere: false,
        })
        .into();
    let stored = serde_json::to_string(&read).unwrap();
    // The first version keeps the handover and types only what waits.
    let first: FirstRecord = serde_json::from_str(&stored).unwrap();
    assert_eq!(first.step, read.step);
    assert_eq!(first.messages, read.messages);
    assert!(first.earlier.contains("receipt-1"));
    // It writes the rest back, so a return to this version still has it.
    let back = serde_json::to_string(&first).unwrap();
    assert_eq!(
        serde_json::from_str::<crate::ContextAction>(&back).unwrap(),
        read
    );
}

#[tokio::test]
async fn a_record_of_a_newer_version_still_shows_its_unconfirmed_messages() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unconfirmed.sqlite")).await;
    let mut job = handover_job();
    job.chat = None;
    job.terminal = Some("terminal-1".into());
    job.step = crate::ContextStep::Draining;
    job.earlier.unconfirmed = vec![crate::UnconfirmedMessage {
        id: "message-1".into(),
        text: "First".into(),
        conversation: None,
        elsewhere: false,
    }];
    store.keep_context_action(&job, None).await.unwrap();
    // It waits for the person, so it holds back nothing they write now.
    assert!(
        !store
            .context_queues_input(&job.agent, "terminal-1")
            .await
            .unwrap()
    );
    sqlx::query("UPDATE agent_context_actions SET record_json=json_set(record_json,'$.future',1)")
        .execute(&store.pool)
        .await
        .unwrap();
    let left = store.context_action(&job.agent).await.unwrap().unwrap();
    assert_eq!(left.earlier, job.earlier);
}

#[tokio::test]
async fn canceling_a_request_in_chat_keeps_what_only_the_person_may_send() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("cancel.sqlite")).await;
    let mut job = handover_job();
    job.earlier.unconfirmed = vec![crate::UnconfirmedMessage {
        id: "message-1".into(),
        text: "First".into(),
        conversation: None,
        elsewhere: true,
    }];
    store
        .keep_context_action(&job, Some(&queued_input(2)))
        .await
        .unwrap();
    assert!(store.cancel_waiting_context_action(&job).await.unwrap());
    let left = store.context_action(&job.agent).await.unwrap().unwrap();
    assert_eq!(left.step, crate::ContextStep::Draining);
    assert_eq!(left.earlier, job.earlier);
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
}
