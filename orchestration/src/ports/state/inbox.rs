//! One worker inbox as a whole: who its unread Events are from, the backlog a
//! claimed wake reports, and the held wakes a digest of that backlog stands
//! for once it is written.
use super::*;
use crate::contract::{InboxBacklog, SenderBacklog};
use crate::domain::{
    DeliveryReceiptId, InteractionId, InteractionSender, SenderSelector, WakeEffectRef,
};

/// Who sent each Event's Message or answer, looked up once per pass: the
/// sender a Message records, or the one an answer to a Decision records.
/// Other Events, and Messages or answers without a recorded sender, have an
/// unknown sender. An answer without one is counted as an answer instead
/// (`InboxBacklog::held_answers`).
pub(super) struct Senders<'a> {
    index: RecordIndex<'a>,
    interactions: BTreeMap<&'a InteractionId, &'a InteractionRecord>,
}

impl<'a> Senders<'a> {
    pub(super) fn new(state: &'a StoreState) -> Self {
        let mut interactions = BTreeMap::new();
        for record in &state.interactions {
            interactions.entry(&record.common().id).or_insert(record);
        }
        Self {
            index: RecordIndex::new(&state.dispatches, &state.events),
            interactions,
        }
    }

    pub(super) fn event(&self, cursor: EventCursor) -> Option<&'a Event> {
        self.index.event(cursor)
    }

    pub(super) fn of(&self, cursor: EventCursor) -> SenderSelector {
        SenderSelector::of(self.recorded(cursor))
    }

    /// Whether the Event answers a Decision without naming who answered.
    pub(super) fn unattributed_answer(&self, cursor: EventCursor) -> bool {
        self.event(cursor)
            .is_some_and(|event| matches!(event.kind, EventKind::DecisionAnswered { .. }))
            && self.recorded(cursor).is_none()
    }

    fn recorded(&self, cursor: EventCursor) -> Option<&'a InteractionSender> {
        match &self.event(cursor)?.kind {
            EventKind::InteractionOpened { interaction_id } => self
                .interactions
                .get(interaction_id)?
                .common()
                .sender
                .as_ref(),
            EventKind::DecisionAnswered { decision_id } => self
                .interactions
                .get(decision_id)?
                .answer()?
                .sender
                .as_ref(),
            _ => None,
        }
    }
}

impl StoreState {
    /// The Messages and Decisions waiting for `delivery_index`'s recipient:
    /// opened on the same Dispatch, delivered to the same participant and
    /// endpoint, and not acknowledged. Other Events, such as the Run's own
    /// creation, carry no message and are left out.
    fn backlog_of(&self, senders: &Senders<'_>, delivery_index: usize) -> Vec<usize> {
        self.recipient_deliveries(senders, delivery_index, |kind| {
            matches!(kind, EventKind::InteractionOpened { .. })
        })
    }

    /// The unacknowledged deliveries to `delivery_index`'s recipient, on the
    /// same Dispatch, whose Event is of a `kind` asked for.
    fn recipient_deliveries(
        &self,
        senders: &Senders<'_>,
        delivery_index: usize,
        kind: impl Fn(&EventKind) -> bool,
    ) -> Vec<usize> {
        let own = &self.deliveries[delivery_index];
        let Some(target) = senders
            .event(own.receipt.event_cursor)
            .map(|event| &event.target)
        else {
            return Vec::new();
        };
        self.deliveries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.receipt.state != DeliveryState::Acknowledged
                    && entry.receipt.participant == own.receipt.participant
                    && entry.delivery_capability == own.delivery_capability
                    && entry.receipt.endpoint == own.receipt.endpoint
                    && senders
                        .event(entry.receipt.event_cursor)
                        .is_some_and(|event| &event.target == target && kind(&event.kind))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Whether a newer turn is what `index`'s wake waits for: held, not left
    /// to a newer repeat or replacement, and, for one that waits for the read
    /// of an earlier wake, its Event still unread. Once a read returned that
    /// Event, the earlier wake did what this one would.
    pub(super) fn wake_held(&self, index: usize) -> bool {
        let receipt = &self.deliveries[index].receipt;
        receipt.wake.as_ref().is_some_and(|wake| {
            wake.state == DeliveryWakeState::QueuedUntilNextTurn
                && !wake.superseded()
                && !wake.reason_code.as_ref().is_some_and(|reason| {
                    reason.as_str() == crate::contract::UNCONFIRMED_WAKE_REASON
                })
                && (receipt.state == DeliveryState::Queued
                    || !(wake.rides_with_earlier_wake() || wake.intentional_hold()))
        })
    }

    /// When `index`'s wake was written, or claimed to be written, while its
    /// Event is still unread.
    fn unread_wake_at(&self, index: usize) -> Option<i64> {
        let receipt = &self.deliveries[index].receipt;
        let wake = receipt.wake.as_ref()?;
        (receipt.state == DeliveryState::Queued
            && matches!(
                wake.state,
                DeliveryWakeState::Triggered | DeliveryWakeState::Uncertain
            ))
        .then_some(wake.updated_at_ms)
    }

    fn intentional(&self, index: usize) -> bool {
        self.deliveries[index]
            .receipt
            .wake
            .as_ref()
            .is_some_and(DeliveryWakeReceipt::intentional_hold)
    }

    pub(super) fn inbox_backlog(&self, delivery_index: usize, batch: bool) -> InboxBacklog {
        let senders = Senders::new(self);
        let mut backlog = self.backlog_of(&senders, delivery_index);
        // An ordinary wake (including urgent input) cannot prematurely
        // count or cover a scheduled digest. A digest uses the same
        // selection here and in cover_digested_wakes.
        backlog.retain(|&index| {
            !self.deliveries[index]
                .receipt
                .wake
                .as_ref()
                .and_then(|wake| wake.reason_code.as_ref())
                .is_some_and(|code| code.as_str() == "withdrawn")
        });
        backlog.retain(|&index| {
            index == delivery_index
                || (self.intentional(index) == batch && (!batch || self.wake_held(index)))
        });
        let cursors: Vec<_> = backlog
            .iter()
            .map(|&index| self.deliveries[index].receipt.event_cursor)
            .collect();
        let by_sender = count_by_sender(cursors.iter().map(|&cursor| senders.of(cursor)));
        // The oldest delivery whose wake is held, or the one being claimed:
        // the same set whichever of them is being claimed.
        let named = backlog
            .iter()
            .copied()
            .filter(|&index| self.wake_held(index))
            .chain([delivery_index])
            .min_by_key(|&index| self.deliveries[index].receipt.event_cursor)
            .unwrap_or(delivery_index);
        let others: Vec<usize> = self
            .recipient_deliveries(&senders, delivery_index, |_| true)
            .into_iter()
            .filter(|&index| index != delivery_index)
            .collect();
        // Everything whose wake waits behind the prompt, whatever its Event:
        // a decision answer as much as a Message. The claimed delivery counts
        // once, whatever its Event, since it is the wake being written. An
        // answer that names who gave it counts by that sender.
        let (answers, held): (Vec<usize>, Vec<usize>) = others
            .iter()
            .copied()
            .filter(|&index| self.wake_held(index) && !self.intentional(index))
            .chain((!batch).then_some(delivery_index))
            .partition(|&index| {
                senders.unattributed_answer(self.deliveries[index].receipt.event_cursor)
            });
        let held = count_by_sender(
            held.iter()
                .map(|&index| senders.of(self.deliveries[index].receipt.event_cursor)),
        );
        // A wake waits for an earlier one's read only while its own Event is
        // unread (`wake_held`), so one already read never waits.
        let unread_wake_at_ms =
            if self.deliveries[delivery_index].receipt.state == DeliveryState::Queued {
                others
                    .iter()
                    .filter_map(|&index| self.unread_wake_at(index))
                    .max()
            } else {
                None
            };
        InboxBacklog {
            messages: cursors.len(),
            oldest_recorded_at_ms: cursors
                .iter()
                .filter_map(|&cursor| senders.event(cursor))
                .map(|event| event.recorded_at_ms)
                .min()
                .unwrap_or_default(),
            through: cursors
                .iter()
                .copied()
                .max()
                .unwrap_or(self.deliveries[delivery_index].receipt.event_cursor),
            senders: by_sender,
            named: self.deliveries[named].receipt.receipt_id.clone(),
            held,
            held_answers: answers.len(),
            unread_wake_at_ms,
        }
    }

    /// The delivery a written digest wake named for `entry`, when that is
    /// another one: the oldest the digest was written with
    /// (`DeliveryWakeReceipt::written_with`).
    pub(super) fn wake_named(&self, entry: &DeliveryEntry) -> Option<DeliveryReceiptId> {
        let wake = entry.receipt.wake.as_ref()?;
        let named = self
            .deliveries
            .iter()
            .filter(|other| {
                other.receipt.participant == entry.receipt.participant
                    && other.delivery_capability == entry.delivery_capability
                    && other.receipt.endpoint == entry.receipt.endpoint
                    && other
                        .receipt
                        .wake
                        .as_ref()
                        .is_some_and(|other| other.written_with(wake))
            })
            .min_by_key(|other| other.receipt.event_cursor)?;
        (named.receipt.receipt_id != entry.receipt.receipt_id)
            .then(|| named.receipt.receipt_id.clone())
    }

    /// Records the held wakes of the backlog a written digest counted as
    /// triggered by it. Only held wakes change (`wake_held`): a pending or
    /// claimed one may be on its way, a written one stays, a superseded one
    /// already left its wake to the newer Message, and an earlier wake's read
    /// already returned the Event of one that waited for it.
    pub(super) fn cover_digested_wakes(
        &mut self,
        delivery_index: usize,
        through: EventCursor,
        batch: bool,
        effect_ref: &WakeEffectRef,
        at_ms: i64,
    ) {
        let covered: Vec<usize> = {
            let senders = Senders::new(self);
            self.backlog_of(&senders, delivery_index)
                .into_iter()
                .filter(|&index| {
                    index != delivery_index
                        && self.deliveries[index].receipt.event_cursor <= through
                        && self.intentional(index) == batch
                        && self.wake_held(index)
                })
                .collect()
        };
        for index in covered {
            let Some(wake) = self.deliveries[index].receipt.wake.as_mut() else {
                continue;
            };
            *wake = DeliveryWakeReceipt {
                state: DeliveryWakeState::Triggered,
                effect_ref: Some(effect_ref.clone()),
                reason_code: None,
                updated_at_ms: at_ms.max(wake.updated_at_ms),
            };
        }
    }
}

/// How many of `senders` each sender sent, most first; equal counts keep the
/// senders' order.
fn count_by_sender(senders: impl Iterator<Item = SenderSelector>) -> Vec<SenderBacklog> {
    let mut counts = BTreeMap::<SenderSelector, usize>::new();
    for sender in senders {
        *counts.entry(sender).or_default() += 1;
    }
    let mut by_sender: Vec<_> = counts
        .into_iter()
        .map(|(sender, messages)| SenderBacklog { sender, messages })
        .collect();
    by_sender.sort_by_key(|entry| std::cmp::Reverse(entry.messages));
    by_sender
}
