//! Ending every connection this process holds, and giving one up before it signs in,
//! against a real `sshd`. A file of its own: it ends the connections of the whole
//! process, and its one test runs them in turn.
#![cfg(unix)]

mod sshd_lab;

use hmux_client::transport::TransportInterrupt as _;
use hmux_ssh_transport::{
    SshExecConfig, SshExecDialer, SshTransportHalves, StillWanted, end_connections,
};
use sshd_lab::Lab;
use std::io::Read as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// A command that says nothing and waits for its input to end.
fn waiting(lab: &Lab) -> SshExecConfig {
    let mut config = lab.direct_config();
    config.command = "cat".into();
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

    // Ended while a command runs: its reader is let go, and the server sees the
    // connection close.
    let ended = std::thread::spawn(move || {
        let _ = reader.read(&mut [0; 16]);
    });
    end_connections();
    eventually("the reader ends", || ended.is_finished());
    eventually("the server sees it", || {
        logged(&lab, "Disconnected from") + logged(&lab, "Connection closed by") > 0
    });
    drop((writer, interrupt));

    // Ended while it is made: it is not kept.
    let asked = Arc::new(AtomicUsize::new(0));
    let meanwhile = Arc::new(AtomicBool::new(true));
    let mut made = waiting(&lab);
    let (count, once) = (Arc::clone(&asked), Arc::clone(&meanwhile));
    made.still_wanted = StillWanted::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        if once.swap(false, Ordering::SeqCst) {
            end_connections();
        }
        true
    });
    let refused = SshExecDialer::open_halves(made).err().unwrap();
    assert_eq!(refused.code(), "hmux_ssh_not_wanted");
    assert_eq!(asked.load(Ordering::SeqCst), 1);

    // One that is asked for afterwards is made anew.
    let again = SshExecDialer::open_halves(waiting(&lab)).unwrap();
    again.interrupt.interrupt();
}
