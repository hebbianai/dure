//! Exact repeats in one inbox.
//!
//! A sender that sends the same Message again before its recipient read the
//! first adds nothing the recipient lacks. The newest copy keeps the wake.
//! Each older unread copy stays in the inbox, readable as before, and its
//! wake is marked superseded, so neither a retry nor a later claim writes it.
//! A wake that may already have been written is left as it is.
use std::collections::BTreeSet;

use super::*;
use crate::contract::SUPERSEDED_WAKE_REASON;

impl StoreState {
    /// Supersedes the wake of each older unread delivery of a Message that
    /// `record` repeats, to a recipient `deliveries` reach the same way.
    pub(super) fn supersede_repeats(
        &mut self,
        record: &InteractionRecord,
        deliveries: &[DeliveryReceipt],
        at_ms: i64,
    ) {
        let repeated: BTreeSet<&crate::domain::InteractionId> = self
            .interactions
            .iter()
            .filter(|earlier| record.repeats(earlier))
            .map(|earlier| &earlier.common().id)
            .collect();
        if repeated.is_empty() {
            return;
        }
        let cursors: BTreeSet<EventCursor> = self
            .events
            .iter()
            .filter(|event| {
                matches!(&event.kind, EventKind::InteractionOpened { interaction_id }
                    if repeated.contains(interaction_id))
            })
            .map(|event| event.cursor)
            .collect();
        let reason =
            WakeReasonCode::new(SUPERSEDED_WAKE_REASON).expect("static wake reason is valid");
        for entry in &mut self.deliveries {
            let receipt = &mut entry.receipt;
            if receipt.state != DeliveryState::Queued
                || !cursors.contains(&receipt.event_cursor)
                || !deliveries.iter().any(|delivery| {
                    delivery.participant == receipt.participant
                        && delivery.endpoint == receipt.endpoint
                })
            {
                continue;
            }
            // A claimed or triggered wake may already be written.
            let updated_at_ms = match &receipt.wake {
                None => at_ms,
                Some(wake)
                    if wake.state == DeliveryWakeState::Pending
                        || (wake.state == DeliveryWakeState::QueuedUntilNextTurn
                            && !wake.superseded()) =>
                {
                    at_ms.max(wake.updated_at_ms)
                }
                Some(_) => continue,
            };
            receipt.wake = Some(DeliveryWakeReceipt {
                state: DeliveryWakeState::QueuedUntilNextTurn,
                effect_ref: None,
                reason_code: Some(reason.clone()),
                updated_at_ms,
            });
        }
    }
}
