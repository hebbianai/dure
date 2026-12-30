//! The backend's own program sends Ctrl+C on Windows, called as the backend
//! calls it.
#![cfg(windows)]

use std::io::{BufRead as _, BufReader};
use std::os::windows::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::Duration;

use hebbian_bounded_process::console_interrupt::{sends_ctrl_c, spawn_receiving_ctrl_c};

/// Set for this test program when it is the one that receives it.
const RECEIVES: &str = "SEND_CTRL_C_TEST_RECEIVES";
const RECEIVED: i32 = 73;

#[tokio::test]
async fn receives() {
    if std::env::var_os(RECEIVES).is_none() {
        return;
    }
    let mut ctrl_c = tokio::signal::windows::ctrl_c().unwrap();
    println!("\nlistening");
    let came = tokio::time::timeout(Duration::from_secs(20), ctrl_c.recv()).await;
    std::process::exit(if came.is_ok() { RECEIVED } else { 1 });
}

fn send(arguments: &[&str]) -> Option<i32> {
    let mut sender = Command::new(env!("CARGO_BIN_EXE_dure-control-plane"));
    sender
        .arg(dure_control_plane::SEND_CTRL_C)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    sends_ctrl_c(&mut sender).status().unwrap().code()
}

#[test]
fn the_backends_program_sends_ctrl_c() {
    let mut program = Command::new(std::env::current_exe().unwrap());
    program
        .args(["--exact", "receives", "--nocapture"])
        .env(RECEIVES, "1")
        .stdout(Stdio::piped());
    let mut program =
        spawn_receiving_ctrl_c(|flags| program.creation_flags(flags).spawn()).unwrap();
    let mut output = BufReader::new(program.stdout.take().unwrap()).lines();
    assert!(output.any(|line| line.unwrap() == "listening"));
    let process = program.id().to_string();

    assert_eq!(send(&[]), Some(2));
    assert_eq!(send(&[&process, "more"]), Some(2));
    assert_eq!(program.try_wait().unwrap(), None);
    assert_eq!(send(&[&process]), Some(0));
    assert_eq!(program.wait().unwrap().code(), Some(RECEIVED));
    assert_eq!(send(&[&process]), Some(1), "it has ended");
}
