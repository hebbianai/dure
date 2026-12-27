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

/// `value` as one POSIX shell word, bare where the shell reads it as itself:
/// a word of letters, digits and `@%+=:,./_-` that does not start with `=`
/// (which zsh expands). Any other word is quoted. For command text that is
/// also compared as it is written, such as a provider's launch command.
pub fn word(value: &str) -> std::borrow::Cow<'_, str> {
    let bare = !value.is_empty() && !value.starts_with('=') && value.bytes().all(bare);
    if bare {
        value.into()
    } else {
        quote(value).into()
    }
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

/// Whether the shell reads `byte` as itself anywhere in a word.
fn bare(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"@%+=:,./_-".contains(&byte)
}

/// The words of `text`, which [`word`], [`quote`] or [`join`] wrote, for a
/// computer whose programs take their arguments without a shell. `None` for
/// anything these don't write, so that no shell syntax is taken for a word.
pub fn split(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut open: Option<String> = None;
    let mut rest = text;
    while let Some(first) = rest.bytes().next() {
        if first == b' ' {
            words.extend(open.take());
            rest = &rest[1..];
            continue;
        }
        // zsh looks up a program for a leading `=`, so `word` quotes it.
        if first == b'=' && open.is_none() {
            return None;
        }
        let word = open.get_or_insert_default();
        if first == b'\'' {
            let (literal, after) = rest[1..].split_once('\'')?;
            word.push_str(literal);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("\"'\"") {
            word.push('\'');
            rest = after;
        } else if bare(first) {
            word.push(char::from(first));
            rest = &rest[1..];
        } else {
            return None;
        }
    }
    words.extend(open);
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::{join, quote, split, word};

    #[test]
    fn reads_back_the_words_it_wrote_and_nothing_else() {
        let words = [
            "claude",
            "--settings",
            r"C:\Users\a person\s.json",
            "",
            "it's",
            "'",
            "''",
            "a & b | %PATH% \"c\" $(d)\n",
            "ü 漢",
            "--resume=x",
        ];
        assert_eq!(split(&join(words)).unwrap(), words);
        let bare = words.map(|value| word(value).into_owned()).join(" ");
        assert_eq!(split(&bare).unwrap(), words);
        assert_eq!(split("").unwrap(), Vec::<String>::new());
        for syntax in [
            "a; b", "a && b", "a | b", "$HOME", "`id`", "a > b", "\"a b\"", "'open", r"a\ b",
            "a\nb", "~/x", "*", "=ls",
        ] {
            assert_eq!(split(syntax), None, "{syntax}");
        }
    }

    #[test]
    fn leaves_a_word_the_shell_reads_as_itself_bare() {
        for plain in [
            "agy",
            "--resume=",
            "check_for_update_on_startup=false",
            "a/b.c:d,e@f%g+h",
        ] {
            assert_eq!(word(plain), plain);
        }
    }

    #[test]
    fn quotes_a_word_the_shell_would_change() {
        assert_eq!(word("{\"agentMode\":\"\"}"), "'{\"agentMode\":\"\"}'");
        assert_eq!(word(""), "''");
        assert_eq!(word("=ls"), "'=ls'");
        assert_eq!(word("~/x"), "'~/x'");
        assert_eq!(word("a b"), "'a b'");
        assert_eq!(word("o'brien"), quote("o'brien"));
    }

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
