//! Text from the computer that a phone shows as written.
//!
//! Text crosses only where a person reads it as it is: no control
//! character, no character that reorders text or draws nothing, as for an
//! approval's text ([`is_drawn_as_written`]). A provider's own words about an
//! error cross only where they cannot carry a credential or a path, such as
//! another account's profile directory; otherwise the phone says Dure's own
//! sentence for the closed reason alone.

use dure_provider_hooks::native_approval::is_drawn_as_written;

/// The longest token, such as a provider's error class, a phone is shown.
const MAX_TOKEN_BYTES: usize = 64;

/// The shortest run of letters, digits and `_-+=` that reads as a key or a
/// token rather than a word.
const TOKEN_RUN_CHARS: usize = 32;

/// Whether `text` is one word a phone shows as written: an id, a class or a
/// version.
pub(crate) fn is_shown_word(text: &str) -> bool {
    is_drawn_as_written(text) && !text.contains([' ', '\n'])
}

/// `text` when it is a bounded word a phone shows as written.
pub(crate) fn shown_token(text: String) -> Option<String> {
    (text.len() <= MAX_TOKEN_BYTES && is_shown_word(&text)).then_some(text)
}

/// A provider's words about an error when a phone may show them as written:
/// none of it masked as a credential (the Claude driver writes `***` in its
/// place), no word that is a path or a URL (a backslash, `~/`, or two
/// slashes), and no run long enough to be a key or a token.
pub(crate) fn shown_provider_words(words: String) -> Option<String> {
    let path =
        |word: &str| word.contains('\\') || word.contains("~/") || word.matches('/').count() >= 2;
    (is_drawn_as_written(&words)
        && !words.contains("***")
        && !words.split_whitespace().any(path)
        && !has_token_run(&words))
    .then_some(words)
}

fn has_token_run(text: &str) -> bool {
    let mut run = 0;
    text.chars().any(|character| {
        run = if character.is_ascii_alphanumeric() || "_-+=".contains(character) {
            run + 1
        } else {
            0
        };
        run >= TOKEN_RUN_CHARS
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_one_bounded_word_drawn_as_written() {
        assert_eq!(
            shown_token("server_error".into()),
            Some("server_error".into())
        );
        assert_eq!(shown_token("2.1.290".into()), Some("2.1.290".into()));
        for refused in [
            "two words",
            "line\nbreak",
            "bell\u{7}",
            "zero\u{200b}width",
            "right\u{202e}left",
            "",
        ] {
            assert_eq!(shown_token(refused.into()), None, "{refused:?}");
        }
        assert_eq!(shown_token("a".repeat(MAX_TOKEN_BYTES + 1)), None);
    }

    /// Claude's words for each failure #1230 reproduced cross; words that
    /// could name a credential or another account's files do not.
    #[test]
    fn provider_words_cross_only_without_a_credential_or_a_path() {
        for words in [
            r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            "API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required. Run 'claude update' to update.",
            "There's an issue with the selected model (claude-sonnet-4-5-20250929). Run /model to pick a different model.",
            "Failed to authenticate. API Error: 401 OAuth token has expired.",
            "API Error: Connection error. (ECONNRESET)",
            "request req_011CUZ6h3tSqo7SXwY8ycWJt failed",
        ] {
            assert_eq!(shown_provider_words(words.into()).as_deref(), Some(words));
        }
        for words in [
            "ENOENT: no such file or directory, open '/Users/someone/.claude-work/.credentials.json'",
            "Could not read ~/.claude/settings.json",
            r"Access denied: C:\Users\someone\AppData",
            "Proxy https://***@proxy.example.test refused the request",
            "Invalid API key sk-ant-***",
            "Invalid key: abcdefghijklmnopqrstuvwxyz0123456789ABCD",
            "See https://docs.example.test/errors for details",
            "words\u{200b} with an invisible character",
            "   ",
        ] {
            assert_eq!(shown_provider_words(words.into()), None, "{words:?}");
        }
    }
}
