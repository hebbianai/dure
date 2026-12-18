//! SSH config aliases over one private `sshd`, for the commands that follow a
//! backend profile's route (#2232).
//!
//! The server on loopback plays every machine: the jump hosts and the
//! endpoint. Its log counts logins, which is how each test proves the route
//! it claims: a direct alias logs in once, one jump twice, two jumps three
//! times. The command reads the lab's client config as the person's own,
//! through HOME; nothing reads the user's `~/.ssh`.
// Each test file that includes this uses a different part of it.
#![allow(dead_code)]

#[path = "../../../hmux-ssh-transport/tests/sshd_lab/mod.rs"]
pub mod sshd_lab;

use sshd_lab::{Lab, current_username};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

pub struct RouteLab {
    pub lab: Lab,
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
        let home = lab.path("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let local_forward_port = free_port();
        let route_lab = Self {
            local_command_marker: lab.path("local-command-ran"),
            lab,
            home,
            local_forward_port,
        };
        route_lab.write_client_config();
        route_lab
    }

    pub fn host_key_line(&self) -> String {
        std::fs::read_to_string(self.lab.path("host_key.pub"))
            .unwrap()
            .trim()
            .to_string()
    }

    /// Every alias reaches the one server. Jump hosts are known by name
    /// (`HostKeyAlias`): `jump` is trusted in the person's known_hosts, and
    /// `stranger` is not. Each hop's own config asks for an agent, a forward
    /// and a local command, which the route must never honour.
    fn write_client_config(&self) {
        let known_hosts = self.lab.path("known_hosts");
        std::fs::write(
            &known_hosts,
            format!("jump-trust {}\n", self.host_key_line()),
        )
        .unwrap();
        let hop = |alias: &str, trust: &str| {
            format!(
                "Host {alias}\n\
                 HostName 127.0.0.1\n\
                 Port {port}\n\
                 User {user}\n\
                 IdentityFile \"{key}\"\n\
                 IdentitiesOnly yes\n\
                 HostKeyAlias {trust}\n\
                 UserKnownHostsFile \"{known_hosts}\"\n\
                 ForwardAgent yes\n\
                 LocalForward 127.0.0.1:{forward} 127.0.0.1:{port}\n\
                 PermitLocalCommand yes\n\
                 LocalCommand touch \"{marker}\"\n",
                port = self.lab.port,
                user = current_username(),
                key = self.lab.path("client_key").display(),
                known_hosts = known_hosts.display(),
                forward = self.local_forward_port,
                marker = self.local_command_marker.display(),
            )
        };
        let endpoint = |alias: &str, host_name: &str, route: &str| {
            format!(
                "Host {alias}\n HostName {host_name}\n Port {port}\n User {user}\n {route}\n",
                port = self.lab.port,
                user = current_username(),
            )
        };
        let config = [
            hop("jump", "jump-trust"),
            hop("stranger", "stranger-trust"),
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
