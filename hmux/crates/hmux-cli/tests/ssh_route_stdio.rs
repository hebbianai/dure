//! `hmux ssh-route-stdio` as a backend profile's `ProxyCommand`, end to end
//! through real OpenSSH (#2232).
//!
//! The client runs as a profile does: `ssh -F /dev/null` with the profile's
//! options and only its pinned key, and the route command as its
//! `ProxyCommand`, written as the app and the CLI write it (the shared
//! vectors in `dure-backend-client`).
#![cfg(unix)]

mod route_lab;

// The control plane's tests write their fixtures the same way.
#[path = "../../../../crates/dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;

use fixture_executable::copy_fixture_executable;
use route_lab::sshd_lab::{self, current_username};
use route_lab::{RouteLab, children, gone_by};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const HMUX: &str = env!("CARGO_BIN_EXE_hmux");
const CONNECT_TIMEOUT_MS: u64 = 10_000;
/// For a hop that never answers: long enough for a slow machine to resolve the
/// route and log in to the hop before it, and still wait for this one fairly.
const SILENT_TIMEOUT_MS: u64 = 6_000;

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

/// The route command run as OpenSSH runs it.
impl RouteLab {
    /// The route command for `alias` and a Host saved at `saved_host`, quoted
    /// as the shared vectors quote it, with its report at `report`.
    fn proxy_command(&self, hmux: &Path, alias: &str, saved_host: &str, report: &Path) -> String {
        self.proxy_command_within(CONNECT_TIMEOUT_MS, hmux, alias, saved_host, report)
    }

    fn proxy_command_within(
        &self,
        connect_timeout_ms: u64,
        hmux: &Path,
        alias: &str,
        saved_host: &str,
        report: &Path,
    ) -> String {
        format!(
            "{} ssh-route-stdio --alias {} --host {} --port {} --user {} \
             --connect-timeout-ms {connect_timeout_ms} --report {}",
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

    fn run(&self, alias: &str, saved_host: &str) -> (Output, Option<Value>) {
        self.run_within(CONNECT_TIMEOUT_MS, alias, saved_host)
    }

    fn run_within(
        &self,
        connect_timeout_ms: u64,
        alias: &str,
        saved_host: &str,
    ) -> (Output, Option<Value>) {
        let report = self.lab.path(&format!("report-{alias}.json"));
        let hmux = Path::new(HMUX);
        let proxy = self.proxy_command_within(connect_timeout_ms, hmux, alias, saved_host, &report);
        let output = self
            .profile_ssh(saved_host, &proxy, "printf routed")
            .output()
            .unwrap();
        (output, read_report(&report))
    }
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
        message.contains("the jump host stranger has no enrolled known_hosts key"),
        "{message}"
    );
    assert_eq!(
        report["jumpHost"],
        json!({ "name": "stranger", "failure": "untrusted" })
    );
    assert_eq!(lab.logins(), 0);
}

/// The route of `alias` stops at `jump_host`, told in the report by its name
/// in the person's configuration and by why, and nothing else of the logs.
fn stops_at(lab: &RouteLab, alias: &str, jump_host: &str, failure: &str, message: &str) {
    let (output, report) = lab.run_within(SILENT_TIMEOUT_MS, alias, "127.0.0.1");
    assert!(!output.status.success(), "{alias}");
    let report = report.unwrap_or_else(|| panic!("{alias}: nothing was reported: {output:?}"));
    assert_eq!(
        report,
        json!({
            "schemaVersion": 1,
            "code": "hmux_ssh_jump_host_failed",
            "message": message,
            "jumpHost": { "name": jump_host, "failure": failure },
        }),
        "{alias}"
    );
    assert_eq!(lab.route_profiles_left(), Vec::<String>::new(), "{alias}");
}

/// Fails `hop` as the first and as the second of two jump hosts.
fn a_failing_hop_is_named_wherever_it_is(hop: &str, failure: &str, message: &str) {
    assert!(route_lab::FAILING.contains(&hop));
    let lab = RouteLab::start();
    for place in ["first", "second"] {
        stops_at(&lab, &format!("{place}-{hop}"), hop, failure, message);
    }
    // Only `jump` was logged in to, on the way to the second one.
    assert_eq!(lab.await_logins(1), 1);
}

#[test]
fn a_jump_host_that_refuses_the_connection_is_named() {
    a_failing_hop_is_named_wherever_it_is(
        "closed",
        "refused",
        "the connection to the jump host closed was refused",
    );
}

#[test]
fn a_jump_host_that_does_not_answer_is_named_before_the_client_gives_up() {
    a_failing_hop_is_named_wherever_it_is(
        "silent",
        "timedOut",
        "the jump host silent didn't answer in time",
    );
}

#[test]
fn a_jump_host_whose_key_changed_is_named() {
    a_failing_hop_is_named_wherever_it_is(
        "changed",
        "hostKey",
        "the host key of the jump host changed doesn't match the one this computer trusts. Ask whoever runs changed whether the key was changed",
    );
}

#[test]
fn a_jump_host_that_refuses_the_login_is_named() {
    a_failing_hop_is_named_wherever_it_is(
        "locked",
        "signIn",
        "the jump host locked refused the sign-in. Check the user and key your SSH config uses for locked",
    );
}

/// A hop can have a `ProxyJump` of its own in the person's configuration.
#[test]
fn a_hop_another_hop_goes_through_is_taken_checked_and_named() {
    let lab = RouteLab::start();
    let (output, report) = lab.run("nested", "127.0.0.1");
    assert!(routed(&output), "{output:?}");
    assert!(report.is_none());
    assert_eq!(lab.await_logins(3), 3);
    stops_at(
        &lab,
        "nested-closed",
        "closed",
        "refused",
        "the connection to the jump host closed was refused",
    );
    let (_, report) = lab.run("nested-unknown", "127.0.0.1");
    let report = report.expect("a refusal is reported");
    assert_eq!(report["code"], "hmux_ssh_jump_host_untrusted");
    assert_eq!(
        report["jumpHost"],
        json!({ "name": "stranger", "failure": "untrusted" })
    );
    let (_, report) = lab.run("looped", "127.0.0.1");
    let report = report.expect("a refusal is reported");
    assert_eq!(report["code"], "hmux_ssh_route_unavailable");
    assert_eq!(lab.logins(), 3);
}

/// `ssh` logs no login where it rides on a connection that is open already,
/// and only that connection learns why the next hop was not reached.
#[test]
fn a_hop_on_a_shared_connection_is_not_blamed_for_the_next_one() {
    let lab = RouteLab::start();
    let shared = lab.share_a_connection("shared");
    stops_at(
        &lab,
        "shared-then-silent",
        "silent",
        "timedOut",
        "the jump host silent didn't answer in time",
    );
    stops_at(
        &lab,
        "shared-then-changed",
        "changed",
        "hostKey",
        "the host key of the jump host changed doesn't match the one this computer trusts. Ask whoever runs changed whether the key was changed",
    );
    let (_, report) = lab.run("shared-then-closed", "127.0.0.1");
    let report = report.expect("a refusal is reported");
    assert_eq!(report["code"], "hmux_ssh_route_unclear");
    assert!(report.get("jumpHost").is_none(), "{report}");
    let message = report["message"].as_str().unwrap();
    assert!(
        message.contains("ProxyJump shared,closed") && message.contains("it can't be told"),
        "{message}"
    );
    drop(shared);
    assert_eq!(lab.logins(), 1, "the hop logged in by itself");
}

/// A person can be logged in to a jump host that asks for more than a key, and
/// keep that connection open. The route finds it by the path their own `ssh`
/// gave it, which names the hop before it.
#[test]
fn a_hop_behind_another_rides_on_the_connection_the_person_has_open() {
    let lab = RouteLab::start();
    let shared = lab.share_a_connection("shared-inner");
    let opened = lab.await_logins(2);
    assert_eq!(opened, 2, "the jump host, and the one behind it");
    for (count, alias) in ["nested-shared", "listed-shared"].iter().enumerate() {
        let (output, report) = lab.run(alias, "127.0.0.1");
        assert!(routed(&output), "{alias}: {output:?}");
        assert!(report.is_none(), "{alias}");
        // Only the endpoint is logged in to.
        assert_eq!(lab.await_logins(opened + count + 1), opened + count + 1);
    }
    drop(shared);
}

/// A jump host reached by a `ProxyCommand` of its own, which goes through a
/// machine that refuses: the jump host was never reached.
#[test]
fn a_hop_behind_its_own_command_is_not_blamed_for_what_is_in_front_of_it() {
    let lab = RouteLab::start();
    let (_, report) = lab.run("behind-command", "127.0.0.1");
    let report = report.expect("a refusal is reported");
    assert_eq!(report["code"], "hmux_ssh_route_unclear");
    assert!(report.get("jumpHost").is_none(), "{report}");
}

#[test]
fn a_server_nothing_answers_at_is_not_a_jump_host_that_failed() {
    let lab = RouteLab::start();
    let (output, report) = lab.run("server-closed", "127.0.0.1");
    assert!(!output.status.success());
    let report = report.expect("a refusal is reported");
    assert_eq!(report["code"], "hmux_ssh_unreachable");
    assert!(report.get("jumpHost").is_none(), "{report}");
    let message = report["message"].as_str().unwrap();
    assert!(message.contains("the connection was refused"), "{message}");
    assert_eq!(lab.await_logins(2), 2);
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
        copy_fixture_executable(HMUX, &hmux);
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
