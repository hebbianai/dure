//! Only the live shell execution counts. The driver owns Pi's child process
//! across backend reconnects and receives tool output even without a client.
use std::time::{Duration, Instant};

use crate::agent_runtime_transition_apply::left_work::has_dure_wait;
use hebbian_process_sampler::{ProcessTreeUsage, SharedProcessSampler};
use hmux_host::process_load::{ProcessLoadObservation, cpu_percent};
use tokio::task::JoinHandle;

type Sample = std::io::Result<Option<ProcessTreeUsage>>;

const STEP: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Shell {
    // A socket read cancels the wait, but must not start a second census.
    sampling: Option<JoinHandle<Sample>>,
    next: Option<Instant>,
    previous: Option<(Instant, ProcessTreeUsage)>,
    idle: Option<Instant>,
    retry: Option<(Instant, Duration)>,
    pub(super) since_ms: Option<u64>,
}

impl Shell {
    pub(super) async fn changed(&mut self, pid: u32) {
        let before = self.since_ms;
        while self.since_ms == before {
            let due = *self.next.get_or_insert_with(|| Instant::now() + STEP);
            tokio::time::sleep_until(due.into()).await;
            let sample = self
                .sampling
                .get_or_insert_with(|| {
                    tokio::task::spawn_blocking(move || {
                        SharedProcessSampler::host_default()?.process_tree_usage(pid)
                    })
                })
                .await
                .unwrap_or_else(|error| Err(error.into()));
            self.sampling = None;
            let now = Instant::now();
            self.next = Some(now + STEP);
            self.observe(now, sample);
            // Before publishing, recheck possible CLI launchers with fresh
            // arguments. Withhold the timestamp and back off if that
            // expensive read is cancelled or inconclusive.
            if before.is_none()
                && let Some(since) = self.since_ms.take()
                && self.wait_check_due(now)
            {
                match has_dure_wait(pid).await {
                    Some(false) => self.since_ms = Some(since),
                    Some(true) => self.reset_idle(),
                    None => {}
                }
            }
        }
    }

    fn wait_check_due(&mut self, now: Instant) -> bool {
        let delay = match self.retry {
            Some((next, _)) if now < next => return false,
            Some((_, delay)) => (delay * 2).min(Duration::from_secs(240)),
            None => STEP * 2,
        };
        self.retry = Some((now + delay, delay));
        true
    }

    fn reset_idle(&mut self) {
        self.idle = None;
        self.since_ms = None;
        self.retry = None;
    }

    fn observe(&mut self, now: Instant, sample: Sample) {
        // Like the Host, keep the prior reading through one missed sample.
        // The next CPU window covers the gap, including sampling overhead.
        if self
            .previous
            .is_some_and(|(at, _)| now.saturating_duration_since(at) >= STEP * 3)
        {
            self.previous = None;
            self.reset_idle();
        }
        let Ok(sample) = sample else { return };
        let Some(load) = sample else {
            self.previous = None;
            self.reset_idle();
            return;
        };
        let previous = self.previous.replace((now, load));
        let continuous = previous.is_some_and(|(at, old)| {
            let elapsed = now.saturating_duration_since(at);
            load.process_count > 1
                && load.quiet_key.is_some()
                && load.quiet_key == old.quiet_key
                && load.process_count == old.process_count
                && load.cpu_time.checked_sub(old.cpu_time).is_some_and(|cpu| {
                    cpu_percent(cpu, elapsed) < ProcessLoadObservation::IDLE_CPU_PERCENT
                })
        });
        if !continuous {
            self.reset_idle();
            return;
        }
        let elapsed = now.saturating_duration_since(*self.idle.get_or_insert(now));
        if elapsed >= ProcessLoadObservation::QUIET_FOR && self.since_ms.is_none() {
            self.since_ms = crate::now_ms()
                .ok()
                .and_then(|ms| u64::try_from(ms).ok())
                .and_then(|ms| ms.checked_sub(elapsed.as_millis() as u64));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_connection_driver::{Relay, State};
    use serde_json::json;
    use std::num::NonZeroU64;

    fn usage(key: u64) -> ProcessTreeUsage {
        ProcessTreeUsage {
            process_count: 2,
            cpu_time: Duration::ZERO,
            quiet_key: NonZeroU64::new(key),
        }
    }

    fn idle_hour(shell: &mut Shell, start: Instant) -> Instant {
        let mut now = start;
        let end = start + ProcessLoadObservation::QUIET_FOR + STEP;
        while now < end {
            shell.observe(now, Ok(Some(usage(1))));
            assert_eq!(shell.since_ms, None);
            now += STEP;
        }
        shell.observe(now, Ok(Some(usage(1))));
        assert!(shell.since_ms.is_some());
        now
    }

    #[test]
    fn one_continuous_hour_needs_the_same_idle_tree() {
        let busy = ProcessTreeUsage {
            cpu_time: STEP / 2,
            ..usage(1)
        };
        for sample in [
            None,
            Some(usage(0)),
            Some(usage(2)),
            Some(busy),
            Some(ProcessTreeUsage {
                process_count: 1,
                ..usage(1)
            }),
        ] {
            let mut shell = Shell::default();
            let now = idle_hour(&mut shell, Instant::now());
            let since = shell.since_ms;
            shell.observe(now + STEP, Ok(Some(usage(1))));
            assert_eq!(shell.since_ms, since);
            shell.observe(now + STEP * 2, Ok(sample));
            assert_eq!(shell.since_ms, None);
        }
        let mut shell = Shell::default();
        let now = idle_hour(&mut shell, Instant::now());
        shell.observe(now + STEP * 3, Ok(Some(usage(1))));
        assert_eq!(shell.since_ms, None);
    }

    #[test]
    fn one_sampler_timeout_keeps_the_start_but_a_stale_reading_expires() {
        let mut shell = Shell::default();
        let start = Instant::now();
        let failed = || Err(std::io::ErrorKind::TimedOut.into());
        let reading = || Ok(Some(usage(1)));
        shell.observe(start, reading());
        shell.observe(start + STEP, reading());
        shell.observe(start + STEP * 2, failed());
        let mut now = start + STEP * 3 + Duration::from_millis(75);
        while now < start + STEP + ProcessLoadObservation::QUIET_FOR {
            shell.observe(now, reading());
            assert_eq!(shell.idle, Some(start + STEP));
            now += STEP;
        }
        shell.observe(now, reading());
        let since = shell.since_ms.unwrap();
        shell.observe(now + STEP, failed());
        assert_eq!(shell.since_ms, Some(since));
        now += STEP * 2 + Duration::from_millis(75);
        shell.observe(now, reading());
        assert_eq!(shell.since_ms, Some(since));
        for i in 1..=3 {
            shell.observe(now + STEP * i, failed());
        }
        assert_eq!(shell.since_ms, None);
        assert_eq!(shell.idle, None);
    }

    #[test]
    fn unreadable_waits_back_off_only_for_the_same_idle_interval() {
        let mut shell = Shell::default();
        let start = Instant::now();
        let attempts = (0..=32)
            .filter(|i| shell.wait_check_due(start + STEP * *i))
            .collect::<Vec<_>>();
        assert_eq!(attempts, [0, 2, 6, 14, 30]);
        shell.observe(start + STEP * 33, Ok(None));
        assert!(shell.wait_check_due(start + STEP * 33));
    }

    #[test]
    fn a_long_busy_command_does_not_warn() {
        let mut shell = Shell::default();
        let start = Instant::now();
        for i in 0..=360 {
            shell.observe(
                start + STEP * i,
                Ok(Some(ProcessTreeUsage {
                    cpu_time: STEP * i,
                    ..usage(1)
                })),
            );
            assert_eq!(shell.since_ms, None);
        }
    }

    #[test]
    fn only_an_executing_shell_counts_and_output_restarts_the_hour() {
        let mut state = State::default();
        let event = |kind: &str, name: &str, id: &str| {
            json!({
                "type":format!("tool_execution_{kind}"),"toolName":name,"toolCallId":id
            })
        };
        state.on_agent(event("start", "bash", "a")).unwrap();
        state.on_agent(event("update", "read", "b")).unwrap();
        assert!(state.shells.is_empty());
        let update = event("update", "bash", "a");
        assert!(state.on_agent(update.clone()).unwrap().is_empty());
        state.on_agent(event("update", "powershell", "c")).unwrap();
        state.on_agent(event("end", "read", "b")).unwrap();
        state.on_agent(event("end", "powershell", "c")).unwrap();
        assert_eq!(state.shells.len(), 1);
        assert!(state.shells.contains("a"));
        idle_hour(&mut state.shell, Instant::now());
        state.connect();
        assert!(state.shell.since_ms.is_some());
        assert_eq!(state.on_agent(update.clone()).unwrap().len(), 1);
        assert!(state.shell.since_ms.is_none());
        assert!(state.on_agent(update).unwrap().is_empty());
        state.on_agent(event("end", "bash", "a")).unwrap();
        assert!(state.shells.is_empty());
    }
}
