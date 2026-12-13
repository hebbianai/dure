//! A process group this backend created for one child, killed when its owner
//! is dropped.

/// The process group a child started with `process_group(0)` leads. It holds
/// no caller-supplied PID or discovered process identity, only the child's
/// own, so dropping it stops what the child left behind too.
pub(crate) struct OwnedProcessGroup(u32);

impl OwnedProcessGroup {
    /// The group of `child`, which must have been started as its leader.
    pub(crate) fn of(child: &tokio::process::Child) -> Option<Self> {
        child.id().map(Self)
    }
}

impl Drop for OwnedProcessGroup {
    fn drop(&mut self) {
        if let Ok(pid) = i32::try_from(self.0) {
            // SAFETY: process_group(0) created this group at spawn, so its ID is
            // the child's own PID. Kill outstanding descendants with it.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}
