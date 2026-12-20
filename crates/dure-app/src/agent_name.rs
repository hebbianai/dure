//! An Agent's name in plain words (#1978), kept by the backend that runs it,
//! so every client reads the same one.

use serde::Deserialize;

use crate::DomainStoreErrorV1;
use crate::client_outbox::breaks_quoting;

/// The longest name, in characters.
pub const MAX_AGENT_NAME_CHARS: usize = 60;

/// Who gave an Agent its name. A person's name is changed only by a person,
/// so an agent cannot undo a person's choice by mistake.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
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
}

/// A name somebody gives an Agent: trimmed, one line of 1 to
/// [`MAX_AGENT_NAME_CHARS`] characters in any language, without the
/// characters that break lines or turn words around, as a message's text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentNameInputV1(String);

impl AgentNameInputV1 {
    pub fn new(name: &str) -> Result<Self, DomainStoreErrorV1> {
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > MAX_AGENT_NAME_CHARS
            || name
                .chars()
                .any(|character| character.is_control() || breaks_quoting(character))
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentRenameV1 {
    /// The Agent has the name now; `changed` says whether its words changed.
    Renamed { changed: bool },
    /// A person named the Agent, and an agent asked.
    NamedByPerson,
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
        for refused in [
            "",
            "   ",
            "two\nlines",
            "tab\there",
            "nul\0",
            "one\u{2028}two",
            "\u{202e}txt.exe",
        ] {
            assert!(AgentNameInputV1::new(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn a_name_counts_characters_not_bytes() {
        let longest = "가".repeat(MAX_AGENT_NAME_CHARS);
        assert!(AgentNameInputV1::new(&longest).is_ok());
        assert!(AgentNameInputV1::new(&format!("{longest}가")).is_err());
    }
}
