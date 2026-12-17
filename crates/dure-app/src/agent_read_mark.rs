//! How far the person has read each Agent's results (#2056): "read through
//! turn N". The backend that hosts the Agent keeps it, so the desktop and
//! the phone read one fact instead of each keeping its own. The desktop's
//! acknowledgement writes it.
//!
//! # Counted in turns, per turn count
//!
//! A mark counts finished turns, never wall-clock time, so computers whose
//! clocks disagree read it alike. Turns are counted the way the Agent's
//! runtime counts them: per Host generation (its terminal epoch), or for a
//! chat Agent per conversation timeline. A new generation counts from zero
//! again, so each mark names the count it belongs to and says nothing about
//! another.
//!
//! # Only forward
//!
//! A write raises its count's mark and never lowers it, so a late or repeated
//! write never makes a read turn unread, and it leaves the marks of every
//! other count as they are.
//!
//! # Turn 0
//!
//! A count's mark of 0 says the person read what the Agent showed as the
//! count began, before it finished a turn in it: the newest result of the
//! count before. A new Host takes over an Agent with its last result still
//! on screen, so reading that result counts there too.

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1};

pub const AGENT_READ_MARK_SCHEMA_VERSION_V1: u16 = 1;

/// How many turn counts' marks a backend keeps for one Agent. The count it
/// first heard of earliest goes first: an Agent reads in its newest one.
pub const MAX_AGENT_READ_MARK_COUNTS: u32 = 8;

/// The longest name of a turn count a mark takes, in bytes.
pub const MAX_AGENT_READ_MARK_EPOCH_BYTES: usize = 512;

/// The highest turn a mark takes: every client reads it as a JSON number.
pub const MAX_AGENT_READ_THROUGH: u64 = (1 << 53) - 1;

/// One Agent's mark in one turn count.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentReadMarkV1 {
    pub agent_id: AgentIdV1,
    /// The count its turns are numbered in, as the clients name it: the
    /// Host's terminal epoch, or `<interaction session>:<timeline epoch>`
    /// for a chat Agent.
    pub terminal_epoch: String,
    /// How many of that count's finished turns the person has read; 0 for
    /// what the Agent showed before its first one.
    pub read_through: u64,
}

impl AgentReadMarkV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field, reason: &str| {
            Err(DomainStoreErrorV1::InvalidRecord {
                field,
                reason: reason.into(),
            })
        };
        if self.terminal_epoch.is_empty()
            || self.terminal_epoch.len() > MAX_AGENT_READ_MARK_EPOCH_BYTES
            || self.terminal_epoch.chars().any(char::is_control)
        {
            return invalid(
                "terminalEpoch",
                "must be a nonempty name of at most 512 bytes without control characters",
            );
        }
        if self.read_through > MAX_AGENT_READ_THROUGH {
            return invalid("readThrough", "must be at most 2^53 - 1");
        }
        Ok(())
    }
}

/// What a write left: the count's mark as the store holds it now, and
/// whether the write raised it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentReadMarkWriteV1 {
    pub mark: AgentReadMarkV1,
    pub changed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mark(terminal_epoch: &str, read_through: u64) -> AgentReadMarkV1 {
        AgentReadMarkV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            terminal_epoch: terminal_epoch.into(),
            read_through,
        }
    }

    #[test]
    fn a_mark_is_exactly_its_agent_count_and_turn_on_the_wire() {
        let wire = json!({ "agentId": "agent-1", "terminalEpoch": "terminal-1", "readThrough": 3 });
        assert_eq!(serde_json::to_value(mark("terminal-1", 3)).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<AgentReadMarkV1>(wire.clone()).unwrap(),
            mark("terminal-1", 3)
        );
        let mut unknown = wire;
        unknown["readAtMs"] = json!(1);
        assert!(serde_json::from_value::<AgentReadMarkV1>(unknown).is_err());
    }

    #[test]
    fn a_mark_names_its_count_and_stays_a_safe_number() {
        assert!(mark("terminal-1", 0).validate().is_ok());
        assert!(
            mark("session-1:timeline-2", MAX_AGENT_READ_THROUGH)
                .validate()
                .is_ok()
        );
        assert!(
            mark(&"e".repeat(MAX_AGENT_READ_MARK_EPOCH_BYTES), 1)
                .validate()
                .is_ok()
        );
        for refused in [
            mark("", 1),
            mark("terminal\n1", 1),
            mark(&"e".repeat(MAX_AGENT_READ_MARK_EPOCH_BYTES + 1), 1),
            mark("terminal-1", MAX_AGENT_READ_THROUGH + 1),
        ] {
            assert!(
                matches!(
                    refused.validate(),
                    Err(DomainStoreErrorV1::InvalidRecord { .. })
                ),
                "{refused:?}"
            );
        }
    }
}
