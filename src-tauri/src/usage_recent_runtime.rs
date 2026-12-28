use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, TryLockError,
};
use std::time::{Duration, Instant};

use crate::usage::{LogSources, UsageRecentSnapshot};

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageRefreshProvider {
    Claude,
    Codex,
    Antigravity,
    Grok,
}

#[derive(Clone, Default)]
pub struct UsageRecentRuntime {
    inner: Arc<RuntimeInner>,
}

#[derive(Default)]
struct RuntimeInner {
    state: Mutex<RuntimeState>,
    coalesced_requests: AtomicU64,
    snapshot_cache_hits: AtomicU64,
}

#[derive(Default)]
struct RuntimeState {
    sources: LogSources,
    completed: Option<UsageRecentSnapshot>,
    completed_at: Option<Instant>,
}

impl UsageRecentRuntime {
    pub fn snapshot(&self, sources: LogSources, refresh: bool) -> UsageRecentSnapshot {
        let age = if refresh {
            Duration::ZERO
        } else {
            Duration::from_secs(30)
        };
        self.snapshot_with_freshness(sources, age, || {
            crate::usage::usage_recent_snapshot(sources)
        })
    }

    #[cfg(test)]
    fn snapshot_with(&self, scan: impl FnOnce() -> UsageRecentSnapshot) -> UsageRecentSnapshot {
        self.snapshot_with_freshness(LogSources::default(), Duration::ZERO, scan)
    }

    fn snapshot_with_freshness(
        &self,
        sources: LogSources,
        fresh_for: Duration,
        scan: impl FnOnce() -> UsageRecentSnapshot,
    ) -> UsageRecentSnapshot {
        let (mut state, waited) = match self.inner.state.try_lock() {
            Ok(state) => (state, false),
            Err(TryLockError::WouldBlock) => {
                self.inner
                    .coalesced_requests
                    .fetch_add(1, Ordering::Relaxed);
                (
                    self.inner
                        .state
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()),
                    true,
                )
            }
            Err(TryLockError::Poisoned(error)) => (error.into_inner(), false),
        };
        if state.sources == sources
            && state
                .completed_at
                .is_some_and(|at| waited || at.elapsed() < fresh_for)
        {
            if !waited {
                self.inner
                    .snapshot_cache_hits
                    .fetch_add(1, Ordering::Relaxed);
            }
            let mut snapshot = state.completed.clone().unwrap_or_default();
            self.apply_runtime_telemetry(&mut snapshot);
            return snapshot;
        }
        let mut snapshot = scan();
        self.apply_runtime_telemetry(&mut snapshot);
        state.sources = sources;
        state.completed = Some(snapshot.clone());
        state.completed_at = Some(Instant::now());
        snapshot
    }

    fn apply_runtime_telemetry(&self, snapshot: &mut UsageRecentSnapshot) {
        snapshot.telemetry.coalesced_requests =
            self.inner.coalesced_requests.load(Ordering::Relaxed);
        snapshot.telemetry.snapshot_cache_hits =
            self.inner.snapshot_cache_hits.load(Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{atomic::AtomicUsize, Barrier},
        thread,
        time::Duration,
    };

    #[test]
    fn overlapping_requests_share_one_scan() {
        let runtime = UsageRecentRuntime::default();
        let scans = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(Barrier::new(9));
        let workers = (0..8)
            .map(|_| {
                let runtime = runtime.clone();
                let scans = Arc::clone(&scans);
                let start = Arc::clone(&start);
                thread::spawn(move || {
                    start.wait();
                    runtime.snapshot_with(|| {
                        scans.fetch_add(1, Ordering::SeqCst);
                        thread::sleep(Duration::from_millis(100));
                        UsageRecentSnapshot::default()
                    })
                })
            })
            .collect::<Vec<_>>();
        start.wait();
        let snapshots = workers
            .into_iter()
            .map(|worker| worker.join().expect("usage worker should not panic"))
            .collect::<Vec<_>>();

        assert_eq!(scans.load(Ordering::SeqCst), 1);
        assert!(snapshots.iter().all(|snapshot| {
            snapshot.telemetry.coalesced_requests == 7 || snapshot.telemetry.coalesced_requests == 0
        }));
        assert_eq!(runtime.inner.coalesced_requests.load(Ordering::SeqCst), 7);
    }

    #[test]
    fn sequential_clients_reuse_a_fresh_backend_snapshot() {
        let runtime = UsageRecentRuntime::default();
        let scans = AtomicUsize::new(0);

        let _ =
            runtime.snapshot_with_freshness(LogSources::default(), Duration::from_secs(30), || {
                scans.fetch_add(1, Ordering::SeqCst);
                UsageRecentSnapshot::default()
            });
        let reused =
            runtime.snapshot_with_freshness(LogSources::default(), Duration::from_secs(30), || {
                scans.fetch_add(1, Ordering::SeqCst);
                UsageRecentSnapshot::default()
            });

        assert_eq!(scans.load(Ordering::SeqCst), 1);
        assert_eq!(reused.telemetry.snapshot_cache_hits, 1);
    }

    #[test]
    fn a_different_set_of_logs_never_reuses_a_fresh_snapshot() {
        let runtime = UsageRecentRuntime::default();
        runtime.snapshot_with(UsageRecentSnapshot::default);
        let sources = LogSources {
            claude: true,
            codex: false,
        };
        let next = runtime.snapshot_with_freshness(sources, Duration::from_secs(30), || {
            let mut snapshot = UsageRecentSnapshot::default();
            snapshot.five_hours.claude.input = 7;
            snapshot
        });
        assert_eq!(next.five_hours.claude.input, 7);
    }

    #[test]
    fn manual_refresh_replaces_a_fresh_snapshot_for_subsequent_readers() {
        let runtime = UsageRecentRuntime::default();
        let _ =
            runtime.snapshot_with_freshness(LogSources::default(), Duration::from_secs(30), || {
                let mut snapshot = UsageRecentSnapshot::default();
                snapshot.five_hours.claude.used_percent = Some(10.0);
                snapshot
            });
        let refreshed = runtime.snapshot_with(|| {
            let mut snapshot = UsageRecentSnapshot::default();
            snapshot.five_hours.claude.used_percent = Some(25.0);
            snapshot
        });
        assert_eq!(refreshed.five_hours.claude.used_percent, Some(25.0));
        let cached =
            runtime.snapshot_with_freshness(LogSources::default(), Duration::from_secs(30), || {
                panic!("the refreshed snapshot should remain cached")
            });
        assert_eq!(cached.five_hours.claude.used_percent, Some(25.0));
    }
}
