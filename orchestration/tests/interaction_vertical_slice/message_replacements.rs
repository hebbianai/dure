use super::message_repeats::{Inbox, sender};
use super::*;
use agent_orchestration::contract::{
    DeliveryProgressGuidance, REPLACED_WAKE_REASON, SUPERSEDED_WAKE_REASON,
};
use agent_orchestration::domain::InteractionSender;

fn keyed(agent: Option<&str>, label: Option<&str>, key: &str) -> Option<InteractionSender> {
    Some(InteractionSender {
        replace_key: Some(key.into()),
        ..sender(agent, label).unwrap()
    })
}

fn build_status() -> Option<InteractionSender> {
    keyed(Some("agent-lead"), None, "build-status")
}

#[tokio::test]
async fn the_next_message_of_a_replace_key_takes_over_the_held_wake_of_the_one_it_replaces() {
    let inbox = Inbox::new();
    let first = inbox
        .send("build-1", build_status(), "Building: 10%.", 1_000)
        .await;
    inbox.hold(&first, 1_010).await;
    let held = inbox.progress("build-1").await.deliveries[0]
        .delivery
        .wake
        .clone();

    let second = inbox
        .send("build-2", build_status(), "Building: 60%.", 2_000)
        .await;
    assert_eq!(
        second.wake, held,
        "the open moves the held wake as it is, whatever the newer one says"
    );
    assert_eq!(
        inbox.wake_reason("build-1").await.as_deref(),
        Some(REPLACED_WAKE_REASON)
    );
    let older = inbox.progress("build-1").await;
    assert_eq!(
        older.deliveries[0].guidance,
        DeliveryProgressGuidance::AwaitInboxRead
    );
    assert!(
        !inbox
            .wake(&first, DeliveryWakeTransition::Claim, 2_100)
            .await
            .applied,
        "no retry writes a replaced wake"
    );
    assert!(
        inbox
            .wake(&second, DeliveryWakeTransition::Claim, 2_100)
            .await
            .applied
    );
    let still_held = DeliveryWakeTransition::QueuedUntilNextTurn {
        reason_code: reference("hmux_input_draft_pending", WakeReasonCode::new),
    };
    assert!(inbox.wake(&second, still_held, 2_200).await.applied);

    // An exact repeat in the same stream is still a repeat.
    let third = inbox
        .send("build-3", build_status(), "Building: 60%.", 3_000)
        .await;
    assert_eq!(
        inbox.wake_reason("build-2").await.as_deref(),
        Some(SUPERSEDED_WAKE_REASON)
    );
    assert_eq!(third.wake.unwrap().updated_at_ms, 2_200);

    // Nothing is deleted or marked read: the worker reads every one.
    let read = inbox
        .service
        .read_events(inbox.worker_read(None))
        .await
        .unwrap();
    assert_eq!(read.events.len(), 3);
    let record = inbox
        .service
        .get(inbox.author_read("build-1"))
        .await
        .unwrap();
    assert_eq!(record.common().sender, build_status());
    assert_eq!(record.common().description_markdown, "Building: 10%.");
}

#[tokio::test]
async fn only_the_same_resolved_sender_with_the_same_replace_key_replaces() {
    let inbox = Inbox::new();
    let first = inbox
        .send(
            "first",
            keyed(Some("agent-lead"), Some("nightly"), "build-status"),
            "Building: 10%.",
            1_000,
        )
        .await;
    inbox.hold(&first, 1_010).await;
    for (id, other) in [
        (
            "other-key",
            keyed(Some("agent-lead"), Some("nightly"), "test-status"),
        ),
        ("no-key", sender(Some("agent-lead"), Some("nightly"))),
        (
            "other-agent",
            keyed(Some("agent-reviewer"), Some("nightly"), "build-status"),
        ),
        (
            "other-label",
            keyed(Some("agent-lead"), Some("hourly"), "build-status"),
        ),
        ("label-only", keyed(None, Some("nightly"), "build-status")),
        ("key-only", keyed(None, None, "build-status")),
    ] {
        inbox.send(id, other, "Building: 60%.", 2_000).await;
        assert_eq!(
            inbox.wake_reason("first").await.as_deref(),
            Some("hmux_input_draft_pending"),
            "{id} does not replace the first message"
        );
    }

    let label_only = inbox
        .send(
            "label-only-again",
            keyed(None, Some("nightly"), "build-status"),
            "Building: 70%.",
            3_000,
        )
        .await;
    inbox.hold(&label_only, 3_010).await;
    inbox
        .send(
            "label-only-third",
            keyed(None, Some("nightly"), "build-status"),
            "Building: 80%.",
            4_000,
        )
        .await;
    assert_eq!(
        inbox.wake_reason("label-only-again").await.as_deref(),
        Some("hmux_input_draft_pending"),
        "a key without a resolved Agent never replaces"
    );
}

#[test]
fn a_replace_key_is_recorded_by_the_service_and_bounded_like_a_label() {
    let mut request = serde_json::to_value(decision_request(&target())).unwrap();
    request["sender"] = serde_json::json!({ "replaceKey": "build-status" });
    assert!(
        serde_json::from_value::<OpenInteractionRequest>(request).is_err(),
        "a request cannot name a replace key"
    );

    let mut open = decision_request(&target());
    open.sender = keyed(Some("agent-lead"), None, &"k".repeat(257));
    assert!(open.validate().is_err());
    open.sender = keyed(Some("agent-lead"), None, "build\nstatus");
    assert!(open.validate().is_err());
    open.sender = keyed(Some("agent-lead"), None, "");
    assert!(open.validate().is_err());
    open.sender = keyed(None, None, "build-status");
    open.validate().unwrap();
    assert_eq!(
        serde_json::to_value(&open.sender).unwrap(),
        serde_json::json!({ "replaceKey": "build-status" })
    );
}
