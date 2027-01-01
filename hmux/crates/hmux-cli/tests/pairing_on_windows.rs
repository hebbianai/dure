//! `hmux pair start` waits for a phone on a port every computer in the network
//! can reach. On Windows it opens none (#1954).
#![cfg(windows)]

use std::net::TcpListener;
use std::process::Command;

#[test]
fn pairing_over_the_network_is_refused_before_a_port_is_opened() {
    // An attempt to open it would report this port as taken instead.
    let taken = TcpListener::bind("0.0.0.0:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let inventory = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(inventory.path(), r#"{"sshHosts":[]}"#).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_hmux"))
        .args(["pair", "start", "--port", &port, "--inventory"])
        .arg(inventory.path())
        .arg("--host-ids")
        .output()
        .unwrap();

    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("isn't available on Windows"), "{said}");
    assert!(output.stdout.is_empty());
}
