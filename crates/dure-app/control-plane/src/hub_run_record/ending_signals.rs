//! What a signal that ends the hub leaves behind, from the start of serve on:
//! how far the start came (#4458), and in the run's record that it was that
//! signal.

use std::sync::{Arc, OnceLock};

#[cfg(unix)]
#[path = "ending_unix.rs"]
mod ending;
#[cfg(windows)]
#[path = "ending_windows.rs"]
mod ending;
use ending::Ending;

use super::{HubExitCause, HubRunRecorder, record_failed};
use crate::backend_log::{self, event::FileStep};
use crate::service_lifecycle::start_steps::StartSteps;

/// The observer of this process's terminating signals.
pub(crate) struct EndingSignals {
    /// Set once this run has a record.
    recorder: Arc<OnceLock<Arc<HubRunRecorder>>>,
}

impl EndingSignals {
    /// Registers before serve does anything else, so before a launcher that
    /// signals the hub as soon as it is discoverable can find it. The observer
    /// stays registered until the process ends, so a signal during shutdown
    /// still ends the hub as it did before.
    pub(crate) fn observe(start: StartSteps) -> Self {
        let recorder = Arc::default();
        tokio::spawn(end_by_signal(
            start,
            Arc::clone(&recorder),
            Ending::observe(),
        ));
        Self { recorder }
    }

    /// Has a signal from here on recorded as this run's end.
    pub(super) fn record_in(&self, recorder: &Arc<HubRunRecorder>) {
        let _ = self.recorder.set(Arc::clone(recorder));
    }
}

async fn end_by_signal(
    start: StartSteps,
    recorder: Arc<OnceLock<Arc<HubRunRecorder>>>,
    mut ending: Ending,
) {
    let (number, name) = ending.next().await;
    start.give_up();
    if let Some(recorder) = recorder.get()
        && let Err(error) = recorder.record_exit(HubExitCause::Signal, Some(name), None)
    {
        record_failed(FileStep::Write, &error);
    }
    backend_log::flush();
    Ending::deliver(number);
}
