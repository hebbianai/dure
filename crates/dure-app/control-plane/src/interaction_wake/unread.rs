//! One wake for the messages that reach an inbox before its last wake is read.
//!
//! A wake asks the worker to read its inbox, and that read returns every
//! unacknowledged Event. While a prompt already written to the inbox is
//! unread (`InboxBacklog::unread_wake_at_ms`), a newer Message therefore gets
//! no prompt of its own: its wake is queued (`UNREAD_WAKE_REASON`) and
//! retried like any held wake. Acknowledging the Message drops it, and once a
//! read returned the Message the earlier wake did what this one would, so it
//! is never written. A wake is written for it only if that read left it
//! unread, or once the earlier wake has gone unread for
//! [`UNREAD_WAKE_WINDOW_MS`], so a prompt that never led to a read does not
//! keep the messages after it from waking the worker.
use agent_orchestration::contract::{DeliveryReceipt, DeliveryWakeState, InboxBacklog};

/// Even after the normal window an unread prompt covers later requests
/// of that same child. Only a confirmed write counts beyond the window.
pub(super) async fn replaces_unread_request(
    state: &crate::ServiceState,
    target: &agent_orchestration::domain::InteractionTarget,
    delivery: &DeliveryReceipt,
) -> bool {
    let Ok(requests) = state.store.unread_child_requests().await else {
        // A failed read must leave the claimed wake retryable.
        return true;
    };
    let Some((current, _)) = requests.iter().find(|(message, receipt)| {
        &message.common().target == target && receipt.receipt_id == delivery.receipt_id
    }) else {
        return false;
    };
    requests.iter().any(|(older, receipt)| {
        receipt.endpoint == delivery.endpoint
            && receipt.participant == delivery.participant
            && receipt.event_cursor < delivery.event_cursor
            && receipt
                .wake
                .as_ref()
                .is_some_and(|wake| wake.state == DeliveryWakeState::Triggered)
            && current.supersedes(older).is_some()
    })
}

/// How long an unread wake stands for the messages after it: about the
/// length of a long tool call, after which a provider that takes input
/// during a turn would have read the earlier wake.
pub(super) const UNREAD_WAKE_WINDOW_MS: i64 = 2 * 60_000;

/// Whether the wake claimed at `claimed_at_ms` waits for the read of an
/// earlier one.
pub(super) fn waits_for_earlier_read(backlog: &InboxBacklog, claimed_at_ms: i64) -> bool {
    backlog
        .unread_wake_at_ms
        .is_some_and(|written_at_ms| claimed_at_ms - written_at_ms < UNREAD_WAKE_WINDOW_MS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_orchestration::domain::{DeliveryReceiptId, EventCursor};

    fn backlog(unread_wake_at_ms: Option<i64>) -> InboxBacklog {
        InboxBacklog {
            messages: 2,
            oldest_recorded_at_ms: 1_000,
            through: EventCursor::new(2),
            senders: Vec::new(),
            named: DeliveryReceiptId::new("delivery-0123456789abcdef").unwrap(),
            held: Vec::new(),
            held_answers: 0,
            unread_wake_at_ms,
        }
    }

    #[test]
    fn a_wake_waits_for_an_unread_earlier_one_until_its_window_closes() {
        let written = 10_000;
        assert!(waits_for_earlier_read(&backlog(Some(written)), written));
        assert!(waits_for_earlier_read(
            &backlog(Some(written)),
            written + UNREAD_WAKE_WINDOW_MS - 1
        ));
        assert!(
            !waits_for_earlier_read(&backlog(Some(written)), written + UNREAD_WAKE_WINDOW_MS),
            "a prompt that never led to a read holds the next wake only so long"
        );
        assert!(
            !waits_for_earlier_read(&backlog(None), written),
            "nothing written is unread"
        );
    }
}
