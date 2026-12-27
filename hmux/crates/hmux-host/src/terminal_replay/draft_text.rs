//! The text of the person's unsent line, as far as the Host counted it.
//!
//! The Host never reads the provider's line editor. It counts the characters
//! it wrote there and the Backspaces that erase them (`ControllerDraft`), and
//! keeps the start of that text, so a person can recognize the draft that
//! holds their agent's messages and decide about it. The text is the
//! person's own: `Debug` never prints it, and only the held-prompts
//! projection carries its preview.
use std::fmt;

use crate::local_protocol::MAX_HELD_DRAFT_PREVIEW_CHARS;

/// The most UTF-8 continuation bytes one character carries.
const MAX_CONTINUATION_BYTES: u8 = 3;

/// Characters typed or pasted at the end of the line, counted one per UTF-8
/// leading byte, so a character split across PTY writes counts once. Only the
/// bytes of the first `MAX_HELD_DRAFT_PREVIEW_CHARS` characters are kept.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct DraftText {
    chars: usize,
    /// The bytes of the first `head_chars` characters, and any continuation
    /// bytes that completed a character written before them.
    head: Vec<u8>,
    head_chars: usize,
    /// Continuation bytes after the last leading byte in `head`.
    trailing: u8,
    /// The last character, as far as the Host still knows it, even past the
    /// kept head: a line ending in a backslash does not submit in some line
    /// editors, where backslash and Enter insert a newline.
    last: LastCharacter,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum LastCharacter {
    /// No character, or one that is not a backslash.
    #[default]
    NotBackslash,
    Backslash,
    /// An erase reached past the kept head, so the Host no longer knows it.
    Unknown,
}

impl DraftText {
    /// One byte written into the line: a leading byte is a character, a
    /// continuation byte completes the character before it.
    pub fn push(&mut self, byte: u8) {
        if matches!(byte, 0x80..=0xbf) {
            // A backslash is one byte: what this completes is not one.
            self.last = LastCharacter::NotBackslash;
            if self.head_chars == self.chars && self.trailing < MAX_CONTINUATION_BYTES {
                self.head.push(byte);
                self.trailing += 1;
            }
            return;
        }
        self.last = if byte == b'\\' {
            LastCharacter::Backslash
        } else {
            LastCharacter::NotBackslash
        };
        self.chars = self.chars.saturating_add(1);
        if self.head_chars < MAX_HELD_DRAFT_PREVIEW_CHARS {
            self.head.push(byte);
            self.head_chars += 1;
            self.trailing = 0;
        }
    }

    /// How many characters it counts.
    #[must_use]
    pub fn chars(&self) -> usize {
        self.chars
    }

    /// The text, when it is one whole character: a single key typed.
    #[must_use]
    pub(super) fn single_character(&self) -> Option<&str> {
        if self.chars != 1 {
            return None;
        }
        std::str::from_utf8(&self.head).ok()
    }

    /// Whether its kept start is digits alone, as option numbers are.
    pub(super) fn is_digits(&self) -> bool {
        self.head.iter().all(u8::is_ascii_digit)
    }

    /// Appends text written after it.
    pub(super) fn append(&mut self, text: DraftText) {
        for byte in text.head {
            self.push(byte);
        }
        // Characters past the kept head of `text` lie past this head too,
        // and the last of them is the last character now.
        if text.chars > text.head_chars {
            self.chars = self.chars.saturating_add(text.chars - text.head_chars);
            self.last = text.last;
        }
    }

    /// Erases up to `count` characters from the end.
    pub(super) fn erase(&mut self, count: usize) {
        self.chars = self.chars.saturating_sub(count);
        if self.chars == 0 {
            *self = Self::default();
            return;
        }
        while self.head_chars > self.chars {
            while self
                .head
                .pop()
                .is_some_and(|byte| matches!(byte, 0x80..=0xbf))
            {}
            self.head_chars -= 1;
        }
        self.last = if self.head_chars < self.chars {
            LastCharacter::Unknown
        } else if self
            .head
            .iter()
            .rev()
            .find(|byte| !matches!(byte, 0x80..=0xbf))
            == Some(&b'\\')
        {
            LastCharacter::Backslash
        } else {
            LastCharacter::NotBackslash
        };
        self.trailing = self
            .head
            .iter()
            .rev()
            .take_while(|byte| matches!(byte, 0x80..=0xbf))
            .count()
            .try_into()
            .unwrap_or(MAX_CONTINUATION_BYTES);
    }

    /// Whether the text may end in a backslash, or the Host no longer knows.
    #[must_use]
    pub(super) fn may_end_in_backslash(&self) -> bool {
        self.last != LastCharacter::NotBackslash
    }

    /// Whether its preview shows anything to recognize: a draft of blank
    /// lines or spaces previews as nothing.
    #[must_use]
    pub(super) fn has_visible_text(&self) -> bool {
        String::from_utf8_lossy(&self.head)
            .chars()
            .any(|character| !character.is_whitespace())
    }

    /// The start of the text for a person to recognize it: at most
    /// `MAX_HELD_DRAFT_PREVIEW_CHARS` characters, ending in an ellipsis when
    /// the text is longer. Bytes that are not UTF-8 read as U+FFFD, carriage
    /// returns are dropped, and other control characters except newline and
    /// tab read as U+FFFD, so the preview can never drive a terminal.
    #[must_use]
    pub fn preview(&self) -> String {
        let decoded = String::from_utf8_lossy(&self.head);
        let mut characters = decoded.chars().filter(|character| *character != '\r').map(
            |character| match character {
                '\n' | '\t' => character,
                control if control.is_control() => char::REPLACEMENT_CHARACTER,
                character => character,
            },
        );
        let mut preview: String = characters
            .by_ref()
            .take(MAX_HELD_DRAFT_PREVIEW_CHARS)
            .collect();
        if characters.next().is_some() || self.chars > self.head_chars {
            preview.push('…');
        }
        preview
    }
}

impl From<&str> for DraftText {
    fn from(text: &str) -> Self {
        let mut draft = Self::default();
        text.bytes().for_each(|byte| draft.push(byte));
        draft
    }
}

impl fmt::Debug for DraftText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DraftText")
            .field("chars", &self.chars)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_one_character_per_leading_byte_and_keeps_its_bytes() {
        let draft = DraftText::from("fix 사가 é");
        assert_eq!(draft.chars(), 8);
        assert_eq!(draft.preview(), "fix 사가 é");
    }

    #[test]
    fn a_character_split_across_writes_counts_once() {
        let bytes = "é".as_bytes();
        let mut draft = DraftText::default();
        draft.push(b'a');
        draft.push(bytes[0]);
        let mut rest = DraftText::default();
        rest.push(bytes[1]);
        draft.append(rest);
        assert_eq!(draft.chars(), 2);
        assert_eq!(draft.preview(), "aé");
    }

    #[test]
    fn erasing_removes_whole_characters_from_the_end() {
        let mut draft = DraftText::from("ab사é");
        draft.erase(1);
        assert_eq!((draft.chars(), draft.preview().as_str()), (3, "ab사"));
        draft.erase(2);
        assert_eq!((draft.chars(), draft.preview().as_str()), (1, "a"));
        draft.push(b'c');
        assert_eq!(draft.preview(), "ac");
        draft.erase(9);
        assert_eq!(draft, DraftText::default());
    }

    #[test]
    fn keeps_only_the_start_of_a_long_draft_and_says_so() {
        let long = "x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS + 50);
        let mut draft = DraftText::from(long.as_str());
        assert_eq!(draft.chars(), MAX_HELD_DRAFT_PREVIEW_CHARS + 50);
        let expected = format!("{}…", "x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS));
        assert_eq!(draft.preview(), expected);
        // Erasing what lies past the kept start leaves it whole.
        draft.erase(50);
        assert_eq!(draft.preview(), "x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS));
        draft.erase(1);
        assert_eq!(
            draft.preview(),
            "x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS - 1)
        );
    }

    #[test]
    fn appending_past_a_full_head_counts_without_keeping() {
        let mut draft = DraftText::from("x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS - 1).as_str());
        draft.append(DraftText::from("yz 사"));
        assert_eq!(draft.chars(), MAX_HELD_DRAFT_PREVIEW_CHARS + 3);
        let expected = format!("{}y…", "x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS - 1));
        assert_eq!(draft.preview(), expected);
    }

    #[test]
    fn the_preview_never_carries_terminal_controls() {
        let draft = DraftText::from("a\x1b[31mb\r\nc\td\u{7}");
        assert_eq!(draft.preview(), "a\u{FFFD}[31mb\nc\td\u{FFFD}");
        let mut invalid = DraftText::default();
        [b'o', 0xff, b'k']
            .into_iter()
            .for_each(|byte| invalid.push(byte));
        assert_eq!(invalid.preview(), "o\u{FFFD}k");
    }

    #[test]
    fn stray_continuation_bytes_cannot_grow_the_head() {
        let mut draft = DraftText::from("a");
        for _ in 0..1_000 {
            draft.push(0x80);
        }
        assert_eq!(draft.chars(), 1);
        assert!(draft.head.len() <= 1 + usize::from(MAX_CONTINUATION_BYTES));
    }

    #[test]
    fn knows_whether_the_text_ends_in_a_backslash_even_past_its_head() {
        assert!(DraftText::from("fix this \\").may_end_in_backslash());
        assert!(!DraftText::from("fix \\ this").may_end_in_backslash());
        assert!(!DraftText::from("").may_end_in_backslash());
        let mut long = DraftText::from("x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS + 10).as_str());
        long.append(DraftText::from("tail \\"));
        assert!(long.may_end_in_backslash(), "past the kept head");
        long.append(DraftText::from("é"));
        assert!(!long.may_end_in_backslash());

        let mut erased = DraftText::from("ab\\c");
        erased.erase(1);
        assert!(erased.may_end_in_backslash(), "the erase uncovers it");
        erased.erase(1);
        assert!(!erased.may_end_in_backslash());
        // An erase that ends past the kept head no longer knows the end.
        let mut past = DraftText::from("x".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS + 10).as_str());
        past.erase(1);
        assert!(past.may_end_in_backslash());
    }

    #[test]
    fn blank_text_has_nothing_to_show() {
        for blank in ["\r", "\r\n\r", "   ", "\t\n "] {
            let draft = DraftText::from(blank);
            assert!(!draft.has_visible_text(), "{blank:?}");
        }
        assert!(DraftText::from(" \n x").has_visible_text());
        assert!(
            DraftText::from("\u{1b}").has_visible_text(),
            "shown as U+FFFD"
        );
    }

    #[test]
    fn debug_never_prints_the_text() {
        let rendered = format!("{:?}", DraftText::from("my secret plan"));
        assert!(!rendered.contains("secret"), "{rendered}");
        assert!(rendered.contains("chars: 14"), "{rendered}");
    }
}
