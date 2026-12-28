//! The automatic login against a real `sshd` and a real `ssh-agent`, and what
//! the agent never does: sign for a phone, or follow a connection to a server.
#![cfg(unix)]

use hmux_ssh_transport::{
    GatewayLogin, SshAuthentication, SshExecConfig, SshExecDialer, end_connections,
    execute_bounded_over_ssh,
};
use russh::keys::PublicKey;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "sshd_lab/mod.rs"]
mod sshd_lab;

use sshd_lab::{Lab, keygen};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// More keys than a server takes offers of (`MaxAuthTries`, 6 by default).
const TOO_MANY_KEYS: usize = 7;

/// A private `ssh-agent`, whose first key is [`TestAgent::key`]. Only this
/// handle stops it.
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
        select_agent(&socket);
        started.add(&started.key());
        started
    }

    /// Makes the key `path` and adds it after the agent's others.
    fn add(&self, path: &Path) {
        keygen("ed25519", path);
        let added = Command::new("ssh-add")
            .arg(path)
            .env("SSH_AUTH_SOCK", self.directory.path().join("agent"))
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(added.success(), "ssh-add failed");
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

fn select_agent(socket: &Path) {
    // SAFETY: this file has one test, and what runs beside it reads the
    // environment only through Rust's own lock.
    unsafe { std::env::set_var("SSH_AUTH_SOCK", socket) };
}

/// An agent at `socket` that lists `key`, and then waits for a person who
/// never comes.
fn unattended_agent(socket: &Path, key: &Path) {
    let key = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    let key = PublicKey::from_openssh(&key).unwrap().to_bytes().unwrap();
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        let mut waiting = Vec::new();
        for client in listener.incoming() {
            let mut client = client.unwrap();
            let mut request = [0; 5];
            client.read_exact(&mut request).unwrap();
            // SSH_AGENT_IDENTITIES_ANSWER: one key, without a comment.
            let mut answer = vec![12, 0, 0, 0, 1];
            answer.extend(u32::try_from(key.len()).unwrap().to_be_bytes());
            answer.extend(&key);
            answer.extend([0; 4]);
            let length = u32::try_from(answer.len()).unwrap().to_be_bytes();
            client.write_all(&length).unwrap();
            client.write_all(&answer).unwrap();
            waiting.push(client);
        }
    });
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

/// Delay the first trip to sshd after the silent agent times out. A local
/// server would otherwise accept the file in just a few milliseconds.
fn slow_file_login(port: u16) -> u16 {
    use std::net::{TcpListener, TcpStream};
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let local = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        let mut server = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut replies = server.try_clone().unwrap();
        let mut receiver = client.try_clone().unwrap();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut replies, &mut receiver);
        });
        let start = Instant::now();
        let mut bytes = [0; 8192];
        while let Ok(n @ 1..) = client.read(&mut bytes) {
            if start.elapsed() >= Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(600));
                if server.write_all(&bytes[..n]).is_ok() {
                    let _ = std::io::copy(&mut client, &mut server);
                }
                break;
            }
            server.write_all(&bytes[..n]).unwrap();
        }
        let _ = server.shutdown(std::net::Shutdown::Write);
    });
    local
}

/// One test, because `SSH_AUTH_SOCK` belongs to the whole process. Where the
/// server is told of other keys, the shared connections are ended first, so
/// that the next command signs in again.
#[test]
fn the_agent_signs_in_for_the_person_only_and_stays_on_this_computer() {
    let agent = TestAgent::start();
    let person = GatewayLogin::Person;

    // The server knows only the key file, which comes after the agent's key.
    let lab = Lab::start_sshd("AllowAgentForwarding yes\n");
    assert_eq!(run(automatic(&lab, person, "printf in")).unwrap(), "in");

    // Also where it hangs up before the agent has offered all it holds.
    let full = Lab::start_sshd("");
    for index in 1..TOO_MANY_KEYS {
        agent.add(&agent.directory.path().join(format!("other_{index}")));
    }
    assert_eq!(run(automatic(&full, person, "printf in")).unwrap(), "in");

    // Nobody it knows: the refusal says that the agent held more.
    std::fs::write(full.path("authorized_keys"), "").unwrap();
    end_connections();
    let stranger = automatic(&full, person, "printf in");
    let error = execute_bounded_over_ssh(stranger, COMMAND_TIMEOUT).unwrap_err();
    assert_eq!(error.code(), "hmux_ssh_authentication_refused");
    assert!(
        error
            .to_string()
            .contains("before it was offered every key"),
        "{error}"
    );

    // From here on it knows only the agent's key.
    agent.alone_signs_in_to(&lab);
    end_connections();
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
    assert_eq!(run(automatic(&lab, person, "printf in")).unwrap(), "in");
    let refused = SshExecDialer::open_halves(phone.clone()).err().unwrap();
    assert_eq!(refused.code(), "hmux_ssh_authentication_refused");
    assert_eq!(run(phone).unwrap_err(), "hmux_ssh_authentication_refused");

    // An agent that waits for a person leaves the key file its turn, and is
    // named where there is none.
    let unattended = agent.directory.path().join("unattended");
    unattended_agent(&unattended, &agent.key());
    select_agent(&unattended);
    let mut known = std::fs::read(lab.path("client_key.pub")).unwrap();
    known.extend(std::fs::read(agent.key().with_extension("pub")).unwrap());
    std::fs::write(lab.path("authorized_keys"), known).unwrap();
    end_connections();
    let within = Duration::from_secs(8);
    let mut config = automatic(&lab, person, "printf in");
    config.connect_timeout = Duration::from_secs(5);
    config.endpoint.port = slow_file_login(lab.port);
    let started = Instant::now();
    let output = execute_bounded_over_ssh(config, within);
    assert_eq!(output.unwrap().stdout, b"in");
    assert!(
        started.elapsed() >= Duration::from_millis(3_500 + 600 - 100),
        "a default key cut the agent's wait short"
    );
    let mut agent_only = automatic(&lab, person, "printf in");
    agent_only.authentication = SshAuthentication::Automatic {
        agent: true,
        keys: Vec::new(),
    };
    let error = execute_bounded_over_ssh(agent_only, within).unwrap_err();
    assert_eq!(error.code(), "hmux_ssh_agent_unavailable");
    assert!(error.to_string().contains("waiting for you"), "{error}");
}
