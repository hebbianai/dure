//! The automatic login against a real `sshd` and a real `ssh-agent`, and what
//! the agent never does: sign for a phone, or follow a connection to a server.
#![cfg(unix)]

use hmux_ssh_transport::{
    GatewayLogin, SshAuthentication, SshExecConfig, SshExecDialer, execute_bounded_over_ssh,
};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "sshd_lab/mod.rs"]
mod sshd_lab;

use sshd_lab::{Lab, keygen};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// A private `ssh-agent` holding one key. Only this handle stops it.
struct TestAgent {
    directory: tempfile::TempDir,
    agent: Child,
}

impl TestAgent {
    fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("agent");
        let agent = Command::new("ssh-agent")
            .args(["-D", "-a"])
            .arg(&socket)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let started = Self { directory, agent };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(Instant::now() < deadline, "ssh-agent never listened");
            std::thread::sleep(Duration::from_millis(20));
        }
        keygen("ed25519", &started.key());
        let added = Command::new("ssh-add")
            .arg(started.key())
            .env("SSH_AUTH_SOCK", &socket)
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(added.success(), "ssh-add failed");
        // SAFETY: this file has one test, and no other thread runs yet.
        unsafe { std::env::set_var("SSH_AUTH_SOCK", &socket) };
        started
    }

    fn key(&self) -> PathBuf {
        self.directory.path().join("agent_key")
    }

    /// `lab` lets in the agent's key and no other.
    fn alone_signs_in_to(&self, lab: &Lab) {
        let public = self.key().with_extension("pub");
        std::fs::copy(public, lab.path("authorized_keys")).unwrap();
    }
}

impl Drop for TestAgent {
    fn drop(&mut self) {
        let _ = self.agent.kill();
        let _ = self.agent.wait();
    }
}

/// The automatic login to `lab`, opened for `login`, holding the lab's client
/// key file as well.
fn automatic(lab: &Lab, login: GatewayLogin, command: &str) -> SshExecConfig {
    let mut config = lab.direct_config();
    config.authentication = SshAuthentication::Automatic {
        agent: true,
        keys: vec![std::fs::read_to_string(lab.path("client_key")).unwrap()],
    };
    let mut config = config.opened_for(login);
    config.command = command.to_string();
    config
}

fn run(config: SshExecConfig) -> Result<String, String> {
    execute_bounded_over_ssh(config, COMMAND_TIMEOUT)
        .map(|output| String::from_utf8(output.stdout).unwrap())
        .map_err(|error| error.code().to_string())
}

/// One test, because `SSH_AUTH_SOCK` belongs to the whole process.
#[test]
fn the_agent_signs_in_for_the_person_only_and_stays_on_this_computer() {
    let agent = TestAgent::start();
    let person = GatewayLogin::Person;

    // The server knows only the key file, which comes after the agent's key.
    let lab = Lab::start_sshd("AllowAgentForwarding yes\n");
    assert_eq!(run(automatic(&lab, person, "printf in")).unwrap(), "in");

    // From here on it knows only the agent's key.
    agent.alone_signs_in_to(&lab);
    assert_eq!(run(automatic(&lab, person, "printf in")).unwrap(), "in");

    // sshd names a forwarded agent to the command it runs.
    let forwarded = "printf '<%s>' \"${SSH_AUTH_SOCK-}\"";
    assert_eq!(run(automatic(&lab, person, forwarded)).unwrap(), "<>");
    let _open = SshExecDialer::open_halves(automatic(
        &lab,
        person,
        &format!("{forwarded} > '{}'; cat", lab.path("seen").display()),
    ))
    .expect("the agent signs in for the person");
    let deadline = Instant::now() + Duration::from_secs(10);
    let seen = || std::fs::read_to_string(lab.path("seen")).unwrap_or_default();
    while seen().is_empty() {
        assert!(Instant::now() < deadline, "the command never ran");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(seen(), "<>");

    // A phone has the key file only, which this server refuses. It does not
    // ride the person's open connection to the same server either.
    let phone = automatic(&lab, GatewayLogin::Phone, "cat");
    let refused = SshExecDialer::open_halves(phone.clone()).err().unwrap();
    assert_eq!(refused.code(), "hmux_ssh_authentication_refused");
    assert_eq!(run(phone).unwrap_err(), "hmux_ssh_authentication_refused");
}
