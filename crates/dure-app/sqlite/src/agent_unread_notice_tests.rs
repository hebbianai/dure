//! A turn that Dure's own notice began is cut like any other: when its
//! provider's process ended without reading it, the notice waits again as
//! the notice it is, with what was steered into the turn (#3633).

use super::*;
use dure_app::{
    AgentNoticeKindV1, AgentNoticeRemoteSenderV1, AgentNoticeSenderV1, AgentNoticeV1,
    AgentTurnFailureReasonV1,
};

/// The input a notice of Dure's is, under `message`.
fn notice_input(message: &str, text: &str) -> AgentStartTurnIntentV1 {
    AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new(message).unwrap(),
        client_message_id: id(message),
        input: text.into(),
        ..start_turn()
    }
}

/// A message from an agent on another backend.
fn remote_message() -> AgentNoticeV1 {
    AgentNoticeV1::remote_message(AgentNoticeSenderV1 {
        label: "an agent on build-box".into(),
        remote: Some(AgentNoticeRemoteSenderV1 {
            profile_id: "build-box".into(),
            agent_id: "agent-remote-1".into(),
            name: Some("claude-3".into()),
        }),
    })
}

/// The notices the conversation's rows hold, each by its input and kind.
async fn notices(store: &SqliteDomainStore) -> Vec<(String, AgentNoticeKindV1)> {
    tail(store)
        .await
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Notice { notice, .. } => Some((
                row.item.client_message_id.as_ref()?.to_string(),
                notice.kind,
            )),
            _ => None,
        })
        .collect()
}

/// Dure's notice began the turn, a message from an agent on another backend
/// or the move to another account, and the person's message joined it, when
/// the frozen provider was killed: it read neither. The replacement queues
/// both again in the order they came, ahead of the input queued behind them,
/// and the first waits as the notice it is: the next runtime's turn records
/// it as that notice, and the person's message joins that turn. When that
/// provider ends on them too, neither is given a third time.
#[tokio::test]
async fn a_notice_that_began_a_cut_turn_waits_again_with_what_joined_it() {
    for notice in [
        remote_message(),
        AgentNoticeV1::account_move(AgentTurnFailureReasonV1::UsageLimit),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("unread-notice.sqlite")).await;
        let input = notice_input("client-link-1", "The build on build-box is green.");
        store
            .enqueue_agent_turn_from(&input, None, Some(&notice))
            .await
            .unwrap();
        let began = store
            .prepare_queued_agent_turn(&session(), &runtime(1), 111)
            .await
            .unwrap()
            .expect("the notice begins a turn");
        assert_eq!(began.intent.client_message_id, id("client-link-1"));
        let steer = AgentStartTurnIntentV1 {
            turn_id: began.intent.turn_id.clone(),
            client_message_id: id("client-message-steered"),
            input: "and run clippy".into(),
            requested_at_ms: 112,
            ..start_turn()
        };
        store.record_agent_steer_intent(&steer, None).await.unwrap();
        acknowledge(&store, 1, "client-link-1").await;
        acknowledge(&store, 1, "client-message-steered").await;
        host_records(&store, 1, 1, exited(KILLED)).await;
        store.enqueue_agent_turn(&later(), None).await.unwrap();

        store
            .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
            .await
            .unwrap();

        assert_eq!(
            waiting(&store).await,
            [
                "client-link-1-queued",
                "client-message-steered-queued",
                "client-message-later"
            ],
            "{:?}",
            notice.kind
        );
        let queue = tail(&store).await.queued_inputs.inputs;
        assert_eq!(
            queue[0].notice.as_ref().map(|waits| waits.kind),
            Some(notice.kind)
        );
        assert_eq!(queue[1].notice, None);
        // The same replacement asked again, as after a lost answer.
        let replaced = tail(&store).await.final_cursor;
        store
            .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
            .await
            .unwrap();
        assert_eq!(tail(&store).await.final_cursor, replaced);

        provider_is_up(&store, 2, 1).await;
        let first = store
            .prepare_queued_agent_turn(&session(), &runtime(2), 170)
            .await
            .unwrap()
            .expect("the new runtime starts the notice");
        assert_eq!(first.intent.client_message_id, id("client-link-1-queued"));
        assert_eq!(first.intent.input, input.input);
        let second = store
            .prepare_queued_agent_steer(&session(), &runtime(2), 171)
            .await
            .unwrap()
            .expect("the person's message joins that turn");
        assert_eq!(
            second.intent.client_message_id,
            id("client-message-steered-queued")
        );
        assert_eq!(second.intent.input, steer.input);
        assert_eq!(second.intent.turn_id, first.intent.turn_id);
        assert_eq!(
            notices(&store).await,
            [
                ("client-link-1".to_string(), notice.kind),
                ("client-link-1-queued".to_string(), notice.kind)
            ]
        );
        assert_eq!(waiting(&store).await, ["client-message-later"]);

        // That provider is killed on them too.
        for message in ["client-link-1-queued", "client-message-steered-queued"] {
            acknowledge(&store, 2, message).await;
        }
        host_records(&store, 2, 2, exited(KILLED)).await;
        store
            .replace_agent_interaction_runtime(&replacement(2, 3, 2, 180))
            .await
            .unwrap();
        assert_eq!(waiting(&store).await, ["client-message-later"]);
    }
}

/// What became of a Run the agent started began the turn, and the frozen
/// provider was killed before reading it. The replacement queues the notice
/// again, and it waits as the notice it was, with the words it said: the
/// outcome stays heard, under the input that waits again for it, and the
/// next runtime's turn records Dure's notice.
#[tokio::test]
async fn child_results_that_began_a_cut_turn_wait_again_as_their_notice() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unread-child-results.sqlite")).await;
    let input = notice_input("child-results-1", "The child finished.");
    store.enqueue_agent_turn(&input, None).await.unwrap();
    store
        .put_child_result_notices(&[super::super::child_result_notices::notice(
            "work-5",
            Some("child-results-1"),
        )])
        .await
        .unwrap();
    let expected = tail(&store).await.queued_inputs.inputs[0]
        .notice
        .clone()
        .expect("the queued input reads as Dure's notice");
    let began = store
        .prepare_queued_agent_turn(&session(), &runtime(1), 111)
        .await
        .unwrap()
        .expect("the notice begins a turn");
    acknowledge(&store, 1, "child-results-1").await;
    host_records(&store, 1, 1, exited(KILLED)).await;

    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();

    assert_eq!(waiting(&store).await, ["child-results-1-queued"]);
    let again = tail(&store).await.queued_inputs.inputs.remove(0);
    assert_eq!(again.notice.as_ref(), Some(&expected));
    assert_eq!(again.preview, began.intent.input);
    let parts = store.child_result_notices(&session()).await.unwrap();
    assert_eq!(parts[0].pending, None);
    assert_eq!(
        parts[0].heard_part.as_ref().unwrap().input_id,
        id("child-results-1-queued")
    );

    provider_is_up(&store, 2, 1).await;
    let taken = store
        .prepare_queued_agent_turn(&session(), &runtime(2), 170)
        .await
        .unwrap()
        .expect("the new runtime starts the notice");
    assert_eq!(taken.intent.client_message_id, id("child-results-1-queued"));
    assert_eq!(taken.intent.input, began.intent.input);
    assert!(tail(&store).await.rows.iter().any(|row| {
        row.item.client_message_id.as_ref() == Some(&id("child-results-1-queued"))
            && matches!(&row.item.body,
                AgentTimelineItemBodyV1::Notice { notice, .. } if notice == &expected)
    }));
}
