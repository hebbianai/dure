//! A private `sshd` on loopback for end-to-end tests through real OpenSSH.
//!
//! Its keys, configuration and log live in a temporary directory; the client
//! side never reads the user's `~/.ssh`. Only this lab's own `Child` handle
//! stops the server: never a pattern kill.
// Each test file that includes this uses a different part of it.
#![allow(dead_code)]

use hmux_ssh_transport::{HostKeyPolicy, SshAuthentication, SshEndpoint, SshExecConfig};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

const START_TIMEOUT: Duration = Duration::from_secs(15);

/// Choosing a port and binding it are two steps; keep them single-file here.
static START_LOCK: Mutex<()> = Mutex::new(());

/// Located like the forced-command lab: the machines `cargo test` runs on put
/// it in different places, and a missing one fails loudly rather than skip.
fn sshd_executable() -> PathBuf {
    const CANDIDATES: &[&str] = &[
        "/usr/sbin/sshd",
        "/usr/local/sbin/sshd",
        "/opt/homebrew/sbin/sshd",
        "/usr/lib/ssh/sshd",
    ];
    CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("no sshd in {CANDIDATES:?}; install openssh-server"))
}

pub fn current_username() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| {
            let output = Command::new("id").arg("-un").output().unwrap();
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        })
}

pub fn keygen(key_type: &str, path: &Path) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", key_type, "-N", "", "-C", "route-lab", "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "ssh-keygen failed for {}", path.display());
}

/// A private `sshd` and the client key it accepts.
pub struct Lab {
    pub directory: tempfile::TempDir,
    pub port: u16,
    /// The only handle that may stop the server: never a pattern kill.
    server: Child,
}

impl Lab {
    /// Starts the server with host keys `host_key` (ed25519) and `host_rsa`,
    /// accepting `client_key`. `overrides` are configuration lines placed
    /// first, where sshd takes the first value it reads for a keyword.
    pub fn start_sshd(overrides: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o700)).unwrap();
        keygen("ed25519", &path.join("host_key"));
        keygen("rsa", &path.join("host_rsa"));
        keygen("ed25519", &path.join("client_key"));
        std::fs::copy(path.join("client_key.pub"), path.join("authorized_keys")).unwrap();
        std::fs::write(
            path.join("sshd_config"),
            format!(
                "{overrides}\
                 ListenAddress 127.0.0.1\n\
                 HostKey {host_key}\n\
                 HostKey {host_rsa}\n\
                 AuthorizedKeysFile {authorized_keys}\n\
                 PasswordAuthentication no\n\
                 KbdInteractiveAuthentication no\n\
                 UsePAM no\n\
                 PubkeyAuthentication yes\n\
                 StrictModes no\n\
                 AllowTcpForwarding yes\n\
                 LogLevel VERBOSE\n",
                host_key = path.join("host_key").display(),
                host_rsa = path.join("host_rsa").display(),
                authorized_keys = path.join("authorized_keys").display(),
            ),
        )
        .unwrap();

        let _guard = START_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let deadline = Instant::now() + START_TIMEOUT;
        let mut failures = Vec::new();
        while Instant::now() < deadline {
            let port = TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let pid_file = path.join(format!("sshd-{port}.pid"));
            // `-D` keeps the listener in the foreground, so `server` owns it.
            let mut server = Command::new(sshd_executable())
                .arg("-D")
                .arg("-f")
                .arg(path.join("sshd_config"))
                .arg("-p")
                .arg(port.to_string())
                .arg("-o")
                .arg(format!("PidFile={}", pid_file.display()))
                .arg("-E")
                .arg(path.join("sshd.log"))
                .spawn()
                .unwrap();
            loop {
                if let Ok(Some(status)) = server.try_wait() {
                    failures.push(format!("port {port}: exited before binding ({status})"));
                    break;
                }
                let published = std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|pid| pid.trim().parse::<u32>().ok());
                if published == Some(server.id()) && TcpStream::connect(("127.0.0.1", port)).is_ok()
                {
                    return Self {
                        directory,
                        port,
                        server,
                    };
                }
                if Instant::now() >= deadline {
                    let _ = server.kill();
                    let _ = server.wait();
                    failures.push(format!("port {port}: no listener before the deadline"));
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
        panic!(
            "could not start sshd: {}; log: {}",
            failures.join(" | "),
            std::fs::read_to_string(path.join("sshd.log")).unwrap_or_default()
        );
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    /// Whether the connection of the first login has closed, as the server saw it.
    pub fn first_login_ended(&self) -> bool {
        let log = std::fs::read_to_string(self.path("sshd.log")).unwrap_or_default();
        let after = |line: &str| line.split(" port ").nth(1).map(str::to_string);
        let port = log
            .lines()
            .find(|line| line.contains("Accepted publickey"))
            .and_then(after)
            .and_then(|rest| rest.split(' ').next().map(str::to_string))
            .expect("a login");
        log.lines()
            .filter(|line| line.contains("Disconnected from") || line.contains("Connection closed"))
            .filter_map(after)
            .any(|rest| rest.split_whitespace().next() == Some(port.as_str()))
    }

    pub fn fingerprint(&self, key: &str) -> String {
        let listed = Command::new("ssh-keygen")
            .arg("-lf")
            .arg(self.path(&format!("{key}.pub")))
            .output()
            .unwrap();
        String::from_utf8(listed.stdout)
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .to_string()
    }

    /// A direct login as this user with the lab's client key, pinned to its
    /// ed25519 host key.
    pub fn direct_config(&self) -> SshExecConfig {
        SshExecConfig::new(
            SshEndpoint {
                host: "127.0.0.1".to_string(),
                port: self.port,
            },
            current_username(),
            SshAuthentication::PrivateKey {
                openssh_pem: std::fs::read_to_string(self.path("client_key")).unwrap(),
                passphrase: None,
            },
            HostKeyPolicy::pinned([self.fingerprint("host_key")]),
        )
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}
