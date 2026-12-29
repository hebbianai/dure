use super::message_repeats::{Inbox, sender};
use super::*;
use agent_orchestration::contract::{
    DeliveryProgressGuidance, DeliveryReceipt, SenderBacklog, UNREAD_WAKE_REASON,
};
use agent_orchestration::domain::{SenderAgentRef, SenderSelector, WakeEffectRef};

fn lead() -> Option<agent_orchestration::domain::InteractionSender> {
    sender(Some("agent-lead"), None)
}

fn effect(name: &str) -> WakeEffectRef {
    reference(name, WakeEffectRef::new)
}

/// Requests, claims and writes `delivery`'s wake, the prompt recorded at
/// `at_ms + 2`.
async fn write(inbox: &Inbox, delivery: &DeliveryReceipt, at_ms: i64) {
    for (step, at) in [
        (DeliveryWakeTransition::Request, at_ms),
        (DeliveryWakeTransition::Claim, at_ms + 1),
        (
            DeliveryWakeTransition::Triggered {
                effect_ref: effect("wake-effect-terminal"),
            },
            at_ms + 2,
        ),
    ] {
        assert!(inbox.wake(delivery, step, at).await.applied);
    }
}

/// Requests and claims `delivery`'s wake, then queues it behind the earlier
/// wake its claim reported unread.
async fn ride(inbox: &Inbox, delivery: &DeliveryReceipt, at_ms: i64) -> Option<i64> {
    assert!(
        inbox
            .wake(delivery, DeliveryWakeTransition::Request, at_ms)
            .await
            .applied
    );
    let claim = inbox
        .wake(delivery, DeliveryWakeTransition::Claim, at_ms + 1)
        .await;
    assert!(claim.applied);
    let queued = DeliveryWakeTransition::QueuedUntilNextTurn {
        reason_code: reference(UNREAD_WAKE_REASON, WakeReasonCode::new),
    };
    assert!(inbox.wake(delivery, queued, at_ms + 2).await.applied);
    claim.backlog.unwrap().unread_wake_at_ms
}

#[tokio::test]
async fn a_claim_reports_the_written_wake_whose_read_returns_its_message_too() {
    let inbox = Inbox::new();
    let first = inbox.send("first", lead(), "One.", 1_000).await;
    write(&inbox, &first, 1_010).await;
    let second = inbox.send("second", lead(), "Two.", 1_100).await;
    assert_eq!(
        ride(&inbox, &second, 1_110).await,
        Some(1_012),
        "the first wake is written and its Event unread"
    );
    let progress = inbox.progress("second").await;
    assert_eq!(
        progress.deliveries[0].guidance,
        DeliveryProgressGuidance::AwaitInboxRead,
        "the read the first wake starts covers it"
    );

    // The worker reads both: the first wake did what the second's would.
    let read = inbox
        .service
        .read_events(inbox.worker_read(None))
        .await
        .unwrap();
    assert_eq!(read.events.len(), 2);
    assert!(
        !inbox
            .wake(&second, DeliveryWakeTransition::Claim, 1_200)
            .await
            .applied,
        "a wake whose Message was read with the earlier one has nothing to claim"
    );

    // A Message after that read gets a wake of its own, and the one already
    // read neither waits behind it nor is covered by its digest.
    let third = inbox.send("third", lead(), "Three.", 1_300).await;
    assert!(
        inbox
            .wake(&third, DeliveryWakeTransition::Request, 1_310)
            .await
            .applied
    );
    let backlog = inbox
        .wake(&third, DeliveryWakeTransition::Claim, 1_320)
        .await
        .backlog
        .unwrap();
    assert_eq!(
        backlog.unread_wake_at_ms, None,
        "every written wake was read"
    );
    assert_eq!(
        backlog.held,
        vec![SenderBacklog {
            sender: SenderSelector::Agent(reference("agent-lead", SenderAgentRef::new)),
            messages: 1,
        }],
        "only the claimed wake waits behind the prompt"
    );
    let digest = DeliveryWakeTransition::TriggeredDigest {
        effect_ref: effect("wake-effect-digest"),
        through: backlog.through,
    };
    assert!(inbox.wake(&third, digest, 1_330).await.applied);
    assert_eq!(
        inbox.wake_reason("second").await.as_deref(),
        Some(UNREAD_WAKE_REASON)
    );
}

#[tokio::test]
async fn a_message_the_earlier_read_left_unread_claims_its_own_wake() {
    let inbox = Inbox::new();
    let first = inbox.send("first", lead(), "One.", 1_000).await;
    write(&inbox, &first, 1_010).await;
    let second = inbox.send("second", lead(), "Two.", 1_100).await;
    ride(&inbox, &second, 1_110).await;

    let mut one = inbox.worker_read(None);
    one.limit = 1;
    let read = inbox.service.read_events(one).await.unwrap();
    assert_eq!(read.events.len(), 1);
    let claim = inbox
        .wake(&second, DeliveryWakeTransition::Claim, 1_200)
        .await;
    assert!(claim.applied, "the second Message is still unread");
    assert_eq!(claim.backlog.unwrap().unread_wake_at_ms, None);
}

#[tokio::test]
async fn a_wake_on_its_way_counts_as_written() {
    let inbox = Inbox::new();
    let first = inbox.send("first", lead(), "One.", 1_000).await;
    for (step, at) in [
        (DeliveryWakeTransition::Request, 1_010),
        (DeliveryWakeTransition::Claim, 1_020),
    ] {
        assert!(inbox.wake(&first, step, at).await.applied);
    }
    let second = inbox.send("second", lead(), "Two.", 1_100).await;
    assert_eq!(ride(&inbox, &second, 1_110).await, Some(1_020));
}

/// A held wake of a Message already read, but not acknowledged, is retried
/// as before: it never waits for a later wake's read, since a wake that
/// waits is held only until its Event is read.
#[tokio::test]
async fn a_held_wake_of_a_message_already_read_never_waits_for_a_later_wake() {
    let inbox = Inbox::new();
    let held = inbox.send("held", lead(), "One.", 1_000).await;
    inbox.hold(&held, 1_010).await;
    let read = inbox
        .service
        .read_events(inbox.worker_read(None))
        .await
        .unwrap();
    assert_eq!(read.events.len(), 1);
    let later = inbox.send("later", lead(), "Two.", 1_100).await;
    write(&inbox, &later, 1_110).await;

    let claim = inbox
        .wake(&held, DeliveryWakeTransition::Claim, 1_200)
        .await;
    assert!(
        claim.applied,
        "a read, unacknowledged Message keeps its retry"
    );
    assert_eq!(claim.backlog.unwrap().unread_wake_at_ms, None);
}

#[tokio::test]
async fn intentional_wake_holds_are_neither_stalls_nor_unsent_prompts_and_end_on_read() {
    let inbox = Inbox::new();
    for (id, reason) in [
        ("first", "batched_until_digest"),
        ("second", "quiet_until_next_wake"),
    ] {
        let delivery = inbox.send(id, lead(), id, 1000).await;
        for transition in [
            DeliveryWakeTransition::Request,
            DeliveryWakeTransition::Claim,
            DeliveryWakeTransition::QueuedUntilNextTurn {
                reason_code: reference(reason, WakeReasonCode::new),
            },
        ] {
            let outcome = inbox.wake(&delivery, transition, 1100).await;
            assert!(outcome.applied);
            if let Some(backlog) = outcome.backlog {
                assert_eq!(
                    backlog
                        .held
                        .iter()
                        .map(|sender| sender.messages)
                        .sum::<usize>(),
                    1
                );
            }
        }
        assert_eq!(
            inbox.progress(id).await.deliveries[0].guidance,
            DeliveryProgressGuidance::AwaitInboxRead
        );
    }
    let read = inbox
        .service
        .read_events(inbox.worker_read(None))
        .await
        .unwrap();
    assert_eq!(read.events.len(), 2);
    for id in ["first", "second"] {
        let delivery = &inbox.progress(id).await.deliveries[0].delivery;
        assert!(
            !inbox
                .wake(delivery, DeliveryWakeTransition::Claim, 1200)
                .await
                .applied
        );
    }
}
