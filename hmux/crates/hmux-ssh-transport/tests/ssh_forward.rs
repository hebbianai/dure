//! Listing a Host's ports and forwarding one, end to end through real
//! OpenSSH.
//!
//! A private `sshd` on loopback plays the Host, and a small server this test
//! starts plays the dev server on it. Its log counts logins, which is how a
//! test proves that forwarded connections ride one SSH connection.
#![cfg(unix)]

#[path = "sshd_lab/mod.rs"]
mod sshd_lab;

use hmux_ssh_transport::{ForwardDial, ForwardTarget, LocalForward, list_listening_ports_over_ssh};
use sshd_lab::Lab;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(20);

/// Answers every connection with one HTTP response, like a dev server.
fn dev_server(body: &'static str) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || answer(stream, body));
        }
    });
    port
}

fn answer(mut stream: TcpStream, body: &str) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
        }
    }
    let _ = write!(
        stream,
        "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

/// Echoes until the other side closes: a connection that stays open.
fn echo_server() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || {
                let mut reader = stream.try_clone().unwrap();
                let mut writer = stream;
                let _ = std::io::copy(&mut reader, &mut writer);
            });
        }
    });
    port
}

fn get(port: u16) -> String {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    stream.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    stream
        .write_all(b"GET / HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response
}

fn dial(lab: &Lab) -> ForwardDial {
    let config = lab.direct_config();
    Arc::new(move || Ok(config.clone()))
}

fn loopback(port: u16) -> ForwardTarget {
    ForwardTarget {
        host: "127.0.0.1".to_string(),
        port,
    }
}

fn logins(lab: &Lab) -> usize {
    std::fs::read_to_string(lab.path("sshd.log"))
        .unwrap_or_default()
        .matches("Accepted publickey")
        .count()
}

/// The Host's dev server is listed with this process, and a forward from the
/// listing reaches it. The Host is this computer, so its port number is taken
/// here and the forward listens on another.
#[test]
fn a_listed_port_is_reached_through_a_forward() {
    let lab = Lab::start_sshd("");
    let server = dev_server("hello from the host");

    let ports = list_listening_ports_over_ssh(lab.direct_config(), COMMAND_TIMEOUT).unwrap();
    let listed = ports
        .iter()
        .find(|listed| listed.port == server)
        .unwrap_or_else(|| panic!("port {server} is not in {ports:?}"));
    assert_eq!(
        listed.process.as_ref().map(|process| process.pid),
        Some(std::process::id())
    );

    let to = ForwardTarget {
        host: listed.forward_address().to_string(),
        port: server,
    };
    let forward = LocalForward::open(dial(&lab), to, server).unwrap();
    assert_ne!(
        forward.local_port(),
        server,
        "the server holds that number here"
    );
    let response = get(forward.local_port());
    assert!(response.ends_with("hello from the host"), "{response:?}");
    assert_eq!(forward.last_failure(), None);
}

#[test]
fn forwarded_connections_share_one_login() {
    let lab = Lab::start_sshd("");
    let server = dev_server("shared");
    let forward = LocalForward::open(dial(&lab), loopback(server), 0).unwrap();
    for _ in 0..3 {
        assert!(get(forward.local_port()).ends_with("shared"));
    }
    assert_eq!(logins(&lab), 1, "{}", lab.path("sshd.log").display());
}

#[test]
fn a_port_nothing_answers_on_is_reported_and_the_connection_closed() {
    let lab = Lab::start_sshd("");
    let silent = {
        let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        probe.local_addr().unwrap().port()
    };
    let forward = LocalForward::open(dial(&lab), loopback(silent), 0).unwrap();
    assert_eq!(get(forward.local_port()), "");
    let failure = forward.last_failure().expect("the refusal is kept");
    assert_eq!(failure.code, "hmux_ssh_forward_unanswered");

    // The next connection that gets through clears it.
    drop(forward);
    let server = dev_server("back");
    let forward = LocalForward::open(dial(&lab), loopback(server), 0).unwrap();
    assert!(get(forward.local_port()).ends_with("back"));
    assert_eq!(forward.last_failure(), None);
}

#[test]
fn a_server_that_forbids_forwarding_is_reported_as_such() {
    let lab = Lab::start_sshd("AllowTcpForwarding no\n");
    let server = dev_server("never");
    let forward = LocalForward::open(dial(&lab), loopback(server), 0).unwrap();
    assert_eq!(get(forward.local_port()), "");
    let failure = forward.last_failure().expect("the refusal is kept");
    assert_eq!(failure.code, "hmux_ssh_forward_prohibited");
}

#[test]
fn closing_a_forward_closes_its_port_and_ends_its_connections() {
    let lab = Lab::start_sshd("");
    let echo = echo_server();
    let forward = LocalForward::open(dial(&lab), loopback(echo), 0).unwrap();
    let local = forward.local_port();

    let mut open = TcpStream::connect((Ipv4Addr::LOCALHOST, local)).unwrap();
    open.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    open.write_all(b"ping").unwrap();
    let mut echoed = [0u8; 4];
    open.read_exact(&mut echoed).unwrap();
    assert_eq!(&echoed, b"ping");

    drop(forward);
    let started = Instant::now();
    let mut rest = Vec::new();
    let ended = open.read_to_end(&mut rest);
    assert!(
        started.elapsed() < READ_TIMEOUT,
        "the carried connection outlived its forward: {ended:?}"
    );
    let _ = open.shutdown(Shutdown::Both);
    // Another test running beside this one may be given the freed port, so
    // an answer there is fine as long as it isn't the echo server's.
    if let Ok(mut reached) = TcpStream::connect((Ipv4Addr::LOCALHOST, local)) {
        reached.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
        let _ = reached.write_all(b"ping");
        let mut answer = [0u8; 4];
        let read = reached.read_exact(&mut answer);
        assert!(
            read.is_err() || &answer != b"ping",
            "the closed forward still reaches the server"
        );
    }
}
