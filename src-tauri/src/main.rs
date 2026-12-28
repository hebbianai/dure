// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
fn keyring_worker(mut args: impl Iterator<Item = std::ffi::OsString>) -> bool {
    args.next().as_deref() == Some(std::ffi::OsStr::new("--dure-keyring")) && args.next().is_none()
}

fn main() {
    #[cfg(target_os = "linux")]
    if keyring_worker(std::env::args_os().skip(1)) {
        agent_ide_lib::team::Keystore::run_keyring_worker();
    }
    agent_ide_lib::run()
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn only_the_single_private_argument_selects_the_keyring_worker() {
    let selects = |args: &[&str]| keyring_worker(args.iter().map(std::ffi::OsString::from));
    assert!(selects(&["--dure-keyring"]));
    assert!(!selects(&[]));
    assert!(!selects(&["--other"]));
    assert!(!selects(&["--dure-keyring", "extra"]));
}
