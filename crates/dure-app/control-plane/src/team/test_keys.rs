//! Whether this host takes a device that keeps its keys in a plain file as
//! one the system binds its keys to (D0 section 7, ruling 12). Such keys
//! exist only in a disposable test root, made by a development build of the
//! app; this host takes them only where it was started for such a test too.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// What the QA runner sets, for the app and for this host alike.
const QA_KEYS_VARIABLE: &str = "DURE_TEAM_QA_KEYS";

/// Whether this process takes test keys while it hosts from `dure_home`:
/// only a development build, started with `DURE_TEAM_QA_KEYS=1`, whose
/// `DURE_HOME` is outside the account's home directory. A release build
/// never does. Decided once, as the host starts, and said then.
pub(crate) fn taken(dure_home: &Path) -> bool {
    let flag = std::env::var_os(QA_KEYS_VARIABLE);
    let taken = takes(
        cfg!(debug_assertions),
        flag.as_deref(),
        dure_home,
        crate::owner_write_access::account_home,
    );
    if taken {
        eprintln!(
            "[team-host] Test keys on: devices with keys in a file count as os_bound here ({QA_KEYS_VARIABLE}=1, development build, DURE_HOME outside the account home)"
        );
    }
    taken
}

/// The rule, with what it reads given. The account database is asked only
/// once the build and the flag allow it, so a host that takes no test keys
/// never waits on a directory service.
fn takes(
    debug: bool,
    flag: Option<&OsStr>,
    dure_home: &Path,
    account_home: impl FnOnce() -> Option<PathBuf>,
) -> bool {
    debug
        && flag == Some(OsStr::new("1"))
        && account_home().is_some_and(|account_home| outside(dure_home, &account_home))
}

/// Whether `dure_home` is neither `account_home`, nor anywhere under it,
/// nor the account's default app root wherever it is mounted. The
/// directories are compared themselves, not their paths: a path can reach
/// them by a link, by letters in another case or by a firmlink. An account
/// home that does not exist holds nothing, unless a link on its way leads
/// nowhere now; any other doubt, about either, is not outside.
fn outside(dure_home: &Path, account_home: &Path) -> bool {
    let account = match std::fs::metadata(account_home) {
        Ok(account) => account,
        Err(error) if error.kind() == ErrorKind::NotFound => return truly_missing(account_home),
        Err(_) => return false,
    };
    let mut forbidden = vec![(account.dev(), account.ino())];
    let default_root = dure_session_runtime::host_command::application_home_under(account_home);
    match std::fs::metadata(&default_root) {
        Ok(root) => forbidden.push((root.dev(), root.ino())),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return false,
    }
    let Ok(dure_home) = std::fs::canonicalize(dure_home) else {
        return false;
    };
    dure_home.ancestors().all(|directory| {
        std::fs::metadata(directory)
            .is_ok_and(|seen| !forbidden.contains(&(seen.dev(), seen.ino())))
    })
}

/// Whether `path`, which does not resolve, is missing with nothing on its
/// way that could lead somewhere later: its nearest part that is there is a
/// directory, not a link.
fn truly_missing(path: &Path) -> bool {
    for part in path.ancestors() {
        match std::fs::symlink_metadata(part) {
            Ok(seen) => return seen.is_dir(),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flag as the QA runner sets it.
    fn on() -> Option<&'static OsStr> {
        Some(OsStr::new("1"))
    }

    /// An account home and a disposable root beside it, as a QA runner
    /// makes them.
    fn roots() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let temporary = tempfile::tempdir().expect("a directory");
        let account = temporary.path().join("account");
        let qa = temporary.path().join("qa/.dure");
        std::fs::create_dir_all(&account).expect("the account home");
        std::fs::create_dir_all(&qa).expect("the test root");
        (temporary, account, qa)
    }

    #[test]
    fn a_development_host_started_for_a_test_outside_the_account_home_takes_them() {
        let (_temporary, account, qa) = roots();
        assert!(takes(true, on(), &qa, || Some(account.clone())));
    }

    #[test]
    fn a_release_host_never_takes_them_even_when_started_for_a_test() {
        let (_temporary, account, qa) = roots();
        assert!(!takes(false, on(), &qa, || Some(account.clone())));
    }

    #[test]
    fn only_the_flag_set_to_1_turns_them_on() {
        let (_temporary, account, qa) = roots();
        for flag in [
            None,
            Some(OsStr::new("")),
            Some(OsStr::new("0")),
            Some(OsStr::new("true")),
        ] {
            assert!(
                !takes(true, flag, &qa, || Some(account.clone())),
                "{flag:?}"
            );
        }
    }

    #[test]
    fn a_home_in_or_under_the_account_home_never_takes_them() {
        let (_temporary, account, _qa) = roots();
        let default = account.join(".dure");
        let deeper = account.join("work/qa/.dure");
        std::fs::create_dir_all(&default).expect("the default home");
        std::fs::create_dir_all(&deeper).expect("a home deeper in");
        for home in [&account, &default, &deeper] {
            assert!(
                !takes(true, on(), home, || Some(account.clone())),
                "{}",
                home.display()
            );
        }
    }

    #[test]
    fn a_link_out_of_the_account_home_does_not_hide_where_it_leads() {
        let (temporary, account, _qa) = roots();
        let inside = account.join(".dure");
        std::fs::create_dir_all(&inside).expect("the default home");
        let link = temporary.path().join("looks-elsewhere");
        std::os::unix::fs::symlink(&inside, &link).expect("a link");
        assert!(!takes(true, on(), &link, || Some(account.clone())));
    }

    #[test]
    fn without_an_account_record_or_a_home_that_exists_nothing_is_taken() {
        let (temporary, account, qa) = roots();
        assert!(!takes(true, on(), &qa, || None));
        let missing = temporary.path().join("not-made");
        assert!(!takes(true, on(), &missing, || Some(account.clone())));
    }

    #[test]
    fn the_account_database_is_asked_only_once_the_build_and_the_flag_allow_it() {
        let (_temporary, _account, qa) = roots();
        let asked = || -> Option<std::path::PathBuf> { panic!("the account database was asked") };
        assert!(!takes(false, on(), &qa, asked));
        assert!(!takes(true, None, &qa, asked));
    }

    #[test]
    fn letters_in_another_case_reach_the_same_home() {
        let (temporary, account, _qa) = roots();
        std::fs::create_dir_all(account.join(".dure")).expect("the default home");
        // Where names ignore case this is the account's default root; where
        // they don't, it is no directory at all. Neither takes test keys.
        let shouted = temporary.path().join("ACCOUNT").join(".dure");
        assert!(!takes(true, on(), &shouted, || Some(account.clone())));
    }

    #[test]
    fn a_link_on_the_way_to_a_missing_account_home_is_doubt() {
        let (temporary, _account, qa) = roots();
        let link = temporary.path().join("home-link");
        std::os::unix::fs::symlink(temporary.path().join("nowhere"), &link).expect("a link");
        assert!(!takes(true, on(), &qa, || Some(link.join("me"))));
        assert!(!takes(true, on(), &qa, || Some(link.clone())));
    }

    #[test]
    fn an_account_home_that_does_not_exist_holds_no_root() {
        let (temporary, _account, qa) = roots();
        let gone = temporary.path().join("gone");
        assert!(takes(true, on(), &qa, || Some(gone.clone())));
    }
}
