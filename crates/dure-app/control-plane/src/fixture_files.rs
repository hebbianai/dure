//! Owner-only test fixtures. Create private entries from the start so that
//! Windows checks the same access lists it checks on backend records.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

pub(crate) fn private_root() -> tempfile::TempDir {
    // Keep local socket paths short even on macOS. Under the supervised
    // real-Hmux runner (scripts/run-hmux-tests.mjs), the temporary folder is
    // inside the guardian's state root, which must hold every fixture it
    // cleans up after (`RealHmux::install` checks it).
    #[cfg(unix)]
    let root = if std::env::var_os("DURE_HMUX_TEST_STATE_ROOT").is_some() {
        tempfile::tempdir().unwrap()
    } else {
        tempfile::tempdir_in("/tmp").unwrap()
    };
    #[cfg(windows)]
    let mut root = tempfile::tempdir().unwrap();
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

pub(crate) fn write_private(path: &Path, contents: impl AsRef<[u8]>) {
    dure_backend_client::test_support::write_owner_file(path, contents.as_ref(), false);
}

pub(crate) fn share_directory(path: &Path) {
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    #[cfg(windows)]
    dure_backend_client::test_support::for_everyone(path);
}

pub(crate) fn assert_private_directory(path: &Path) {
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
