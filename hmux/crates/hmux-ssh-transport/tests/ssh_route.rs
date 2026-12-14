//! Config-alias routes, end to end through real OpenSSH.
//!
//! One private `sshd` on loopback plays every machine: the jump hosts and the
//! endpoint. Its log counts logins, which is how each test proves the route it
//! claims: a direct dial logs in once, one jump twice, two jumps three times.
//! The client config lives in the lab, never in the user's `~/.ssh`.
#![cfg(unix)]

use hmux_ssh_transport::{
    HostKeyPolicy, OpenSsh, OtherHostKey, RejectedKey, SavedHost, SshAuthentication, SshEndpoint,
    SshExecConfig, SshRoute, Untrusted, execute_bounded_over_ssh,
};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

const START_TIMEOUT: Duration = Duration::from_secs(15);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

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

fn current_username() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| {
            let output = Command::new("id").arg("-un").output().unwrap();
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        })
}

fn keygen(key_type: &str, path: &Path) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", key_type, "-N", "", "-C", "route-lab", "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "ssh-keygen failed for {}", path.display());
}

/// A private `sshd`, the client key it accepts, and an OpenSSH client config
/// naming it under several aliases.
struct Lab {
    directory: tempfile::TempDir,
    port: u16,
    /// The only handle that may stop the server: never a pattern kill.
    server: Child,
}

impl Lab {
    fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o700)).unwrap();
        keygen("ed25519", &path.join("host_key"));
        keygen("rsa", &path.join("host_rsa"));
        // Keys the server never had.
        keygen("ed25519", &path.join("other_key"));
        keygen("ecdsa", &path.join("old_ecdsa"));
        keygen("ed25519", &path.join("client_key"));
        std::fs::copy(path.join("client_key.pub"), path.join("authorized_keys")).unwrap();
        std::fs::write(
            path.join("sshd_config"),
            format!(
                "ListenAddress 127.0.0.1\n\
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
                    let lab = Self {
                        directory,
                        port,
                        server,
                    };
                    lab.write_client_config();
                    return lab;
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

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn host_key_line(&self) -> String {
        std::fs::read_to_string(self.path("host_key.pub"))
            .unwrap()
            .trim()
            .to_string()
    }

    /// Every alias reaches this one server. Jump hops are trusted by name
    /// (`HostKeyAlias`); `stranger` is a hop whose key nobody has accepted,
    /// and whose own config would accept it on first use.
    fn write_client_config(&self) {
        let known_hosts = self.path("known_hosts");
        std::fs::write(
            &known_hosts,
            format!("jump-trust {}\n", self.host_key_line()),
        )
        .unwrap();
        let hop = |alias: &str, trust: &str, extra: &str| {
            format!(
                "Host {alias}\n\
                 HostName 127.0.0.1\n\
                 Port {port}\n\
                 User {user}\n\
                 IdentityFile \"{key}\"\n\
                 IdentitiesOnly yes\n\
                 HostKeyAlias {trust}\n\
                 UserKnownHostsFile \"{known_hosts}\"\n\
                 {extra}\n",
                port = self.port,
                user = current_username(),
                key = self.path("client_key").display(),
                known_hosts = known_hosts.display(),
            )
        };
        let endpoint = |alias: &str, host_name: &str, route: &str| {
            format!(
                "Host {alias}\n HostName {host_name}\n Port {port}\n User {user}\n {route}\n",
                port = self.port,
                user = current_username(),
            )
        };
        let config = [
            hop("jump", "jump-trust", "StrictHostKeyChecking yes"),
            hop(
                "stranger",
                "stranger-trust",
                "StrictHostKeyChecking accept-new",
            ),
            endpoint("direct", "127.0.0.1", ""),
            endpoint("one-jump", "127.0.0.1", "ProxyJump jump"),
            endpoint("two-jumps", "127.0.0.1", "ProxyJump jump,jump"),
            endpoint("unknown-jump", "127.0.0.1", "ProxyJump stranger"),
            // A wildcard block's HostName, Port and User, which only OpenSSH's
            // own resolution applies to `db.lab`.
            endpoint("*.lab", "127.0.0.1", "ProxyJump jump"),
            // Unroutable: only the command can reach it, by ignoring %h.
            endpoint(
                "commanded",
                "192.0.2.1",
                &format!(
                    "ProxyCommand ssh -F \"{config}\" -W 127.0.0.1:%p jump",
                    config = self.path("config").display()
                ),
            ),
        ]
        .concat();
        std::fs::write(self.path("config"), config).unwrap();
        std::fs::set_permissions(self.path("config"), PermissionsExt::from_mode(0o600)).unwrap();
    }

    fn logins(&self) -> usize {
        std::fs::read_to_string(self.path("sshd.log"))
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

    /// Runs `printf routed` where `alias` goes, as a Host saved with the
    /// address, port and account `ssh -G` names for it.
    fn run(&self, alias: &str) -> Result<String, String> {
        self.run_with(
            alias,
            OpenSsh::new("ssh", self.path("config")),
            COMMAND_TIMEOUT,
        )
    }

    fn run_with(&self, alias: &str, openssh: OpenSsh, timeout: Duration) -> Result<String, String> {
        let host_key = HostKeyPolicy::pinned([self.fingerprint("host_key")]);
        self.run_pinned(alias, openssh, timeout, host_key)
    }

    fn fingerprint(&self, key: &str) -> String {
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

    fn run_pinned(
        &self,
        alias: &str,
        openssh: OpenSsh,
        timeout: Duration,
        host_key: HostKeyPolicy,
    ) -> Result<String, String> {
        let host = match alias {
            "commanded" => "192.0.2.1",
            _ => "127.0.0.1",
        };
        let route = SshRoute::config_alias(alias, None, openssh).unwrap();
        self.run_saved_as(
            (host, self.port, &current_username()),
            route,
            timeout,
            host_key,
        )
    }

    fn run_saved_as(
        &self,
        saved: (&str, u16, &str),
        route: SshRoute,
        timeout: Duration,
        host_key: HostKeyPolicy,
    ) -> Result<String, String> {
        let key = SshAuthentication::PrivateKey {
            openssh_pem: std::fs::read_to_string(self.path("client_key")).unwrap(),
            passphrase: None,
        };
        self.log_in(saved, route, timeout, host_key, key)
    }

    fn log_in(
        &self,
        (host, port, user): (&str, u16, &str),
        route: SshRoute,
        timeout: Duration,
        host_key: HostKeyPolicy,
        authentication: SshAuthentication,
    ) -> Result<String, String> {
        let endpoint = SshEndpoint {
            host: host.to_string(),
            port,
        };
        let mut config = SshExecConfig::new(endpoint, user, authentication, host_key);
        config.route = route;
        config.command = "printf routed".to_string();
        let output =
            execute_bounded_over_ssh(config, timeout).map_err(|error| error.to_string())?;
        assert_eq!(output.exit_status, 0);
        Ok(String::from_utf8(output.stdout).unwrap())
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

#[test]
fn an_alias_without_a_proxy_is_dialled_directly() {
    let lab = Lab::start();
    assert_eq!(lab.run("direct").unwrap(), "routed");
    assert_eq!(lab.await_logins(1), 1);
}

#[test]
fn a_proxyjump_alias_is_reached_through_its_jump_host() {
    let lab = Lab::start();
    assert_eq!(lab.run("one-jump").unwrap(), "routed");
    // The jump host, then the endpoint over the jump's forwarded stream.
    assert_eq!(lab.await_logins(2), 2);
}

#[test]
fn every_hop_of_a_chained_proxyjump_is_taken() {
    let lab = Lab::start();
    assert_eq!(lab.run("two-jumps").unwrap(), "routed");
    assert_eq!(lab.await_logins(3), 3);
}

#[test]
fn a_proxycommand_alias_runs_its_command() {
    let lab = Lab::start();
    assert_eq!(lab.run("commanded").unwrap(), "routed");
    assert_eq!(lab.await_logins(2), 2);
}

#[test]
fn a_jump_host_with_an_unknown_key_is_refused_even_where_its_config_would_accept_it() {
    let lab = Lab::start();
    let error = lab.run("unknown-jump").unwrap_err();
    assert!(error.contains("ProxyJump stranger"), "{error}");
    assert!(error.contains("Host key verification failed"), "{error}");
    assert_eq!(lab.logins(), 0);
    let known_hosts = std::fs::read_to_string(lab.path("known_hosts")).unwrap();
    assert!(
        !known_hosts.contains("stranger-trust"),
        "the hop's key was accepted on first use: {known_hosts}"
    );
}

/// `db.lab` gets its address, port and account from a wildcard block. A key
/// goes wherever the pinned machine is, for the same account. A password goes
/// only where its Host was saved.
#[test]
fn an_alias_that_leads_elsewhere_is_followed_by_a_key_and_not_by_a_password() {
    let lab = Lab::start();
    let user = current_username();
    let route = || {
        let openssh = OpenSsh::new("ssh", lab.path("config"));
        SshRoute::config_alias("db.lab", None, openssh).unwrap()
    };
    // The same alias in a configuration that names the machine anew.
    let moved = lab.path("moved-config");
    std::fs::write(
        &moved,
        format!(
            "Host db.lab\n HostKeyAlias renamed\nHost *\nInclude \"{}\"\n",
            lab.path("config").display()
        ),
    )
    .unwrap();
    let moved_route = || {
        let openssh = OpenSsh::new("ssh", lab.path("moved-config"));
        SshRoute::config_alias("db.lab", None, openssh).unwrap()
    };
    let pinned = || {
        HostKeyPolicy::pinned([lab.fingerprint("host_key")]).of_types(["ssh-ed25519".to_string()])
    };
    let send_password = |saved| {
        let password = SshAuthentication::Password("saved-secret".into());
        lab.log_in(saved, route(), COMMAND_TIMEOUT, pinned(), password)
            .unwrap_err()
    };
    let elsewhere = [
        ("192.0.2.7", lab.port, user.as_str()),
        ("127.0.0.1", 22, &user),
        ("127.0.0.1", lab.port, "someone-else"),
    ];
    for saved in elsewhere {
        let error = send_password(saved);
        assert!(
            error.contains(&format!(
                "now leads to {user} at 127.0.0.1, port {}, but this Host was saved as {} at",
                lab.port, saved.2
            )),
            "{error}"
        );
    }
    // On the way there the jump host would have accepted its key.
    assert_eq!(lab.logins(), 0, "the server was dialled");

    let [other_host, other_port, other_user] = elsewhere;
    let error = lab
        .run_saved_as(other_user, route(), COMMAND_TIMEOUT, pinned())
        .unwrap_err();
    assert!(error.contains("saved as someone-else at"), "{error}");
    assert_eq!(lab.logins(), 0);

    let here = ("127.0.0.1", lab.port, user.as_str());
    for (count, saved) in [other_host, other_port, here].into_iter().enumerate() {
        assert_eq!(
            lab.run_saved_as(saved, route(), COMMAND_TIMEOUT, pinned())
                .unwrap(),
            "routed"
        );
        assert_eq!(lab.await_logins(2 * (count + 1)), 2 * (count + 1));
    }
    // A trusted key that is not the one presented where the Host was saved.
    let rsa =
        HostKeyPolicy::pinned([lab.fingerprint("host_rsa")]).of_types(["ssh-rsa".to_string()]);
    assert_eq!(
        lab.run_saved_as(here, route(), COMMAND_TIMEOUT, rsa.clone())
            .unwrap(),
        "routed"
    );
    let logins = lab.await_logins(8);
    let error = lab
        .run_saved_as(here, moved_route(), COMMAND_TIMEOUT, pinned())
        .unwrap_err();
    assert!(error.contains("now leads to"), "{error}");
    // Only the jump host was passed on the way.
    assert_eq!(lab.await_logins(logins + 1), logins + 1);
    // Where it was saved, the password is tried.
    assert!(
        send_password(here).contains("authentication"),
        "refused early"
    );
}

/// The advice comes from the lookup the pins come from, so it names the
/// machine Dure dialled, not the one the configuration sends that name to.
#[test]
fn a_rejected_key_comes_with_the_command_that_enrols_another() {
    let lab = Lab::start();
    let moved = lab.path("moved-config");
    let known_hosts = lab.path("moved-known-hosts");
    std::fs::write(
        &moved,
        format!(
            "Host 127.0.0.1\n HostName elsewhere.invalid\n UserKnownHostsFile {}\n \
             GlobalKnownHostsFile /dev/null\n",
            known_hosts.display()
        ),
    )
    .unwrap();
    let user = current_username();
    let run = |host_key| {
        lab.run_saved_as(
            ("127.0.0.1", lab.port, &user),
            SshRoute::Direct,
            COMMAND_TIMEOUT,
            host_key,
        )
        .unwrap_err()
    };
    let stranger = HostKeyPolicy::pinned(["SHA256:another-key".to_string()]);
    // The server has no ECDSA key. Only a client that asked for one first can
    // tell that the key on file is gone.
    let name = format!("[127.0.0.1]:{}", lab.port);
    for (key, known_types, changed) in [
        ("other_key", &[][..], true),
        ("old_ecdsa", &["ecdsa-sha2-nistp256"], true),
        ("old_ecdsa", &[], false),
    ] {
        let line = std::fs::read_to_string(lab.path(&format!("{key}.pub"))).unwrap();
        std::fs::write(&known_hosts, format!("{name} {line}")).unwrap();
        let advised = run(stranger
            .clone()
            .of_types(known_types.iter().map(ToString::to_string))
            .enrolled_with(OpenSsh::new("ssh", &moved)));
        let said = if changed {
            "showed a different host key than the one on file"
        } else {
            "showed an ED25519 host key, but only its ECDSA key is on file"
        };
        assert!(
            advised.contains(&format!("{name} {said}"))
                && advised.contains(" -o HostName=127.0.0.1 "),
            "{advised}"
        );
        let case = RejectedKey::in_text(&format!("git: {advised}"));
        let Some(RejectedKey::Other(other)) = &case else {
            panic!("{case:?}");
        };
        assert_eq!(
            matches!(other, OtherHostKey::Changed { .. }),
            changed,
            "{case:?}"
        );
    }
    std::fs::write(&known_hosts, "").unwrap();
    let advised = run(stranger.clone().enrolled_with(OpenSsh::new("ssh", &moved)));
    assert!(
        advised.contains("has no enrolled known_hosts key. Connect once with `ssh "),
        "{advised}"
    );
    assert!(matches!(
        RejectedKey::in_text(&advised),
        Some(RejectedKey::Untrusted {
            why: Untrusted::Unknown,
            ..
        })
    ));
    // A client that cannot say keeps the refusal itself.
    for policy in [
        stranger
            .clone()
            .naming_refused_keys()
            .enrolled_with(OpenSsh::new("/no/ssh", "/no/config")),
        stranger.naming_refused_keys(),
    ] {
        let refused = run(policy);
        assert!(
            refused.ends_with(&format!("({})", lab.fingerprint("host_key"))),
            "{refused}"
        );
    }
}

/// An `ssh` that runs `script`, for answers the real one gives only with a
/// resolver or a configuration no test can rely on.
fn scripted_ssh(directory: &Path, script: &str) -> OpenSsh {
    let program = directory.join("scripted-ssh");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, PermissionsExt::from_mode(0o700)).unwrap();
    OpenSsh::new(program, directory.join("config"))
}

/// Asks until the script can start: a file just written can be briefly busy on
/// Linux while another test's child still holds it from fork to exec.
fn once_started<T, E: ToString>(mut ask: impl FnMut() -> Result<T, E>) -> Result<T, String> {
    loop {
        match ask().map_err(|error| error.to_string()) {
            Err(error) if error.contains("Text file busy") => {}
            answer => return answer,
        }
    }
}

#[test]
fn resolving_an_alias_stops_at_the_callers_deadline() {
    let lab = Lab::start();
    // It never answers `-G`, like a `Match exec` that hangs.
    let stalled = scripted_ssh(lab.directory.path(), "sleep 30");
    let mut started = Instant::now();
    let error = once_started(|| {
        started = Instant::now();
        lab.run_with("one-jump", stalled.clone(), Duration::from_secs(1))
    })
    .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}: {error}",
        started.elapsed()
    );
}

/// The advice is asked for after the refusal is certain, so a client that
/// hangs costs the advice and not the reason.
#[test]
fn a_rejected_key_is_reported_in_time_when_openssh_hangs() {
    let lab = Lab::start();
    let stalled = scripted_ssh(lab.directory.path(), "sleep 30");
    let started = Instant::now();
    let error = lab
        .run_saved_as(
            ("127.0.0.1", lab.port, &current_username()),
            SshRoute::Direct,
            Duration::from_secs(4),
            HostKeyPolicy::pinned(["SHA256:another-key".to_string()])
                .naming_refused_keys()
                .enrolled_with(stalled),
        )
        .unwrap_err();
    assert!(
        error.ends_with(&format!("({})", lab.fingerprint("host_key"))),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(4), "{error}");
}

/// `CanonicalizeHostname` gives the same machine a longer name, and OpenSSH
/// files its key under that one.
#[test]
fn a_name_completed_from_a_search_list_is_the_same_host() {
    let directory = tempfile::tempdir().unwrap();
    let openssh = scripted_ssh(
        directory.path(),
        "host=box.search.example\n\
         for a in \"$@\"; do [ \"$a\" = CanonicalizeHostname=no ] && host=box; done\n\
         printf 'user me\\nport 2200\\ncanonicalizehostname true\\nhostname %s\\n' \"$host\"",
    );
    let registered = |host: &str| SshEndpoint {
        host: host.into(),
        port: 2200,
    };
    let locate = |host: &str, alias: Option<&str>| {
        let saved = SavedHost {
            endpoint: &registered(host),
            user: "me",
            known_as: alias.map(|_| "[box.search.example]:2200"),
            sends_password: true,
        };
        once_started(|| openssh.locate(saved, alias, COMMAND_TIMEOUT))
    };
    let (destination, known_host) = locate("box", None).unwrap();
    assert_eq!(destination.endpoint, registered("box"));
    assert_eq!(known_host.entry, "[box.search.example]:2200");
    let command = known_host.connect.to_string();
    assert!(!command.contains("HostName"), "{command}");

    // An alias the configuration lost is gone, however its name is completed.
    let lost = locate("10.0.0.5", Some("box")).unwrap_err();
    assert!(lost.contains("no longer has an address"), "{lost}");
    assert!(locate("box", Some("box")).is_ok());
}

#[test]
fn a_host_pinned_by_its_rsa_key_is_asked_for_that_key_first() {
    let lab = Lab::start();
    let run = |policy| {
        let openssh = OpenSsh::new("ssh", lab.path("config"));
        lab.run_pinned("direct", openssh, COMMAND_TIMEOUT, policy)
    };
    let pinned = HostKeyPolicy::pinned([lab.fingerprint("host_rsa")]);
    // Asked in the usual order, the server shows its ed25519 key.
    let stranger = run(pinned.clone().naming_refused_keys()).unwrap_err();
    assert!(
        stranger.contains(&lab.fingerprint("host_key")) && stranger.contains("127.0.0.1:"),
        "{stranger}"
    );
    assert_eq!(
        run(pinned.of_types(["ssh-rsa".to_string()])).unwrap(),
        "routed"
    );
}

#[test]
fn an_alias_gone_from_the_configuration_is_refused_before_any_dial() {
    let lab = Lab::start();
    // Saved at 127.0.0.1; nothing defines this alias.
    let error = lab.run("localhost").unwrap_err();
    assert!(
        error.starts_with("The SSH config no longer has an address for “localhost”"),
        "{error}"
    );
    assert_eq!(lab.logins(), 0);
}
