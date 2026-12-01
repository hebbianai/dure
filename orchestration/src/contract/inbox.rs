//! Reading a worker's inbox other than oldest first, and the backlog a wake
//! reports.
use serde::{Deserialize, Serialize};

use crate::domain::{DeliveryReceiptId, EventCursor, SenderSelector, ValidationError};

/// Which Events after the cursor a read returns, and in what order. Without
/// one, a read returns every Event oldest first, the order an acknowledgement
/// walks. A selected read skips or reorders Events, so it never acknowledges:
/// acknowledging through a cursor would mark the Events it skipped read.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventSelection {
    #[serde(default)]
    pub order: EventOrder,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<SenderSelector>,
}

impl EventSelection {
    pub fn validate(&self) -> Result<(), ValidationError> {
        self.sender
            .as_ref()
            .map_or(Ok(()), SenderSelector::validate)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EventOrder {
    #[default]
    OldestFirst,
    NewestFirst,
}

/// The Messages and Decisions one worker endpoint has not acknowledged, as
/// the store counted them when a wake was claimed: how many, since when,
/// through which cursor and from whom, most first.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxBacklog {
    pub messages: usize,
    pub oldest_recorded_at_ms: i64,
    pub through: EventCursor,
    pub senders: Vec<SenderBacklog>,
    /// The delivery a digest of this backlog names: the oldest whose wake is
    /// held or being claimed. Every attempt for the same backlog names the
    /// same one, and so does every delivery the written digest covers.
    pub named: DeliveryReceiptId,
    /// The distinct deliveries waiting for the endpoint to take a prompt, by
    /// sender, most first: those whose wakes are held, whatever their Event
    /// (a Message, or the answer to a Decision), and the one being claimed.
    /// A Message a newer repeat or replacement superseded is left out, since
    /// its wake moved to the newer one. This is what the worker's prompt
    /// holds back, as the Host shows it to a person.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<SenderBacklog>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SenderBacklog {
    pub sender: SenderSelector,
    pub messages: usize,
}
