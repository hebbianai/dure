use crate::ControlPlaneError;
use dure_private_files::Entry;
use std::fs::{self, File, OpenOptions};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

pub(crate) fn owner_file(path: &Path) -> Result<File, ControlPlaneError> {
    checked_owner_file(OpenOptions::new().read(true).write(true), path)
}

/// [`owner_file`], opened to append.
pub(crate) fn owner_append_file(path: &Path) -> Result<File, ControlPlaneError> {
    checked_owner_file(OpenOptions::new().read(true).append(true), path)
}

/// Opens or creates the owner-only regular file at `path` with `options`,
/// never through a link.
fn checked_owner_file(options: &mut OpenOptions, path: &Path) -> Result<File, ControlPlaneError> {
    #[cfg(unix)]
    let file = options
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)?;
    #[cfg(windows)]
    let file = made_or_opened(options, path)?;
    let entry = Entry::of(&file)?;
    if !entry.metadata().is_file() {
        return Err(ControlPlaneError::Invalid(
            "backend file must be a regular file",
        ));
    }
    if !entry.owner_only() {
        return Err(ControlPlaneError::Invalid(
            "backend file must be owner-only",
        ));
    }
    Ok(file)
}

/// Opens the file at `path` with `options`, never through a link, and makes it
/// first, private, when nothing is there.
pub(crate) fn made_or_opened(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    use dure_private_files::{create_private_file, open_without_following};
    match create_private_file(path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Entry::kept_at(path)?;
        }
        Err(error) => return Err(error),
    }
    open_without_following(path, options)
}

/// Whether the system runs a file like this as a program. Windows goes by the
/// name it is started with.
pub(crate) fn may_run(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    return metadata.mode() & 0o111 != 0;
    #[cfg(windows)]
    metadata.is_file()
}
