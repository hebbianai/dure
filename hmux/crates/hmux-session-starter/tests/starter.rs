//! The starter as its own process: this test program again, which serves the
//! order as the starter does, for the process that started it.
#![cfg(target_os = "macos")]

use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use hmux_session_starter::desk::{Desk, Report};
use hmux_session_starter::order::{LABEL_PREFIX, Order};

const SERVICE: &str = "HMUX_SESSION_STARTER_TEST_SERVICE";
const DURE: &str = "HMUX_SESSION_STARTER_TEST_DURE";

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

/// Not a test of its own: the starter of the tests below.
#[test]
fn starter() {
    let Ok(service) = std::env::var(SERVICE) else {
        return;
    };
    let dure: u32 = std::env::var(DURE).unwrap().parse().unwrap();
    // A plain child here, not a launchd job, so the self-check is left to the
    // unit tests and the hosted-Mac run; this serves the order itself.
    let _ = hmux_session_starter::serve(&service, |token| token[5] == dure, || true);
}

fn started_starter(desk: &Desk, dure: u32) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "starter", "--nocapture"])
        .env(SERVICE, desk.name())
        .env(DURE, dure.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

/// No launchd job has this name, so the starter's last step finds nothing.
fn label() -> String {
    format!("{LABEL_PREFIX}test-{}", std::process::id())
}

fn shell(script: &str) -> Order {
    Order {
        label: label(),
        folder: "/private/tmp".into(),
        umask: 0o27,
        open_files: 1234,
        program: "/bin/sh".into(),
        arguments: vec!["-c".into(), script.into()],
        environment: vec![("GIVEN".into(), "by Dure".into())],
    }
}

#[test]
fn it_starts_what_the_order_says_and_reports_the_end() {
    let desk = Desk::open().unwrap();
    let mut starter = started_starter(&desk, std::process::id());
    let (input, mut into_input) = UnixStream::pair().unwrap();
    let (mut from_output, output) = UnixStream::pair().unwrap();
    let errors = std::fs::File::open("/dev/null").unwrap();
    let order = shell(
        "read line; echo \"$line|$GIVEN|${HOME-none}|$(pwd)|$(umask)|$(ulimit -n)|$(ps -o pgid= -p $$ | tr -d ' ')\"; exit 73",
    );
    let pid = starter.id();
    let files = [input.as_fd(), output.as_fd(), errors.as_fd()];
    let token = desk
        .give(&order, files, |token| token[5] == pid, soon())
        .unwrap();
    drop((input, output));
    let Report::Started(host) = desk.hear(&token, soon()).unwrap() else {
        panic!("nothing was started");
    };
    // It waits for its input: only then does Dure send what to run.
    into_input.write_all(b"packet\n").unwrap();
    drop(into_input);
    let mut said = String::new();
    from_output.read_to_string(&mut said).unwrap();
    assert_eq!(
        said.trim_end(),
        format!("packet|by Dure|none|/private/tmp|0027|1234|{host}")
    );
    let Report::Ended(status) = desk.hear(&token, soon()).unwrap() else {
        panic!("the end was not reported");
    };
    assert_eq!(status.code(), Some(73));
    starter.wait().unwrap();
}

#[test]
fn it_says_when_nothing_could_be_started() {
    let desk = Desk::open().unwrap();
    let mut starter = started_starter(&desk, std::process::id());
    let null = std::fs::File::open("/dev/null").unwrap();
    let mut order = shell("");
    order.program = "/nowhere/hmux-runtime".into();
    let pid = starter.id();
    let token = desk
        .give(&order, [null.as_fd(); 3], |token| token[5] == pid, soon())
        .unwrap();
    assert_eq!(
        desk.hear(&token, soon()).unwrap(),
        Report::NotStarted(2) // ENOENT
    );
    starter.wait().unwrap();
}

#[test]
fn it_starts_nothing_for_another_program() {
    let desk = Desk::open().unwrap();
    // This starter serves launchd only.
    let mut starter = started_starter(&desk, 1);
    let (mut from_output, output) = UnixStream::pair().unwrap();
    let null = std::fs::File::open("/dev/null").unwrap();
    let pid = starter.id();
    let files = [null.as_fd(), output.as_fd(), null.as_fd()];
    desk.give(
        &shell("echo started"),
        files,
        |token| token[5] == pid,
        soon(),
    )
    .unwrap();
    drop(output);
    starter.wait().unwrap();
    let mut said = String::new();
    from_output.read_to_string(&mut said).unwrap();
    assert_eq!(said, "");
}
