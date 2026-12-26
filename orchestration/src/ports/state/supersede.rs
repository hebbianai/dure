//! Superseded Messages in one inbox: exact repeats and replacements.
//!
//! A sender that sends the same Message again, or the next Message of the
//! same replace key, before its recipient read the earlier one leaves the
//! earlier one with nothing the recipient still needs to be woken for
//! (`InteractionRecord::supersedes`). The newest Message takes over the held
//! wake of the one it supersedes in the transition that opens it: the wake
//! moves as it is, with its reason and last attempt, so it is retried as it
//! would have been and nothing can drop it before the newest Message's own
//! attempt. The older Message stays in the inbox, readable as before, and its
//! wake is marked superseded, so neither a retry nor a later claim writes
//! it. Only a held wake moves: a pending or claimed one may be in flight, and
//! a triggered one is already written.
use std::collections::BTreeMap;

use super::*;
use crate::contract::superseded_wake_reason;
use crate::domain::Supersession;

impl StoreState {
    /// Moves onto each of `deliveries`, the new Message's, the held wake of
    /// the latest attempted older unread Message `record` supersedes for the
    /// same recipient.
    pub(super) fn supersede(
        &mut self,
        record: &InteractionRecord,
        deliveries: &mut [DeliveryReceipt],
        at_ms: i64,
    ) {
        let superseded: BTreeMap<&crate::domain::InteractionId, Supersession> = self
            .interactions
            .iter()
            .filter_map(|earlier| Some((&earlier.common().id, record.supersedes(earlier)?)))
            .collect();
        if superseded.is_empty() {
            return;
        }
        let by_cursor: BTreeMap<EventCursor, Supersession> = self
            .events
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::InteractionOpened { interaction_id } => {
                    Some((event.cursor, *superseded.get(interaction_id)?))
                }
                _ => None,
            })
            .collect();
        for delivery in deliveries.iter_mut() {
            let Some(held) = self
                .deliveries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let receipt = &entry.receipt;
                    let wake = receipt.wake.as_ref()?;
                    (receipt.state == DeliveryState::Queued
                        && by_cursor.contains_key(&receipt.event_cursor)
                        && receipt.participant == delivery.participant
                        && receipt.endpoint == delivery.endpoint
                        && wake.state == DeliveryWakeState::QueuedUntilNextTurn
                        && !wake.superseded())
                    .then_some((wake.updated_at_ms, receipt.event_cursor, index))
                })
                .max()
                .map(|(_, _, index)| index)
            else {
                continue;
            };
            let Some(newest) = self
                .deliveries
                .iter()
                .position(|entry| entry.receipt.receipt_id == delivery.receipt_id)
            else {
                continue;
            };
            let older = &mut self.deliveries[held].receipt;
            let by = by_cursor[&older.event_cursor];
            let wake = older.wake.take();
            older.wake = Some(DeliveryWakeReceipt {
                state: DeliveryWakeState::QueuedUntilNextTurn,
                effect_ref: None,
                reason_code: Some(
                    WakeReasonCode::new(superseded_wake_reason(by))
                        .expect("static wake reason is valid"),
                ),
                updated_at_ms: wake
                    .as_ref()
                    .map_or(at_ms, |wake| at_ms.max(wake.updated_at_ms)),
            });
            self.deliveries[newest].receipt.wake = wake.clone();
            delivery.wake = wake;
        }
    }
}
