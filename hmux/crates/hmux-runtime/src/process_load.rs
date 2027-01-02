//! How much the Host's provider process tree is using, measured over windows.
//!
//! The sampler or Windows Job supplies cumulative CPU time; a rate needs
//! two readings. The Host keeps the earlier one here and turns each pair into
//! one reading of CPU share and process count for its snapshots.

use hebbian_process_sampler::ProcessTreeUsage;
use hmux_host::local_protocol::ProcessLoadProjection;
use hmux_host::terminal_replay::ProcessLoadObservation;
use std::time::{Duration, Instant};

/// The shortest window one reading covers: long enough that a burst of short
/// commands averages out, short enough to follow a build starting.
pub const LOAD_WINDOW: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub struct ProcessLoadMeter {
    previous: Option<(Instant, ProcessTreeUsage)>,
}

impl ProcessLoadMeter {
    /// Samples the provider once a window has passed and returns
    /// the reading for the window that ended now. `interval` is the wait of
    /// the inspection's current step; the next one comes at most twice that
    /// later.
    pub fn measure(
        &mut self,
        now: Instant,
        interval: Duration,
        sample: impl FnOnce() -> std::io::Result<Option<ProcessTreeUsage>>,
    ) -> Option<ProcessLoadObservation> {
        if !self.due(now) {
            return None;
        }
        match sample() {
            Ok(Some(usage)) => self.observe(now, usage, interval),
            Ok(None) => {
                self.previous = None;
                None
            }
            // Keep the earlier reading: the next one then covers the gap.
            Err(_) => None,
        }
    }

    fn due(&self, now: Instant) -> bool {
        self.previous
            .is_none_or(|(at, _)| now.saturating_duration_since(at) >= LOAD_WINDOW)
    }

    fn observe(
        &mut self,
        now: Instant,
        usage: ProcessTreeUsage,
        interval: Duration,
    ) -> Option<ProcessLoadObservation> {
        let (at, earlier) = self.previous.replace((now, usage))?;
        let window = now
            .checked_duration_since(at)
            .filter(|window| !window.is_zero())?;
        // A process that left the tree without being reaped inside it takes
        // its time along; that window reads low rather than negative.
        let used = usage.cpu_time.saturating_sub(earlier.cpu_time);
        Some(ProcessLoadObservation {
            load: ProcessLoadProjection {
                cpu_percent: cpu_percent(used, window),
                process_count: usage.process_count,
                window_ms: u32::try_from(window.as_millis()).unwrap_or(u32::MAX).max(1),
            },
            quiet_key: usage.quiet_key,
            current_until: now + reading_lifetime(interval),
        })
    }
}

/// A reading stays current through one missed window, then reads as unknown.
/// A window lasts `LOAD_WINDOW`, or one inspection's wait when that is
/// longer; the wait after a step of `interval` is at most twice it.
fn reading_lifetime(interval: Duration) -> Duration {
    LOAD_WINDOW
        .max(interval)
        .saturating_mul(2)
        .saturating_add(interval)
}

/// Percent of one logical CPU, rounded to the nearest whole percent.
fn cpu_percent(used: Duration, window: Duration) -> u32 {
    let window = window.as_nanos();
    u32::try_from((used.as_nanos() * 100 + window / 2) / window).unwrap_or(u32::MAX)
}

/// A Windows Job counts every process it has started, including replacements.
/// A change in either count invalidates the last check for deliberate waits.
#[cfg(any(windows, test))]
#[derive(Default)]
pub struct JobWaitCheck {
    members: (Option<std::num::NonZeroU64>, u32),
    next: Option<Instant>,
    retry: Duration,
    quiet_key: Option<std::num::NonZeroU64>,
}

#[cfg(any(windows, test))]
impl JobWaitCheck {
    pub fn check(
        &mut self,
        now: Instant,
        reading: &mut ProcessLoadObservation,
        sample: impl FnOnce() -> Option<ProcessTreeUsage>,
    ) {
        // A Job count alone never proves that the command is quiet.
        let count = reading.load.process_count;
        let members = (reading.quiet_key.take(), count);
        if count < 2 || reading.load.cpu_percent >= ProcessLoadObservation::IDLE_CPU_PERCENT {
            return;
        }
        if self.members != members {
            *self = Self {
                members,
                ..Self::default()
            };
        }
        if self.next.is_none_or(|next| now >= next) {
            // Recheck even a match in case a launcher's arguments were
            // unreadable. An orphan can keep the counts different indefinitely.
            const REFRESH: Duration = Duration::from_secs(60);
            if let Some(tree) = sample().filter(|tree| tree.process_count == count) {
                self.quiet_key = tree.quiet_key;
                self.retry = Duration::ZERO;
                self.next = Some(now + REFRESH);
            } else {
                self.quiet_key = None;
                self.retry = (self.retry.max(LOAD_WINDOW) * 2).min(REFRESH);
                self.next = Some(now + self.retry);
            }
        }
        reading.quiet_key = self.quiet_key;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST_STEP: Duration = Duration::from_millis(750);

    fn usage(process_count: u32, cpu_millis: u64) -> ProcessTreeUsage {
        ProcessTreeUsage {
            process_count,
            cpu_time: Duration::from_millis(cpu_millis),
            quiet_key: std::num::NonZeroU64::new(1),
        }
    }

    #[test]
    fn a_job_with_unconfirmed_members_backs_off_and_rechecks_replacements_immediately() {
        let start = Instant::now();
        let mut check = JobWaitCheck::default();
        let mut scans = Vec::new();
        for second in (0..=156).step_by(3) {
            let now = start + Duration::from_secs(second);
            let mut reading = ProcessLoadObservation {
                load: ProcessLoadProjection {
                    cpu_percent: 0,
                    process_count: 2,
                    window_ms: 3000,
                },
                quiet_key: std::num::NonZeroU64::new(if second < 96 { 2 } else { 3 }),
                current_until: now + LOAD_WINDOW,
            };
            check.check(now, &mut reading, || {
                scans.push(second);
                let mut tree = usage(if second < 96 { 1 } else { 2 }, 0);
                if second == 156 {
                    tree.quiet_key = None;
                }
                Some(tree)
            });
            assert_eq!(reading.quiet_key.is_some(), (96..156).contains(&second));
        }
        assert_eq!(scans, [0, 6, 18, 42, 90, 96, 156]);
    }

    #[test]
    fn a_reading_is_the_cpu_share_between_two_samples() {
        let start = Instant::now();
        let mut meter = ProcessLoadMeter::default();
        assert!(meter.due(start));
        assert_eq!(meter.observe(start, usage(3, 10_000), FIRST_STEP), None);

        let end = start + Duration::from_secs(4);
        assert!(!meter.due(start + Duration::from_secs(2)));
        assert!(meter.due(end));
        let reading = meter.observe(end, usage(5, 16_000), FIRST_STEP).unwrap();
        assert_eq!(
            reading.load,
            ProcessLoadProjection {
                cpu_percent: 150,
                process_count: 5,
                window_ms: 4_000,
            }
        );
        // Through one missed window and the next inspection, as before.
        assert_eq!(reading.current_until, end + Duration::from_millis(6_750));
    }

    /// While the Host waits longer between inspections, a reading lasts
    /// through one missed wait instead of going unknown between them.
    #[test]
    fn a_reading_outlasts_a_longer_wait_between_inspections() {
        let start = Instant::now();
        let mut meter = ProcessLoadMeter::default();
        let wait = Duration::from_secs(4);
        meter.observe(start, usage(1, 0), wait);
        let end = start + wait;
        let reading = meter.observe(end, usage(1, 40), wait).unwrap();
        assert_eq!(reading.current_until, end + Duration::from_secs(12));
        assert_eq!(reading.load.cpu_percent, 1);
    }

    #[test]
    fn a_tree_that_lost_cpu_time_reads_idle_instead_of_negative() {
        let start = Instant::now();
        let mut meter = ProcessLoadMeter::default();
        meter.observe(start, usage(9, 50_000), FIRST_STEP);
        let reading = meter
            .observe(start + LOAD_WINDOW, usage(2, 1_000), FIRST_STEP)
            .unwrap();
        assert_eq!(reading.load.cpu_percent, 0);
        assert_eq!(reading.load.process_count, 2);
    }

    #[test]
    fn cpu_share_rounds_to_whole_percent_and_saturates() {
        assert_eq!(cpu_percent(Duration::from_millis(14), LOAD_WINDOW), 0);
        assert_eq!(cpu_percent(Duration::from_millis(15), LOAD_WINDOW), 1);
        assert_eq!(cpu_percent(Duration::from_secs(48), LOAD_WINDOW), 1_600);
        assert_eq!(
            cpu_percent(Duration::MAX, Duration::from_nanos(1)),
            u32::MAX
        );
    }
}
