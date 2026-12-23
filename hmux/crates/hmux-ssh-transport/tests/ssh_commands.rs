//! Commands on a Host's shared connection, against a real `sshd`: beside its
//! terminals, never in place of one, and gone when they end.
#![cfg(unix)]

use hmux_session_protocol::transport::FrameWriter;
use hmux_ssh_transport::{
    ExecBudget, SshExecConfig, SshExecDialer, SshTransportHalves, execute_bounded_over_ssh,
    execute_bounded_with_input_over_ssh,
};
use std::io::Read;
use std::time::{Duration, Instant};

#[path = "sshd_lab/mod.rs"]
mod sshd_lab;

use sshd_lab::{Lab, is_running};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

fn running(lab: &Lab, command: &str) -> SshExecConfig {
    let mut config = lab.direct_config();
    config.command = command.to_string();
    config
}

fn logins(lab: &Lab) -> usize {
    std::fs::read_to_string(lab.path("sshd.log"))
        .unwrap()
        .matches("Accepted publickey")
        .count()
}

/// A channel that stays open and repeats what it is sent, as a terminal does.
fn terminal(lab: &Lab) -> SshTransportHalves {
    let mut terminal = SshExecDialer::open_halves(running(lab, "cat")).unwrap();
    assert_echoes(&mut terminal);
    terminal
}

fn assert_echoes(terminal: &mut SshTransportHalves) {
    terminal.writer.write_frame(b"still here").unwrap();
    let mut answer = [0; 10];
    terminal.reader.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"still here");
}

#[test]
fn many_commands_one_after_another_leave_no_channel_behind() {
    let lab = Lab::start_sshd("MaxSessions 2\n");
    let mut terminal = terminal(&lab);
    for number in 0..25 {
        let command = format!("printf {number}; printf no >&2; exit 3");
        let output = execute_bounded_over_ssh(running(&lab, &command), COMMAND_TIMEOUT).unwrap();
        assert_eq!(output.stdout, number.to_string().as_bytes());
        assert_eq!(output.stderr, b"no");
        assert_eq!(output.exit_status, 3);
    }
    assert_echoes(&mut terminal);
    assert_eq!(logins(&lab), 1, "each took the one place left");
}

/// Its channel is closed, so one that goes on printing ends of it, and the
/// next takes its place. (sshd counts a silent one until it ends by itself.)
#[test]
fn a_command_out_of_time_is_closed_and_gives_its_place_back() {
    let lab = Lab::start_sshd("MaxSessions 2\n");
    let mut terminal = terminal(&lab);
    let budget = ExecBudget::lasting(Duration::from_millis(500));
    for _ in 0..3 {
        let pid = lab.path("pid");
        let endless = format!(
            "echo $$ > {}; while echo on; do sleep 0.05; done",
            pid.display()
        );
        let error = execute_bounded_with_input_over_ssh(running(&lab, &endless), &[], budget);
        let error = error.unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_timed_out");
        assert!(error.to_string().contains("the remote command"), "{error}");
        let pid = std::fs::read_to_string(pid).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while is_running(pid.trim()) {
            assert!(Instant::now() < deadline, "its channel is still open");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert_echoes(&mut terminal);
    assert_eq!(logins(&lab), 1);
}

#[test]
fn terminals_that_fill_a_connection_stay_when_a_command_or_another_comes() {
    let lab = Lab::start_sshd("MaxSessions 2\n");
    let mut terminals = vec![terminal(&lab), terminal(&lab)];
    assert_eq!(logins(&lab), 1);

    let asked = Instant::now();
    let output = execute_bounded_over_ssh(running(&lab, "printf in"), COMMAND_TIMEOUT).unwrap();
    assert_eq!(output.stdout, b"in");
    assert!(
        asked.elapsed() >= Duration::from_secs(1),
        "it waited for a place before it signed in again"
    );
    assert_eq!(logins(&lab), 2);

    // The next one takes the place there is, and more terminals do too.
    let output = execute_bounded_over_ssh(running(&lab, "printf in"), COMMAND_TIMEOUT).unwrap();
    assert_eq!(output.stdout, b"in");
    terminals.push(terminal(&lab));
    assert_eq!(logins(&lab), 2);
    terminals.push(terminal(&lab));
    terminals.push(terminal(&lab));
    assert_eq!(logins(&lab), 3);
    for terminal in &mut terminals {
        assert_echoes(terminal);
    }
}

#[test]
fn a_command_reads_and_prints_more_than_one_window_at_once() {
    let lab = Lab::start_sshd("");
    let input = vec![b'i'; 8 * 1024 * 1024 + 1];
    let budget = ExecBudget {
        timeout: COMMAND_TIMEOUT,
        output_limit: input.len(),
    };
    let output = execute_bounded_with_input_over_ssh(running(&lab, "cat"), &input, budget).unwrap();
    assert!(
        output.stdout == input,
        "{} bytes came back",
        output.stdout.len()
    );

    let short = ExecBudget {
        output_limit: input.len() - 1,
        ..budget
    };
    let error = execute_bounded_with_input_over_ssh(running(&lab, "cat"), &input, short);
    assert_eq!(error.unwrap_err().code(), "hmux_ssh_output_too_large");

    // One that ends without reading what it is sent has ended all the same.
    let output = execute_bounded_with_input_over_ssh(running(&lab, "exit 4"), &input, budget);
    assert_eq!(output.unwrap().exit_status, 4);
}

#[test]
fn a_command_line_of_a_hundred_thousand_bytes_runs() {
    let lab = Lab::start_sshd("");
    let command = format!(": {}; printf ran", "a".repeat(100_000));
    let output = execute_bounded_over_ssh(running(&lab, &command), COMMAND_TIMEOUT).unwrap();
    assert_eq!(output.stdout, b"ran");
}

#[test]
fn a_command_whose_connection_is_cut_is_not_run_again() {
    let lab = Lab::start_sshd("");
    let count = lab.path("count");
    let command = format!("echo run >> {}; kill -9 $PPID; sleep 5", count.display());
    let error = execute_bounded_over_ssh(running(&lab, &command), COMMAND_TIMEOUT).unwrap_err();
    assert_eq!(error.code(), "hmux_ssh_command_lost", "{error}");
    assert_eq!(std::fs::read_to_string(&count).unwrap(), "run\n");

    let output = execute_bounded_over_ssh(running(&lab, "echo $$"), COMMAND_TIMEOUT).unwrap();
    let pid = String::from_utf8(output.stdout).unwrap();
    assert!(
        !is_running(pid.trim()),
        "the next one connects again and ends"
    );
}

/// `terminal` and the process that serves its connection.
fn terminal_and_server(lab: &Lab) -> (SshTransportHalves, String) {
    let mut terminal = SshExecDialer::open_halves(running(lab, "echo $PPID; exec cat")).unwrap();
    let mut pid = String::new();
    let mut byte = [0];
    while byte != *b"\n" {
        terminal.reader.read_exact(&mut byte).unwrap();
        pid.push(char::from(byte[0]));
    }
    (terminal, pid.trim().to_string())
}

fn signal(name: &str, pid: &str) {
    let sent = std::process::Command::new("kill")
        .args([name, pid])
        .status();
    assert!(sent.unwrap().success());
}

/// A program the server refuses to start keeps no place there.
#[test]
fn a_refused_start_leaves_no_channel_behind() {
    let lab = Lab::start_sshd("MaxSessions 2\n");
    let mut terminal = terminal(&lab);
    for _ in 0..4 {
        let mut config = running(&lab, "no-such-subsystem");
        config.subsystem = true;
        assert!(SshExecDialer::open_halves(config).is_err());
    }
    assert_echoes(&mut terminal);
    assert_eq!(logins(&lab), 1);
}

/// One that a silent connection opens after all is closed again.
#[test]
fn a_channel_opened_too_late_keeps_no_place() {
    let lab = Lab::start_sshd("MaxSessions 2\n");
    let (mut first, server) = terminal_and_server(&lab);
    signal("-STOP", &server);
    let second = SshExecDialer::open_halves(running(&lab, "cat"));
    signal("-CONT", &server);
    let mut second = second.unwrap();
    assert_echoes(&mut first);
    assert_eq!(logins(&lab), 2);
    // The newer connection takes one more, and then the older one does.
    let mut more = [terminal(&lab), terminal(&lab)];
    for open in more.iter_mut().chain([&mut first, &mut second]) {
        assert_echoes(open);
    }
    assert_eq!(logins(&lab), 2);
}

/// A computer that wakes finds its connections silent. A command or a terminal
/// asks one of them, not each in turn, and what runs on them is left alone.
#[test]
fn what_a_silent_connection_does_not_take_gets_a_new_one() {
    for asks_for_a_terminal in [false, true] {
        let lab = Lab::start_sshd("MaxSessions 1\n");
        let mut held = [terminal_and_server(&lab), terminal_and_server(&lab)];
        assert_eq!(logins(&lab), 2);
        for (_, pid) in &held {
            signal("-STOP", pid);
        }
        let asked = Instant::now();
        let answer = if asks_for_a_terminal {
            SshExecDialer::open_halves(running(&lab, "cat")).map(|_| Vec::new())
        } else {
            execute_bounded_over_ssh(running(&lab, "printf in"), COMMAND_TIMEOUT)
                .map(|output| output.stdout)
        };
        let took = asked.elapsed();
        for (_, pid) in &held {
            signal("-CONT", pid);
        }
        let expected: &[u8] = if asks_for_a_terminal { b"" } else { b"in" };
        assert_eq!(answer.unwrap(), expected);
        assert!(took < Duration::from_secs(9), "took {took:?}");
        for (terminal, _) in &mut held {
            assert_echoes(terminal);
        }
    }
}
