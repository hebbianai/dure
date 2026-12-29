//! Owner-only test fixtures. Create private entries from the start so that
//! Windows checks the same access lists it checks on backend records.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

pub fn private_root() -> tempfile::TempDir {
    // The runner of the tests on a real Hmux (scripts/run-hmux-tests.mjs) gives
    // them a folder that must hold everything it cleans up after them
    // (`RealHmux::install` checks it).
    let guarded = std::env::var_os("DURE_HMUX_TEST_STATE_ROOT").is_some();
    private_folder("dure-", guarded)
}

pub fn private_tempdir(prefix: &str) -> tempfile::TempDir {
    private_folder(prefix, false)
}

fn private_folder(prefix: &str, guarded: bool) -> tempfile::TempDir {
    // `/tmp` keeps local socket paths short, even on macOS.
    let folder = if guarded || cfg!(windows) {
        std::env::temp_dir()
    } else {
        "/tmp".into()
    };
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        let root = builder.tempdir_in(folder).unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        root
    }
    #[cfg(windows)]
    loop {
        // TempDir can't set an access list. Replace only the fresh empty
        // directory and never let its guard remove a competing creator's.
        let mut root = builder.tempdir_in(&folder).unwrap();
        fs::remove_dir(root.path()).unwrap();
        root.disable_cleanup(true);
        match dure_private_files::create_private_directory(root.path()) {
            Ok(()) => {
                root.disable_cleanup(false);
                return root;
            }
            // Windows keeps a removed name while another program, such as a
            // virus scanner, still has the directory open.
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => panic!("{error}"),
        }
    }
}

pub fn write_private(path: &Path, contents: impl AsRef<[u8]>) {
    dure_backend_client::test_support::write_owner_file(path, contents.as_ref(), false);
}

/// Makes `link` a symbolic link to the file `original`.
pub fn link_file(original: impl AsRef<Path>, link: impl AsRef<Path>) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(original, link);
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(original, link)
}

pub fn share_directory(path: &Path) {
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    #[cfg(windows)]
    dure_backend_client::test_support::for_everyone(path);
}

/// Opens the folder `path` as far as it is refused although its files are each
/// checked too.
pub fn open_too_far(path: &Path) {
    #[cfg(unix)]
    share_directory(path);
    #[cfg(windows)]
    dure_backend_client::test_support::open_too_far(path);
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
