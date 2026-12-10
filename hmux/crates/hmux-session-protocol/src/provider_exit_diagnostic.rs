//! What a managed provider says about how the program it ran ended.
//!
//! A provider process can run another program and see what Hmux cannot:
//! Dure's Claude relay is the provider of its Hmux session and runs Claude
//! with Claude's stderr on a pipe. When that program ends, the provider can
//! leave one diagnostic: the program's own exit status or signal and the
//! last lines it wrote to stderr. Hmux keeps it only with the session's
//! recorded failure and never streams it.
//!
//! The provider builds the diagnostic with
//! [`ProviderExitDiagnostic::from_stderr_tail`], which takes what looks like
//! a credential out with the provider's redactor. Hmux holds what it reads to
//! the same bounds with [`ProviderExitDiagnostic::bounded`].

use crate::is_program_status_format_char;
use serde::{Deserialize, Serialize};

/// The most lines of stderr a diagnostic keeps: the last ones.
pub const PROVIDER_EXIT_STDERR_MAX_LINES: usize = 32;
/// The most bytes of stderr a diagnostic keeps.
pub const PROVIDER_EXIT_STDERR_MAX_BYTES: usize = 8 * 1024;
/// The longest signal name, such as `SIGKILL`, a diagnostic keeps.
const SIGNAL_MAX_BYTES: usize = 16;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProviderExitDiagnostic {
    /// The program's exit status, when it exited.
    pub exit_code: Option<i32>,
    /// The signal that ended the program, such as `SIGKILL`.
    pub signal: Option<String>,
    /// The last lines the program wrote to stderr, without terminal control
    /// sequences.
    pub stderr_tail: String,
    /// Whether the program wrote more to stderr than `stderr_tail` keeps.
    pub stderr_truncated: bool,
}

impl ProviderExitDiagnostic {
    /// A diagnostic from the end of what the program wrote to stderr.
    /// `head_cut` says the text starts partway through a line, because the
    /// provider kept only a bounded tail; that partial line is left out, or
    /// its partial word when the text has no line break, so the end of a
    /// secret the cut went through never stays.
    /// `redact` takes what looks like a secret out of the text once terminal
    /// control is gone from it, so no escape sequence can split a secret it
    /// would recognize, and before the text is cut to its last lines.
    #[must_use]
    pub fn from_stderr_tail(
        exit_code: Option<i32>,
        signal: Option<&str>,
        stderr: &str,
        head_cut: bool,
        redact: impl FnOnce(&str) -> String,
    ) -> Self {
        let stderr = displayable_text(stderr);
        let whole_lines = if head_cut {
            stderr
                .split_once('\n')
                .or_else(|| stderr.split_once(char::is_whitespace))
                .map_or("", |(_, rest)| rest)
        } else {
            stderr.as_str()
        };
        let (stderr_tail, cut) = last_lines(&displayable_text(&redact(whole_lines)));
        Self {
            exit_code,
            signal: signal
                .filter(|name| is_signal_name(name))
                .map(str::to_owned),
            stderr_tail,
            stderr_truncated: head_cut || cut,
        }
    }

    /// This diagnostic held to these bounds, for a reader that cannot trust
    /// its writer to have applied them.
    #[must_use]
    pub fn bounded(self) -> Self {
        let (stderr_tail, cut) = last_lines(&displayable_text(&self.stderr_tail));
        Self {
            exit_code: self.exit_code,
            signal: self.signal.filter(|name| is_signal_name(name)),
            stderr_tail,
            stderr_truncated: self.stderr_truncated || cut,
        }
    }
}

fn is_signal_name(name: &str) -> bool {
    name.len() <= SIGNAL_MAX_BYTES
        && name.starts_with("SIG")
        && name.len() > 3
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// The text with line ends made `\n`, and without terminal escape sequences,
/// control characters other than newline and tab, or invisible formatting
/// characters, so printing it cannot move a terminal's cursor, change its
/// colours or hide text.
fn displayable_text(text: &str) -> String {
    let mut displayable = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\r' => {
                if characters.peek() != Some(&'\n') {
                    displayable.push('\n');
                }
            }
            '\n' | '\t' => displayable.push(character),
            '\u{1b}' => skip_escape_sequence(&mut characters),
            _ if character.is_control() || is_program_status_format_char(character) => {}
            _ => displayable.push(character),
        }
    }
    displayable
}

/// Skips the rest of an escape sequence whose ESC was just read: a control
/// sequence (`ESC [`, parameter and intermediate bytes, a final byte), an
/// operating system command or string (`ESC ]`, `ESC P`, `ESC X`, `ESC ^`,
/// `ESC _` … BEL or `ESC \`), an escape with intermediate bytes such as
/// `ESC ( B`, or a two-character escape. A line break ends any of them and
/// is kept, so an unfinished one never hides the lines after it.
fn skip_escape_sequence(characters: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    let within =
        |range: std::ops::RangeInclusive<char>| move |character: &char| range.contains(character);
    match characters.next_if(|character| *character != '\n') {
        Some('[') => {
            while characters.next_if(within('\u{20}'..='\u{3f}')).is_some() {}
            characters.next_if(within('\u{40}'..='\u{7e}'));
        }
        Some(']' | 'P' | 'X' | '^' | '_') => {
            while let Some(character) = characters.next_if(|character| *character != '\n') {
                if character == '\u{7}'
                    || (character == '\u{1b}' && characters.next_if_eq(&'\\').is_some())
                {
                    break;
                }
            }
        }
        Some('\u{20}'..='\u{2f}') => {
            while characters.next_if(within('\u{20}'..='\u{2f}')).is_some() {}
            characters.next_if(within('\u{30}'..='\u{7e}'));
        }
        _ => {}
    }
}

/// The last whole lines of `text` within both bounds, without blank lines at
/// either end, and whether anything else was left out.
fn last_lines(text: &str) -> (String, bool) {
    let text = text.trim_matches('\n');
    let mut kept_from = text.len();
    let mut lines = 0;
    while lines < PROVIDER_EXIT_STDERR_MAX_LINES && kept_from > 0 {
        let line_end = if lines == 0 {
            text.len()
        } else {
            kept_from - 1
        };
        let line_start = text[..line_end]
            .rfind('\n')
            .map_or(0, |newline| newline + 1);
        if text.len() - line_start > PROVIDER_EXIT_STDERR_MAX_BYTES {
            break;
        }
        kept_from = line_start;
        lines += 1;
    }
    if lines == 0 && !text.is_empty() {
        // Its last line alone is longer than the byte bound: keep its end.
        kept_from = text.len() - PROVIDER_EXIT_STDERR_MAX_BYTES;
        while !text.is_char_boundary(kept_from) {
            kept_from += 1;
        }
    }
    let kept = text[kept_from..].trim_start_matches('\n');
    (kept.to_owned(), kept_from > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostic(stderr: &str, head_cut: bool) -> ProviderExitDiagnostic {
        ProviderExitDiagnostic::from_stderr_tail(Some(0), None, stderr, head_cut, str::to_owned)
    }

    #[test]
    fn redacts_after_terminal_control_is_gone_and_before_the_cut() {
        let seen = std::cell::RefCell::new(String::new());
        let kept = ProviderExitDiagnostic::from_stderr_tail(
            None,
            None,
            "partial-head\nkey: \u{1b}[1msecret-value\u{1b}[0m\n",
            true,
            |text| {
                *seen.borrow_mut() = text.to_owned();
                text.replace("secret-value", "[redacted]")
            },
        );
        assert_eq!(*seen.borrow(), "key: secret-value\n");
        assert_eq!(kept.stderr_tail, "key: [redacted]");
    }

    #[test]
    fn keeps_the_last_whole_lines_within_the_line_bound() {
        let stderr = (1..=40).map(|n| format!("line {n}\n")).collect::<String>();
        let kept = diagnostic(&stderr, false);
        let expected = (9..=40)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(kept.stderr_tail, expected);
        assert!(kept.stderr_truncated);

        let short = diagnostic("one\ntwo\n", false);
        assert_eq!(short.stderr_tail, "one\ntwo");
        assert!(!short.stderr_truncated);
    }

    #[test]
    fn keeps_whole_lines_within_the_byte_bound() {
        let line = "x".repeat(1000);
        let stderr = (0..10).map(|n| format!("{n}{line}\n")).collect::<String>();
        let kept = diagnostic(&stderr, false);
        assert!(kept.stderr_tail.len() <= PROVIDER_EXIT_STDERR_MAX_BYTES);
        assert!(
            kept.stderr_tail.starts_with('2'),
            "{}",
            &kept.stderr_tail[..4]
        );
        assert_eq!(kept.stderr_tail.lines().count(), 8);
        assert!(kept.stderr_truncated);
    }

    #[test]
    fn keeps_the_end_of_one_line_longer_than_the_byte_bound() {
        let stderr = format!(
            "{}é{}",
            "a".repeat(PROVIDER_EXIT_STDERR_MAX_BYTES),
            "b".repeat(9)
        );
        let kept = diagnostic(&stderr, false);
        assert!(kept.stderr_tail.len() <= PROVIDER_EXIT_STDERR_MAX_BYTES);
        assert!(kept.stderr_tail.ends_with("bbbbbbbbb"));
        assert!(kept.stderr_truncated);
    }

    #[test]
    fn a_cut_head_leaves_out_its_partial_line() {
        let kept = diagnostic("ken-tail-of-a-line\nwhole line\n", true);
        assert_eq!(kept.stderr_tail, "whole line");
        assert!(kept.stderr_truncated);
    }

    #[test]
    fn a_cut_head_without_a_line_break_leaves_out_its_partial_word() {
        // The cut went through a key whose prefix the redactor would know.
        let kept = diagnostic(
            "\u{1b}[31m03-Zq7Xw2Vb9Nc4Md1Lf6Kg3\u{1b}[0m rest of it",
            true,
        );
        assert_eq!(kept.stderr_tail, "rest of it");
        assert!(kept.stderr_truncated);
        assert_eq!(diagnostic("03-Zq7Xw2Vb9Nc4Md1Lf6Kg3", true).stderr_tail, "");
    }

    #[test]
    fn an_escape_with_intermediate_bytes_or_left_unfinished_hides_nothing_after_it() {
        assert_eq!(
            diagnostic("a\u{1b}(Bb\u{1b}[\nfatal\u{1b}]0;t\nlost\u{1b}", false).stderr_tail,
            "ab\nfatal\nlost"
        );
    }

    #[test]
    fn removes_terminal_control_and_invisible_formatting() {
        let stderr = "\u{1b}[31merror\u{1b}[0m: \u{1b}]0;title\u{7}bad\u{202e}x\r\nnext\rline\u{0}\u{7f}\u{9b}\tend";
        assert_eq!(
            diagnostic(stderr, false).stderr_tail,
            "error: badx\nnext\nline\tend"
        );
    }

    #[test]
    fn keeps_only_a_signal_name() {
        let named = ProviderExitDiagnostic::from_stderr_tail(
            None,
            Some("SIGKILL"),
            "",
            false,
            str::to_owned,
        );
        assert_eq!(named.signal.as_deref(), Some("SIGKILL"));
        for invalid in [
            "KILL",
            "SIG",
            "SIGkill",
            "SIG\u{1b}[2J",
            "SIGVERYLONGSIGNALNAME",
        ] {
            let diagnostic = ProviderExitDiagnostic::from_stderr_tail(
                None,
                Some(invalid),
                "",
                false,
                str::to_owned,
            );
            assert_eq!(diagnostic.signal, None, "{invalid:?}");
        }
    }

    #[test]
    fn bounding_what_a_reader_was_given_keeps_a_bounded_diagnostic_unchanged() {
        let stderr = (1..=40).map(|n| format!("line {n}\n")).collect::<String>();
        let written = ProviderExitDiagnostic::from_stderr_tail(
            None,
            Some("SIGTERM"),
            &stderr,
            true,
            str::to_owned,
        );
        assert_eq!(written.clone().bounded(), written);

        let unbounded = ProviderExitDiagnostic {
            exit_code: Some(1),
            signal: Some("not a signal".into()),
            stderr_tail: format!("\u{1b}[2J{stderr}"),
            stderr_truncated: false,
        };
        let unbounded = unbounded.bounded();
        assert_eq!(unbounded.signal, None);
        assert_eq!(
            unbounded.stderr_tail.lines().count(),
            PROVIDER_EXIT_STDERR_MAX_LINES
        );
        assert!(unbounded.stderr_tail.starts_with("line 9"));
        assert!(unbounded.stderr_truncated);
    }
}
