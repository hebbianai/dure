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

/// A name somebody gives an Agent in plain words, any language: one line
/// of at most [`MAX_AGENT_NAME_CHARS`] characters. What breaks a line or
/// turns words around reads as a space, and a longer name is cut there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentNameInputV1(String);

impl AgentNameInputV1 {
    pub fn new(name: &str) -> Result<Self, DomainStoreErrorV1> {
        let words = in_words(name);
        let kept: String = words.chars().take(MAX_AGENT_NAME_CHARS).collect();
        let kept = kept.trim_end();
        if kept.is_empty() {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "name",
                reason: "has no words".into(),
            });
        }
        Ok(Self(kept.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One line, with what breaks a line or turns words around as a space.
fn in_words(name: &str) -> String {
    let spaced: String = name
        .chars()
        .map(|character| {
            if character.is_control() || breaks_quoting(character) {
                ' '
            } else {
                character
            }
        })
        .collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A name as people type it, to compare: letters in any case, spaces as a
/// name keeps them. The CLI and the app compare the same way (`agentNameKey`).
#[must_use]
pub fn agent_name_key(name: &str) -> String {
    in_words(name).to_lowercase()
}

/// What a rename did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentRenameV1 {
    /// The Agent has the name now; `changed` says whether its words changed.
    Renamed { changed: bool },
    /// A person named the Agent, and an agent asked.
    NamedByPerson,
    /// The Agent has a name, and an initial one was offered.
    Named,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_line_of_plain_words() {
        for (given, kept) in [
            ("  Phone messages ", "Phone messages"),
            ("서버 메시지", "서버 메시지"),
            ("two\nlines", "two lines"),
            ("tab\there", "tab here"),
            ("one\u{2028}two", "one two"),
            ("\u{202e}txt.exe", "txt.exe"),
        ] {
            assert_eq!(AgentNameInputV1::new(given).unwrap().as_str(), kept);
        }
        for nothing in ["", "   ", "\0\n"] {
            assert!(AgentNameInputV1::new(nothing).is_err(), "{nothing:?}");
        }
    }

    #[test]
    fn a_longer_name_is_cut_at_the_longest_in_characters() {
        let longest = "가".repeat(MAX_AGENT_NAME_CHARS);
        let cut = AgentNameInputV1::new(&format!("{longest}가")).unwrap();
        assert_eq!(cut.as_str(), longest);
        let at_a_space = format!("{} b", "a".repeat(MAX_AGENT_NAME_CHARS - 1));
        assert_eq!(
            AgentNameInputV1::new(&at_a_space).unwrap().as_str(),
            "a".repeat(MAX_AGENT_NAME_CHARS - 1)
        );
    }
}
