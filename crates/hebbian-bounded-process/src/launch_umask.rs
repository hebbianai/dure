//! The umask a service was started with, for what it does for the person.
//!
//! A service that keeps its own files private runs with umask 077. Every child
//! inherits that, so without this module the files an agent or a command
//! writes in the person's folders would be private too. The service records
//! the umask it was started with. A launch that does the person's work puts it
//! back in the child alone, and a folder the service makes for the person gets
//! the mode that umask allows.

use std::fs::{self, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

static LAUNCH_UMASK: OnceLock<libc::mode_t> = OnceLock::new();

/// Makes every file this process creates from now on private to its owner.
/// The umask it had before the first call is the one this module gives back.
pub fn keep_own_files_private() {
    // SAFETY: umask swaps this process's mask and cannot fail.
    let previous = unsafe { libc::umask(0o077) };
    LAUNCH_UMASK.get_or_init(|| previous);
}

/// Has `command` run with the umask this process was started with. A process
/// that never kept its files private launches its programs unchanged.
pub fn restore(command: &mut Command) {
    let Some(&umask) = LAUNCH_UMASK.get() else {
        return;
    };
    // SAFETY: umask is async-signal-safe, and the hook owns a plain integer.
    unsafe {
        command.pre_exec(move || {
            libc::umask(umask);
            Ok(())
        });
    }
}

/// Like [`fs::create_dir`], for a folder that is the person's and not this
/// process's own.
pub fn create_dir(path: &Path) -> io::Result<()> {
    fs::create_dir(path)?;
    let Some(&umask) = LAUNCH_UMASK.get() else {
        return Ok(());
    };
    // Through a handle, so that a link put in the folder's place is refused.
    let folder = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    // The bits above the permissions include a setgid inherited from a folder
    // that is shared with a group.
    let inherited = folder.metadata()?.permissions().mode() & 0o7000;
    #[allow(clippy::useless_conversion, reason = "macOS has a 16-bit mode_t")]
    let allowed = 0o777 & !u32::from(umask);
    folder.set_permissions(Permissions::from_mode(inherited | allowed))
}

/// Like [`fs::create_dir_all`], for folders that are the person's and not this
/// process's own. Folders that exist already stay as they are.
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() || path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        create_dir_all(parent)?;
    }
    match create_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        result => result,
    }
}
