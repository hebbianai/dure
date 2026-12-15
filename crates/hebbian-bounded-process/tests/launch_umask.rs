#![cfg(unix)]
//! A umask belongs to the whole process, so this binary holds one test.

use hebbian_bounded_process::{CommandSpec, launch_umask, person_launch, run};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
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
    person_launch::restore(&mut command);
    let output = command.output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn mode(path: &Path) -> u32 {
    path.metadata().unwrap().permissions().mode() & 0o7777
}

fn mode_of_new_file(directory: &Path, name: &str) -> u32 {
    let path = directory.join(name);
    std::fs::write(&path, b"own").unwrap();
    mode(&path)
}

fn modes_of_new_folders(directory: &Path, name: &str) -> [u32; 2] {
    let outer = directory.join(name);
    let inner = outer.join("inner");
    launch_umask::create_dir_all(&inner).unwrap();
    [mode(&outer), mode(&inner)]
}

/// Linux hands a folder's setgid bit on to the folders made in it, which keeps
/// a shared project in its group.
#[cfg(target_os = "linux")]
fn assert_shared_group_is_kept(directory: &Path) {
    let shared = directory.join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o2770)).unwrap();
    assert_eq!(modes_of_new_folders(&shared, "folders"), [0o2750, 0o2750]);
}

/// On Linux a default ACL decides the modes of new folders, whatever the umask.
#[cfg(target_os = "linux")]
fn assert_default_acl_is_kept(directory: &Path) {
    const OWNER: u16 = 0x01;
    const OWNING_GROUP: u16 = 0x04;
    const GROUP: u16 = 0x08;
    const MASK: u16 = 0x10;
    const OTHERS: u16 = 0x20;
    const NO_ID: u32 = u32::MAX;
    let shared: &[(u16, u16, u32)] = &[
        (OWNER, 7, NO_ID),
        (OWNING_GROUP, 5, NO_ID),
        (GROUP, 7, 12345),
        (MASK, 7, NO_ID),
        (OTHERS, 5, NO_ID),
    ];
    let closed = &[
        (OWNER, 7, NO_ID),
        (OWNING_GROUP, 0, NO_ID),
        (OTHERS, 0, NO_ID),
    ];
    for (name, acl, expected) in [("shared acl", shared, 0o775), ("closed acl", closed, 0o700)] {
        let parent = directory.join(name);
        std::fs::create_dir(&parent).unwrap();
        // Version 2 of the kernel's ACL format: tag, permissions and id.
        let mut value = 2_u32.to_le_bytes().to_vec();
        for (tag, permissions, id) in acl {
            value.extend(tag.to_le_bytes());
            value.extend(permissions.to_le_bytes());
            value.extend(id.to_le_bytes());
        }
        let handle = std::fs::File::open(&parent).unwrap();
        // SAFETY: the handle is open and the value outlives the call.
        let set = unsafe {
            libc::fsetxattr(
                handle.as_raw_fd(),
                c"system.posix_acl_default".as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        };
        assert_eq!(set, 0, "{}", std::io::Error::last_os_error());
        assert_eq!(modes_of_new_folders(&parent, "folders"), [expected; 2]);
    }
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
    assert_eq!(
        modes_of_new_folders(directory.path(), "folders before"),
        [0o750, 0o750]
    );

    // Asking again must not record the private umask as the launch umask.
    for _ in 0..2 {
        launch_umask::keep_own_files_private();
        assert_eq!(umask_of_bounded_command(), "0027");
        assert_eq!(umask_of_restored_command(), "0027");
    }
    assert_eq!(mode_of_new_file(directory.path(), "after"), 0o600);

    assert_eq!(
        modes_of_new_folders(directory.path(), "folders after"),
        [0o750, 0o750]
    );
    #[cfg(target_os = "linux")]
    {
        assert_shared_group_is_kept(directory.path());
        assert_default_acl_is_kept(directory.path());
    }

    let existing = directory.path().join("existing");
    std::fs::create_dir(&existing).unwrap();
    assert_eq!(mode(&existing), 0o700);
    launch_umask::create_dir_all(&existing).unwrap();
    assert_eq!(mode(&existing), 0o700);
    let taken = launch_umask::create_dir(&existing).unwrap_err();
    assert_eq!(taken.kind(), std::io::ErrorKind::AlreadyExists);
}
