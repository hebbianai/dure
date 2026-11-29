//! How the local API listener decides that its accept thread stopped, how long
//! it waits before replacing it, when it gives up, and what it reports.

use std::fmt;
use std::io;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// Matches the CLI's bound in `cli/lib/contracts/local-api-health.mjs`.
const MAX_REASON_CHARS: usize = 512;

/// A wait that starts at `initial` and doubles with each attempt, up to `max`.
#[derive(Clone, Copy)]
pub(super) struct Backoff {
    pub(super) initial: Duration,
    pub(super) max: Duration,
}

impl Backoff {
    /// The wait after `attempts` consecutive failed attempts.
    pub(super) fn after(&self, attempts: u32) -> Duration {
        let doublings = attempts.saturating_sub(1).min(31);
        self.initial.saturating_mul(1 << doublings).min(self.max)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Supervision {
    /// How often the listener sends a request to its own address.
    pub(super) probe_interval: Duration,
    /// How long that request may take to come through before the accept
    /// thread counts as stopped.
    pub(super) probe_deadline: Duration,
    /// Wait between resumes after consecutive failures.
    pub(super) resume_backoff: Backoff,
    /// Consecutive failures (stops and failed resumes with no probe delivered
    /// in between) after which the listener stops retrying.
    pub(super) failure_budget: u32,
    /// Wait between attempts to publish that the listener gave up.
    pub(super) publish_backoff: Backoff,
}

impl Supervision {
    /// Gives up after about two and a half minutes of failed resumes, or after
    /// a dozen restored accept threads that each stopped before serving a probe.
    pub(super) const DEFAULT: Self = Self {
        probe_interval: Duration::from_secs(20),
        probe_deadline: Duration::from_secs(10),
        resume_backoff: Backoff {
            initial: Duration::from_millis(250),
            max: Duration::from_secs(30),
        },
        failure_budget: 12,
        publish_backoff: Backoff {
            initial: Duration::from_secs(1),
            max: Duration::from_secs(60),
        },
    };
}

/// Whether a failed probe shows that the listener stopped accepting.
///
/// Only errors from the listener's side count. A probe that cannot get a
/// socket of its own (EMFILE, ENFILE, ENOBUFS) says nothing about an accept
/// thread that is still blocked in `accept()`.
pub(super) fn probe_reached_a_stopped_listener(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut
            // A socket with a write timeout reports it as WouldBlock on Unix.
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    )
}

/// One stop or failed resume, with the process's resources at that moment.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ListenerFailure {
    at_unix_ms: u64,
    reason: String,
    open_descriptors: Option<u32>,
    threads: Option<u32>,
}

impl ListenerFailure {
    pub(super) fn now(
        reason: impl fmt::Display,
        open_descriptors: Option<u32>,
        threads: Option<u32>,
    ) -> Self {
        let at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            });
        // Published as one bounded line.
        let reason = reason
            .to_string()
            .chars()
            .map(|character| {
                if character.is_control() {
                    ' '
                } else {
                    character
                }
            })
            .take(MAX_REASON_CHARS)
            .collect();
        Self {
            at_unix_ms,
            reason,
            open_descriptors,
            threads,
        }
    }
}

impl fmt::Display for ListenerFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn count(value: Option<u32>) -> String {
            value.map_or_else(|| "unknown".into(), |count| count.to_string())
        }
        write!(
            formatter,
            "{} (open descriptors: {}, threads: {})",
            self.reason,
            count(self.open_descriptors),
            count(self.threads)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ListenerState {
    Serving,
    Failed,
}

/// What the listener publishes about itself: through `/ping` while it serves,
/// and in its descriptor once it has given up.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::server) struct ListenerHealth {
    state: ListenerState,
    /// Accept threads replaced since the app started.
    restarts: u32,
    consecutive_failures: u32,
    /// Probes that could not get a socket of their own, even with the spare
    /// descriptor freed for them.
    skipped_probes: u32,
    last_failure: Option<ListenerFailure>,
    /// Probes skipped since the last one that went out.
    #[serde(skip)]
    skipped_in_a_row: u32,
}

impl ListenerHealth {
    pub(super) fn new() -> Self {
        Self {
            state: ListenerState::Serving,
            restarts: 0,
            consecutive_failures: 0,
            skipped_probes: 0,
            last_failure: None,
            skipped_in_a_row: 0,
        }
    }

    /// Records a stop or failed resume. Returns how long to wait before the
    /// next resume, or `None` once the failure budget is spent.
    pub(super) fn record_failure(
        &mut self,
        supervision: &Supervision,
        failure: ListenerFailure,
    ) -> Option<Duration> {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.last_failure = Some(failure);
        if self.consecutive_failures >= supervision.failure_budget {
            self.state = ListenerState::Failed;
            return None;
        }
        Some(supervision.resume_backoff.after(self.consecutive_failures))
    }

    pub(super) fn record_restart(&mut self) {
        self.restarts = self.restarts.saturating_add(1);
    }

    /// A probe came through: the current accept thread serves.
    pub(super) fn record_probe_delivered(&mut self) {
        self.consecutive_failures = 0;
    }

    pub(super) fn record_probe_sent(&mut self) {
        self.skipped_in_a_row = 0;
    }

    /// Records a probe that could not get a socket. Returns `true` for the
    /// first one since a probe last went out.
    pub(super) fn record_probe_skipped(&mut self) -> bool {
        self.skipped_probes = self.skipped_probes.saturating_add(1);
        self.skipped_in_a_row = self.skipped_in_a_row.saturating_add(1);
        self.skipped_in_a_row == 1
    }

    pub(super) fn restarts(&self) -> u32 {
        self.restarts
    }

    pub(super) fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(reason: &str) -> ListenerFailure {
        ListenerFailure::now(reason, Some(127), Some(40))
    }

    #[test]
    fn backoff_doubles_from_250_ms_up_to_30_s() {
        let mut health = ListenerHealth::new();
        let delays: Vec<_> = (0..10)
            .map(|_| {
                health
                    .record_failure(&Supervision::DEFAULT, failure("stopped"))
                    .unwrap()
                    .as_millis()
            })
            .collect();
        assert_eq!(
            delays,
            [250, 500, 1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000, 30_000]
        );
    }

    #[test]
    fn the_listener_gives_up_when_the_failure_budget_is_spent() {
        let supervision = Supervision {
            failure_budget: 3,
            ..Supervision::DEFAULT
        };
        let mut health = ListenerHealth::new();
        assert!(health
            .record_failure(&supervision, failure("one"))
            .is_some());
        assert!(health
            .record_failure(&supervision, failure("two"))
            .is_some());
        assert_eq!(health.record_failure(&supervision, failure("three")), None);

        let published = serde_json::to_value(&health).unwrap();
        assert_eq!(published["state"], "failed");
        assert_eq!(published["consecutiveFailures"], 3);
        assert_eq!(published["lastFailure"]["reason"], "three");
        assert_eq!(published["lastFailure"]["openDescriptors"], 127);
        assert_eq!(published["lastFailure"]["threads"], 40);
    }

    #[test]
    fn a_delivered_probe_restores_the_whole_budget() {
        let supervision = Supervision {
            failure_budget: 2,
            ..Supervision::DEFAULT
        };
        let mut health = ListenerHealth::new();
        health.record_failure(&supervision, failure("stopped"));
        health.record_restart();
        health.record_probe_delivered();
        assert_eq!(
            health.record_failure(&supervision, failure("stopped again")),
            Some(supervision.resume_backoff.initial)
        );

        let published = serde_json::to_value(&health).unwrap();
        assert_eq!(published["state"], "serving");
        assert_eq!(published["restarts"], 1);
    }

    #[test]
    fn publishing_a_give_up_waits_from_1_s_up_to_60_s() {
        let delays: Vec<_> = (1..=8)
            .map(|attempt| {
                Supervision::DEFAULT
                    .publish_backoff
                    .after(attempt)
                    .as_secs()
            })
            .collect();
        assert_eq!(delays, [1, 2, 4, 8, 16, 32, 60, 60]);
    }

    #[test]
    fn only_the_first_skipped_probe_of_a_streak_is_reported() {
        let mut health = ListenerHealth::new();
        assert!(health.record_probe_skipped());
        assert!(!health.record_probe_skipped());
        health.record_probe_sent();
        assert!(health.record_probe_skipped());
        assert_eq!(serde_json::to_value(&health).unwrap()["skippedProbes"], 3);
    }

    #[test]
    fn only_listener_side_errors_count_as_a_stopped_listener() {
        for kind in [
            io::ErrorKind::TimedOut,
            io::ErrorKind::WouldBlock,
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::BrokenPipe,
        ] {
            assert!(probe_reached_a_stopped_listener(&kind.into()), "{kind:?}");
        }
        // The probe's own socket() ran out of descriptors or buffers.
        #[cfg(unix)]
        for code in [libc::EMFILE, libc::ENFILE, libc::ENOBUFS] {
            let error = io::Error::from_raw_os_error(code);
            assert!(!probe_reached_a_stopped_listener(&error), "{error}");
        }
        assert!(!probe_reached_a_stopped_listener(
            &io::ErrorKind::OutOfMemory.into()
        ));
    }

    #[test]
    fn a_published_reason_is_one_bounded_line() {
        let reason = format!("thread panicked\nat {}", "x".repeat(600));
        let published = serde_json::to_value(ListenerFailure::now(reason, None, None)).unwrap();
        let reason = published["reason"].as_str().unwrap();
        assert_eq!(reason.chars().count(), MAX_REASON_CHARS);
        assert!(reason.starts_with("thread panicked at xxx"), "{reason}");
    }

    #[test]
    fn a_failure_reads_with_its_resource_counts() {
        assert_eq!(
            failure("accept thread stopped").to_string(),
            "accept thread stopped (open descriptors: 127, threads: 40)"
        );
        assert_eq!(
            ListenerFailure::now("no counts", None, None).to_string(),
            "no counts (open descriptors: unknown, threads: unknown)"
        );
    }
}
