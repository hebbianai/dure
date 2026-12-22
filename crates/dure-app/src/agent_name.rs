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
        let words = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
        let kept = truncate_clusters(&words, MAX_AGENT_NAME_CHARS).trim_end();
        if kept.is_empty() || kept.chars().all(is_invisible_name_char) {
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

/// Cuts `text` to at most `max_chars` Unicode scalar values without splitting
/// an emoji or combining grapheme cluster.
fn truncate_clusters(text: &str, max_chars: usize) -> &str {
    let mut chars_seen = 0_usize;
    let mut last_cluster_end = 0_usize;
    let mut prev: Option<char> = None;
    let mut regional_run = 0_usize;

    for (byte_index, character) in text.char_indices() {
        let extends_cluster = match prev {
            None => true,
            Some(previous) => {
                previous == '\u{200D}'
                    || character == '\u{200D}'
                    || is_cluster_extender(character)
                    || (is_regional_indicator(previous)
                        && is_regional_indicator(character)
                        && regional_run % 2 == 1)
            }
        };
        if !extends_cluster {
            if chars_seen <= max_chars {
                last_cluster_end = byte_index;
            } else {
                return &text[..last_cluster_end];
            }
            regional_run = 0;
        }
        if is_regional_indicator(character) {
            regional_run += 1;
        } else {
            regional_run = 0;
        }
        chars_seen += 1;
        prev = Some(character);
    }

    if chars_seen <= max_chars {
        text
    } else {
        &text[..last_cluster_end]
    }
}

fn is_regional_indicator(character: char) -> bool {
    matches!(character, '\u{1F1E6}'..='\u{1F1FF}')
}

fn is_cluster_extender(character: char) -> bool {
    matches!(
        character,
        '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FE20}'..='\u{FE2F}'
            | '\u{1F3FB}'..='\u{1F3FF}'
            | '\u{E0020}'..='\u{E007F}'
            | '\u{E0100}'..='\u{E01EF}'
    )
}

/// Characters that render as blank or invisible on their own.
fn is_invisible_name_char(character: char) -> bool {
    character.is_whitespace()
        || character.is_control()
        || matches!(
            character,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFB}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E01EF}'
        )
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
        for nothing in [
            "",
            "   ",
            "\0\n",
            "\u{200B}",
            "\u{200B}\u{200D}\u{FEFF}",
            "\u{3164}",
            "\u{2800}",
            "\u{FE0F}",
        ] {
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
    fn truncation_never_splits_an_emoji_or_combining_cluster() {
        // ZWJ sequence (3 scalar values: woman + ZWJ + laptop)
        let prefix_59 = "a".repeat(MAX_AGENT_NAME_CHARS - 1);
        let with_zwj = format!("{prefix_59}\u{1F469}\u{200D}\u{1F4BB}");
        assert_eq!(
            AgentNameInputV1::new(&with_zwj).unwrap().as_str(),
            prefix_59
        );

        let prefix_57 = "a".repeat(MAX_AGENT_NAME_CHARS - 3);
        let exact_zwj = format!("{prefix_57}\u{1F469}\u{200D}\u{1F4BB}");
        assert_eq!(
            AgentNameInputV1::new(&exact_zwj).unwrap().as_str(),
            exact_zwj
        );

        // Regional indicator pair (2 scalar values: KR flag)
        let with_flag = format!("{prefix_59}\u{1F1F0}\u{1F1F7}");
        assert_eq!(
            AgentNameInputV1::new(&with_flag).unwrap().as_str(),
            prefix_59
        );

        // Skin-tone modifier (2 scalar values)
        let with_tone = format!("{prefix_59}\u{1F44D}\u{1F3FD}");
        assert_eq!(
            AgentNameInputV1::new(&with_tone).unwrap().as_str(),
            prefix_59
        );

        // Variation selector (2 scalar values)
        let with_vs = format!("{prefix_59}\u{2764}\u{FE0F}");
        assert_eq!(AgentNameInputV1::new(&with_vs).unwrap().as_str(), prefix_59);
    }
}
