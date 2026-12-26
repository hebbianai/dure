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
//! a triggered one is already written. A backend update that revises the
//! unread Message in place keeps its delivery and wake together.
use std::collections::BTreeMap;

use super::*;
use crate::contract::superseded_wake_reason;
use crate::domain::Supersession;

impl StoreState {
    /// A live update keeps the first unread Event and its delivery, including
    /// any wake already written or still held. If a read committed first,
    /// this opens a separate Message.
    pub(super) fn revise_unread(
        &mut self,
        record: &InteractionRecord,
        dispatch_index: usize,
    ) -> Result<Option<OpenInteractionReceipt>, StoreError> {
        let common = record.common();
        let [grant] = common.audience.grants.as_slice() else {
            return Ok(None);
        };
        let dispatch = &self.dispatches[dispatch_index];
        if common
            .sender
            .as_ref()
            .and_then(|s| s.replace_key.as_ref())
            .is_none()
            || grant.participant != dispatch.worker_endpoint.participant
        {
            return Ok(None);
        }
        let candidates = self.superseded(record);
        for entry in &self.deliveries {
            let delivery = &entry.receipt;
            if delivery.state != DeliveryState::Queued || delivery.participant != grant.participant
            {
                continue;
            }
            let Some(&(index, event, _)) = candidates.get(&delivery.event_cursor) else {
                continue;
            };
            let earlier = &mut self.interactions[index];
            let InteractionRecord::Message { common: old, .. } = earlier else {
                continue;
            };
            if old.author != common.author || old.audience != common.audience {
                continue;
            }
            old.revision = next_revision(old.revision)?;
            old.title.clone_from(&common.title);
            old.description_markdown
                .clone_from(&common.description_markdown);
            return Ok(Some(OpenInteractionReceipt {
                interaction: earlier.clone(),
                dispatch_state: dispatch.state,
                events: vec![self.events[event].clone()],
                deliveries: vec![delivery.clone()],
                idempotent: false,
            }));
        }
        Ok(None)
    }

    /// The earlier Messages and Events this would replace, by delivery cursor.
    fn superseded(
        &self,
        record: &InteractionRecord,
    ) -> BTreeMap<EventCursor, (usize, usize, Supersession)> {
        let superseded: BTreeMap<_, _> = self
            .interactions
            .iter()
            .enumerate()
            .filter_map(|(i, earlier)| {
                Some((&earlier.common().id, (i, record.supersedes(earlier)?)))
            })
            .collect();
        if superseded.is_empty() {
            return BTreeMap::new();
        }
        self.events
            .iter()
            .enumerate()
            .filter_map(|(i, event)| match &event.kind {
                EventKind::InteractionOpened { interaction_id } => {
                    let &(message, by) = superseded.get(interaction_id)?;
                    Some((event.cursor, (message, i, by)))
                }
                _ => None,
            })
            .collect()
    }

    /// Moves onto each of `deliveries`, the new Message's, the held wake of
    /// the latest attempted older unread Message `record` supersedes for the
    /// same recipient.
    pub(super) fn supersede(
        &mut self,
        record: &InteractionRecord,
        deliveries: &mut [DeliveryReceipt],
        at_ms: i64,
    ) {
        let by_cursor = self.superseded(record);
        if by_cursor.is_empty() {
            return;
        }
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
            let (_, _, by) = by_cursor[&older.event_cursor];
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
