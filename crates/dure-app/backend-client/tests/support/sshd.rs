//! A private `sshd` on loopback that plays one machine, for tests that reach
//! a backend through real OpenSSH. It runs as the current user with its own
//! host key, lets in only the keys in the lab's `authorized_keys`, and never
//! runs the account's `~/.ssh/rc` (`PermitUserRC no`). A command still runs
//! through the account's login shell with its own HOME, so that shell's
//! startup files run. Shared by
//! `backend-client/tests/ssh_route.rs` and the control plane's
//! `default_checkpoint` client-link lab.

use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

const START_TIMEOUT: Duration = Duration::from_secs(15);

/// Choosing a port and binding it are two steps; keep them single-file here.
static START_LOCK: Mutex<()> = Mutex::new(());

/// Located like hmux's route lab: a missing one fails loudly rather than skip.
pub fn sshd_executable() -> PathBuf {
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
    let output = Command::new("id").arg("-un").output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

pub fn keygen(path: &Path) {
    keygen_of("ed25519", path);
}

fn keygen_of(key_type: &str, path: &Path) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", key_type, "-N", "", "-C", "sshd-lab", "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "ssh-keygen failed for {}", path.display());
}

/// One machine: a private `sshd` with its own host key.
pub struct Machine {
    pub port: u16,
    /// `<type> <base64>`, as a known-hosts line names it.
    pub host_key: String,
    pub log: PathBuf,
    /// The only handle that may stop the server: never a pattern kill.
    server: Child,
}

impl Machine {
    /// Starts one on loopback. `extra` adds lines to its config, such as a
    /// `ForceCommand` or `AllowTcpForwarding yes`.
    pub fn start(directory: &Path, name: &str, extra: &str) -> Self {
        Self::start_with_key("ed25519", directory, name, extra)
    }

    /// [`Machine::start`], with a host key of `key_type`.
    pub fn start_with_key(key_type: &str, directory: &Path, name: &str, extra: &str) -> Self {
        let host_key = directory.join(format!("{name}_host_key"));
        keygen_of(key_type, &host_key);
        let config = directory.join(format!("{name}_sshd_config"));
        let log = directory.join(format!("{name}_sshd.log"));
        std::fs::write(
            &config,
            format!(
                "ListenAddress 127.0.0.1\n\
                 HostKey {host_key}\n\
                 AuthorizedKeysFile {authorized_keys}\n\
                 PasswordAuthentication no\n\
                 KbdInteractiveAuthentication no\n\
                 UsePAM no\n\
                 PubkeyAuthentication yes\n\
                 StrictModes no\n\
                 PermitUserRC no\n\
                 LogLevel VERBOSE\n\
                 {extra}",
                host_key = host_key.display(),
                authorized_keys = directory.join("authorized_keys").display(),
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
            let pid_file = directory.join(format!("{name}-{port}.pid"));
            let mut server = Command::new(sshd_executable())
                .arg("-D")
                .arg("-f")
                .arg(&config)
                .arg("-p")
                .arg(port.to_string())
                .arg("-o")
                .arg(format!("PidFile={}", pid_file.display()))
                .arg("-E")
                .arg(&log)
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
                    let key = std::fs::read_to_string(host_key.with_extension("pub")).unwrap();
                    let mut words = key.split_whitespace();
                    let host_key = format!("{} {}", words.next().unwrap(), words.next().unwrap());
                    return Self {
                        port,
                        host_key,
                        log,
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
            "could not start sshd {name}: {}; log: {}",
            failures.join(" | "),
            std::fs::read_to_string(&log).unwrap_or_default()
        );
    }

    /// Stops answering, as a machine that hangs does: a new connection is
    /// accepted by the kernel and never gets a word.
    pub fn freeze(&self) {
        let server = libc::pid_t::try_from(self.server.id()).unwrap();
        // SAFETY: the server is this lab's own child and is not reaped yet.
        assert_eq!(unsafe { libc::kill(server, libc::SIGSTOP) }, 0);
    }

    /// The log's `Accepted publickey` lines.
    pub fn logins(&self) -> String {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("Accepted publickey"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        if thread::panicking() {
            eprintln!(
                "sshd {} said:\n{}",
                self.port,
                std::fs::read_to_string(&self.log).unwrap_or_default()
            );
        }
    }
}
