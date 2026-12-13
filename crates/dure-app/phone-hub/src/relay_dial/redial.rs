//! How long the hub waits before it registers with the relay again.
//!
//! The waits grow while rounds fail. They start over only after a registration
//! has lasted ([`RedialTimes::lasting`]): a path that holds for a while is
//! proven, and a break after that is like a fresh start.
//!
//! # Every computer at once
//!
//! A relay that restarts lets go of all its computers at the same instant, and
//! none of them can tell that from a break of its own. So no wait is a fixed
//! one: each is any moment up to what the backoff has grown to, at random. The
//! first retry after a break still comes within [`RedialTimes::first`]. The
//! longer the relay was gone, the further apart the computers come back.
//!
//! # A copied identity
//!
//! The relay keeps one control connection per server id and ends the one a new
//! registration replaces (#1412). Two running computers with one copied
//! identity then replace each other. If each one came back a second after it
//! was replaced, they would take the route from each other about once a
//! second, and phones would reach either one at random.
//!
//! So a registration the relay ends before it has lasted counts as replaced,
//! and its waits grow further ([`RedialTimes::replaced_ceiling`]). The copy that
//! keeps being replaced soon waits minutes. The other one holds the route for
//! as long as that wait, which counts as lasting, so it comes back at once
//! when it is replaced. The two settle with one holding the route most of the
//! time and a few registrations every few minutes.
//!
//! That needs the copy that waits to wait long, so only the upper half of such
//! a wait is left to chance.
//!
//! A registration that broke early with a reset or a timeout is not taken for
//! a replacement: it backs off as a failed round does, with the ordinary
//! ceiling. The hub cannot tell the relay's clean close of a replaced
//! registration from another clean close within `lasting`, such as a relay
//! that restarts at once.

use std::ops::RangeInclusive;
use std::time::Duration;

/// The waits, as one set, so a test can shrink them together.
#[derive(Clone, Copy, Debug)]
pub(super) struct RedialTimes {
    /// The longest first wait, and the longest one after a registration that
    /// lasted.
    pub(super) first: Duration,
    /// The longest wait after rounds that did not register or broke early.
    pub(super) ceiling: Duration,
    /// The longest wait after registrations the relay ended early.
    pub(super) replaced_ceiling: Duration,
    /// How long a registration must last before the waits start over.
    pub(super) lasting: Duration,
}

/// The waits a hub uses.
///
/// Half of `replaced_ceiling`, the least a copy waits there, is longer than
/// `lasting`: the copy that is not waiting then holds the route long enough for
/// its registration to count as lasting, and only one of the two keeps backing
/// off.
///
/// `lasting` is half the relay's ping interval (60 s). A proxy on the way
/// that closes connections idle for that long or more ends a registration
/// only after it lasted, so it is not taken for a copy.
pub(super) const REDIAL: RedialTimes = RedialTimes {
    first: Duration::from_secs(1),
    ceiling: Duration::from_secs(60),
    replaced_ceiling: Duration::from_secs(5 * 60),
    lasting: Duration::from_secs(30),
};
const _: () = assert!(REDIAL.replaced_ceiling.as_millis() / 2 > REDIAL.lasting.as_millis());

/// How one round with the relay ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RoundEnd {
    /// It never registered: no connection, a refusal or a protocol error.
    Unregistered,
    /// It registered, and the registration ended after `lasted`.
    /// `by_relay` when the relay closed it, as it closes a replaced one.
    Registered { lasted: Duration, by_relay: bool },
}

/// The waits of one dial loop.
pub(super) struct Redial {
    times: RedialTimes,
    /// The longest wait after the next round that does not start the waits over.
    next: Duration,
}

impl Redial {
    pub(super) fn new(times: RedialTimes) -> Self {
        Self {
            times,
            next: times.first,
        }
    }

    /// The wait before the next round, after one that ended as `end`: any
    /// moment of [`Self::range_after`], at random.
    pub(super) fn wait_after(&mut self, end: RoundEnd) -> Duration {
        let range = self.range_after(end);
        let mut random = [0; 4];
        let part = match getrandom::fill(&mut random) {
            Ok(()) => u32::from_be_bytes(random),
            // A system that gives no random bytes waits longest.
            Err(_) => u32::MAX,
        };
        *range.start() + (*range.end() - *range.start()) * part / u32::MAX
    }

    /// The shortest and the longest wait after a round that ended as `end`.
    fn range_after(&mut self, end: RoundEnd) -> RangeInclusive<Duration> {
        let (ceiling, replaced) = match end {
            RoundEnd::Registered { lasted, .. } if lasted >= self.times.lasting => {
                self.next = self.times.first;
                (self.times.ceiling, false)
            }
            RoundEnd::Registered { by_relay: true, .. } => (self.times.replaced_ceiling, true),
            RoundEnd::Registered { .. } | RoundEnd::Unregistered => (self.times.ceiling, false),
        };
        let longest = self.next.min(ceiling);
        self.next = longest.saturating_mul(2).min(ceiling);
        let shortest = if replaced {
            longest / 2
        } else {
            Duration::ZERO
        };
        shortest..=longest
    }
}

#[cfg(test)]
#[path = "redial_tests.rs"]
mod tests;
