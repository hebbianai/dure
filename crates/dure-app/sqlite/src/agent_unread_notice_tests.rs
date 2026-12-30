//! A turn that Dure's own notice began, or that held one, is cut like any
//! other: when its provider's process ended without reading it, the notice
//! waits again as the notice it is, with what else the turn held (#3633).

use super::*;
use dure_app::{
    AgentCancelQueuedTurnV1, AgentNoticeRemoteSenderV1, AgentNoticeSenderV1, AgentNoticeV1,
    AgentTurnEffectReceiptV1, AgentTurnFailureReasonV1,
};

use sqlx::Row as _;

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

/// The notices the conversation's rows hold, each with its input.
async fn notices(store: &SqliteDomainStore) -> Vec<(String, AgentNoticeV1)> {
    tail(store)
        .await
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Notice { notice, .. } => Some((
                row.item.client_message_id.as_ref()?.to_string(),
                notice.clone(),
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
        assert_eq!(queue[0].notice.as_ref(), Some(&notice));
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
                ("client-link-1".to_string(), notice.clone()),
                ("client-link-1-queued".to_string(), notice.clone())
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

/// Another agent's message began the turn, and a notice of Dure's that
/// waited in the queue joined it, when the frozen provider was killed. The
/// replacement queues both again, the notice behind the message and as the
/// notice it is. The notice and its input are one write with the cut: a
/// replacement that cannot keep the notice queues nothing and replaces
/// nothing.
#[tokio::test]
async fn a_notice_that_joined_a_cut_turn_waits_again_behind_the_message_that_began_it() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("unread-joined-notice.sqlite")).await;
    let notice = remote_message();
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let input = notice_input("client-link-1", "The build on build-box is green.");
    store
        .enqueue_agent_turn_from(&input, None, Some(&notice))
        .await
        .unwrap();
    let joined = store
        .prepare_queued_agent_steer(&session(), &runtime(1), 112)
        .await
        .unwrap()
        .expect("the notice joins the turn");
    assert_eq!(joined.intent.client_message_id, id("client-link-1"));
    acknowledge(&store, 1, "client-message-1").await;
    acknowledge(&store, 1, "client-link-1").await;
    host_records(&store, 1, 1, exited(KILLED)).await;

    sqlx::query(
        "CREATE TRIGGER fail_notice BEFORE INSERT ON remote_message_notices \
         WHEN NEW.client_message_id = 'client-link-1-queued' \
         BEGIN SELECT RAISE(ABORT, 'injected replacement failure'); END",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(
        store
            .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
            .await
            .is_err()
    );
    sqlx::query("DROP TRIGGER fail_notice")
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(waiting(&store).await.is_empty());
    assert_eq!(tail(&store).await.binding.runtime, runtime(1));

    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(
        waiting(&store).await,
        ["client-message-1-queued", "client-link-1-queued"]
    );
    let queue = tail(&store).await.queued_inputs.inputs;
    assert_eq!(queue[0].notice, None);
    assert_eq!(queue[1].notice.as_ref(), Some(&notice));

    // Unlike a client's copy, the notice stays Dure's own, which is told
    // again when the answer to its claim is lost.
    provider_is_up(&store, 2, 1).await;
    store
        .prepare_queued_agent_turn(&session(), &runtime(2), 170)
        .await
        .unwrap()
        .expect("the new runtime starts the message");
    let claimed = store
        .claim_queued_agent_steer(&session(), &runtime(2), 171)
        .await
        .unwrap()
        .expect("the notice joins that turn");
    assert_eq!(
        claimed.effect.intent.client_message_id,
        id("client-link-1-queued")
    );
    assert!(!claimed.sent);
}

/// What became of a Run the agent started began the turn, and the frozen
/// provider was killed before reading it: the replacement queues the notice
/// again. The store, the turn that held the notice, and the notice as the
/// queue showed it before that turn took it.
async fn cut_child_results(
    root: &TempDir,
) -> (SqliteDomainStore, AgentTurnEffectReceiptV1, AgentNoticeV1) {
    cut_with_move(root, false).await
}

async fn cut_with_move(
    root: &TempDir,
    moved: bool,
) -> (SqliteDomainStore, AgentTurnEffectReceiptV1, AgentNoticeV1) {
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
    if moved {
        let mut tx = store.pool.begin().await.unwrap();
        crate::child_result_notices::detach_on(
            &mut tx,
            &dure_app::OperationIdV1::new("work-5").unwrap(),
            None,
            130,
            false,
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO agent_notice_parents(agent_id,parent_id) VALUES('agent-work-5','next')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    host_records(&store, 1, 1, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    (store, began, expected)
}

/// The notice of children's outcomes waits again as the notice it was, with
/// the words it said: the outcome stays heard, under the input that waits
/// again for it. An outcome that came since waits in a notice of its own
/// behind it, and the next runtime's turn records the first notice as it
/// was, without the newer words.
#[tokio::test]
async fn child_results_that_began_a_cut_turn_wait_again_as_their_notice() {
    let root = TempDir::new().unwrap();
    let (store, began, expected) = cut_child_results(&root).await;

    assert_eq!(waiting(&store).await, ["child-results-1-queued"]);
    let again = tail(&store).await.queued_inputs.inputs.remove(0);
    assert_eq!(again.notice.as_ref(), Some(&expected));
    assert_eq!(again.preview, began.intent.input);
    let mut part = store
        .child_result_notices(&session())
        .await
        .unwrap()
        .remove(0);
    assert_eq!(part.pending, None);
    let heard = part.heard_part.clone().expect("the outcome stays heard");
    assert_eq!(heard.input_id, id("child-results-1-queued"));

    // A newer outcome of the same Run comes while the notice waits again.
    let newer = AgentStartTurnIntentV1 {
        runtime: runtime(2),
        ..notice_input("child-results-newer", "newer result")
    };
    let mut pending = heard;
    pending.input_id = newer.client_message_id.clone();
    pending.marker = "turn_completed:work-5:2".into();
    pending.markdown = "A newer child result.".into();
    part.pending = Some(pending);
    store.put_child_result_notices(&[part]).await.unwrap();
    store.enqueue_agent_turn(&newer, None).await.unwrap();
    assert_eq!(
        waiting(&store).await,
        ["child-results-1-queued", "child-results-newer"]
    );
    let again = tail(&store).await.queued_inputs.inputs.remove(0);
    assert_eq!(again.notice.as_ref(), Some(&expected));
    assert_eq!(again.preview, began.intent.input);

    provider_is_up(&store, 2, 1).await;
    let taken = store
        .prepare_queued_agent_turn(&session(), &runtime(2), 170)
        .await
        .unwrap()
        .expect("the new runtime starts the notice");
    assert_eq!(taken.intent.client_message_id, id("child-results-1-queued"));
    assert_eq!(taken.intent.input, began.intent.input);
    assert!(!taken.intent.input.contains("A newer child result."));
    assert!(tail(&store).await.rows.iter().any(|row| {
        row.item.client_message_id.as_ref() == Some(&id("child-results-1-queued"))
            && matches!(&row.item.body,
                AgentTimelineItemBodyV1::Notice { notice, .. } if notice == &expected)
    }));
    let later = store
        .prepare_queued_agent_steer(&session(), &runtime(2), 171)
        .await
        .unwrap()
        .expect("the newer notice joins that turn");
    assert_eq!(later.intent.client_message_id, id("child-results-newer"));
    assert!(later.intent.input.contains("A newer child result."));
}

/// A person withdraws the notice that waits again, by the revision they
/// saw: one that names another is refused, and the outcome stays heard, so
/// nothing sends it again.
#[tokio::test]
async fn child_results_that_wait_again_are_withdrawn_by_the_revision_the_person_saw() {
    let root = TempDir::new().unwrap();
    let (store, began, expected) = cut_child_results(&root).await;
    let mut cancel = AgentCancelQueuedTurnV1 {
        schema_version: 1,
        interaction_session_id: session(),
        client_message_id: id("child-results-1-queued"),
        notice_revision: Some("wrong-revision".into()),
    };
    assert!(matches!(
        store.cancel_queued_agent_turn(&cancel, 300).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    cancel.notice_revision = Some(expected.revision);
    let receipt = store.cancel_queued_agent_turn(&cancel, 301).await.unwrap();
    assert_eq!(receipt.state, AgentQueuedTurnStateV1::Canceled);
    assert_eq!(receipt.intent.input, began.intent.input);
    assert!(waiting(&store).await.is_empty());
    let part = store
        .child_result_notices(&session())
        .await
        .unwrap()
        .remove(0);
    assert_eq!(part.pending, None);
    assert!(part.heard.is_some());
}

/// The handover of a move that left the agent at rest is recorded without a
/// turn, and no provider has read it until one accepts a turn after it. A
/// message whose provider ended without reading it waits again, so the
/// handover isn't read either: it goes with that message.
#[tokio::test]
async fn a_resting_handover_is_unread_until_a_message_after_it_is_read() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("resting-handover.sqlite")).await;
    let unread = async || store.unread_handovers(&session(), "").await.unwrap();
    let provider = |id| dure_app::ProviderIdV1::new(id).unwrap();
    let moved = AgentNoticeV1::provider_move(provider("claude"), provider("codex"), None);
    let handover = notice_input("client-handover", "What was said before.");
    store
        .enqueue_agent_turn_from(&handover, None, Some(&moved))
        .await
        .unwrap();
    let take = async || {
        store
            .take_resting_handover(&session(), &runtime(1), 111)
            .await
            .unwrap()
    };
    assert!(take().await);
    assert!(!take().await);
    let recorded = tail(&store).await;
    assert!(recorded.active_turn.is_none());
    assert!(recorded.queued_inputs.inputs.is_empty());
    assert_eq!(
        notices(&store).await,
        [("client-handover".to_string(), moved)]
    );
    assert_eq!(unread().await, ["What was said before."]);

    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    assert_eq!(unread().await.len(), 1);
    acknowledge(&store, 1, "client-message-1").await;
    assert!(unread().await.is_empty());

    // The provider writes the turn's start as well, and ends.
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
    assert!(unread().await.is_empty());
    host_records(&store, 1, 2, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(waiting(&store).await, ["client-message-1-queued"]);
    assert_eq!(unread().await, ["What was said before."]);

    provider_is_up(&store, 2, 1).await;
    store
        .prepare_queued_agent_turn(&session(), &runtime(2), 170)
        .await
        .unwrap()
        .expect("the message waits again");
    acknowledge(&store, 2, "client-message-1-queued").await;
    assert!(unread().await.is_empty());

    // That provider ends on it too, and the message is not given a third
    // time: the handover still goes with the next one.
    host_records(&store, 2, 2, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(2, 3, 2, 180))
        .await
        .unwrap();
    assert!(waiting(&store).await.is_empty());
    assert_eq!(unread().await, ["What was said before."]);
}

/// A provider that takes over a stopped turn reads the handover before what
/// the person wrote meanwhile, though that waited longer (#2857). On another
/// account of the same provider the person's message goes first (#5208).
#[tokio::test]
async fn the_persons_message_waits_for_the_handover_to_another_provider() {
    let provider = |id| dure_app::ProviderIdV1::new(id).unwrap();
    let limit = AgentTurnFailureReasonV1::UsageLimit;
    let elsewhere =
        AgentNoticeV1::provider_move(provider("claude"), provider("codex"), Some(limit));
    for (moved, first) in [
        (elsewhere, "client-handover"),
        (AgentNoticeV1::account_move(limit), "client-message-1"),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("handover-first.sqlite")).await;
        provider_is_up(&store, 1, 1).await;
        store
            .enqueue_agent_turn(&start_turn(), Some(dure_app::AgentInputOriginV1::Person))
            .await
            .unwrap();
        store
            .queue_agent_input(
                &notice_input("client-handover", "What was said before."),
                None,
                dure_app::AgentQueuedInputRouteV1::First(&moved),
            )
            .await
            .unwrap();
        let began = store
            .prepare_queued_agent_turn(&session(), &runtime(1), 111)
            .await
            .unwrap()
            .expect("a message begins a turn");
        assert_eq!(began.intent.client_message_id, id(first));
    }
}

/// A provider that takes over a stopped turn is given the handover in a turn of
/// its own. Where it refuses that one, or ends without reading it, the agent
/// knows nothing of the work: the handover goes with the next message, once.
#[tokio::test]
async fn a_handover_whose_own_turn_was_not_read_goes_with_the_next_message() {
    let provider = |id| dure_app::ProviderIdV1::new(id).unwrap();
    let limit = AgentTurnFailureReasonV1::UsageLimit;
    let moved = AgentNoticeV1::provider_move(provider("claude"), provider("codex"), Some(limit));
    const TOLD: &str = "What was said before.";
    for (state, killed) in [
        (AgentTurnEffectStateV1::Failed, false),
        (AgentTurnEffectStateV1::Accepted, true),
        (AgentTurnEffectStateV1::Accepted, false),
    ] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("handover-refused.sqlite")).await;
        let unread = async |input| store.unread_handovers(&session(), input).await.unwrap();
        provider_is_up(&store, 1, 1).await;
        store
            .queue_agent_input(
                &notice_input("client-handover", TOLD),
                None,
                dure_app::AgentQueuedInputRouteV1::First(&moved),
            )
            .await
            .unwrap();
        store
            .prepare_queued_agent_turn(&session(), &runtime(1), 111)
            .await
            .unwrap()
            .expect("the handover begins a turn");
        // On its way, it doesn't go with itself.
        assert!(unread(TOLD).await.is_empty());
        assert!(unread("").await.is_empty());

        let receipt = json!({ "accepted": state == AgentTurnEffectStateV1::Accepted });
        settle(&store, 1, "client-handover", state.clone(), receipt).await;
        if killed {
            host_records(&store, 1, 2, exited(KILLED)).await;
            store
                .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
                .await
                .unwrap();
            assert_eq!(waiting(&store).await, ["client-handover-queued"]);
        }
        let read = state == AgentTurnEffectStateV1::Accepted && !killed;
        let expected: &[&str] = if read { &[] } else { &[TOLD] };
        assert_eq!(unread("Go on.").await, expected, "{state:?}");
        assert!(unread(TOLD).await.is_empty());
        if killed {
            // It is given again by itself, and read.
            provider_is_up(&store, 2, 1).await;
            store
                .prepare_queued_agent_turn(&session(), &runtime(2), 170)
                .await
                .unwrap()
                .expect("the handover waits again");
            acknowledge(&store, 2, "client-handover-queued").await;
            assert!(unread("Go on.").await.is_empty());
        }
    }
}

/// A handover whose answer was lost is given again with a note ahead of it, and
/// one of a later move holds the one before. Either way it is said once.
#[tokio::test]
async fn a_handover_that_holds_an_earlier_one_is_said_alone() {
    let provider = |id| dure_app::ProviderIdV1::new(id).unwrap();
    let limit = AgentTurnFailureReasonV1::UsageLimit;
    let moved = AgentNoticeV1::provider_move(provider("claude"), provider("codex"), Some(limit));
    const TOLD: &str = "What was said before.";
    const LATER: &str = "What was said since.\n\nWhat was said before.";
    for lost in [true, false] {
        let root = TempDir::new().unwrap();
        let store = provision(&root.path().join("handover-in-another.sqlite")).await;
        let unread = async |input: &str| store.unread_handovers(&session(), input).await.unwrap();
        let gives = async |message: &str, text: &str| {
            store
                .queue_agent_input(
                    &notice_input(message, text),
                    None,
                    dure_app::AgentQueuedInputRouteV1::First(&moved),
                )
                .await
                .unwrap();
        };
        let begins = async |at_ms| {
            store
                .prepare_queued_agent_turn(&session(), &runtime(1), at_ms)
                .await
                .unwrap()
                .expect("a handover begins a turn")
                .intent
        };
        let fails = async |message: &str, code: &str| {
            let receipt = json!({ "errorCode": code });
            settle(&store, 1, message, AgentTurnEffectStateV1::Failed, receipt).await;
        };
        provider_is_up(&store, 1, 1).await;
        gives("client-handover", TOLD).await;
        begins(111).await;
        let again = if lost {
            fails(
                "client-handover",
                dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
            )
            .await;
            begins(120).await
        } else {
            fails("client-handover", "provider_failed").await;
            assert_eq!(unread("Go on.").await, [TOLD]);
            gives("client-handover-2", LATER).await;
            begins(120).await
        };
        assert!(again.input.contains(TOLD) && again.input != TOLD);
        // The first one is unread, and goes with this turn already.
        assert!(unread(&again.input).await.is_empty(), "lost: {lost}");
        let message = again.client_message_id.as_str();
        fails(message, dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE).await;
        assert_eq!(unread("Go on.").await, [again.input], "lost: {lost}");
    }
}

/// The person deletes the message that waits again, so another one is the
/// first the new provider reads (#2857).
#[tokio::test]
async fn a_resting_handover_outlives_the_message_it_went_with() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("resting-handover-deleted.sqlite")).await;
    let provider = |id| dure_app::ProviderIdV1::new(id).unwrap();
    let moved = AgentNoticeV1::provider_move(provider("claude"), provider("codex"), None);
    let handover = notice_input("client-handover", "What was said before.");
    store
        .enqueue_agent_turn_from(&handover, None, Some(&moved))
        .await
        .unwrap();
    assert!(
        store
            .take_resting_handover(&session(), &runtime(1), 111)
            .await
            .unwrap()
    );
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    host_records(&store, 1, 1, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    store
        .cancel_queued_agent_turn(
            &AgentCancelQueuedTurnV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: session(),
                client_message_id: id("client-message-1-queued"),
                notice_revision: None,
            },
            170,
        )
        .await
        .unwrap();
    assert!(waiting(&store).await.is_empty());
    assert_eq!(
        store.unread_handovers(&session(), "").await.unwrap(),
        ["What was said before."]
    );
}

/// Every turn's start asks for the handovers, so a long conversation is not
/// read whole for them: its last turn comes from an index, and only what
/// stands after that turn's start is read.
#[tokio::test]
async fn a_long_conversation_is_not_read_whole_for_its_handovers() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("resting-handover-plan.sqlite")).await;
    let provider = |id| dure_app::ProviderIdV1::new(id).unwrap();
    let moved = AgentNoticeV1::provider_move(provider("claude"), provider("codex"), None);
    let handover = notice_input("client-handover", "What was said before.");
    store
        .enqueue_agent_turn_from(&handover, None, Some(&moved))
        .await
        .unwrap();
    store
        .take_resting_handover(&session(), &runtime(1), 111)
        .await
        .unwrap();
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    acknowledge(&store, 1, "client-message-1").await;
    // Whoever reads a row before the turn finds it corrupt.
    let corrupt = sqlx::query(
        "UPDATE agent_timeline_rows SET body_json = '{' \
         WHERE client_message_id = 'client-handover' AND body_type = 'notice'",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    assert_eq!(corrupt.rows_affected(), 1);
    let unread = store.unread_handovers(&session(), "").await.unwrap();
    assert!(unread.is_empty());

    let mut connection = store.pool.acquire().await.unwrap();
    for (query, expected) in [
        (
            crate::agent_queue::ACCEPTED_START,
            "agent_timeline_rows_lifecycle (interaction_session_id=? AND timeline_epoch=? \
             AND lifecycle_state=? AND sequence>? AND sequence<?)",
        ),
        (
            crate::agent_queue::HANDOVERS,
            "(interaction_session_id=? AND timeline_epoch=? AND sequence>?)",
        ),
    ] {
        let plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {query}")))
            .fetch_all(&mut *connection)
            .await
            .unwrap();
        let steps: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
        assert!(
            steps.iter().any(|step| step.contains(expected)),
            "{steps:?}"
        );
        assert!(
            !steps
                .iter()
                .any(|step| step.contains("SCAN") || step.contains("TEMP B-TREE")),
            "{steps:?}"
        );
    }
}

#[tokio::test]
async fn cut_turn_does_not_return_a_moved_result_to_the_old_parent() {
    let root = TempDir::new().unwrap();
    let (store, _, _) = cut_with_move(&root, true).await;
    assert!(waiting(&store).await.is_empty());
}

async fn pending_start(root: &TempDir) -> SqliteDomainStore {
    use super::super::child_result_notices::{notice, spawn_worker};
    let store = provision(&root.path().join("refused-start.sqlite")).await;
    spawn_worker(&store, "work-5", false).await;
    store
        .put_child_result_notices(&[notice("work-5", Some("first"))])
        .await
        .unwrap();
    store
        .enqueue_agent_turn(&notice_input("first", "Result"), None)
        .await
        .unwrap();
    store
        .prepare_queued_agent_turn(&session(), &runtime(1), 111)
        .await
        .unwrap()
        .unwrap();
    store
}

async fn refuse_start(store: &SqliteDomainStore) {
    settle(
        store,
        1,
        "first",
        AgentTurnEffectStateV1::Failed,
        json!({"errorCode": "turn_busy"}),
    )
    .await;
}

#[tokio::test]
async fn an_unconfirmed_start_does_not_unhear_a_child_result() {
    let root = TempDir::new().unwrap();
    let store = pending_start(&root).await;
    let mut heard = store.child_result_notices(&session()).await.unwrap();
    assert!(heard[0].heard_part.is_some());
    settle(
        &store,
        1,
        "first",
        AgentTurnEffectStateV1::Failed,
        json!({"errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE}),
    )
    .await;
    heard[0].heard_part.as_mut().unwrap().input_id = id("first-queued");
    heard[0].updated_at_ms = 115;
    assert_eq!(store.child_result_notices(&session()).await.unwrap(), heard);
    assert!(
        store
            .refused_child_result_start(&session())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn an_unreadable_notice_does_not_keep_a_refused_start_from_being_recorded() {
    let root = TempDir::new().unwrap();
    let store = pending_start(&root).await;
    sqlx::query(
        "INSERT INTO child_result_notices(operation_id,interaction_session_id,record_json) \
         VALUES('work-6',?1,'{\"newer\":true}')",
    )
    .bind(session().as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    refuse_start(&store).await;
    let effect = store
        .agent_input_effect(&session(), &id("first"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, AgentTurnEffectStateV1::Failed);
}

#[tokio::test]
async fn a_refused_start_does_not_replace_a_newer_result() {
    let root = TempDir::new().unwrap();
    let store = pending_start(&root).await;
    let mut newer = store
        .child_result_notices(&session())
        .await
        .unwrap()
        .remove(0);
    let mut pending = newer.heard_part.clone().unwrap();
    pending.input_id = id("second");
    pending.marker = "turn_completed:work-5:2".into();
    pending.markdown = "Second result".into();
    newer.pending = Some(pending);
    store
        .put_child_result_notices(std::slice::from_ref(&newer))
        .await
        .unwrap();
    refuse_start(&store).await;
    assert_eq!(
        store.child_result_notices(&session()).await.unwrap(),
        [newer]
    );
    assert!(waiting(&store).await.is_empty());
}

#[tokio::test]
async fn a_refused_start_transfers_the_moved_workers_result_once() {
    let root = TempDir::new().unwrap();
    let store = pending_start(&root).await;
    sqlx::query(
        "INSERT INTO agent_notice_parents(agent_id,parent_id) VALUES('agent-work-5','next')",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    refuse_start(&store).await;
    refuse_start(&store).await;
    let part = store
        .child_result_notices(&session())
        .await
        .unwrap()
        .remove(0);
    assert_eq!(part.pending, None);
    assert_eq!(part.heard, None);
    assert!(waiting(&store).await.is_empty());
    let transfers = store.waiting_child_results().await.unwrap();
    assert_eq!(transfers.len(), 1);
    assert_eq!(transfers[0].0.marker, "turn_completed:work-5:1");
}

#[tokio::test]
async fn a_cut_turn_keeps_both_notices_after_a_newer_result_was_heard() {
    use super::super::child_result_notices::{notice, spawn_worker};
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("two-notices.sqlite")).await;
    spawn_worker(&store, "work-5", false).await;
    for (index, input) in ["first", "second"].into_iter().enumerate() {
        let mut part = notice("work-5", Some(input));
        let pending = part.pending.as_mut().unwrap();
        pending.marker = format!("turn_completed:work-5:{index}");
        pending.markdown = format!("Result {input}.");
        store.put_child_result_notices(&[part]).await.unwrap();
        store
            .enqueue_agent_turn(&notice_input(input, input), None)
            .await
            .unwrap();
        if index == 0 {
            store
                .prepare_queued_agent_turn(&session(), &runtime(1), 111)
                .await
                .unwrap()
                .unwrap();
        } else {
            store
                .prepare_queued_agent_steer(&session(), &runtime(1), 120)
                .await
                .unwrap()
                .unwrap();
        }
        acknowledge(&store, 1, input).await;
    }
    host_records(&store, 1, 1, exited(KILLED)).await;
    store
        .replace_agent_interaction_runtime(&replacement(1, 2, 1, 160))
        .await
        .unwrap();
    assert_eq!(waiting(&store).await, ["first-queued", "second-queued"]);
    let queue = tail(&store).await.queued_inputs.inputs;
    assert!(queue[0].preview.contains("Result first."));
    assert!(queue[1].preview.contains("Result second."));
}
