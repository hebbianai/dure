//! How long to wait before trying a host again.

use std::time::Duration;

const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(60);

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
    /// How long to wait now. `at_least` is what a busy host asked for.
    #[must_use]
    pub fn next_wait(&mut self, at_least: Option<Duration>) -> Duration {
        let wait = self.wait * random_permille() / 1000;
        self.wait = (self.wait * 2).min(LONGEST);
        wait.max(at_least.unwrap_or_default())
    }

    /// A try succeeded: the next wait starts over.
    pub fn succeeded(&mut self) {
        self.wait = FIRST;
    }
}

/// 500 to 1500. The middle when the system gives no random bytes.
fn random_permille() -> u32 {
    let mut bytes = [0; 4];
    match rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut bytes)
    {
        Ok(()) => 500 + u32::from_be_bytes(bytes) % 1001,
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
    fn a_busy_host_is_never_asked_sooner_than_it_said() {
        let said = Duration::from_secs(300);
        assert_eq!(Backoff::default().next_wait(Some(said)), said);
        let wait = Backoff::default().next_wait(Some(Duration::from_millis(1)));
        assert!(wait >= FIRST / 2);
    }
}
