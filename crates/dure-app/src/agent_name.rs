//! An Agent's name in plain words (#1978), kept by the backend that runs it,
//! so every client reads the same one.

use std::collections::BTreeSet;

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

/// The most characters of a derived title, leaving room for a numeric suffix.
const MAX_TITLE_CHARS: usize = 56;

/// `name`, numbered after `separator` where another Agent has it.
fn unoccupied(name: String, separator: char, occupied: &BTreeSet<String>) -> String {
    if !occupied.contains(&name) {
        return name;
    }
    for suffix in 2_u64.. {
        let candidate = format!("{name}{separator}{suffix}");
        if !occupied.contains(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

/// The same short, filesystem-safe name for every caller. Names consisting
/// entirely of characters outside the existing slug contract use `agent`.
#[must_use]
pub fn agent_name_from_note(note: &str, occupied: &BTreeSet<String>) -> String {
    let mut name = note
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(4)
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-");
    name.truncate(48);
    name = name.trim_end_matches('-').to_owned();
    if name.is_empty() {
        name = "agent".into();
    }
    unoccupied(name, '-', occupied)
}

/// What an Agent nobody named is called: the whole words its task's first
/// line begins with, without heading, list or quote marks. None where the task
/// has no words.
#[must_use]
pub fn agent_title_from_note(note: &str, occupied: &BTreeSet<String>) -> Option<AgentNameInputV1> {
    let line = note
        .lines()
        .find(|line| line.contains(char::is_alphanumeric))?
        .trim_start_matches(|c: char| c.is_whitespace() || "#>*-`".contains(c));
    let mut title = String::new();
    for word in line.split_whitespace() {
        if !title.is_empty() {
            if title.chars().count() + 1 + word.chars().count() > MAX_TITLE_CHARS {
                break;
            }
            title.push(' ');
        }
        title.push_str(word);
    }
    let title = title.chars().take(MAX_TITLE_CHARS).collect();
    AgentNameInputV1::new(&unoccupied(title, ' ', occupied)).ok()
}

/// Short preview title for an agent before it exists, matching `agent_start`.
#[must_use]
pub fn agent_preview_title(name: Option<&str>, note: &str) -> String {
    if let Some(title) = name.and_then(|words| AgentNameInputV1::new(words).ok()) {
        return title.as_str().to_owned();
    }
    let empty = BTreeSet::new();
    agent_title_from_note(note, &empty).map_or_else(
        || agent_name_from_note(note, &empty),
        |title| title.as_str().to_owned(),
    )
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

    #[test]
    fn names_use_the_note_and_skip_occupied_names() {
        let occupied = BTreeSet::from([
            "write-the-release-notes".into(),
            "write-the-release-notes-2".into(),
        ]);
        assert_eq!(
            agent_name_from_note("Write the release notes, please", &occupied),
            "write-the-release-notes-3"
        );
        assert_eq!(agent_name_from_note(" !!! ", &BTreeSet::new()), "agent");
    }

    #[test]
    fn a_title_is_the_first_line_in_whole_words() {
        let occupied = BTreeSet::from(["release".into(), "release 2".into()]);
        let title = |note: &str| {
            agent_title_from_note(note, &occupied).map(|name| name.as_str().to_owned())
        };
        for (note, expected) in [
            ("\n  Fix  the login page \nIt loops.", "Fix the login page"),
            ("---\n## Fix the login page", "Fix the login page"),
            ("[urgent] fix it", "[urgent] fix it"),
            (
                "Stop the login page from sending people who are signed in back",
                "Stop the login page from sending people who are signed",
            ),
            ("로그인 화면을 고쳐 줘", "로그인 화면을 고쳐 줘"),
            ("release", "release 3"),
        ] {
            assert_eq!(title(note).as_deref(), Some(expected), "{note}");
        }
        assert_eq!(title(&"a".repeat(80)), Some("a".repeat(56)));
        assert_eq!(title(" \n !!! "), None);
    }
}
