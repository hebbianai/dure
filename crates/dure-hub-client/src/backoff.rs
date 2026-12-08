//! How long to wait before trying a host again.

use std::time::Duration;

const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(60);

/// The most a host's own "not before" is followed. After it the host is asked
/// again, whatever it said: a wrong number must not keep an app away for days.
const LONGEST_ASKED_FOR: Duration = Duration::from_secs(15 * 60);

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
    /// not come back together, and it counts for at most 15 minutes.
    #[must_use]
    pub fn next_wait(&mut self, asked_for: Option<Duration>) -> Duration {
        let wait = self.wait * random_permille(500) / 1000;
        self.wait = (self.wait * 2).min(LONGEST);
        let asked_for = asked_for.unwrap_or_default().min(LONGEST_ASKED_FOR);
        let asked_for = asked_for * random_permille(1000) / 1000;
        wait.max(asked_for.min(LONGEST_ASKED_FOR))
    }

    /// A try succeeded: the next wait starts over.
    pub fn succeeded(&mut self) {
        self.wait = FIRST;
    }
}

/// From `least` to 1500, or 1000 when the system gives no random bytes.
fn random_permille(least: u32) -> u32 {
    let mut bytes = [0; 4];
    match rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut bytes)
    {
        Ok(()) => least + u32::from_be_bytes(bytes) % (1501 - least),
        Err(_) => 1000,
    }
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
        for said in [LONGEST_ASKED_FOR, LONGEST_ASKED_FOR * 100, Duration::MAX] {
            assert_eq!(Backoff::default().next_wait(Some(said)), LONGEST_ASKED_FOR);
        }
        let near = Backoff::default().next_wait(Some(Duration::from_secs(14 * 60)));
        assert!(near <= LONGEST_ASKED_FOR, "{near:?}");
    }
}
