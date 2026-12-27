//! A catalog's own deadline bounds the SSH handshake.
//!
//! The peer is a listening socket that never answers. The kernel completes a
//! client's TCP connect against it without an `accept`, and the client then
//! waits for a server banner that never comes. A client may give up before it
//! connects at all, so nothing here waits for one to arrive unless the test
//! needs to know it did, and then only for a bounded time.

use hmux_ssh_transport::{
    HostKeyPolicy, SshAuthentication, SshEndpoint, SshExecConfig, list_sessions_over_ssh,
    list_sessions_with_facts_over_ssh,
};
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

const CATALOG_BUDGET: Duration = Duration::from_millis(100);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
/// A caller has this long to start and connect before its deadline passes. A
/// busy runner can stall it for longer than a catalog budget.
const SHORTER_CALLER_BUDGET: Duration = Duration::from_secs(1);
/// How long the test waits for a connection, and the waiter's own budget. A
/// passing run never waits this long: each wait ends when the caller connects.
const PATIENCE: Duration = Duration::from_secs(10);

struct SilentPeer {
    listener: TcpListener,
}

impl SilentPeer {
    fn bind() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        Self { listener }
    }

    fn config(&self, user: &str) -> SshExecConfig {
        let mut config = SshExecConfig::new(
            SshEndpoint {
                host: "127.0.0.1".into(),
                port: self.listener.local_addr().unwrap().port(),
            },
            user,
            SshAuthentication::Password("unused-fixture-secret".into()),
            HostKeyPolicy::pinned(["SHA256:unused-fixture-key".into()]),
        );
        config.connect_timeout = HANDSHAKE_TIMEOUT;
        config
    }

    /// The next client's connection, held open without an answer. Fails the
    /// test when none arrives within `patience`.
    fn accept_within(&self, patience: Duration) -> TcpStream {
        let deadline = Instant::now() + patience;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => return stream,
                Err(error) if error.kind() != ErrorKind::WouldBlock => panic!("accept: {error}"),
                Err(_) if Instant::now() >= deadline => {
                    panic!("no client connected within {patience:?}")
                }
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

fn catalog_budget_includes_handshake(facts: bool) {
    let peer = SilentPeer::bind();
    let config = peer.config("catalog-deadline-fixture");
    let started = Instant::now();
    let result = if facts {
        list_sessions_with_facts_over_ssh(config, CATALOG_BUDGET)
    } else {
        list_sessions_over_ssh(config, CATALOG_BUDGET)
    };
    let elapsed = started.elapsed();
    assert_eq!(result.unwrap_err().code(), "hmux_ssh_timed_out");
    assert!(
        elapsed < Duration::from_secs(1),
        "catalog waited {elapsed:?}"
    );
}

#[test]
fn legacy_catalog_budget_includes_handshake() {
    catalog_budget_includes_handshake(false);
}

#[test]
fn facts_catalog_budget_includes_handshake() {
    catalog_budget_includes_handshake(true);
}

#[test]
fn shorter_catalog_deadline_does_not_wait_for_another_callers_handshake() {
    let peer = SilentPeer::bind();
    let config = peer.config("shared-deadline-fixture");
    let other_config = config.clone();
    let other = thread::spawn(move || list_sessions_over_ssh(other_config, HANDSHAKE_TIMEOUT));
    // Once its connection is here, the other caller's handshake is under way.
    let other_connection = peer.accept_within(HANDSHAKE_TIMEOUT);
    let started = Instant::now();
    let result = list_sessions_with_facts_over_ssh(config, CATALOG_BUDGET);
    let elapsed = started.elapsed();
    // Closing it ends the other handshake now instead of at its own deadline.
    drop(other_connection);
    assert!(other.join().unwrap().is_err());
    assert_eq!(result.unwrap_err().code(), "hmux_ssh_timed_out");
    assert!(
        elapsed < Duration::from_secs(1),
        "catalog waited for another caller: {elapsed:?}"
    );
}

/// A handshake that ran out of its own caller's time is not the box's answer:
/// a caller queued behind it with more time makes its own attempt.
#[test]
fn longer_deadline_is_not_failed_by_another_callers_shorter_one() {
    let peer = SilentPeer::bind();
    let short = peer.config("longer-deadline-fixture");
    // The same connection slot: a connect timeout is the channel's own.
    let mut config = short.clone();
    config.connect_timeout = PATIENCE;
    let other = thread::spawn(move || list_sessions_over_ssh(short, SHORTER_CALLER_BUDGET));
    // Once its connection is here, the shorter caller's handshake is under way.
    let _first = peer.accept_within(PATIENCE);
    let waiter = thread::spawn(move || list_sessions_over_ssh(config, PATIENCE));
    // The waiter's own connection, after the shorter handshake gave up.
    // Dropping it ends the waiter's handshake at once.
    let second = peer.accept_within(PATIENCE);
    drop(second);
    assert_eq!(
        other.join().unwrap().unwrap_err().code(),
        "hmux_ssh_timed_out"
    );
    assert!(waiter.join().unwrap().is_err());
}
