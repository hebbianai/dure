//! Only the live shell execution counts. The driver owns Pi's child process
//! across backend reconnects and receives tool output even without a client.
use std::time::{Duration, Instant};

use crate::agent_runtime_transition_apply::left_work::has_dure_wait;
use hebbian_process_sampler::{ProcessTreeUsage, SharedProcessSampler};
use hmux_host::process_load::{ProcessLoadObservation, cpu_percent};
use tokio::task::JoinHandle;

const STEP: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Shell {
    // A socket read cancels the wait, but must not start a second census.
    sampling: Option<JoinHandle<Option<ProcessTreeUsage>>>,
    next: Option<Instant>,
    previous: Option<(Instant, ProcessTreeUsage)>,
    idle: Option<Instant>,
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
                        SharedProcessSampler::host_default()
                            .ok()?
                            .process_tree_usage(pid)
                            .ok()?
                    })
                })
                .await
                .ok()
                .flatten();
            self.sampling = None;
            let now = Instant::now();
            self.next = Some(now + STEP);
            self.observe(now, sample);
            // Before publishing, recheck possible CLI launchers with fresh
            // arguments. A cancelled read or missing evidence retries on
            // the next sample without exposing a provisional timestamp.
            if before.is_none()
                && let Some(since) = self.since_ms.take()
            {
                match has_dure_wait(pid).await {
                    Some(false) => self.since_ms = Some(since),
                    Some(true) => self.idle = None,
                    None => {}
                }
            }
        }
    }

    fn observe(&mut self, now: Instant, sample: Option<ProcessTreeUsage>) {
        let previous = self.previous.take();
        let Some(load) = sample else {
            self.idle = None;
            self.since_ms = None;
            return;
        };
        self.previous = Some((now, load));
        let continuous = previous.is_some_and(|(at, old)| {
            let elapsed = now.saturating_duration_since(at);
            load.process_count > 1
                && load.quiet_key.is_some()
                && load.quiet_key == old.quiet_key
                && load.process_count == old.process_count
                && elapsed <= STEP * 2
                && load.cpu_time.checked_sub(old.cpu_time).is_some_and(|cpu| {
                    cpu_percent(cpu, elapsed) < ProcessLoadObservation::IDLE_CPU_PERCENT
                })
        });
        if !continuous {
            self.idle = None;
            self.since_ms = None;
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
            shell.observe(now, Some(usage(1)));
            assert_eq!(shell.since_ms, None);
            now += STEP;
        }
        shell.observe(now, Some(usage(1)));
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
            shell.observe(now + STEP, Some(usage(1)));
            assert_eq!(shell.since_ms, since);
            shell.observe(now + STEP * 2, sample);
            assert_eq!(shell.since_ms, None);
        }
        let mut shell = Shell::default();
        let now = idle_hour(&mut shell, Instant::now());
        shell.observe(now + STEP * 3, Some(usage(1)));
        assert_eq!(shell.since_ms, None);
    }

    #[test]
    fn a_long_busy_command_does_not_warn() {
        let mut shell = Shell::default();
        let start = Instant::now();
        for i in 0..=360 {
            shell.observe(
                start + STEP * i,
                Some(ProcessTreeUsage {
                    cpu_time: STEP * i,
                    ..usage(1)
                }),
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
