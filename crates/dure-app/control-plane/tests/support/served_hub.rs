//! A hub that its own process serves from a disposable home.

use crate::fixture_files;

#[path = "blocking_stream.rs"]
pub mod blocking_stream;

use blocking_stream::BlockingStream;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::fixture_executable::write_fixture_executable;

/// An owner-only home whose Hmux is a program that always fails.
pub fn home(prefix: &str) -> TempDir {
    let home = fixture_files::private_tempdir(prefix);
    write_fixture_executable(home.path().join("hmux"), b"#!/bin/sh\nexit 1\n");
    // The managed runtime accepts only an owner-only discovery root.
    let discovery = home.path().join("hmux-discovery");
    dure_private_files::create_private_directory(&discovery).unwrap();
    home
}

/// The command that serves `root`, for a test to adjust before [`start`].
/// Its `HOME` is `root` too: the backend checks the Claude login there
/// (#3202), and a test never reads the login of the person running it.
pub fn serve_command(root: &Path) -> Command {
    let hmux = root.join("hmux");
    let mut command = Command::new(env!("CARGO_BIN_EXE_dure-control-plane"));
    command
        .env("HOME", root)
        .env("USERPROFILE", root)
        .args(["serve", "--home"])
        .arg(root)
        .arg("--hmux-bin")
        .arg(&hmux)
        .arg("--hmux-runtime-bin")
        .arg(&hmux)
        .arg("--hmux-discovery-root")
        .arg(root.join("hmux-discovery"))
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    // On Windows a backend in a job or without a console starts itself once
    // more and leaves. This one is to stay the child that the test started.
    #[cfg(windows)]
    command.env("HMUX_USER_SCOPE_RERUN", "");
    command
}

/// Starts the hub and returns once it has published its descriptor.
pub fn start(root: &Path, command: &mut Command) -> Child {
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if descriptor(root).is_some_and(|descriptor| descriptor["processId"] == child.id()) {
            return child;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("hub exited before it was ready: {status}");
        }
        assert!(
            Instant::now() < deadline,
            "hub did not publish its descriptor"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn descriptor(root: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(root.join("backend/control-plane.json")).ok()?).ok()
}

/// Sends one request to the hub that serves `root` and returns its response.
pub fn request(root: &Path, operation: &str, body: Value) -> Value {
    let descriptor = descriptor(root).unwrap();
    let mut stream = BlockingStream::connect(descriptor["socketPath"].as_str().unwrap()).unwrap();
    let request = json!({
        "schemaVersion": 1,
        "apiVersion": "dure.backend-transport/v1",
        "kind": "dure.backend.request",
        "requestId": "served-hub-request",
        "operation": operation,
        "expected": {
            "backendId": descriptor["backendId"],
            "generation": descriptor["generation"],
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": []
        },
        "body": body
    });
    stream.write_all(format!("{request}\n").as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    serde_json::from_str(&response).unwrap()
}

/// Asks the hub that serves `root` to stop and waits until it has.
pub fn stop(root: &Path, child: &mut Child) {
    let body = json!({ "schemaVersion": 2, "mode": "stop" });
    let response = request(root, "backend.shutdown", body);
    assert_eq!(response["result"]["status"], "stopping", "{response}");
    assert!(child.wait().unwrap().success());
}

/// Exercise one workflow on a new home. Stop the hub even if a check fails.
pub fn with_hub(check: impl FnOnce(&Path) + std::panic::UnwindSafe) {
    let home = home("dure-workflow-");
    let root = home.path();
    let mut hub = start(root, &mut serve_command(root));
    let result = std::panic::catch_unwind(|| check(root));
    stop(root, &mut hub);
    if let Err(failure) = result {
        std::panic::resume_unwind(failure);
    }
}
