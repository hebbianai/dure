//! What stands in Dure's folder is closed to other accounts at each start on
//! Windows, where another program may let its accounts read the folder itself.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use crate::backend_log::event::{HomeEntry, SystemRefusal as _, home_entry_left_open};

/// Closing one that holds many files takes seconds the first time. The start
/// itself needs neither.
const LARGE: [&str; 2] = ["accounts", "browser"];

/// Folders that Node or a person may otherwise make first, with whatever list
/// Dure's folder hands down. Made here, they hand down their own.
const MADE_BY_OTHERS: [&str; 7] = [
    "accounts",
    "backend-ssh",
    "browser",
    "cache",
    "message-receipts",
    "runtimes",
    "state",
];

/// Closes what the start needs closed, and answers what it couldn't close. A
/// home that the start is about to refuse stays as it is: `None`. So does one
/// that others may change, which is then what is answered.
pub(super) fn prepare(home: &Path) -> Option<Vec<(OsString, io::Error)>> {
    if !home.is_absolute()
        || dure_session_runtime::application_home::ensure_application_home(home).is_err()
    {
        return None;
    }
    Some(match close(home, false) {
        Ok(mut left) => {
            left.extend(make(home));
            left
        }
        Err(error) => vec![(home.into(), error)],
    })
}

/// Makes the ones of these that are missing, and answers which it couldn't.
fn make(home: &Path) -> Vec<(OsString, io::Error)> {
    let made = |name| dure_private_files::create_private_folders(&home.join(name));
    MADE_BY_OTHERS
        .into_iter()
        .filter_map(|name| Some((name.into(), made(name).err()?)))
        .collect()
}

/// Closes what is `large`, or everything else, and answers what stays open.
fn close(home: &Path, large: bool) -> io::Result<Vec<(OsString, io::Error)>> {
    let closed = dure_private_files::close_entries(home, |name| {
        LARGE.iter().any(|known| name == *known) == large
    })?;
    Ok(closed.left)
}

/// Once the log is open: says what [`prepare`] left open, and closes the large
/// ones beside the start.
pub(super) fn record_and_go_on(left: Option<Vec<(OsString, io::Error)>>, home: PathBuf) {
    let Some(left) = left else {
        return;
    };
    record(left);
    let _ = std::thread::Builder::new()
        .name("close-home".into())
        // Where the home itself is the reason, `prepare` has said so.
        .spawn(move || record(close(&home, true).unwrap_or_default()));
}

fn record(left: Vec<(OsString, io::Error)>) {
    for (name, error) in left {
        crate::backend_log::record_once_open(home_entry_left_open(
            HomeEntry::of(&name),
            error.system_code(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_backend_client::test_support::grant_everyone;
    use dure_private_files::Entry;

    fn closed(path: &Path) -> bool {
        Entry::at(path).unwrap().kept_from_others()
    }

    #[test]
    fn a_start_makes_what_is_missing_and_closes_what_is_there() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        dure_private_files::create_private_directory(&home).unwrap();
        grant_everyone(&home, "(OI)(CI)RX");
        let login = home.join("accounts/one/login.json");
        std::fs::create_dir_all(login.parent().unwrap()).unwrap();
        let unknown = home.join("nobody knows it.json");
        for file in [&login, &unknown] {
            std::fs::write(file, "text").unwrap();
            assert!(!closed(file));
        }
        // Moved in from a folder that others may change, it stays theirs to change.
        let shared = root.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        grant_everyone(&shared, "(OI)(CI)M");
        std::fs::write(shared.join("settings"), "text").unwrap();
        let moved = login.with_file_name("settings");
        std::fs::rename(shared.join("settings"), &moved).unwrap();

        assert!(prepare(&home).unwrap().is_empty());
        assert!(closed(&unknown));
        // A large one that was there waits for the pass beside the start.
        assert!(!closed(&login));
        assert!(close(&home, true).unwrap().is_empty());
        assert!(closed(&login));
        assert!(Entry::at(&moved).unwrap().others_may_write());
        for name in MADE_BY_OTHERS {
            assert!(closed(&home.join(name)), "{name}");
        }
    }

    #[test]
    fn a_home_that_others_may_change_stays_as_it_is() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        grant_everyone(&shared, "(OI)(CI)M");
        let file = shared.join("theirs");
        std::fs::write(&file, "text").unwrap();
        // In the profile the start itself doesn't refuse it.
        if let Some(left) = prepare(&shared) {
            assert_eq!(left.len(), 1);
            assert_eq!(left[0].0, shared.as_os_str());
        }
        assert!(!closed(&file));
        assert_eq!(std::fs::read_dir(&shared).unwrap().count(), 1);
        assert!(prepare(Path::new("not absolute")).is_none());
    }
}
