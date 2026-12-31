//! A separate Apps stream per signed desktop. The backend owns the live
//! requests. Nothing on this wire can choose a URL or approve an action.
use super::relay::{AnswerV1, QueryV1, SnapshotV1, WriteCallerV1, WriteCheckV1};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const OPERATION: &str = "apps.server";
pub const HEARTBEAT: Duration = Duration::from_secs(1);
pub const SILENCE: Duration = Duration::from_secs(4);
pub const MAX_ENVELOPE: usize = 12 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum OpenV1 {
    Catalog {},
    Register {
        computer: String,
        snapshot: SnapshotV1,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum FromServerV1 {
    Ping(u64),
    Ask {
        id: u64,
        agent: String,
        caller: Box<WriteCallerV1>,
        query: Box<QueryV1>,
    },
    Received {
        id: u64,
        accepted: bool,
    },
    Checked {
        id: u64,
        current: Option<bool>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum FromDesktopV1 {
    /// Access changed on the desktop. Do not advertise an offline computer.
    Removed,
    /// A decision, collection or withdrawal retires the live check slot.
    Finished(u64),
    Pong(u64),
    Check {
        id: u64,
        request: u64,
        check: WriteCheckV1,
    },
    Answer {
        id: u64,
        answer: AnswerV1,
    },
}
