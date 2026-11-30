//! Reading a worker's inbox other than oldest first.
use serde::{Deserialize, Serialize};

use crate::domain::{SenderSelector, ValidationError};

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
