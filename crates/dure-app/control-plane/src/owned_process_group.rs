//! A process group this backend created for one child, killed when its owner
//! is dropped. On Windows a job holds the child and what it starts.

use tokio::process::{Child, Command};

/// The process group a child started with [`Self::lead`] leads. It holds
/// no caller-supplied PID or discovered process identity, only the child's
/// own, so dropping it stops what the child left behind too.
pub(crate) struct OwnedProcessGroup {
    #[cfg(unix)]
    leader: u32,
    /// Its last handle ends every process in it.
    #[cfg(windows)]
    _job: hebbian_bounded_process::windows_job::WindowsJob,
}

impl OwnedProcessGroup {
    /// Has the child of `command` lead a group of its own.
    pub(crate) fn lead(command: &mut Command) -> &mut Command {
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        hebbian_bounded_process::without_console_window(command.as_std_mut());
        command
    }

    /// The group of `child`, which must have been started as its leader.
    #[cfg(unix)]
    pub(crate) fn of(child: &Child) -> Option<Self> {
        child.id().map(|leader| Self { leader })
    }

    /// The group of `child`, which must have just been started. What it starts
    /// before this is not in it.
    #[cfg(windows)]
    pub(crate) fn of(child: &Child) -> Option<Self> {
        let job = hebbian_bounded_process::windows_job::WindowsJob::create(None).ok()?;
        // SAFETY: the child owns its handle and outlives the borrow.
        let process =
            unsafe { std::os::windows::io::BorrowedHandle::borrow_raw(child.raw_handle()?) };
        job.assign(process).ok()?;
        Some(Self { _job: job })
    }
}

#[cfg(unix)]
impl Drop for OwnedProcessGroup {
    fn drop(&mut self) {
        if let Ok(pid) = i32::try_from(self.leader) {
            // SAFETY: process_group(0) created this group at spawn, so its ID is
            // the child's own PID. Kill outstanding descendants with it.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}
