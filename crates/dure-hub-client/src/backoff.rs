//! How long to wait before trying a host again.

use std::time::Duration;

const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(60);

/// The most a host's own "not before" is followed. After it the host is asked
/// again, whatever it said: a wrong number must not keep an app away for days.
const LONGEST_ASKED_FOR: Duration = Duration::from_secs(15 * 60);

/// Where the waits begin for a host that asked for more than this, so that they
/// still differ below [`LONGEST_ASKED_FOR`].
const LATE: Duration = Duration::from_secs(15 * 60 * 3 / 4);

/// The waits between tries at one host: a second, doubling up to a minute, each
/// times a random factor between a half and one and a half. Without the factor,
/// everyone a restarted relay dropped would come back at the same moment.
#[derive(Clone, Debug)]
pub struct Backoff {
    wait: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self { wait: FIRST }
    }
}

impl Backoff {
    /// How long to wait now. `asked_for` is the least a busy host asked for. Up
    /// to half as much again is added to it, so that everyone it turned away does
    /// not come back together. No such wait is longer than 15 minutes: a host that
    /// asked for more than 11:15 is asked again between 11:15 and 15:00.
    #[must_use]
    pub fn next_wait(&mut self, asked_for: Option<Duration>) -> Duration {
        let wait = between(self.wait / 2, self.wait * 3 / 2);
        self.wait = (self.wait * 2).min(LONGEST);
        let asked_for = asked_for.unwrap_or_default().min(LONGEST_ASKED_FOR);
        let latest = (asked_for * 3 / 2).min(LONGEST_ASKED_FOR);
        wait.max(between(asked_for.min(LATE), latest))
    }

    /// A try succeeded: the next wait starts over.
    pub fn succeeded(&mut self) {
        self.wait = FIRST;
    }
}

/// A moment between the two at random, or their middle when the system gives no
/// random bytes.
fn between(first: Duration, last: Duration) -> Duration {
    let mut bytes = [0; 4];
    let part = match rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut bytes)
    {
        Ok(()) => u32::from_be_bytes(bytes) % 1001,
        Err(_) => 500,
    };
    first + (last - first) * part / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_to_a_minute_inside_its_random_bounds() {
        for _ in 0..200 {
            let mut backoff = Backoff::default();
            for seconds in [1, 2, 4, 8, 16, 32, 60, 60, 60] {
                let middle = Duration::from_secs(seconds);
                let wait = backoff.next_wait(None);
                assert!(wait >= middle / 2 && wait <= middle * 3 / 2, "{wait:?}");
            }
            backoff.succeeded();
            assert!(backoff.next_wait(None) <= FIRST * 3 / 2);
        }
    }

    #[test]
    fn two_clients_do_not_wait_alike() {
        let wait = || Backoff::default().next_wait(None);
        let first = wait();
        assert!((0..100).any(|_| wait() != first));
    }

    #[test]
    fn a_busy_host_is_not_asked_sooner_than_it_said_nor_by_everyone_at_once() {
        let said = Duration::from_secs(300);
        let wait = || Backoff::default().next_wait(Some(said));
        let first = wait();
        for _ in 0..200 {
            let wait = wait();
            assert!(wait >= said && wait <= said * 3 / 2, "{wait:?}");
        }
        assert!((0..100).any(|_| wait() != first));
        // What it asked for never makes a wait shorter than the client's own.
        let short = Backoff::default().next_wait(Some(Duration::from_millis(1)));
        assert!(short >= FIRST / 2);
    }

    #[test]
    fn a_host_cannot_send_a_client_away_for_longer_than_a_quarter_of_an_hour() {
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
        for said in [minutes(12), minutes(15), minutes(1500), Duration::MAX] {
            let waits: Vec<_> = (0..200)
                .map(|_| Backoff::default().next_wait(Some(said)))
                .collect();
            let (first, last) = (waits.iter().min().unwrap(), waits.iter().max().unwrap());
            assert!(
                *first >= LATE && *last <= LONGEST_ASKED_FOR,
                "{first:?} {last:?}"
            );
            // Nor does everyone come back at the same moment.
            assert!(*last - *first > minutes(1), "{first:?} {last:?}");
        }
        // Up to eleven minutes it is never asked sooner than it said.
        for _ in 0..200 {
            let wait = Backoff::default().next_wait(Some(minutes(11)));
            assert!(wait >= minutes(11) && wait <= minutes(15), "{wait:?}");
        }
    }
}
