//! How an app notices that its device's key was used somewhere else.

use serde::{Deserialize, Serialize};

/// What an app knows of how often its device's key has proved itself. The
/// host counts every time and says the number when it opens a session.
///
/// An app has several connections at once, so answers come late, in another
/// order, or never. One of its own hellos therefore explains a use until a
/// number came that must include it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(from = "SavedUses", into = "SavedUses")]
pub struct KeyUses {
    /// The host's newest number.
    counted: u64,
    /// The hellos that may still be answered.
    waiting: u64,
    /// How many hellos ever ended without a number.
    unanswered: u64,
    /// How many of those the host's newest number must include, if the host
    /// counted them at all.
    settled: u64,
}

/// One hello of the app's own, from when it was sent until it ended.
#[derive(Debug)]
#[must_use = "a hello ends with a number or without one"]
pub struct SentHello {
    /// The host's newest number when it was sent.
    counted: u64,
    /// How many hellos had ended without a number by then.
    unanswered: u64,
}

impl KeyUses {
    /// The app is about to send a hello with this key.
    pub fn send(&mut self) -> SentHello {
        self.waiting = self.waiting.saturating_add(1);
        SentHello {
            counted: self.counted,
            unanswered: self.unanswered,
        }
    }

    /// The host opened a session for `hello` and said its number. Whether
    /// the key was also used somewhere else: this notices it, once, and does
    /// not prevent it.
    pub fn opened(&mut self, hello: SentHello, uses: u64) -> bool {
        let elsewhere = uses > self.counted.saturating_add(self.unexplained());
        // A number above the one known when the hello was sent is only late
        // when a newer one overtook it. Any other lower number is a host
        // that went back to an older copy, and counting starts from there.
        let late = hello.counted < uses && uses < self.counted;
        if !late {
            self.counted = uses;
        }
        self.waiting = self.waiting.saturating_sub(1);
        self.settled = self.settled.max(hello.unanswered);
        elsewhere
    }

    /// `hello` ended without a number: refused, or the connection was lost.
    /// The host may have counted it.
    pub fn unanswered(&mut self, hello: SentHello) {
        let SentHello { .. } = hello;
        self.waiting = self.waiting.saturating_sub(1);
        self.unanswered = self.unanswered.saturating_add(1);
    }

    /// The app's own hellos that the host's newest number may not include.
    fn unexplained(&self) -> u64 {
        let unsettled = self.unanswered.saturating_sub(self.settled);
        self.waiting.saturating_add(unsettled)
    }
}

/// What an app keeps while it is not running. A hello that was waiting when
/// it quit is never answered.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedUses {
    counted: u64,
    unanswered: u64,
}

impl From<KeyUses> for SavedUses {
    fn from(uses: KeyUses) -> Self {
        Self {
            counted: uses.counted,
            unanswered: uses.unexplained(),
        }
    }
}

impl From<SavedUses> for KeyUses {
    fn from(saved: SavedUses) -> Self {
        Self {
            counted: saved.counted,
            unanswered: saved.unanswered,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One hello after another, each answered.
    fn one(uses: &mut KeyUses, number: u64) -> bool {
        let hello = uses.send();
        uses.opened(hello, number)
    }

    #[test]
    fn a_use_the_app_did_not_make_is_noticed_once() {
        let mut uses = KeyUses::default();
        assert!(!one(&mut uses, 1));
        assert!(one(&mut uses, 3));
        assert!(!one(&mut uses, 4));
    }

    #[test]
    fn two_connections_at_once_are_both_the_app_s_own() {
        for answers in [[1, 2], [2, 1]] {
            let mut uses = KeyUses::default();
            let (first, second) = (uses.send(), uses.send());
            assert!(!uses.opened(first, answers[0]));
            assert!(!uses.opened(second, answers[1]));
            assert!(!one(&mut uses, 3), "{answers:?}");
            // And nothing is left over for someone else to hide behind.
            assert!(one(&mut uses, 5), "{answers:?}");
        }
    }

    #[test]
    fn a_foreign_use_is_noticed_among_several_connections() {
        let mut uses = KeyUses::default();
        let (first, second) = (uses.send(), uses.send());
        assert!(!uses.opened(first, 2));
        assert!(uses.opened(second, 4));
    }

    #[test]
    fn an_unanswered_hello_explains_one_use_until_a_later_hello_is_answered() {
        // The host never saw it: from the next answer on, it hides nothing.
        let mut uses = KeyUses::default();
        let lost = uses.send();
        uses.unanswered(lost);
        assert!(!one(&mut uses, 1));
        assert!(one(&mut uses, 3));

        // One that was lost while another waited may be counted after it.
        let mut uses = KeyUses::default();
        let (watch, query) = (uses.send(), uses.send());
        uses.unanswered(query);
        assert!(!uses.opened(watch, 1));
        assert!(!one(&mut uses, 3));
        assert!(one(&mut uses, 5));
    }

    #[test]
    fn a_host_restored_from_an_older_copy_says_nothing_about_the_key() {
        let mut uses = KeyUses::default();
        for number in 1..=9 {
            assert!(!one(&mut uses, number));
        }
        assert!(!one(&mut uses, 4));
        assert!(!one(&mut uses, 5));
        assert!(one(&mut uses, 7));
    }

    #[test]
    fn a_hello_that_waited_when_the_app_quit_still_explains_one_use() {
        let mut uses = KeyUses::default();
        assert!(!one(&mut uses, 1));
        let _waiting = uses.send();
        let saved = serde_json::to_value(uses).expect("encodes");
        assert_eq!(saved, serde_json::json!({"counted": 1, "unanswered": 1}));
        let mut uses: KeyUses = serde_json::from_value(saved).expect("reads");
        assert!(!one(&mut uses, 3));
        assert!(one(&mut uses, 5));
    }
}
