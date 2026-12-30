//! A message its provider's process ended without reading waits again, in
//! the transaction that replaces the runtime (#3633).

use super::*;
use dure_app::{AgentQueuedTurnStateV1, AgentQueuedTurnStore};

#[path = "agent_deleted_message_tests.rs"]
mod deleted;
#[path = "agent_unread_notice_tests.rs"]
mod notices;

fn session() -> AgentInteractionSessionIdV1 {
    interaction_binding().interaction_session_id
}

fn id(message: &str) -> AgentClientMessageIdV1 {
    AgentClientMessageIdV1::new(message).unwrap()
}

/// Input queued behind the message.
fn later() -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("turn-later").unwrap(),
        client_message_id: id("client-message-later"),
        input: "and then the docs".into(),
        ..start_turn()
    }
}

/// The provider on runtime `generation` acknowledges `message`.
async fn acknowledge(store: &SqliteDomainStore, generation: u32, message: &str) {
    let receipt = json!({ "accepted": true });
    settle(
        store,
        generation,
        message,
        AgentTurnEffectStateV1::Accepted,
        receipt,
    )
    .await;
}

async fn settle(
    store: &SqliteDomainStore,
    generation: u32,
    message: &str,
    state: AgentTurnEffectStateV1,
    receipt: serde_json::Value,
) {
    store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session(),
            runtime: runtime(generation),
            client_message_id: id(message),
            provider_receipt: Some(receipt),
            state,
            updated_at_ms: 115,
        })
        .await
        .unwrap();
}

/// The host of the provider on runtime `generation` records `body` as that
/// runtime's event `sequence`.
async fn host_records(
    store: &SqliteDomainStore,
    generation: u32,
    sequence: i64,
    body: AgentTimelineItemBodyV1,
) {
    host_records_of(store, generation, sequence, None, body).await;
}

/// The same, as a row of the turn (its ID, its message's) `turn` names.
async fn host_records_of(
    store: &SqliteDomainStore,
    generation: u32,
    sequence: i64,
    turn: Option<(&str, &str)>,
    body: AgentTimelineItemBodyV1,
) {
    let mut event = provider_event(
        sequence,
        vec![AgentTimelineMutationV1::Append {
            item: AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new(format!("host-{generation}-{sequence}"))
                    .unwrap(),
                turn_id: turn.map(|(turn, _)| AgentTurnIdV1::new(turn).unwrap()),
                client_message_id: turn.map(|(_, message)| id(message)),
                provider_message_id: None,
                body,
                created_at_ms: 120 + sequence,
            },
        }],
    );
    event.event.runtime = runtime(generation);
    event.source_fingerprint = format!("host-{generation}-{sequence}");
    store.apply_agent_provider_event(&event).await.unwrap();
}

/// What the host says when the provider's process ended: `detail` is its
/// exit status, or the reason Dure ended the session itself.
fn exited(detail: &str) -> AgentTimelineItemBodyV1 {
    AgentTimelineItemBodyV1::Lifecycle {
        state: AgentTimelineLifecycleStateV1::SessionExited,
        detail: Some(detail.into()),
    }
}

const KILLED: &str = r#"{"code":null,"signal":"SIGKILL"}"#;

/// The provider on runtime `generation` is up: its session start, which
/// every structured provider records once it is, is that runtime's event
/// `sequence`.
async fn provider_is_up(store: &SqliteDomainStore, generation: u32, sequence: i64) {
    let mut event = provider_event(
        sequence,
        vec![AgentTimelineMutationV1::StartSession {
            item: AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new(format!("session-ready-{generation}")).unwrap(),
                turn_id: None,
                client_message_id: None,
                provider_message_id: None,
                body: AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::SessionReady,
                    detail: None,
                },
                created_at_ms: 120 + sequence,
            },
        }],
    );
    event.event.runtime = runtime(generation);
    event.source_fingerprint = format!("session-ready-{generation}");
    store.apply_agent_provider_event(&event).await.unwrap();
}

/// The input that waits in the conversation's queue, in its order.
async fn waiting(store: &SqliteDomainStore) -> Vec<String> {
    tail(store)
        .await
        .queued_inputs
        .inputs
        .into_iter()
        .map(|input| input.client_message_id.to_string())
        .collect()
}

#[tokio::test]
async fn a_late_refused_steer_does_not_count_as_work_on_the_unread_prompt() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unread-refusal.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    let steer = AgentStartTurnIntentV1 {
        client_message_id: id("refused"),
        input: "and run clippy".into(),
        ..start_turn()
    };
    store.record_agent_steer_intent(&steer, None).await.unwrap();
    store
        .complete_agent_turn_effect_with_admission(
            &dure_app::AgentCompleteTurnEffectV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: session(),
                runtime: runtime(1),
                client_message_id: steer.client_message_id,
                state: AgentTurnEffectStateV1::Failed,
                provider_receipt: Some(json!({"errorCode":"refused"})),
                updated_at_ms: 120,
            },
            Some(dure_app::AgentTurnAdmission {
                retry: false,
                rows: vec![AgentTimelineItemBodyV1::Error {
                    code: "agent_conversation_provider_failed".into(),
                    message: "refused".into(),
                }],
            }),
        )
        .await
        .unwrap();
    host_records(&store, 1, 1, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(waiting(&store).await, ["client-message-1-queued"]);
}

/// The frozen provider had taken the person's message and was killed. The
/// replacement closes its turn and queues the message again in one write,
/// ahead of the input queued behind it. Asked again, the replacement queues
/// nothing more, and neither does a second one that finds the message still
/// waiting, as after a launch that failed. The next runtime's first turn
/// begins with the message, and when that provider ends on it too, it is not
/// given a third time.
#[tokio::test]
async fn a_message_its_provider_never_read_waits_again_ahead_of_input_queued_behind_it() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unread.sqlite")).await;
    let message = start_turn();
    let agent = tail(&store).await.binding.agent_id;
    let taken = async |of: &str| store.agent_input_taken(&agent, &id(of)).await.unwrap();
    assert_eq!(taken("client-message-1").await, None);
    store
        .record_agent_turn_intent(&message, None)
        .await
        .unwrap();
    assert_eq!(taken("client-message-1").await, Some(false));
    acknowledge(&store, 1, "client-message-1").await;
    assert_eq!(taken("client-message-1").await, Some(true));
    host_records(&store, 1, 1, exited(KILLED)).await;
    store.enqueue_agent_turn(&later(), None).await.unwrap();
    assert_eq!(taken("client-message-later").await, Some(false));

    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();

    assert_eq!(
        waiting(&store).await,
        ["client-message-1-queued", "client-message-later"]
    );
    // Its provider took it once, but it waits again.
    assert_eq!(taken("client-message-1").await, Some(false));
    let replaced = tail(&store).await;
    assert!(replaced.active_turn.is_none());
    let newest: Vec<_> = replaced.rows.iter().rev().take(2).collect();
    assert_eq!(
        newest[0].item.client_message_id,
        Some(id("client-message-1-queued"))
    );
    assert_eq!(
        newest[0].item.body,
        AgentTimelineItemBodyV1::QueuedInput {
            state: AgentQueuedTurnStateV1::Queued
        }
    );
    assert_eq!(
        newest[1].item.client_message_id,
        Some(message.client_message_id.clone())
    );
    assert_eq!(
        newest[1].item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("runtime_replaced".into()),
        }
    );

    // The same replacement asked again, as after a lost answer.
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(tail(&store).await.final_cursor, replaced.final_cursor);
    assert_eq!(
        waiting(&store).await,
        ["client-message-1-queued", "client-message-later"]
    );

    // A second Resume, after a launch that failed: the message still waits.
    store
        .replace_agent_interaction_runtime(&replacement(2, 3, 2, 165))
        .await
        .unwrap();
    assert_eq!(
        waiting(&store).await,
        ["client-message-1-queued", "client-message-later"]
    );

    provider_is_up(&store, 3, 1).await;
    let again = store
        .prepare_queued_agent_turn(&session(), &runtime(3), 170)
        .await
        .unwrap()
        .expect("the new runtime starts the message");
    assert_eq!(
        again.intent.client_message_id,
        id("client-message-1-queued")
    );
    assert_eq!(again.intent.input, message.input);
    assert_eq!(again.intent.runtime, runtime(3));
    assert_eq!(waiting(&store).await, ["client-message-later"]);

    // That provider is killed on the message too.
    acknowledge(&store, 3, "client-message-1-queued").await;
    assert_eq!(taken("client-message-1").await, Some(true));
    host_records(&store, 3, 2, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(3, 4, 3, 180))
        .await
        .unwrap();
    assert_eq!(waiting(&store).await, ["client-message-later"]);
    assert_eq!(
        store
            .inspect_agent_input(&session(), &id("client-message-1-queued-queued"))
            .await
            .unwrap(),
        None
    );
}

/// The sender of a message deleted it while the turn held it, and the turn's
/// provider was killed before reading anything (#4937). The delete left the
/// message withdrawn under its second ID, with its edit, so the replacement
/// queues the turn's other messages again without it, also where it began
/// the turn: the next message stands in its place. Nothing in the timeline
/// says that it was ever queued. What waits under a second ID is left as it
/// is: taking that back is the queue's own withdrawal.
#[tokio::test]
async fn a_message_deleted_while_its_turn_held_it_does_not_wait_again() {
    for (deleted, stands, again) in [
        (
            "client-message-1",
            "client-message-steered",
            vec!["client-message-steered-queued", "client-message-later"],
        ),
        (
            "client-message-steered",
            "client-message-1",
            vec![
                "client-message-1-queued",
                "client-message-1-edited-1-queued",
                "client-message-later",
            ],
        ),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("unread-deleted.sqlite")).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        for (steered, input, at) in [
            ("client-message-steered", "and run clippy", 112),
            ("client-message-1-edited-1", "run the tests and fmt", 113),
        ] {
            let steer = AgentStartTurnIntentV1 {
                client_message_id: id(steered),
                input: input.into(),
                requested_at_ms: at,
                ..start_turn()
            };
            store.record_agent_steer_intent(&steer, None).await.unwrap();
            acknowledge(&store, 1, steered).await;
        }
        acknowledge(&store, 1, "client-message-1").await;
        let before = tail(&store).await;

        // Asked twice, as by a delete and the route that reads it.
        for _ in 0..2 {
            store
                .withdraw_held_agent_input(&session(), &id(deleted), 130)
                .await
                .unwrap();
        }
        let withdrawn = store
            .inspect_agent_input(&session(), &id(&format!("{deleted}-queued")))
            .await
            .unwrap();
        assert!(
            matches!(&withdrawn, Some(dure_app::AgentInputReceiptV1::Queued { receipt })
                if receipt.state == AgentQueuedTurnStateV1::Canceled),
            "{withdrawn:?}"
        );
        assert_eq!(tail(&store).await, before, "the queue alone says so");

        host_records(&store, 1, 1, exited(KILLED)).await;
        store.enqueue_agent_turn(&later(), None).await.unwrap();
        store
            .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
            .await
            .unwrap();
        assert_eq!(waiting(&store).await, again, "{deleted}");

        store
            .withdraw_held_agent_input(&session(), &id(stands), 165)
            .await
            .unwrap();
        assert_eq!(waiting(&store).await, again, "{stands} still waits");
        provider_is_up(&store, 2, 1).await;
        let first = store
            .prepare_queued_agent_turn(&session(), &runtime(2), 170)
            .await
            .unwrap()
            .expect("the new runtime starts the first message that is left");
        assert_eq!(first.intent.client_message_id, id(again[0]));
    }
}

const STEERED: &str = "and run clippy";
const EDITED: &str = "run the tests and fmt";
const LAST: &str = "and push";

/// Dure only lost the provider of a turn that held three messages, the one
/// that began it, one steered into it and an edit of the first: no exit
/// status says that they went unread, so the store queues none again. The
/// control plane gives them in one notice, under the second ID of the first,
/// which waits here ahead of other input: the notice as the queue keeps it,
/// and that input.
/// `deleted_before` is deleted while the turn still holds the messages, and
/// with `turn_runs` a turn of the new runtime runs when the notice is queued.
/// With `last` the turn held a fourth message, steered in after the others.
async fn notice_of_a_cut_waits(
    store: &SqliteDomainStore,
    deleted_before: Option<&str>,
    turn_runs: bool,
    last: bool,
) -> (AgentStartTurnIntentV1, AgentStartTurnIntentV1) {
    let first = start_turn();
    store.record_agent_turn_intent(&first, None).await.unwrap();
    let mut steered = vec![
        ("client-message-steered", STEERED, 112),
        ("client-message-1-edited-1", EDITED, 113),
    ];
    steered.extend(last.then_some(("client-message-last", LAST, 114)));
    for (message, input, at) in steered {
        let steer = AgentStartTurnIntentV1 {
            client_message_id: id(message),
            input: input.into(),
            requested_at_ms: at,
            ..start_turn()
        };
        store.record_agent_steer_intent(&steer, None).await.unwrap();
        acknowledge(store, 1, message).await;
    }
    acknowledge(store, 1, "client-message-1").await;
    if let Some(message) = deleted_before {
        let (session, message) = (session(), id(message));
        let changed = store.withdraw_held_agent_input(&session, &message, 130);
        assert!(!changed.await.unwrap(), "no notice waits yet");
    }
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert!(
        waiting(store).await.is_empty(),
        "nothing says they went unread"
    );
    provider_is_up(store, 2, 1).await;
    if turn_runs {
        let next = AgentStartTurnIntentV1 {
            turn_id: AgentTurnIdV1::new("turn-next").unwrap(),
            client_message_id: id("client-message-next"),
            input: "a result came in".into(),
            runtime: runtime(2),
            requested_at_ms: 162,
            ..start_turn()
        };
        store.record_agent_turn_intent(&next, None).await.unwrap();
    }
    let mut messages = vec![first.input.as_str(), STEERED, EDITED];
    messages.extend(last.then_some(LAST));
    let whole = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("client-message-1-queued").unwrap(),
        client_message_id: id("client-message-1-queued"),
        input: dure_app::cut_notice_with_messages(&messages),
        runtime: runtime(2),
        requested_at_ms: 165,
        ..start_turn()
    };
    let whole = store.enqueue_agent_turn(&whole, None).await.unwrap().intent;
    let behind = AgentStartTurnIntentV1 {
        runtime: runtime(2),
        requested_at_ms: 166,
        ..later()
    };
    store.enqueue_agent_turn(&behind, None).await.unwrap();
    (whole, behind)
}

/// The input that waits in the conversation's queue, in its order: each
/// one's ID and its words.
async fn waiting_words(store: &SqliteDomainStore) -> Vec<(String, String)> {
    let session = session();
    let mut waits = Vec::new();
    for input in tail(store).await.queued_inputs.inputs {
        let kept = store.inspect_agent_input(&session, &input.client_message_id);
        let kept = kept.await.unwrap().unwrap();
        waits.push((
            input.client_message_id.to_string(),
            kept.intent().input.clone(),
        ));
    }
    waits
}

/// The ID and the words of `input`, as [`waiting_words`] gives them.
fn words(input: &AgentStartTurnIntentV1) -> (String, String) {
    (input.client_message_id.to_string(), input.input.clone())
}

/// The notice of a cut turn still waits when the sender of one of its
/// messages deletes that message (#5005). The delete takes the message out
/// of the notice: the same input in the same place while its first message
/// is left, with no row that says so, and the input of the next one's second
/// ID in that place once the first is gone, which leaves the ID it had
/// withdrawn. A message's edit leaves with it. Where none is left the notice
/// is withdrawn. Asked again, nothing changes. Where input is kept under the
/// ID the notice would take, the notice cannot go on and is withdrawn
/// (#5068).
#[tokio::test]
async fn the_notice_of_a_cut_that_waits_goes_on_without_a_message_deleted_since() {
    let first = start_turn().input;
    let notice = |messages: &[&str]| dure_app::cut_notice_with_messages(messages);
    let session = session();
    for (deleted, left) in [
        (
            vec!["client-message-steered"],
            Some(("client-message-1-queued", vec![first.as_str(), EDITED])),
        ),
        (
            vec!["client-message-1"],
            Some(("client-message-steered-queued", vec![STEERED])),
        ),
        (vec!["client-message-steered", "client-message-1"], None),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("waiting-notice.sqlite")).await;
        let (whole, behind) = notice_of_a_cut_waits(&store, None, false, false).await;
        let rows = tail(&store).await.rows;

        for (nth, message) in deleted.iter().enumerate() {
            let (message, at) = (id(message), 170 + nth as i64);
            let changed = store.withdraw_held_agent_input(&session, &message, at);
            assert!(changed.await.unwrap(), "{message}");
            let again = store.withdraw_held_agent_input(&session, &message, at + 10);
            assert!(!again.await.unwrap(), "{message}, asked again");
        }
        let expected: Vec<_> = left
            .iter()
            .map(|(id, messages)| (id.to_string(), notice(messages)))
            .chain([words(&behind)])
            .collect();
        assert_eq!(waiting_words(&store).await, expected, "{deleted:?}");
        let moved = left
            .as_ref()
            .is_none_or(|(id, _)| *id != "client-message-1-queued");
        let old = store.inspect_agent_input(&session, &whole.client_message_id);
        let old = old.await.unwrap();
        assert_eq!(
            matches!(&old, Some(dure_app::AgentInputReceiptV1::Queued { receipt })
                if receipt.state == AgentQueuedTurnStateV1::Canceled),
            moved,
            "{deleted:?}: {old:?}"
        );
        if !moved {
            assert_eq!(tail(&store).await.rows, rows, "the same input: no row");
        }
    }

    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("waiting-notice-kept.sqlite")).await;
    let (whole, behind) = notice_of_a_cut_waits(&store, None, false, false).await;
    let kept = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("client-message-steered-queued").unwrap(),
        client_message_id: id("client-message-steered-queued"),
        input: STEERED.into(),
        runtime: runtime(2),
        requested_at_ms: 167,
        ..start_turn()
    };
    // A prior backend could leave this copy after the original was
    // accepted. Preserve that database shape for the collision check.
    assert!(store.enqueue_agent_turn(&kept, None).await.is_err());
    let mut tx = store.pool.begin().await.unwrap();
    let binding = crate::agent_timeline::required_binding(&mut tx, &session)
        .await
        .unwrap();
    crate::agent_queue::record_state_on(
        &mut tx,
        &binding,
        &kept,
        AgentQueuedTurnStateV1::Queued,
        kept.requested_at_ms,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let message = id("client-message-1");
    let changed = store.withdraw_held_agent_input(&session, &message, 170);
    assert!(changed.await.unwrap());
    assert_eq!(waiting_words(&store).await, [words(&behind), words(&kept)]);
    let old = store.inspect_agent_input(&session, &whole.client_message_id);
    let old = old.await.unwrap();
    assert!(
        matches!(&old, Some(dure_app::AgentInputReceiptV1::Queued { receipt })
            if receipt.state == AgentQueuedTurnStateV1::Canceled),
        "{old:?}"
    );
    // What waits under the steered message's second ID says what became of
    // that message.
    assert!(not_confirmed(&store).await.is_empty());
}

/// A notice its provider is being given is past changing, as input a turn
/// took is. A message deleted then leaves the notice once it waits again
/// (#5005): when a cloud thread that is busy gives the start back, and when
/// a running turn's provider refuses the notice as a steer, which leaves it
/// waiting under a second ID of its own. The first message's second ID is
/// the notice's, so the delete leaves the notice withdrawn under its own,
/// and given back it goes on under the next message's.
#[tokio::test]
async fn a_message_deleted_while_a_provider_was_given_the_notice_leaves_it_once_it_waits_again() {
    let first = start_turn().input;
    let session = session();
    for (busy, deleted, left) in [
        (true, "client-message-steered", vec![first.as_str(), EDITED]),
        (
            false,
            "client-message-steered",
            vec![first.as_str(), EDITED],
        ),
        (true, "client-message-1", vec![STEERED]),
        (false, "client-message-1", vec![STEERED]),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("given-notice.sqlite")).await;
        let (whole, behind) = notice_of_a_cut_waits(&store, None, !busy, false).await;
        let given = if busy {
            store
                .prepare_queued_agent_turn_with_admission(&session, &runtime(2), 190, true, None)
                .await
        } else {
            store
                .prepare_queued_agent_steer(&session, &runtime(2), 190)
                .await
        };
        let given = given.unwrap().expect("the provider is given the notice");
        assert_eq!(given.intent.client_message_id, whole.client_message_id);

        let message = id(deleted);
        let changed = store.withdraw_held_agent_input(&session, &message, 191);
        assert!(!changed.await.unwrap(), "busy {busy}, {deleted}");
        let kept = store.inspect_agent_input(&session, &whole.client_message_id);
        assert_eq!(kept.await.unwrap().unwrap().intent().input, whole.input);

        let refused = dure_app::AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session.clone(),
            runtime: runtime(2),
            client_message_id: whole.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": if busy { "cloud_thread_busy" } else { "turn_not_running" }
            })),
            updated_at_ms: 195,
        };
        let admission = busy.then(|| dure_app::AgentTurnAdmission {
            retry: true,
            rows: Vec::new(),
        });
        store
            .complete_agent_turn_effect_with_admission(&refused, admission)
            .await
            .unwrap();
        let under = match (deleted == "client-message-1", busy) {
            (true, _) => "client-message-steered-queued",
            (false, true) => "client-message-1-queued",
            (false, false) => "client-message-1-queued-queued",
        };
        let notice = (under.to_string(), dure_app::cut_notice_with_messages(&left));
        // The start keeps its place ahead of what was queued behind it, and
        // the refused steer waits behind that.
        let waits = if busy {
            vec![notice, words(&behind)]
        } else {
            vec![words(&behind), notice]
        };
        assert_eq!(waiting_words(&store).await, waits, "busy {busy}, {deleted}");
    }
}

/// The conversation put the notice together before the sender of one of its
/// messages deleted that message, and queued it after. The write that queues
/// it leaves out what is withdrawn by then (#5005), and answers with the
/// notice as it waits.
#[tokio::test]
async fn a_notice_queued_after_a_message_of_it_was_deleted_waits_without_that_message() {
    let first = start_turn().input;
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("late-notice.sqlite")).await;
    let deleted = Some("client-message-steered");
    let (queued, behind) = notice_of_a_cut_waits(&store, deleted, false, false).await;
    assert_eq!(
        queued.input,
        dure_app::cut_notice_with_messages(&[first.as_str(), EDITED])
    );
    assert_eq!(
        waiting_words(&store).await,
        [words(&queued), words(&behind)]
    );
}

/// A provider that keeps ending writes rows while the notice waits, more
/// than the store reads at once, in a conversation that was as long before
/// the turn. The notice still goes on without a message deleted then: its
/// turn is read where it stands, not from either end of the conversation
/// (#5068).
#[tokio::test]
async fn a_notice_whose_cut_lies_far_back_still_goes_on_without_a_message_deleted_since() {
    let session = session();
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("far-back-notice.sqlite")).await;
    let said = |sequence: i64| AgentTimelineItemBodyV1::Error {
        code: "provider_error".into(),
        message: format!("the provider said so ({sequence})"),
    };
    for sequence in 1..=300 {
        host_records(&store, 1, sequence, said(sequence)).await;
    }
    let (whole, behind) = notice_of_a_cut_waits(&store, None, false, false).await;
    for sequence in 2..=300 {
        host_records(&store, 2, sequence, said(sequence)).await;
    }
    assert_eq!(waiting_words(&store).await, [words(&whole), words(&behind)]);

    let message = id("client-message-steered");
    let changed = store.withdraw_held_agent_input(&session, &message, 500);
    assert!(changed.await.unwrap());
    let first = start_turn().input;
    let notice = (
        whole.client_message_id.to_string(),
        dure_app::cut_notice_with_messages(&[first.as_str(), EDITED]),
    );
    assert_eq!(waiting_words(&store).await, [notice, words(&behind)]);
}

/// What keeps the store from reading the turn that a waiting notice tells
/// of, or from putting the notice together again.
#[derive(Clone, Copy, Debug)]
enum Unreadable {
    /// A row of the turn cannot be parsed.
    Row,
    /// The notice holds words that are no message of the turn.
    Words,
    /// The write that would leave the message out of the notice fails.
    Write,
}

const STEERED_ROW: &str = "interaction_session_id = 'interaction-1' \
     AND client_message_id = 'client-message-steered' AND body_type = 'message'";

/// Leaves the notice of [`notice_of_a_cut_waits`] as `how` names. It
/// returns the row it made unreadable, which [`readable`] puts back.
async fn unreadable(store: &SqliteDomainStore, how: Unreadable) -> Option<String> {
    match how {
        Unreadable::Row => {
            let read = format!("SELECT body_json FROM agent_timeline_rows WHERE {STEERED_ROW}");
            let body: String = sqlx::query_scalar(sqlx::AssertSqlSafe(read))
                .fetch_one(&store.pool)
                .await
                .unwrap();
            let write = format!(
                "UPDATE agent_timeline_rows SET body_json = '{{\"type\":\"message\"}}' \
                 WHERE {STEERED_ROW}"
            );
            sqlx::query(sqlx::AssertSqlSafe(write))
                .execute(&store.pool)
                .await
                .unwrap();
            Some(body)
        }
        Unreadable::Words => {
            let first = start_turn().input;
            let words = [first.as_str(), "and run clippy, please", EDITED];
            sqlx::query(
                "UPDATE agent_queued_turns SET record_json = json_set(record_json, '$.intent.input', ?1) \
                 WHERE client_message_id = 'client-message-1-queued'",
            )
            .bind(dure_app::cut_notice_with_messages(&words))
            .execute(&store.pool)
            .await
            .unwrap();
            None
        }
        Unreadable::Write => {
            sqlx::query(
                "CREATE TRIGGER fail_notice_rewrite BEFORE UPDATE OF record_json ON agent_queued_turns \
                 WHEN json_extract(NEW.record_json, '$.state') = 'queued' \
                 BEGIN SELECT RAISE(ABORT, 'fixture: the notice cannot be written'); END",
            )
            .execute(&store.pool)
            .await
            .unwrap();
            None
        }
    }
}

/// Puts back the row that [`unreadable`] returned.
async fn readable(store: &SqliteDomainStore, row: Option<String>) {
    let Some(body) = row else { return };
    let write = format!("UPDATE agent_timeline_rows SET body_json = ?1 WHERE {STEERED_ROW}");
    sqlx::query(sqlx::AssertSqlSafe(write))
        .bind(body)
        .execute(&store.pool)
        .await
        .unwrap();
}

/// The messages whose record says that nobody knows whether the agent has
/// them, among those of [`notice_of_a_cut_waits`].
async fn not_confirmed(store: &SqliteDomainStore) -> Vec<&'static str> {
    let session = session();
    let mut unconfirmed = Vec::new();
    for message in [
        "client-message-1",
        "client-message-steered",
        "client-message-1-edited-1",
    ] {
        let message_id = id(message);
        let effect = store.agent_input_effect(&session, &message_id);
        let effect = effect.await.unwrap().unwrap();
        let says = dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref());
        assert_eq!(
            says,
            effect.state == AgentTurnEffectStateV1::Uncertain,
            "{message}: {effect:?}"
        );
        if says {
            unconfirmed.push(message);
        }
    }
    unconfirmed
}

/// The messages under which the conversation says that their delivery could
/// not be confirmed, in the order of those rows.
async fn said_not_confirmed(store: &SqliteDomainStore) -> Vec<String> {
    let rows = tail(store).await.rows.into_iter();
    rows.filter_map(|row| match row.item.body {
        AgentTimelineItemBodyV1::Error { code, .. }
            if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
        {
            row.item.client_message_id.map(|id| id.to_string())
        }
        _ => None,
    })
    .collect()
}

/// Where the turn of a waiting notice cannot be read again, or the notice
/// cannot be put together again, a message deleted then cannot be taken out
/// of it (#5068). The notice is withdrawn, so the agent is not given the
/// deleted words, and each message that is left reads as one of which nobody
/// knows whether the agent has it: its sender decides whether to send it
/// again. The first message reads so too, for nobody took it back. Asked
/// again, nothing changes.
#[tokio::test]
async fn a_notice_whose_turn_cannot_be_read_is_withdrawn_once_a_message_of_it_is_deleted() {
    let session = session();
    let agent = interaction_binding().agent_id;
    for how in [Unreadable::Row, Unreadable::Words, Unreadable::Write] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("unreadable-notice.sqlite")).await;
        let (whole, behind) = notice_of_a_cut_waits(&store, None, false, false).await;
        let row = unreadable(&store, how).await;

        let message = id("client-message-steered");
        let changed = store.withdraw_held_agent_input(&session, &message, 170);
        assert!(changed.await.unwrap(), "{how:?}");
        let again = store.withdraw_held_agent_input(&session, &message, 180);
        assert!(!again.await.unwrap(), "{how:?}, asked again");
        readable(&store, row).await;

        assert_eq!(waiting_words(&store).await, [words(&behind)], "{how:?}");
        let old = store.inspect_agent_input(&session, &whole.client_message_id);
        let old = old.await.unwrap();
        assert!(old.is_none(), "{how:?}: {old:?}");
        let left = ["client-message-1", "client-message-1-edited-1"];
        assert_eq!(not_confirmed(&store).await, left, "{how:?}");
        assert_eq!(said_not_confirmed(&store).await, left, "{how:?}");
        // Work reads the first message by these: not taken, and not taken
        // back. The deleted one is taken back.
        let first = id("client-message-1");
        let taken = store.agent_input_taken(&agent, &first);
        assert_eq!(taken.await.unwrap(), Some(false), "{how:?}");
        let withdrawn = store.agent_input_withdrawn(&agent, &first);
        assert!(!withdrawn.await.unwrap(), "{how:?}");
        let withdrawn = store.agent_input_withdrawn(&agent, &message);
        assert!(withdrawn.await.unwrap(), "{how:?}");
    }
}

/// The same where the deleted message is the notice's first, whose edit
/// leaves with it: the record under its second ID stays withdrawn, which is
/// true of it, and the message that is left reads as not confirmed.
#[tokio::test]
async fn a_notice_that_cannot_be_read_is_withdrawn_with_its_first_message_too() {
    let session = session();
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unreadable-first.sqlite")).await;
    let (whole, behind) = notice_of_a_cut_waits(&store, None, false, false).await;
    let row = unreadable(&store, Unreadable::Row).await;

    let message = id("client-message-1");
    let changed = store.withdraw_held_agent_input(&session, &message, 170);
    assert!(changed.await.unwrap());
    readable(&store, row).await;

    assert_eq!(waiting_words(&store).await, [words(&behind)]);
    let old = store.inspect_agent_input(&session, &whole.client_message_id);
    let old = old.await.unwrap();
    assert!(
        matches!(&old, Some(dure_app::AgentInputReceiptV1::Queued { receipt })
            if receipt.state == AgentQueuedTurnStateV1::Canceled),
        "{old:?}"
    );
    assert_eq!(not_confirmed(&store).await, ["client-message-steered"]);
    assert_eq!(said_not_confirmed(&store).await, ["client-message-steered"]);
}

/// The same once the notice comes to wait again after a provider was being
/// given it: its first message was deleted meanwhile, and its turn cannot be
/// read when the cloud thread gives the start back, or the running turn's
/// provider refuses the notice as a steer.
#[tokio::test]
async fn a_notice_given_back_that_cannot_be_read_is_withdrawn() {
    let session = session();
    for busy in [true, false] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("given-unreadable.sqlite")).await;
        let (whole, behind) = notice_of_a_cut_waits(&store, None, !busy, false).await;
        let given = if busy {
            store
                .prepare_queued_agent_turn_with_admission(&session, &runtime(2), 190, true, None)
                .await
        } else {
            store
                .prepare_queued_agent_steer(&session, &runtime(2), 190)
                .await
        };
        given.unwrap().expect("the provider is given the notice");
        let message = id("client-message-1");
        let changed = store.withdraw_held_agent_input(&session, &message, 191);
        assert!(!changed.await.unwrap(), "busy {busy}");
        let row = unreadable(&store, Unreadable::Row).await;

        let refused = dure_app::AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session.clone(),
            runtime: runtime(2),
            client_message_id: whole.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": if busy { "cloud_thread_busy" } else { "turn_not_running" }
            })),
            updated_at_ms: 195,
        };
        let admission = busy.then(|| dure_app::AgentTurnAdmission {
            retry: true,
            rows: Vec::new(),
        });
        store
            .complete_agent_turn_effect_with_admission(&refused, admission)
            .await
            .unwrap();
        readable(&store, row).await;

        assert_eq!(waiting_words(&store).await, [words(&behind)], "busy {busy}");
        let left = ["client-message-steered"];
        assert_eq!(not_confirmed(&store).await, left, "busy {busy}");
        assert_eq!(said_not_confirmed(&store).await, left, "busy {busy}");
    }
}

/// The record of a follow-up in the turn of [`notice_of_a_cut_waits`] which
/// no row shows, in `state`: the steered message's, under another ID.
async fn a_record_no_row_shows(store: &SqliteDomainStore, state: &str) {
    sqlx::query(
        "INSERT INTO agent_turn_effects (interaction_session_id, client_message_id, \
         runtime_generation, provider_epoch, turn_id, intent_json, state, \
         provider_receipt_json, timeline_sequence, updated_at_ms) \
         SELECT interaction_session_id, 'client-message-other', runtime_generation, \
         provider_epoch, turn_id, \
         json_set(intent_json, '$.clientMessageId', 'client-message-other'), ?1, NULL, \
         timeline_sequence, updated_at_ms \
         FROM agent_turn_effects WHERE client_message_id = 'client-message-steered'",
    )
    .bind(state)
    .execute(&store.pool)
    .await
    .unwrap();
}

/// What the store put together stays: a notice that went on without the
/// deleted message is not withdrawn. A follow-up its provider refused is no
/// message of the turn by its record either, so that notice also stays when
/// it is asked again once the turn's rows cannot be read.
#[tokio::test]
async fn a_notice_that_went_on_without_a_deleted_message_is_not_withdrawn() {
    let session = session();
    let first = start_turn().input;
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("settled-notice.sqlite")).await;
    let (whole, behind) = notice_of_a_cut_waits(&store, None, false, false).await;
    a_record_no_row_shows(&store, "failed").await;

    let message = id("client-message-steered");
    let changed = store.withdraw_held_agent_input(&session, &message, 170);
    assert!(changed.await.unwrap());
    let notice = (
        whole.client_message_id.to_string(),
        dure_app::cut_notice_with_messages(&[first.as_str(), EDITED]),
    );
    let waits = [notice, words(&behind)];
    assert_eq!(waiting_words(&store).await, waits);
    assert!(not_confirmed(&store).await.is_empty());

    let row = unreadable(&store, Unreadable::Row).await;
    let again = store.withdraw_held_agent_input(&session, &message, 180);
    assert!(!again.await.unwrap(), "its rows unreadable");
    readable(&store, row).await;
    assert_eq!(waiting_words(&store).await, waits, "its rows unreadable");
    assert!(not_confirmed(&store).await.is_empty());
}

/// Records that name a message which the notice never held do not agree
/// with it once the rows of its turn cannot be read, and it is withdrawn.
/// That holds for a notice that went on without a deleted message before and
/// is asked again: it holds fewer messages than those records leave. It also
/// holds where the message is deleted only then: the notice holds as many
/// messages as the records leave, and among them the words that the record
/// of the deleted message has.
#[tokio::test]
async fn a_notice_its_records_do_not_agree_with_is_withdrawn_once_its_turn_cannot_be_read() {
    let session = session();
    let message = id("client-message-steered");
    for went_on in [true, false] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("disagreeing-notice.sqlite")).await;
        let (_, behind) = notice_of_a_cut_waits(&store, None, false, false).await;
        a_record_no_row_shows(&store, "accepted").await;
        if went_on {
            let changed = store.withdraw_held_agent_input(&session, &message, 170);
            assert!(changed.await.unwrap());
            assert_eq!(waiting_words(&store).await.len(), 2);
        }

        let row = unreadable(&store, Unreadable::Row).await;
        let changed = store.withdraw_held_agent_input(&session, &message, 180);
        assert!(changed.await.unwrap(), "went on {went_on}");
        readable(&store, row).await;

        let waits = waiting_words(&store).await;
        assert_eq!(waits, [words(&behind)], "went on {went_on}");
        let left = ["client-message-1", "client-message-1-edited-1"];
        assert_eq!(not_confirmed(&store).await, left, "went on {went_on}");
    }
}

/// The person sends one of those messages again (#5068): a new message with
/// that message's words. It waits alone behind what waited: queueing it
/// leaves no notice and no copy of a message of that turn in the queue, and
/// the messages that read as not confirmed stay so. That it reaches the
/// agent alone is the control plane's test of the same.
#[tokio::test]
async fn a_message_sent_again_once_its_notice_was_withdrawn_waits_alone() {
    let session = session();
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("sent-again.sqlite")).await;
    let (whole, behind) = notice_of_a_cut_waits(&store, None, false, false).await;
    let row = unreadable(&store, Unreadable::Row).await;
    let message = id("client-message-steered");
    let changed = store.withdraw_held_agent_input(&session, &message, 170);
    assert!(changed.await.unwrap());
    readable(&store, row).await;

    let again = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("turn-sent-again").unwrap(),
        client_message_id: id("client-message-sent-again"),
        input: EDITED.into(),
        runtime: runtime(2),
        requested_at_ms: 200,
        ..start_turn()
    };
    let person = Some(dure_app::AgentInputOriginV1::Person);
    store.enqueue_agent_turn(&again, person).await.unwrap();

    assert_eq!(waiting_words(&store).await, [words(&behind), words(&again)]);
    for copy in [
        whole.client_message_id.as_str(),
        "client-message-1-edited-1-queued",
    ] {
        let copy = id(copy);
        let kept = store.inspect_agent_input(&session, &copy);
        let kept = kept.await.unwrap();
        assert!(kept.is_none(), "{copy}: {kept:?}");
    }
    assert_eq!(
        not_confirmed(&store).await,
        ["client-message-1", "client-message-1-edited-1"]
    );
}

/// The provider on runtime 2 names `message` as its event `sequence`: its
/// own record holds that message.
async fn provider_names(store: &SqliteDomainStore, sequence: i64, message: &str) {
    let mut event = provider_event(
        sequence,
        vec![AgentTimelineMutationV1::AcceptInput {
            client_message_id: id(message),
            accepted_at_ms: 200 + sequence,
        }],
    );
    event.event.runtime = runtime(2);
    event.source_fingerprint = format!("names-{sequence}");
    store.apply_agent_provider_event(&event).await.unwrap();
}

/// A provider that reads the conversation again may name a message that was
/// left so: its own record holds the message, which reads as delivered again
/// and no longer says otherwise. Such a message is not left so a second
/// time, and its provider goes on naming it: the row that says it was
/// confirmed is written once.
#[tokio::test]
async fn a_message_left_unconfirmed_that_its_provider_names_reads_as_delivered_and_stays_so() {
    let session = session();
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("named-again.sqlite")).await;
    notice_of_a_cut_waits(&store, None, false, false).await;
    let row = unreadable(&store, Unreadable::Row).await;
    let message = id("client-message-steered");
    let changed = store.withdraw_held_agent_input(&session, &message, 170);
    assert!(changed.await.unwrap());
    readable(&store, row).await;
    let left = ["client-message-1", "client-message-1-edited-1"];
    assert_eq!(not_confirmed(&store).await, left);

    provider_names(&store, 2, "client-message-1").await;
    assert_eq!(not_confirmed(&store).await, left[1..]);
    assert_eq!(said_not_confirmed(&store).await, left[1..]);

    let binding = interaction_binding();
    let first = id("client-message-1");
    let mut connection = store.pool.acquire().await.unwrap();
    let again = crate::agent_timeline::leave_unconfirmed_on(&mut connection, &binding, &first, 210);
    assert!(!again.await.unwrap());
    drop(connection);
    provider_names(&store, 3, "client-message-1").await;
    assert_eq!(not_confirmed(&store).await, left[1..]);
    assert_eq!(said_not_confirmed(&store).await, left[1..]);
}

/// A notice that went on under the next message's second ID holds the
/// turn's messages from that one on. Where it waited under a second ID of
/// its own, as after a refused steer, nothing leaves the message it went on
/// without withdrawn, and still that is no message of the notice any more:
/// one deleted later leaves the notice too (#5005).
#[tokio::test]
async fn a_notice_that_went_on_under_the_next_message_leaves_out_one_deleted_later() {
    let session = session();
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("moved-notice.sqlite")).await;
    let (whole, behind) = notice_of_a_cut_waits(&store, None, true, true).await;
    let provider = runtime(2);
    let given = store.prepare_queued_agent_steer(&session, &provider, 190);
    let given = given
        .await
        .unwrap()
        .expect("the provider is given the notice");
    assert_eq!(given.intent.client_message_id, whole.client_message_id);
    let refused = dure_app::AgentCompleteTurnEffectV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session.clone(),
        runtime: runtime(2),
        client_message_id: whole.client_message_id.clone(),
        state: AgentTurnEffectStateV1::Failed,
        provider_receipt: Some(json!({ "errorCode": "turn_not_running" })),
        updated_at_ms: 195,
    };
    store
        .complete_agent_turn_effect_with_admission(&refused, None)
        .await
        .unwrap();
    let again = (
        "client-message-1-queued-queued".to_string(),
        whole.input.clone(),
    );
    assert_eq!(waiting_words(&store).await, [words(&behind), again]);

    for (deleted, at, left) in [
        ("client-message-1", 200, vec![STEERED, LAST]),
        ("client-message-last", 205, vec![STEERED]),
    ] {
        let message = id(deleted);
        let changed = store.withdraw_held_agent_input(&session, &message, at);
        assert!(changed.await.unwrap(), "{deleted}");
        let notice = (
            "client-message-steered-queued".to_string(),
            dure_app::cut_notice_with_messages(&left),
        );
        assert_eq!(
            waiting_words(&store).await,
            [words(&behind), notice],
            "{deleted}"
        );
    }
}

/// A turn took the notice, and a message joined that turn. The sender of
/// the notice's first message then deletes it, which leaves the notice
/// withdrawn under its own second ID. That says that its first message is
/// gone, not that the notice is: when the turn's provider is killed before
/// it read anything, what followed the notice is not given without it, as
/// before (#5005).
#[tokio::test]
async fn a_turn_that_took_the_notice_gives_nothing_back_without_it_once_its_first_message_is_deleted()
 {
    let session = session();
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("taken-notice.sqlite")).await;
    let (whole, behind) = notice_of_a_cut_waits(&store, None, false, false).await;
    let accepted = |message: &str, at| dure_app::AgentCompleteTurnEffectV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session.clone(),
        runtime: runtime(2),
        client_message_id: id(message),
        state: AgentTurnEffectStateV1::Accepted,
        provider_receipt: Some(json!({ "accepted": true })),
        updated_at_ms: at,
    };
    let provider = runtime(2);
    let taken = store.prepare_queued_agent_turn(&session, &provider, 190);
    let taken = taken
        .await
        .unwrap()
        .expect("the new runtime starts the notice");
    assert_eq!(taken.intent.client_message_id, whole.client_message_id);
    let started = accepted("client-message-1-queued", 191);
    store.complete_agent_turn_effect(&started).await.unwrap();
    let joined = AgentStartTurnIntentV1 {
        turn_id: taken.intent.turn_id.clone(),
        client_message_id: id("client-message-joined"),
        input: LAST.into(),
        runtime: runtime(2),
        requested_at_ms: 192,
        ..start_turn()
    };
    store
        .record_agent_steer_intent(&joined, None)
        .await
        .unwrap();
    let joined = accepted("client-message-joined", 193);
    store.complete_agent_turn_effect(&joined).await.unwrap();

    let message = id("client-message-1");
    let changed = store.withdraw_held_agent_input(&session, &message, 195);
    assert!(!changed.await.unwrap());
    let own = id("client-message-1-queued-queued");
    let own = store.inspect_agent_input(&session, &own).await.unwrap();
    assert!(
        matches!(&own, Some(dure_app::AgentInputReceiptV1::Queued { receipt })
            if receipt.state == AgentQueuedTurnStateV1::Canceled),
        "{own:?}"
    );

    host_records(&store, 2, 2, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(2, 3, 2, 200))
        .await
        .unwrap();
    assert_eq!(waiting_words(&store).await, [words(&behind)]);
}

/// The frozen provider had taken the person's message and a second one,
/// steered into the same turn, when it was killed: it read neither. The
/// replacement queues both again in the order they were sent, ahead of the
/// input queued behind them. The next runtime's first turn begins with the
/// first, and the second joins that turn as it joined the one that was cut.
/// A steer its provider never acknowledged is not given again: its sender
/// was not told that it was delivered. Both copies are one write with the
/// cut. When the next provider ends on them too, neither is given a third
/// time, and a message that joined them since is not given without the one
/// that began the turn.
#[tokio::test]
async fn messages_steered_into_a_turn_its_provider_never_read_wait_again_in_order() {
    for acknowledged in [true, false] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("unread-steered.sqlite")).await;
        let message = start_turn();
        store
            .record_agent_turn_intent(&message, None)
            .await
            .unwrap();
        let steer = AgentStartTurnIntentV1 {
            client_message_id: id("client-message-steered"),
            input: "and run clippy".into(),
            requested_at_ms: 112,
            ..start_turn()
        };
        store.record_agent_steer_intent(&steer, None).await.unwrap();
        acknowledge(&store, 1, "client-message-1").await;
        if acknowledged {
            acknowledge(&store, 1, "client-message-steered").await;
        }
        host_records(&store, 1, 1, exited(KILLED)).await;
        store.enqueue_agent_turn(&later(), None).await.unwrap();

        // The second copy cannot be written: the first is not kept alone.
        sqlx::query(
            "CREATE TRIGGER fail_second_copy BEFORE INSERT ON agent_queued_turns \
             WHEN NEW.client_message_id = 'client-message-steered-queued' \
             BEGIN SELECT RAISE(ABORT, 'injected replacement failure'); END",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        assert_eq!(
            store
                .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
                .await
                .is_err(),
            acknowledged
        );
        sqlx::query("DROP TRIGGER fail_second_copy")
            .execute(&store.pool)
            .await
            .unwrap();
        if acknowledged {
            assert_eq!(waiting(&store).await, ["client-message-later"]);
            assert_eq!(tail(&store).await.binding.runtime, runtime(1));
        }

        store
            .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
            .await
            .unwrap();

        if !acknowledged {
            assert_eq!(
                waiting(&store).await,
                ["client-message-1-queued", "client-message-later"]
            );
            continue;
        }
        let both = [
            "client-message-1-queued",
            "client-message-steered-queued",
            "client-message-later",
        ];
        assert_eq!(waiting(&store).await, both);
        // The same replacement asked again, as after a lost answer.
        store
            .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
            .await
            .unwrap();
        assert_eq!(waiting(&store).await, both);

        provider_is_up(&store, 2, 1).await;
        let first = store
            .prepare_queued_agent_turn(&session(), &runtime(2), 170)
            .await
            .unwrap()
            .expect("the new runtime starts the first message");
        assert_eq!(
            first.intent.client_message_id,
            id("client-message-1-queued")
        );
        assert_eq!(first.intent.input, message.input);
        let second = store
            .prepare_queued_agent_steer(&session(), &runtime(2), 171)
            .await
            .unwrap()
            .expect("the second message joins that turn");
        assert_eq!(
            second.intent.client_message_id,
            id("client-message-steered-queued")
        );
        assert_eq!(second.intent.input, steer.input);
        assert_eq!(second.intent.turn_id, first.intent.turn_id);
        assert_eq!(waiting(&store).await, ["client-message-later"]);

        // The input behind them joins the turn too, and that provider is
        // killed as well.
        let third = store
            .prepare_queued_agent_steer(&session(), &runtime(2), 172)
            .await
            .unwrap()
            .expect("the input behind them joins the turn");
        assert_eq!(third.intent.client_message_id, id("client-message-later"));
        for message in [
            "client-message-1-queued",
            "client-message-steered-queued",
            "client-message-later",
        ] {
            acknowledge(&store, 2, message).await;
        }
        host_records(&store, 2, 2, exited(KILLED)).await;
        store
            .replace_agent_interaction_runtime(&replacement(2, 3, 2, 180))
            .await
            .unwrap();
        assert!(waiting(&store).await.is_empty());
        for copy in [
            "client-message-1-queued-queued",
            "client-message-steered-queued-queued",
            "client-message-later-queued",
        ] {
            assert_eq!(
                store
                    .inspect_agent_input(&session(), &id(copy))
                    .await
                    .unwrap(),
                None,
                "{copy}"
            );
        }
    }
}

/// A follow-up that had waited in the queue joined the turn, and its steer
/// got no answer: the conversation says under it that its delivery could not
/// be confirmed (#4301). Then the provider was killed with the turn's first
/// message unread. That line is none of the turn's work, so the replacement
/// queues the first message again. The follow-up is not given again: its
/// provider never acknowledged it.
#[tokio::test]
async fn a_cut_turn_with_an_unconfirmed_drain_gives_only_its_accepted_message_again() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unread-unconfirmed-drain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    let follow_up = later();
    store
        .enqueue_agent_turn(&follow_up, Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap();
    store
        .prepare_queued_agent_steer(&session(), &runtime(1), 130)
        .await
        .unwrap()
        .expect("the follow-up joins the running turn");
    store
        .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session(),
            runtime: runtime(1),
            client_message_id: follow_up.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            })),
            updated_at_ms: 131,
        })
        .await
        .unwrap();
    let said = tail(&store).await.rows.into_iter().filter(|row| {
        matches!(&row.item.body, AgentTimelineItemBodyV1::Error { code, .. }
            if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    });
    assert_eq!(said.count(), 1);
    assert!(waiting(&store).await.is_empty());
    host_records(&store, 1, 1, exited(KILLED)).await;

    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(waiting(&store).await, ["client-message-1-queued"]);
}

/// A message that had waited in the queue takes the place it had there, ahead
/// of input that was queued behind it before its turn began.
#[tokio::test]
async fn a_message_given_again_takes_the_place_it_had_in_the_queue() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unread-place.sqlite")).await;
    let message = start_turn();
    store.enqueue_agent_turn(&message, None).await.unwrap();
    store.enqueue_agent_turn(&later(), None).await.unwrap();
    let started = store
        .prepare_queued_agent_turn(&session(), &runtime(1), 112)
        .await
        .unwrap()
        .expect("the message starts a turn");
    assert_eq!(started.intent.client_message_id, message.client_message_id);
    acknowledge(&store, 1, "client-message-1").await;
    host_records(&store, 1, 1, exited(KILLED)).await;

    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();

    assert_eq!(
        waiting(&store).await,
        ["client-message-1-queued", "client-message-later"]
    );
}

/// The message is queued again in the write that replaces the runtime. A
/// replacement that cannot queue it replaces nothing, and one that fails
/// after queueing it leaves no copy: the cut and the copy are there
/// together, or neither is.
#[tokio::test]
async fn the_cut_and_the_message_queued_again_are_one_write() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unread-one-write.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    host_records(&store, 1, 1, exited(KILLED)).await;
    let before = tail(&store).await;

    // Each trigger has its own name: a pooled connection that has not looked
    // at the schema since a trigger was dropped still knows that name.
    for (name, failing) in [
        ("fail_queueing", "BEFORE INSERT ON agent_queued_turns"),
        (
            "fail_binding",
            "BEFORE UPDATE OF runtime_generation ON agent_interaction_sessions",
        ),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "CREATE TRIGGER {name} {failing} \
             BEGIN SELECT RAISE(ABORT, 'injected replacement failure'); END"
        )))
        .execute(&store.pool)
        .await
        .unwrap();
        assert!(
            store
                .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
                .await
                .is_err(),
            "{failing}"
        );
        let failed = tail(&store).await;
        assert_eq!(failed.binding.runtime, runtime(1), "{failing}");
        // No row was added: the turn was not closed.
        assert_eq!(failed.final_cursor, before.final_cursor, "{failing}");
        assert!(waiting(&store).await.is_empty(), "{failing}");
        assert_eq!(
            store
                .inspect_agent_input(&session(), &id("client-message-1-queued"))
                .await
                .unwrap(),
            None,
            "{failing}"
        );
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP TRIGGER {name}")))
            .execute(&store.pool)
            .await
            .unwrap();
    }

    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(waiting(&store).await, ["client-message-1-queued"]);
}

/// One turn runs at a time. A start its runtime wrote again is the same
/// turn, and its message is given again. Where the turn of another message
/// stood open beside it, the conversation is in no state to read a message
/// from as unread, and none is given again: also where the person had asked
/// that other turn to stop, which then ends as stopped and is not cut.
#[tokio::test]
async fn a_message_is_given_again_only_where_its_turn_alone_stood_open() {
    for (turn, message, stopped, given) in [
        ("turn-1", "client-message-1", false, true),
        ("turn-stray", "client-message-stray", false, false),
        ("turn-stray", "client-message-stray", true, false),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("unread-open-turns.sqlite")).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        acknowledge(&store, 1, "client-message-1").await;
        host_records_of(
            &store,
            1,
            1,
            Some((turn, message)),
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnStarted,
                detail: None,
            },
        )
        .await;
        if stopped {
            let asked = dure_app::AgentInterruptTurnRequestV1 {
                turn_id: AgentTurnIdV1::new(turn).unwrap(),
                client_message_id: AgentClientMessageIdV1::new(message).unwrap(),
                ..stop("stop-stray")
            };
            assert!(store.record_agent_turn_stop_asked(&asked).await.unwrap());
        }
        host_records(&store, 1, 2, exited(KILLED)).await;

        store
            .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
            .await
            .unwrap();

        let waiting = waiting(&store).await;
        if given {
            assert_eq!(waiting, ["client-message-1-queued"], "{message}");
        } else {
            assert!(waiting.is_empty(), "{message}, {stopped}: {waiting:?}");
        }
    }
}

/// How a cut turn stood whose message is not given again.
#[derive(Debug)]
enum NotUnread {
    /// Its provider had begun its answer when it was killed.
    Answered,
    /// Dure only lost its provider: no exit of its process is on record.
    ProviderLost,
    /// Dure ended its session itself, as after a lost relay.
    EndedByDure,
    /// Its provider was killed before it acknowledged the message.
    Unacknowledged,
    /// The replacement resumes another conversation.
    AnotherConversation,
}

#[tokio::test]
async fn a_cut_message_its_provider_may_have_read_is_not_given_again() {
    for case in [
        NotUnread::Answered,
        NotUnread::ProviderLost,
        NotUnread::EndedByDure,
        NotUnread::Unacknowledged,
        NotUnread::AnotherConversation,
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("not-unread.sqlite")).await;
        store
            .record_agent_turn_intent(&start_turn(), None)
            .await
            .unwrap();
        if !matches!(case, NotUnread::Unacknowledged) {
            acknowledge(&store, 1, "client-message-1").await;
        }
        match case {
            NotUnread::Answered => {
                host_records(
                    &store,
                    1,
                    1,
                    AgentTimelineItemBodyV1::Message {
                        role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                        markdown: "Two things are left.".into(),
                    },
                )
                .await;
                host_records(&store, 1, 2, exited(KILLED)).await;
            }
            NotUnread::ProviderLost => {}
            NotUnread::EndedByDure => {
                host_records(
                    &store,
                    1,
                    1,
                    exited(r#"{"reason":"relay_transport_error"}"#),
                )
                .await;
            }
            NotUnread::Unacknowledged | NotUnread::AnotherConversation => {
                host_records(&store, 1, 1, exited(KILLED)).await;
            }
        }
        let mut replacement = replacement(1, 2, 1, 160);
        if matches!(case, NotUnread::AnotherConversation) {
            replacement.provider_conversation_ref = Some("conversation-after-clear".into());
        }

        store
            .replace_agent_interaction_runtime(&replacement)
            .await
            .unwrap();

        assert!(waiting(&store).await.is_empty(), "{case:?}");
        assert_eq!(
            store
                .inspect_agent_input(&session(), &id("client-message-1-queued"))
                .await
                .unwrap(),
            None,
            "{case:?}"
        );
    }
}

/// The Stop the person asks of the turn [`start_turn`] began, as `request`.
fn stop(request: &str) -> dure_app::AgentInterruptTurnRequestV1 {
    let turn = start_turn();
    dure_app::AgentInterruptTurnRequestV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session(),
        runtime: runtime(1),
        turn_id: turn.turn_id,
        client_message_id: turn.client_message_id,
        interrupt_request_id: request.into(),
        requested_at_ms: 118,
    }
}

/// The person asked the running turn to stop, and its provider, frozen, never
/// did: it was killed with the message unread. The Stop was kept when it was
/// asked, once however often, and stands whatever the provider says of the
/// turn's start afterwards, so the replacement ends the turn as stopped and
/// gives nothing again. Asked again, the replacement changes nothing.
#[tokio::test]
async fn a_turn_the_person_asked_to_stop_ends_as_stopped_and_is_not_given_again() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("stopped.sqlite")).await;
    let message = start_turn();
    store
        .record_agent_turn_intent(&message, None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;

    assert!(
        store
            .record_agent_turn_stop_asked(&stop("stop-1"))
            .await
            .unwrap()
    );
    let kept = tail(&store).await;
    for again in ["stop-1", "stop-2"] {
        assert!(
            !store
                .record_agent_turn_stop_asked(&stop(again))
                .await
                .unwrap()
        );
    }
    assert_eq!(tail(&store).await.final_cursor, kept.final_cursor);
    // The Stop is its provider's to carry out: until then the turn runs.
    assert_eq!(
        kept.active_turn.map(|turn| turn.client_message_id),
        Some(message.client_message_id.clone())
    );
    // The provider says only now that the turn started: the Stop stands.
    host_records_of(
        &store,
        1,
        1,
        Some(("turn-1", "client-message-1")),
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnStarted,
            detail: None,
        },
    )
    .await;
    host_records(&store, 1, 2, exited(KILLED)).await;

    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();

    assert!(waiting(&store).await.is_empty());
    let replaced = tail(&store).await;
    assert!(replaced.active_turn.is_none());
    let newest = replaced.rows.last().unwrap();
    assert_eq!(
        newest.item.client_message_id,
        Some(message.client_message_id.clone())
    );
    assert_eq!(
        newest.item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnCanceled,
            detail: None,
        }
    );
    assert_eq!(
        store
            .inspect_agent_input(&session(), &id("client-message-1-queued"))
            .await
            .unwrap(),
        None
    );

    // The same replacement asked again, as after a lost answer.
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(tail(&store).await.final_cursor, replaced.final_cursor);
    assert!(waiting(&store).await.is_empty());
}

/// A Stop is kept for the turn that runs on the conversation's runtime, and
/// for no other: one asked of another turn, or once the turn is over, is not
/// kept, and one from a runtime that is not the conversation's is refused. A
/// turn nobody stopped is cut and given again as before.
#[tokio::test]
async fn a_stop_is_kept_only_for_the_turn_that_runs() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("stop-kept.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    let before = tail(&store).await.final_cursor;

    let another = dure_app::AgentInterruptTurnRequestV1 {
        turn_id: AgentTurnIdV1::new("turn-other").unwrap(),
        ..stop("stop-other")
    };
    assert!(!store.record_agent_turn_stop_asked(&another).await.unwrap());
    let stale = dure_app::AgentInterruptTurnRequestV1 {
        runtime: runtime(2),
        ..stop("stop-stale")
    };
    assert!(store.record_agent_turn_stop_asked(&stale).await.is_err());
    assert_eq!(tail(&store).await.final_cursor, before);

    host_records(&store, 1, 1, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(waiting(&store).await, ["client-message-1-queued"]);

    // The turn is over: a Stop that comes now is of nothing.
    let late = dure_app::AgentInterruptTurnRequestV1 {
        runtime: runtime(2),
        ..stop("stop-late")
    };
    let cut = tail(&store).await.final_cursor;
    assert!(!store.record_agent_turn_stop_asked(&late).await.unwrap());
    assert_eq!(tail(&store).await.final_cursor, cut);
}

/// What the person sends after pressing Stop is a new wish. It does not join
/// the turn they stopped: a steer at that turn is refused before anything is
/// written, and input that waits in the queue stays there. When the
/// replacement has ended the stopped turn, the next runtime starts that
/// input in a turn of its own, and the stopped turn's message is not given.
#[tokio::test]
async fn what_the_person_sends_after_a_stop_waits_for_a_turn_of_its_own() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("after-stop.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    store
        .record_agent_turn_stop_asked(&stop("stop-1"))
        .await
        .unwrap();
    let asked = tail(&store).await.final_cursor;

    let steer = AgentStartTurnIntentV1 {
        client_message_id: id("client-message-after"),
        input: "and now the docs".into(),
        requested_at_ms: 119,
        ..start_turn()
    };
    let refused = store
        .record_agent_steer_intent(&steer, Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap_err();
    assert!(
        matches!(
            &refused,
            dure_app::DomainStoreErrorV1::IdentityConflict { reason, .. }
                if reason == "the active turn was asked to stop"
        ),
        "{refused:?}"
    );
    assert_eq!(tail(&store).await.final_cursor, asked);

    store
        .enqueue_agent_turn(&later(), Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap();
    assert!(
        store
            .prepare_queued_agent_steer(&session(), &runtime(1), 121)
            .await
            .unwrap()
            .is_none(),
        "nothing joins a turn the person asked to stop"
    );
    assert_eq!(waiting(&store).await, ["client-message-later"]);

    host_records(&store, 1, 1, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(waiting(&store).await, ["client-message-later"]);

    provider_is_up(&store, 2, 1).await;
    let own = store
        .prepare_queued_agent_turn(&session(), &runtime(2), 170)
        .await
        .unwrap()
        .expect("the new runtime starts what the person sent after the Stop");
    assert_eq!(own.intent.client_message_id, id("client-message-later"));
    assert_eq!(own.intent.turn_id, later().turn_id);
    assert!(waiting(&store).await.is_empty());
}

/// The host has recorded that the provider's process ended, and for a moment
/// its commands are still there to call. No turn starts in that moment: a
/// direct start is refused with nothing kept under its ID, so its sender
/// queues it, and a queued start finds nothing to start. What started then
/// was spent on a process that was gone, and with the turns of two messages
/// open the message of the cut turn was not given again (#3633). The
/// replacement alone does not open the conversation: the session start of
/// the provider that is up does. The message given again is then the first
/// to start, ahead of what waited behind it.
#[tokio::test]
async fn no_turn_starts_once_the_providers_process_ended_until_a_provider_is_up() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("exit-gap.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    host_records(&store, 1, 1, exited(KILLED)).await;
    let ended = tail(&store).await.final_cursor;

    let refused = store
        .record_agent_turn_intent(&later(), Some(dure_app::AgentInputOriginV1::Person))
        .await;
    assert!(
        matches!(
            &refused,
            Err(dure_app::DomainStoreErrorV1::IdentityConflict { reason, .. })
                if reason == "the provider's process has ended"
        ),
        "{refused:?}"
    );
    assert_eq!(tail(&store).await.final_cursor, ended);
    assert_eq!(
        store
            .inspect_agent_input(&session(), &later().client_message_id)
            .await
            .unwrap(),
        None
    );
    assert!(
        store
            .prepare_agent_continuation_turn(&dure_app::AgentContinueTurnRequestV1 {
                intent: later(),
                expected_cursor: ended.clone(),
            })
            .await
            .unwrap()
            .is_none(),
        "a turn of Dure's own started on a provider whose process had ended"
    );

    store
        .enqueue_agent_turn(&later(), Some(dure_app::AgentInputOriginV1::Person))
        .await
        .unwrap();
    assert!(
        store
            .prepare_queued_agent_turn(&session(), &runtime(1), 130)
            .await
            .unwrap()
            .is_none(),
        "input started on a provider whose process had ended"
    );
    assert_eq!(waiting(&store).await, ["client-message-later"]);

    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert!(
        store
            .prepare_queued_agent_turn(&session(), &runtime(2), 165)
            .await
            .unwrap()
            .is_none(),
        "no provider is up yet"
    );
    provider_is_up(&store, 2, 1).await;
    let again = store
        .prepare_queued_agent_turn(&session(), &runtime(2), 170)
        .await
        .unwrap()
        .expect("the provider that is up starts the message given again");
    assert_eq!(
        again.intent.client_message_id,
        id("client-message-1-queued")
    );
    assert_eq!(waiting(&store).await, ["client-message-later"]);
}

/// Only the exit status of the provider's process closes the start. A
/// session Dure lost says so with its reason, and proves nothing about the
/// process: input starts as it did.
#[tokio::test]
async fn a_session_dure_lost_does_not_close_the_start() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("lost.sqlite")).await;
    host_records(
        &store,
        1,
        1,
        exited(r#"{"reason":"relay_transport_error"}"#),
    )
    .await;

    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .expect("a turn starts after a session Dure lost");
}

#[tokio::test]
async fn a_client_drain_after_a_cut_does_not_get_a_third_copy_on_recovery() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("cut-drain.sqlite")).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    let input = later();
    store
        .queue_agent_input(&input, None, dure_app::AgentQueuedInputRouteV1::Sent)
        .await
        .unwrap();
    let first = store
        .claim_queued_agent_steer(&session(), &runtime(1), 130)
        .await
        .unwrap()
        .unwrap();
    assert!(first.sent);
    acknowledge(&store, 1, input.client_message_id.as_str()).await;
    host_records(&store, 1, 1, exited(KILLED)).await;
    let binding = store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(
        waiting(&store).await,
        ["client-message-1-queued", "client-message-later-queued"]
    );
    provider_is_up(&store, 2, 1).await;
    store
        .prepare_queued_agent_turn(&session(), &runtime(2), 170)
        .await
        .unwrap()
        .unwrap();
    let copy = store
        .prepare_queued_agent_steer(&session(), &runtime(2), 171)
        .await
        .unwrap()
        .unwrap();
    let message = &copy.intent.client_message_id;
    assert_eq!(*message, id("client-message-later-queued"));
    sqlx::query("UPDATE agent_turn_effects SET provider_receipt_json = json_object('owner', 'previous', 'background', 0) WHERE client_message_id = ?1")
        .bind(message.as_str()).execute(&store.pool).await.unwrap();
    store
        .recover_agent_turn_effects(&binding, 180, false)
        .await
        .unwrap();
    assert!(waiting(&store).await.is_empty());
    let effect = store
        .agent_input_effect(&session(), message)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, AgentTurnEffectStateV1::Uncertain);
    assert!(dure_app::agent_input_is_unconfirmed(
        effect.provider_receipt.as_ref()
    ));
}
