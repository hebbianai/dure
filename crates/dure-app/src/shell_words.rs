//! POSIX shell words for command text that a shell parses: SSH remote
//! commands, `sh -c` scripts, generated launchers and hook commands, and the
//! arguments `adb shell` joins on the device. The app and the backend both
//! quote through this module.
//!
//! Quoting here is the command-injection boundary for every interpolated
//! value (H3), so each caller uses this one owner instead of its own copy.

/// Quote `value` as one POSIX shell word.
///
/// Single quotes keep every byte literal, including `$`, `` ` ``, `\` and
/// newlines. Each `'` in `value` closes the quote, adds a double-quoted `'`
/// and reopens it.
pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// Quote each word and join them with spaces, as one argument list for the
/// shell.
pub fn join<I>(words: I) -> String
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    words
        .into_iter()
        .map(|word| quote(word.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::{join, quote};

    #[test]
    fn quotes_a_plain_word() {
        assert_eq!(quote("plain"), "'plain'");
    }

    #[test]
    fn quotes_an_empty_string_as_an_empty_word() {
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn escapes_each_apostrophe_outside_the_quotes() {
        assert_eq!(quote("/tmp/a'b"), "'/tmp/a'\"'\"'b'");
        assert_eq!(quote("o'brien"), "'o'\"'\"'brien'");
    }

    #[test]
    fn keeps_an_existing_escape_sequence_literal() {
        assert_eq!(quote("a'\\''b"), "'a'\"'\"'\\'\"'\"''\"'\"'b'");
    }

    #[test]
    fn keeps_newlines_inside_one_word() {
        assert_eq!(quote("one\ntwo"), "'one\ntwo'");
    }

    #[test]
    fn joins_quoted_words_with_spaces() {
        assert_eq!(join(["a b", "it's", ""]), "'a b' 'it'\"'\"'s' ''");
        assert_eq!(join(Vec::<String>::new()), "");
    }

    #[cfg(unix)]
    #[test]
    fn a_posix_shell_reads_each_quoted_word_back_unchanged() {
        let words = [
            "",
            "plain",
            "a b",
            "it's",
            "'",
            "''",
            "a'\\''b",
            "one\ntwo\n",
            "$HOME `id` $(id) \\ \" ; | & * ?",
            "-n",
        ];
        let script = format!(
            "for word in {}; do printf '%s\\0' \"$word\"; done",
            join(words)
        );
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let mut read_back = output.stdout.split(|byte| *byte == 0).collect::<Vec<_>>();
        assert_eq!(read_back.pop(), Some(&b""[..]));
        assert_eq!(read_back, words.map(str::as_bytes));
    }
}
