//! Another process of this computer that is held on to while it is checked and
//! ended, so that nothing else can get its ID meanwhile.

pub(crate) use hmux_client::{
    HeldLocalProcess, LocalFileIdentity, exact_local_process_parent as parent_of,
};

pub(crate) use libc::{SIGKILL, SIGTERM};

/// The user this process acts as.
pub(crate) fn user() -> u32 {
    // SAFETY: `geteuid` reads this process's effective user ID and can't fail.
    unsafe { libc::geteuid() }
}
