//! What a person's file is called on disk.
//!
//! A message's own folder numbers its files ([`stored_file_name`]). A kept
//! folder keeps the person's names ([`check_file_name`]), and a name that is
//! taken there gets the next free one ([`numbered_name`]). A name reaches the
//! prompt that names the file by its path, so nothing that could change how
//! that line reads is taken: no line or paragraph separator, no direction
//! control, no leading or trailing space.

use std::path::{Component, Path};

use crate::PARTIAL_PREFIX;

/// The longest name a person's file may have, in bytes.
pub const MAX_FILE_NAME_BYTES: usize = 255;
/// The longest sanitized name a stored file keeps, in bytes.
pub const MAX_STORED_NAME_BYTES: usize = 160;

/// `file_name` with nothing but letters, digits, `.`, `-` and `_`, cut to
/// [`MAX_STORED_NAME_BYTES`]: no path, quote or shell syntax survives.
#[must_use]
pub fn safe_file_name(file_name: &str) -> String {
    let mut safe = String::new();
    for character in file_name.chars() {
        let replacement = if character.is_alphanumeric()
            || character == '.'
            || character == '-'
            || character == '_'
        {
            character
        } else {
            '_'
        };
        if safe.len() + replacement.len_utf8() > MAX_STORED_NAME_BYTES {
            break;
        }
        safe.push(replacement);
    }
    if safe.is_empty() {
        "file".to_string()
    } else {
        safe
    }
}

/// The name the `index`th file of a message is stored under, so two files of
/// one name stay apart.
#[must_use]
pub fn stored_file_name(index: usize, file_name: &str) -> String {
    format!("{index}-{}", safe_file_name(file_name))
}

/// `file_name` with `-<n>` before its extension: `shot.png` → `shot-2.png`,
/// `notes` → `notes-2`, `.env` → `.env-2`.
#[must_use]
pub fn numbered_name(file_name: &str, n: usize) -> String {
    match file_name.rfind('.') {
        Some(dot) if dot > 0 => format!("{}-{n}{}", &file_name[..dot], &file_name[dot..]),
        _ => format!("{file_name}-{n}"),
    }
}

/// Characters that change how a line reads without being seen: line and
/// paragraph separators and direction controls.
fn reshapes_a_line(character: char) -> bool {
    matches!(
        character,
        '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// A name Windows reads as a device, or cannot keep: `CON`, `PRN`, `AUX`,
/// `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9` (with `¹²³` too), `CONIN$` and
/// `CONOUT$`, with or without an extension, and a name ending in `.`.
#[must_use]
pub fn reserved_on_windows(file_name: &str) -> bool {
    if file_name.ends_with('.') {
        return true;
    }
    let base = file_name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let mut characters = base.chars();
    let device: String = characters.by_ref().take(3).collect();
    let rest: Vec<char> = characters.collect();
    matches!(device.as_str(), "COM" | "LPT")
        && matches!(rest.as_slice(), ['1'..='9' | '¹' | '²' | '³'])
}

/// Check that `file_name` names one file in a folder, as a person gave it:
/// a single plain path component (not `.` or `..`, no separator, no drive or
/// root), at most [`MAX_FILE_NAME_BYTES`], no control character, nothing that
/// reshapes a line, no leading or trailing space, and not a name this crate
/// writes under ([`PARTIAL_PREFIX`]). On Windows `\` and `:` are refused too,
/// and the names Windows reserves ([`reserved_on_windows`]).
///
/// # Errors
/// When it is not such a name.
pub fn check_file_name(file_name: &str) -> Result<(), String> {
    let mut components = Path::new(file_name).components();
    let one_plain = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(name)), None) if name == file_name
    );
    if !one_plain
        || file_name.len() > MAX_FILE_NAME_BYTES
        || file_name.contains('/')
        || file_name
            .chars()
            .any(|character| character.is_control() || reshapes_a_line(character))
        || file_name.trim() != file_name
        || file_name.starts_with(PARTIAL_PREFIX)
        || (cfg!(windows) && (file_name.contains(['\\', ':']) || reserved_on_windows(file_name)))
    {
        return Err(format!("dropped_file_name_invalid: {file_name:?}"));
    }
    Ok(())
}

/// Check a message's names: each a name ([`check_file_name`]), none repeated.
///
/// # Errors
/// For the first name that is not one or repeats.
pub fn check_file_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for name in names {
        check_file_name(name)?;
        if !seen.insert(name) {
            return Err(format!("dropped_file_name_duplicate: {name}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names_preserve_unicode_and_remove_path_or_shell_syntax() {
        assert_eq!(
            stored_file_name(2, "../hello world-한글'$(x).txt"),
            "2-.._hello_world-한글___x_.txt"
        );
        assert_eq!(safe_file_name(""), "file");
        assert_eq!(
            safe_file_name(&"가".repeat(100)).len(),
            MAX_STORED_NAME_BYTES / 3 * 3
        );
    }

    #[test]
    fn a_taken_name_gets_a_number_before_its_extension() {
        assert_eq!(numbered_name("shot.png", 2), "shot-2.png");
        assert_eq!(numbered_name("archive.tar.gz", 3), "archive.tar-3.gz");
        assert_eq!(numbered_name("notes", 2), "notes-2");
        assert_eq!(numbered_name(".env", 2), ".env-2");
    }

    #[test]
    fn a_name_is_one_plain_file_name() {
        // A macOS screenshot's name has a narrow no-break space before "PM".
        for name in [
            "shot.png",
            "스크린샷 1.png",
            "..hidden",
            "a..b",
            "Screenshot 2026-12-13 at 9.41.07\u{202f}PM.png",
        ] {
            assert!(check_file_name(name).is_ok(), "{name}");
        }
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "/abs.png",
            "../up.png",
            "a\nb",
            &"a".repeat(256),
            " leading.png",
            "trailing.png ",
            "tab\t.png",
            "line\u{2028}break.png",
            "para\u{2029}graph.png",
            "\u{202e}gnp.exe",
            "isolate\u{2066}.png",
            ".dure-partial-123",
        ] {
            assert!(check_file_name(name).is_err(), "{name:?}");
        }
        #[cfg(windows)]
        for name in ["a\\b.png", "C:x.png", "..\\up.png", "CON.txt", "name."] {
            assert!(check_file_name(name).is_err(), "{name:?}");
        }
        assert!(check_file_names(["a", "b"]).is_ok());
        assert!(
            check_file_names(["a", "a"])
                .unwrap_err()
                .starts_with("dropped_file_name_duplicate:")
        );
    }

    #[test]
    fn knows_the_names_windows_reserves() {
        for name in [
            "CON",
            "con.txt",
            "Nul.tar.gz",
            "AUX",
            "PRN.png",
            "COM1",
            "com9.log",
            "LPT3",
            "COM¹.txt",
            "LPT³",
            "CONIN$",
            "conout$.txt",
            "CON .txt",
            "ends.",
            "dots...",
        ] {
            assert!(reserved_on_windows(name), "{name}");
        }
        for name in [
            "console.txt",
            "COM10",
            "COM0",
            "LPT",
            "nul-file.png",
            "icon.png",
            "CONIN",
        ] {
            assert!(!reserved_on_windows(name), "{name}");
        }
    }
}
