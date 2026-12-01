use super::message_repeats::{Inbox, sender};
use super::*;
use agent_orchestration::contract::{EventOrder, EventSelection, ReadEventsReceipt};
use agent_orchestration::domain::{SenderAgentRef, SenderSelector};

fn agent(id: &str) -> SenderSelector {
    SenderSelector::Agent(reference(id, SenderAgentRef::new))
}

fn lead() -> Option<agent_orchestration::domain::InteractionSender> {
    sender(Some("agent-lead"), None)
}

fn cursors(receipt: &ReadEventsReceipt) -> Vec<EventCursor> {
    receipt.events.iter().map(|event| event.cursor).collect()
}

#[tokio::test]
async fn a_selected_read_returns_newest_first_or_one_senders_and_never_acknowledges() {
    let inbox = Inbox::new();
    let lead_1 = inbox.send("lead-1", lead(), "One.", 1_000).await;
    let nightly = inbox
        .send("nightly-1", sender(None, Some("nightly")), "Two.", 1_100)
        .await;
    let lead_2 = inbox.send("lead-2", lead(), "Three.", 1_200).await;
    let anonymous = inbox.send("anonymous", None, "Four.", 1_300).await;
    let read = |order, sender: Option<SenderSelector>, limit| {
        let mut request = inbox.worker_read(Some(EventSelection { order, sender }));
        request.limit = limit;
        let service = &inbox.service;
        async move { service.read_events(request).await.unwrap() }
    };

    let newest = read(EventOrder::NewestFirst, None, 2).await;
    assert_eq!(
        cursors(&newest),
        [anonymous.event_cursor, lead_2.event_cursor]
    );
    assert_eq!(
        newest.next_cursor,
        EventCursor::BEGINNING,
        "a selected read leaves the reader where it was"
    );
    assert_eq!(
        newest.selection.as_ref().map(|s| s.order),
        Some(EventOrder::NewestFirst)
    );
    let from_lead = read(EventOrder::OldestFirst, Some(agent("agent-lead")), 10).await;
    assert_eq!(
        cursors(&from_lead),
        [lead_1.event_cursor, lead_2.event_cursor]
    );
    assert_eq!(from_lead.next_cursor, EventCursor::BEGINNING);
    let labelled = read(
        EventOrder::NewestFirst,
        Some(SenderSelector::Label("nightly".into())),
        10,
    )
    .await;
    assert_eq!(cursors(&labelled), [nightly.event_cursor]);
    let unknown = read(EventOrder::OldestFirst, Some(SenderSelector::Unknown), 10).await;
    assert_eq!(cursors(&unknown), [anonymous.event_cursor]);

    let mut acknowledge = inbox.worker_read(Some(EventSelection {
        order: EventOrder::NewestFirst,
        sender: None,
    }));
    acknowledge.after = anonymous.event_cursor;
    acknowledge.acknowledgement = Some(EventAcknowledgement {
        through: anonymous.event_cursor,
        idempotency_key: "ack-selected".into(),
        acknowledgement_capability: endpoint_fence(&inbox.target).acknowledgement_capability,
    });
    assert!(matches!(
        inbox.service.read_events(acknowledge).await,
        Err(ServiceError::Invalid { .. })
    ));
    let everything = inbox
        .service
        .read_events(inbox.worker_read(None))
        .await
        .unwrap();
    assert_eq!(everything.events.len(), 4, "nothing was acknowledged");
}

/// The lead's #1036 review case: 600 messages wait, a newest-first read shows
/// the newest 128, and acknowledging through the newest would have marked the
/// other 472 read unseen.
#[tokio::test]
async fn an_acknowledgement_never_skips_what_a_selected_read_passed_by() {
    let inbox = Inbox::new();
    let mut sent = Vec::new();
    for n in 1..=600 {
        let delivery = inbox
            .send(
                &format!("held-{n}"),
                lead(),
                &format!("Update {n}."),
                1_000 + n,
            )
            .await;
        sent.push(delivery.event_cursor);
    }
    let newest = sent[599];
    let mut triage = inbox.worker_read(Some(EventSelection {
        order: EventOrder::NewestFirst,
        sender: None,
    }));
    triage.limit = 128;
    let shown = inbox.service.read_events(triage).await.unwrap();
    assert_eq!(
        cursors(&shown),
        sent[472..].iter().rev().copied().collect::<Vec<_>>()
    );
    assert_eq!(shown.next_cursor, EventCursor::BEGINNING);

    let acknowledge = |idempotency_key: &str| {
        let mut request = inbox.worker_read(None);
        request.after = newest;
        request.acknowledgement = Some(EventAcknowledgement {
            through: newest,
            idempotency_key: idempotency_key.into(),
            acknowledgement_capability: endpoint_fence(&inbox.target).acknowledgement_capability,
        });
        request
    };
    assert_eq!(
        inbox
            .service
            .read_events(acknowledge("ack-after-triage"))
            .await,
        Err(ServiceError::StateConflict {
            code: "acknowledgement_skips_unread_events"
        })
    );

    // Read in order, every message is still there from the first.
    let mut read = Vec::new();
    let mut after = EventCursor::BEGINNING;
    loop {
        let mut page = inbox.worker_read(None);
        page.after = after;
        page.limit = 128;
        let receipt = inbox.service.read_events(page).await.unwrap();
        if receipt.events.is_empty() {
            break;
        }
        read.extend(cursors(&receipt));
        after = receipt.next_cursor;
    }
    assert_eq!(read, sent);
    let acknowledged = inbox
        .service
        .read_events(acknowledge("ack-in-order"))
        .await
        .unwrap();
    assert_eq!(acknowledged.acknowledgement.unwrap().through, newest);
}

#[test]
fn a_selection_is_plain_data_on_the_wire() {
    let selection = EventSelection {
        order: EventOrder::NewestFirst,
        sender: Some(agent("agent-lead")),
    };
    assert_eq!(
        serde_json::to_value(&selection).unwrap(),
        serde_json::json!({ "order": "newest_first", "sender": { "agent": "agent-lead" } })
    );
    for (wire, sender) in [
        (serde_json::json!("unknown"), SenderSelector::Unknown),
        (
            serde_json::json!({ "label": "nightly" }),
            SenderSelector::Label("nightly".into()),
        ),
    ] {
        let parsed: EventSelection =
            serde_json::from_value(serde_json::json!({ "sender": wire })).unwrap();
        assert_eq!(parsed.order, EventOrder::OldestFirst);
        assert_eq!(parsed.sender, Some(sender));
    }
    for invalid in [
        serde_json::json!({ "order": "sideways" }),
        serde_json::json!({ "sender": { "agent": "a", "label": "b" } }),
        serde_json::json!({ "sender": "nobody" }),
    ] {
        assert!(serde_json::from_value::<EventSelection>(invalid).is_err());
    }
    let mut request = serde_json::to_value(Inbox::new().worker_read(None)).unwrap();
    assert!(request.get("selection").is_none());
    request["selection"] = serde_json::json!({ "sender": { "label": "two\nlines" } });
    let parsed: ReadEventsRequest = serde_json::from_value(request).unwrap();
    assert!(parsed.validate().is_err());
}
