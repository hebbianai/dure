//! What ends this process from outside, seen before it does.

/// The signals that end this process.
pub(super) struct Ending {
    terminate: Option<tokio::signal::unix::Signal>,
    interrupt: Option<tokio::signal::unix::Signal>,
    hangup: Option<tokio::signal::unix::Signal>,
}

impl Ending {
    /// Observes only signals whose current action ends the process. A signal
    /// the hub inherited as ignored stays ignored.
    pub(super) fn observe() -> Self {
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

    /// The one that came, and its name.
    pub(super) async fn next(&mut self) -> (libc::c_int, &'static str) {
        tokio::select! {
            () = received(&mut self.terminate) => (libc::SIGTERM, "SIGTERM"),
            () = received(&mut self.interrupt) => (libc::SIGINT, "SIGINT"),
            () = received(&mut self.hangup) => (libc::SIGHUP, "SIGHUP"),
        }
    }

    /// Restores the default action and delivers the signal again, so the hub
    /// ends exactly as it would have without this observer.
    pub(super) fn deliver(number: libc::c_int) {
        unsafe {
            libc::signal(number, libc::SIG_DFL);
            libc::raise(number);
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
