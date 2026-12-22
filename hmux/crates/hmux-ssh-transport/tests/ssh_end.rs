//! Ending every connection this process holds, and giving one up before it signs in,
//! against a real `sshd`. A file of its own: it ends the connections of the whole
//! process, and its one test runs them in turn.
#![cfg(unix)]

mod sshd_lab;

use hmux_client::transport::TransportInterrupt as _;
use hmux_ssh_transport::{
    SshExecConfig, SshExecDialer, SshTransportHalves, StillWanted, end_connections,
};
use sshd_lab::{Lab, is_running};
use std::io::Read as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A command that says nothing and waits for its input to end. It leaves its process id
/// in `waiting`.
fn waiting(lab: &Lab) -> SshExecConfig {
    let mut config = lab.direct_config();
    config.command = format!("echo $$ > '{}'; exec cat", lab.path("waiting").display());
    config
}

fn logged(lab: &Lab, text: &str) -> usize {
    let log = std::fs::read_to_string(lab.path("sshd.log")).unwrap();
    log.lines().filter(|line| line.contains(text)).count()
}

fn eventually(what: &str, so: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !so() {
        assert!(Instant::now() < until, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_connection_nobody_wants_signs_in_nowhere_and_stays_nowhere() {
    let lab = Lab::start_sshd("LogLevel VERBOSE\n");
    let logins = || logged(&lab, "Accepted publickey");

    // Given up while it was made: no login.
    let mut given_up = waiting(&lab);
    given_up.still_wanted = StillWanted::new(|| false);
    let refused = SshExecDialer::open_halves(given_up.clone()).err().unwrap();
    assert_eq!(refused.code(), "hmux_ssh_not_wanted");
    assert_eq!(logins(), 0);

    // Over a connection that is there, no command starts either.
    let SshTransportHalves {
        mut reader,
        writer,
        interrupt,
    } = SshExecDialer::open_halves(waiting(&lab)).unwrap();
    eventually("one login", || logins() == 1);
    let commands = logged(&lab, "Starting session");
    let refused = SshExecDialer::open_halves(given_up).err().unwrap();
    assert_eq!(refused.code(), "hmux_ssh_not_wanted");
    assert_eq!((logins(), logged(&lab, "Starting session")), (1, commands));

    let pid = || std::fs::read_to_string(lab.path("waiting")).unwrap_or_default();
    eventually("the command runs", || pid().ends_with('\n'));
    let command = pid().trim().to_string();
    assert!(is_running(&command));
    // Ended while a command runs: its reader is let go, and the server sees the
    // connection close.
    let ended = std::thread::spawn(move || {
        let _ = reader.read(&mut [0; 16]);
    });
    end_connections();
    eventually("the reader ends", || ended.is_finished());
    eventually("the server ends the command", || !is_running(&command));
    drop((writer, interrupt));

    // Ended while it is made: it is not kept.
    let meanwhile = AtomicBool::new(true);
    let mut made = waiting(&lab);
    made.still_wanted = StillWanted::new(move || {
        if meanwhile.swap(false, Ordering::SeqCst) {
            end_connections();
        }
        true
    });
    let refused = SshExecDialer::open_halves(made).err().unwrap();
    assert_eq!(refused.code(), "hmux_ssh_not_wanted");

    // Given up while it waits for one that another made: it waits no longer. The other
    // goes on until its own time is over.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut to_silent = waiting(&lab);
    to_silent.endpoint.port = silent.local_addr().unwrap().port();
    std::thread::scope(|scope| {
        let began = Instant::now();
        let other = to_silent.clone();
        let other = scope.spawn(move || {
            SshExecDialer::open_halves_before(other, began + Duration::from_secs(4)).err()
        });
        // The other marks its attempt before it dials, so once it has dialed
        // this one queues behind it.
        silent.set_nonblocking(true).unwrap();
        let _dialed = loop {
            match silent.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(!other.is_finished(), "the other never dialed");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("the silent listener failed: {error}"),
            }
        };
        // Wanted when first asked, given up from the next time on.
        let asked = AtomicBool::new(false);
        to_silent.still_wanted = StillWanted::new(move || !asked.swap(true, Ordering::SeqCst));
        let until = began + Duration::from_secs(20);
        let refused = SshExecDialer::open_halves_before(to_silent, until).err();
        assert_eq!(refused.unwrap().code(), "hmux_ssh_not_wanted");
        assert!(!other.is_finished(), "it waited for the other");
        assert_eq!(other.join().unwrap().unwrap().code(), "hmux_ssh_timed_out");
    });

    // One that is asked for afterwards is made anew.
    let again = SshExecDialer::open_halves(waiting(&lab)).unwrap();
    again.interrupt.interrupt();
}
