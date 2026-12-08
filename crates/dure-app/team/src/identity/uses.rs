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

/// What the host's number says about a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Use {
    /// The app's own hellos explain it.
    Own,
    /// The key was also used somewhere else.
    Elsewhere,
    /// The host went back to an older copy of its records. It says nothing
    /// about the key, and the host may lack entries of the membership log
    /// that the app has.
    HostWentBack,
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

    /// The host opened a session for `hello` and said its number. A use
    /// somewhere else is noticed once, and not prevented.
    pub fn opened(&mut self, hello: SentHello, uses: u64) -> Use {
        // The host's number only rises, so it is above the one known when
        // the hello was sent, unless the host went back.
        let found = if uses <= hello.counted {
            Use::HostWentBack
        } else if uses > self.counted.saturating_add(self.unexplained()) {
            Use::Elsewhere
        } else {
            Use::Own
        };
        // Otherwise a lower number was overtaken by a newer one.
        if found == Use::HostWentBack || uses > self.counted {
            self.counted = uses;
        }
        self.waiting = self.waiting.saturating_sub(1);
        self.settled = self.settled.max(hello.unanswered);
        found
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
    fn one(uses: &mut KeyUses, number: u64) -> Use {
        let hello = uses.send();
        uses.opened(hello, number)
    }

    #[test]
    fn a_use_the_app_did_not_make_is_noticed_once() {
        let mut uses = KeyUses::default();
        assert_eq!(one(&mut uses, 1), Use::Own);
        assert_eq!(one(&mut uses, 3), Use::Elsewhere);
        assert_eq!(one(&mut uses, 4), Use::Own);
    }

    #[test]
    fn two_connections_at_once_are_both_the_app_s_own() {
        for answers in [[1, 2], [2, 1]] {
            let mut uses = KeyUses::default();
            let (first, second) = (uses.send(), uses.send());
            assert_eq!(uses.opened(first, answers[0]), Use::Own);
            assert_eq!(uses.opened(second, answers[1]), Use::Own);
            assert_eq!(one(&mut uses, 3), Use::Own, "{answers:?}");
            // And nothing is left over for someone else to hide behind.
            assert_eq!(one(&mut uses, 5), Use::Elsewhere, "{answers:?}");
        }
    }

    #[test]
    fn a_foreign_use_is_noticed_among_several_connections() {
        let mut uses = KeyUses::default();
        let (first, second) = (uses.send(), uses.send());
        assert_eq!(uses.opened(first, 2), Use::Own);
        assert_eq!(uses.opened(second, 4), Use::Elsewhere);
    }

    #[test]
    fn an_unanswered_hello_explains_one_use_until_a_later_hello_is_answered() {
        // The host never saw it: from the next answer on, it hides nothing.
        let mut uses = KeyUses::default();
        let lost = uses.send();
        uses.unanswered(lost);
        assert_eq!(one(&mut uses, 1), Use::Own);
        assert_eq!(one(&mut uses, 3), Use::Elsewhere);

        // One that was lost while another waited may be counted after it.
        let mut uses = KeyUses::default();
        let (watch, query) = (uses.send(), uses.send());
        uses.unanswered(query);
        assert_eq!(uses.opened(watch, 1), Use::Own);
        assert_eq!(one(&mut uses, 3), Use::Own);
        assert_eq!(one(&mut uses, 5), Use::Elsewhere);
    }

    #[test]
    fn a_host_restored_from_an_older_copy_is_told_from_an_overtaken_answer() {
        let mut uses = KeyUses::default();
        for number in 1..=9 {
            assert_eq!(one(&mut uses, number), Use::Own);
        }
        assert_eq!(one(&mut uses, 4), Use::HostWentBack);
        assert_eq!(one(&mut uses, 5), Use::Own);
        assert_eq!(one(&mut uses, 7), Use::Elsewhere);
    }

    #[test]
    fn a_hello_that_waited_when_the_app_quit_still_explains_one_use() {
        let mut uses = KeyUses::default();
        assert_eq!(one(&mut uses, 1), Use::Own);
        let _waiting = uses.send();
        let saved = serde_json::to_value(uses).expect("encodes");
        assert_eq!(saved, serde_json::json!({"counted": 1, "unanswered": 1}));
        let mut uses: KeyUses = serde_json::from_value(saved).expect("reads");
        assert_eq!(one(&mut uses, 3), Use::Own);
        assert_eq!(one(&mut uses, 5), Use::Elsewhere);
    }
}
