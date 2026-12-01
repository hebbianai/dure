use super::message_repeats::{Inbox, sender};
use super::*;
use agent_orchestration::contract::{
    DeliveryProgressGuidance, EventKind, InboxBacklog, SUPERSEDED_WAKE_REASON, SenderBacklog,
};
use agent_orchestration::domain::{SenderAgentRef, SenderSelector, WakeEffectRef};

fn agent(id: &str) -> SenderSelector {
    SenderSelector::Agent(reference(id, SenderAgentRef::new))
}

fn lead() -> Option<agent_orchestration::domain::InteractionSender> {
    sender(Some("agent-lead"), None)
}

#[tokio::test]
async fn a_claimed_wake_reports_its_unacknowledged_backlog_by_sender() {
    let inbox = Inbox::new();
    let handled = inbox.send("handled", lead(), "Done.", 500).await;
    inbox
        .service
        .read_events(inbox.worker_read(None))
        .await
        .unwrap();
    let mut acknowledge = inbox.worker_read(None);
    acknowledge.after = handled.event_cursor;
    acknowledge.acknowledgement = Some(EventAcknowledgement {
        through: handled.event_cursor,
        idempotency_key: "ack-handled".into(),
        acknowledgement_capability: endpoint_fence(&inbox.target).acknowledgement_capability,
    });
    inbox.service.read_events(acknowledge).await.unwrap();

    let nightly = || sender(None, Some("nightly"));
    for (id, from, at) in [
        ("lead-1", lead(), 1_000),
        ("lead-2", lead(), 1_100),
        ("nightly-1", nightly(), 1_200),
        ("lead-3", lead(), 1_300),
        ("nightly-2", nightly(), 1_400),
    ] {
        inbox.send(id, from, &format!("Note {id}."), at).await;
    }
    let newest = inbox.send("anonymous", None, "Note.", 1_500).await;
    let requested = inbox
        .wake(&newest, DeliveryWakeTransition::Request, 1_510)
        .await;
    assert_eq!(requested.backlog, None, "only a claim counts the backlog");

    let claimed = inbox
        .wake(&newest, DeliveryWakeTransition::Claim, 2_000)
        .await;
    assert!(claimed.applied);
    assert_eq!(
        claimed.backlog,
        Some(InboxBacklog {
            messages: 6,
            oldest_recorded_at_ms: 1_000,
            through: newest.event_cursor,
            senders: vec![
                SenderBacklog {
                    sender: agent("agent-lead"),
                    messages: 3,
                },
                SenderBacklog {
                    sender: SenderSelector::Label("nightly".into()),
                    messages: 2,
                },
                SenderBacklog {
                    sender: SenderSelector::Unknown,
                    messages: 1,
                },
            ],
            named: newest.receipt_id.clone(),
            held: vec![SenderBacklog {
                sender: SenderSelector::Unknown,
                messages: 1,
            }],
        }),
        "the acknowledged message is not part of it, and only the claimed wake waits"
    );
}

#[tokio::test]
async fn a_claim_counts_each_held_message_once_however_often_it_was_repeated() {
    let inbox = Inbox::new();
    // The lead sends the same note five times while unsent text holds the
    // worker's prompt. Each copy takes over the held wake of the one before.
    let first = inbox.send("same-1", lead(), "Same.", 1_000).await;
    inbox.hold(&first, 1_010).await;
    let mut newest = first;
    for (n, at) in [(2, 1_100), (3, 1_200), (4, 1_300), (5, 1_400)] {
        newest = inbox.send(&format!("same-{n}"), lead(), "Same.", at).await;
    }
    let claim = inbox
        .wake(&newest, DeliveryWakeTransition::Claim, 2_000)
        .await;
    assert!(claim.applied);
    let backlog = claim.backlog.unwrap();
    assert_eq!(backlog.messages, 5, "every copy is still unread");
    assert_eq!(
        backlog.held,
        vec![SenderBacklog {
            sender: agent("agent-lead"),
            messages: 1,
        }],
        "five copies of one note are one message waiting"
    );
    inbox
        .wake(
            &newest,
            DeliveryWakeTransition::QueuedUntilNextTurn {
                reason_code: reference(
                    "hmux_input_draft_pending",
                    agent_orchestration::domain::WakeReasonCode::new,
                ),
            },
            2_010,
        )
        .await;

    // Distinct notes, from the lead and from a label, each wait.
    let nightly = || sender(None, Some("nightly"));
    let mut last = newest;
    for (id, from, at) in [
        ("lead-a", lead(), 3_000),
        ("lead-b", lead(), 3_100),
        ("nightly-a", nightly(), 3_200),
    ] {
        last = inbox.send(id, from, &format!("Note {id}."), at).await;
        inbox.hold(&last, at + 10).await;
    }
    let backlog = inbox
        .wake(&last, DeliveryWakeTransition::Claim, 4_000)
        .await
        .backlog
        .unwrap();
    assert_eq!(backlog.messages, 8);
    assert_eq!(
        backlog.held,
        vec![
            SenderBacklog {
                sender: agent("agent-lead"),
                messages: 3,
            },
            SenderBacklog {
                sender: SenderSelector::Label("nightly".into()),
                messages: 1,
            },
        ]
    );
}

#[tokio::test]
async fn a_written_digest_stands_for_the_held_wakes_it_counted() {
    let inbox = Inbox::new();
    let mut held = Vec::new();
    let mut oldest = None;
    for (n, at) in [(1, 1_000), (2, 1_100), (3, 1_200)] {
        let id = format!("held-{n}");
        let delivery = inbox.send(&id, lead(), &format!("Update {n}."), at).await;
        inbox.hold(&delivery, at + 10).await;
        oldest.get_or_insert(delivery.receipt_id);
        held.push(id);
    }
    let oldest = oldest.unwrap();
    // An exact repeat already left its wake to its newer copy.
    let older = inbox.send("repeat-old", lead(), "Same.", 1_300).await;
    inbox.hold(&older, 1_310).await;
    inbox.send("repeat-new", lead(), "Same.", 1_350).await;
    held.push("repeat-new".into());
    // A wake already on its way stays as it is.
    let in_flight = inbox.send("in-flight", lead(), "Update 4.", 1_400).await;
    for (step, at) in [
        (DeliveryWakeTransition::Request, 1_410),
        (DeliveryWakeTransition::Claim, 1_420),
    ] {
        assert!(inbox.wake(&in_flight, step, at).await.applied);
    }
    let newest = inbox.send("newest", lead(), "Update 5.", 1_500).await;
    inbox.hold(&newest, 1_510).await;

    let claim = inbox
        .wake(&newest, DeliveryWakeTransition::Claim, 2_000)
        .await;
    let backlog = claim.backlog.unwrap();
    assert_eq!(backlog.messages, 7);
    assert_eq!(
        backlog.named, oldest,
        "the digest names the oldest held wake, whichever wake is claimed"
    );
    // A message the digest did not count keeps its own wake.
    let later = inbox.send("later", lead(), "Update 6.", 2_100).await;
    inbox.hold(&later, 2_110).await;

    let effect = reference("wake-effect-digest", WakeEffectRef::new);
    let written = inbox
        .wake(
            &newest,
            DeliveryWakeTransition::TriggeredDigest {
                effect_ref: effect.clone(),
                through: backlog.through,
            },
            2_200,
        )
        .await;
    assert!(written.applied);
    assert_eq!(written.backlog, None);
    for id in held.iter().map(String::as_str).chain(["newest"]) {
        let progress = inbox.progress(id).await;
        let delivery = &progress.deliveries[0];
        let wake = delivery.delivery.wake.as_ref().unwrap();
        assert_eq!(wake.state, DeliveryWakeState::Triggered, "{id}");
        assert_eq!(wake.effect_ref.as_ref(), Some(&effect), "{id}");
        assert_eq!(wake.updated_at_ms, 2_200, "{id}");
        assert_eq!(
            delivery.guidance,
            DeliveryProgressGuidance::AwaitInboxRead,
            "{id}"
        );
        let named = (delivery.delivery.receipt_id != oldest).then(|| oldest.clone());
        assert_eq!(delivery.wake_named_receipt_id, named, "{id}");
    }
    let later_progress = inbox.progress("later").await;
    assert_eq!(later_progress.deliveries[0].wake_named_receipt_id, None);
    assert_eq!(
        inbox.wake_reason("repeat-old").await.as_deref(),
        Some(SUPERSEDED_WAKE_REASON)
    );
    let in_flight = inbox.progress("in-flight").await.deliveries[0]
        .delivery
        .wake
        .clone()
        .unwrap();
    assert_eq!(in_flight.state, DeliveryWakeState::Uncertain);
    assert_eq!(
        inbox.wake_reason("later").await.as_deref(),
        Some("hmux_input_draft_pending")
    );
    // Nothing was marked read: the worker reads every message.
    let read = inbox
        .service
        .read_events(inbox.worker_read(None))
        .await
        .unwrap();
    assert_eq!(read.events.len(), 8);
}

#[tokio::test]
async fn a_written_digest_is_idempotent_and_a_covered_wake_has_nothing_to_claim() {
    let inbox = Inbox::new();
    let first = inbox.send("first", lead(), "One.", 1_000).await;
    inbox.hold(&first, 1_010).await;
    let second = inbox.send("second", lead(), "Two.", 1_100).await;
    inbox.hold(&second, 1_110).await;
    let backlog = inbox
        .wake(&second, DeliveryWakeTransition::Claim, 2_000)
        .await
        .backlog
        .unwrap();
    let digest = DeliveryWakeTransition::TriggeredDigest {
        effect_ref: reference("wake-effect-digest", WakeEffectRef::new),
        through: backlog.through,
    };
    assert!(inbox.wake(&second, digest.clone(), 2_100).await.applied);
    assert!(!inbox.wake(&second, digest, 2_200).await.applied);
    assert!(
        !inbox
            .wake(&first, DeliveryWakeTransition::Claim, 2_300)
            .await
            .applied
    );
}

#[tokio::test]
async fn a_held_decision_answer_counts_beside_the_held_notes() {
    let inbox = Inbox::new();
    for (n, at) in [(1, 1_000), (2, 1_100), (3, 1_200), (4, 1_300)] {
        let note = inbox
            .send(&format!("note-{n}"), lead(), &format!("Note {n}."), at)
            .await;
        inbox.hold(&note, at + 10).await;
    }
    // A fifth note arrives; its wake is requested later.
    let fifth = inbox.send("note-5", lead(), "Note 5.", 1_400).await;
    // The worker asked the coordinator, who answered. The answer's wake is
    // what is being claimed now.
    inbox
        .service
        .open(super::decision_request(&inbox.target))
        .await
        .unwrap();
    let answered = inbox
        .service
        .answer(AnswerDecisionRequest {
            schema_version: INTERACTION_SCHEMA_VERSION,
            idempotency_key: "answer-decision-1".into(),
            interaction_id: reference("decision-1", InteractionId::new),
            target: inbox.target.clone(),
            expected_revision: Revision::INITIAL,
            expected_dispatch_revision: Revision::new(2).unwrap(),
            answered_by: participant("participant.human.coordinator"),
            reply_capability: capability("capability.reply.decision-1"),
            answer: DecisionAnswer::Select { option_ids: vec![] },
            answered_at_ms: 2_000,
        })
        .await
        .unwrap();
    let answer_event = answered
        .events
        .iter()
        .find(|event| matches!(event.kind, EventKind::DecisionAnswered { .. }))
        .unwrap();
    let answer = answered
        .deliveries
        .iter()
        .find(|delivery| {
            delivery.event_cursor == answer_event.cursor
                && delivery.participant == participant("participant.worker.reviewer")
        })
        .expect("the answer is delivered to the worker that asked")
        .clone();
    assert!(
        inbox
            .wake(&answer, DeliveryWakeTransition::Request, 2_010)
            .await
            .applied
    );
    let claim = inbox
        .wake(&answer, DeliveryWakeTransition::Claim, 2_020)
        .await;
    assert!(claim.applied);
    // The store records only which participant answered, so the answer is
    // from an unknown sender; it still counts once.
    assert_eq!(
        claim.backlog.unwrap().held,
        vec![
            SenderBacklog {
                sender: agent("agent-lead"),
                messages: 4,
            },
            SenderBacklog {
                sender: SenderSelector::Unknown,
                messages: 1,
            },
        ],
        "four held notes and the claimed answer are five"
    );

    // Held behind the same text, the answer counts in the next note's claim.
    inbox
        .wake(
            &answer,
            DeliveryWakeTransition::QueuedUntilNextTurn {
                reason_code: reference("hmux_input_draft_pending", WakeReasonCode::new),
            },
            2_030,
        )
        .await;
    assert!(
        inbox
            .wake(&fifth, DeliveryWakeTransition::Request, 3_010)
            .await
            .applied
    );
    let backlog = inbox
        .wake(&fifth, DeliveryWakeTransition::Claim, 3_020)
        .await
        .backlog
        .unwrap();
    assert_eq!(
        backlog.held,
        vec![
            SenderBacklog {
                sender: agent("agent-lead"),
                messages: 5,
            },
            SenderBacklog {
                sender: SenderSelector::Unknown,
                messages: 1,
            },
        ]
    );
    assert_eq!(
        backlog.messages, 5,
        "the digest's own backlog still counts Messages alone"
    );
}
