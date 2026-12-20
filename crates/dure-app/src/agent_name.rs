//! What an Agent is called (#1978): one name in plain words, such as "Phone
//! messages", kept by the backend that runs the Agent, so the app, the CLI,
//! a server's own CLI, the phone and alerts all read the same one. It is the
//! Agent record's display name. The handle its Run was started with, behind
//! its worktree and branch, does not change.
//!
//! # Who may change it
//!
//! A person may rename any Agent. An agent may rename itself and the Agents
//! under it, but never a name a person gave. Like the `dure send` header, who
//! asks is what the request says, not an authenticated identity: this keeps an
//! agent from undoing a person's choice by mistake, and is no security check.
//!
//! # What a client kept before
//!
//! Clients from before kept names of their own, and each sends those once (an
//! *initial* rename, always a person's). It counts where no person has named
//! the Agent here: an agent should not have changed a person's name.

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1};

pub const AGENT_NAME_SCHEMA_VERSION_V1: u16 = 1;

/// The longest name, in characters.
pub const MAX_AGENT_NAME_CHARS: usize = 60;

/// Who gave an Agent its name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentNamedByV1 {
    Person,
    Agent,
}

impl AgentNamedByV1 {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Agent => "agent",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "person" => Some(Self::Person),
            "agent" => Some(Self::Agent),
            _ => None,
        }
    }
}

/// An Agent's name as its backend keeps it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentNameV1 {
    pub agent_id: AgentIdV1,
    pub name: String,
    /// Who gave it. None for the name the Agent was started with, or the one
    /// a client registered it under, which nobody gave through a rename.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named_by: Option<AgentNamedByV1>,
}

/// A name somebody gives an Agent: without the spaces around it, one line of
/// 1 to [`MAX_AGENT_NAME_CHARS`] characters in any language.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentNameInputV1(String);

impl AgentNameInputV1 {
    pub fn new(name: &str) -> Result<Self, DomainStoreErrorV1> {
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > MAX_AGENT_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "name",
                reason: format!("must be one line of 1 to {MAX_AGENT_NAME_CHARS} characters"),
            });
        }
        Ok(Self(name.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a rename did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentRenameV1 {
    /// The Agent has this name now; `changed` says whether the rename changed
    /// it or who gave it.
    Renamed { name: AgentNameV1, changed: bool },
    /// A person gave the Agent this name, and only a person changes it.
    NamedByPerson(AgentNameV1),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_trimmed_line_of_plain_words() {
        assert_eq!(
            AgentNameInputV1::new("  Phone messages ").unwrap().as_str(),
            "Phone messages"
        );
        assert_eq!(
            AgentNameInputV1::new("서버 메시지").unwrap().as_str(),
            "서버 메시지"
        );
        for refused in ["", "   ", "two\nlines", "tab\there", "nul\0"] {
            assert!(AgentNameInputV1::new(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn a_name_counts_characters_not_bytes() {
        let longest = "가".repeat(MAX_AGENT_NAME_CHARS);
        assert!(AgentNameInputV1::new(&longest).is_ok());
        assert!(AgentNameInputV1::new(&format!("{longest}가")).is_err());
    }

    #[test]
    fn who_named_it_reads_back_as_written() {
        for by in [AgentNamedByV1::Person, AgentNamedByV1::Agent] {
            assert_eq!(AgentNamedByV1::parse(by.as_str()), Some(by));
        }
        assert_eq!(AgentNamedByV1::parse("app"), None);
    }
}
