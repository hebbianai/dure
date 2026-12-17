//! `hmux ssh-route-stdio` as a backend profile's `ProxyCommand`, end to end
//! through real OpenSSH (#2232).
//!
//! One private `sshd` on loopback plays every machine: the jump hosts and the
//! endpoint. Its log counts logins, which is how each test proves the route
//! it claims: a direct alias logs in once, one jump twice, two jumps three
//! times. The client runs as a profile does: `ssh -F /dev/null` with the
//! profile's options and only its pinned key, and the route command as its
//! `ProxyCommand`, written as the app and the CLI write it (the shared
//! vectors in `dure-backend-client`). The route command reads the lab's
//! client config as the person's own, through HOME; nothing reads the user's
//! `~/.ssh`.
#![cfg(unix)]

#[path = "../../hmux-ssh-transport/tests/sshd_lab/mod.rs"]
mod sshd_lab;

use serde_json::Value;
use sshd_lab::{Lab, current_username};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const HMUX: &str = env!("CARGO_BIN_EXE_hmux");
const CONNECT_TIMEOUT_MS: u64 = 10_000;

fn shared() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/dure-app/backend-client/testdata/ssh-route-proxy-commands.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn profile_options() -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/dure-app/backend-client/testdata/profile-ssh-options.json");
    let options: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    options["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option.as_str().unwrap().to_string())
        .collect()
}

/// `'word'`, as the shared vectors quote one.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

struct RouteLab {
    lab: Lab,
    /// The HOME the route command runs with: its `.ssh/config` stands in for
    /// the person's own.
    home: PathBuf,
    /// A file a hop's `LocalCommand` would create, and a port its
    /// `LocalForward` would listen on, if a hop ran or forwarded anything.
    local_command_marker: PathBuf,
    local_forward_port: u16,
}

impl RouteLab {
    fn start() -> Self {
        let lab = Lab::start_sshd("");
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

    fn host_key_line(&self) -> String {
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
    fn pins(&self, saved_host: &str) -> PathBuf {
        let name = format!("[{saved_host}]:{}", self.lab.port);
        let path = self.lab.path(&format!("pins-{saved_host}"));
        std::fs::write(&path, format!("{name} {}\n", self.host_key_line())).unwrap();
        path
    }

    /// The route command for `alias` and a Host saved at `saved_host`, quoted
    /// as the shared vectors quote it, with its report at `report`.
    fn proxy_command(&self, hmux: &Path, alias: &str, saved_host: &str, report: &Path) -> String {
        format!(
            "{} ssh-route-stdio --alias {} --host {} --port {} --user {} \
             --connect-timeout-ms {CONNECT_TIMEOUT_MS} --report {}",
            quoted(hmux.to_str().unwrap()),
            quoted(alias),
            quoted(saved_host),
            self.lab.port,
            quoted(&current_username()),
            quoted(report.to_str().unwrap()),
        )
        .replace('%', "%%")
    }

    /// `ssh` as a profile runs it, with `proxy_command`, running `command`
    /// on the endpoint.
    fn profile_ssh(&self, saved_host: &str, proxy_command: &str, command: &str) -> Command {
        self.pinned_ssh(&self.pins(saved_host), saved_host, proxy_command, command)
    }

    /// [`Self::profile_ssh`], with the pinned keys in `pins`.
    fn pinned_ssh(
        &self,
        pins: &Path,
        saved_host: &str,
        proxy_command: &str,
        command: &str,
    ) -> Command {
        let mut ssh = Command::new("ssh");
        ssh.args(["-F", "/dev/null", "-T"]);
        for option in profile_options() {
            ssh.args(["-o", &option]);
        }
        ssh.arg("-o")
            .arg(format!("UserKnownHostsFile={}", pins.display()));
        ssh.args(["-o", "IdentitiesOnly=yes"]);
        ssh.arg("-o").arg(format!(
            "IdentityFile={}",
            self.lab.path("client_key").display()
        ));
        ssh.args(["-o", "ConnectTimeout=10"]);
        ssh.arg("-o").arg(format!("ProxyCommand={proxy_command}"));
        ssh.args(["-p", &self.lab.port.to_string(), "-l", &current_username()]);
        ssh.args(["--", saved_host, command]);
        ssh.env("HOME", &self.home)
            .env("SHELL", "/bin/sh")
            .env("TMPDIR", self.temporary());
        ssh
    }

    /// The temporary folder the route command writes its route profile in.
    fn temporary(&self) -> PathBuf {
        let path = self.lab.path("tmp");
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// The route profiles left in [`Self::temporary`].
    fn route_profiles_left(&self) -> Vec<String> {
        std::fs::read_dir(self.temporary())
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.starts_with("hmux-ssh-route-"))
            .collect()
    }

    fn run(&self, alias: &str, saved_host: &str) -> (Output, Option<Value>) {
        let report = self.lab.path(&format!("report-{alias}.json"));
        let proxy = self.proxy_command(Path::new(HMUX), alias, saved_host, &report);
        let output = self
            .profile_ssh(saved_host, &proxy, "printf routed")
            .output()
            .unwrap();
        (output, read_report(&report))
    }

    fn logins(&self) -> usize {
        std::fs::read_to_string(self.lab.path("sshd.log"))
            .unwrap_or_default()
            .matches("Accepted publickey")
            .count()
    }

    fn await_logins(&self, expected: usize) -> usize {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.logins() < expected && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        self.logins()
    }

    /// Whether no hop ran a local command or opened a forward.
    fn hops_forwarded_nothing(&self) -> bool {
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

fn read_report(path: &Path) -> Option<Value> {
    let source = std::fs::read(path).ok()?;
    let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "the report is owner-only");
    Some(serde_json::from_slice(&source).unwrap())
}

fn routed(output: &Output) -> bool {
    output.status.success() && output.stdout == b"routed"
}

/// The processes whose parent is `pid`. Read only, to watch them end.
fn children(pid: u32) -> Vec<i32> {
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
fn gone_by(pid: i32, deadline: Instant) -> bool {
    loop {
        // SAFETY: signal 0 only asks whether the process exists.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// The route command under `ssh`, and the proxy group it started. Read once
/// the connection is up, when the route's `ssh -G` questions are answered and
/// only the proxy is left.
fn route_processes(ssh: &Child) -> (i32, i32) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(&route) = children(ssh.id()).first()
            && let Some(&group) = children(u32::try_from(route).unwrap()).first()
        {
            return (route, group);
        }
        assert!(
            Instant::now() < deadline,
            "the route never started its proxy"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_direct_alias_is_carried_to_its_address() {
    let lab = RouteLab::start();
    let (output, report) = lab.run("direct", "127.0.0.1");
    assert!(routed(&output), "{output:?}");
    assert!(report.is_none());
    assert_eq!(lab.await_logins(1), 1);
}

#[test]
fn a_proxyjump_alias_is_carried_through_every_hop() {
    let lab = RouteLab::start();
    let (output, report) = lab.run("one-jump", "127.0.0.1");
    assert!(routed(&output), "{output:?}");
    assert!(report.is_none());
    assert_eq!(lab.await_logins(2), 2);
    let (output, _) = lab.run("two-jumps", "127.0.0.1");
    assert!(routed(&output), "{output:?}");
    assert_eq!(lab.await_logins(5), 5);
    assert!(lab.hops_forwarded_nothing());
}

#[test]
fn a_proxycommand_alias_runs_the_persons_command() {
    let lab = RouteLab::start();
    let (output, report) = lab.run("commanded", "192.0.2.1");
    assert!(routed(&output), "{output:?}");
    assert!(report.is_none());
    assert_eq!(lab.await_logins(2), 2);
}

#[test]
fn an_untrusted_hop_is_named_before_any_hop_starts_the_second_one_too() {
    let lab = RouteLab::start();
    let (output, report) = lab.run("second-hop-unknown", "127.0.0.1");
    assert!(!output.status.success());
    let report = report.expect("a refusal is reported");
    assert_eq!(report["code"], "hmux_ssh_jump_host_untrusted");
    let message = report["message"].as_str().unwrap();
    assert!(
        message.contains("the jump host stranger-trust"),
        "{message}"
    );
    assert_eq!(lab.logins(), 0);
}

#[test]
fn an_alias_the_config_lost_is_refused_before_anything_is_dialled() {
    let lab = RouteLab::start();
    let (output, report) = lab.run("gone", "127.0.0.1");
    assert!(!output.status.success());
    assert_eq!(report.unwrap()["code"], "hmux_ssh_alias_lost");
    assert_eq!(lab.logins(), 0);
}

#[test]
fn the_pinned_key_still_decides_at_the_end_of_the_route() {
    let lab = RouteLab::start();
    sshd_lab::keygen("ed25519", &lab.lab.path("other_key"));
    let other_key = std::fs::read_to_string(lab.lab.path("other_key.pub")).unwrap();
    let pins = lab.lab.path("other-pins");
    std::fs::write(&pins, format!("[127.0.0.1]:{} {other_key}", lab.lab.port)).unwrap();
    let report = lab.lab.path("report-other-key.json");
    let proxy = lab.proxy_command(Path::new(HMUX), "one-jump", "127.0.0.1", &report);
    let output = lab
        .pinned_ssh(&pins, "127.0.0.1", &proxy, "printf routed")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "a key the profile never pinned was accepted"
    );
    // The jump host was logged in to; the endpoint never was.
    assert_eq!(lab.await_logins(1), 1);
    assert!(
        read_report(&report).is_none(),
        "the route itself was carried"
    );
}

#[test]
fn the_route_ends_with_its_ssh_even_when_ssh_is_killed() {
    let lab = RouteLab::start();
    let report = lab.lab.path("report-killed.json");
    let proxy = lab.proxy_command(Path::new(HMUX), "two-jumps", "127.0.0.1", &report);
    let mut ssh = lab
        .profile_ssh("127.0.0.1", &proxy, "sleep 60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    assert_eq!(lab.await_logins(3), 3);
    let (route, group) = route_processes(&ssh);
    assert!(lab.hops_forwarded_nothing());
    ssh.kill().unwrap();
    ssh.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    assert!(
        gone_by(route, deadline),
        "the route command outlived its ssh"
    );
    assert!(gone_by(-group, deadline), "a hop outlived its ssh");
    assert_eq!(lab.route_profiles_left(), Vec::<String>::new());
}

#[test]
fn the_route_ends_when_its_ssh_is_killed_while_it_is_still_resolved() {
    let lab = RouteLab::start();
    let report = lab.lab.path("report-slow.json");
    let proxy = lab.proxy_command(Path::new(HMUX), "slow", "127.0.0.1", &report);
    let mut ssh = lab
        .profile_ssh("127.0.0.1", &proxy, "sleep 60")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let route = loop {
        if let Some(&route) = children(ssh.id()).first() {
            break route;
        }
        assert!(Instant::now() < deadline, "the route command never started");
        thread::sleep(Duration::from_millis(20));
    };
    // Well inside the four seconds `ssh -G slow` takes.
    thread::sleep(Duration::from_millis(300));
    ssh.kill().unwrap();
    ssh.wait().unwrap();
    assert!(
        gone_by(route, Instant::now() + Duration::from_millis(2_500)),
        "the route command outlived its ssh while resolving"
    );
    assert_eq!(lab.logins(), 0, "no hop was started");
}

#[test]
fn the_route_ends_when_its_ssh_finishes() {
    let lab = RouteLab::start();
    let report = lab.lab.path("report-finished.json");
    let proxy = lab.proxy_command(Path::new(HMUX), "one-jump", "127.0.0.1", &report);
    let mut ssh = lab
        .profile_ssh("127.0.0.1", &proxy, "sleep 3")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    assert_eq!(lab.await_logins(2), 2);
    let (route, group) = route_processes(&ssh);
    assert_eq!(
        lab.route_profiles_left().len(),
        1,
        "the hop reads its route profile"
    );
    assert!(ssh.wait().unwrap().success());
    let deadline = Instant::now() + Duration::from_secs(5);
    assert!(
        gone_by(route, deadline),
        "the route command outlived its ssh"
    );
    assert!(gone_by(-group, deadline), "a hop outlived its ssh");
    assert_eq!(lab.route_profiles_left(), Vec::<String>::new());
}

/// The commands the app and the CLI write run through a real shell and real
/// OpenSSH as written: paths with spaces, quotes, `%`, `$` and non-ASCII
/// characters reach the route command whole.
#[test]
fn the_shared_proxy_commands_run_as_written() {
    let lab = RouteLab::start();
    let root = lab.lab.path("root");
    let mut checked = 0;
    for case in shared()["commands"].as_array().unwrap() {
        let place = |field: &str| {
            PathBuf::from(
                case[field]
                    .as_str()
                    .unwrap()
                    .replace("/{root}", root.to_str().unwrap()),
            )
        };
        let hmux = place("hmux");
        let report = place("report");
        if !hmux.starts_with(&root) || !report.starts_with(&root) {
            continue;
        }
        std::fs::create_dir_all(hmux.parent().unwrap()).unwrap();
        std::fs::copy(HMUX, &hmux).unwrap();
        std::fs::create_dir_all(report.parent().unwrap()).unwrap();
        // The vector's alias and address stand for the lab's own: the
        // command is the vector's, with only those words swapped.
        let written = case["proxyCommand"]
            .as_str()
            .unwrap()
            .replace("/{root}", root.to_str().unwrap());
        assert_eq!(
            written,
            format!(
                "{} ssh-route-stdio --alias {} --host {} --port {} --user {} \
                 --connect-timeout-ms {} --report {}",
                quoted(hmux.to_str().unwrap()),
                quoted(case["alias"].as_str().unwrap()),
                quoted(case["host"].as_str().unwrap()),
                case["port"],
                quoted(case["user"].as_str().unwrap()),
                case["connectTimeoutMs"],
                quoted(report.to_str().unwrap()),
            )
            .replace('%', "%%"),
            "{}",
            case["name"]
        );
        let proxy = lab.proxy_command(&hmux, "one-jump", "127.0.0.1", &report);
        let output = lab
            .profile_ssh("127.0.0.1", &proxy, "printf routed")
            .output()
            .unwrap();
        assert!(routed(&output), "{}: {output:?}", case["name"]);
        // A refusal's report lands at the odd path too.
        let refused = lab.proxy_command(&hmux, "gone", "127.0.0.1", &report);
        let output = lab
            .profile_ssh("127.0.0.1", &refused, "printf routed")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            read_report(&report).unwrap()["code"],
            "hmux_ssh_alias_lost",
            "{}",
            case["name"]
        );
        std::fs::remove_file(&report).unwrap();
        checked += 1;
    }
    assert!(checked >= 2, "the vectors name odd paths to run");
}
