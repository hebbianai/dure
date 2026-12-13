#![cfg(unix)]
//! A umask belongs to the whole process, so this binary holds one test.

use hebbian_bounded_process::{CommandSpec, launch_umask, run};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::Duration;

fn umask_of_bounded_command() -> String {
    let mut command = CommandSpec::new("/bin/sh");
    command.args(["-c", "umask"]);
    let output = run(&command, Duration::from_secs(5), 64).unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn umask_of_restored_command() -> String {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "umask"]);
    launch_umask::restore(&mut command);
    let output = command.output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn mode_of_new_file(directory: &std::path::Path, name: &str) -> u32 {
    let path = directory.join(name);
    std::fs::write(&path, b"own").unwrap();
    path.metadata().unwrap().permissions().mode() & 0o777
}

#[test]
fn launched_programs_keep_the_first_umask_while_own_files_stay_private() {
    let directory = tempfile::tempdir().unwrap();
    // SAFETY: this binary runs no other test.
    unsafe { libc::umask(0o027) };

    // A process that never asked for private files changes nothing.
    assert_eq!(umask_of_bounded_command(), "0027");
    assert_eq!(umask_of_restored_command(), "0027");
    assert_eq!(mode_of_new_file(directory.path(), "before"), 0o640);

    // Asking again must not record the private umask as the launch umask.
    for _ in 0..2 {
        launch_umask::keep_own_files_private();
        assert_eq!(umask_of_bounded_command(), "0027");
        assert_eq!(umask_of_restored_command(), "0027");
    }
    assert_eq!(mode_of_new_file(directory.path(), "after"), 0o600);
}
