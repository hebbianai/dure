//! How often the Host inspects its provider's processes.
//!
//! While anything changes, a person types into the terminal or the program
//! is busy, the Host inspects every `INTERVALS[0]`, as it always did. Each
//! inspection that finds nothing changed, an idle program and no input in the
//! last `FOCUS_WINDOW` waits one step longer, up to `INTERVALS`' last. Input
//! or output from the program then wakes the waiting inspection at once and
//! puts it back to the first step, so a program started at the prompt, or one
//! that writes, is seen as soon as it was before. What a steady Host shows
//! changes at most one step late.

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
}

#[derive(Default)]
struct PaceState {
    step: usize,
    last_input: Option<Instant>,
    woken: bool,
    stopped: bool,
}

/// What one inspection found.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Inspection {
    /// Anything it observes changed, or it could not read the processes.
    pub(crate) changed: bool,
    /// The provider tree's CPU share in its latest reading, if any.
    pub(crate) cpu_percent: Option<u32>,
}

impl Default for InspectionPace {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            wake: Condvar::new(),
            slowed: AtomicBool::new(false),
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
        if self.slowed.load(Ordering::Acquire) {
            self.back_to_first_step(&mut self.lock());
        }
    }

    /// The Host is stopping: the inspection waits no more.
    pub(crate) fn stop(&self) {
        self.lock().stopped = true;
        self.wake.notify_all();
    }

    /// The longest the wait after the coming inspection can be: what it
    /// observes stays current at least that long.
    pub(crate) fn longest_next(&self) -> Duration {
        INTERVALS[(self.lock().step + 1).min(INTERVALS.len() - 1)]
    }

    /// The wait after an inspection that found `inspection` at `now`.
    pub(crate) fn after(&self, inspection: Inspection, now: Instant) -> Duration {
        let mut state = self.lock();
        let focused = state
            .last_input
            .is_some_and(|at| now.saturating_duration_since(at) < FOCUS_WINDOW);
        let idle = inspection
            .cpu_percent
            .is_some_and(|percent| percent < IDLE_CPU_PERCENT);
        state.step = if inspection.changed || focused || !idle {
            0
        } else {
            (state.step + 1).min(INTERVALS.len() - 1)
        };
        self.slowed.store(state.step > 0, Ordering::Release);
        INTERVALS[state.step]
    }

    /// Waits `interval`, or until woken. `false` once the Host is stopping.
    pub(crate) fn wait(&self, interval: Duration) -> bool {
        let deadline = Instant::now() + interval;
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

    /// Back to the first step, waking a longer wait. A wait already at the
    /// first step is not cut short, so typing costs no extra inspections.
    fn back_to_first_step(&self, state: &mut PaceState) {
        if state.step == 0 {
            return;
        }
        state.step = 0;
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
