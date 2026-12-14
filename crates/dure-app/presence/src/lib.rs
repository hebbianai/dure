//! The system's own question: Touch ID or the account password, on macOS.
//!
//! The system draws this prompt and checks the answer, outside Dure. A
//! program that asks for it can choose when, but not who answers: what keeps
//! an agent out is that it has no finger and doesn't know the account
//! password. Typed input does reach the prompt's password field.
//!
//! Dure writes the prompt's words itself, from what it asks about, in every
//! language it has them in. They are shown in the computer's language, which
//! only an administrator can change, and once more in the account's when
//! that is another: any program of the account can change that one, and the
//! system's half of the sentence doesn't follow at once.
//!
//! Off macOS there is no prompt: asking is always [`PresenceError::Unavailable`].

use std::collections::HashMap;
use std::sync::{Mutex, TryLockError};
use std::time::Duration;

#[cfg(target_os = "macos")]
mod macos;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresenceError {
    /// The person, or the system on their behalf, closed the prompt, or
    /// nobody answered in time.
    Cancelled,
    /// Someone answered, and it was not this account's finger or password.
    Failed,
    /// This computer can't ask now: no password is set, or no prompt can be
    /// shown.
    Unavailable,
    /// Another question is open.
    Busy,
}

/// The most UTF-16 units of words a prompt shows. The system cuts a longer
/// reason (at 512 units on macOS 15), which could cut off what matters.
pub const MAX_WORDS_UTF16: usize = 500;

/// The languages a person may read, as the system names them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Languages {
    /// The computer's. Only an administrator changes it.
    pub computer: Option<String>,
    /// The account's. Any of its programs can change it.
    pub account: Option<String>,
}

/// The languages of this computer and account, as the system names them.
#[must_use]
pub fn languages() -> Languages {
    #[cfg(target_os = "macos")]
    return macos::languages();
    #[cfg(not(target_os = "macos"))]
    Languages::default()
}

/// How long a prompt closed for taking too long has to say so: [`ask`]
/// returns at most this long after its `limit`.
pub const CLOSE_WAIT: Duration = Duration::from_secs(5);

/// Shows `reason` after this program's name, and returns once the person
/// passed, or `limit` has gone by, which closes the prompt as cancelled.
/// Blocks, so never call it where blocking stalls others; one question is
/// open at a time in this process.
pub fn ask(reason: &str, limit: Option<Duration>) -> Result<(), PresenceError> {
    static OPEN: Mutex<()> = Mutex::new(());
    alone(&OPEN, PresenceError::Busy, || {
        #[cfg(target_os = "macos")]
        return macos::ask(reason, limit);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (reason, limit);
            Err(PresenceError::Unavailable)
        }
    })
}

/// Lets one question guarded by `open` be open at a time in this process,
/// so one touch never meets two of its questions: another is refused with
/// `busy`. Another program's prompt is not guarded by it.
pub fn alone<E>(open: &Mutex<()>, busy: E, ask: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
    let _open = match open.try_lock() {
        Ok(open) => open,
        // It guards no data, so a question that panicked left nothing wrong.
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return Err(busy),
    };
    ask()
}

/// One language's phrases, by name.
pub type Copy = HashMap<String, String>;

/// Phrases in every language Dure has them in, English canonical.
#[derive(Debug)]
pub struct Phrases {
    languages: HashMap<String, Copy>,
}

impl Phrases {
    /// From a map of languages (`en`, `ko`, …) to their phrases, which has
    /// English.
    ///
    /// # Panics
    /// When `source` isn't such a map: phrases are part of the build.
    #[must_use]
    pub fn parse(source: &str) -> Self {
        let languages: HashMap<String, Copy> =
            serde_json::from_str(source).expect("the prompt's phrases are a map of languages");
        assert!(
            languages.contains_key("en"),
            "the prompt's phrases have English"
        );
        Self { languages }
    }

    /// The phrases for a language as the system names it, such as `ko-KR`,
    /// or the English ones.
    #[must_use]
    pub fn of(&self, language: Option<&str>) -> &Copy {
        language
            .and_then(|name| name.split(['-', '_']).next())
            .and_then(|name| self.languages.get(name))
            .unwrap_or(&self.languages["en"])
    }

    /// What the system shows after the program's name: the phrase in the
    /// computer's language, and once more in the account's if that is
    /// another, as a paragraph of its own. The system cuts words longer
    /// than [`MAX_WORDS_UTF16`]; see [`Self::words_within`].
    pub fn words<E>(
        &self,
        languages: &Languages,
        phrase: impl Fn(&Copy) -> Result<String, E>,
    ) -> Result<String, E> {
        let computer = self.of(languages.computer.as_deref());
        let account = self.of(languages.account.as_deref());
        let mut words = phrase(computer)?;
        if !std::ptr::eq(computer, account) {
            words.push_str("\n\n");
            words.push_str(&phrase(account)?);
        }
        Ok(words)
    }

    /// [`Self::words`] while they fit in [`MAX_WORDS_UTF16`], which the
    /// system shows whole; otherwise the phrase in the computer's language
    /// alone: an administrator chose that one, while any program of the
    /// account can choose the account's.
    pub fn words_within<E>(
        &self,
        languages: &Languages,
        phrase: impl Fn(&Copy) -> Result<String, E>,
    ) -> Result<String, E> {
        let words = self.words(languages, &phrase)?;
        if words.encode_utf16().count() <= MAX_WORDS_UTF16 {
            return Ok(words);
        }
        phrase(self.of(languages.computer.as_deref()))
    }
}

/// Puts each value in its place once. A value is never read as a phrase, so
/// a name that looks like a place stays a name.
///
/// # Panics
/// When a place is unclosed or has no value: phrases are part of the build.
#[must_use]
pub fn fill(phrase: &str, values: &[(&str, String)]) -> String {
    let mut filled = String::with_capacity(phrase.len());
    let mut rest = phrase;
    while let Some((before, after)) = rest.split_once('{') {
        filled.push_str(before);
        let (place, after) = after.split_once('}').expect("each place is closed");
        let value = values.iter().find(|(name, _)| *name == place);
        filled.push_str(&value.expect("each place has a value").1);
        rest = after;
    }
    filled.push_str(rest);
    filled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phrases() -> Phrases {
        Phrases::parse(r#"{"en": {"go": "go to {place}"}, "ko": {"go": "{place}(으)로 가기"}}"#)
    }

    #[test]
    fn the_words_are_in_the_computers_language_and_again_in_the_accounts() {
        let phrases = phrases();
        let go = |copy: &Copy| Ok::<_, ()>(fill(&copy["go"], &[("place", "{place}".into())]));
        let english = Languages::default();
        assert_eq!(phrases.words(&english, go), Ok("go to {place}".into()));
        let both = Languages {
            computer: Some("en-US".into()),
            account: Some("ko-KR".into()),
        };
        assert_eq!(
            phrases.words(&both, go),
            Ok("go to {place}\n\n{place}(으)로 가기".into())
        );
        let unknown = Languages {
            computer: Some("xx".into()),
            account: Some("en".into()),
        };
        assert_eq!(phrases.words(&unknown, go), Ok("go to {place}".into()));
    }

    #[test]
    fn two_languages_that_dont_fit_leave_the_computers_alone() {
        let phrases = phrases();
        let both = Languages {
            computer: Some("ko-KR".into()),
            account: Some("en-US".into()),
        };
        let place = |length: usize| {
            move |copy: &Copy| Ok::<_, ()>(fill(&copy["go"], &[("place", "a".repeat(length))]))
        };
        let fits = phrases.words_within(&both, place(200)).unwrap();
        assert!(fits.contains("\n\ngo to"));
        assert!(
            phrases
                .words(&both, place(300))
                .unwrap()
                .encode_utf16()
                .count()
                > MAX_WORDS_UTF16
        );
        let long = phrases.words_within(&both, place(300)).unwrap();
        assert_eq!(long, format!("{}(으)로 가기", "a".repeat(300)));
        assert!(long.encode_utf16().count() <= MAX_WORDS_UTF16);
    }

    #[test]
    fn one_question_is_open_at_a_time() {
        let open = Mutex::new(());
        let busy = PresenceError::Busy;
        let answer = alone(&open, busy, || alone(&open, busy, || Ok(())));
        assert_eq!(answer, Err(PresenceError::Busy));
        assert_eq!(alone(&open, busy, || Ok(())), Ok(()));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn off_macos_nobody_is_asked() {
        assert_eq!(ask("run a test", None), Err(PresenceError::Unavailable));
    }
}
