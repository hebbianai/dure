//! Supervision and live health tracking for persistent backend background loops.
//!
//! Each registered loop restarts on panic with exponential backoff from 1s up
//! to 60s, resetting after a minute of healthy execution (#5569). When a loop
//! has reached the longest retry delay and still panics, [`BackgroundLoopHealth`]
//! reports it (with its safe source location from [`CodePlace`], never dynamic
//! panic text) so the desktop app and CLI can tell the person what is not
//! working (#5641). The report clears automatically once the loop has run
//! normally for a healthy window again.

use std::collections::BTreeMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use serde::Serialize;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::backend_log::event::{BackgroundLoop, CodePlace};
use crate::{ServiceState, agent_conversation, agent_runtime_recovery, schedule_runtime};

use crate::agent_runtime_transition_apply::deferred::idle;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LoopTiming {
    pub(crate) first: Duration,
    pub(crate) max: Duration,
}

impl LoopTiming {
    pub(crate) const DEFAULT: Self = Self {
        first: Duration::from_secs(1),
        max: Duration::from_secs(60),
    };

    /// Only integration fixtures in debug builds shorten the retry backoff;
    /// release builds always use [`Self::DEFAULT`].
    pub(crate) fn for_runtime() -> Self {
        #[cfg(debug_assertions)]
        if let Ok(ms) = std::env::var("DURE_TEST_BACKGROUND_LOOP_MAX_MS")
            && let Ok(parsed) = ms.parse::<u64>()
        {
            let max = Duration::from_millis(parsed.max(4)).min(Self::DEFAULT.max);
            let first = (max / 4)
                .max(Duration::from_millis(1))
                .min(Self::DEFAULT.first);
            return Self { first, max };
        }
        Self::DEFAULT
    }
}

/// One persistent background loop that keeps panicking past its longest retry
/// delay. Carries only static identifiers, a sanitized source location and the
/// episode start time — never user data or dynamic panic text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FailingBackgroundLoop {
    #[serde(rename = "loop")]
    pub(crate) loop_name: &'static str,
    pub(crate) place: Option<String>,
    pub(crate) since_ms: Option<i64>,
}

struct FailingEntry {
    place: Option<String>,
    since_ms: Option<i64>,
    /// Start of the current attempt, or `None` while sleeping between retries.
    /// Once an attempt runs for `healthy_after` without panicking, the loop is
    /// considered recovered and is no longer listed.
    attempt_started: Option<Instant>,
}

pub(crate) struct BackgroundLoopHealth {
    timing: LoopTiming,
    failing: Mutex<BTreeMap<BackgroundLoop, FailingEntry>>,
}

impl Default for BackgroundLoopHealth {
    fn default() -> Self {
        Self::new(LoopTiming::DEFAULT)
    }
}

impl BackgroundLoopHealth {
    pub(crate) fn new(timing: LoopTiming) -> Self {
        Self {
            timing,
            failing: Mutex::new(BTreeMap::new()),
        }
    }

    pub(crate) fn for_runtime() -> Self {
        Self::new(LoopTiming::for_runtime())
    }

    pub(crate) fn timing(&self) -> LoopTiming {
        self.timing
    }

    pub(crate) fn attempt_started(&self, task: BackgroundLoop, now: Instant) {
        let mut failing = self.failing.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = failing.get_mut(&task) {
            entry.attempt_started = Some(now);
        }
    }

    pub(crate) fn record_failing(
        &self,
        task: BackgroundLoop,
        place: Option<CodePlace>,
        at_ms: Option<i64>,
    ) {
        let mut failing = self.failing.lock().unwrap_or_else(PoisonError::into_inner);
        let place_text = place.map(|location| location.text().to_owned());
        failing
            .entry(task)
            .and_modify(|entry| {
                entry.attempt_started = None;
                if place_text.is_some() {
                    entry.place = place_text.clone();
                }
                if entry.since_ms.is_none() {
                    entry.since_ms = at_ms;
                }
            })
            .or_insert_with(|| FailingEntry {
                place: place_text,
                since_ms: at_ms,
                attempt_started: None,
            });
    }

    pub(crate) fn clear(&self, task: BackgroundLoop) {
        let mut failing = self.failing.lock().unwrap_or_else(PoisonError::into_inner);
        failing.remove(&task);
    }

    /// Currently failing background loops in deterministic order.
    pub(crate) fn failing(&self) -> Vec<FailingBackgroundLoop> {
        let now = Instant::now();
        let failing = self.failing.lock().unwrap_or_else(PoisonError::into_inner);
        failing
            .iter()
            .filter(|(_, entry)| {
                entry
                    .attempt_started
                    .is_none_or(|started| now.saturating_duration_since(started) < self.timing.max)
            })
            .map(|(task, entry)| FailingBackgroundLoop {
                loop_name: task.name(),
                place: entry.place.clone(),
                since_ms: entry.since_ms,
            })
            .collect()
    }
}

/// Polls `future` inside `std::panic::catch_unwind` and takes the safe
/// [`CodePlace`] recorded by the panic hook on the same thread if it unwinds.
async fn catch_panic<F: Future>(future: F) -> Result<F::Output, Option<CodePlace>> {
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|cx| {
        let _ = crate::backend_log::take_last_panic_place();
        match std::panic::catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Err(_) => Poll::Ready(Err(crate::backend_log::take_last_panic_place())),
        }
    })
    .await
}

/// Keep the loop and its wait in the same task so shutdown cancels either.
/// Only a panic retries. A normal return ends the task.
pub(crate) async fn supervise(
    task: BackgroundLoop,
    health: &BackgroundLoopHealth,
    timing: LoopTiming,
    run: impl AsyncFnMut(),
) {
    supervise_with_clock(task, health, timing, || crate::now_ms().ok(), run).await;
}

async fn supervise_with_clock(
    task: BackgroundLoop,
    health: &BackgroundLoopHealth,
    timing: LoopTiming,
    mut clock_ms: impl FnMut() -> Option<i64>,
    mut run: impl AsyncFnMut(),
) {
    let mut delay = timing.first;
    let mut reached_max = false;
    let mut episode_started_ms = None;
    loop {
        let started = Instant::now();
        health.attempt_started(task, started);
        match catch_panic(run()).await {
            Ok(()) => {
                health.clear(task);
                return;
            }
            Err(place) => {
                if started.elapsed() >= timing.max {
                    delay = timing.first;
                    reached_max = false;
                    episode_started_ms = None;
                    health.clear(task);
                }
                let since_ms = match episode_started_ms {
                    Some(existing) => Some(existing),
                    None => {
                        let first = clock_ms();
                        episode_started_ms = first;
                        first
                    }
                };
                if reached_max {
                    health.record_failing(task, place, since_ms);
                } else if delay >= timing.max {
                    reached_max = true;
                }
                crate::backend_log::record(crate::backend_log::event::background_loop_panicked(
                    task, delay,
                ));
                tokio::time::sleep(delay).await;
                delay = delay.saturating_mul(2).min(timing.max);
            }
        }
    }
}

#[cfg(debug_assertions)]
fn maybe_inject_test_panic(task: BackgroundLoop, panicked_once: &mut bool) {
    let Ok(spec) = std::env::var("DURE_TEST_BACKGROUND_LOOP_PANIC") else {
        return;
    };
    let Some((loop_name, mode)) = spec.split_once(':') else {
        return;
    };
    if BackgroundLoop::from_name(loop_name) != Some(task) {
        return;
    }
    if mode == "once" {
        if !std::mem::replace(panicked_once, true) {
            panic!("injected background loop panic");
        }
    } else if let Some(path) = mode.strip_prefix("while_exists:")
        && std::path::Path::new(path).exists()
    {
        panic!("injected background loop panic");
    }
}

pub(crate) fn start_all(state: &Arc<ServiceState>) -> JoinSet<()> {
    let timing = state.background_loops.timing();
    let mut tasks = JoinSet::new();
    macro_rules! start {
        ($name:ident, $run:path) => {{
            let state = Arc::clone(state);
            tasks.spawn(async move {
                #[cfg(debug_assertions)]
                let mut panicked_once = false;
                let run_state = Arc::clone(&state);
                supervise(
                    BackgroundLoop::$name,
                    &state.background_loops,
                    timing,
                    async move || {
                        #[cfg(debug_assertions)]
                        maybe_inject_test_panic(BackgroundLoop::$name, &mut panicked_once);
                        $run(Arc::clone(&run_state)).await
                    },
                )
                .await;
            });
        }};
    }
    start!(DispatchDeadlines, crate::dispatch_deadlines::run_loop);
    start!(InteractionWake, crate::interaction_wake::retry_loop);
    start!(
        UnreadAlerts,
        crate::interaction_wake::unread_alert::run_loop
    );
    start!(AgentRuntimeAtRest, crate::agent_runtime_at_rest::run_loop);
    start!(AgentCompaction, crate::agent_compaction::run_loop);
    start!(ChildResultDelivery, crate::child_result_delivery::run_loop);
    start!(StorageWarning, crate::storage_warning::run_loop);
    start!(FirstPrompt, crate::first_prompt::run_loop);
    start!(PullRequests, crate::pull_requests::run_loop);
    start!(PullRequestFollow, crate::pull_requests::follow::run_loop);
    start!(PullRequestReview, crate::pull_requests::review::run_loop);
    start!(AgentLifecycle, crate::agent_lifecycle::run_loop);
    start!(Commitments, crate::commitments::run_loop);
    start!(Schedules, schedule_runtime::run_loop);
    start!(AgentStartQueue, crate::agent_start_queue::run_loop);
    start!(ScheduleLifecycle, schedule_runtime::lifecycle::run_loop);
    start!(WorkflowGraph, crate::workflow_graph::runtime::run_loop);
    start!(AgentRuntimeRecovery, agent_runtime_recovery::run);
    start!(ManagedRehostRecovery, crate::managed_rehost_recovery::run);
    start!(Idle, idle::run);
    start!(ClientLinks, crate::client_link::keep_links);
    start!(WorktreeTrust, prune_worktree_trust_hourly);
    start!(ChatContinuation, agent_conversation::continuation::run);
    tasks
}

/// Takes back the trust of worktrees removed outside Dure, and what the person
/// took back in agy, at the backend's start and hourly.
async fn prune_worktree_trust_hourly(state: Arc<ServiceState>) {
    let mut hourly = tokio::time::interval(Duration::from_secs(60 * 60));
    hourly.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        hourly.tick().await;
        state.credential_profiles.prune_worktree_trust().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_panicked_loop_restarts_and_stops_with_the_backend() {
        for stop_during_backoff in [true, false] {
            let health = Arc::new(BackgroundLoopHealth::default());
            let mut tasks = JoinSet::new();
            let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
            let mut first = true;
            let task_health = Arc::clone(&health);
            tasks.spawn(async move {
                supervise(
                    BackgroundLoop::PullRequests,
                    &task_health,
                    LoopTiming::DEFAULT,
                    async move || {
                        started.send(()).unwrap();
                        assert!(!std::mem::take(&mut first), "first attempt failed");
                        std::future::pending::<()>().await;
                    },
                )
                .await;
            });
            starts.recv().await.unwrap();
            if !stop_during_backoff {
                starts.recv().await.expect("loop did not restart");
            }
            assert!(health.failing().is_empty());
            tasks.shutdown().await;
            assert_eq!(starts.recv().await, None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn retries_back_off_to_a_minute_and_reset_after_a_healthy_minute() {
        let health = BackgroundLoopHealth::default();
        let mut waits = Vec::new();
        let mut since = Instant::now();
        supervise(
            BackgroundLoop::Schedules,
            &health,
            LoopTiming::DEFAULT,
            async || {
                waits.push(since.elapsed().as_secs());
                if waits.len() == 8 {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
                since = Instant::now();
                assert!(waits.len() >= 9, "retry");
            },
        )
        .await;
        assert_eq!(waits, [0, 1, 2, 4, 8, 16, 32, 60, 1]);
        assert!(health.failing().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn failing_past_max_delay_reports_once_and_clears_after_healthy_window() {
        let health = Arc::new(BackgroundLoopHealth::default());
        let (attempts_tx, mut attempts_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut tasks = JoinSet::new();
        let task_health = Arc::clone(&health);
        let mut count = 0usize;
        tasks.spawn(async move {
            supervise(
                BackgroundLoop::PullRequests,
                &task_health,
                LoopTiming::DEFAULT,
                async move || {
                    count += 1;
                    attempts_tx.send(count).unwrap();
                    // Panic through 7 attempts (reaches 60s delay), fail again on
                    // attempts 8 and 9, then stay healthy on attempt 10.
                    assert!(count >= 10, "persistent panic");
                    std::future::pending::<()>().await;
                },
            )
            .await;
        });

        // Attempts 1..=7 ramp from 1s to 60s; none are reported yet.
        for expected in 1..=7 {
            assert_eq!(attempts_rx.recv().await, Some(expected));
            tokio::task::yield_now().await;
            assert!(
                health.failing().is_empty(),
                "attempt {expected} should not report before failing after max delay"
            );
        }

        // Attempt 8 fails after waiting the 60s longest delay -> reported once.
        assert_eq!(attempts_rx.recv().await, Some(8));
        tokio::task::yield_now().await;
        let first_report = health.failing();
        assert_eq!(first_report.len(), 1);
        assert_eq!(first_report[0].loop_name, "pull_requests");
        assert!(first_report[0].since_ms.is_some());

        // Attempt 9 fails again -> still one report with the same episode timestamp.
        assert_eq!(attempts_rx.recv().await, Some(9));
        tokio::task::yield_now().await;
        let second_report = health.failing();
        assert_eq!(second_report.len(), 1);
        assert_eq!(second_report[0].since_ms, first_report[0].since_ms);

        // Attempt 10 runs normally: still reported until a full healthy minute passes.
        assert_eq!(attempts_rx.recv().await, Some(10));
        tokio::time::advance(Duration::from_secs(59)).await;
        assert_eq!(health.failing().len(), 1);

        // Once the loop has run normally for a minute, the notice clears by itself.
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(health.failing().is_empty());

        tasks.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_fresh_panic_after_recovery_does_not_immediately_report_again() {
        let health = Arc::new(BackgroundLoopHealth::default());
        let (attempts_tx, mut attempts_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut tasks = JoinSet::new();
        let task_health = Arc::clone(&health);
        let mut count = 0usize;
        tasks.spawn(async move {
            supervise(
                BackgroundLoop::Schedules,
                &task_health,
                LoopTiming::DEFAULT,
                async move || {
                    count += 1;
                    attempts_tx.send(count).unwrap();
                    if count == 9 {
                        // Recover for a full healthy minute, then hit a single fresh panic.
                        tokio::time::sleep(Duration::from_secs(65)).await;
                        panic!("single post-recovery panic");
                    }
                    assert!(count >= 10, "persistent panic");
                    std::future::pending::<()>().await;
                },
            )
            .await;
        });

        for expected in 1..=8 {
            assert_eq!(attempts_rx.recv().await, Some(expected));
        }
        tokio::task::yield_now().await;
        assert_eq!(health.failing().len(), 1);

        // Attempt 9 runs 65s (clears), panics once, and recovers on attempt 10.
        assert_eq!(attempts_rx.recv().await, Some(9));
        assert_eq!(attempts_rx.recv().await, Some(10));
        tokio::task::yield_now().await;
        assert!(health.failing().is_empty());

        tasks.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_normal_return_clears_failing_state() {
        let health = BackgroundLoopHealth::default();
        let mut count = 0usize;
        supervise(
            BackgroundLoop::FirstPrompt,
            &health,
            LoopTiming::DEFAULT,
            async || {
                count += 1;
                if count <= 8 {
                    panic!("failing before clean exit");
                }
            },
        )
        .await;
        assert!(health.failing().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn multiple_failing_loops_keep_stable_order_and_episode_timestamps() {
        let health = BackgroundLoopHealth::default();
        let place = CodePlace::from(std::panic::Location::caller());
        health.record_failing(BackgroundLoop::Schedules, Some(place.clone()), Some(200));
        health.record_failing(BackgroundLoop::PullRequests, Some(place.clone()), Some(100));
        health.record_failing(BackgroundLoop::PullRequests, None, Some(300));

        let failing = health.failing();
        assert_eq!(failing.len(), 2);
        assert_eq!(failing[0].loop_name, "pull_requests");
        assert_eq!(failing[0].place.as_deref(), Some(place.text()));
        assert_eq!(failing[0].since_ms, Some(100));
        assert_eq!(failing[1].loop_name, "schedules");
        assert_eq!(failing[1].since_ms, Some(200));
    }

    #[tokio::test(start_paused = true)]
    async fn reported_since_ms_is_the_time_of_the_episodes_first_panic() {
        let health = Arc::new(BackgroundLoopHealth::default());
        let (attempts_tx, mut attempts_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut tasks = JoinSet::new();
        let task_health = Arc::clone(&health);
        let base_ms = 1_700_000_000_000i64;
        let epoch = Instant::now();
        let mut count = 0usize;
        tasks.spawn(async move {
            supervise_with_clock(
                BackgroundLoop::PullRequests,
                &task_health,
                LoopTiming::DEFAULT,
                || Some(base_ms + i64::try_from(epoch.elapsed().as_millis()).unwrap()),
                async move || {
                    count += 1;
                    attempts_tx.send(count).unwrap();
                    if count == 9 {
                        // Recover for a full healthy minute, then begin a second episode.
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                    assert!(count >= 17, "persistent panic");
                    std::future::pending::<()>().await;
                },
            )
            .await;
        });

        for expected in 1..=8 {
            assert_eq!(attempts_rx.recv().await, Some(expected));
        }
        tokio::task::yield_now().await;
        // First panic happened at t=0, not after the 1+2+4+8+16+32+60 = 123s ramp.
        assert_eq!(health.failing()[0].since_ms, Some(base_ms));

        // Attempt 9 recovers for 60s and panics at t = 183s + 60s = 243s, starting a new episode.
        let second_episode_start_ms = base_ms + 243_000;
        for expected in 9..=16 {
            assert_eq!(attempts_rx.recv().await, Some(expected));
        }
        tokio::task::yield_now().await;
        assert_eq!(health.failing()[0].since_ms, Some(second_episode_start_ms));

        tasks.shutdown().await;
    }
}
