//! Whether the person muted an Agent's alerts (#2247). The backend that runs
//! the Agent holds it, so every computer and phone that reaches that backend
//! reads one fact, and none sends the others its own list.
//!
//! # The last change wins
//!
//! A person mutes or unmutes an Agent, and that is what a client sends: the
//! value, never a toggle, so a repeated write sets the same value again. Of two
//! that cross, the one the backend took last holds.
//!
//! # What a client kept before
//!
//! Clients from before kept mutes of their own, and each sends those once
//! (an *initial* write). Two computers rarely update on the same day, so
//! such a mute may be weeks old: it counts only for an Agent nobody has set
//! here yet. An Agent that was unmuted here therefore keeps its record.
//!
//! A mute keeps alerts quiet and nothing else: the Agent still shows that it
//! needs the person.

use serde::{Deserialize, Serialize};

use crate::AgentIdV1;

pub const AGENT_MUTE_SCHEMA_VERSION_V1: u16 = 1;

/// Whether one Agent is muted, as the person last set it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentMuteV1 {
    pub agent_id: AgentIdV1,
    pub muted: bool,
}

/// What a write left: the Agent's mute as the store holds it now, and whether
/// the write changed it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentMuteWriteV1 {
    pub mute: AgentMuteV1,
    pub changed: bool,
}
