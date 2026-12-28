// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--dure-keyring")) {
        agent_ide_lib::team::Keystore::run_keyring_worker();
    }
    agent_ide_lib::run()
}
