#![cfg(all(unix, feature = "local-runtime"))]
//! The recorded values belong to the whole process, so this binary holds one
//! test.

use hebbian_bounded_process::launcher_environment;
use hmux_client::{ManagedCreateRequest, ManagedSessionCreator, PermissionMode};
use std::os::unix::fs::PermissionsExt;

#[test]
fn hosts_are_created_with_the_person_s_environment() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = directory.path().join("hmux-runtime");
    let observed = directory.path().join("environment");
    std::fs::write(
        &runtime,
        format!(
            "#!/bin/sh\nenv > '{}'\ncat >/dev/null\nexit 17\n",
            observed.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();

    // SAFETY: this binary runs no other test, so no other thread reads the
    // environment.
    unsafe {
        std::env::set_var("DURE_TEST_LAUNCHER_SEARCH_PATH", "/image/lib:/person/lib");
        std::env::set_var("DURE_TEST_LAUNCHER_ONLY", "/image");
    }
    launcher_environment::record(vec![
        (
            "DURE_TEST_LAUNCHER_SEARCH_PATH".into(),
            Some("/person/lib".into()),
        ),
        ("DURE_TEST_LAUNCHER_ONLY".into(), None),
    ]);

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
    // The runtime only notes its environment, so no session comes back.
    assert!(
        ManagedSessionCreator::new(&runtime)
            .create(request)
            .is_err()
    );
    let environment = std::fs::read_to_string(&observed).unwrap();
    let lines = environment.lines().collect::<Vec<_>>();
    assert!(lines.contains(&"DURE_TEST_LAUNCHER_SEARCH_PATH=/person/lib"));
    assert!(
        !lines
            .iter()
            .any(|line| line.starts_with("DURE_TEST_LAUNCHER_ONLY="))
    );
}
