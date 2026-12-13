#![cfg(all(unix, feature = "local-runtime"))]
//! A umask belongs to the whole process, so this binary holds one test.

use hebbian_bounded_process::launch_umask;
use hmux_client::{ManagedCreateRequest, ManagedSessionCreator, PermissionMode};
use std::os::unix::fs::PermissionsExt;

#[test]
fn a_service_with_private_files_creates_hosts_with_the_umask_it_was_started_with() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = directory.path().join("hmux-runtime");
    let observed = directory.path().join("umask");
    std::fs::write(
        &runtime,
        format!(
            "#!/bin/sh\numask > '{}'\ncat >/dev/null\nexit 17\n",
            observed.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();

    // SAFETY: this binary runs no other test.
    unsafe { libc::umask(0o027) };
    launch_umask::keep_own_files_private();

    let request = ManagedCreateRequest::new(
        "create-1",
        "session-1",
        "workspace-1",
        "provider-1",
        PermissionMode::Default,
        "/tmp",
        vec!["/bin/sh".into()],
        24,
        80,
    )
    .unwrap();
    // The runtime only notes its umask, so no session comes back.
    assert!(
        ManagedSessionCreator::new(&runtime)
            .create(request)
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&observed).unwrap().trim(), "0027");
}
