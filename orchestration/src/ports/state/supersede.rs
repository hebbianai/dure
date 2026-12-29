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
use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::contract::superseded_wake_reason;
use crate::domain::Supersession;

impl InteractionRecord {
    /// A keyed Message opens at revision one. Each settlement and reopening
    /// advances it once, keeping previously settled revision two readable.
    pub fn is_settled_message(&self) -> bool {
        matches!(self, Self::Message { common, .. } if keyed(common) && common.revision.get() % 2 == 0)
    }
}

impl DeliveryReceipt {
    /// A settled request's write belongs to the Session that was left.
    pub fn supersede_wake(&mut self, at_ms: i64) {
        let previous = self.wake.as_ref();
        self.wake = Some(superseded(previous, Supersession::Replacement, at_ms));
    }
}

impl StoreState {
    /// Restore an unread request that its sender still sees open.
    pub fn reopen_unread_message(
        &mut self,
        expected: &InteractionRecord,
        title: String,
        markdown: String,
    ) -> Result<bool, StoreError> {
        self.revise_unread_message(expected, title, markdown, None)
    }

    /// Settle an open single-recipient Message. The observed record fences
    /// its identity, sender, replace key and revision. The wake and read
    /// state, unlike the record, must come from this transaction.
    pub fn settle_unread_message(
        &mut self,
        expected: &InteractionRecord,
        title: String,
        markdown: String,
        at_ms: i64,
    ) -> Result<bool, StoreError> {
        self.revise_unread_message(expected, title, markdown, Some(at_ms))
    }

    fn revise_unread_message(
        &mut self,
        expected: &InteractionRecord,
        title: String,
        markdown: String,
        settled_at: Option<i64>,
    ) -> Result<bool, StoreError> {
        if expected.is_settled_message() == settled_at.is_some() {
            return Ok(false);
        }
        let Some((common, receipt)) = self.unread_message(expected) else {
            return Ok(false);
        };
        if !keyed(common) {
            return Ok(false);
        }
        common.revision = next_revision(common.revision)?;
        common.title = title;
        common.description_markdown = markdown;
        // An in-flight claim records its own outcome. A completed write
        // stays on settlement. A reopened request needs its own attempt.
        let wake = &mut receipt.wake;
        match (wake.as_ref().map(|wake| wake.state), settled_at) {
            (Some(DeliveryWakeState::Uncertain), _)
            | (Some(DeliveryWakeState::Triggered), Some(_)) => {}
            (_, None) => *wake = None,
            (_, Some(at)) => receipt.supersede_wake(at),
        }
        Ok(true)
    }

    /// Takes the words out of an unread Message whose sender deleted it: it
    /// stays in its one recipient's inbox and says only `title` and
    /// `markdown`. The observed record fences its identity and revision,
    /// and the read state comes from this transaction. Its wake stays as it
    /// is: what a wake wrote is past taking back, and one still to write
    /// names what the Message says now. A keyed Message is settled instead.
    pub fn withdraw_unread_message(
        &mut self,
        expected: &InteractionRecord,
        title: String,
        markdown: String,
    ) -> Result<bool, StoreError> {
        let Some((common, _)) = self.unread_message(expected) else {
            return Ok(false);
        };
        if keyed(common) {
            return Ok(false);
        }
        common.revision = next_revision(common.revision)?;
        common.title = title;
        common.description_markdown = markdown;
        Ok(true)
    }

    /// The Message `expected` with its delivery, while its one recipient has
    /// not read it.
    fn unread_message(
        &mut self,
        expected: &InteractionRecord,
    ) -> Option<(&mut InteractionCommon, &mut DeliveryReceipt)> {
        let InteractionRecord::Message { common, .. } = self
            .interactions
            .iter_mut()
            .find(|record| *record == expected)?
        else {
            return None;
        };
        if common.audience.grants.len() != 1 {
            return None;
        }
        let opened = self.events.iter().find(|event| {
            event.target == common.target
                && matches!(&event.kind,
                EventKind::InteractionOpened { interaction_id } if *interaction_id == common.id)
        })?;
        let entry = self.deliveries.iter_mut().find(|entry| {
            entry.receipt.event_cursor == opened.cursor
                && entry.receipt.endpoint.is_some()
                && entry.receipt.state == DeliveryState::Queued
        })?;
        Some((common, &mut entry.receipt))
    }

    /// A settled Message stays unread, but neither a Session move nor a late
    /// refusal can revive it.
    pub fn settled_message_cursors(&self) -> BTreeSet<EventCursor> {
        let settled: BTreeSet<_> = self
            .interactions
            .iter()
            .filter(|record| record.is_settled_message())
            .map(|record| &record.common().id)
            .collect();
        self.events
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::InteractionOpened { interaction_id }
                    if settled.contains(interaction_id) =>
                {
                    Some(event.cursor)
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
        let replaced: BTreeMap<&crate::domain::InteractionId, Supersession> = self
            .interactions
            .iter()
            .filter_map(|earlier| Some((&earlier.common().id, record.supersedes(earlier)?)))
            .collect();
        if replaced.is_empty() {
            return;
        }
        let by_cursor: BTreeMap<EventCursor, Supersession> = self
            .events
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::InteractionOpened { interaction_id } => {
                    Some((event.cursor, *replaced.get(interaction_id)?))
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
            older.wake = Some(superseded(wake.as_ref(), by, at_ms));
            self.deliveries[newest].receipt.wake = wake.clone();
            delivery.wake = wake;
        }
    }
}

fn keyed(common: &InteractionCommon) -> bool {
    common
        .sender
        .as_ref()
        .is_some_and(|sender| sender.agent.is_some() && sender.replace_key.is_some())
}

fn superseded(
    wake: Option<&DeliveryWakeReceipt>,
    by: Supersession,
    at_ms: i64,
) -> DeliveryWakeReceipt {
    DeliveryWakeReceipt {
        state: DeliveryWakeState::QueuedUntilNextTurn,
        effect_ref: None,
        reason_code: Some(
            WakeReasonCode::new(superseded_wake_reason(by)).expect("static wake reason is valid"),
        ),
        updated_at_ms: wake.map_or(at_ms, |wake| at_ms.max(wake.updated_at_ms)),
    }
}
