//! The hub keeps its own files private, and gives the programs it launches the
//! umask it was started with.

// Shared with the library's tests; this binary only writes scripts.
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
#[path = "support/served_hub.rs"]
mod served_hub;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;

use fixture_executable::write_fixture_executable;
use serde_json::json;

/// A provider whose model list is one model, and which notes its umask.
const PROVIDER: &str = r#"#!/bin/sh
umask > "$HOME/provider-umask"
printf '%s\n' 'fixture/model' '{' '  "id": "model",' '  "providerID": "fixture",' '  "name": "Fixture model"' '}'
"#;

#[test]
fn a_launched_program_gets_the_umask_the_hub_was_started_with() {
    let home = served_hub::home("dure-launch-umask-");
    let root = home.path();
    let programs = root.join("programs");
    fs::create_dir(&programs).unwrap();
    write_fixture_executable(programs.join("opencode"), PROVIDER);

    let mut command = served_hub::serve_command(root);
    command
        .env("HOME", root)
        .env("PATH", format!("{}:/usr/bin:/bin", programs.display()));
    // SAFETY: umask is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::umask(0o027);
            Ok(())
        });
    }
    let mut hub = served_hub::start(root, &mut command);

    let models = served_hub::request(
        root,
        "provider_catalog.read",
        json!({ "schemaVersion": 1, "providerId": "opencode" }),
    );
    assert_eq!(
        models["result"]["models"][0]["value"], "fixture/model",
        "{models}"
    );
    let provider_umask = fs::read_to_string(root.join("provider-umask")).unwrap();
    assert_eq!(provider_umask.trim(), "0027");

    for file in ["control-plane.json", "application-state.sqlite3"] {
        let mode = fs::metadata(root.join("backend").join(file))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{file} is owner-only");
    }
    served_hub::stop(root, &mut hub);
}
