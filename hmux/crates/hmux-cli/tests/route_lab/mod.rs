//! SSH config aliases over one private `sshd`, for the commands that follow a
//! backend profile's route (#2232).
//!
//! The server on loopback plays every machine: the jump hosts and the
//! endpoint. Its log counts logins, which is how each test proves the route
//! it claims: a direct alias logs in once, one jump twice, two jumps three
//! times. A jump host can also fail each way one does ([`FAILING`]). The
//! command reads the lab's client config as the person's own, through HOME;
//! nothing reads the user's `~/.ssh`.
// Each test file that includes this uses a different part of it.
#![allow(dead_code)]

#[path = "../../../hmux-ssh-transport/tests/sshd_lab/mod.rs"]
pub mod sshd_lab;

use sshd_lab::{Lab, current_username};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

/// The jump hosts that fail, each in its own way. `first-<name>` reaches the
/// endpoint through that one and then `jump`, `second-<name>` through `jump`
/// first.
pub const FAILING: [&str; 4] = ["closed", "silent", "changed", "locked"];

/// A port nothing listens on: only root could.
const CLOSED_PORT: u16 = 1;

pub struct RouteLab {
    pub lab: Lab,
    /// What `silent` dials: connections are made, and nothing answers them.
    silent: TcpListener,
    /// Where `ssh` puts the sockets of shared connections. Their paths are
    /// short enough for a socket only under `/tmp`.
    sockets: tempfile::TempDir,
    /// The HOME the command runs with: its `.ssh/config` stands in for
    /// the person's own.
    pub home: PathBuf,
    /// A file a hop's `LocalCommand` would create, and a port its
    /// `LocalForward` would listen on, if a hop ran or forwarded anything.
    local_command_marker: PathBuf,
    local_forward_port: u16,
}

impl RouteLab {
    pub fn start() -> Self {
        Self::start_with("")
    }

    /// [`Self::start`], with `overrides` first in the server's configuration.
    pub fn start_with(overrides: &str) -> Self {
        let lab = Lab::start_sshd(overrides);
        sshd_lab::keygen("ed25519", &lab.path("unaccepted_key"));
        let home = lab.path("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let local_forward_port = free_port();
        let route_lab = Self {
            local_command_marker: lab.path("local-command-ran"),
            silent: TcpListener::bind("127.0.0.1:0").unwrap(),
            sockets: tempfile::tempdir_in("/tmp").unwrap(),
            lab,
            home,
            local_forward_port,
        };
        route_lab.write_client_config();
        route_lab
    }

    pub fn host_key_line(&self) -> String {
        self.public_key("host_key")
    }

    fn public_key(&self, name: &str) -> String {
        std::fs::read_to_string(self.lab.path(&format!("{name}.pub")))
            .unwrap()
            .trim()
            .to_string()
    }

    /// Every alias reaches the one server. Jump hosts are known by name
    /// (`HostKeyAlias`): `jump` is trusted in the person's known_hosts, and
    /// `stranger` is not. Each hop's own config asks for an agent, a forward
    /// and a local command, which the route must never honour. Of the hops
    /// that fail, known_hosts holds another key for `changed`, and `locked`
    /// is offered a key its server does not take.
    fn write_client_config(&self) {
        let known_hosts = self.lab.path("known_hosts");
        std::fs::write(
            &known_hosts,
            format!(
                "jump-trust {}\nchanged-trust {}\n",
                self.host_key_line(),
                self.public_key("unaccepted_key")
            ),
        )
        .unwrap();
        let hop_at = |alias: &str, port: u16, trust: &str, key: &str, route: &str| {
            format!(
                "Host {alias}\n\
                 HostName 127.0.0.1\n\
                 Port {port}\n\
                 User {user}\n\
                 IdentityFile \"{key}\"\n\
                 IdentitiesOnly yes\n\
                 HostKeyAlias {trust}\n\
                 {route}\n\
                 UserKnownHostsFile \"{known_hosts}\"\n\
                 ForwardAgent yes\n\
                 LocalForward 127.0.0.1:{forward} 127.0.0.1:{server}\n\
                 PermitLocalCommand yes\n\
                 LocalCommand touch \"{marker}\"\n",
                user = current_username(),
                key = self.lab.path(key).display(),
                known_hosts = known_hosts.display(),
                forward = self.local_forward_port,
                marker = self.local_command_marker.display(),
                // The hop's own server, which a `LocalForward` would expose.
                server = self.lab.port,
            )
        };
        let hop = |alias: &str, trust: &str| hop_at(alias, self.lab.port, trust, "client_key", "");
        let endpoint = |alias: &str, host_name: &str, route: &str| {
            format!(
                "Host {alias}\n HostName {host_name}\n Port {port}\n User {user}\n {route}\n",
                port = self.lab.port,
                user = current_username(),
            )
        };
        let silent_port = self.silent.local_addr().unwrap().port();
        let share = format!("ControlPath \"{}/%C\"", self.sockets.path().display());
        let failing = FAILING.map(|name| {
            let first = format!("ProxyJump {name},jump");
            let second = format!("ProxyJump jump,{name}");
            [
                endpoint(&format!("first-{name}"), "127.0.0.1", &first),
                endpoint(&format!("second-{name}"), "127.0.0.1", &second),
            ]
            .concat()
        });
        let config = [
            hop("jump", "jump-trust"),
            hop("stranger", "stranger-trust"),
            hop_at("closed", CLOSED_PORT, "jump-trust", "client_key", ""),
            hop_at("silent", silent_port, "jump-trust", "client_key", ""),
            hop_at("changed", self.lab.port, "changed-trust", "client_key", ""),
            hop_at("locked", self.lab.port, "jump-trust", "unaccepted_key", ""),
            failing.concat(),
            // Hops their own configuration reaches through another one.
            hop_at(
                "inner",
                self.lab.port,
                "jump-trust",
                "client_key",
                "ProxyJump jump",
            ),
            hop_at(
                "cut-off",
                self.lab.port,
                "jump-trust",
                "client_key",
                "ProxyJump closed",
            ),
            hop_at(
                "behind-stranger",
                self.lab.port,
                "jump-trust",
                "client_key",
                "ProxyJump stranger",
            ),
            hop_at(
                "itself",
                self.lab.port,
                "jump-trust",
                "client_key",
                "ProxyJump itself",
            ),
            endpoint("nested", "127.0.0.1", "ProxyJump inner"),
            endpoint("nested-closed", "127.0.0.1", "ProxyJump cut-off"),
            endpoint("nested-unknown", "127.0.0.1", "ProxyJump behind-stranger"),
            endpoint("looped", "127.0.0.1", "ProxyJump itself"),
            // A hop that rides on a connection the person has open.
            hop_at("shared", self.lab.port, "jump-trust", "client_key", &share),
            // `%C` hashes the jump host the person reaches it through.
            hop_at(
                "shared-inner",
                self.lab.port,
                "jump-trust",
                "client_key",
                &format!("ProxyJump jump\n{share}"),
            ),
            endpoint("nested-shared", "127.0.0.1", "ProxyJump shared-inner"),
            hop_at(
                "commanded-hop",
                self.lab.port,
                "jump-trust",
                "client_key",
                &format!(
                    "ProxyCommand ssh -F \"{}\" -W %h:%p closed",
                    self.home.join(".ssh/config").display()
                ),
            ),
            endpoint("behind-command", "127.0.0.1", "ProxyJump commanded-hop"),
            endpoint("listed-shared", "127.0.0.1", "ProxyJump jump,shared-inner"),
            endpoint("shared-then-silent", "127.0.0.1", "ProxyJump shared,silent"),
            endpoint("shared-then-closed", "127.0.0.1", "ProxyJump shared,closed"),
            endpoint(
                "shared-then-changed",
                "127.0.0.1",
                "ProxyJump shared,changed",
            ),
            endpoint("direct", "127.0.0.1", ""),
            endpoint("one-jump", "127.0.0.1", "ProxyJump jump"),
            endpoint("two-jumps", "127.0.0.1", "ProxyJump jump,jump"),
            endpoint("second-hop-unknown", "127.0.0.1", "ProxyJump jump,stranger"),
            endpoint("slow", "127.0.0.1", "ProxyJump jump"),
            // Unroutable: only the command reaches the server, by ignoring %h.
            endpoint(
                "commanded",
                "192.0.2.1",
                &format!(
                    "ProxyCommand ssh -F \"{config}\" -W 127.0.0.1:%p jump",
                    config = self.home.join(".ssh/config").display()
                ),
            ),
            // Nothing listens where the last hop is asked to go.
            format!(
                "Host server-closed\n HostName 127.0.0.1\n Port {CLOSED_PORT}\n User {}\n \
                 ProxyJump jump,jump\n",
                current_username()
            ),
            // Every question about `slow` takes four seconds to answer.
            "Match originalhost slow exec \"sleep 4\"\n".to_string(),
        ]
        .concat();
        let path = self.home.join(".ssh/config");
        std::fs::write(&path, config).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o600)).unwrap();
    }

    /// The profile's pinned keys: the endpoint's key, filed under the
    /// address the profile was saved with.
    pub fn pins(&self, saved_host: &str) -> PathBuf {
        let name = format!("[{saved_host}]:{}", self.lab.port);
        let path = self.lab.path(&format!("pins-{saved_host}"));
        std::fs::write(&path, format!("{name} {}\n", self.host_key_line())).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o600)).unwrap();
        path
    }

    /// The connection the hop `alias` rides on, opened as the person opens it,
    /// until it is dropped. `shared` and `shared-inner` ride on one.
    pub fn share_a_connection(&self, alias: &str) -> SharedConnection {
        let sockets = self.sockets.path();
        let ssh = Command::new("ssh")
            .arg("-F")
            .arg(self.home.join(".ssh/config"))
            .args(["-o", "ControlMaster=yes", "-o", "PermitLocalCommand=no"])
            .args(["-o", "ClearAllForwardings=yes", "-o", "ForwardAgent=no"])
            .args(["-N", alias])
            .spawn()
            .unwrap();
        let shared = SharedConnection(ssh);
        let deadline = Instant::now() + Duration::from_secs(10);
        while std::fs::read_dir(sockets).unwrap().next().is_none() {
            assert!(Instant::now() < deadline, "no shared connection opened");
            thread::sleep(Duration::from_millis(20));
        }
        shared
    }

    /// The temporary folder the route command writes its route profile in.
    pub fn temporary(&self) -> PathBuf {
        let path = self.lab.path("tmp");
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// The route profiles left in [`Self::temporary`].
    pub fn route_profiles_left(&self) -> Vec<String> {
        std::fs::read_dir(self.temporary())
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.starts_with("hmux-ssh-route-"))
            .collect()
    }

    pub fn logins(&self) -> usize {
        std::fs::read_to_string(self.lab.path("sshd.log"))
            .unwrap_or_default()
            .matches("Accepted publickey")
            .count()
    }

    pub fn await_logins(&self, expected: usize) -> usize {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.logins() < expected && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        self.logins()
    }

    /// Whether no hop ran a local command or opened a forward.
    pub fn hops_forwarded_nothing(&self) -> bool {
        !self.local_command_marker.exists()
            && TcpListener::bind(("127.0.0.1", self.local_forward_port)).is_ok()
    }
}

pub struct SharedConnection(Child);

impl Drop for SharedConnection {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The processes whose parent is `pid`. Read only, to watch them end.
pub fn children(pid: u32) -> Vec<i32> {
    let listed = Command::new("pgrep")
        .args(["-P", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

/// Whether `pid` (or, negative, every process of a group) is gone by
/// `deadline`.
pub fn gone_by(pid: i32, deadline: Instant) -> bool {
    loop {
        // SAFETY: signal 0 only asks whether the process exists. macOS refuses
        // the question (EPERM) for a group whose last processes have ended and
        // are not reaped yet, so only "no such process" is an answer.
        if unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}
