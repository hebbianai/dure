//! What a served hub says is wrong with it, when `dure backend status` asks.

// Shared with the library's tests; this binary only writes scripts.
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
#[path = "support/served_hub.rs"]
mod served_hub;

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;

use serde_json::{Value, json};

fn answer(root: &Path) -> Value {
    let body = json!({ "schemaVersion": 1, "waitsForPrevious": true });
    served_hub::request(root, "backend.release", body)["result"].clone()
}

#[test]
fn a_hub_says_that_its_log_is_off_until_it_can_write_it() {
    let home = served_hub::home("dure-log-off-");
    let root = home.path();
    let backend = root.join("backend");
    fs::DirBuilder::new().mode(0o700).create(&backend).unwrap();
    let logs = backend.join("logs");
    fs::write(&logs, "in the way").unwrap();

    let mut hub = served_hub::start(root, &mut served_hub::serve_command(root));
    let said = answer(root);
    assert_eq!(said["logOff"], true, "{said}");
    assert_eq!(said["openFilesLow"], Value::Null, "{said}");

    // A file that others may read is refused too.
    fs::remove_file(&logs).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&logs).unwrap();
    let log = logs.join("backend.log");
    fs::write(&log, "").unwrap();
    fs::set_permissions(&log, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(answer(root)["logOff"], true);

    // Once nothing is in the way, the log goes on without a restart.
    fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(answer(root)["logOff"], false);
    served_hub::stop(root, &mut hub);
}

#[test]
fn a_hub_says_that_its_open_file_limit_is_too_low_for_the_phones() {
    let home = served_hub::home("dure-files-low-");
    let root = home.path();
    let mut command = served_hub::serve_command(root);
    // SAFETY: setrlimit is safe between fork and exec, and only reads its limit.
    unsafe {
        command.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 256,
                rlim_max: 512,
            };
            match libc::setrlimit(libc::RLIMIT_NOFILE, &limit) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    let mut hub = served_hub::start(root, &mut command);
    let said = answer(root);
    assert_eq!(said["openFilesLow"]["limit"], 512, "{said}");
    assert!(said["openFilesLow"]["needed"].as_u64().unwrap() > 512);
    assert_eq!(said["logOff"], false, "{said}");
    served_hub::stop(root, &mut hub);
}
