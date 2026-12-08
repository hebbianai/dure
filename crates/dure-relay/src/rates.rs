//! How often one source may dial one server.

use crate::sources::Source;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// A burst of dials at once, then a steady rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DialRate {
    /// How many dials a source may make at once, once it has been quiet long
    /// enough.
    pub burst: u32,
    /// How long a dial counts against the source: it may make one more each
    /// time this passes. Zero lets every dial through.
    pub every: Duration,
}

impl DialRate {
    /// How long a source that used its whole burst waits until it has the whole
    /// burst again.
    fn window(self) -> Duration {
        self.every.saturating_mul(self.burst)
    }
}

/// The dials of each source to each server, as long as they count.
pub(crate) struct DialRates {
    rate: DialRate,
    capacity: usize,
    counted: Mutex<Counted>,
}

struct Counted {
    /// For each source and server, when that source has its whole burst for
    /// that server again. From then on the entry says nothing and may go.
    rested_at: HashMap<(Source, String), Instant>,
    /// The latest moment counted at.
    ///
    /// Each thread reads the clock before it takes the lock, so a dial that
    /// read it first may come second. It counts at this moment instead: at its
    /// own, it would look early and be turned away.
    latest: Instant,
}

impl DialRates {
    /// Rates that remember at most `capacity` sources and servers at once.
    pub(crate) fn new(rate: DialRate, capacity: usize) -> Self {
        Self {
            rate,
            capacity,
            counted: Mutex::new(Counted {
                rested_at: HashMap::new(),
                latest: Instant::now(),
            }),
        }
    }

    /// Whether `source` may dial `server_id` at `now`. A dial that may counts;
    /// one that may not doesn't, so a source that keeps dialling still gets its
    /// steady rate.
    pub(crate) fn admit(&self, source: Source, server_id: &str, now: Instant) -> bool {
        let window = self.rate.window();
        let mut counted = self.lock();
        let now = counted.at(now);

        let key = (source, server_id.to_string());
        let counting_from = counted
            .rested_at
            .get(&key)
            .copied()
            .filter(|rested_at| *rested_at > now)
            .unwrap_or(now);
        let Some(rested_at) = counting_from.checked_add(self.rate.every) else {
            return false;
        };
        if rested_at.saturating_duration_since(now) > window {
            return false;
        }

        if counted.rested_at.len() >= self.capacity && !counted.rested_at.contains_key(&key) {
            counted.make_room(now);
        }
        counted.rested_at.insert(key, rested_at);
        true
    }

    /// Let go of every source that has its whole burst again.
    pub(crate) fn forget_rested(&self, now: Instant) {
        let mut counted = self.lock();
        let now = counted.at(now);
        counted.rested_at.retain(|_, rested_at| *rested_at > now);
    }

    /// How many sources and servers are counted.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().rested_at.len()
    }

    /// The counts are whole even if a holder panicked: each entry is one value.
    fn lock(&self) -> MutexGuard<'_, Counted> {
        self.counted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Counted {
    /// `now`, or the latest moment counted at if that is later.
    fn at(&mut self, now: Instant) -> Instant {
        self.latest = self.latest.max(now);
        self.latest
    }

    /// Room in a full table, made in one pass for many entries to come: the
    /// rested entries go, and at least the eighth of all that rests first.
    ///
    /// Those know least. A source that keeps dialling rests last.
    fn make_room(&mut self, now: Instant) {
        let mut resting: Vec<Instant> = self.rested_at.values().copied().collect();
        if resting.is_empty() {
            return;
        }
        let dropped = (resting.len() / 8).max(1);
        let (_, last_dropped, _) = resting.select_nth_unstable(dropped - 1);
        let keep_after = (*last_dropped).max(now);
        self.rested_at
            .retain(|_, rested_at| *rested_at > keep_after);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;

    const RATE: DialRate = DialRate {
        burst: 3,
        every: Duration::from_secs(1),
    };

    fn source(address: &str) -> Source {
        Source::of(address.parse::<IpAddr>().expect("an address"))
    }

    /// How many of `dials` at `now` were let through.
    fn admitted(rates: &DialRates, from: &str, server: &str, now: Instant, dials: usize) -> usize {
        (0..dials)
            .filter(|_| rates.admit(source(from), server, now))
            .count()
    }

    #[test]
    fn a_source_gets_its_burst_and_then_one_dial_each_interval() {
        let rates = DialRates::new(RATE, 16);
        let start = Instant::now();

        assert_eq!(admitted(&rates, "192.0.2.1", "server", start, 10), 3);

        let later = start + RATE.every;
        assert_eq!(admitted(&rates, "192.0.2.1", "server", later, 10), 1);
        let half_later = later + RATE.every / 2;
        assert_eq!(admitted(&rates, "192.0.2.1", "server", half_later, 10), 0);

        let rested = later + RATE.window();
        assert_eq!(admitted(&rates, "192.0.2.1", "server", rested, 10), 3);
    }

    #[test]
    fn a_dial_turned_away_does_not_count() {
        let rates = DialRates::new(RATE, 16);
        let start = Instant::now();
        admitted(&rates, "192.0.2.1", "server", start, 3);

        for tick in 1..10 {
            let now = start + RATE.every / 10 * tick;
            assert_eq!(admitted(&rates, "192.0.2.1", "server", now, 100), 0);
        }
        assert_eq!(
            admitted(&rates, "192.0.2.1", "server", start + RATE.every, 100),
            1
        );
    }

    #[test]
    fn another_source_and_another_server_count_apart() {
        let rates = DialRates::new(RATE, 16);
        let now = Instant::now();
        admitted(&rates, "192.0.2.1", "server", now, 10);

        assert_eq!(admitted(&rates, "192.0.2.2", "server", now, 10), 3);
        assert_eq!(admitted(&rates, "192.0.2.1", "other server", now, 10), 3);
        assert_eq!(admitted(&rates, "2001:db8:0:1::1", "server", now, 10), 3);
        // The same /56.
        assert_eq!(admitted(&rates, "2001:db8:0:2::1", "server", now, 10), 0);
    }

    #[test]
    fn rested_sources_are_let_go() {
        let rates = DialRates::new(RATE, 16);
        let start = Instant::now();
        admitted(&rates, "192.0.2.1", "server", start, 1);
        admitted(&rates, "192.0.2.2", "server", start, 3);

        rates.forget_rested(start + RATE.every);
        assert_eq!(rates.len(), 1);
        rates.forget_rested(start + RATE.window());
        assert_eq!(rates.len(), 0);
    }

    #[test]
    fn a_full_table_lets_the_first_to_rest_go_and_keeps_a_source_that_keeps_dialling() {
        let rates = DialRates::new(RATE, 2);
        let start = Instant::now();
        admitted(&rates, "192.0.2.1", "server", start, 10);

        // Every other source dials once, and the table stays at two.
        for other in 0..200 {
            let now = start + Duration::from_millis(other);
            admitted(&rates, &format!("198.51.100.{other}"), "server", now, 1);
            assert!(rates.len() <= 2);
        }

        let soon = start + RATE.every / 2;
        assert_eq!(admitted(&rates, "192.0.2.1", "server", soon, 10), 0);
    }

    /// The next eighth of the table's new sources find room without a pass.
    #[test]
    fn a_full_table_makes_room_for_an_eighth_at_once() {
        let rates = DialRates::new(RATE, 16);
        let start = Instant::now();
        for other in 0..16 {
            let now = start + Duration::from_millis(other);
            admitted(&rates, &format!("198.51.100.{other}"), "server", now, 1);
        }
        assert_eq!(rates.len(), 16);

        admitted(
            &rates,
            "192.0.2.1",
            "server",
            start + Duration::from_millis(20),
            1,
        );

        assert_eq!(rates.len(), 15);
        // The two that rest first went.
        let now = start + Duration::from_millis(20);
        assert_eq!(admitted(&rates, "198.51.100.0", "server", now, 3), 3);
        assert_eq!(admitted(&rates, "198.51.100.2", "server", now, 3), 2);
    }

    /// Threads read the clock before they take the lock.
    #[test]
    fn a_dial_that_read_the_clock_first_but_came_second_still_counts_in_time() {
        let start = Instant::now();
        let later = start + Duration::from_micros(1);
        let unlimited = DialRates::new(
            DialRate {
                burst: 1,
                every: Duration::ZERO,
            },
            16,
        );
        assert!(unlimited.admit(source("192.0.2.1"), "server", later));
        assert!(unlimited.admit(source("192.0.2.1"), "server", start));

        let rates = DialRates::new(RATE, 16);
        assert_eq!(admitted(&rates, "192.0.2.1", "server", later, 2), 2);
        assert_eq!(admitted(&rates, "192.0.2.1", "server", start, 1), 1);
    }

    /// About twenty desks behind one office address: each opens the app with a
    /// few calls at once, then each reads every new message of a channel where
    /// one comes every second.
    #[test]
    fn the_deployed_rate_fits_an_office_of_twenty_desks() {
        let rates = DialRates::new(crate::DIAL_RATE, 16);
        let start = Instant::now();

        assert_eq!(admitted(&rates, "192.0.2.1", "team", start, 20 * 6), 120);
        for second in 1..=120 {
            let now = start + Duration::from_secs(second);
            assert_eq!(admitted(&rates, "192.0.2.1", "team", now, 20), 20);
        }
    }

    #[test]
    fn a_steady_rate_of_nothing_lets_every_dial_through() {
        let rates = DialRates::new(
            DialRate {
                burst: 1,
                every: Duration::ZERO,
            },
            16,
        );
        assert_eq!(
            admitted(&rates, "192.0.2.1", "server", Instant::now(), 1000),
            1000
        );
    }
}
