use super::message_repeats::{Inbox, sender};
use super::*;
use agent_orchestration::contract::{
    DeliveryProgressGuidance, DeliveryState, REPLACED_WAKE_REASON, SUPERSEDED_WAKE_REASON,
};
use agent_orchestration::domain::InteractionSender;
use agent_orchestration::ports::state::StoreState;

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

fn request_state() -> StoreState {
    message_state(build_status())
}

/// One Message from `sender` in the worker's inbox, unread.
fn message_state(sender: Option<InteractionSender>) -> StoreState {
    let mut dispatch = dispatch(&target());
    dispatch.worker_endpoint.wake_capability = Some(capability("capability.wake.worker"));
    let mut state = StoreState::seeded(vec![dispatch]).unwrap();
    let mut request = decision_request(&target());
    let mut common = request.interaction.common().clone();
    common.author = participant("participant.coordinator");
    common.audience = audience(vec![(
        "participant.worker.reviewer",
        "capability.inbox.worker",
        vec!["capability.inbox.worker"],
    )]);
    request.interaction = InteractionDraft::Message {
        common,
        purpose: MessagePurpose::Update,
    };
    request.sender = sender;
    state.open(request, "a".repeat(64)).unwrap();
    state
}

/// A Message its sender deleted says only that from then on, whether or not
/// its recipient listed it: a read of Events gives no words. Its wake stays
/// as it is, saying so again changes nothing, and a keyed request is
/// settled, not withdrawn.
#[test]
fn a_message_its_sender_deleted_says_only_that() {
    let withdraw = |state: &mut StoreState, expected: &InteractionRecord| {
        let title = "Message taken back".to_owned();
        let withdrawn = state.withdraw_message(expected, title, "It is gone.".into());
        withdrawn.unwrap()
    };
    let mut request = request_state();
    let child_request = request.interactions[0].clone();
    assert!(!withdraw(&mut request, &child_request));
    assert_eq!(request.interactions[0], child_request);

    let mut state = message_state(sender(Some("agent-lead"), None));
    let original = state.interactions[0].clone();
    let mut listed = state.clone();
    listed
        .read_events(Inbox::new().worker_read(None), None)
        .unwrap();
    assert!(withdraw(&mut listed, &original));
    let said = listed.interactions[0].common();
    assert_eq!(said.description_markdown, "It is gone.");

    assert!(transition(&mut state, DeliveryWakeTransition::Request));
    let wake = state.deliveries[0].receipt.wake.clone();
    assert!(wake.is_some());
    assert!(withdraw(&mut state, &original));
    let said = state.interactions[0].clone();
    assert_eq!(said.common().title, "Message taken back");
    assert_eq!(said.common().description_markdown, "It is gone.");
    assert_eq!(said.common().revision.get(), 2);
    assert_eq!(state.deliveries[0].receipt.wake, wake);
    // The record that was read is not the one in the inbox any more, and
    // the one that is says so already.
    assert!(!withdraw(&mut state, &original));
    assert!(!withdraw(&mut state, &said));
    assert_eq!(state.interactions[0], said);
}

fn transition(state: &mut StoreState, transition: DeliveryWakeTransition) -> bool {
    state
        .transition_delivery_wake(TransitionDeliveryWakeRequest {
            schema_version: INTERACTION_SCHEMA_VERSION,
            authority: target().authority,
            receipt_id: state.deliveries[0].receipt.receipt_id.clone(),
            endpoint_fence: endpoint_fence(&target()),
            wake_capability: Some(capability("capability.wake.worker")),
            transition,
            transitioned_at_ms: 2_000,
        })
        .unwrap()
        .applied
}

fn settle(state: &mut StoreState, expected: &InteractionRecord) -> bool {
    state
        .settle_unread_message(
            expected,
            "Answered".into(),
            "No longer pending.".into(),
            2_000,
        )
        .unwrap()
}

#[test]
fn settlement_supersedes_only_wakes_that_have_not_started() {
    use DeliveryWakeTransition::*;
    let written = Triggered {
        effect_ref: reference("prompt-1", WakeEffectRef::new),
    };
    let held = QueuedUntilNextTurn {
        reason_code: reference("hmux_input_draft_pending", WakeReasonCode::new),
    };
    for steps in [
        vec![],
        vec![Request],
        vec![Request, Claim],
        vec![Request, Claim, held.clone()],
        vec![Request, Claim, written.clone()],
    ] {
        let mut state = request_state();
        let expected = state.interactions[0].clone();
        for step in steps {
            assert!(transition(&mut state, step));
        }
        let before = state.deliveries[0].receipt.clone();
        assert!(settle(&mut state, &expected));
        state.validate().unwrap();
        let message = state.interactions[0].common();
        assert_eq!(message.revision, Revision::INITIAL.checked_next().unwrap());
        assert_eq!(message.title, "Answered");
        assert_eq!(message.description_markdown, "No longer pending.");
        assert_eq!(message.sender, build_status());
        assert!(!settle(&mut state, &expected));
        assert!(!transition(&mut state, Request));
        assert!(!transition(&mut state, Claim));
        let after = &state.deliveries[0].receipt;
        assert_eq!(after.state, DeliveryState::Queued);
        match before.wake.as_ref().map(|wake| wake.state) {
            Some(DeliveryWakeState::Triggered) => assert_eq!(*after, before),
            Some(DeliveryWakeState::Uncertain) => {
                assert_eq!(*after, before);
                let mut refused = state.clone();
                assert!(transition(&mut refused, held.clone()));
                assert!(!transition(&mut refused, Claim));
                assert!(transition(&mut state, written.clone()));
                assert_eq!(
                    state.deliveries[0].receipt.wake.as_ref().unwrap().state,
                    DeliveryWakeState::Triggered
                );
            }
            _ => assert!(after.wake.as_ref().unwrap().superseded()),
        }
    }
}

#[test]
fn settlement_requires_the_same_unread_message_sender_key_and_revision() {
    let mut state = request_state();
    let original = state.interactions[0].clone();
    for change in [
        "sender",
        "key",
        "revision",
        "id",
        "missing key",
        "unresolved",
    ] {
        let mut changed = original.clone();
        let InteractionRecord::Message { common, .. } = &mut changed else {
            unreachable!()
        };
        match change {
            "sender" => common.sender = keyed(Some("other"), None, "build-status"),
            "key" => common.sender = keyed(Some("agent-lead"), None, "other"),
            "id" => common.id = reference("other", InteractionId::new),
            "revision" => common.revision = common.revision.checked_next().unwrap(),
            "missing key" => common.sender = sender(Some("agent-lead"), None),
            _ => common.sender = keyed(None, None, "build-status"),
        }
        let mut stale = state.clone();
        stale.interactions[0] = changed.clone();
        assert!(!settle(&mut stale, &original), "{change}");
        if matches!(change, "missing key" | "unresolved") {
            assert!(!settle(&mut stale, &changed), "{change}");
        }
        assert_eq!(stale.interactions[0], changed);
        assert!(stale.deliveries[0].receipt.wake.is_none());
    }
    let inbox = Inbox::new();
    state.read_events(inbox.worker_read(None), None).unwrap();
    assert_eq!(state.deliveries[0].receipt.state, DeliveryState::Observed);
    assert!(!settle(&mut state, &original));
    assert_eq!(state.interactions[0], original);
    assert!(state.deliveries[0].receipt.wake.is_none());
}

#[test]
fn a_reopened_request_can_be_claimed_and_settled_again() {
    use DeliveryWakeTransition::*;
    let mut state = request_state();
    let original = state.interactions[0].clone();
    assert!(settle(&mut state, &original));
    let closed = state.interactions[0].clone();
    let reopen = |state: &mut StoreState| {
        state
            .reopen_unread_message(
                &closed,
                original.common().title.clone(),
                original.common().description_markdown.clone(),
            )
            .unwrap()
    };
    let mut read = state.clone();
    read.read_events(Inbox::new().worker_read(None), None)
        .unwrap();
    assert!(!reopen(&mut read));
    assert_eq!(read.interactions[0], closed);
    assert!(reopen(&mut state));
    assert!(!reopen(&mut state));
    let open = state.interactions[0].clone();
    assert_eq!(open.common().revision.get(), 3);
    assert!(state.settled_message_cursors().is_empty());
    assert!(transition(&mut state, Request));
    assert!(transition(&mut state, Claim));
    assert!(!settle(&mut state, &original));
    assert!(settle(&mut state, &open));
    assert_eq!(state.interactions[0].common().revision.get(), 4);
    assert_eq!(state.settled_message_cursors().len(), 1);
    assert!(transition(
        &mut state,
        QueuedUntilNextTurn {
            reason_code: reference("hmux_input_draft_pending", WakeReasonCode::new)
        }
    ));
    assert!(!transition(&mut state, Claim));
    state.validate().unwrap();
}

#[tokio::test]
async fn opening_a_sibling_request_leaves_the_first_wake_in_place() {
    let inbox = Inbox::new();
    let from = keyed(Some("agent-child"), None, "dure.child-request.run");
    let q = inbox
        .send("message.child-result.q", from.clone(), "Question", 1_000)
        .await;
    inbox.hold(&q, 1_010).await;
    let p = inbox
        .send("message.child-result.p", from, "Permission", 2_000)
        .await;
    assert!(p.wake.is_none());
    assert_eq!(
        inbox.wake_reason("message.child-result.q").await.as_deref(),
        Some("hmux_input_draft_pending")
    );
    assert!(
        inbox
            .wake(&q, DeliveryWakeTransition::Claim, 2_010)
            .await
            .applied
    );
}
