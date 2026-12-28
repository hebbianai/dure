//! Owner-only test fixtures. Create private entries from the start so that
//! Windows checks the same access lists it checks on backend records.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
#[cfg(unix)]
pub use std::os::unix::fs::symlink as link_file;
#[cfg(windows)]
pub use std::os::windows::fs::symlink_file as link_file;
use std::path::Path;

pub fn private_root() -> tempfile::TempDir {
    private_tempdir(".tmp")
}

pub fn private_tempdir(prefix: &str) -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    // Keep local socket paths short even on macOS.
    #[cfg(unix)]
    let root = builder.tempdir_in("/tmp").unwrap();
    #[cfg(windows)]
    let mut root = builder.tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    #[cfg(windows)]
    {
        // TempDir can't set an access list. Replace only the fresh empty
        // directory and never let its guard remove a competing creator's.
        fs::remove_dir(root.path()).unwrap();
        root.disable_cleanup(true);
        dure_private_files::create_private_directory(root.path()).unwrap();
        root.disable_cleanup(false);
    }
    root
}

pub fn write_private(path: &Path, contents: impl AsRef<[u8]>) {
    dure_backend_client::test_support::write_owner_file(path, contents.as_ref(), false);
}

pub fn share_directory(path: &Path) {
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    #[cfg(windows)]
    dure_backend_client::test_support::for_everyone(path);
}

pub fn assert_private_directory(path: &Path) {
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o700,
        "{}",
        path.display()
    );
    #[cfg(windows)]
    dure_private_files::assert_owner_directory(path).unwrap();
}

/// SQLite creates this file itself. On Windows it inherits the private
/// folder's access list. On Unix the fixture must set its mode after close.
pub fn private_database(path: &Path) {
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_private_file(path);
}

pub fn assert_private_file(path: &Path) {
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600,
        "{}",
        path.display()
    );
    #[cfg(windows)]
    dure_private_files::assert_owner_regular_file(path).unwrap();
}
