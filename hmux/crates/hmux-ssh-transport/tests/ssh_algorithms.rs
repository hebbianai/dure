//! Which servers the client reaches by the algorithms they offer, against a real
//! `sshd` set to offer only those.
#![cfg(unix)]

use hmux_ssh_transport::{HostKeyPolicy, SshExecConfig, SshExecDialer, execute_bounded_over_ssh};
use std::time::Duration;

#[path = "sshd_lab/mod.rs"]
mod sshd_lab;

use sshd_lab::Lab;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

fn run(config: SshExecConfig) -> Result<String, String> {
    execute_bounded_over_ssh(config, COMMAND_TIMEOUT)
        .map(|output| String::from_utf8(output.stdout).unwrap())
        .map_err(|error| error.to_string())
}

/// An RSA key pinned before this client stopped taking SHA-1 proofs is the same
/// key, and still admits the server, which has a newer one to show as well.
#[test]
fn a_pinned_rsa_host_key_still_admits_its_server() {
    let lab = Lab::start_sshd("");
    let mut config = lab.direct_config();
    config.host_key =
        HostKeyPolicy::pinned([lab.fingerprint("host_rsa")]).of_types(["ssh-rsa".to_string()]);
    config.command = "printf in".to_string();
    assert_eq!(run(config).unwrap(), "in");
}

#[test]
fn a_server_with_only_the_nist_key_exchanges_is_reached() {
    let lab = Lab::start_sshd("KexAlgorithms ecdh-sha2-nistp384\n");
    let mut config = lab.direct_config();
    config.command = "printf in".to_string();
    assert_eq!(run(config).unwrap(), "in");
}

#[test]
fn a_server_that_offers_only_old_algorithms_is_told_from_a_broken_network() {
    for (setting, kind, algorithm) in [
        (
            "KexAlgorithms",
            "key exchanges",
            "diffie-hellman-group14-sha1",
        ),
        ("Ciphers", "ciphers", "aes128-cbc"),
        // A cipher that authenticates by itself would need no MAC.
        (
            "Ciphers aes256-ctr\nMACs",
            "message authentication codes",
            "hmac-sha1",
        ),
        ("HostKeyAlgorithms", "host key algorithms", "ssh-rsa"),
    ] {
        let lab = Lab::start_sshd(&format!("{setting} {algorithm}\n"));
        let error = execute_bounded_over_ssh(lab.direct_config(), COMMAND_TIMEOUT).unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_algorithms_unsupported", "{error}");
        assert_eq!(
            error.to_string(),
            format!(
                "the SSH server at 127.0.0.1:{} answered, but offers only {kind} that Dure does \
                 not use: {algorithm}",
                lab.port
            )
        );
    }
}

/// Panes that open together wait for one connection, and learn the same.
#[test]
fn everyone_who_waited_for_a_refused_connection_learns_why() {
    let lab = Lab::start_sshd("KexAlgorithms diffie-hellman-group14-sha1\n");
    let panes = [(); 6].map(|()| {
        let config = lab.direct_config();
        std::thread::spawn(move || SshExecDialer::open_halves(config).err().unwrap().code())
    });
    for pane in panes {
        assert_eq!(pane.join().unwrap(), "hmux_ssh_algorithms_unsupported");
    }
}
