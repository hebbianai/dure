//! What a signal that ends the hub leaves behind, from the start of serve on:
//! how far the start came (#4458), and in the run's record that it was that
//! signal.

use std::sync::{Arc, OnceLock};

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
            TerminatingSignals::register(),
        ));
        Self { recorder }
    }

    /// Has a signal from here on recorded as this run's end.
    pub(super) fn record_in(&self, recorder: &Arc<HubRunRecorder>) {
        let _ = self.recorder.set(Arc::clone(recorder));
    }
}

struct TerminatingSignals {
    terminate: Option<tokio::signal::unix::Signal>,
    interrupt: Option<tokio::signal::unix::Signal>,
    hangup: Option<tokio::signal::unix::Signal>,
}

impl TerminatingSignals {
    /// Observes only signals whose current action ends the process. A signal
    /// the hub inherited as ignored stays ignored.
    fn register() -> Self {
        use tokio::signal::unix::{SignalKind, signal};
        let observe = |number: libc::c_int| {
            (!signal_is_ignored(number))
                .then(|| signal(SignalKind::from_raw(number)).ok())
                .flatten()
        };
        Self {
            terminate: observe(libc::SIGTERM),
            interrupt: observe(libc::SIGINT),
            hangup: observe(libc::SIGHUP),
        }
    }
}

fn signal_is_ignored(number: libc::c_int) -> bool {
    let mut current = std::mem::MaybeUninit::<libc::sigaction>::zeroed();
    if unsafe { libc::sigaction(number, std::ptr::null(), current.as_mut_ptr()) } != 0 {
        return false;
    }
    unsafe { current.assume_init() }.sa_sigaction == libc::SIG_IGN
}

async fn received(signal: &mut Option<tokio::signal::unix::Signal>) {
    match signal {
        Some(signal) => {
            signal.recv().await;
        }
        None => std::future::pending().await,
    }
}

async fn end_by_signal(
    start: StartSteps,
    recorder: Arc<OnceLock<Arc<HubRunRecorder>>>,
    mut signals: TerminatingSignals,
) {
    let (number, name) = tokio::select! {
        () = received(&mut signals.terminate) => (libc::SIGTERM, "SIGTERM"),
        () = received(&mut signals.interrupt) => (libc::SIGINT, "SIGINT"),
        () = received(&mut signals.hangup) => (libc::SIGHUP, "SIGHUP"),
    };
    start.give_up();
    if let Some(recorder) = recorder.get()
        && let Err(error) = recorder.record_exit(HubExitCause::Signal, Some(name), None)
    {
        record_failed(FileStep::Write, &error);
    }
    backend_log::flush();
    // Restore the default action and deliver the signal again, so the hub
    // ends exactly as it would have without this observer.
    unsafe {
        libc::signal(number, libc::SIG_DFL);
        libc::raise(number);
    }
}
