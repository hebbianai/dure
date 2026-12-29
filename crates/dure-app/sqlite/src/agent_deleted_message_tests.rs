//! A message its sender deleted reads as deleted to a client, in its place
//! and without its words, and keeps its words for what acts on the
//! conversation (#5097).

use super::*;
use dure_app::{AgentTimelineMessageRoleV1, AgentTimelineRowV1};

/// The conversation's newest rows as a client shows them.
async fn shown(store: &SqliteDomainStore) -> Vec<AgentTimelineRowV1> {
    let tail = AgentTimelineReadRequestV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session(),
        direction: AgentTimelineReadDirectionV1::Tail,
        cursor: None,
        limit: 128,
    };
    match store.read_agent_timeline_shown(&tail).await.unwrap() {
        AgentTimelineReadV1::Page { page } => page.rows,
        AgentTimelineReadV1::Reset { .. } => panic!("tail read unexpectedly reset"),
    }
}

/// What `rows` say of the input under `message`, row by row: its words, that
/// its delivery could not be confirmed, or that its sender deleted it: in
/// the message's place, in the place of the row that said its delivery could
/// not be confirmed, or only as the fact.
fn reads(rows: &[AgentTimelineRowV1], message: &str) -> Vec<&'static str> {
    let of_it = |row: &&AgentTimelineRowV1| {
        row.item.client_message_id.as_ref().map(|id| id.as_str()) == Some(message)
    };
    rows.iter()
        .filter(of_it)
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                ..
            } => Some("words"),
            AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
            {
                Some("not confirmed")
            }
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace,
                kind,
                value,
            } if namespace == "dure.delivery" && kind == "deleted" => {
                assert_eq!(value["clientMessageId"], message);
                Some(if value["message"] == true {
                    "deleted, in its place"
                } else if value["unconfirmed"] == true {
                    "deleted, was not confirmed"
                } else {
                    "deleted"
                })
            }
            _ => None,
        })
        .collect()
}

/// Each row's place and identity.
fn places(rows: &[AgentTimelineRowV1]) -> Vec<(i64, AgentTimelineItemIdV1)> {
    let place = |row: &AgentTimelineRowV1| (row.cursor.sequence, row.item.item_id.clone());
    rows.iter().map(place).collect()
}

/// The sender of a message deleted it while a turn held it. The conversation
/// says so in one row at its end, once, and a client reads the message's own
/// row as that fact, without the words. What acts on the conversation reads
/// its rows as they were written. Taking back what turns hold of the message
/// says nothing by itself, for an edit does that too, and nothing is said of
/// input no turn took.
#[tokio::test]
async fn a_message_its_sender_deleted_reads_as_deleted_to_a_client() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("deleted-shown.sqlite")).await;
    let session = session();
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let steer = AgentStartTurnIntentV1 {
        client_message_id: id("client-message-steered"),
        input: STEERED.into(),
        requested_at_ms: 112,
        ..start_turn()
    };
    store.record_agent_steer_intent(&steer, None).await.unwrap();
    acknowledge(&store, 1, "client-message-steered").await;
    acknowledge(&store, 1, "client-message-1").await;
    store.enqueue_agent_turn(&later(), None).await.unwrap();
    let before = tail(&store).await.rows;
    assert_eq!(shown(&store).await, before, "nothing is deleted yet");

    let message = id("client-message-steered");
    let withdrawn = store.withdraw_held_agent_input(&session, &message, 125);
    assert!(!withdrawn.await.unwrap());
    let waits = id("client-message-later");
    let waits = store.say_agent_input_deleted(&session, &waits, 126);
    assert!(!waits.await.unwrap(), "no turn took it");
    assert_eq!(shown(&store).await, before);

    let said = store.say_agent_input_deleted(&session, &message, 130);
    assert!(said.await.unwrap());
    let again = store.say_agent_input_deleted(&session, &message, 140);
    assert!(!again.await.unwrap(), "asked again");

    let kept = tail(&store).await.rows;
    assert_eq!(kept[..before.len()], before[..], "the rows as written");
    assert_eq!(kept.len(), before.len() + 1);
    let fact = &kept[before.len()].item;
    assert_eq!((fact.turn_id.as_ref(), fact.created_at_ms), (None, 130));
    assert_eq!(reads(&kept, "client-message-steered"), ["words", "deleted"]);

    let seen = shown(&store).await;
    assert_eq!(
        reads(&seen, "client-message-steered"),
        ["deleted, in its place", "deleted"]
    );
    assert_eq!(reads(&seen, "client-message-1"), ["words"]);
    assert!(!serde_json::to_string(&seen).unwrap().contains(STEERED));
    assert_eq!(places(&seen), places(&kept), "the same page otherwise");
}

/// A message whose provider ended before reading it is given again under a
/// second ID, and the conversation shows it where the turn that took that
/// copy began. Deleted then, it reads as deleted there. Its first row says
/// only that it was deleted, so a client draws the sentence once.
#[tokio::test]
async fn a_deleted_message_that_was_given_again_reads_as_deleted_where_its_copy_stands() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("deleted-copy.sqlite")).await;
    let session = session();
    let message = start_turn();
    store
        .record_agent_turn_intent(&message, None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    host_records(&store, 1, 1, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    provider_is_up(&store, 2, 1).await;
    let next = runtime(2);
    let again = store.prepare_queued_agent_turn(&session, &next, 170);
    again.await.unwrap().expect("the new runtime starts it");
    acknowledge(&store, 2, "client-message-1-queued").await;
    let before = tail(&store).await.rows;
    assert_eq!(reads(&before, "client-message-1"), ["words"]);
    assert_eq!(reads(&before, "client-message-1-queued"), ["words"]);

    let said = store.say_agent_input_deleted(&session, &message.client_message_id, 180);
    assert!(said.await.unwrap());

    let seen = shown(&store).await;
    assert_eq!(reads(&seen, "client-message-1"), ["deleted", "deleted"]);
    assert_eq!(
        reads(&seen, "client-message-1-queued"),
        ["deleted, in its place", "deleted"]
    );
    assert!(
        !serde_json::to_string(&seen)
            .unwrap()
            .contains(&message.input)
    );
}

/// A turn took Dure's notice of a cut with several messages inside it. That
/// notice is one row, which the agent has as it was given: it is no deleted
/// message, whichever of its messages is deleted then. Each message reads as
/// deleted in its own row, an edit like the message it replaced.
#[tokio::test]
async fn a_notice_of_several_messages_that_a_turn_took_is_not_one_deleted_message() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("deleted-in-notice.sqlite")).await;
    let session = session();
    let (whole, _) = notice_of_a_cut_waits(&store, None, false, false).await;
    let next = runtime(2);
    let given = store.prepare_queued_agent_turn(&session, &next, 190);
    let given = given.await.unwrap().expect("the notice starts a turn");
    assert_eq!(given.intent.client_message_id, whole.client_message_id);
    acknowledge(&store, 2, "client-message-1-queued").await;

    for (deleted, read_so) in [
        ("client-message-steered", vec!["client-message-steered"]),
        (
            "client-message-1",
            vec!["client-message-1", "client-message-1-edited-1"],
        ),
    ] {
        let message = id(deleted);
        let said = store.say_agent_input_deleted(&session, &message, 200);
        assert!(said.await.unwrap(), "{deleted}");
        let seen = shown(&store).await;
        for message in read_so {
            assert_eq!(
                reads(&seen, message),
                ["deleted, in its place", "deleted"],
                "{message}"
            );
        }
        assert_eq!(reads(&seen, "client-message-1-queued"), ["words"]);
    }
}

/// Nothing stands under a deleted message. Where a notice was withdrawn
/// (#5068) each message it left reads as one of which nobody knows whether
/// the agent has it. One of those that its sender deletes afterwards reads
/// as deleted, and the row that said its delivery could not be confirmed
/// reads as the fact too, and as what it was: no client offers the message
/// for sending again, and one can still tell why a turn it began failed.
#[tokio::test]
async fn a_deleted_message_is_not_one_whose_delivery_could_not_be_confirmed() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("deleted-unconfirmed.sqlite")).await;
    let session = session();
    notice_of_a_cut_waits(&store, None, false, false).await;
    let row = unreadable(&store, Unreadable::Row).await;
    let steered = id("client-message-steered");
    let withdrawn = store.withdraw_held_agent_input(&session, &steered, 170);
    assert!(withdrawn.await.unwrap());
    readable(&store, row).await;
    let said = store.say_agent_input_deleted(&session, &steered, 171);
    assert!(said.await.unwrap());

    let seen = shown(&store).await;
    assert_eq!(
        reads(&seen, "client-message-steered"),
        ["deleted, in its place", "deleted"]
    );
    for left in ["client-message-1", "client-message-1-edited-1"] {
        assert_eq!(reads(&seen, left), ["words", "not confirmed"], "{left}");
    }

    let first = id("client-message-1");
    let withdrawn = store.withdraw_held_agent_input(&session, &first, 180);
    withdrawn.await.unwrap();
    let said = store.say_agent_input_deleted(&session, &first, 181);
    assert!(said.await.unwrap());

    let kept = tail(&store).await.rows;
    let seen = shown(&store).await;
    for gone in ["client-message-1", "client-message-1-edited-1"] {
        assert_eq!(reads(&kept, gone), ["words", "not confirmed", "deleted"]);
        assert_eq!(
            reads(&seen, gone),
            [
                "deleted, in its place",
                "deleted, was not confirmed",
                "deleted"
            ],
            "{gone}"
        );
    }
    assert!(
        !serde_json::to_string(&seen)
            .unwrap()
            .contains(&start_turn().input)
    );
}

/// An agent in a cloud is handed a queued message before any row shows it:
/// its rows are written once the cloud admits the turn. A message that waits
/// again is handed on so and deleted in between. Until the copy has a row,
/// the message reads as deleted in its first place. Once it has one, it
/// reads as deleted there, though the conversation said so before that row
/// was written.
#[tokio::test]
async fn a_message_deleted_before_its_copy_has_a_row_reads_as_deleted_where_it_stands() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("deleted-early.sqlite")).await;
    let session = session();
    let message = start_turn();
    store
        .record_agent_turn_intent(&message, None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    host_records(&store, 1, 1, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    provider_is_up(&store, 2, 1).await;
    let next = runtime(2);
    let handed = store.prepare_queued_agent_turn_with_admission(&session, &next, 170, true, None);
    let handed = handed.await.unwrap().expect("handed on");
    let copy = handed.intent.client_message_id;
    assert_eq!(copy, id("client-message-1-queued"));
    let before = tail(&store).await.rows;
    assert_eq!(reads(&before, "client-message-1"), ["words"]);
    assert_eq!(reads(&before, "client-message-1-queued"), [""; 0]);

    let said = store.say_agent_input_deleted(&session, &message.client_message_id, 180);
    assert!(said.await.unwrap());
    let seen = shown(&store).await;
    assert_eq!(
        reads(&seen, "client-message-1"),
        ["deleted, in its place", "deleted"]
    );
    assert_eq!(reads(&seen, "client-message-1-queued"), ["deleted"]);

    let admitted = dure_app::AgentCompleteTurnEffectV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session.clone(),
        runtime: runtime(2),
        client_message_id: copy,
        state: AgentTurnEffectStateV1::Accepted,
        provider_receipt: Some(json!({"started": true})),
        updated_at_ms: 190,
    };
    let rows = dure_app::AgentTurnAdmission {
        retry: false,
        rows: Vec::new(),
    };
    store
        .complete_agent_turn_effect_with_admission(&admitted, Some(rows))
        .await
        .unwrap();
    let kept = tail(&store).await.rows;
    assert_eq!(
        reads(&kept, "client-message-1-queued"),
        ["deleted", "words"]
    );
    let seen = shown(&store).await;
    assert_eq!(reads(&seen, "client-message-1"), ["deleted", "deleted"]);
    assert_eq!(
        reads(&seen, "client-message-1-queued"),
        ["deleted", "deleted, in its place"]
    );
    assert!(
        !serde_json::to_string(&seen)
            .unwrap()
            .contains(&message.input)
    );
}

/// A failed turn answered the newest message that it took and that still
/// stands (#5119). One its sender deleted is not offered for sending again
/// and is not what a recovery gives the agent, whatever the turn failed of:
/// the message before it is, and none where the turn took no other.
#[tokio::test]
async fn a_failed_turn_names_no_message_its_sender_deleted() {
    for reason in ["usage_limit", "provider_error"] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("deleted-failed.sqlite")).await;
        let (session, first) = (session(), start_turn());
        store.record_agent_turn_intent(&first, None).await.unwrap();
        let steer = AgentStartTurnIntentV1 {
            client_message_id: id("client-message-steered"),
            input: STEERED.into(),
            requested_at_ms: 112,
            ..start_turn()
        };
        store.record_agent_steer_intent(&steer, None).await.unwrap();
        acknowledge(&store, 1, "client-message-steered").await;
        acknowledge(&store, 1, "client-message-1").await;
        let user = |markdown: &str| AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: markdown.into(),
        };
        let of = |message: &'static str| Some(("turn-1", message));
        host_records_of(&store, 1, 1, of("client-message-1"), user(&first.input)).await;
        host_records_of(&store, 1, 2, of("client-message-steered"), user(STEERED)).await;
        let failed = AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some(reason.into()),
        };
        host_records_of(&store, 1, 3, of("client-message-1"), failed).await;
        let answered = async || tail(&store).await.latest_failure.unwrap().user_input;
        assert_eq!(answered().await.as_deref(), Some(STEERED), "{reason}");

        for (gone, left) in [
            ("client-message-steered", Some(first.input.clone())),
            ("client-message-1", None),
        ] {
            let gone = id(gone);
            let withdrawn = store.withdraw_held_agent_input(&session, &gone, 130);
            withdrawn.await.unwrap();
            let said = store.say_agent_input_deleted(&session, &gone, 130);
            assert!(said.await.unwrap(), "{reason}");
            assert_eq!(answered().await, left, "{reason}");
        }
    }
}

/// A turn took Dure's notice of a cut with several messages inside it, and
/// failed. The notice is one input, and nothing takes a message's words out
/// of what a turn took: once the sender of one of its messages deletes that
/// message, the failed turn names no message for sending again (#3633).
/// Until then it names the whole notice. A recovery asks the same of what
/// its turn took, which this test does not reach.
#[tokio::test]
async fn a_failed_turn_gives_no_notice_again_that_holds_a_deleted_message() {
    for deleted in ["client-message-steered", "client-message-1"] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("deleted-in-failed-notice.sqlite")).await;
        let session = session();
        let (whole, _) = notice_of_a_cut_waits(&store, None, false, false).await;
        let next = runtime(2);
        let given = store.prepare_queued_agent_turn(&session, &next, 190);
        given.await.unwrap().expect("the notice starts a turn");
        acknowledge(&store, 2, "client-message-1-queued").await;
        let failed = AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("usage_limit".into()),
        };
        let notice = Some(("client-message-1-queued", "client-message-1-queued"));
        host_records_of(&store, 2, 2, notice, failed).await;
        let answered = async || tail(&store).await.latest_failure.unwrap().user_input;
        assert_eq!(answered().await, Some(whole.input.clone()), "{deleted}");

        let gone = id(deleted);
        let withdrawn = store.withdraw_held_agent_input(&session, &gone, 200);
        withdrawn.await.unwrap();
        let said = store.say_agent_input_deleted(&session, &gone, 200);
        assert!(said.await.unwrap(), "{deleted}");
        assert_eq!(answered().await, None, "{deleted}");
    }
}
