//! The rules for a notice's text (`dure notify`), and the one set of
//! characters that nobody sees or that reorder text. The app admits a notice
//! by them (`src-tauri/src/agent_notice.rs`), and the phone leaves the same
//! characters out of every line an alert shows (`mobile/src-tauri/src/alert_line.rs`).
//! The CLI checks a copy so a mistake is reported at once; it and these rules
//! pass one table, `testdata/notice-text-v1.json`.

use serde::{Deserialize, Serialize};

/// The longest notice, in Unicode code points.
pub const MAX_NOTICE_CODE_POINTS: usize = 280;

/// Why a notice's text was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeTextRefusal {
    Empty,
    TooLong,
    ControlCharacter,
    FormatCharacter,
}

/// A character nobody sees or one that reorders text: Unicode's default
/// ignorable ones, the line and paragraph separators, the annotation marks and
/// the letters drawn as blanks. The variation selectors U+FE00 to U+FE0F and
/// U+E0100 to U+E01EF stay, since the look of an emoji or a kanji depends on
/// them.
#[must_use]
pub fn is_unseen_character(character: char) -> bool {
    matches!(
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
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E00FF}'
            | '\u{E01F0}'..='\u{E0FFF}'
    )
}

/// The text rules: 1 to [`MAX_NOTICE_CODE_POINTS`] code points with something
/// besides whitespace, no control character other than a line feed, and no
/// character that nobody sees or that reorders text.
pub fn check_notice_text(text: &str) -> Result<(), NoticeTextRefusal> {
    if text.trim().is_empty() {
        return Err(NoticeTextRefusal::Empty);
    }
    if text.chars().count() > MAX_NOTICE_CODE_POINTS {
        return Err(NoticeTextRefusal::TooLong);
    }
    if text
        .chars()
        .any(|character| character.is_control() && character != '\n')
    {
        return Err(NoticeTextRefusal::ControlCharacter);
    }
    if text.chars().any(is_unseen_character) {
        return Err(NoticeTextRefusal::FormatCharacter);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table `scripts/dure-cli-notify.test.mjs` reads too.
    #[derive(Deserialize)]
    struct Table {
        refused: Vec<(String, String)>,
        kept: Vec<String>,
        cases: Vec<(String, Option<NoticeTextRefusal>)>,
    }

    fn table() -> Table {
        serde_json::from_str(include_str!("../testdata/notice-text-v1.json")).unwrap()
    }

    #[test]
    fn each_text_of_the_table_is_judged_as_the_cli_judges_it() {
        let table = table();
        assert!(!table.cases.is_empty());
        for (text, refusal) in table.cases {
            assert_eq!(check_notice_text(&text).err(), refusal, "{text:?}");
        }
        for text in table.kept {
            assert_eq!(check_notice_text(&text), Ok(()), "{text:?}");
        }
    }

    #[test]
    fn a_notice_is_one_to_two_hundred_and_eighty_code_points() {
        assert_eq!(check_notice_text(&"한".repeat(280)), Ok(()));
        assert_eq!(
            check_notice_text(&"한".repeat(281)),
            Err(NoticeTextRefusal::TooLong)
        );
        assert_eq!(check_notice_text(""), Err(NoticeTextRefusal::Empty));
    }

    #[test]
    fn a_character_nobody_sees_is_refused_and_no_other() {
        let code = |hex: &String| u32::from_str_radix(hex, 16).unwrap();
        let refused: Vec<(u32, u32)> = table()
            .refused
            .iter()
            .map(|(first, last)| (code(first), code(last)))
            .collect();
        for character in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
            let listed = refused
                .iter()
                .any(|(first, last)| (*first..=*last).contains(&u32::from(character)));
            assert_eq!(is_unseen_character(character), listed, "{character:?}");
        }
    }

    #[test]
    fn a_refusal_is_named_as_the_app_and_the_cli_name_it() {
        assert_eq!(
            serde_json::to_value(NoticeTextRefusal::FormatCharacter).unwrap(),
            serde_json::json!("format_character")
        );
    }
}
