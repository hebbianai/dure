//! The real backend, as one process in a home of its own.

#[path = "../support/blocking_stream.rs"]
pub mod blocking_stream;

use blocking_stream::BlockingStream;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fixture_executable::write_fixture_executable;

/// How long the backend has to serve, to host its hub or to end.
const IN_TIME: Duration = Duration::from_secs(30);

/// A debug `dure-control-plane` that this test started. It has a disposable
/// home, hosts the phone hub there, and runs no agent: its Hmux is a script
/// that fails. It ends with this value.
pub struct Backend {
    child: Child,
    root: tempfile::TempDir,
}

impl Backend {
    /// Starts one on a new home. It may register the team's link.
    pub fn start() -> Self {
        // Short, because the backend's socket is below it.
        let root = crate::fixture_files::private_tempdir("dure-team-host-");
        for directory in [home(root.path()), discovery(root.path())] {
            dure_private_files::create_private_directory(&directory).unwrap();
        }
        write_fixture_executable(root.path().join("hmux"), b"#!/bin/sh\nexit 1\n");
        let child = serve(root.path(), None, true);
        let mut backend = Self { child, root };
        backend.hosting();
        // The variable only offers team chat: it is turned on as Settings does.
        backend
            .ask("phone_hub.team_link", json!({ "on": true }))
            .unwrap();
        backend
    }

    /// Ends this backend and starts it again on the same home, without the
    /// team's link.
    pub fn restart_without_team_link(&mut self) {
        let generation = self.descriptor().expect("a descriptor")["generation"]
            .as_str()
            .unwrap()
            .to_owned();
        self.stop();
        self.child = serve(self.root.path(), Some(&generation), false);
        self.hosting();
    }

    /// What the backend answers `operation` of its phone hub.
    pub fn ask(&self, operation: &str, mut body: Value) -> Result<Value, String> {
        body["schemaVersion"] = json!(1);
        let descriptor = self.descriptor().ok_or("no descriptor")?;
        let request = json!({
            "schemaVersion": 1,
            "apiVersion": "dure.backend-transport/v1",
            "kind": "dure.backend.request",
            "requestId": format!("team-host-test-{operation}"),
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
        let socket = descriptor["socketPath"].as_str().unwrap();
        let mut stream = BlockingStream::connect(socket).map_err(|error| error.to_string())?;
        stream
            .write_all(format!("{request}\n").as_bytes())
            .map_err(|error| error.to_string())?;
        let mut answer = String::new();
        stream
            .read_to_string(&mut answer)
            .map_err(|error| error.to_string())?;
        let mut answer: Value =
            serde_json::from_str(&answer).map_err(|error| format!("{error}: {answer}"))?;
        match answer.get_mut("result").map(Value::take) {
            Some(result) if !result.is_null() => Ok(result),
            _ => Err(answer.to_string()),
        }
    }

    /// What this process published, once it has.
    fn descriptor(&self) -> Option<Value> {
        let path = home(self.root.path()).join("backend/control-plane.json");
        let descriptor: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (descriptor["processId"] == self.child.id()).then_some(descriptor)
    }

    /// Waits until this backend hosts its phone hub, a moment after it serves.
    fn hosting(&mut self) {
        let deadline = Instant::now() + IN_TIME;
        loop {
            let answer = self.ask("phone_hub.status", json!({}));
            let Err(not_yet) = answer else { return };
            let ended = self.child.try_wait().unwrap();
            assert!(
                ended.is_none() && Instant::now() < deadline,
                "the backend hosts no phone hub: {not_yet}, ended {ended:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Ends it as the system would. It is this test's own child, not waited for
    /// yet, so its process ID is still its own.
    fn stop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            #[cfg(windows)]
            let _ = self.child.kill();
            #[cfg(unix)]
            // SAFETY: This child has not been reaped, so its PID is still its own.
            unsafe {
                libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM)
            };
            let deadline = Instant::now() + IN_TIME;
            while matches!(self.child.try_wait(), Ok(None)) {
                if Instant::now() >= deadline {
                    let _ = self.child.kill();
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = self.child.wait();
    }

    fn log(&self) -> String {
        fs::read_to_string(log(self.root.path())).unwrap_or_default()
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.stop();
        if std::thread::panicking() {
            eprintln!("the backend said:\n{}", self.log());
        }
    }
}

fn home(root: &Path) -> PathBuf {
    root.join("dure")
}

fn discovery(root: &Path) -> PathBuf {
    root.join("hmux-discovery")
}

fn log(root: &Path) -> PathBuf {
    root.join("backend.log")
}

/// Starts the backend with nothing of this process's environment, so that it
/// reaches no other home, hub or agent.
fn serve(root: &Path, expected_generation: Option<&str>, team_link: bool) -> Child {
    let hmux = root.join("hmux");
    let log = fs::File::options()
        .create(true)
        .append(true)
        .open(log(root))
        .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_dure-control-plane"));
    command
        .args(["serve", "--home"])
        .arg(home(root))
        .arg("--hmux-bin")
        .arg(&hmux)
        .arg("--hmux-runtime-bin")
        .arg(&hmux)
        .arg("--hmux-discovery-root")
        .arg(discovery(root))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("DURE_HOME", home(root))
        .env("HMUX_DISCOVERY_ROOT", discovery(root))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    // On Windows a backend in a job or without a console starts itself once
    // more and leaves. This one is to stay the child that this test started.
    #[cfg(windows)]
    command.env("HMUX_USER_SCOPE_RERUN", "");
    // Windows gives a program without it no network connection.
    #[cfg(windows)]
    command.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
    if let Some(generation) = expected_generation {
        command.args(["--expected-generation", generation]);
    }
    if team_link {
        command.env("DURE_QA_TEAM_LINK", "1");
    }
    command.spawn().unwrap()
}
