//! The lock the desktop app holds in each of its channels' control folders of
//! a Dure home (`src-tauri/src/app_instance.rs`). The app never removes it,
//! so it also says that the app has used that home. A backend reads it
//! before it gives a full Host's own phone hub a home there (#2247): an app
//! may hold an identity its phones already trust.

use std::io;
use std::path::Path;

/// The lock's file, in a channel's control folder.
pub const APP_INSTANCE_LOCK: &str = "app-instance-v1.lock";

/// Where the control folders of the channels other than stable are, in the
/// home. Stable's is the home itself.
const CHANNELS: &str = "channels";

/// Whether the desktop app has used the Dure home at `root`, on any channel.
///
/// # Errors
/// When the home or its channels can't be read: nothing proves then that no
/// app used it.
pub fn app_has_used(root: &Path) -> io::Result<bool> {
    if exists(&root.join(APP_INSTANCE_LOCK))? {
        return Ok(true);
    }
    let channels = match std::fs::read_dir(root.join(CHANNELS)) {
        Ok(channels) => channels,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    for channel in channels {
        let channel = channel?;
        // A file the system or a person put there is no channel's folder.
        let named = channel
            .file_name()
            .to_str()
            .is_some_and(dure_app::is_app_channel_name_v1);
        if named
            && channel.file_type()?.is_dir()
            && exists(&channel.path().join(APP_INSTANCE_LOCK))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether something is at `path`, a link included.
fn exists(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stable app's lock is in the home itself, every other channel's in
    /// its own folder under `channels`. Nothing else in a home is the app's
    /// mark: the CLI and a backend write other files there.
    #[test]
    fn the_app_has_used_a_home_where_any_channel_holds_its_lock() {
        let root = tempfile::tempdir().unwrap();
        assert!(!app_has_used(root.path()).unwrap());
        std::fs::write(root.path().join("backend-profiles.json"), "{}").unwrap();
        std::fs::create_dir_all(root.path().join(CHANNELS).join("beta")).unwrap();
        std::fs::write(root.path().join(CHANNELS).join(".DS_Store"), "").unwrap();
        assert!(!app_has_used(root.path()).unwrap());

        std::fs::write(
            root.path()
                .join(CHANNELS)
                .join("beta")
                .join(APP_INSTANCE_LOCK),
            "",
        )
        .unwrap();
        assert!(app_has_used(root.path()).unwrap());

        let stable = tempfile::tempdir().unwrap();
        std::fs::write(stable.path().join(APP_INSTANCE_LOCK), "").unwrap();
        assert!(app_has_used(stable.path()).unwrap());
    }

    /// A home whose channels can't be read is not taken for one no app used.
    #[cfg(unix)]
    #[test]
    fn channels_that_cannot_be_read_prove_nothing() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(CHANNELS), "not a folder").unwrap();
        assert!(app_has_used(root.path()).is_err());
        let locked = root.path().join("locked");
        std::fs::create_dir_all(locked.join(CHANNELS)).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let read = app_has_used(&locked);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Root reads any folder, and the VM's tests may run as root.
        if !is_root() {
            assert!(read.is_err(), "{read:?}");
        }
    }

    #[cfg(unix)]
    fn is_root() -> bool {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }
}
