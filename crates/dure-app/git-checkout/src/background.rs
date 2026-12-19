//! Background CPU and IO priority for measuring, as the repository's disk
//! reclaimer runs its `du` (`scripts/lib/background-cpu-priority.mjs`), so a
//! size walk yields to builds and to the person at the machine.
//!
//! The priority belongs to a thread that ends with its work; a pooled thread
//! never keeps it, because Linux would not let it be raised again.

/// Runs `work` on its own thread at background priority.
pub(super) fn in_background<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                lower_current_thread();
                work()
            })
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Lowers the calling thread, which must be one this crate started for the
/// work at hand. A refusal leaves it at normal priority.
pub(super) fn lower_current_thread() {
    #[cfg(target_os = "macos")]
    // SAFETY: changes only the calling thread's scheduling class.
    unsafe {
        // Darwin's background band throttles the thread's CPU and its IO.
        libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, libc::PRIO_DARWIN_BG);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: both calls name only the calling thread by its id.
    unsafe {
        const IOPRIO_WHO_PROCESS: libc::c_long = 1;
        const IOPRIO_CLASS_IDLE: libc::c_long = 3;
        const IOPRIO_CLASS_SHIFT: libc::c_long = 13;
        // Not `gettid()`, which glibc has only since 2.30.
        let thread = libc::syscall(libc::SYS_gettid) as libc::pid_t;
        libc::setpriority(libc::PRIO_PROCESS as _, thread as libc::id_t, 19);
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            libc::c_long::from(thread),
            IOPRIO_CLASS_IDLE << IOPRIO_CLASS_SHIFT,
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn work_runs_lowered_and_the_caller_keeps_its_priority() {
        // SAFETY: reads the calling thread's nice value.
        let nice = || unsafe {
            libc::getpriority(
                libc::PRIO_PROCESS as _,
                libc::syscall(libc::SYS_gettid) as _,
            )
        };
        let before = nice();
        assert_eq!(in_background(nice), 19);
        assert_eq!(nice(), before);
    }
}
