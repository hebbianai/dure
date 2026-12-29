use std::path::Path;

#[cfg(unix)]
/// Whether the program this process started serves `path` for this account
/// alone, or nothing while nobody serves it yet.
pub(super) fn served_by(path: &Path, _program: u32) -> Option<bool> {
    use std::fs;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

    let metadata = fs::symlink_metadata(path).ok()?;
    Some(
        metadata.file_type().is_socket()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.permissions().mode() & 0o077 == 0,
    )
}

#[cfg(windows)]
/// Whether the program this process started serves `path` for this account
/// alone, or nothing while nobody serves it yet. Node can't keep its own pipes
/// to one account, so this does it.
pub(super) fn served_by(path: &Path, program: u32) -> Option<bool> {
    use hmux_local_platform::transport::windows_named_pipe::{is_pipe_busy, keep_to_this_account};
    use std::io;

    match keep_to_this_account(path, program) {
        Ok(()) => Some(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound || is_pipe_busy(&error) => None,
        Err(_) => Some(false),
    }
}
