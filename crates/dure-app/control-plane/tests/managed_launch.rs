#![cfg(windows)]
//! An agent started with `managed-launch`, as it finds itself on Windows.

use std::process::Command;

use dure_provider_adapter::managed_environment::windows_managed_launch_prefix;

const AGENT: &str = "the_agent_says_what_it_got";
const ASKED: &str = "DURE_TEST_MANAGED_LAUNCH";

/// Not a test of its own: the program the test below starts.
#[test]
fn the_agent_says_what_it_got() {
    if std::env::var_os(ASKED).is_none() {
        return;
    }
    let path = std::env::var("PATH").unwrap();
    println!();
    println!("channel={}", std::env::var("DURE_APP_CHANNEL").unwrap());
    println!("first={}", path.split(';').next().unwrap());
    println!("further={}", path.split(';').count() > 1);
    println!("hmux={:?}", std::env::var_os("HMUX_RUNTIME"));
    for argument in std::env::args().skip(4) {
        println!("argument={argument}");
    }
    std::process::exit(7);
}

#[test]
fn an_agent_gets_its_arguments_unchanged_and_its_exit_code_is_the_launchers() {
    let commands = r"C:\Users\a person\bin";
    let hard = [
        "a & whoami",
        "%PATH%",
        "say \"hi\" ^ | more",
        r"ends with \",
        "ü 漢",
    ];
    let launcher = env!("CARGO_BIN_EXE_dure-control-plane");
    let command = windows_managed_launch_prefix(launcher, "stable", Some(commands));
    let output = Command::new(&command[0])
        .args(&command[1..])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", AGENT, "--nocapture"])
        .args(hard)
        .env(ASKED, "1")
        .env("DURE_APP_CHANNEL", "another")
        .env("HMUX_RUNTIME", "another")
        .output()
        .unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(7), "{said}");
    let mut expected = vec![
        "channel=stable".to_owned(),
        format!("first={commands}"),
        "further=true".into(),
        "hmux=None".into(),
    ];
    expected.extend(hard.map(|argument| format!("argument={argument}")));
    let said: Vec<_> = said.lines().filter(|line| line.contains('=')).collect();
    assert_eq!(said, expected);
}

#[test]
fn an_agent_that_is_not_there_is_named() {
    let launcher = env!("CARGO_BIN_EXE_dure-control-plane");
    let missing = r"C:\no such\claude.exe";
    let output = Command::new(launcher)
        .args(["managed-launch", "stable", "--", missing])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(
        said.contains("the agent did not start") && said.contains(missing),
        "{said}"
    );
}
