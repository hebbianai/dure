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
    /// The distinct Messages waiting for the endpoint to take a prompt, by
    /// sender, most first: those whose wakes are held, and the one being
    /// claimed. A Message a newer repeat or replacement superseded is left
    /// out, since its wake moved to the newer one. Answers to the worker's
    /// own Decisions that record who gave them count here by that sender.
    /// With `held_answers`, this is what the worker's prompt holds back, as
    /// the Host shows it to a person.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<SenderBacklog>,
    /// The answers to the worker's own Decisions waiting the same way that
    /// record no sender, such as a person's answer in the app or any answer
    /// recorded before answers had senders. They count as answers.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub held_answers: usize,
    /// When a prompt was last written, or claimed to be written, for another
    /// delivery of this inbox whose Event the endpoint has not read yet, while
    /// the claimed delivery's Event is unread too. The read that prompt starts
    /// returns every unacknowledged Event, the claimed one included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_wake_at_ms: Option<i64>,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SenderBacklog {
    pub sender: SenderSelector,
    pub messages: usize,
}
