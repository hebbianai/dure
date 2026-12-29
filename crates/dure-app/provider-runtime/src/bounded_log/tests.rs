#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use super::*;

const LOG_FILE: &str = "fixture.log";

/// A backend root as `backend_runtime_root::ensure` leaves it: owner-only.
fn backend_root() -> tempfile::TempDir {
    crate::fixture_files::private_root()
}

fn open(backend_root: &Path) -> Result<BoundedLog, ControlPlaneError> {
    BoundedLog::open(backend_root, LOG_FILE)
}

#[test]
fn a_full_log_moves_to_the_one_previous_file() {
    let root = backend_root();
    let mut log = open(root.path()).unwrap();
    let line = format!("{}\n", "x".repeat(1_000));
    let lines_per_file = MAX_LOG_BYTES as usize / line.len();
    for _ in 0..lines_per_file * 3 {
        log.append(line.as_bytes()).unwrap();
    }
    let size = |path: &Path| fs::metadata(path).unwrap().len();
    assert!(size(log.path()) <= MAX_LOG_BYTES && size(&log.previous_path()) <= MAX_LOG_BYTES);
    assert_eq!(
        fs::read_dir(log.path().parent().unwrap()).unwrap().count(),
        2
    );
}

/// Two backend generations of one home log side by side while one replaces
/// the other. A move by one is followed by the other, so neither moves the
/// other's fresh file over the previous one.
#[test]
fn a_log_moved_by_another_backend_is_followed_not_moved_again() {
    let root = backend_root();
    let (mut old, mut new) = (open(root.path()).unwrap(), open(root.path()).unwrap());
    let line = format!("{}\n", "x".repeat(1_000));
    let lines_per_file = MAX_LOG_BYTES as usize / line.len();
    for _ in 0..lines_per_file {
        old.append(line.as_bytes()).unwrap();
    }
    // The new generation moves the full file away and starts the next.
    new.append(line.as_bytes()).unwrap();
    let previous = fs::read_to_string(new.previous_path()).unwrap();
    // The old one, still holding the moved file, writes to the new file.
    old.append(b"{\"old\":true}\n").unwrap();
    assert_eq!(fs::read_to_string(new.previous_path()).unwrap(), previous);
    let current = fs::read_to_string(new.path()).unwrap();
    assert_eq!(current, format!("{line}{{\"old\":true}}\n"));
}

#[test]
fn the_log_is_the_owners_only_and_refuses_a_wider_file_or_a_link() {
    let root = backend_root();
    let mut log = open(root.path()).unwrap();
    log.append(b"{}\n").unwrap();
    crate::fixture_files::assert_private_directory(log.path().parent().unwrap());
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(log.path()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    #[cfg(windows)]
    dure_private_files::assert_owner_regular_file(log.path()).unwrap();

    // A file someone else may read is not written to.
    let wider = backend_root();
    let directory = ensure_owner_subdirectory(wider.path(), LOGS_DIRECTORY).unwrap();
    crate::fixture_files::write_private(&directory.join(LOG_FILE), b"");
    dure_backend_client::test_support::for_everyone(&directory.join(LOG_FILE));
    assert!(open(wider.path()).unwrap().append(b"{}\n").is_err());

    // Nor is a link in its place.
    #[cfg(unix)]
    {
        let linked = backend_root();
        let directory = ensure_owner_subdirectory(linked.path(), LOGS_DIRECTORY).unwrap();
        let elsewhere = linked.path().join("elsewhere");
        std::os::unix::fs::symlink(&elsewhere, directory.join(LOG_FILE)).unwrap();
        assert!(open(linked.path()).unwrap().append(b"{}\n").is_err());
        assert!(!elsewhere.exists());
    }
}

#[test]
fn a_logs_directory_someone_else_may_read_is_refused() {
    let root = backend_root();
    let directory = root.path().join(LOGS_DIRECTORY);
    fs::create_dir(&directory).unwrap();
    crate::fixture_files::share_directory(&directory);
    assert!(open(root.path()).is_err());

    // Neither is a full log in it moved over the previous one.
    let mut log = BoundedLog::unopened(root.path(), LOG_FILE);
    fs::write(log.path(), vec![b'x'; MAX_LOG_BYTES as usize]).unwrap();
    fs::write(log.previous_path(), "previous").unwrap();
    assert!(log.append(b"{}\n").is_err());
    let previous = fs::read_to_string(log.previous_path()).unwrap();
    assert_eq!(previous, "previous");
}

/// A full disk can take a part of a line, of this backend or of another one
/// on the same home. What is written next is readable again.
#[test]
fn a_line_after_a_failed_one_starts_on_its_own() {
    let root = backend_root();
    let mut log = open(root.path()).unwrap();
    log.append(b"{\"a\":1}\n").unwrap();
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(log.path())
        .unwrap();
    file.write_all(b"{\"b\":").unwrap();
    log.append(b"{\"c\":3}\n").unwrap();
    open(root.path()).unwrap().append(b"{\"d\":4}\n").unwrap();
    assert_eq!(
        fs::read_to_string(log.path()).unwrap(),
        "{\"a\":1}\n{\"b\":\n{\"c\":3}\n{\"d\":4}\n"
    );
}
