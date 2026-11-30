use super::*;
use agent_orchestration::contract::{
    DeliveryProgressGuidance, DeliveryReceipt, InteractionProgressReceipt, SUPERSEDED_WAKE_REASON,
};
use agent_orchestration::domain::{InteractionSender, SenderAgentRef};

fn sender(agent: Option<&str>, label: Option<&str>) -> Option<InteractionSender> {
    Some(InteractionSender {
        agent: agent.map(|agent| reference(agent, SenderAgentRef::new)),
        label: label.map(Into::into),
    })
}

/// A worker whose wake its Dispatch grants, and the Messages sent to it.
struct Inbox {
    service: InteractionService,
    target: InteractionTarget,
}

impl Inbox {
    fn new() -> Self {
        let target = target();
        let mut dispatch = dispatch(&target);
        dispatch.worker_endpoint.wake_capability = Some(capability("capability.wake.worker"));
        Self {
            service: InteractionService::new(in_memory_store(vec![dispatch]).unwrap()),
            target,
        }
    }

    async fn send(
        &self,
        id: &str,
        sender: Option<InteractionSender>,
        body: &str,
        at_ms: i64,
    ) -> DeliveryReceipt {
        let opened = self
            .service
            .open(OpenInteractionRequest {
                schema_version: INTERACTION_SCHEMA_VERSION,
                idempotency_key: format!("open-{id}"),
                write_capability: capability("capability.open.interaction"),
                expected_dispatch_revision: Revision::INITIAL,
                opened_at_ms: at_ms,
                interaction: InteractionDraft::Message {
                    common: InteractionDraftCommon {
                        id: reference(id, InteractionId::new),
                        target: self.target.clone(),
                        author: participant("participant.coordinator"),
                        audience: audience(vec![(
                            "participant.worker.reviewer",
                            "capability.inbox.worker",
                            vec!["capability.inbox.worker"],
                        )]),
                        title: "[dure send · from lead]".into(),
                        description_markdown: body.into(),
                    },
                    purpose: MessagePurpose::Update,
                },
                sender,
            })
            .await
            .unwrap();
        assert_eq!(opened.deliveries.len(), 1);
        opened.deliveries[0].clone()
    }

    async fn wake(
        &self,
        delivery: &DeliveryReceipt,
        transition: DeliveryWakeTransition,
        at_ms: i64,
    ) -> TransitionDeliveryWakeReceipt {
        self.service
            .transition_delivery_wake(TransitionDeliveryWakeRequest {
                schema_version: INTERACTION_SCHEMA_VERSION,
                authority: self.target.authority.clone(),
                receipt_id: delivery.receipt_id.clone(),
                endpoint_fence: endpoint_fence(&self.target),
                wake_capability: Some(capability("capability.wake.worker")),
                transition,
                transitioned_at_ms: at_ms,
            })
            .await
            .unwrap()
    }

    /// Requests and claims a wake that unsent text at the worker's prompt
    /// then holds, as the Host refuses it.
    async fn hold(&self, delivery: &DeliveryReceipt, at_ms: i64) {
        let held = DeliveryWakeTransition::QueuedUntilNextTurn {
            reason_code: reference("hmux_input_draft_pending", WakeReasonCode::new),
        };
        for (step, at) in [
            (DeliveryWakeTransition::Request, at_ms),
            (DeliveryWakeTransition::Claim, at_ms + 1),
            (held, at_ms + 2),
        ] {
            assert!(self.wake(delivery, step, at).await.applied);
        }
    }

    async fn progress(&self, id: &str) -> InteractionProgressReceipt {
        self.service.progress(self.author_read(id)).await.unwrap()
    }

    fn author_read(&self, id: &str) -> GetInteractionRequest {
        GetInteractionRequest {
            schema_version: INTERACTION_SCHEMA_VERSION,
            authority: self.target.authority.clone(),
            interaction_id: reference(id, InteractionId::new),
            participant: participant("participant.coordinator"),
            read_capability: capability("capability.open.interaction"),
            endpoint_fence: None,
        }
    }

    async fn wake_reason(&self, id: &str) -> Option<String> {
        let progress = self.progress(id).await;
        progress.deliveries[0]
            .delivery
            .wake
            .as_ref()
            .and_then(|wake| wake.reason_code.as_ref())
            .map(|reason| reason.as_str().to_owned())
    }
}

#[tokio::test]
async fn an_exact_repeat_takes_over_the_held_wake_of_the_copy_it_repeats() {
    let inbox = Inbox::new();
    let lead = || sender(Some("agent-lead"), None);
    let first = inbox
        .send("status-1", lead(), "Still waiting.", 1_000)
        .await;
    inbox.hold(&first, 1_010).await;
    let held = inbox.progress("status-1").await.deliveries[0]
        .delivery
        .wake
        .clone();

    let repeat = inbox
        .send("status-2", lead(), "Still waiting.", 2_000)
        .await;
    assert_eq!(
        repeat.wake, held,
        "the open itself moves the held wake, with its reason and last attempt"
    );
    assert_eq!(
        inbox.wake_reason("status-1").await.as_deref(),
        Some(SUPERSEDED_WAKE_REASON)
    );
    let older = inbox.progress("status-1").await;
    assert_eq!(
        older.deliveries[0].guidance,
        DeliveryProgressGuidance::AwaitInboxRead,
        "the older copy waits in the inbox for the read its repeat wakes"
    );
    assert_eq!(
        older.deliveries[0]
            .delivery
            .wake
            .as_ref()
            .unwrap()
            .updated_at_ms,
        2_000
    );
    assert!(
        !inbox
            .wake(&first, DeliveryWakeTransition::Claim, 2_100)
            .await
            .applied,
        "no retry writes a superseded wake"
    );
    assert!(
        !inbox
            .wake(&repeat, DeliveryWakeTransition::Request, 2_050)
            .await
            .applied,
        "the newest copy already holds the wake"
    );
    assert!(
        inbox
            .wake(&repeat, DeliveryWakeTransition::Claim, 2_100)
            .await
            .applied,
        "a retry claims the moved wake for the newest copy"
    );
    let still_held = DeliveryWakeTransition::QueuedUntilNextTurn {
        reason_code: reference("hmux_input_draft_pending", WakeReasonCode::new),
    };
    assert!(inbox.wake(&repeat, still_held, 2_200).await.applied);
    let third = inbox
        .send("status-3", lead(), "Still waiting.", 3_000)
        .await;
    assert_eq!(
        inbox.wake_reason("status-2").await.as_deref(),
        Some(SUPERSEDED_WAKE_REASON)
    );
    let moved = third.wake.unwrap();
    assert_eq!(moved.state, DeliveryWakeState::QueuedUntilNextTurn);
    assert_eq!(moved.updated_at_ms, 2_200);

    // Nothing is deleted or marked read: the worker reads every copy.
    let read = inbox
        .service
        .read_events(ReadEventsRequest {
            schema_version: INTERACTION_SCHEMA_VERSION,
            authority: inbox.target.authority.clone(),
            target: Some(inbox.target.clone()),
            participant: participant("participant.worker.reviewer"),
            delivery_capability: capability("capability.inbox.worker"),
            endpoint_fence: Some(endpoint_fence(&inbox.target)),
            after: EventCursor::BEGINNING,
            acknowledgement: None,
            limit: 10,
        })
        .await
        .unwrap();
    assert_eq!(read.events.len(), 3);
    let record = inbox
        .service
        .get(inbox.author_read("status-1"))
        .await
        .unwrap();
    assert_eq!(record.common().sender, lead());
    assert_eq!(record.common().description_markdown, "Still waiting.");
}

#[tokio::test]
async fn only_the_latest_held_wake_moves_and_another_stays_live() {
    let inbox = Inbox::new();
    let lead = || sender(Some("agent-lead"), None);
    let in_flight = inbox.send("in-flight", lead(), "Ping.", 1_000).await;
    for (step, at) in [
        (DeliveryWakeTransition::Request, 1_010),
        (DeliveryWakeTransition::Claim, 1_020),
    ] {
        assert!(inbox.wake(&in_flight, step, at).await.applied);
    }
    let second = inbox.send("second", lead(), "Ping.", 2_000).await;
    assert!(
        second.wake.is_none(),
        "a claimed wake may be in flight and does not move"
    );
    inbox.hold(&second, 2_010).await;
    let busy = DeliveryWakeTransition::QueuedUntilNextTurn {
        reason_code: reference("workflow_prompt_provider_busy", WakeReasonCode::new),
    };
    assert!(inbox.wake(&in_flight, busy, 2_500).await.applied);

    let third = inbox.send("third", lead(), "Ping.", 3_000).await;
    assert_eq!(
        third
            .wake
            .and_then(|wake| wake.reason_code)
            .map(|reason| reason.as_str().to_owned())
            .as_deref(),
        Some("workflow_prompt_provider_busy"),
        "the most recently attempted held wake moves"
    );
    assert_eq!(
        inbox.wake_reason("in-flight").await.as_deref(),
        Some(SUPERSEDED_WAKE_REASON)
    );
    assert_eq!(
        inbox.wake_reason("second").await.as_deref(),
        Some("hmux_input_draft_pending"),
        "every other held wake stays as it was, so none is lost"
    );
}

#[tokio::test]
async fn only_the_same_resolved_agent_with_the_same_text_repeats() {
    let inbox = Inbox::new();
    let first = inbox
        .send(
            "first",
            sender(Some("agent-lead"), Some("nightly")),
            "Report.",
            1_000,
        )
        .await;
    inbox.hold(&first, 1_010).await;
    for (id, other, body) in [
        (
            "other-agent",
            sender(Some("agent-reviewer"), Some("nightly")),
            "Report.",
        ),
        (
            "other-label",
            sender(Some("agent-lead"), Some("hourly")),
            "Report.",
        ),
        (
            "other-body",
            sender(Some("agent-lead"), Some("nightly")),
            "Report!",
        ),
        ("label-only", sender(None, Some("nightly")), "Report."),
        ("no-sender", None, "Report."),
    ] {
        inbox.send(id, other, body, 2_000).await;
        assert_eq!(
            inbox.wake_reason("first").await.as_deref(),
            Some("hmux_input_draft_pending"),
            "{id} does not repeat the first message"
        );
    }

    let label_only = inbox
        .send(
            "label-only-again",
            sender(None, Some("nightly")),
            "Report.",
            3_000,
        )
        .await;
    inbox.hold(&label_only, 3_010).await;
    inbox
        .send(
            "label-only-third",
            sender(None, Some("nightly")),
            "Report.",
            4_000,
        )
        .await;
    assert_eq!(
        inbox.wake_reason("label-only-again").await.as_deref(),
        Some("hmux_input_draft_pending"),
        "a label alone never collapses messages"
    );
}

#[tokio::test]
async fn a_repeat_leaves_a_wake_that_may_have_written_and_a_read_copy_alone() {
    let inbox = Inbox::new();
    let lead = || sender(Some("agent-lead"), None);
    let claimed = inbox.send("claimed", lead(), "Ping.", 1_000).await;
    inbox
        .wake(&claimed, DeliveryWakeTransition::Request, 1_010)
        .await;
    inbox
        .wake(&claimed, DeliveryWakeTransition::Claim, 1_020)
        .await;
    let after_claim = inbox.send("after-claim", lead(), "Ping.", 2_000).await;
    let progress = inbox.progress("claimed").await;
    assert_eq!(
        progress.deliveries[0].delivery.wake.as_ref().unwrap().state,
        DeliveryWakeState::Uncertain,
        "a claimed wake may already be typed"
    );
    assert!(
        inbox
            .wake(&after_claim, DeliveryWakeTransition::Request, 2_010)
            .await
            .applied,
        "with nothing to take over, the newest copy requests its own wake"
    );

    let inbox = Inbox::new();
    let read = inbox.send("read", lead(), "Ping.", 1_000).await;
    inbox.hold(&read, 1_010).await;
    inbox
        .service
        .read_events(ReadEventsRequest {
            schema_version: INTERACTION_SCHEMA_VERSION,
            authority: inbox.target.authority.clone(),
            target: Some(inbox.target.clone()),
            participant: participant("participant.worker.reviewer"),
            delivery_capability: capability("capability.inbox.worker"),
            endpoint_fence: Some(endpoint_fence(&inbox.target)),
            after: EventCursor::BEGINNING,
            acknowledgement: None,
            limit: 10,
        })
        .await
        .unwrap();
    inbox.send("after-read", lead(), "Ping.", 2_000).await;
    assert_eq!(
        inbox.wake_reason("read").await.as_deref(),
        Some("hmux_input_draft_pending"),
        "only an unread copy is superseded"
    );
}

#[test]
fn the_sender_is_recorded_by_the_service_and_never_read_from_a_request() {
    let mut request = serde_json::to_value(decision_request(&target())).unwrap();
    assert!(request.get("sender").is_none());
    request["sender"] = serde_json::json!({ "agent": "agent-lead" });
    assert!(
        serde_json::from_value::<OpenInteractionRequest>(request).is_err(),
        "a request cannot name the Agent it is sent for"
    );

    let mut open = decision_request(&target());
    open.sender = sender(None, None);
    assert!(open.validate().is_err(), "an empty sender says nothing");
    open.sender = sender(Some("agent-lead"), Some(&"x".repeat(257)));
    assert!(open.validate().is_err());
    open.sender = sender(Some("agent-lead"), Some("nightly\nreport"));
    assert!(open.validate().is_err());
    open.sender = sender(Some("agent-lead"), Some("nightly"));
    open.validate().unwrap();
}
