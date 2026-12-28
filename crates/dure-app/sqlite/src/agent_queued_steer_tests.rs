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
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::agent_queued_steer::Waiting::Any.next()
    )))
    .bind(interaction_binding().interaction_session_id.as_str())
    .fetch_all(&store.pool)
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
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

    for waiting in [
        crate::agent_queued_steer::Waiting::Person,
        crate::agent_queued_steer::Waiting::Sent,
    ] {
        let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {}",
            waiting.next()
        )))
        .bind(interaction_binding().interaction_session_id.as_str())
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
/// ID still does: the others' words stay with it.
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
                .withdraw_held_agent_input(session, &message.client_message_id)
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

/// The notice of a cut turn that waits goes on with other words once the
/// sender of one of its messages deleted that message (#5005). While its
/// first message is left it is the same input in the same place, and no row
/// of the conversation changes. Once the first is gone it takes the second ID
/// of the next, in the place the notice had, ahead of what was queued behind
/// it, and the ID it had is left withdrawn. Nothing changes where it holds
/// other words than were read, where input is kept under the new ID, and
/// once a turn has it.
#[tokio::test]
async fn the_notice_of_a_cut_that_waits_takes_other_words_in_its_place() {
    let message = queued_input(1);
    let (first, next, last) = (message.input.as_str(), "and one more", "and a last one");
    let again =
        |of: &str| AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(of)).unwrap();
    let notice = |messages: &[&str]| dure_app::cut_notice_with_messages(messages);
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("reworded-notice.sqlite")).await;
    let session = &message.interaction_session_id;
    let waiting = again(message.client_message_id.as_str());
    let whole = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new(waiting.as_str()).unwrap(),
        client_message_id: waiting.clone(),
        input: notice(&[first, next, last]),
        ..message.clone()
    };
    store.enqueue_agent_turn(&whole, None).await.unwrap();
    let behind = queued_input(2);
    store.enqueue_agent_turn(&behind, None).await.unwrap();
    let waits = async || {
        let mut waits = Vec::new();
        for input in tail(&store).await.queued_inputs.inputs {
            let kept = store.inspect_agent_input(session, &input.client_message_id);
            let kept = kept.await.unwrap().unwrap();
            waits.push((
                input.client_message_id.to_string(),
                kept.intent().input.clone(),
            ));
        }
        waits
    };
    let behind = (behind.client_message_id.to_string(), behind.input.clone());
    let rows = tail(&store).await.rows;

    // Other words than it holds were read: it stays as it is.
    let shorter = notice(&[first, last]);
    let reworded = store
        .reword_waiting_agent_input(session, &waiting, &shorter, (&waiting, first), 130)
        .await;
    assert!(!reworded.unwrap());
    assert_eq!(
        waits().await,
        [(waiting.to_string(), whole.input.clone()), behind.clone()]
    );

    // The second message is deleted: the same input, with the others.
    let reworded = store
        .reword_waiting_agent_input(
            session,
            &waiting,
            &whole.input,
            (&waiting, shorter.as_str()),
            130,
        )
        .await;
    assert!(reworded.unwrap());
    assert_eq!(
        waits().await,
        [(waiting.to_string(), shorter.clone()), behind.clone()]
    );
    assert_eq!(tail(&store).await.rows, rows, "no row changes");

    // Input is kept under the ID it would take: it stays as it is.
    let kept = AgentClientMessageIdV1::new(behind.0.as_str()).unwrap();
    let reworded = store
        .reword_waiting_agent_input(session, &waiting, &shorter, (&kept, last), 135)
        .await;
    assert!(!reworded.unwrap());
    assert_eq!(
        waits().await,
        [(waiting.to_string(), shorter.clone()), behind.clone()]
    );

    // The first is deleted: the last alone, under its own second ID, in the
    // notice's place.
    let moved = again("joined-message");
    let alone = notice(&[last]);
    let reworded = store
        .reword_waiting_agent_input(session, &waiting, &shorter, (&moved, alone.as_str()), 140)
        .await;
    assert!(reworded.unwrap());
    assert_eq!(
        waits().await,
        [(moved.to_string(), alone.clone()), behind.clone()]
    );
    let old = store.inspect_agent_input(session, &waiting).await.unwrap();
    assert!(matches!(
        old,
        Some(AgentInputReceiptV1::Queued { receipt })
            if receipt.state == AgentQueuedTurnStateV1::Canceled
    ));

    // A provider is being given it: past changing.
    let held = store
        .prepare_queued_agent_turn_with_admission(session, &message.runtime, 150, true, None)
        .await;
    held.unwrap().expect("the provider is given the notice");
    let reworded = store
        .reword_waiting_agent_input(session, &moved, &alone, (&moved, first), 151)
        .await;
    assert!(!reworded.unwrap());
    let kept = store.inspect_agent_input(session, &moved).await.unwrap();
    assert_eq!(kept.unwrap().intent().input, alone);
}
