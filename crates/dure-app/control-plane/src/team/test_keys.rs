use dure_private_files::Entry;
use std::ffi::OsStr;
use std::io::ErrorKind;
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
        crate::owner_write_access::account::home,
    );
    if taken {
        crate::backend_log::record(crate::backend_log::event::team_test_keys_on());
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
    let account = match Entry::behind(account_home) {
        Ok(account) => account,
        Err(error) if error.kind() == ErrorKind::NotFound => return truly_missing(account_home),
        Err(_) => return false,
    };
    let mut forbidden = vec![account.id()];
    let default_root = dure_session_runtime::host_command::application_home_under(account_home);
    match Entry::behind(&default_root) {
        Ok(root) => forbidden.push(root.id()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return false,
    }
    let Ok(dure_home) = dunce::canonicalize(dure_home) else {
        return false;
    };
    dure_home
        .ancestors()
        .all(|directory| Entry::behind(directory).is_ok_and(|seen| !forbidden.contains(&seen.id())))
}

/// Whether `path`, which does not resolve, is missing with nothing on its
/// way that could lead somewhere later: its nearest part that is there is a
/// directory, not a link.
fn truly_missing(path: &Path) -> bool {
    for part in path.ancestors() {
        match Entry::at(part) {
            Ok(seen) => return seen.metadata().is_dir() && !seen.is_link(),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    false
}
