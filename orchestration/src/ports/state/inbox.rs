//! One worker inbox as a whole: who its Events are from.
use super::*;
use crate::domain::{InteractionId, SenderSelector};

/// The sender of the Message each Event opened, looked up once per pass.
/// Events that opened no Message, and Messages without a recorded sender,
/// have an unknown sender.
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
        let sender = self
            .event(cursor)
            .and_then(|event| match &event.kind {
                EventKind::InteractionOpened { interaction_id } => {
                    self.interactions.get(interaction_id)
                }
                _ => None,
            })
            .and_then(|record| record.common().sender.as_ref());
        SenderSelector::of(sender)
    }
}
