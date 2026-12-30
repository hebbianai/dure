//! How long each step of a backend's start takes, for its own log (#4458).
//!
//! One clock runs through the start: [`StartSteps::enter`] begins a step and
//! ends the one before, so a step is timed by naming it where it begins. The
//! store names its own through [`StartSteps::store_opens`]. A start that was
//! slow, and one that never came to serve, leave one line. An ordinary one
//! leaves none, as the log holds only what went wrong or took long, and the
//! run record already says when each backend started.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dure_app_sqlite::OpenStep;

use crate::backend_log::event::{Count, StartStep, StepTimes};
use crate::backend_log::{self, event};

/// How long a start may take before it is logged. One on a store of about a
/// year's heavy use took 1.3 s (#4458), and is as good as it gets there; from
/// about 2 s on, a person who waits for the app wonders what it does.
const SLOW_START: Duration = Duration::from_secs(2);

/// The clock of one start. Clones share it.
#[derive(Clone)]
pub(crate) struct StartSteps(Arc<Mutex<Clock>>);

struct Clock {
    now: Box<dyn Fn() -> Instant + Send>,
    began: Instant,
    /// The step the start is in, and since when.
    current: Option<(StartStep, Instant)>,
    /// The steps that ended, in the order they first began.
    took: Vec<(StartStep, Duration)>,
    /// The store's schema version as it was found, and the one it is brought
    /// to, once it was looked at.
    schema: Option<(Option<u32>, u32)>,
    /// A start ends once.
    ended: bool,
}

impl Clock {
    fn end_step(&mut self, now: Instant) {
        let Some((step, since)) = self.current.take() else {
            return;
        };
        let took = now.saturating_duration_since(since);
        match self.took.iter_mut().find(|(known, _)| *known == step) {
            Some((_, before)) => *before += took,
            None => self.took.push((step, took)),
        }
    }
}

/// What a start took, once it ended.
struct Measured {
    /// The step it was in.
    step: Option<StartStep>,
    total: Duration,
    slowest: Option<StartStep>,
    /// What no step accounts for.
    unnamed: Duration,
    steps: StepTimes,
    schema_from: Option<Count>,
    schema_to: Option<Count>,
}

impl StartSteps {
    pub(crate) fn begin() -> Self {
        Self::on_clock(Instant::now)
    }

    fn on_clock(now: impl Fn() -> Instant + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(Clock {
            began: now(),
            now: Box::new(now),
            current: None,
            took: Vec::new(),
            schema: None,
            ended: false,
        })))
    }

    fn with<T>(&self, change: impl FnOnce(&mut Clock, Instant) -> T) -> T {
        let mut clock = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = (clock.now)();
        change(&mut clock, now)
    }

    /// `step` begins here, and the one before it ends. A step that comes again
    /// adds to its time.
    pub(crate) fn enter(&self, step: StartStep) {
        self.with(|clock, now| {
            clock.end_step(now);
            clock.current = Some((step, now));
        });
    }

    /// The step of the start that `step` of opening the store is.
    pub(crate) fn store_opens(&self, step: OpenStep) {
        self.enter(match step {
            OpenStep::Inspect => StartStep::InspectStore,
            OpenStep::Migrate { from, to } => {
                self.with(|clock, _| clock.schema = Some((from, to)));
                StartStep::MigrateStore
            }
            OpenStep::Connect => StartStep::ConnectStore,
            OpenStep::RebuildOperations => StartStep::RebuildOperations,
            OpenStep::RebuildAgentStarts => StartStep::RebuildAgentStarts,
            OpenStep::RebuildPluginChanges => StartStep::RebuildPluginChanges,
            OpenStep::RebuildPluginTargets => StartStep::RebuildPluginTargets,
            OpenStep::RebuildPluginOwnership => StartStep::RebuildPluginOwnership,
        });
    }

    /// The step the start is in ends, and none begins.
    pub(crate) fn leave(&self) {
        self.with(Clock::end_step);
    }

    /// The backend can answer from here on. Logged when that took long.
    pub(crate) fn ready(&self) {
        let Some(start) = self.end() else { return };
        if start.total >= SLOW_START {
            backend_log::record(event::backend_start_slow(
                start.total,
                start.slowest,
                start.steps,
                start.unnamed,
                start.schema_from,
                start.schema_to,
            ));
        }
    }

    /// The start ends here, unless it was [`Self::ready`] before.
    pub(crate) fn give_up(&self) {
        let Some(start) = self.end() else { return };
        backend_log::record(event::backend_start_unfinished(
            start.step,
            start.total,
            start.slowest,
            start.steps,
            start.unnamed,
            start.schema_from,
            start.schema_to,
        ));
    }

    /// `None` when it ended before.
    fn end(&self) -> Option<Measured> {
        self.with(|clock, now| {
            if std::mem::replace(&mut clock.ended, true) {
                return None;
            }
            let step = clock.current.map(|(step, _)| step);
            clock.end_step(now);
            let total = now.saturating_duration_since(clock.began);
            let steps = std::mem::take(&mut clock.took);
            let slowest = steps.iter().max_by_key(|(_, took)| *took);
            Some(Measured {
                step,
                total,
                slowest: slowest.map(|(step, _)| *step),
                unnamed: total.saturating_sub(steps.iter().map(|(_, took)| *took).sum()),
                steps: StepTimes(steps),
                schema_from: clock
                    .schema
                    .and_then(|(from, _)| from)
                    .map(|from| Count(from.into())),
                schema_to: clock.schema.map(|(_, to)| Count(to.into())),
            })
        })
    }
}

/// Gives the start up when its owner ends, however it ends: by returning, by
/// an error or by a panic.
pub(super) struct GiveUpAtEnd(pub(super) StartSteps);

impl Drop for GiveUpAtEnd {
    fn drop(&mut self) {
        self.0.give_up();
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests;
