//! How an app notices that its device's key was used somewhere else.

use serde::{Deserialize, Serialize};

/// What an app knows of how often its device's key has proved itself. The
/// host counts every time and says the number when it opens a session.
///
/// An app has several connections at once, so answers come late, in another
/// order, or never. One of its own hellos therefore explains a use until a
/// number came that must include it.
///
/// It is kept with the key, and saved before a hello goes out: a hello that
/// was sent and forgotten looks like someone else's.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(from = "SavedUses", into = "SavedUses")]
pub struct KeyUses {
    /// The host's newest number.
    counted: u64,
    /// The hellos that may still be answered.
    waiting: u64,
    /// How many hellos ever ended with a number.
    answered: u64,
    /// How many ever ended without one, or with one that says nothing.
    unanswered: u64,
    /// How many of those the host's newest number must include, if the host
    /// counted them at all.
    settled: u64,
    /// How often the host was seen to go back to an older copy.
    restores: u64,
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
    /// What the app knew when it was sent.
    known: KeyUses,
}

impl KeyUses {
    /// The app is about to send a hello with this key.
    pub fn send(&mut self) -> SentHello {
        let known = *self;
        self.waiting = self.waiting.saturating_add(1);
        SentHello { known }
    }

    /// The host opened a session for `hello` and said its number. A use
    /// somewhere else is noticed once, and not prevented.
    pub fn opened(&mut self, hello: SentHello, uses: u64) -> Use {
        let SentHello { known } = hello;
        if known.restores != self.restores {
            // It was sent before the host was seen to go back, so its number
            // may be from before or after that and says nothing.
            self.unanswered(hello);
            return Use::Own;
        }
        let found = if uses <= known.counted {
            // The host's number only rises, so it went back. This number
            // includes what had ended before the hello was sent. What ended
            // since then may be in either copy.
            self.restores = self.restores.saturating_add(1);
            self.counted = uses;
            self.settled = known.unanswered;
            let since = self.answered.saturating_sub(known.answered);
            self.unanswered = self.unanswered.saturating_add(since);
            Use::HostWentBack
        } else {
            let explained = self.counted.saturating_add(self.unexplained());
            // A lower number was overtaken by a newer one.
            self.counted = self.counted.max(uses);
            self.settled = self.settled.max(known.unanswered);
            if uses > explained {
                Use::Elsewhere
            } else {
                Use::Own
            }
        };
        self.waiting = self.waiting.saturating_sub(1);
        self.answered = self.answered.saturating_add(1);
        found
    }

    /// `hello` ended without a number: refused, or the connection was lost.
    /// The host may have counted it.
    pub fn unanswered(&mut self, _ended: SentHello) {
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
    fn answers_from_around_a_restore_accuse_nobody() {
        // At nine, the host goes back to three and counts two hellos.
        for answers in [[4, 5], [5, 4], [10, 4], [4, 10]] {
            let mut uses = KeyUses::default();
            for number in 1..=9 {
                assert_eq!(one(&mut uses, number), Use::Own);
            }
            let (first, second) = (uses.send(), uses.send());
            let found = [
                uses.opened(first, answers[0]),
                uses.opened(second, answers[1]),
            ];
            assert!(found.contains(&Use::HostWentBack), "{answers:?}");
            assert!(!found.contains(&Use::Elsewhere), "{answers:?}");
            let newest = if answers.contains(&10) { 4 } else { 5 };
            assert_eq!(one(&mut uses, newest + 1), Use::Own, "{answers:?}");
            assert_eq!(one(&mut uses, newest + 3), Use::Elsewhere, "{answers:?}");
        }
    }

    #[test]
    fn a_late_answer_does_not_let_a_settled_hello_explain_a_use_again() {
        let mut uses = KeyUses::default();
        let (early, lost) = (uses.send(), uses.send());
        uses.unanswered(lost);
        // The host never saw the lost one, and this answer settles that.
        assert_eq!(one(&mut uses, 2), Use::Own);
        assert_eq!(uses.opened(early, 1), Use::Own);
        assert_eq!(one(&mut uses, 4), Use::Elsewhere);
    }

    #[test]
    fn a_higher_answer_that_came_first_is_the_restored_host_s_too() {
        let mut uses = KeyUses::default();
        assert_eq!(one(&mut uses, 1), Use::Own);
        // Back at zero, the host counts three hellos. The second is lost, and
        // the third is sent after that and answered before the first.
        let (first, second) = (uses.send(), uses.send());
        uses.unanswered(second);
        let third = uses.send();
        assert_eq!(uses.opened(third, 3), Use::Own);
        assert_eq!(uses.opened(first, 1), Use::HostWentBack);
        assert_eq!(one(&mut uses, 4), Use::Own);
        assert_eq!(one(&mut uses, 6), Use::Elsewhere);
    }

    #[test]
    fn a_number_that_did_not_rise_is_a_host_that_went_back() {
        let mut uses = KeyUses::default();
        assert_eq!(one(&mut uses, 1), Use::Own);
        assert_eq!(one(&mut uses, 1), Use::HostWentBack);
    }

    #[test]
    fn what_waited_or_was_lost_when_the_app_quit_still_explains_its_uses() {
        let mut uses = KeyUses::default();
        assert_eq!(one(&mut uses, 1), Use::Own);
        // Lost and settled, lost, lost, and still waiting.
        let hello = uses.send();
        uses.unanswered(hello);
        assert_eq!(one(&mut uses, 3), Use::Own);
        for _ in 0..2 {
            let hello = uses.send();
            uses.unanswered(hello);
        }
        let _waiting = uses.send();
        let saved = serde_json::to_value(uses).expect("encodes");
        assert_eq!(saved, serde_json::json!({"counted": 3, "unanswered": 3}));
        let mut uses: KeyUses = serde_json::from_value(saved).expect("reads");
        assert_eq!(one(&mut uses, 7), Use::Own);
        assert_eq!(one(&mut uses, 9), Use::Elsewhere);
    }

    /// A short run of numbers that look random and are the same every time.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, sides: u64) -> u64 {
            self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            (self.0 >> 33) % sides
        }
    }

    /// An app whose hellos are counted, answered and lost in any order, at a
    /// host that goes back once when `restored`. How often it was told that
    /// its key was used elsewhere, with `foreign` such uses near the end.
    fn alarms(seed: u64, restored: bool, loses: bool, foreign: u64) -> usize {
        let (mut dice, mut uses, mut count) = (Dice(seed), KeyUses::default(), 0);
        // Each hello, and the number it got once the host counted it.
        let mut open: Vec<(SentHello, Option<u64>)> = Vec::new();
        let mut found = Vec::new();
        let copy = dice.below(10);
        for step in 0..60 {
            if restored && step == 30 {
                // Its connections end with it. An answer may still be read.
                for (hello, number) in open.drain(..) {
                    match number.filter(|_| !loses || dice.below(2) == 0) {
                        Some(number) => found.push(uses.opened(hello, number)),
                        None => uses.unanswered(hello),
                    }
                }
                count = copy.min(count);
            }
            let place = dice.below(open.len().max(1) as u64) as usize;
            match dice.below(4) {
                0 if open.len() < 4 => open.push((uses.send(), None)),
                1 => {
                    if let Some((_, number @ None)) = open.get_mut(place) {
                        count += 1;
                        *number = Some(count);
                    }
                }
                2 if loses && !open.is_empty() => uses.unanswered(open.swap_remove(place).0),
                _ => {
                    if let Some((_, Some(_))) = open.get(place) {
                        let (hello, number) = open.swap_remove(place);
                        found.push(uses.opened(hello, number.expect("it was counted")));
                    }
                }
            }
        }
        for (hello, number) in open {
            count += u64::from(number.is_none());
            found.push(uses.opened(hello, number.unwrap_or(count)));
        }
        count += foreign;
        for _ in 0..2 {
            count += 1;
            found.push(one(&mut uses, count));
        }
        found
            .iter()
            .filter(|found| **found == Use::Elsewhere)
            .count()
    }

    #[test]
    fn whatever_the_order_the_app_accuses_nobody_of_its_own_uses() {
        for seed in 0..20_000 {
            for (restored, loses) in [(false, false), (false, true), (true, false), (true, true)] {
                let alarms = alarms(seed, restored, loses, 0);
                assert_eq!(alarms, 0, "seed {seed}, {restored}, {loses}");
            }
        }
    }

    #[test]
    fn whatever_the_order_a_foreign_use_is_noticed_once() {
        for seed in 0..20_000 {
            assert_eq!(alarms(seed, false, false, 1), 1, "seed {seed}");
        }
    }
}
