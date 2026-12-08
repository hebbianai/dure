//! The handle a host gives someone who comes in under a display name.

use crate::id::Handle;

/// The longest handle made here: as long as a [`Handle`] may be.
const MAX_BYTES: usize = 32;
/// The handle of someone whose name has no letter a handle is written with.
const PLAIN: &str = "member";

/// The `turn`th handle to try for someone called `display_name`, from one:
/// their name as a handle is written, and after the first a number behind
/// it. A name that has no such letters gives a plain word. Every turn gives
/// another handle, so one of them is free.
pub(crate) fn suggested(display_name: &str, turn: u32) -> Handle {
    let lowercase = display_name.to_ascii_lowercase();
    let words: Vec<String> = lowercase
        .split(|character: char| character.is_ascii() && !character.is_ascii_alphanumeric())
        .map(|word| word.chars().filter(char::is_ascii).collect())
        .filter(|word: &String| !word.is_empty())
        .collect();
    let number = match turn {
        0 | 1 => None,
        more => Some(format!("-{more}")),
    }
    .unwrap_or_default();
    let mut handle = words.join("-");
    handle.truncate(MAX_BYTES - number.len());
    let name = match handle.trim_end_matches('-') {
        "" => PLAIN,
        name => name,
    };
    Handle::new(format!("{name}{number}")).expect("lowercase words and a number")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(display_name: &str) -> String {
        suggested(display_name, 1).to_string()
    }

    #[test]
    fn a_handle_is_the_name_in_lowercase_words() {
        for (name, handle) in [
            ("Theo", "theo"),
            ("Mina Park", "mina-park"),
            ("  J. R.  Olsen ", "j-r-olsen"),
            ("theo_2", "theo-2"),
            ("7 Seas", "7-seas"),
        ] {
            assert_eq!(first(name), handle, "{name:?}");
        }
    }

    #[test]
    fn a_name_without_such_letters_gives_a_plain_word() {
        for name in ["\u{bbfc}\u{c544}", "\u{1f984}", "...", ""] {
            assert_eq!(first(name), "member", "{name:?}");
        }
        // What can be written is kept, so the handle still reads as the name.
        assert_eq!(first("Jos\u{e9} Silva"), "jos-silva");
    }

    #[test]
    fn every_turn_gives_another_handle_that_is_not_too_long() {
        let long = "Maximiliana Alexandrina Konstantinopoulou";
        for name in ["Theo", long, "\u{bbfc}\u{c544}"] {
            let handles: Vec<String> = (1..=120)
                .map(|turn| suggested(name, turn).to_string())
                .collect();
            let mut once = handles.clone();
            once.sort();
            once.dedup();
            assert_eq!(once.len(), handles.len(), "{name:?}");
            // Each is one a person could have typed.
            for handle in &handles {
                assert!(Handle::new(handle.clone()).is_ok(), "{handle:?}");
            }
        }
        assert_eq!(suggested("Theo", 2).as_str(), "theo-2");
        assert_eq!(first(long), "maximiliana-alexandrina-konstant");
        // A cut never leaves a dash before the number.
        assert_eq!(
            suggested("Maximiliana Alexandrina Konst", 3).as_str(),
            "maximiliana-alexandrina-konst-3"
        );
    }
}
