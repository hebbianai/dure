use super::*;
use dure_app::{
    AgentCompleteTurnEffectV1, AgentInputOriginV1, AgentInputReceiptV1, AgentNoticeSenderV1,
    AgentNoticeV1,
};
use sqlx::Row as _;

#[tokio::test]
async fn a_refused_drain_keeps_origin_and_notice_through_retry_and_recovery() {
    let from = AgentNoticeSenderV1 {
        label: "build agent".into(),
        remote: None,
    };
    for (person, notice) in [
        (true, None),
        (false, Some(AgentNoticeV1::remote_message(from))),
        (
            false,
            Some(AgentNoticeV1::account_move(
                dure_app::AgentTurnFailureReasonV1::UsageLimit,
            )),
        ),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("refused-drain.sqlite")).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        let input = queued_input(1);
        store
            .enqueue_agent_turn_from(
                &input,
                person.then_some(AgentInputOriginV1::Person),
                notice.as_ref(),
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
                provider_receipt: Some(json!({"errorCode": "turn_not_running"})),
                updated_at_ms: 201,
            })
            .await
            .unwrap();
        let page = tail(&store).await;
        assert_eq!(page.queued_inputs.inputs.len(), 1);
        let fallback = &page.queued_inputs.inputs[0];
        assert_eq!(fallback.client_message_id.as_str(), "queued-input-1-queued");
        assert_eq!(fallback.notice, notice);
        assert!(
            page.rows
                .iter()
                .any(|row| row.item.client_message_id.as_ref()
                    == Some(&fallback.client_message_id)
                    && matches!(row.item.body, AgentTimelineItemBodyV1::QueuedInput { .. }))
        );
        if person {
            // What the clients' shared rule makes of the rows written here:
            // the steer's row leaves the turn that never took it, so the
            // follow-up shows once, where it waits.
            let waits = page.queued_inputs.inputs.iter();
            let once =
                dure_app::input_shown_once(&page.rows, waits.map(|input| &input.client_message_id));
            let left: Vec<_> = page
                .rows
                .iter()
                .filter(|row| once.leaves_out(row))
                .map(|row| {
                    (
                        row.item.client_message_id.as_ref(),
                        row.item.body.is_turn_input(),
                    )
                })
                .collect();
            assert_eq!(left, [(Some(&input.client_message_id), true)]);
        }
        for at in [205, 210] {
            let mut tx = store.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            crate::agent_queued_steer::requeue_refused_on(
                &mut tx,
                false,
                &interaction_binding(),
                &prepared,
                at,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
        assert_eq!(tail(&store).await, page, "retry changes no row or cursor");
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
        store
            .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
                schema_version: 1,
                interaction_session_id: input.interaction_session_id.clone(),
                expected_binding_revision: 1,
                source: runtime(1),
                source_execution_profile: interaction_binding().execution_profile,
                target: runtime(2),
                target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
                provider_conversation_ref: Some("conversation-1".into()),
                replaced_at_ms: 250,
                target_provider_id: None,
            })
            .await
            .unwrap();
        let recovered = store
            .prepare_queued_agent_turn(&input.interaction_session_id, &runtime(2), 300)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            recovered.intent.client_message_id,
            fallback.client_message_id
        );
        assert_eq!(recovered.intent.input, input.input);
        if let Some(expected) = &notice {
            assert!(tail(&store).await.rows.iter().any(|row|
                row.item.client_message_id.as_ref() == Some(&fallback.client_message_id)
                && matches!(&row.item.body, AgentTimelineItemBodyV1::Notice { notice, .. } if notice == expected)));
        }
    }
}

#[tokio::test]
async fn inspecting_a_queued_steer_follows_its_turn_only_after_acceptance() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("tracked-steer.sqlite")).await;
    let running = start_turn();
    store
        .record_agent_turn_intent(&running, None)
        .await
        .unwrap();
    let input = queued_input(1);
    store.enqueue_agent_turn(&input, None).await.unwrap();
    let session = &input.interaction_session_id;
    store
        .prepare_queued_agent_steer(session, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    let inspect = async || {
        let receipt = store
            .inspect_agent_input(session, &input.client_message_id)
            .await
            .unwrap()
            .unwrap();
        receipt.intent().turn_id.clone()
    };
    assert_eq!(inspect().await, input.turn_id);
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: input.runtime.clone(),
            client_message_id: input.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({"accepted": true})),
            updated_at_ms: 201,
        })
        .await
        .unwrap();
    assert_eq!(inspect().await, running.turn_id);
    assert_eq!(
        store.enqueue_agent_turn(&input, None).await.unwrap().intent,
        input
    );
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
    let binding = interaction_binding();
    for waiting in [
        crate::agent_queued_steer::Waiting::Person,
        crate::agent_queued_steer::Waiting::NonPerson,
        crate::agent_queued_steer::Waiting::Sent,
    ] {
        for sql in [waiting.next(), waiting.next_batch(), waiting.position()] {
            let mut query = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                .bind(binding.interaction_session_id.as_str())
                .bind(&binding.runtime.runtime_generation)
                .bind(&binding.runtime.provider_epoch)
                .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                .bind(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
                .bind(start_turn().turn_id.as_str().to_owned())
                .bind(Some(200_i64));
            if sql == waiting.position() {
                query = query.bind("message");
            } else if sql.contains("?8") {
                query = query.bind(crate::agent_queued_steer::MAX_QUEUED_BATCH_SCAN);
            }
            let plan = query.fetch_all(&store.pool).await.unwrap();
            let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
            assert!(
                details.iter().any(|line| {
                    line.contains("SEARCH queued USING INDEX agent_queued_turns_pending")
                }),
                "{waiting:?} {details:?}"
            );
            assert!(
                details.iter().any(|line| {
                    line.contains("SEARCH failed USING INDEX")
                        && line.contains("interaction_session_id=? AND client_message_id=?")
                }),
                "{waiting:?} {details:?}"
            );
            assert!(
                !details
                    .iter()
                    .any(|line| line.contains("SCAN ") || line.contains("TEMP B-TREE")),
                "{waiting:?} {details:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_later_notice_kind_drains_its_words_without_writing_that_kind_back() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("future-notice-drain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = queued_input(1);
    store.enqueue_agent_turn(&input, None).await.unwrap();
    sqlx::query("INSERT INTO remote_message_notices (interaction_session_id, client_message_id, record_json) VALUES (?1, ?2, ?3)")
        .bind(input.interaction_session_id.as_str())
        .bind(input.client_message_id.as_str())
        .bind(json!({"kind": "later_kind", "parts": [], "revision": "later", "summary": "A notice from a later Dure."}).to_string())
        .execute(&store.pool).await.unwrap();
    let taken = store
        .prepare_queued_agent_steer(&input.interaction_session_id, &input.runtime, 200)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(taken.intent.input, input.input);
    let page = tail(&store).await;
    assert!(page.queued_inputs.inputs.is_empty());
    let row = page
        .rows
        .iter()
        .find(|row| row.cursor == taken.timeline_cursor)
        .unwrap();
    assert!(
        matches!(&row.item.body, AgentTimelineItemBodyV1::Message { markdown, .. } if markdown == &input.input)
    );
}

#[tokio::test]
async fn background_queued_input_waits_while_person_turn_runs_but_queued_person_input_still_steers()
{
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("person-turn-isolation.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), Some(AgentInputOriginV1::Person))
        .await
        .unwrap();

    let background = queued_input(1);
    store.enqueue_agent_turn(&background, None).await.unwrap();
    assert!(
        store
            .prepare_queued_agent_steer(
                &background.interaction_session_id,
                &background.runtime,
                200
            )
            .await
            .unwrap()
            .is_none(),
        "non-person queued input must wait while the active turn carries person input"
    );

    // A queued person follow-up may still steer into the person's turn.
    let person_followup = queued_input(2);
    store
        .enqueue_agent_turn(&person_followup, Some(AgentInputOriginV1::Person))
        .await
        .unwrap();
    let steered = store
        .prepare_queued_agent_steer(
            &person_followup.interaction_session_id,
            &person_followup.runtime,
            201,
        )
        .await
        .unwrap()
        .expect("queued person input should steer into active person turn");
    assert_eq!(
        steered.intent.client_message_id,
        person_followup.client_message_id
    );
    assert_eq!(steered.intent.turn_id, start_turn().turn_id);

    // Still no background steer while the person turn runs.
    assert!(
        store
            .prepare_queued_agent_steer(
                &background.interaction_session_id,
                &background.runtime,
                202
            )
            .await
            .unwrap()
            .is_none()
    );

    // Once the person turn completes, the queued background input starts the next turn.
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("person-turn-done").unwrap(),
                    turn_id: Some(start_turn().turn_id),
                    client_message_id: Some(start_turn().client_message_id),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: 210,
                },
            }],
        ))
        .await
        .unwrap();
    let next_turn = store
        .prepare_queued_agent_turn(&background.interaction_session_id, &background.runtime, 220)
        .await
        .unwrap()
        .expect("queued background input should start the next turn once person turn closes");
    assert_eq!(
        next_turn.intent.client_message_id,
        background.client_message_id
    );
}

#[tokio::test]
async fn person_turn_isolation_queries_use_existing_indexes() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("person-turn-plan.sqlite")).await;

    let person_turn_plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::agent_person_inputs::TURN_HAS_PERSON_INPUT_SQL
    )))
    .bind(interaction_binding().interaction_session_id.as_str())
    .bind(start_turn().turn_id.as_str())
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let person_turn_details: Vec<String> = person_turn_plan
        .iter()
        .map(|row| row.get("detail"))
        .collect();
    assert!(
        person_turn_details.iter().any(|line| {
            line.contains("USING INDEX sqlite_autoindex_agent_turn_effects_1")
                || line.contains("USING COVERING INDEX sqlite_autoindex_agent_person_inputs_1")
        }),
        "{person_turn_details:?}"
    );
    assert!(
        !person_turn_details.iter().any(|line| {
            (line.starts_with("SCAN ") && line != "SCAN CONSTANT ROW")
                || line.contains("TEMP B-TREE")
        }),
        "{person_turn_details:?}"
    );

    let binding = interaction_binding();
    for waiting in [
        crate::agent_queued_steer::Waiting::Person,
        crate::agent_queued_steer::Waiting::Sent,
    ] {
        let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {}",
            waiting.next()
        )))
        .bind(binding.interaction_session_id.as_str())
        .bind(&binding.runtime.runtime_generation)
        .bind(&binding.runtime.provider_epoch)
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .bind(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
        .bind(start_turn().turn_id.as_str())
        .bind(None::<i64>)
        .fetch_all(&store.pool)
        .await
        .unwrap();
        let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
        assert!(
            details
                .iter()
                .any(|line| line.contains("SEARCH queued USING INDEX agent_queued_turns_pending")),
            "{waiting:?}: {details:?}"
        );
        assert!(
            !details
                .iter()
                .any(|line| line.starts_with("SCAN ") || line.contains("TEMP B-TREE")),
            "{waiting:?}: {details:?}"
        );
    }
}

/// A turn that carries the person's message takes the person's own input
/// first, then what was sent to the agent in the order it was sent, and
/// leaves the backend's own delivery for the next turn (#4189).
#[tokio::test]
async fn a_person_turn_drains_the_person_then_sent_input_and_leaves_the_backends_own() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("sent-drain.sqlite")).await;
    let person = Some(AgentInputOriginV1::Person);
    store
        .record_agent_turn_intent(&start_turn(), person)
        .await
        .unwrap();
    let [background, first, second, typed] = [1, 2, 3, 4].map(queued_input);
    store.enqueue_agent_turn(&background, None).await.unwrap();
    for (input, origin) in [(&first, None), (&second, None), (&typed, person)] {
        store
            .queue_agent_input(input, origin, dure_app::AgentQueuedInputRouteV1::Sent)
            .await
            .unwrap();
    }
    // A new send waits behind what the turn takes first.
    let late = AgentStartTurnIntentV1 {
        turn_id: start_turn().turn_id,
        ..queued_input(5)
    };
    assert!(
        store
            .record_agent_steer_intent_from(&late, None, None)
            .await
            .is_err()
    );
    let marks = async || -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM agent_sent_inputs")
            .fetch_one(&store.pool)
            .await
            .unwrap()
    };
    assert_eq!(marks().await, 2);
    let session = &background.interaction_session_id;
    for input in [&typed, &first, &second] {
        let taken = store
            .prepare_queued_agent_steer(session, &background.runtime, 200)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(taken.intent.client_message_id, input.client_message_id);
        assert_eq!(taken.intent.turn_id, start_turn().turn_id);
    }
    // A drain keeps the mark of what a client sent until its steer's outcome
    // is recorded (#4301). It no longer waits, and holds no send back.
    assert_eq!(marks().await, 2);
    // Only the backend's own delivery waits now, which holds no send back.
    store
        .record_agent_steer_intent_from(&late, None, None)
        .await
        .unwrap();
    assert!(
        store
            .prepare_queued_agent_steer(session, &background.runtime, 201)
            .await
            .unwrap()
            .is_none()
    );
}

/// A store from before gains the table and keeps the mark of sent input.
#[tokio::test]
async fn schema_one_hundred_and_one_gains_the_sent_inputs() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("before-sent-inputs.sqlite");
    let store = provision(&path).await;
    for statement in [
        "DROP TABLE agent_sent_inputs",
        "UPDATE store_metadata SET schema_version = 101, min_reader_version = 101, \
        min_writer_version = 101",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    store
        .queue_agent_input(
            &queued_input(1),
            None,
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
}

/// Input its provider gives back before any turn has it waits again under
/// its second ID: a steer from the queue that the provider refuses, and a
/// start that a cloud thread refuses as busy. Not so once its message was
/// deleted while the provider held it (#4937): the delete left it withdrawn
/// there. The same holds for a copy of the message that waited under a
/// second ID and is refused as a steer: it would wait under one more. The
/// notice of a cut turn that gives several messages again under that second
/// ID still does, for the others' words. It goes on without the message
/// where the rows of its turn are at hand (#5005, `agent_unread_message_tests`),
/// which they are not here.
#[tokio::test]
async fn input_its_provider_refuses_does_not_wait_again_once_its_message_is_deleted() {
    let message = queued_input(1);
    let several = dure_app::cut_notice_with_messages(&[message.input.as_str(), "and one more"]);
    for (busy, copy, deleted) in [
        (false, None, false),
        (false, None, true),
        (true, None, false),
        (true, None, true),
        (false, Some(&message.input), false),
        (false, Some(&message.input), true),
        (false, Some(&several), true),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("refused-deleted.sqlite")).await;
        let input = match copy {
            Some(input) => {
                let again = dure_app::refused_steer_queue_id(message.client_message_id.as_str());
                AgentStartTurnIntentV1 {
                    turn_id: AgentTurnIdV1::new(&again).unwrap(),
                    client_message_id: AgentClientMessageIdV1::new(&again).unwrap(),
                    input: input.clone(),
                    ..message.clone()
                }
            }
            None => message.clone(),
        };
        let session = &input.interaction_session_id;
        if !busy {
            store
                .record_agent_turn_intent(&start_turn(), None)
                .await
                .unwrap();
        }
        store.enqueue_agent_turn(&input, None).await.unwrap();
        let held = if busy {
            store
                .prepare_queued_agent_turn_with_admission(session, &input.runtime, 120, true, None)
                .await
        } else {
            store
                .prepare_queued_agent_steer(session, &input.runtime, 120)
                .await
        };
        held.unwrap().expect("the provider is given the input");
        if deleted {
            store
                .withdraw_held_agent_input(session, &message.client_message_id, 120)
                .await
                .unwrap();
        }
        let refused = AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: input.runtime.clone(),
            client_message_id: input.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": if busy { "cloud_thread_busy" } else { "turn_not_running" }
            })),
            updated_at_ms: 121,
        };
        let admission = busy.then(|| dure_app::AgentTurnAdmission {
            retry: true,
            rows: Vec::new(),
        });
        store
            .complete_agent_turn_effect_with_admission(&refused, admission)
            .await
            .unwrap();
        let waits: Vec<_> = tail(&store)
            .await
            .queued_inputs
            .inputs
            .into_iter()
            .map(|input| input.client_message_id.to_string())
            .collect();
        let again = dure_app::refused_steer_queue_id(input.client_message_id.as_str());
        let again = if deleted && copy != Some(&several) {
            vec![]
        } else {
            vec![again]
        };
        assert_eq!(
            waits, again,
            "busy {busy}, copy {copy:?}, deleted {deleted}"
        );
    }
}

fn runtime_turn_start(
    generation: u32,
    turn: &str,
    msg: &str,
    at_ms: i64,
) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: interaction_binding().interaction_session_id,
        runtime: runtime(generation),
        turn_id: AgentTurnIdV1::new(turn).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(msg).unwrap(),
        input: format!("start turn {turn}"),
        requested_at_ms: at_ms,
    }
}

fn sent_report(
    index: usize,
    generation: u32,
    requested_at_ms: i64,
    padding: &str,
) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: interaction_binding().interaction_session_id,
        runtime: runtime(generation),
        turn_id: AgentTurnIdV1::new(format!("send-turn-{index}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("send-msg-{index}")).unwrap(),
        input: format!("[dure send · from worker-{index}] report #{index:03}{padding}"),
        requested_at_ms,
    }
}

async fn replace_runtime(
    store: &SqliteDomainStore,
    _from: u32,
    to: u32,
    at_ms: i64,
) -> AgentProviderRuntimeFenceV1 {
    let session = interaction_binding().interaction_session_id;
    let current = store.agent_interaction(&session).await.unwrap().unwrap();
    let target = runtime(to);
    store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: 1,
            interaction_session_id: session,
            expected_binding_revision: current.binding_revision,
            source: current.runtime,
            source_execution_profile: current.execution_profile.clone(),
            target: target.clone(),
            target_execution_profile: current.execution_profile,
            provider_conversation_ref: Some("conversation-1".into()),
            replaced_at_ms: at_ms,
            target_provider_id: None,
        })
        .await
        .unwrap();
    target
}

/// 130 messages refused by one process (`turn_receipt_capacity_exceeded`),
/// then a new process serving a running turn: all 130 arrive in order, each
/// once, with sender and time, bounded by the batch size limit (#5208).
#[tokio::test]
async fn one_hundred_thirty_refused_messages_arrive_together_in_order_on_a_new_process() {
    for (name, pad_len, expect_multiple_batches) in [
        ("short-130-in-one-batch", 0usize, false),
        ("sized-130-across-bounded-batches", 900usize, true),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join(format!("{name}.sqlite"))).await;
        let session = interaction_binding().interaction_session_id;
        let agent = interaction_binding().agent_id;
        let pad = if pad_len == 0 {
            String::new()
        } else {
            format!(" {}", "p".repeat(pad_len))
        };

        // Process 1 starts a running turn and refuses 130 direct steers.
        let turn1 = start_turn();
        store
            .record_agent_turn_intent(&turn1, Some(AgentInputOriginV1::Person))
            .await
            .unwrap();
        let base_ms = 1_798_521_000_000_i64;
        for i in 1..=130 {
            let msg = sent_report(i, 1, base_ms + (i as i64) * 1_000, &pad);
            // The reports waited before they were offered in a burst.
            let steer = AgentStartTurnIntentV1 {
                requested_at_ms: base_ms + 130_000 + i as i64,
                turn_id: turn1.turn_id.clone(),
                ..msg.clone()
            };
            store
                .record_agent_steer_intent_from(&steer, None, None)
                .await
                .unwrap();
            store
                .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                    schema_version: 1,
                    interaction_session_id: session.clone(),
                    runtime: runtime(1),
                    client_message_id: msg.client_message_id.clone(),
                    state: AgentTurnEffectStateV1::Failed,
                    provider_receipt: Some(json!({
                        "errorCode": "dure_claude_sdk_host_turn_receipt_capacity_exceeded"
                    })),
                    updated_at_ms: steer.requested_at_ms + 1,
                })
                .await
                .unwrap();
            // Direct refused steer is queued under its `-queued` ID via Sent route.
            let queued_id = dure_app::refused_steer_queue_id(msg.client_message_id.as_str());
            let requeued = AgentStartTurnIntentV1 {
                turn_id: AgentTurnIdV1::new(&queued_id).unwrap(),
                client_message_id: AgentClientMessageIdV1::new(&queued_id).unwrap(),
                ..msg
            };
            store
                .queue_agent_input(&requeued, None, dure_app::AgentQueuedInputRouteV1::Sent)
                .await
                .unwrap();
        }

        // Same process (runtime 1) must not be asked again during the refusal pause.
        assert!(
            store
                .claim_queued_agent_steer(&session, &runtime(1), base_ms + 135_000)
                .await
                .unwrap()
                .is_none()
        );

        // Process 2 takes over and starts a running person turn (the person's
        // message starts first ahead of the 130 waiting reports).
        replace_runtime(&store, 1, 2, base_ms + 300_000).await;
        let turn2 = runtime_turn_start(2, "turn-2", "person-turn-2", base_ms + 300_001);
        store
            .enqueue_agent_turn(&turn2, Some(AgentInputOriginV1::Person))
            .await
            .unwrap();
        let started = store
            .prepare_queued_agent_turn(&session, &runtime(2), base_ms + 300_002)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(started.intent.client_message_id, turn2.client_message_id);

        let mut delivered = Vec::new();
        let mut step = 0_i64;
        while let Some(claimed) = store
            .claim_queued_agent_steer(&session, &runtime(2), base_ms + 301_000 + step)
            .await
            .unwrap()
        {
            step += 1;
            assert!(claimed.sent);
            assert_eq!(claimed.effect.intent.turn_id, turn2.turn_id);
            assert!(
                claimed.effect.intent.input.len() <= dure_app::MAX_QUEUED_BATCH_BYTES_V1,
                "{name}: batch exceeded size limit: {}",
                claimed.effect.intent.input.len()
            );
            delivered.push(claimed.effect.intent.input.clone());
            store
                .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                    schema_version: 1,
                    interaction_session_id: session.clone(),
                    runtime: runtime(2),
                    client_message_id: claimed.effect.intent.client_message_id,
                    state: AgentTurnEffectStateV1::Accepted,
                    provider_receipt: Some(json!({"accepted": true})),
                    updated_at_ms: base_ms + 302_000 + step,
                })
                .await
                .unwrap();
        }

        if expect_multiple_batches {
            assert!(
                delivered.len() >= 2 && delivered.len() < 10,
                "{name}: expected a few bounded batches, got {}",
                delivered.len()
            );
        } else {
            assert_eq!(
                delivered.len(),
                1,
                "{name}: all 130 short reports should arrive in one batch"
            );
        }

        let joined = delivered.join("\n");
        let mut last_pos = 0usize;
        for i in 1..=130 {
            let marker = format!("report #{i:03}");
            let count = joined.matches(&marker).count();
            assert_eq!(count, 1, "{name}: {marker} delivered {count} times");
            let pos = joined.find(&marker).unwrap();
            assert!(pos >= last_pos, "{name}: {marker} arrived out of order");
            last_pos = pos;
            assert!(
                joined.contains(&format!("from worker-{i}, ")),
                "{name}: missing sender for worker-{i}"
            );
            let expected_ts = dure_app::format_queued_message_utc(base_ms + (i as i64) * 1_000);
            assert!(
                joined.contains(&expected_ts),
                "{name}: missing timestamp {expected_ts}"
            );
            let orig = AgentClientMessageIdV1::new(format!("send-msg-{i}")).unwrap();
            assert_eq!(
                store.agent_input_taken(&agent, &orig).await.unwrap(),
                Some(true),
                "{name}: send-msg-{i} should be recorded taken"
            );
        }
        assert!(tail(&store).await.queued_inputs.inputs.is_empty());
    }
}

/// If the new process refuses the batched retry too, each member is requeued
/// individually with its own text and the refusing process is not asked again
/// in a loop (#5208).
#[tokio::test]
async fn a_new_process_that_refuses_a_batched_retry_does_not_loop() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("refuse-batch-no-loop.sqlite")).await;
    let session = interaction_binding().interaction_session_id;
    let base_ms = 1_798_521_000_000_i64;

    let turn1 = start_turn();
    store.record_agent_turn_intent(&turn1, None).await.unwrap();
    for i in 1..=5 {
        let msg = sent_report(i, 1, base_ms + (i as i64) * 1_000, "");
        let steer = AgentStartTurnIntentV1 {
            turn_id: turn1.turn_id.clone(),
            ..msg.clone()
        };
        store
            .record_agent_steer_intent_from(&steer, None, None)
            .await
            .unwrap();
        store
            .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                runtime: runtime(1),
                client_message_id: msg.client_message_id.clone(),
                state: AgentTurnEffectStateV1::Failed,
                provider_receipt: Some(json!({"errorCode": "turn_not_running"})),
                updated_at_ms: base_ms + (i as i64) * 1_000 + 1,
            })
            .await
            .unwrap();
        let queued_id = dure_app::refused_steer_queue_id(msg.client_message_id.as_str());
        let requeued = AgentStartTurnIntentV1 {
            turn_id: AgentTurnIdV1::new(&queued_id).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(&queued_id).unwrap(),
            ..msg
        };
        store
            .queue_agent_input(&requeued, None, dure_app::AgentQueuedInputRouteV1::Sent)
            .await
            .unwrap();
    }

    replace_runtime(&store, 1, 2, base_ms + 10_000).await;
    let turn2 = runtime_turn_start(2, "turn-2", "start-2", base_ms + 10_001);
    store
        .enqueue_agent_turn(&turn2, Some(AgentInputOriginV1::Person))
        .await
        .unwrap();
    let started2 = store
        .prepare_queued_agent_turn(&session, &runtime(2), base_ms + 10_001)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(started2.intent.client_message_id, turn2.client_message_id);

    // Process 2 gets the batch once and refuses it.
    let claimed = store
        .claim_queued_agent_steer(&session, &runtime(2), base_ms + 10_002)
        .await
        .unwrap()
        .unwrap();
    assert!(claimed.effect.intent.input.contains("report #001"));
    assert!(claimed.effect.intent.input.contains("report #005"));
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: runtime(2),
            client_message_id: claimed.effect.intent.client_message_id,
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({"errorCode": "turn_not_running"})),
            updated_at_ms: base_ms + 10_003,
        })
        .await
        .unwrap();

    // Process 2 must NOT receive the same messages again in a loop.
    assert!(
        store
            .claim_queued_agent_steer(&session, &runtime(2), base_ms + 10_004)
            .await
            .unwrap()
            .is_none()
    );

    // Every member is queued individually with its original single-message text.
    let waiting = tail(&store).await.queued_inputs.inputs;
    assert_eq!(waiting.len(), 5);
    for (idx, item) in waiting.iter().enumerate() {
        let n = idx + 1;
        assert_eq!(
            item.client_message_id.as_str(),
            format!("send-msg-{n}-queued-queued")
        );
        assert!(
            !item.preview.contains("queued messages arrived"),
            "refused batch must requeue individual messages, not nested batch headers: {}",
            item.preview
        );
    }

    // Process 3 receives all 5 cleanly once in order.
    replace_runtime(&store, 2, 3, base_ms + 20_000).await;
    let turn3 = runtime_turn_start(3, "turn-3", "start-3", base_ms + 20_001);
    store
        .enqueue_agent_turn(&turn3, Some(AgentInputOriginV1::Person))
        .await
        .unwrap();
    let started3 = store
        .prepare_queued_agent_turn(&session, &runtime(3), base_ms + 20_001)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(started3.intent.client_message_id, turn3.client_message_id);
    let recovered = store
        .claim_queued_agent_steer(&session, &runtime(3), base_ms + 20_002)
        .await
        .unwrap()
        .unwrap();
    for i in 1..=5 {
        assert_eq!(
            recovered
                .effect
                .intent
                .input
                .matches(&format!("report #{i:03}"))
                .count(),
            1
        );
    }
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: runtime(3),
            client_message_id: recovered.effect.intent.client_message_id,
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({"accepted": true})),
            updated_at_ms: base_ms + 20_003,
        })
        .await
        .unwrap();
    let agent = interaction_binding().agent_id;
    for i in 1..=5 {
        let orig = AgentClientMessageIdV1::new(format!("send-msg-{i}")).unwrap();
        assert_eq!(
            store.agent_input_taken(&agent, &orig).await.unwrap(),
            Some(true),
            "2nd-refusal member send-msg-{i} accepted on process 3 must be tracked as taken"
        );
    }
    assert!(
        store
            .claim_queued_agent_steer(&session, &runtime(3), base_ms + 20_004)
            .await
            .unwrap()
            .is_none()
    );
}

/// An unconfirmed fallback and a deleted message in the pile are neither sent;
/// the person's own message goes first, alone, ahead of the pile (#5208).
#[tokio::test]
async fn an_unconfirmed_and_a_deleted_message_stay_out_of_the_pile_and_the_person_goes_first() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("pile-exclusions.sqlite")).await;
    let session = interaction_binding().interaction_session_id;
    let base_ms = 1_798_521_000_000_i64;

    let turn1 = start_turn();
    store.record_agent_turn_intent(&turn1, None).await.unwrap();

    // 1: normal refused message
    // 2: unconfirmed message with legacy `-queued` fallback
    // 3: refused message later deleted by its sender
    // 4: refused remote message with RemoteMessage notice
    for (i, error_code, remote_sender) in [
        (1usize, "turn_receipt_capacity_exceeded", None),
        (2usize, dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE, None),
        (3usize, "turn_receipt_capacity_exceeded", None),
        (
            4usize,
            "turn_receipt_capacity_exceeded",
            Some("remote-lead"),
        ),
    ] {
        let mut msg = sent_report(i, 1, base_ms + (i as i64) * 1_000, "");
        if remote_sender.is_some() {
            msg.input = format!("remote report #{i:03}");
        }
        let notice = remote_sender.map(|label| {
            AgentNoticeV1::remote_message(AgentNoticeSenderV1 {
                label: label.into(),
                remote: None,
            })
        });
        let steer = AgentStartTurnIntentV1 {
            turn_id: turn1.turn_id.clone(),
            ..msg.clone()
        };
        store
            .record_agent_steer_intent_from(&steer, None, notice.as_ref())
            .await
            .unwrap();
        store
            .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                runtime: runtime(1),
                client_message_id: msg.client_message_id.clone(),
                state: AgentTurnEffectStateV1::Failed,
                provider_receipt: Some(json!({"errorCode": error_code})),
                updated_at_ms: base_ms + (i as i64) * 1_000 + 1,
            })
            .await
            .unwrap();
        let queued_id = dure_app::refused_steer_queue_id(msg.client_message_id.as_str());
        let requeued = AgentStartTurnIntentV1 {
            turn_id: AgentTurnIdV1::new(&queued_id).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(&queued_id).unwrap(),
            ..msg
        };
        let route = match notice.as_ref() {
            Some(notice) => dure_app::AgentQueuedInputRouteV1::Backend(Some(notice)),
            None => dure_app::AgentQueuedInputRouteV1::Sent,
        };
        store
            .queue_agent_input(&requeued, None, route)
            .await
            .unwrap();
    }

    // Sender deletes message 3 before the new process drains the queue.
    store
        .cancel_queued_agent_turn(
            &dure_app::AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                client_message_id: AgentClientMessageIdV1::new("send-msg-3-queued").unwrap(),
                notice_revision: None,
            },
            base_ms + 5_000,
        )
        .await
        .unwrap();

    // Person sends a message AFTER all 4 agent messages.
    let person_msg = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: session.clone(),
        runtime: runtime(1),
        turn_id: AgentTurnIdV1::new("person-urgent").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("person-urgent").unwrap(),
        input: "Stop and answer me first.".into(),
        requested_at_ms: base_ms + 6_000,
    };
    store
        .queue_agent_input(
            &person_msg,
            Some(AgentInputOriginV1::Person),
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();

    replace_runtime(&store, 1, 2, base_ms + 10_000).await;
    // Start a non-person turn on process 2 via a priority LostAnswer notice
    // so both the person's message and the refused remote/sent pile steer in.
    let turn2 = runtime_turn_start(2, "turn-2", "start-2", base_ms + 10_001);
    store
        .queue_agent_input(
            &turn2,
            None,
            dure_app::AgentQueuedInputRouteV1::First(&AgentNoticeV1::lost_answer()),
        )
        .await
        .unwrap();
    let started2 = store
        .prepare_queued_agent_turn(&session, &runtime(2), base_ms + 10_001)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(started2.intent.client_message_id, turn2.client_message_id);

    // Person's message goes FIRST, alone, unmodified.
    let first = store
        .claim_queued_agent_steer(&session, &runtime(2), base_ms + 10_002)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        first.effect.intent.client_message_id,
        person_msg.client_message_id
    );
    assert_eq!(first.effect.intent.input, "Stop and answer me first.");

    // Once that person turn finishes, the next turn receives ONLY messages 1
    // (Sent) and 4 (RemoteMessage) together in order; unconfirmed #2 and
    // deleted #3 stay excluded.
    store
        .apply_agent_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: runtime(2),
                sequence: 1,
            },
            source_fingerprint: "turn-2-done".into(),
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("turn-2-done").unwrap(),
                    turn_id: Some(turn2.turn_id.clone()),
                    client_message_id: Some(turn2.client_message_id.clone()),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: base_ms + 10_003,
                },
            }],
            recorded_at_ms: base_ms + 10_003,
        })
        .await
        .unwrap();

    let batch = store
        .prepare_queued_agent_turn(&session, &runtime(2), base_ms + 10_004)
        .await
        .unwrap()
        .unwrap();
    let text = &batch.intent.input;
    assert!(text.contains("report #001"), "{text}");
    assert!(text.contains("from remote-lead, "), "{text}");
    assert!(text.contains("remote report #004"), "{text}");
    assert!(text.find("report #001").unwrap() < text.find("remote report #004").unwrap());
    assert!(
        !text.contains("report #002"),
        "unconfirmed message leaked: {text}"
    );
    assert!(
        !text.contains("report #003"),
        "deleted message leaked: {text}"
    );

    // Nothing else is eligible (unconfirmed #2 stays excluded forever).
    assert!(
        store
            .claim_queued_agent_steer(&session, &runtime(2), base_ms + 10_005)
            .await
            .unwrap()
            .is_none()
    );
}

/// Deleting a message while a batched steer is in flight keeps it out if the
/// provider refuses the batch and Dure requeues the surviving members (#5208).
#[tokio::test]
async fn a_deleted_message_in_a_refused_batch_stays_out_on_requeue() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("delete-inflight-batch.sqlite")).await;
    let session = interaction_binding().interaction_session_id;
    let base_ms = 1_798_521_000_000_i64;

    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    for i in 1..=4 {
        let msg = sent_report(i, 1, base_ms + (i as i64) * 1_000, "");
        store
            .queue_agent_input(&msg, None, dure_app::AgentQueuedInputRouteV1::Sent)
            .await
            .unwrap();
    }

    let claimed = store
        .claim_queued_agent_steer(&session, &runtime(1), base_ms + 5_000)
        .await
        .unwrap()
        .unwrap();
    // Sender deletes message 2 while the batch is in flight.
    store
        .withdraw_held_agent_input(
            &session,
            &AgentClientMessageIdV1::new("send-msg-2").unwrap(),
            base_ms + 5_001,
        )
        .await
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: runtime(1),
            client_message_id: claimed.effect.intent.client_message_id,
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({"errorCode": "turn_not_running"})),
            updated_at_ms: base_ms + 5_002,
        })
        .await
        .unwrap();

    let waiting: Vec<String> = tail(&store)
        .await
        .queued_inputs
        .inputs
        .into_iter()
        .map(|item| item.client_message_id.to_string())
        .collect();
    assert_eq!(
        waiting,
        vec![
            "send-msg-1-queued",
            "send-msg-3-queued",
            "send-msg-4-queued"
        ]
    );
}

/// Piled-up messages in an idle conversation start one turn together instead
/// of costing one turn per message, while a person's message still goes first (#5208).
#[tokio::test]
async fn piled_up_messages_arrive_together_in_one_turn_when_idle() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("idle-batch.sqlite")).await;
    let session = interaction_binding().interaction_session_id;
    let base_ms = 1_798_521_000_000_i64;

    for i in 1..=130 {
        let msg = sent_report(i, 1, base_ms + (i as i64) * 1_000, "");
        store
            .queue_agent_input(&msg, None, dure_app::AgentQueuedInputRouteV1::Sent)
            .await
            .unwrap();
    }
    let person_msg = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: session.clone(),
        runtime: runtime(1),
        turn_id: AgentTurnIdV1::new("person-idle").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("person-idle").unwrap(),
        input: "Handle my request first.".into(),
        requested_at_ms: base_ms + 200_000,
    };
    store
        .queue_agent_input(
            &person_msg,
            Some(AgentInputOriginV1::Person),
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();

    // Person's message starts first, alone.
    let first = store
        .prepare_queued_agent_turn(&session, &runtime(1), base_ms + 201_000)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.intent.client_message_id, person_msg.client_message_id);
    assert_eq!(first.intent.input, "Handle my request first.");
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("person-idle-done").unwrap(),
                    turn_id: Some(first.intent.turn_id),
                    client_message_id: Some(first.intent.client_message_id),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: base_ms + 201_500,
                },
            }],
        ))
        .await
        .unwrap();

    // All 130 waiting reports start ONE turn together, oldest first.
    let batch = store
        .prepare_queued_agent_turn(&session, &runtime(1), base_ms + 202_000)
        .await
        .unwrap()
        .unwrap();
    assert!(batch.intent.input.len() <= dure_app::MAX_QUEUED_BATCH_BYTES_V1);
    for i in 1..=130 {
        assert_eq!(
            batch
                .intent
                .input
                .matches(&format!("report #{i:03}"))
                .count(),
            1
        );
    }
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
}

/// A mixed batch without an answer settles each member by its sender kind:
/// `Backend` (child results and inbox messages) requeue once so they arrive
/// again with the duplicate note, `Sent` (`dure send`) members stay
/// unconfirmed and are never requeued, and late provider acceptance settles
/// all members and takes back the `Backend` fallback (#5208).
#[tokio::test]
async fn mixed_batch_recovery_protects_sent_member_and_late_accept_settles_all() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("mixed-batch-recovery.sqlite")).await;
    let binding = interaction_binding();
    let session = binding.interaction_session_id.clone();
    let agent = binding.agent_id.clone();
    let base_ms = 1_798_521_000_000_i64;

    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    // Queue 4 messages: #1 is an unprotected Backend delivery, #2..#4 are Sent.
    for i in 1..=4 {
        let msg = sent_report(i, 1, base_ms + (i as i64) * 1_000, "");
        let route = if i == 1 {
            dure_app::AgentQueuedInputRouteV1::Backend(None)
        } else {
            dure_app::AgentQueuedInputRouteV1::Sent
        };
        store.queue_agent_input(&msg, None, route).await.unwrap();
    }

    let claimed = store
        .claim_queued_agent_steer(&session, &runtime(1), base_ms + 10_000)
        .await
        .unwrap()
        .unwrap();
    assert!(claimed.sent);
    assert_eq!(
        claimed.effect.intent.client_message_id.as_str(),
        "send-msg-1"
    );

    // Simulate another backend process having crashed while the batch was
    // prepared, then attach recovery runs with `queues_steers = false`
    // (`continues = true`). Primary (#1, Backend) requeues once; secondaries
    // (#2..#4, Sent) settle as unconfirmed and are NEVER requeued.
    sqlx::query(
        "UPDATE agent_turn_effects \
         SET provider_receipt_json = json_set(provider_receipt_json, '$.owner', 'crashed-backend') \
         WHERE interaction_session_id = ?1 AND client_message_id = 'send-msg-1'",
    )
    .bind(session.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    store
        .recover_agent_turn_effects(&binding, base_ms + 15_000, false)
        .await
        .unwrap();

    // Only the Backend member (#1) is requeued; none of the Sent members are.
    let waiting: Vec<String> = tail(&store)
        .await
        .queued_inputs
        .inputs
        .into_iter()
        .map(|item| item.client_message_id.to_string())
        .collect();
    assert_eq!(waiting, vec!["send-msg-1-queued"]);

    let primary_eff = store
        .agent_input_effect(
            &session,
            &AgentClientMessageIdV1::new("send-msg-1").unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(primary_eff.state, AgentTurnEffectStateV1::Failed);
    assert_eq!(
        primary_eff.provider_receipt,
        Some(json!({
            "errorCode": dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE,
            "recovered": true
        }))
    );

    let unconfirmed_ids: Vec<String> = tail(&store)
        .await
        .rows
        .into_iter()
        .filter_map(|row| match row.item.body {
            AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
            {
                row.item.client_message_id.map(|id| id.to_string())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        unconfirmed_ids,
        vec!["send-msg-2", "send-msg-3", "send-msg-4"]
    );
    for i in 2..=4 {
        let id = AgentClientMessageIdV1::new(format!("send-msg-{i}")).unwrap();
        let eff = store
            .agent_input_effect(&session, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(eff.state, AgentTurnEffectStateV1::Uncertain, "member {i}");
        assert!(
            dure_app::agent_input_is_unconfirmed(eff.provider_receipt.as_ref()),
            "member {i} receipt {:?}",
            eff.provider_receipt
        );
    }

    // Late provider evidence on a replacement runtime confirms the primary:
    // every batch member becomes accepted, the Backend fallback is taken back,
    // and the Sent unconfirmed lines are confirmed.
    let rt2 = replace_runtime(&store, 1, 2, base_ms + 25_000).await;
    store
        .apply_agent_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: rt2,
                sequence: 1,
            },
            source_fingerprint: "late-accept-mixed-batch".into(),
            mutations: vec![AgentTimelineMutationV1::AcceptInput {
                client_message_id: AgentClientMessageIdV1::new("send-msg-1").unwrap(),
                accepted_at_ms: base_ms + 30_000,
            }],
            recorded_at_ms: base_ms + 30_000,
        })
        .await
        .unwrap();
    assert!(
        tail(&store).await.queued_inputs.inputs.is_empty(),
        "late accept must take back the Backend fallback copy"
    );
    for i in 1..=4 {
        let id = AgentClientMessageIdV1::new(format!("send-msg-{i}")).unwrap();
        assert_eq!(
            store.agent_input_taken(&agent, &id).await.unwrap(),
            Some(true),
            "late accept must settle batch member {i}"
        );
    }
    let confirmed_ids: Vec<String> = tail(&store)
        .await
        .rows
        .into_iter()
        .filter_map(|row| match row.item.body {
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace, kind, ..
            } if namespace == "dure.delivery" && kind == "confirmed" => {
                row.item.client_message_id.map(|id| id.to_string())
            }
            _ => None,
        })
        .collect();
    for i in 2..=4 {
        let expected = format!("send-msg-{i}");
        assert!(
            confirmed_ids.contains(&expected),
            "expected delivery-confirmed for {expected}, got {confirmed_ids:?}"
        );
    }
}

/// A live mixed batch without an answer sends its Backend members once more
/// with the possible-duplicate note and never a third time, keeps its `dure
/// send` members unconfirmed without resending, keeps a person's unconfirmed
/// message out, and stops a late `-queued` copy for an accepted batch member (#5208).
#[tokio::test]
async fn batch_without_answer_retries_backend_once_protects_sent_and_stops_accepted_copy() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("batch-unanswered-rules.sqlite")).await;
    let binding = interaction_binding();
    let session = binding.interaction_session_id.clone();
    let base_ms = 1_798_521_000_000_i64;

    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();

    // Queue 4 messages: #1 & #3 are Backend inbox deliveries, #2 & #4 are `dure send` (Sent).
    let remote = AgentNoticeV1::remote_message(AgentNoticeSenderV1 {
        label: "build-bot".into(),
        remote: None,
    });
    for i in 1..=4 {
        let mut msg = sent_report(i, 1, base_ms + (i as i64) * 1_000, "");
        let route = if i % 2 == 1 {
            msg.input = format!("inbox update #{i:03}");
            dure_app::AgentQueuedInputRouteV1::Backend(Some(&remote))
        } else {
            dure_app::AgentQueuedInputRouteV1::Sent
        };
        store.queue_agent_input(&msg, None, route).await.unwrap();
    }

    // Drain batch steer and complete as unconfirmed (as `SteerPolicy::Drain { sent: true }` does).
    let claimed = store
        .claim_queued_agent_steer(&session, &runtime(1), base_ms + 10_000)
        .await
        .unwrap()
        .unwrap();
    assert!(claimed.sent);
    let completion = AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: session.clone(),
        runtime: runtime(1),
        client_message_id: claimed.effect.intent.client_message_id.clone(),
        state: AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(json!({
            "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
        })),
        updated_at_ms: base_ms + 10_001,
    };
    // Completing twice must remain idempotent even when primary (#1, Backend)
    // normalized to `steer_unanswered` for its one retry.
    for _ in 0..2 {
        store.complete_agent_turn_effect(&completion).await.unwrap();
    }

    // Only Backend members (#1 and #3) are requeued; Sent members (#2 and #4) are NOT.
    let waiting: Vec<String> = tail(&store)
        .await
        .queued_inputs
        .inputs
        .into_iter()
        .map(|item| item.client_message_id.to_string())
        .collect();
    assert_eq!(waiting, vec!["send-msg-1-queued", "send-msg-3-queued"]);
    for i in [2, 4] {
        let id = AgentClientMessageIdV1::new(format!("send-msg-{i}")).unwrap();
        let eff = store
            .agent_input_effect(&session, &id)
            .await
            .unwrap()
            .unwrap();
        assert!(dure_app::agent_input_is_unconfirmed(
            eff.provider_receipt.as_ref()
        ));
        assert!(tail(&store).await.rows.iter().any(|row| {
            row.item.client_message_id.as_ref() == Some(&id)
                && matches!(
                    &row.item.body,
                    AgentTimelineItemBodyV1::Error { code, .. }
                        if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
                )
        }));
    }

    // Same process cannot loop on the requeued Backend messages.
    assert!(
        store
            .claim_queued_agent_steer(&session, &runtime(1), base_ms + 10_002)
            .await
            .unwrap()
            .is_none()
    );

    // On process 2, the two Backend messages arrive ONCE MORE in a batch with
    // the possible-duplicate note.
    let rt2 = replace_runtime(&store, 1, 2, base_ms + 20_000).await;
    let turn2 = runtime_turn_start(2, "turn-2", "start-2", base_ms + 20_001);
    store
        .queue_agent_input(
            &turn2,
            None,
            dure_app::AgentQueuedInputRouteV1::First(&AgentNoticeV1::lost_answer()),
        )
        .await
        .unwrap();
    store
        .prepare_queued_agent_turn(&session, &rt2, base_ms + 20_001)
        .await
        .unwrap()
        .unwrap();
    // Process 2 acknowledged its own start. Only the steer below
    // loses its answer when this process is replaced.
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: rt2.clone(),
            client_message_id: turn2.client_message_id,
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({"accepted": true})),
            updated_at_ms: base_ms + 20_001,
        })
        .await
        .unwrap();
    let retry_batch = store
        .claim_queued_agent_steer(&session, &rt2, base_ms + 20_002)
        .await
        .unwrap()
        .expect("Backend copies must arrive once more on process 2");
    assert!(!retry_batch.sent);
    let text = &retry_batch.effect.intent.input;
    assert!(text.contains("inbox update #001"), "{text}");
    assert!(text.contains("inbox update #003"), "{text}");
    assert!(!text.contains("report #002"), "{text}");
    assert!(!text.contains("report #004"), "{text}");
    assert_eq!(
        text.matches(dure_app::POSSIBLE_DUPLICATE_NOTE_V1).count(),
        2,
        "{text}"
    );

    // If that retry batch ALSO gets no answer, neither Backend message is
    // sent a THIRD time, and replaying the completion stays idempotent.
    let second_unanswered = AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: session.clone(),
        runtime: rt2.clone(),
        client_message_id: retry_batch.effect.intent.client_message_id,
        state: AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(json!({
            "errorCode": dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE
        })),
        updated_at_ms: base_ms + 20_003,
    };
    for _ in 0..2 {
        store
            .complete_agent_turn_effect(&second_unanswered)
            .await
            .unwrap();
    }
    assert!(
        tail(&store).await.queued_inputs.inputs.is_empty(),
        "second unanswered attempt must not requeue a third time"
    );

    // A person's unconfirmed message is never sent again.
    let person_msg = AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: session.clone(),
        runtime: rt2.clone(),
        turn_id: AgentTurnIdV1::new("person-msg-1").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("person-msg-1").unwrap(),
        input: "Please deploy now.".into(),
        requested_at_ms: base_ms + 21_000,
    };
    store
        .queue_agent_input(
            &person_msg,
            Some(AgentInputOriginV1::Person),
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
    let person_claim = store
        .claim_queued_agent_steer(&session, &rt2, base_ms + 21_001)
        .await
        .unwrap()
        .unwrap();
    assert!(person_claim.sent);
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: rt2.clone(),
            client_message_id: person_msg.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            })),
            updated_at_ms: base_ms + 21_002,
        })
        .await
        .unwrap();
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());

    // An accepted original stops its second copy, also inside a batch (both
    // primary and secondary members).
    let rt3 = replace_runtime(&store, 2, 3, base_ms + 30_000).await;
    let turn3 = runtime_turn_start(3, "turn-3", "start-3", base_ms + 30_001);
    store.record_agent_turn_intent(&turn3, None).await.unwrap();
    for i in 10..=13 {
        let msg = sent_report(i, 3, base_ms + 30_000 + (i as i64) * 10, "");
        store
            .queue_agent_input(&msg, None, dure_app::AgentQueuedInputRouteV1::Sent)
            .await
            .unwrap();
    }
    let accepted_batch = store
        .claim_queued_agent_steer(&session, &rt3, base_ms + 30_500)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: rt3.clone(),
            client_message_id: accepted_batch.effect.intent.client_message_id,
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({"accepted": true})),
            updated_at_ms: base_ms + 30_501,
        })
        .await
        .unwrap();
    for i in [10, 11] {
        let orig = sent_report(i, 3, base_ms + 30_000 + (i as i64) * 10, "");
        let copy_id = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(
            orig.client_message_id.as_str(),
        ))
        .unwrap();
        let copy = AgentStartTurnIntentV1 {
            turn_id: AgentTurnIdV1::new(copy_id.as_str()).unwrap(),
            client_message_id: copy_id,
            ..orig
        };
        let err = store
            .queue_agent_input(&copy, None, dure_app::AgentQueuedInputRouteV1::Sent)
            .await
            .expect_err("accepted batch member must stop its late -queued copy");
        assert!(
            matches!(err, DomainStoreErrorV1::IdentityConflict { .. }),
            "{err:?}"
        );
    }
}

/// Queue wait position on a non-person turn counts waiting person messages
/// once, never twice (#5208).
#[tokio::test]
async fn non_person_turn_wait_position_counts_person_messages_once() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("position-disjoint.sqlite")).await;
    let binding = interaction_binding();

    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let p1 = queued_input(1);
    let p2 = queued_input(2);
    let bg = queued_input(3);
    store
        .enqueue_agent_turn(&p1, Some(AgentInputOriginV1::Person))
        .await
        .unwrap();
    store
        .enqueue_agent_turn(&p2, Some(AgentInputOriginV1::Person))
        .await
        .unwrap();
    store.enqueue_agent_turn(&bg, None).await.unwrap();

    let mut tx = store.pool.begin().await.unwrap();
    let candidate = crate::agent_queued_steer::candidate_on(&mut tx, &binding, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        candidate
            .position_on(&mut tx, &p1.client_message_id)
            .await
            .unwrap(),
        Some(0)
    );
    assert_eq!(
        candidate
            .position_on(&mut tx, &p2.client_message_id)
            .await
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        candidate
            .position_on(&mut tx, &bg.client_message_id)
            .await
            .unwrap(),
        Some(2)
    );
}

/// When the backend stops between sending a child-result steer and receiving
/// the provider's answer, recovery requeues it and after restart it arrives
/// with the possible-duplicate note (#5208).
#[tokio::test]
async fn child_result_interrupted_by_backend_stop_arrives_with_possible_duplicate_note() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("child-stop.sqlite")).await;
    let binding = interaction_binding();
    let session = &binding.interaction_session_id;
    let running = start_turn();
    store
        .record_agent_turn_intent(&running, None)
        .await
        .unwrap();

    let child_id = AgentClientMessageIdV1::new("child-result-1").unwrap();
    let part = super::child_result_notices::notice("fix-12", Some(child_id.as_str()));
    let (notice, text) = dure_app::child_results_notice(&[&part]).unwrap();
    let steer = AgentStartTurnIntentV1 {
        turn_id: running.turn_id.clone(),
        client_message_id: child_id.clone(),
        input: text.clone(),
        requested_at_ms: 200,
        ..running.clone()
    };
    store
        .record_agent_background_steer_intent_from(&steer, Some(&notice))
        .await
        .unwrap();

    // Simulate backend stop before the provider answered the steer.
    sqlx::query(
        "UPDATE agent_turn_effects \
         SET provider_receipt_json = json_object('owner', 'previous', 'background', 1) \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(child_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    store
        .recover_agent_turn_effects(&binding, 250, false)
        .await
        .unwrap();

    let replacement = replace_runtime(&store, 1, 2, 260).await;
    let delivered = store
        .prepare_queued_agent_turn(session, &replacement, 270)
        .await
        .unwrap()
        .expect("recovered child result must be delivered after restart");
    assert_eq!(
        delivered.intent.client_message_id.as_str(),
        "child-result-1-queued"
    );
    assert!(
        delivered
            .intent
            .input
            .starts_with(dure_app::POSSIBLE_DUPLICATE_NOTE_V1),
        "expected possible-duplicate note, got: {}",
        delivered.intent.input
    );
    assert!(delivered.intent.input.contains(&text));
}

/// When the backend stops between sending an inbox message steer and receiving
/// the provider's answer, recovery requeues it and after restart it arrives
/// with the possible-duplicate note while preserving its remote notice (#5208).
#[tokio::test]
async fn inbox_message_interrupted_by_backend_stop_arrives_with_possible_duplicate_note() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("inbox-stop.sqlite")).await;
    let binding = interaction_binding();
    let session = &binding.interaction_session_id;
    let running = start_turn();
    store
        .record_agent_turn_intent(&running, None)
        .await
        .unwrap();

    let inbox_id = AgentClientMessageIdV1::new("inbox-msg-1").unwrap();
    let steer = AgentStartTurnIntentV1 {
        turn_id: running.turn_id.clone(),
        client_message_id: inbox_id.clone(),
        input: "[dure send · from worker-2] Build green.".into(),
        requested_at_ms: 200,
        ..running.clone()
    };
    let notice = AgentNoticeV1::remote_message(AgentNoticeSenderV1 {
        label: "worker-2".into(),
        remote: None,
    });
    store
        .record_agent_background_steer_intent_from(&steer, Some(&notice))
        .await
        .unwrap();

    // Simulate backend stop before the provider answered the steer.
    sqlx::query(
        "UPDATE agent_turn_effects \
         SET provider_receipt_json = json_object('owner', 'previous', 'background', 1) \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(inbox_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    store
        .recover_agent_turn_effects(&binding, 250, false)
        .await
        .unwrap();

    // Start a running turn on process 2 so the inbox retry drains as a steer,
    // gets cleanly refused once (testing multi-hop ancestor lookup for the
    // duplicate note), and then starts on process 3 with the note intact.
    let rt2 = replace_runtime(&store, 1, 2, 260).await;
    let turn2 = runtime_turn_start(2, "turn-2", "start-2", 261);
    store
        .queue_agent_input(
            &turn2,
            None,
            dure_app::AgentQueuedInputRouteV1::First(&AgentNoticeV1::lost_answer()),
        )
        .await
        .unwrap();
    store
        .prepare_queued_agent_turn(session, &rt2, 261)
        .await
        .unwrap()
        .unwrap();
    let refused_steer = store
        .claim_queued_agent_steer(session, &rt2, 262)
        .await
        .unwrap()
        .expect("recovered inbox message must drain on process 2");
    assert_eq!(
        refused_steer.effect.intent.client_message_id.as_str(),
        "inbox-msg-1-queued"
    );
    assert!(
        refused_steer
            .effect
            .intent
            .input
            .starts_with(dure_app::POSSIBLE_DUPLICATE_NOTE_V1),
        "expected possible-duplicate note, got: {}",
        refused_steer.effect.intent.input
    );
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: rt2.clone(),
            client_message_id: refused_steer.effect.intent.client_message_id,
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({"errorCode": "turn_not_running"})),
            updated_at_ms: 263,
        })
        .await
        .unwrap();

    let rt3 = replace_runtime(&store, 2, 3, 270).await;
    let delivered = store
        .prepare_queued_agent_turn(session, &rt3, 280)
        .await
        .unwrap()
        .expect("cleanly refused retry must still be delivered on process 3");
    assert_eq!(
        delivered.intent.client_message_id.as_str(),
        "inbox-msg-1-queued-queued"
    );
    assert!(
        delivered
            .intent
            .input
            .starts_with(dure_app::POSSIBLE_DUPLICATE_NOTE_V1),
        "multi-hop retry must keep possible-duplicate note, got: {}",
        delivered.intent.input
    );
    assert!(delivered.intent.input.contains("Build green."));
    assert!(tail(&store).await.rows.iter().any(|row| {
        row.item.client_message_id.as_ref() == Some(&delivered.intent.client_message_id)
            && matches!(&row.item.body, AgentTimelineItemBodyV1::Notice { notice: n, .. } if n == &notice)
    }));
}

/// Legacy queued copies of Dure's own deliveries whose original steers got no
/// answer stay in the queue across recovery and arrive together with refused
/// ones in order with the possible-duplicate note, while a `dure send` copy
/// whose original got no answer stays out (#5208).
#[tokio::test]
async fn old_unanswered_queued_copies_stay_queued_and_batch_with_possible_duplicate_note() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("legacy-unanswered-batch.sqlite")).await;
    let binding = interaction_binding();
    let session = &binding.interaction_session_id;
    let running = start_turn();
    store
        .record_agent_turn_intent(&running, None)
        .await
        .unwrap();

    // 1: cleanly refused Backend steer (no duplicate note)
    // 2: unanswered Backend steer (`steer_unanswered`, gets duplicate note)
    // 3: interrupted Backend steer (`NULL` receipt, gets duplicate note)
    // 4: unanswered `dure send` (`Sent`) steer (`steer_unanswered`, stays out!)
    for (index, text, receipt, is_sent) in [
        (
            1,
            "[dure send · from w1] refused report",
            Some(json!({"errorCode": "turn_not_running"})),
            false,
        ),
        (
            2,
            "[dure send · from w2] silent report",
            Some(json!({"errorCode": dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE})),
            false,
        ),
        (3, "[dure send · from w3] restart report", None, false),
        (
            4,
            "[dure send · from w4] sent unanswered report",
            Some(json!({"errorCode": dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE})),
            true,
        ),
    ] {
        let orig_id = AgentClientMessageIdV1::new(format!("legacy-msg-{index}")).unwrap();
        let steer = AgentStartTurnIntentV1 {
            turn_id: running.turn_id.clone(),
            client_message_id: orig_id.clone(),
            input: text.into(),
            requested_at_ms: 1_798_521_000_000 + index * 1_000,
            ..running.clone()
        };
        store
            .record_agent_background_steer_intent_from(&steer, None)
            .await
            .unwrap();
        store
            .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                runtime: running.runtime.clone(),
                client_message_id: orig_id.clone(),
                state: AgentTurnEffectStateV1::Failed,
                provider_receipt: receipt,
                updated_at_ms: 210 + index,
            })
            .await
            .unwrap();
        let copy_id =
            AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(orig_id.as_str()))
                .unwrap();
        let copy = AgentStartTurnIntentV1 {
            turn_id: AgentTurnIdV1::new(copy_id.as_str()).unwrap(),
            client_message_id: copy_id,
            ..steer
        };
        let route = if is_sent {
            dure_app::AgentQueuedInputRouteV1::Sent
        } else {
            dure_app::AgentQueuedInputRouteV1::Backend(None)
        };
        let _ = store.queue_agent_input(&copy, None, route).await;
    }

    store
        .recover_agent_turn_effects(&binding, 250, false)
        .await
        .unwrap();
    assert_eq!(tail(&store).await.queued_inputs.inputs.len(), 4);

    // On a new process with a running turn, the three Backend copies batch
    // together in order and only the two unanswered copies carry the note; the
    // `dure send` unanswered copy stays out of the running turn.
    let replacement = replace_runtime(&store, 1, 2, 260).await;
    let next_turn = AgentStartTurnIntentV1 {
        runtime: replacement.clone(),
        turn_id: AgentTurnIdV1::new("turn-new").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("turn-new-input").unwrap(),
        input: "running turn on new process".into(),
        requested_at_ms: 265,
        ..running.clone()
    };
    store
        .queue_agent_input(
            &next_turn,
            None,
            dure_app::AgentQueuedInputRouteV1::First(&AgentNoticeV1::lost_answer()),
        )
        .await
        .unwrap();
    let started = store
        .prepare_queued_agent_turn(session, &replacement, 266)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        started.intent.client_message_id,
        next_turn.client_message_id
    );

    let drained = store
        .claim_queued_agent_steer(session, &replacement, 270)
        .await
        .unwrap()
        .expect("legacy unanswered copies must batch and drain on a new process");
    let text = &drained.effect.intent.input;
    assert!(text.contains("3 queued messages arrived while you were busy, oldest first:"));
    assert!(text.contains("refused report"));
    assert!(text.contains("silent report"));
    assert!(text.contains("restart report"));
    assert!(
        !text.contains("sent unanswered report"),
        "dure send unanswered copy must stay out of running turns:\n{text}"
    );
    assert_eq!(
        text.matches(dure_app::POSSIBLE_DUPLICATE_NOTE_V1).count(),
        2,
        "only the two unanswered Backend copies should carry the note:\n{text}"
    );
    let msg1_end = text.find("--- Message 2").unwrap();
    assert!(!text[..msg1_end].contains(dure_app::POSSIBLE_DUPLICATE_NOTE_V1));
    assert_eq!(
        tail(&store)
            .await
            .queued_inputs
            .inputs
            .iter()
            .map(|item| item.client_message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["legacy-msg-4-queued"]
    );
    assert!(
        store
            .claim_queued_agent_steer(session, &replacement, 271)
            .await
            .unwrap()
            .is_none(),
        "dure send unanswered copy must stay out of running turns"
    );
}

/// An unanswered batch that began a new turn follows the same rule as an
/// unanswered batch steer: child results and inbox messages retry once with
/// the possible-duplicate note (never a third time), while `dure send` members
/// settle unconfirmed with their own timeline error rows and are not resent
/// (#5208).
#[tokio::test]
async fn unanswered_batch_start_live_retries_backend_once_and_marks_sent_unconfirmed() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("batch-start-live-unanswered.sqlite")).await;
    let binding = interaction_binding();
    let session = &binding.interaction_session_id;
    let runtime = binding.runtime.clone();
    let remote_notice = AgentNoticeV1::remote_message(dure_app::AgentNoticeSenderV1 {
        label: "worker-remote".into(),
        remote: None,
    });

    for (id, text, ts, route) in [
        (
            "start-live-1",
            "[dure send · from cli-1] sent primary",
            1_798_521_001_000,
            dure_app::AgentQueuedInputRouteV1::Sent,
        ),
        (
            "start-live-2",
            "remote inbox update",
            1_798_521_002_000,
            dure_app::AgentQueuedInputRouteV1::Backend(Some(&remote_notice)),
        ),
        (
            "start-live-3",
            "[dure send · from lead-bg] backend inbox report",
            1_798_521_003_000,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        ),
        (
            "start-live-4",
            "[dure send · from cli-4] sent secondary",
            1_798_521_004_000,
            dure_app::AgentQueuedInputRouteV1::Sent,
        ),
    ] {
        let msg_id = AgentClientMessageIdV1::new(id).unwrap();
        let intent = AgentStartTurnIntentV1 {
            interaction_session_id: session.clone(),
            runtime: runtime.clone(),
            turn_id: AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
            client_message_id: msg_id,
            input: text.into(),
            requested_at_ms: ts,
            schema_version: 1,
        };
        store.queue_agent_input(&intent, None, route).await.unwrap();
    }

    let prepared = store
        .prepare_queued_agent_turn(session, &runtime, 200)
        .await
        .unwrap()
        .expect("4 waiting messages should start as one combined batch");
    assert_eq!(prepared.intent.client_message_id.as_str(), "start-live-1");
    assert!(
        prepared
            .intent
            .input
            .contains("4 queued messages arrived while you were busy, oldest first:")
    );

    let unconfirmed_completion = AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: session.clone(),
        runtime: runtime.clone(),
        client_message_id: prepared.intent.client_message_id.clone(),
        state: AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(json!({
            "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
        })),
        updated_at_ms: 210,
    };
    store
        .complete_agent_turn_effect(&unconfirmed_completion)
        .await
        .unwrap();
    // Idempotent replay after settlement must succeed cleanly.
    store
        .complete_agent_turn_effect(&unconfirmed_completion)
        .await
        .unwrap();

    // Both `Sent` members stay unconfirmed with one error row each and are not requeued.
    let page = tail(&store).await;
    let unconfirmed_rows: Vec<(i64, &str)> = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
            {
                row.item
                    .client_message_id
                    .as_ref()
                    .map(|id| (row.cursor.sequence, id.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        unconfirmed_rows
            .iter()
            .map(|(_, id)| *id)
            .collect::<Vec<_>>(),
        vec!["start-live-1", "start-live-4"]
    );
    // Primary's unconfirmed Error row sits immediately before TurnFailed so
    // `CLOSED_UNCONFIRMED_SQL` and frontend `closesUnconfirmedStart` match it.
    let turn_failed_seq = page
        .rows
        .iter()
        .find_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                ..
            } if row
                .item
                .client_message_id
                .as_ref()
                .map(AgentClientMessageIdV1::as_str)
                == Some("start-live-1") =>
            {
                Some(row.cursor.sequence)
            }
            _ => None,
        })
        .expect("TurnFailed row for start-live-1");
    assert_eq!(unconfirmed_rows[0].0 + 1, turn_failed_seq);
    for sent_id in ["start-live-1", "start-live-4"] {
        let id = AgentClientMessageIdV1::new(sent_id).unwrap();
        let effect = store
            .agent_input_effect(session, &id)
            .await
            .unwrap()
            .unwrap();
        assert!(dure_app::agent_input_is_unconfirmed(
            effect.provider_receipt.as_ref()
        ));
    }
    for bg_id in ["start-live-2", "start-live-3"] {
        let id = AgentClientMessageIdV1::new(bg_id).unwrap();
        let effect = store
            .agent_input_effect(session, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effect.state, AgentTurnEffectStateV1::Failed);
        assert_eq!(
            effect
                .provider_receipt
                .as_ref()
                .and_then(|v| v["errorCode"].as_str()),
            Some(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
        );
    }

    // Only the two Backend members wait again, preserving original text, notice, and timestamps.
    assert_eq!(
        page.queued_inputs
            .inputs
            .iter()
            .map(|item| item.client_message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["start-live-2-queued", "start-live-3-queued"]
    );
    let q2 = store
        .inspect_agent_input(
            session,
            &AgentClientMessageIdV1::new("start-live-2-queued").unwrap(),
        )
        .await
        .unwrap();
    let dure_app::AgentInputReceiptV1::Queued { receipt: q2 } = q2.unwrap() else {
        panic!("expected queued receipt for start-live-2-queued");
    };
    assert_eq!(q2.intent.input, "remote inbox update");
    assert_eq!(q2.intent.requested_at_ms, 1_798_521_002_000);

    // Retry starts a new turn with both Backend messages carrying the duplicate note.
    let retry = store
        .prepare_queued_agent_turn(session, &runtime, 220)
        .await
        .unwrap()
        .expect("requeued unanswered Backend members should start a second turn");
    assert_eq!(
        retry.intent.client_message_id.as_str(),
        "start-live-2-queued"
    );
    assert!(
        retry
            .intent
            .input
            .contains("2 queued messages arrived while you were busy, oldest first:")
    );
    assert!(retry.intent.input.contains("from worker-remote"));
    assert!(retry.intent.input.contains("from lead-bg"));
    assert_eq!(
        retry
            .intent
            .input
            .matches(dure_app::POSSIBLE_DUPLICATE_NOTE_V1)
            .count(),
        2
    );

    // A second unanswered completion must NEVER requeue a third time.
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: runtime.clone(),
            client_message_id: retry.intent.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            })),
            updated_at_ms: 230,
        })
        .await
        .unwrap();
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
    for retry_id in ["start-live-2-queued", "start-live-3-queued"] {
        let id = AgentClientMessageIdV1::new(retry_id).unwrap();
        let effect = store
            .agent_input_effect(session, &id)
            .await
            .unwrap()
            .unwrap();
        assert!(dure_app::agent_input_is_unconfirmed(
            effect.provider_receipt.as_ref()
        ));
    }
}

/// When the backend stops while a batch turn start is still prepared, recovery
/// settles `dure send` members unconfirmed and requeues inbox/child-result
/// members once with their original text and timestamps; the retry carries the
/// possible-duplicate note and a second backend stop never requeues a third
/// time (#5208).
#[tokio::test]
async fn unanswered_batch_start_after_backend_stop_retries_backend_once_and_marks_sent_unconfirmed()
{
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("batch-start-stop-unanswered.sqlite")).await;
    let binding = interaction_binding();
    let session = &binding.interaction_session_id;
    let rt1 = binding.runtime.clone();

    for (id, text, ts, route) in [
        (
            "start-stop-1",
            "[dure send · from cli-1] sent primary",
            1_798_521_011_000,
            dure_app::AgentQueuedInputRouteV1::Sent,
        ),
        (
            "start-stop-2",
            "[dure send · from w2] inbox two",
            1_798_521_012_000,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        ),
        (
            "start-stop-3",
            "[dure send · from w3] inbox three",
            1_798_521_013_000,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        ),
        (
            "start-stop-4",
            "[dure send · from w4] inbox four",
            1_798_521_014_000,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        ),
        (
            "start-stop-5",
            "[dure send · from w5] inbox five",
            1_798_521_015_000,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        ),
    ] {
        let msg_id = AgentClientMessageIdV1::new(id).unwrap();
        let intent = AgentStartTurnIntentV1 {
            interaction_session_id: session.clone(),
            runtime: rt1.clone(),
            turn_id: AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
            client_message_id: msg_id,
            input: text.into(),
            requested_at_ms: ts,
            schema_version: 1,
        };
        store.queue_agent_input(&intent, None, route).await.unwrap();
    }

    let prepared = store
        .prepare_queued_agent_turn(session, &rt1, 200)
        .await
        .unwrap()
        .expect("5 waiting messages should start as one combined batch");
    assert_eq!(prepared.intent.client_message_id.as_str(), "start-stop-1");

    // Backend stops before confirmation and restarts on rt2.
    let rt2 = replace_runtime(&store, 1, 2, 220).await;
    let page = tail(&store).await;
    let unconfirmed_ids: Vec<&str> = page
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
            {
                row.item
                    .client_message_id
                    .as_ref()
                    .map(AgentClientMessageIdV1::as_str)
            }
            _ => None,
        })
        .collect();
    assert_eq!(unconfirmed_ids, vec!["start-stop-1"]);
    let sent_effect = store
        .agent_input_effect(
            session,
            &AgentClientMessageIdV1::new("start-stop-1").unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent_effect.state, AgentTurnEffectStateV1::Uncertain);
    assert!(dure_app::agent_input_is_unconfirmed(
        sent_effect.provider_receipt.as_ref()
    ));

    assert_eq!(
        page.queued_inputs
            .inputs
            .iter()
            .map(|item| item.client_message_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "start-stop-2-queued",
            "start-stop-3-queued",
            "start-stop-4-queued",
            "start-stop-5-queued",
        ]
    );

    // On rt2, the 4 requeued Backend messages batch together with the duplicate note.
    let retry = store
        .prepare_queued_agent_turn(session, &rt2, 240)
        .await
        .unwrap()
        .expect("4 recovered Backend messages should batch on rt2");
    assert_eq!(
        retry.intent.client_message_id.as_str(),
        "start-stop-2-queued"
    );
    assert!(
        retry
            .intent
            .input
            .contains("4 queued messages arrived while you were busy, oldest first:")
    );
    assert_eq!(
        retry
            .intent
            .input
            .matches(dure_app::POSSIBLE_DUPLICATE_NOTE_V1)
            .count(),
        4
    );

    // Second backend stop on rt3 must NOT requeue a third time.
    let _rt3 = replace_runtime(&store, 2, 3, 260).await;
    assert!(tail(&store).await.queued_inputs.inputs.is_empty());
    for retry_id in [
        "start-stop-2-queued",
        "start-stop-3-queued",
        "start-stop-4-queued",
        "start-stop-5-queued",
    ] {
        let id = AgentClientMessageIdV1::new(retry_id).unwrap();
        let effect = store
            .agent_input_effect(session, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effect.state, AgentTurnEffectStateV1::Uncertain);
        assert!(dure_app::agent_input_is_unconfirmed(
            effect.provider_receipt.as_ref()
        ));
    }
}

/// A refused batch start puts every member back in the queue individually with
/// its own original text, sender mark/notice, and enqueue time; subsequent
/// starts try each message individually so a second refusal ends that one
/// message (matching main) and terminates when a provider refuses every start
/// (#5208).
#[tokio::test]
async fn refused_batch_start_requeues_individually_once_and_terminates_on_repeated_refusal() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("batch-start-refused.sqlite")).await;
    let binding = interaction_binding();
    let session = &binding.interaction_session_id;
    let runtime = binding.runtime.clone();
    let remote_notice = AgentNoticeV1::remote_message(dure_app::AgentNoticeSenderV1 {
        label: "remote-peer".into(),
        remote: None,
    });

    for (id, text, ts, route) in [
        (
            "ref-start-1",
            "[dure send · from worker-1] first sent",
            1_798_521_101_000,
            dure_app::AgentQueuedInputRouteV1::Sent,
        ),
        (
            "ref-start-2",
            "second remote inbox",
            1_798_521_102_000,
            dure_app::AgentQueuedInputRouteV1::Backend(Some(&remote_notice)),
        ),
        (
            "ref-start-3",
            "[dure send · from worker-3] third backend",
            1_798_521_103_000,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        ),
        (
            "ref-start-4",
            "[dure send · from worker-4] fourth sent",
            1_798_521_104_000,
            dure_app::AgentQueuedInputRouteV1::Sent,
        ),
    ] {
        let msg_id = AgentClientMessageIdV1::new(id).unwrap();
        let intent = AgentStartTurnIntentV1 {
            interaction_session_id: session.clone(),
            runtime: runtime.clone(),
            turn_id: AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
            client_message_id: msg_id,
            input: text.into(),
            requested_at_ms: ts,
            schema_version: 1,
        };
        store.queue_agent_input(&intent, None, route).await.unwrap();
    }

    let first_start = store
        .prepare_queued_agent_turn(session, &runtime, 200)
        .await
        .unwrap()
        .expect("4 messages should start as a combined batch");
    assert_eq!(first_start.intent.client_message_id.as_str(), "ref-start-1");
    assert!(
        first_start
            .intent
            .input
            .contains("4 queued messages arrived while you were busy, oldest first:")
    );

    // First refusal: all 4 members wait again individually with original text, sender, and time.
    let refusal = AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: session.clone(),
        runtime: runtime.clone(),
        client_message_id: first_start.intent.client_message_id.clone(),
        state: AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(json!({ "errorCode": "provider_error" })),
        updated_at_ms: 210,
    };
    store.complete_agent_turn_effect(&refusal).await.unwrap();
    // Idempotent replay of the refusal must succeed cleanly.
    store.complete_agent_turn_effect(&refusal).await.unwrap();

    let after_first = tail(&store).await;
    assert_eq!(
        after_first
            .queued_inputs
            .inputs
            .iter()
            .map(|item| item.client_message_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "ref-start-1-queued",
            "ref-start-2-queued",
            "ref-start-3-queued",
            "ref-start-4-queued",
        ]
    );
    for (id, expected_text, expected_ts) in [
        (
            "ref-start-1-queued",
            "[dure send · from worker-1] first sent",
            1_798_521_101_000,
        ),
        (
            "ref-start-2-queued",
            "second remote inbox",
            1_798_521_102_000,
        ),
        (
            "ref-start-3-queued",
            "[dure send · from worker-3] third backend",
            1_798_521_103_000,
        ),
        (
            "ref-start-4-queued",
            "[dure send · from worker-4] fourth sent",
            1_798_521_104_000,
        ),
    ] {
        let inspected = store
            .inspect_agent_input(session, &AgentClientMessageIdV1::new(id).unwrap())
            .await
            .unwrap();
        let dure_app::AgentInputReceiptV1::Queued { receipt } = inspected.unwrap() else {
            panic!("expected queued receipt for {id}");
        };
        assert_eq!(receipt.intent.input, expected_text);
        assert_eq!(receipt.intent.requested_at_ms, expected_ts);
        assert!(
            !receipt
                .intent
                .input
                .contains(dure_app::POSSIBLE_DUPLICATE_NOTE_V1)
        );
    }

    // Both `dure send` copies retained their `agent_sent_inputs` sender mark.
    let sent_marks: Vec<String> = sqlx::query_scalar(
        "SELECT client_message_id FROM agent_sent_inputs \
         WHERE interaction_session_id = ?1 ORDER BY client_message_id",
    )
    .bind(session.as_str())
    .fetch_all(&store.pool)
    .await
    .unwrap();
    assert_eq!(sent_marks, vec!["ref-start-1-queued", "ref-start-4-queued"]);

    // Subsequent starts run each message individually without re-batching; a
    // second refusal ends that one message while the rest still wait, and
    // refusing all 4 terminates cleanly with an empty queue.
    for (step, (expected_id, expected_text)) in [
        (
            "ref-start-1-queued",
            "[dure send · from worker-1] first sent",
        ),
        ("ref-start-2-queued", "second remote inbox"),
        (
            "ref-start-3-queued",
            "[dure send · from worker-3] third backend",
        ),
        (
            "ref-start-4-queued",
            "[dure send · from worker-4] fourth sent",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let next = store
            .prepare_queued_agent_turn(session, &runtime, 220 + (step as i64) * 10)
            .await
            .unwrap()
            .expect("each waiting message should get one individual start attempt");
        assert_eq!(next.intent.client_message_id.as_str(), expected_id);
        assert_eq!(next.intent.input, expected_text);
        assert!(
            !next
                .intent
                .input
                .contains(dure_app::POSSIBLE_DUPLICATE_NOTE_V1)
        );
        if expected_id == "ref-start-2-queued" {
            let page = tail(&store).await;
            assert!(page.rows.iter().any(|row| {
                row.item
                    .client_message_id
                    .as_ref()
                    .map(AgentClientMessageIdV1::as_str)
                    == Some("ref-start-2-queued")
                    && matches!(
                        &row.item.body,
                        AgentTimelineItemBodyV1::Notice { notice, .. }
                            if notice.sender.as_ref().map(|s| s.label.as_str())
                                == Some("remote-peer")
                    )
            }));
        }
        store
            .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                runtime: runtime.clone(),
                client_message_id: next.intent.client_message_id.clone(),
                state: AgentTurnEffectStateV1::Failed,
                provider_receipt: Some(json!({ "errorCode": "provider_error" })),
                updated_at_ms: 225 + (step as i64) * 10,
            })
            .await
            .unwrap();
        assert_eq!(tail(&store).await.queued_inputs.inputs.len(), 3 - step);
    }

    assert!(
        store
            .prepare_queued_agent_turn(session, &runtime, 300)
            .await
            .unwrap()
            .is_none(),
        "repeated refusals must terminate with an empty queue rather than looping"
    );
}

/// When an unanswered batch start begins with an inbox message or child result,
/// the closing `TurnFailed` still follows the unconfirmed row so a late
/// `AcceptInput` drops all queued retry copies, reopens the running turn, and
/// lets the next waiting message join it as a steer instead of starting a
/// second turn (#5208, #4817).
#[tokio::test]
async fn unanswered_batch_start_with_inbox_primary_reopens_turn_on_late_acceptance() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("batch-start-inbox-late-accept.sqlite")).await;
    let binding = interaction_binding();
    let session = &binding.interaction_session_id;
    let runtime = binding.runtime.clone();
    let remote_notice = AgentNoticeV1::remote_message(dure_app::AgentNoticeSenderV1 {
        label: "lead-inbox".into(),
        remote: None,
    });

    for (id, text, ts, route) in [
        (
            "late-acc-1",
            "inbox primary message",
            1_798_521_201_000,
            dure_app::AgentQueuedInputRouteV1::Backend(Some(&remote_notice)),
        ),
        (
            "late-acc-2",
            "[dure send · from worker-2] second inbox",
            1_798_521_202_000,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        ),
        (
            "late-acc-3",
            "[dure send · from worker-3] third inbox",
            1_798_521_203_000,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        ),
        (
            "late-acc-4",
            "[dure send · from cli-4] trailing sent",
            1_798_521_204_000,
            dure_app::AgentQueuedInputRouteV1::Sent,
        ),
    ] {
        let intent = AgentStartTurnIntentV1 {
            interaction_session_id: session.clone(),
            runtime: runtime.clone(),
            turn_id: AgentTurnIdV1::new(format!("turn-{id}")).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(id).unwrap(),
            input: text.into(),
            requested_at_ms: ts,
            schema_version: 1,
        };
        store.queue_agent_input(&intent, None, route).await.unwrap();
    }

    let prepared = store
        .prepare_queued_agent_turn(session, &runtime, 200)
        .await
        .unwrap()
        .expect("4 waiting messages should start as one combined batch");
    assert_eq!(prepared.intent.client_message_id.as_str(), "late-acc-1");

    // Start attempt receives no answer before closing.
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: runtime.clone(),
            client_message_id: prepared.intent.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            })),
            updated_at_ms: 210,
        })
        .await
        .unwrap();

    // Primary's unconfirmed row sits immediately before TurnFailed, while the
    // 3 Backend members wait for their once-more retry.
    let before = tail(&store).await;
    let unconfirmed_seq = before
        .rows
        .iter()
        .find_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
                    && row
                        .item
                        .client_message_id
                        .as_ref()
                        .map(AgentClientMessageIdV1::as_str)
                        == Some("late-acc-1") =>
            {
                Some(row.cursor.sequence)
            }
            _ => None,
        })
        .expect("unconfirmed error row for inbox primary late-acc-1");
    let turn_failed_seq = before
        .rows
        .iter()
        .find_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                ..
            } if row
                .item
                .client_message_id
                .as_ref()
                .map(AgentClientMessageIdV1::as_str)
                == Some("late-acc-1") =>
            {
                Some(row.cursor.sequence)
            }
            _ => None,
        })
        .expect("TurnFailed row for late-acc-1");
    assert_eq!(unconfirmed_seq + 1, turn_failed_seq);
    assert_eq!(
        before
            .queued_inputs
            .inputs
            .iter()
            .map(|item| item.client_message_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "late-acc-1-queued",
            "late-acc-2-queued",
            "late-acc-3-queued"
        ]
    );

    // Late acceptance arrives: queued retry copies are withdrawn and the turn
    // reopens so Claude's running turn is tracked again.
    store
        .apply_agent_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: runtime.clone(),
                sequence: 1,
            },
            source_fingerprint: "late-accept-inbox-batch-start".into(),
            mutations: vec![AgentTimelineMutationV1::AcceptInput {
                client_message_id: prepared.intent.client_message_id.clone(),
                accepted_at_ms: 220,
            }],
            recorded_at_ms: 220,
        })
        .await
        .unwrap();

    let after = tail(&store).await;
    assert!(
        after.queued_inputs.inputs.is_empty(),
        "late acceptance must withdraw every queued retry copy"
    );
    assert!(
        after.rows.iter().any(|row| {
            row.cursor.sequence > turn_failed_seq
                && row
                    .item
                    .client_message_id
                    .as_ref()
                    .map(AgentClientMessageIdV1::as_str)
                    == Some("late-acc-1")
                && matches!(
                    &row.item.body,
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnStarted,
                        ..
                    }
                )
        }),
        "late acceptance must reopen the closed unconfirmed batch start turn"
    );

    // A new message must join the reopened running turn as a steer rather than
    // attempting to start a second turn.
    let next_id = AgentClientMessageIdV1::new("late-acc-5").unwrap();
    store
        .queue_agent_input(
            &AgentStartTurnIntentV1 {
                interaction_session_id: session.clone(),
                runtime: runtime.clone(),
                turn_id: AgentTurnIdV1::new("turn-late-acc-5").unwrap(),
                client_message_id: next_id.clone(),
                input: "[dure send · from worker-5] follow-up".into(),
                requested_at_ms: 1_798_521_205_000,
                schema_version: 1,
            },
            None,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        )
        .await
        .unwrap();
    assert!(
        store
            .prepare_queued_agent_turn(session, &runtime, 230)
            .await
            .unwrap()
            .is_none(),
        "reopened turn must prevent starting a second concurrent turn"
    );
    let steer = store
        .prepare_queued_agent_steer(session, &runtime, 230)
        .await
        .unwrap()
        .expect("follow-up message should join the reopened turn as a steer");
    assert_eq!(steer.intent.client_message_id, next_id);
}

fn failed_input(
    intent: &AgentStartTurnIntentV1,
    code: &str,
    at_ms: i64,
) -> AgentCompleteTurnEffectV1 {
    AgentCompleteTurnEffectV1 {
        schema_version: 1,
        interaction_session_id: intent.interaction_session_id.clone(),
        runtime: intent.runtime.clone(),
        client_message_id: intent.client_message_id.clone(),
        state: AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(json!({"errorCode": code})),
        updated_at_ms: at_ms,
    }
}

async fn queue_deliveries(store: &SqliteDomainStore, count: usize, sent_first: bool) {
    for i in 1..=count {
        let route = if sent_first && i == 1 {
            dure_app::AgentQueuedInputRouteV1::Sent
        } else {
            dure_app::AgentQueuedInputRouteV1::Backend(None)
        };
        store
            .queue_agent_input(&queued_input(i), None, route)
            .await
            .unwrap();
    }
}

async fn prepare_delivery(
    store: &SqliteDomainStore,
    steer: bool,
    generation: u32,
    at: i64,
) -> AgentStartTurnIntentV1 {
    let session = interaction_binding().interaction_session_id;
    let prepared = if steer {
        store
            .prepare_queued_agent_steer(&session, &runtime(generation), at)
            .await
    } else {
        store
            .prepare_queued_agent_turn(&session, &runtime(generation), at)
            .await
    };
    prepared.unwrap().expect("queued delivery").intent
}

async fn abandon_delivery(
    store: &SqliteDomainStore,
    intent: &AgentStartTurnIntentV1,
    idle: bool,
    at: i64,
) {
    sqlx::query("UPDATE agent_turn_effects SET provider_receipt_json = json_set(provider_receipt_json, '$.owner', 'previous') \
        WHERE interaction_session_id = ?1 AND client_message_id = ?2")
        .bind(intent.interaction_session_id.as_str()).bind(intent.client_message_id.as_str())
        .execute(&store.pool).await.unwrap();
    let binding = store
        .agent_interaction(&intent.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    for _ in 0..2 {
        store
            .recover_agent_turn_effects_with_idle(&binding, at, false, idle)
            .await
            .unwrap();
    }
}

async fn late_accept(store: &SqliteDomainStore, intent: &AgentStartTurnIntentV1) {
    let mut event = provider_event(
        1,
        vec![AgentTimelineMutationV1::AcceptInput {
            client_message_id: intent.client_message_id.clone(),
            accepted_at_ms: 500,
        }],
    );
    event.event.runtime = intent.runtime.clone();
    event.recorded_at_ms = 500;
    store.apply_agent_provider_event(&event).await.unwrap();
}

fn diagnostics(page: &dure_app::AgentTimelinePageV1) -> Vec<&str> {
    page.rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
            {
                row.item
                    .client_message_id
                    .as_ref()
                    .map(AgentClientMessageIdV1::as_str)
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn single_backend_unanswered_start_live_retries_once_with_note_and_reopens_on_late_accept() {
    let part = super::child_result_notices::notice("fix-12", Some("queued-input-1"));
    let (child, text) = dure_app::child_results_notice(&[&part]).unwrap();
    let remote = AgentNoticeV1::remote_message(AgentNoticeSenderV1 {
        label: "worker".into(),
        remote: None,
    });
    for notice in [None, Some(remote), Some(child)] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("single-start.sqlite")).await;
        let mut input = queued_input(1);
        if notice
            .as_ref()
            .is_some_and(|n| n.kind == dure_app::AgentNoticeKindV1::ChildResults)
        {
            input.input.clone_from(&text);
        }
        let session = &input.interaction_session_id;
        store
            .queue_agent_input(
                &input,
                None,
                dure_app::AgentQueuedInputRouteV1::Backend(notice.as_ref()),
            )
            .await
            .unwrap();
        let first = prepare_delivery(&store, false, 1, 200).await;
        let completion = failed_input(&first, dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE, 210);
        for _ in 0..2 {
            let result = store.complete_agent_turn_effect(&completion).await.unwrap();
            assert_eq!(
                result.provider_receipt.unwrap()["errorCode"],
                dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE
            );
        }
        let page = tail(&store).await;
        assert!(page.active_turn.is_none());
        assert_eq!(page.queued_inputs.inputs.len(), 1);
        let queued = &page.queued_inputs.inputs[0];
        assert_eq!(queued.notice, notice);
        let Some(AgentInputReceiptV1::Queued { receipt }) = store
            .inspect_agent_input(session, &queued.client_message_id)
            .await
            .unwrap()
        else {
            panic!("lost queued input")
        };
        assert_eq!(receipt.intent.requested_at_ms, input.requested_at_ms);
        assert_eq!(receipt.intent.input, input.input);
        let retry = prepare_delivery(&store, false, 1, 220).await;
        assert!(
            retry
                .input
                .starts_with(dure_app::POSSIBLE_DUPLICATE_NOTE_V1)
        );
        assert!(retry.input.contains(&input.input));
        if let Some(expected) = &notice {
            assert!(tail(&store).await.rows.iter().any(|row| row.item.client_message_id.as_ref() == Some(&retry.client_message_id)
                && matches!(&row.item.body, AgentTimelineItemBodyV1::Notice {notice, ..} if notice == expected)));
        }
        let result = store
            .complete_agent_turn_effect(&failed_input(
                &retry,
                dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
                230,
            ))
            .await
            .unwrap();
        assert!(dure_app::agent_input_is_unconfirmed(
            result.provider_receipt.as_ref()
        ));
        let page = tail(&store).await;
        assert!(page.queued_inputs.inputs.is_empty());
        assert_eq!(
            diagnostics(&page),
            ["queued-input-1", "queued-input-1-queued"]
        );
        late_accept(&store, &retry).await;
        assert_eq!(
            tail(&store).await.active_turn.unwrap().turn_id,
            retry.turn_id
        );
    }
}

#[tokio::test]
async fn single_sent_and_person_unanswered_starts_are_never_retried() {
    for origin in [None, Some(AgentInputOriginV1::Person)] {
        for abandoned in [false, true] {
            let root = TempDir::new().unwrap();
            let store = provision(&root.path().join("protected-start.sqlite")).await;
            let route = if origin.is_none() {
                dure_app::AgentQueuedInputRouteV1::Sent
            } else {
                dure_app::AgentQueuedInputRouteV1::Backend(None)
            };
            store
                .queue_agent_input(&queued_input(1), origin, route)
                .await
                .unwrap();
            let first = prepare_delivery(&store, false, 1, 200).await;
            if abandoned {
                abandon_delivery(&store, &first, true, 210).await;
            } else {
                store
                    .complete_agent_turn_effect(&failed_input(
                        &first,
                        dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
                        210,
                    ))
                    .await
                    .unwrap();
            }
            let page = tail(&store).await;
            assert_eq!(diagnostics(&page), ["queued-input-1"]);
            assert!(page.active_turn.is_none());
            assert!(page.queued_inputs.inputs.is_empty());
            replace_runtime(&store, 1, 2, 220).await;
            assert!(
                store
                    .prepare_queued_agent_turn(&first.interaction_session_id, &runtime(2), 230)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }
}

#[tokio::test]
async fn single_backend_unanswered_start_after_backend_stop_retries_once_on_replace() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("replace-start.sqlite")).await;
    queue_deliveries(&store, 1, false).await;
    prepare_delivery(&store, false, 1, 200).await;
    replace_runtime(&store, 1, 2, 210).await;
    let retry = prepare_delivery(&store, false, 2, 220).await;
    assert!(
        retry
            .input
            .starts_with(dure_app::POSSIBLE_DUPLICATE_NOTE_V1)
    );
    replace_runtime(&store, 2, 3, 230).await;
    let page = tail(&store).await;
    assert!(page.queued_inputs.inputs.is_empty());
    assert_eq!(diagnostics(&page), ["queued-input-1-queued"]);
    let effect = store
        .agent_input_effect(&retry.interaction_session_id, &retry.client_message_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, AgentTurnEffectStateV1::Uncertain);
    assert!(dure_app::agent_input_is_unconfirmed(
        effect.provider_receipt.as_ref()
    ));
}

#[tokio::test]
async fn attach_recovery_when_provider_idle_closes_ghost_start_and_retries_backend_once() {
    for count in [1, 5] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("idle-start.sqlite")).await;
        queue_deliveries(&store, count, count > 1).await;
        let first = prepare_delivery(&store, false, 1, 200).await;
        abandon_delivery(&store, &first, true, 210).await;
        let page = tail(&store).await;
        assert!(page.active_turn.is_none());
        assert_eq!(diagnostics(&page), ["queued-input-1"]);
        let waiting = &page.queued_inputs.inputs;
        assert_eq!(waiting.len(), if count == 1 { 1 } else { 4 });
        assert!(
            waiting
                .iter()
                .all(|item| item.client_message_id.as_str().ends_with("-queued"))
        );
        if count > 1 {
            assert!(
                waiting
                    .iter()
                    .all(|item| item.client_message_id.as_str() != "queued-input-1-queued")
            );
        }
        let retry = prepare_delivery(&store, false, 1, 220).await;
        assert_eq!(
            retry
                .input
                .matches(dure_app::POSSIBLE_DUPLICATE_NOTE_V1)
                .count(),
            waiting.len()
        );
        abandon_delivery(&store, &retry, true, 230).await;
        let page = tail(&store).await;
        assert!(page.active_turn.is_none());
        assert!(page.queued_inputs.inputs.is_empty());
        assert_eq!(diagnostics(&page).len(), waiting.len() + 1);
        late_accept(&store, &retry).await;
        assert_eq!(
            tail(&store).await.active_turn.unwrap().turn_id,
            retry.turn_id
        );
    }
}

#[tokio::test]
async fn attach_recovery_when_provider_busy_leaves_running_turn_untouched() {
    for count in [1, 4] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("busy-start.sqlite")).await;
        queue_deliveries(&store, count, false).await;
        let first = prepare_delivery(&store, false, 1, 200).await;
        let before = tail(&store).await;
        abandon_delivery(&store, &first, false, 210).await;
        let page = tail(&store).await;
        assert_eq!(page.active_turn, before.active_turn);
        assert_eq!(page.rows, before.rows);
        assert!(page.queued_inputs.inputs.is_empty());
        late_accept(&store, &first).await;
        assert_eq!(tail(&store).await.active_turn, before.active_turn);
    }
}

async fn start_ahead_of_queue(store: &SqliteDomainStore, generation: u32, at: i64) {
    let turn = runtime_turn_start(
        generation,
        &format!("active-{at}"),
        &format!("start-{at}"),
        at,
    );
    store
        .queue_agent_input(
            &turn,
            None,
            dure_app::AgentQueuedInputRouteV1::First(&AgentNoticeV1::lost_answer()),
        )
        .await
        .unwrap();
    let started = prepare_delivery(store, false, generation, at).await;
    assert_eq!(started.turn_id, turn.turn_id);
}

#[tokio::test]
async fn backend_delivery_given_up_after_second_unanswered_attempt_writes_unconfirmed_row() {
    for (steer, count) in [(true, 1), (true, 4), (false, 1), (false, 4)] {
        for recovery in [false, true] {
            let root = TempDir::new().unwrap();
            let store = provision(&root.path().join("give-up.sqlite")).await;
            if steer {
                store
                    .record_agent_turn_intent(&start_turn(), None)
                    .await
                    .unwrap();
            }
            queue_deliveries(&store, count, false).await;
            let first = prepare_delivery(&store, steer, 1, 200).await;
            let code = if steer {
                dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE
            } else {
                dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            };
            store
                .complete_agent_turn_effect(&failed_input(&first, code, 210))
                .await
                .unwrap();
            let generation = if steer {
                replace_runtime(&store, 1, 2, 220).await;
                start_ahead_of_queue(&store, 2, 230).await;
                2
            } else {
                1
            };
            let retry = prepare_delivery(&store, steer, generation, 240).await;
            assert_eq!(
                retry
                    .input
                    .matches(dure_app::POSSIBLE_DUPLICATE_NOTE_V1)
                    .count(),
                count
            );
            if recovery {
                abandon_delivery(&store, &retry, !steer, 250).await;
            } else {
                for _ in 0..2 {
                    store
                        .complete_agent_turn_effect(&failed_input(&retry, code, 250))
                        .await
                        .unwrap();
                }
            }
            let page = tail(&store).await;
            assert!(page.queued_inputs.inputs.is_empty());
            let lines = diagnostics(&page);
            let ids: Vec<_> = (1..=count)
                .map(|i| AgentClientMessageIdV1::new(format!("queued-input-{i}-queued")).unwrap())
                .collect();
            for id in &ids {
                let effect = store
                    .agent_input_effect(&retry.interaction_session_id, id)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    effect.provider_receipt,
                    Some(json!({"errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE}))
                );
                assert_eq!(
                    lines.iter().filter(|&&line| line == id.as_str()).count(),
                    1,
                    "{lines:?}"
                );
            }
            late_accept(&store, &retry).await;
            let page = tail(&store).await;
            for id in &ids {
                assert!(page.rows.iter().any(|row| row.item.client_message_id.as_ref() == Some(id) &&
                    matches!(&row.item.body, AgentTimelineItemBodyV1::ProviderEvidence { namespace, kind, .. }
                        if namespace == "dure.delivery" && kind == "confirmed")), "{id}");
            }
        }
    }
}

#[tokio::test]
async fn refused_steer_retries_in_same_turn_with_increasing_pauses_and_lets_later_messages_pass() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("pause.sqlite")).await;
    let session = interaction_binding().interaction_session_id;
    let rt = runtime(1);
    let turn = start_turn();
    store.record_agent_turn_intent(&turn, None).await.unwrap();
    let mut long = queued_input(9);
    long.client_message_id = AgentClientMessageIdV1::new("x".repeat(154)).unwrap();
    store.enqueue_agent_turn(&long, None).await.unwrap();
    store
        .queue_agent_input(
            &queued_input(1),
            None,
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
    let mut input = prepare_delivery(&store, true, 1, 200).await;
    assert_eq!(input.client_message_id, queued_input(1).client_message_id);
    let mut refused = 201;
    for (step, minutes) in [1, 2, 4, 8, 16, 32, 60, 60].into_iter().enumerate() {
        store
            .complete_agent_turn_effect(&failed_input(&input, "refused", refused))
            .await
            .unwrap();
        let due = refused + minutes * 60_000;
        assert_eq!(
            store
                .next_queued_steer_retry_at_ms(&session, &rt)
                .await
                .unwrap(),
            Some(due)
        );
        if step == 0 {
            let direct = AgentStartTurnIntentV1 {
                turn_id: turn.turn_id.clone(),
                requested_at_ms: refused + 1,
                ..queued_input(2)
            };
            store
                .record_agent_steer_intent_from(&direct, None, None)
                .await
                .unwrap();
            store
                .enqueue_agent_turn(&queued_input(3), None)
                .await
                .unwrap();
            let later = prepare_delivery(&store, true, 1, refused + 2).await;
            assert_eq!(later.client_message_id, queued_input(3).client_message_id);
            store
                .complete_agent_turn_effect(&failed_input(
                    &later,
                    dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE,
                    refused + 3,
                ))
                .await
                .unwrap();
        }
        assert!(
            store
                .claim_queued_agent_steer(&session, &rt, due - 1)
                .await
                .unwrap()
                .is_none()
        );
        input = prepare_delivery(&store, true, 1, due).await;
        assert_eq!(
            input.client_message_id.as_str(),
            format!("queued-input-1{}", "-queued".repeat(step + 1))
        );
        refused = due + 1;
    }
    store
        .complete_agent_turn_effect(&failed_input(&input, "refused", refused))
        .await
        .unwrap();
    store
        .complete_agent_turn_effect(&failed_input(&turn, "ended", refused + 1))
        .await
        .unwrap();
    assert_eq!(
        store
            .next_queued_steer_retry_at_ms(&session, &rt)
            .await
            .unwrap(),
        None
    );
    start_ahead_of_queue(&store, 1, refused + 2).await;
    let next = prepare_delivery(&store, true, 1, refused + 3).await;
    assert_eq!(next.input, input.input);
    store
        .complete_agent_turn_effect(&failed_input(&next, "refused", refused + 4))
        .await
        .unwrap();
    assert_eq!(
        store
            .next_queued_steer_retry_at_ms(&session, &rt)
            .await
            .unwrap(),
        Some(refused + 4 + 60_000)
    );
    assert!(
        store
            .claim_queued_agent_steer(&session, &rt, refused + 5)
            .await
            .unwrap()
            .is_none()
    );
    replace_runtime(&store, 1, 2, refused + 6).await;
    start_ahead_of_queue(&store, 2, refused + 7).await;
    let next = prepare_delivery(&store, true, 2, refused + 8).await;
    assert!(next.input.contains(&input.input));
    assert!(next.input.contains(&queued_input(3).input));
    assert!(next.input.contains(dure_app::POSSIBLE_DUPLICATE_NOTE_V1));
}

#[tokio::test]
async fn next_queued_steer_retry_at_ms_uses_existing_indexes() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("retry-plan.sqlite")).await;
    let sql = crate::agent_queued_steer::next_retry_sql();
    let plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
        .bind("session")
        .bind("generation")
        .bind("epoch")
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .bind(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
        .bind("turn")
        .bind(false)
        .fetch_all(&store.pool)
        .await
        .unwrap()
        .iter()
        .map(|row| row.get("detail"))
        .collect();
    assert!(
        plan.iter()
            .any(|s| s.contains("SEARCH queued USING INDEX agent_queued_turns_pending")),
        "{plan:?}"
    );
    for (alias, count) in [("failed", 1), ("ancestor", 6)] {
        assert_eq!(
            plan.iter()
                .filter(|s| s.contains(&format!("SEARCH {alias} USING INDEX"))
                    && s.contains("interaction_session_id=? AND client_message_id=?"))
                .count(),
            count,
            "{plan:?}"
        );
    }
    assert!(
        !plan
            .iter()
            .any(|s| s.contains("SCAN") || s.contains("TEMP B-TREE")),
        "{plan:?}"
    );
}

#[tokio::test]
async fn attach_recovery_finds_claims_and_turn_starts_through_existing_indexes() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("claims-plan.sqlite")).await;
    for (sql, index) in [
        (
            crate::agent_timeline::PREPARED_CLAIMS_SQL,
            "sqlite_autoindex_agent_turn_effects_1",
        ),
        (
            crate::agent_timeline::HAS_TURN_STARTED_SQL,
            "agent_timeline_rows_lifecycle",
        ),
    ] {
        let mut query = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .bind("session")
            .bind("epoch")
            .bind("turn");
        if sql.contains("?5") {
            query = query.bind(false).bind(1_i64);
        } else {
            query = query.bind("message");
        }
        let plan: Vec<String> = query
            .fetch_all(&store.pool)
            .await
            .unwrap()
            .iter()
            .map(|row| row.get("detail"))
            .collect();
        assert!(
            plan.iter()
                .any(|s| s.contains("SEARCH") && s.contains(index)),
            "{plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(|s| s.contains("SCAN") || s.contains("TEMP B-TREE")),
            "{plan:?}"
        );
    }
}

#[tokio::test]
async fn oversized_single_backend_start_settles_unconfirmed_instead_of_failing_recovery() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("oversized-single-start.sqlite")).await;
    let binding = interaction_binding();
    let session = &binding.interaction_session_id;
    let rt1 = binding.runtime.clone();

    // 154 bytes: valid domain ID (<= 160), but cannot take a "-queued" suffix (+7 = 161).
    let long_id = AgentClientMessageIdV1::new(format!("long-{}", "a".repeat(149))).unwrap();
    assert_eq!(long_id.as_str().len(), 154);

    // Case 1: live unanswered single Backend start settles visibly as unconfirmed.
    let intent1 = AgentStartTurnIntentV1 {
        interaction_session_id: session.clone(),
        runtime: rt1.clone(),
        turn_id: AgentTurnIdV1::new("turn-long-live").unwrap(),
        client_message_id: long_id.clone(),
        input: "oversized live backend start".into(),
        requested_at_ms: 100,
        schema_version: 1,
    };
    store
        .queue_agent_input(
            &intent1,
            None,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        )
        .await
        .unwrap();
    let started = store
        .prepare_queued_agent_turn(session, &rt1, 105)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(started.intent.client_message_id, long_id);
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: session.clone(),
            runtime: rt1.clone(),
            client_message_id: long_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            })),
            updated_at_ms: 110,
        })
        .await
        .unwrap();
    let page = tail(&store).await;
    assert!(page.queued_inputs.inputs.is_empty());
    let effect = store
        .agent_input_effect(session, &long_id)
        .await
        .unwrap()
        .unwrap();
    assert!(dure_app::agent_input_is_unconfirmed(
        effect.provider_receipt.as_ref()
    ));
    assert!(page.rows.iter().any(|row| {
        row.item.client_message_id.as_ref() == Some(&long_id)
            && matches!(
                &row.item.body,
                AgentTimelineItemBodyV1::Error { code, .. }
                    if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            )
    }));

    // Case 2: abandoned prepared 154-byte single Backend start settles cleanly on idle attach
    // without failing recovery.
    let long_id2 = AgentClientMessageIdV1::new(format!("long-{}", "b".repeat(149))).unwrap();
    assert_eq!(long_id2.as_str().len(), 154);
    let intent2 = AgentStartTurnIntentV1 {
        interaction_session_id: session.clone(),
        runtime: rt1.clone(),
        turn_id: AgentTurnIdV1::new("turn-long-recover").unwrap(),
        client_message_id: long_id2.clone(),
        input: "oversized abandoned backend start".into(),
        requested_at_ms: 120,
        schema_version: 1,
    };
    store
        .queue_agent_input(
            &intent2,
            None,
            dure_app::AgentQueuedInputRouteV1::Backend(None),
        )
        .await
        .unwrap();
    store
        .prepare_queued_agent_turn(session, &rt1, 125)
        .await
        .unwrap()
        .unwrap();
    // Mark as prepared by a previous backend process.
    sqlx::query(
        "UPDATE agent_turn_effects SET provider_receipt_json = json_set(provider_receipt_json, '$.owner', -1) \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(long_id2.as_str())
    .execute(&store.pool)
    .await
    .unwrap();

    store
        .recover_agent_turn_effects_with_idle(&binding, 130, false, true)
        .await
        .unwrap();

    let page = tail(&store).await;
    assert!(page.active_turn.is_none());
    assert!(page.queued_inputs.inputs.is_empty());
    let effect2 = store
        .agent_input_effect(session, &long_id2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect2.state, AgentTurnEffectStateV1::Uncertain);
    assert!(dure_app::agent_input_is_unconfirmed(
        effect2.provider_receipt.as_ref()
    ));
    assert!(page.rows.iter().any(|row| {
        row.item.client_message_id.as_ref() == Some(&long_id2)
            && matches!(
                &row.item.body,
                AgentTimelineItemBodyV1::Error { code, .. }
                    if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            )
    }));
}
