//! Config-alias routes, end to end through real OpenSSH.
//!
//! One private `sshd` on loopback plays every machine: the jump hosts and the
//! endpoint. Its log counts logins, which is how each test proves the route it
//! claims: a direct dial logs in once, one jump twice, two jumps three times.
//! The client config lives in the lab, never in the user's `~/.ssh`.
#![cfg(unix)]

// The control plane's tests write their fixtures the same way.
#[path = "../../../../crates/dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;

use fixture_executable::write_fixture_executable;
use hmux_ssh_transport::{
    HostKeyPolicy, OpenSsh, OtherHostKey, RejectedKey, SavedAlias, SavedHost, ServerConnection,
    SshAuthentication, SshEndpoint, SshExecConfig, SshRoute, StillWanted, Untrusted,
    execute_bounded_over_ssh, host_key_algorithms, read_server_host_key,
};
use std::io::Write as _;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

#[path = "sshd_lab/mod.rs"]
mod sshd_lab;

use sshd_lab::{Lab, current_username, is_running, keygen};

impl Lab {
    /// The lab, with keys the server never had and an OpenSSH client config
    /// naming it under several aliases.
    fn start() -> Self {
        let lab = Self::start_sshd("");
        keygen("ed25519", &lab.path("other_key"));
        keygen("ecdsa", &lab.path("old_ecdsa"));
        lab.write_client_config();
        lab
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
        let route = SshRoute::config_alias(alias, SavedAlias::default(), openssh).unwrap();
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

/// The key of a server behind a route is read without signing in to it, and a
/// command that waits for the person says what it printed.
#[test]
fn a_routed_server_shows_its_key_and_a_waiting_command_its_words() {
    let lab = Lab::start();
    let waiting = "Host waiting\n HostName 127.0.0.1\n \
                   ProxyCommand /bin/sh -c 'echo open the sign-in page >&2; exec sleep 60'\n";
    let config = std::fs::read_to_string(lab.path("config")).unwrap();
    std::fs::write(lab.path("config"), format!("{config}{waiting}")).unwrap();
    let read = |alias: &str, limit| {
        let openssh = OpenSsh::new("ssh", lab.path("config"));
        let (mut destination, _) = openssh.resolve(alias, COMMAND_TIMEOUT).unwrap();
        read_server_host_key(&mut destination, &host_key_algorithms(&[]), limit)
    };

    let key = read("one-jump", COMMAND_TIMEOUT).unwrap();
    assert_eq!(key.fingerprint, lab.fingerprint("host_key"));
    // The jump host's login alone.
    assert_eq!(lab.await_logins(2), 1);

    let started = Instant::now();
    let error = read("waiting", Duration::from_secs(2)).unwrap_err();
    assert!(
        error.error.to_string().contains("open the sign-in page"),
        "{error:?}"
    );
    // What a command reaches, nothing proves.
    assert_eq!(error.connection, ServerConnection::MayHaveStood);
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// Only a server that no TCP connection reached is told apart, whatever became
/// of one that stood: closed at once, closed after a banner, or left silent.
#[test]
fn a_key_that_was_not_read_says_whether_a_connection_stood() {
    let lab = Lab::start();
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let mut ports = vec![(closed, ServerConnection::NeverStood)];
    for (says, stays) in [("", false), ("SSH-2.0-OpenSSH_9.6\r\n", false), ("", true)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        ports.push((port, ServerConnection::MayHaveStood));
        thread::spawn(move || {
            let mut kept = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                stream.write_all(says.as_bytes()).unwrap();
                kept.extend(stays.then_some(stream));
            }
        });
    }
    let mut config = String::new();
    for (port, _) in &ports {
        for (way, proxy) in [("direct", "none"), ("jumped", "jump")] {
            config += &format!(
                "Host {way}-{port}\n HostName 127.0.0.1\n Port {port}\n ProxyJump {proxy}\n"
            );
        }
    }
    let old = std::fs::read_to_string(lab.path("config")).unwrap();
    std::fs::write(lab.path("config"), format!("{config}{old}")).unwrap();

    for (port, expected) in ports {
        for way in ["direct", "jumped"] {
            let openssh = OpenSsh::new("ssh", lab.path("config"));
            let alias = format!("{way}-{port}");
            let (mut destination, _) = openssh.resolve(&alias, COMMAND_TIMEOUT).unwrap();
            assert_eq!(destination.proxy().is_some(), way == "jumped");
            let limit = Duration::from_secs(5);
            let unread = read_server_host_key(&mut destination, &host_key_algorithms(&[]), limit)
                .unwrap_err();
            assert_eq!(unread.connection, expected, "{alias}: {unread:?}");
        }
    }
}

#[test]
fn a_jump_host_with_an_unknown_key_is_refused_even_where_its_config_would_accept_it() {
    let lab = Lab::start();
    let error = lab.run("unknown-jump").unwrap_err();
    assert!(error.contains("ProxyJump stranger"), "{error}");
    assert!(
        error.contains(
            "the host key of the jump host stranger doesn't match the one this computer trusts"
        ),
        "{error}"
    );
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
        SshRoute::config_alias("db.lab", SavedAlias::default(), openssh).unwrap()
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
        SshRoute::config_alias("db.lab", SavedAlias::default(), openssh).unwrap()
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
    write_fixture_executable(&program, format!("#!/bin/sh\n{script}\n"));
    OpenSsh::new(program, directory.join("config"))
}

/// A call that waited for the stalled `ssh -G`, on the runtime's thread or
/// when the runtime is dropped, could not end before the stall does, on any
/// runner. One that stops at its one-second deadline ends long before half
/// of it.
#[test]
fn resolving_an_alias_stops_at_the_callers_deadline() {
    const STALL: Duration = Duration::from_secs(30);
    let lab = Lab::start();
    // It never answers `-G`, like a `Match exec` that hangs.
    let stalled = scripted_ssh(lab.directory.path(), &format!("sleep {}", STALL.as_secs()));
    let started = Instant::now();
    let error = lab
        .run_with("one-jump", stalled, Duration::from_secs(1))
        .unwrap_err();
    assert!(
        started.elapsed() < STALL / 2,
        "took {:?}: {error}",
        started.elapsed()
    );
}

/// The advice is asked for after the refusal is certain, so a client that
/// hangs costs the advice and not the reason. The advice gets half the time
/// left after the refusal, so the call ends before its own timeout on any
/// runner that refuses the key in time; advice that took all the time left
/// would end at the timeout.
#[test]
fn a_rejected_key_is_reported_in_time_when_openssh_hangs() {
    const TIMEOUT: Duration = Duration::from_secs(10);
    let lab = Lab::start();
    let stalled = scripted_ssh(lab.directory.path(), "sleep 30");
    let started = Instant::now();
    let error = lab
        .run_saved_as(
            ("127.0.0.1", lab.port, &current_username()),
            SshRoute::Direct,
            TIMEOUT,
            HostKeyPolicy::pinned(["SHA256:another-key".to_string()])
                .naming_refused_keys()
                .enrolled_with(stalled),
        )
        .unwrap_err();
    assert!(
        error.ends_with(&format!("({})", lab.fingerprint("host_key"))),
        "{error}"
    );
    assert!(started.elapsed() < TIMEOUT, "{error}");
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
            reached: SavedAlias {
                known_as: alias.map(|_| "[box.search.example]:2200"),
                route_digest: None,
            },
            sends_password: true,
        };
        openssh
            .locate(saved, alias, COMMAND_TIMEOUT)
            .map_err(|error| error.to_string())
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

impl Lab {
    /// Asks for `alias` for as long as `wanted` says so, and answers why it ended.
    fn run_while(
        &self,
        alias: &str,
        openssh: OpenSsh,
        wanted: impl Fn() -> bool + Send + Sync + 'static,
    ) -> &'static str {
        let endpoint = SshEndpoint {
            host: "127.0.0.1".to_string(),
            port: self.port,
        };
        let key = SshAuthentication::PrivateKey {
            openssh_pem: std::fs::read_to_string(self.path("client_key")).unwrap(),
            passphrase: None,
        };
        let trusted = HostKeyPolicy::pinned([self.fingerprint("host_key")]);
        let mut config = SshExecConfig::new(endpoint, current_username(), key, trusted);
        config.route = SshRoute::config_alias(alias, SavedAlias::default(), openssh).unwrap();
        config.still_wanted = StillWanted::new(wanted);
        match execute_bounded_over_ssh(config, COMMAND_TIMEOUT) {
            Ok(_) => "it ran",
            Err(error) => error.code(),
        }
    }
}

/// Nothing signs in to a host on the way for a connection nobody wants: neither one
/// given up before it began, nor one given up while its way was looked up.
#[test]
fn a_connection_nobody_wants_signs_in_to_no_jump_host() {
    let lab = Lab::start();
    let openssh = || OpenSsh::new("ssh", lab.path("config"));
    assert_eq!(
        lab.run_while("one-jump", openssh(), || false),
        "hmux_ssh_not_wanted"
    );

    let asked = lab.path("asked");
    let slow = scripted_ssh(
        lab.directory.path(),
        &format!(
            "echo \"$*\" >> '{}'; sleep 0.6; exec ssh \"$@\"",
            asked.display()
        ),
    );
    let began = Instant::now();
    let wanted = move || began.elapsed() < Duration::from_millis(250);
    assert_eq!(
        lab.run_while("one-jump", slow, wanted),
        "hmux_ssh_not_wanted"
    );
    assert!(began.elapsed() >= Duration::from_millis(250));
    // The look-up goes on by itself for a while. The way there would come right after.
    thread::sleep(Duration::from_millis(1_500));
    let asked = std::fs::read_to_string(asked).unwrap();
    let with = |option: &str| asked.split_whitespace().any(|word| word == option);
    assert!(with("-G") && !with("-W"), "{asked}");
    assert_eq!(lab.logins(), 0);
}

/// A connection that is given up while its endpoint says nothing ends at once, with
/// the login on the host on the way.
#[test]
fn giving_a_connection_up_ends_the_login_on_its_jump_host() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let lab = Lab::start();
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let config = std::fs::read_to_string(lab.path("config")).unwrap();
    let extra = format!(
        "Host silent\n HostName 127.0.0.1\n Port {}\n User {}\n ProxyJump jump\n",
        silent.local_addr().unwrap().port(),
        current_username(),
    );
    std::fs::write(lab.path("config"), config + &extra).unwrap();
    // Each `ssh` says who it is and what it was asked for.
    let asked = lab.path("asked");
    let says = format!("echo \"$$ $*\" >> '{}'; exec ssh \"$@\"", asked.display());
    let openssh = scripted_ssh(lab.directory.path(), &says);
    let wanted = Arc::new(AtomicBool::new(true));
    let still = Arc::clone(&wanted);
    thread::scope(|scope| {
        let asks =
            scope.spawn(|| lab.run_while("silent", openssh, move || still.load(Ordering::SeqCst)));
        assert_eq!(lab.await_logins(1), 1);
        let all = std::fs::read_to_string(&asked).unwrap();
        let way = all
            .lines()
            .find(|line| line.split_whitespace().any(|word| word == "-W"));
        let way = way.unwrap().split(' ').next().unwrap();
        assert!(!asks.is_finished() && is_running(way));
        let given_up = Instant::now();
        wanted.store(false, Ordering::SeqCst);
        assert_eq!(asks.join().unwrap(), "hmux_ssh_not_wanted");
        while is_running(way) {
            assert!(given_up.elapsed() < Duration::from_secs(5), "it stays");
            thread::sleep(Duration::from_millis(20));
        }
    });
    assert_eq!(lab.logins(), 1);
}
