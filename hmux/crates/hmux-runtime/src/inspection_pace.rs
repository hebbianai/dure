//! How often the Host inspects its provider's processes through the shared
//! sampler.
//!
//! The Host's own time-based steps run every `TICK`, whatever this pace. The
//! inspection, which asks the sampler, runs at the first of `INTERVALS` while
//! anything changes, a person types into the terminal, the program writes or
//! it is busy, as it always did. Each inspection that finds none of these
//! waits one step longer, up to `INTERVALS`' last. Input, output or a change
//! then makes it due again at once and wakes a longer wait, so a program
//! started at the prompt, or one that writes, is seen as soon as it was
//! before, and never inspected more often. What a steady Host shows changes at
//! most one step late.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The waits between inspections, from busy to steady.
pub(crate) const INTERVALS: [Duration; 4] = [
    Duration::from_millis(750),
    Duration::from_millis(1_500),
    Duration::from_millis(3_000),
    Duration::from_millis(4_000),
];
/// How often the Host's time-based steps run: graces, settles and leases.
pub(crate) const TICK: Duration = INTERVALS[0];
/// Input this recent means a person is at one of the Host's panes.
pub(crate) const FOCUS_WINDOW: Duration = Duration::from_secs(10);
/// A provider tree using less than this share of one CPU, in percent, is idle.
pub(crate) const IDLE_CPU_PERCENT: u32 = 3;

pub(crate) struct InspectionPace {
    state: Mutex<PaceState>,
    wake: Condvar,
    /// Whether the inspection waits longer than the first step now. Output
    /// arrives often, so it reads only this until it has a wait to cut short.
    slowed: AtomicBool,
    /// Output since the last inspection.
    output_seen: AtomicBool,
}

#[derive(Default)]
struct PaceState {
    step: usize,
    /// When the next inspection is due; `None` for now.
    due_at: Option<Instant>,
    /// When the last inspection ran.
    last_at: Option<Instant>,
    last_input: Option<Instant>,
    woken: bool,
    stopped: bool,
}

/// What one inspection found.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Inspection {
    /// Anything it observes changed, or it could not read the processes.
    pub(crate) changed: bool,
    /// The provider tree's CPU share in its current load reading, if any.
    pub(crate) cpu_percent: Option<u32>,
}

impl Default for InspectionPace {
    fn default() -> Self {
        Self {
            // The first inspection one step after the Host starts, as before.
            state: Mutex::new(PaceState {
                due_at: Some(Instant::now() + INTERVALS[0]),
                ..PaceState::default()
            }),
            wake: Condvar::new(),
            slowed: AtomicBool::new(false),
            output_seen: AtomicBool::new(false),
        }
    }
}

impl InspectionPace {
    /// A client's input reached the program: a person is at a pane.
    pub(crate) fn saw_input(&self, now: Instant) {
        let mut state = self.lock();
        state.last_input = Some(now);
        self.back_to_first_step(&mut state);
    }

    /// The program wrote output.
    pub(crate) fn saw_output(&self) {
        self.output_seen.store(true, Ordering::Release);
        if self.slowed.load(Ordering::Acquire) {
            self.back_to_first_step(&mut self.lock());
        }
    }

    /// Something the Host shows changed between inspections.
    pub(crate) fn saw_change(&self) {
        self.back_to_first_step(&mut self.lock());
    }

    /// The Host is stopping: the wait ends at once.
    pub(crate) fn stop(&self) {
        self.lock().stopped = true;
        self.wake.notify_all();
    }

    /// How long to wait from `now`: until the next tick, or until the
    /// inspection is due when that is sooner.
    pub(crate) fn next_wait(&self, now: Instant) -> Duration {
        self.lock()
            .due_at
            .map_or(Duration::ZERO, |due_at| due_at.saturating_duration_since(now))
            .min(TICK)
    }

    /// Whether the inspection is due at `now`.
    pub(crate) fn is_due(&self, now: Instant) -> bool {
        self.lock().due_at.is_none_or(|due_at| now >= due_at)
    }

    /// The wait the current step makes before the next inspection. The wait
    /// after it is at most twice this.
    pub(crate) fn current_interval(&self) -> Duration {
        INTERVALS[self.lock().step]
    }

    /// The current step's wait and the longest that can follow it: what an
    /// inspection observes stays current through both, so it lasts through
    /// the next wait with one wait to spare, as at 750 ms before.
    pub(crate) fn waits_through_next(&self) -> Duration {
        let step = self.lock().step;
        INTERVALS[step] + INTERVALS[(step + 1).min(INTERVALS.len() - 1)]
    }

    /// Records an inspection that found `inspection` at `now`, and answers
    /// how long until the next one is due.
    pub(crate) fn after(&self, inspection: Inspection, now: Instant) -> Duration {
        let mut state = self.lock();
        // Under the lock: output that lands now either counts here or wakes
        // the wait that follows.
        let output = self.output_seen.swap(false, Ordering::AcqRel);
        let focused = state
            .last_input
            .is_some_and(|at| now.saturating_duration_since(at) < FOCUS_WINDOW);
        let idle = inspection
            .cpu_percent
            .is_some_and(|percent| percent < IDLE_CPU_PERCENT);
        state.step = if inspection.changed || focused || output || !idle {
            0
        } else {
            (state.step + 1).min(INTERVALS.len() - 1)
        };
        state.due_at = Some(now + INTERVALS[state.step]);
        state.last_at = Some(now);
        self.slowed.store(state.step > 0, Ordering::Release);
        INTERVALS[state.step]
    }

    /// Waits `tick`, or until woken. `false` once the Host is stopping.
    pub(crate) fn wait(&self, tick: Duration) -> bool {
        let deadline = Instant::now() + tick;
        let mut state = self.lock();
        loop {
            if state.stopped {
                return false;
            }
            if state.woken {
                state.woken = false;
                return true;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return true;
            }
            state = self
                .wake
                .wait_timeout(state, remaining)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Back to the first step: the next inspection due one first step after
    /// the last, waking the wait. Nothing is inspected sooner than that, so
    /// typing, output and changes cost no extra inspections; at the first
    /// step nothing is cut short.
    fn back_to_first_step(&self, state: &mut PaceState) {
        if state.step == 0 {
            return;
        }
        state.step = 0;
        state.due_at = state.last_at.map(|at| at + INTERVALS[0]);
        state.woken = true;
        self.slowed.store(false, Ordering::Release);
        self.wake.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, PaceState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
