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
    /// When the rested entries were last let go.
    swept_at: Instant,
}

impl DialRates {
    /// Rates that remember at most `capacity` sources and servers at once.
    pub(crate) fn new(rate: DialRate, capacity: usize) -> Self {
        Self {
            rate,
            capacity,
            counted: Mutex::new(Counted {
                rested_at: HashMap::new(),
                swept_at: Instant::now(),
            }),
        }
    }

    /// Whether `source` may dial `server_id` at `now`. A dial that may counts;
    /// one that may not doesn't, so a source that keeps dialling still gets its
    /// steady rate.
    pub(crate) fn admit(&self, source: Source, server_id: &str, now: Instant) -> bool {
        let window = self.rate.window();
        let mut counted = self.lock();
        if now.saturating_duration_since(counted.swept_at) >= window {
            counted.forget_rested(now);
        }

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

        if !counted.rested_at.contains_key(&key) {
            counted.make_room(self.capacity, now);
        }
        counted.rested_at.insert(key, rested_at);
        true
    }

    /// The counts are whole even if a holder panicked: each entry is one value.
    fn lock(&self) -> MutexGuard<'_, Counted> {
        self.counted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Counted {
    fn forget_rested(&mut self, now: Instant) {
        self.rested_at.retain(|_, rested_at| *rested_at > now);
        self.swept_at = now;
    }

    /// Room for one more entry within `capacity`.
    ///
    /// When every entry still counts, the one that rests first goes: it is the
    /// one that knows least. A source that keeps dialling rests last.
    fn make_room(&mut self, capacity: usize, now: Instant) {
        if self.rested_at.len() < capacity {
            return;
        }
        self.forget_rested(now);
        if self.rested_at.len() < capacity {
            return;
        }
        let first_to_rest = self
            .rested_at
            .iter()
            .min_by_key(|(_, rested_at)| **rested_at)
            .map(|(key, _)| key.clone());
        if let Some(key) = first_to_rest {
            self.rested_at.remove(&key);
        }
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
        assert_eq!(rates.lock().rested_at.len(), 2);

        let rested = start + RATE.window();
        admitted(&rates, "192.0.2.3", "server", rested, 1);

        assert_eq!(rates.lock().rested_at.len(), 1);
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
            assert!(rates.lock().rested_at.len() <= 2);
        }

        let soon = start + RATE.every / 2;
        assert_eq!(admitted(&rates, "192.0.2.1", "server", soon, 10), 0);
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
