#![cfg(all(unix, feature = "local-runtime"))]
//! The recorded values belong to the whole process, so this binary holds one
//! test.

use hebbian_bounded_process::launcher_environment;
use hmux_client::{ManagedCreateRequest, ManagedSessionCreator, PermissionMode};
use std::os::unix::fs::PermissionsExt;

#[test]
fn hosts_are_created_with_the_person_s_environment() {
    let directory = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(directory.path()).unwrap();
    let image_usr = root.join("image/usr");
    let owd = root.join("owd");
    let home = root.join("home");
    for folder in [&image_usr, &owd, &home] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::env::set_current_dir(&image_usr).unwrap();

    let runtime = root.join("hmux-runtime");
    let observed = root.join("environment");
    std::fs::write(
        &runtime,
        format!(
            "#!/bin/sh\n{{ printf 'PROBE_CWD=%s\\n' \"$(pwd -P)\"; env; }} > '{}'\ncat >/dev/null\nexit 17\n",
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
    launcher_environment::record_working_directories(vec![owd.clone(), home.clone()]);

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
    // The runtime only notes its environment and cwd, so no session comes back.
    assert!(
        ManagedSessionCreator::new(&runtime)
            .create(request.clone())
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
    assert!(lines.contains(&format!("PROBE_CWD={}", owd.display()).as_str()));

    // Once OWD is removed, the broker falls back to HOME rather than image/usr.
    std::fs::remove_dir(&owd).unwrap();
    assert!(
        ManagedSessionCreator::new(&runtime)
            .create(request)
            .is_err()
    );
    let fallback = std::fs::read_to_string(&observed).unwrap();
    let fallback_lines = fallback.lines().collect::<Vec<_>>();
    assert!(fallback_lines.contains(&format!("PROBE_CWD={}", home.display()).as_str()));
}
