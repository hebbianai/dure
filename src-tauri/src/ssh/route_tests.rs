//! The desktop's SSH connections against a real OpenSSH server.
//!
//! One private `sshd` on loopback plays the jump host and the endpoint, and
//! its log counts logins. The client's config and known_hosts are the lab's,
//! never the user's. Keys are enrolled by running the command a refusal
//! suggests, so these tests also hold that the command works.

use crate::fixture_executable::write_fixture_executable;
use super::accepted::DureKeys;
use super::command::{budget_for, config_from, converse_with, run_with, Runs};
use super::files::{string, Files};
use super::refusal::ssh_host_refusal;
use super::route::{saved_alias, saved_host, Local, RouteLearned, SshConfigAliasHost};
use super::target::SshTargetRequest;
use super::trust::KeyQuestion;
use super::{known_hosts, SshOptions, DEFAULT_BUDGET};
use crate::remote_hmux::{build_config_from, hub_config_from};
use dure_phone_hub::permission::PhonePermission;
use hmux_client::gateway_invocation::gateway_invocation_for;
use hmux_ssh_transport::{
    execute_bounded_over_ssh, GatewayLogin, OpenSsh, OtherHostKey, RejectedKey, SavedAlias,
    ShownKey, SshAuthentication, SshEndpoint,
};
use serde_json::json;
use std::collections::HashSet;
use std::io::Write as _;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

mod quiet_hop;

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
        .args(["-q", "-t", key_type, "-N", "", "-C", "", "-f"])
        .arg(path)
        // Every lab makes one, and the default 3072 bits take several times as long.
        .args(if key_type == "rsa" {
            &["-b", "2048"][..]
        } else {
            &[]
        })
        .status()
        .unwrap();
    assert!(status.success(), "ssh-keygen failed for {}", path.display());
}

struct Lab {
    directory: tempfile::TempDir,
    port: u16,
    /// The only handle that may stop the server: never a pattern kill.
    server: Child,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl Lab {
    fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o700)).unwrap();
        keygen("ed25519", &path.join("host_key"));
        keygen("rsa", &path.join("host_rsa"));
        keygen("ed25519", &path.join("client_key"));
        keygen("ed25519", &path.join("other_key"));
        // A type the server has no key of.
        keygen("ecdsa", &path.join("old_ecdsa"));
        std::fs::copy(path.join("client_key.pub"), path.join("authorized_keys")).unwrap();
        std::fs::write(
            path.join("sshd_config"),
            format!(
                "ListenAddress 127.0.0.1\nHostKey {d}/host_key\nHostKey {d}/host_rsa\n\
                 AuthorizedKeysFile {d}/authorized_keys\nPasswordAuthentication no\n\
                 KbdInteractiveAuthentication no\nUsePAM no\nStrictModes no\n\
                 AllowTcpForwarding yes\nLogLevel VERBOSE\n\
                 Subsystem sftp internal-sftp\nSubsystem said /bin/cat {d}/said; cat >/dev/null\n\
                 Subsystem cut /bin/cat {d}/said; head -c 52 >/dev/null\n",
                d = path.display()
            ),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let port = TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            // `-D` keeps the listener in the foreground, so `server` owns it.
            let mut server = Command::new(sshd_executable())
                .args(["-D", "-f"])
                .arg(path.join("sshd_config"))
                .args(["-p", &port.to_string(), "-o"])
                .arg(format!("PidFile={}/sshd-{port}.pid", path.display()))
                .arg("-E")
                .arg(path.join("sshd.log"))
                .spawn()
                .unwrap();
            while server.try_wait().unwrap().is_none()
                && TcpStream::connect(("127.0.0.1", port)).is_err()
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            if server.try_wait().unwrap().is_none()
                && TcpStream::connect(("127.0.0.1", port)).is_ok()
            {
                let lab = Self {
                    directory,
                    port,
                    server,
                };
                lab.write_client_home();
                return lab;
            }
            let _ = server.kill();
            let _ = server.wait();
            assert!(Instant::now() < deadline, "sshd did not start");
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn home(&self) -> PathBuf {
        self.path("home")
    }

    fn key_line(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(&format!("{name}.pub")))
            .unwrap()
            .trim()
            .to_string()
    }

    fn known_hosts(&self) -> PathBuf {
        self.home().join(".ssh").join("known_hosts")
    }

    fn write_client_home(&self) {
        let ssh = self.home().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::set_permissions(&ssh, PermissionsExt::from_mode(0o700)).unwrap();
        self.trust(&[]);
        self.configure("");
    }

    /// The jump host is trusted by its `HostKeyAlias`; `*.lab` names the
    /// endpoint's real address, port, account and key name only in a wildcard
    /// block. `first` comes ahead of both. New keys are refused outright and
    /// nothing is ever asked, as careful configurations have it.
    fn configure(&self, first: &str) {
        let config = self.home().join(".ssh").join("config");
        std::fs::write(
            &config,
            format!(
                "{first}\n\
                 Host jump\n HostName 127.0.0.1\n Port {port}\n User {user}\n \
                 IdentityFile {d}/client_key\n IdentitiesOnly yes\n HostKeyAlias jump-trust\n\
                 Host *.lab\n HostName 127.0.0.1\n Port {port}\n User {user}\n \
                 HostKeyAlias db-trust\n ProxyJump jump\n\
                 Host *\n StrictHostKeyChecking yes\n BatchMode yes\n IdentityAgent none\n \
                 IdentitiesOnly yes\n IdentityFile {d}/no_key\n \
                 UserKnownHostsFile {known_hosts}\n GlobalKnownHostsFile {d}/global_hosts\n",
                port = self.port,
                user = current_username(),
                d = self.directory.path().display(),
                known_hosts = self.known_hosts().display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(config, PermissionsExt::from_mode(0o600)).unwrap();
    }

    /// known_hosts holds the jump host's key and these `(name, key)` lines. A
    /// name can carry a marker, as `@revoked *`.
    fn trust(&self, entries: &[(&str, &str)]) {
        let jump = ("jump-trust", "host_key");
        self.trust_only(&[&[jump][..], entries].concat());
    }

    fn trust_only(&self, entries: &[(&str, &str)]) {
        let lines = entries
            .iter()
            .map(|(name, key)| format!("{name} {}\n", self.key_line(key)))
            .collect::<String>();
        std::fs::write(self.known_hosts(), lines).unwrap();
    }

    /// Runs the command `refusal` names, as a person would, and answers yes to
    /// OpenSSH's question about the key.
    fn follow(&self, refusal: &str) {
        let command = refusal.split('`').nth(1).expect("a command to run");
        // The app shows the command from the parts of the refusal.
        if refusal.contains("remote_hmux_host_untrusted: ") {
            let parts = serde_json::to_value(ssh_host_refusal(refusal.into())).unwrap();
            assert_eq!(parts["connect"], command, "{parts}");
        }
        let before = std::fs::read_to_string(self.known_hosts()).unwrap();
        let said = self.run_as_told(command);
        assert_ne!(
            std::fs::read_to_string(self.known_hosts()).unwrap(),
            before,
            "`{command}` enrolled nothing: {said}"
        );
    }

    /// What `command` says to a person who answers yes to all it asks. `ssh`
    /// ends at the login: the lab names a key that does not exist, so none of
    /// the person's own is offered.
    fn run_as_told(&self, command: &str) -> String {
        let answer = self.path("answer-yes");
        write_fixture_executable(&answer, "#!/bin/sh\necho yes\n");
        // Only `ssh` is told where the lab's configuration is.
        let script = format!("ssh() {{ command ssh -F \"$LAB_CONFIG\" \"$@\"; }}\n{command}");
        let output = Command::new("/bin/sh")
            .args(["-c", &script])
            .env("LAB_CONFIG", self.home().join(".ssh").join("config"))
            .env("SSH_ASKPASS", &answer)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    /// The refusals of both clients, where the keys `pinned` were trusted when
    /// the request was made, with the parts the app words them from.
    fn refusals(&self, pinned: &str) -> [(String, serde_json::Value); 2] {
        let pins = vec![self.pin(pinned)];
        let opts = SshOptions { host_key_fingerprints: pins.clone(), ..self.direct() };
        let refusals = [self.run(&opts), self.run_russh(&self.direct(), pins)].map(|refused| {
            let text = refused.unwrap_err();
            // What the app knows a refusal by (src/lib/ssh/sshHostRefusal.ts).
            assert!(
                text.contains("remote_hmux_host_untrusted: ")
                    || text.contains("offered an SSH host key that is not trusted for it (SHA256:"),
                "{text}"
            );
            let parts = serde_json::to_value(ssh_host_refusal(text.clone())).unwrap();
            (text, parts)
        });
        assert_eq!(self.logins(), 0, "credentials were offered to a refused host");
        refusals
    }

    fn local(&self) -> Local {
        // As the app sets it at start: a key russh refused is kept before the
        // refusal prints it.
        hmux_ssh_transport::report_rejected_keys_to(super::accepted::keep_rejected_key);
        Local::with(
            OpenSsh::new("ssh", self.home().join(".ssh").join("config")),
            Some(self.dure_keys()),
        )
    }

    /// A client as releases before the record had it: no Dure home.
    fn local_before_the_record(&self) -> Local {
        Local::with(OpenSsh::new("ssh", self.home().join(".ssh").join("config")), None)
    }

    fn dure_dir(&self) -> PathBuf {
        self.home().join(".dure").join("ssh")
    }

    /// What the app does at start, before a window can register a Host.
    fn start_app(&self) {
        let openssh = OpenSsh::new("ssh", self.home().join(".ssh").join("config"));
        self.dure_keys().make_record_at_start(Some(&openssh)).unwrap();
    }

    /// The app's registry of SSH Hosts, holding the lab's server as `name`.
    fn register(&self, name: &str) {
        std::fs::create_dir_all(self.home().join(".dure")).unwrap();
        let registry = json!({ "version": 3, "sshHosts": [{
            "id": "host-1", "name": name, "sshConfigAlias": null, "knownHostsName": null,
            "host": "127.0.0.1", "port": self.port, "user": current_username(), "auth": "key",
            "keyPath": null,
        }] });
        std::fs::write(self.home().join(".dure").join("agents.json"), registry.to_string()).unwrap();
    }

    /// Dure's own SSH trust folder, in the lab's home.
    fn dure_keys(&self) -> DureKeys {
        DureKeys::at(self.home().join(".dure").join("ssh"))
    }

    fn dure_known_hosts(&self) -> PathBuf {
        self.dure_keys().known_hosts()
    }

    fn options(&self, host: &str, port: u16, user: &str, alias: Option<&str>) -> SshOptions {
        SshOptions {
            host: host.into(),
            port: Some(port),
            user: user.into(),
            auth: Some("key".into()),
            secret_id: None,
            password: None,
            key_path: Some(self.path("client_key").display().to_string()),
            for_phone: false,
            host_key_fingerprints: Vec::new(),
            ssh_config_alias: alias.map(str::to_string),
            known_hosts_name: None,
            route_digest: None,
        }
    }

    fn direct(&self) -> SshOptions {
        self.options("127.0.0.1", self.port, &current_username(), None)
    }

    /// What remote Hmux connects with, over russh.
    fn run_russh(&self, opts: &SshOptions, pins: Vec<String>) -> Result<String, String> {
        let request = SshTargetRequest {
            host_id: "host-1".into(),
            host: opts.host.clone(),
            port: opts.port.unwrap(),
            user: opts.user.clone(),
            auth: "key".into(),
            secret_id: None,
            key_path: opts.key_path.clone(),
            host_key_fingerprints: pins,
            ssh_config_alias: opts.ssh_config_alias.clone(),
            known_hosts_name: opts.known_hosts_name.clone(),
            route_digest: opts.route_digest.clone(),
        };
        let mut config = build_config_from(&request, &self.local())?;
        config.command = "printf routed".into();
        execute_bounded_over_ssh(config, Duration::from_secs(20))
            .map(|output| String::from_utf8(output.stdout).unwrap())
            .map_err(|error| error.to_string())
    }

    /// The SHA-256 pin of one of the lab's keys.
    fn pin(&self, key: &str) -> String {
        let listed = Command::new("ssh-keygen")
            .arg("-lf")
            .arg(self.path(&format!("{key}.pub")))
            .output()
            .unwrap();
        let listed = String::from_utf8(listed.stdout).unwrap();
        listed.split_whitespace().nth(1).unwrap().to_string()
    }

    /// A command of the app, on a connection of its own: a key named once more
    /// than before is another login.
    fn run(&self, opts: &SshOptions) -> Result<String, String> {
        static RUNS: AtomicUsize = AtomicUsize::new(0);
        let mut config = config_from(opts, &self.local())?;
        if let SshAuthentication::PrivateKey { openssh_pem, .. } = config.authentication {
            let times = RUNS.fetch_add(1, Ordering::Relaxed) + 2;
            config.authentication = SshAuthentication::Automatic {
                agent: false,
                keys: vec![openssh_pem; times],
            };
        }
        run_with(config, "printf routed", &[], DEFAULT_BUDGET).map(|said| said.stdout)
    }

    /// The same on the connection there is.
    fn run_shared(&self, opts: &SshOptions) -> Result<String, String> {
        let config = config_from(opts, &self.local())?;
        run_with(config, "printf routed", &[], DEFAULT_BUDGET).map(|said| said.stdout)
    }

    /// The logins sshd has logged. The listener hands each connection to a
    /// child of its own, which writes that connection's lines to the log, so
    /// this waits until every child left is a connection that logged in. A
    /// fixed wait instead read 0 where a loaded runner wrote the line late.
    /// The app keeps a connection for its next command, so waiting for the
    /// last child to go would wait until the deadline.
    fn logins(&self) -> usize {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            // The children first: one that ends before the log is read is
            // then no longer among the open ones, and this looks again.
            let connections = self.connections();
            let log = std::fs::read_to_string(self.path("sshd.log")).unwrap_or_default();
            let (logins, open) = logins_in(&log);
            if connections == open || Instant::now() >= deadline {
                return logins;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// How many children the listener has, each a connection it handles.
    /// Without pgrep this would wait for nothing, so it fails instead.
    fn connections(&self) -> usize {
        let listed = Command::new("pgrep")
            .args(["-P", &self.server.id().to_string()])
            .output()
            .expect("pgrep lists the sshd listener's children");
        listed
            .stdout
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .count()
    }
}

/// The logins in an sshd log, and how many of them it doesn't say have ended.
/// A connection's lines name it by the client's port.
fn logins_in(log: &str) -> (usize, usize) {
    const ENDS: [&str; 5] = [
        "Received disconnect from",
        "Disconnected from",
        "Connection closed by",
        "Connection reset by",
        "Read error from remote host",
    ];
    let port = |line: &str| {
        line.split_once(" port ")?
            .1
            .split([' ', ':'])
            .next()
            .map(String::from)
    };
    let (mut logins, mut open) = (0, HashSet::new());
    for line in log.lines() {
        if line.starts_with("Accepted publickey") {
            logins += 1;
            open.extend(port(line));
        } else if ENDS.iter().any(|end| line.starts_with(end)) {
            if let Some(port) = port(line) {
                open.remove(&port);
            }
        }
    }
    (logins, open.len())
}

/// As OpenSSH 9.2 and 10.3 write them: two logins, one of them ended, and a
/// connection that was refused.
#[test]
fn a_login_is_open_until_the_log_says_its_connection_ended() {
    let log = "Connection from 127.0.0.1 port 501 on 127.0.0.1 port 22\n\
        Accepted publickey for me from 127.0.0.1 port 501 ssh2: ED25519 SHA256:x\n\
        Accepted publickey for me from 127.0.0.1 port 502 ssh2: ED25519 SHA256:x\n\
        Failed publickey for me from 127.0.0.1 port 503 ssh2: ED25519 SHA256:y\n\
        Connection closed by authenticating user me 127.0.0.1 port 503 [preauth]\n";
    assert_eq!(logins_in(log), (2, 2));
    for end in [
        "Received disconnect from 127.0.0.1 port 501:11: disconnected by user",
        "Disconnected from user me 127.0.0.1 port 501",
        "Connection closed by 127.0.0.1 port 501",
        "Connection reset by 127.0.0.1 port 501",
        "Read error from remote host 127.0.0.1 port 501: Connection reset by peer",
    ] {
        assert_eq!(logins_in(&format!("{log}{end}\n")), (2, 1), "{end}");
    }
}

/// A Host that follows `alias`, saved with what `ssh -G` names for it and the
/// known_hosts name of that machine.
fn aliased(lab: &Lab, alias: &str) -> SshOptions {
    let name = if alias.ends_with(".lab") {
        "db-trust".to_string()
    } else {
        format!("[127.0.0.1]:{}", lab.port)
    };
    known_as(
        lab.options("127.0.0.1", lab.port, &current_username(), Some(alias)),
        &name,
    )
}

fn known_as(opts: SshOptions, name: &str) -> SshOptions {
    SshOptions {
        known_hosts_name: Some(name.into()),
        ..opts
    }
}

/// The app opens a Host's gateway for itself as the person's, and its phone
/// hub opens one on the same Host for a phone as a phone's.
#[test]
fn the_app_opens_a_hosts_gateway_for_the_person_and_its_hub_for_a_phone() {
    let lab = Lab::start();
    let request = SshTargetRequest {
        host_id: "host-1".into(),
        host: "127.0.0.1".into(),
        port: lab.port,
        user: current_username(),
        auth: "key".into(),
        secret_id: None,
        key_path: Some(lab.path("client_key").display().to_string()),
        host_key_fingerprints: vec![lab.pin("host_key")],
        ssh_config_alias: None,
        known_hosts_name: None,
        route_digest: None,
    };
    let local = lab.local();
    assert_eq!(
        build_config_from(&request, &local).unwrap().command,
        gateway_invocation_for(GatewayLogin::Person, false)
    );
    assert_eq!(
        hub_config_from(&request, &local).unwrap().command,
        gateway_invocation_for(GatewayLogin::Phone, false)
    );
}

#[test]
fn a_request_without_fingerprints_is_pinned_to_known_hosts() {
    let lab = Lab::start();
    let endpoint = format!("[127.0.0.1]:{}", lab.port);

    let unenrolled = lab.run(&lab.direct()).unwrap_err();
    assert!(
        unenrolled.starts_with(&format!(
            "remote_hmux_host_untrusted: {endpoint} has no enrolled known_hosts key"
        )),
        "{unenrolled}"
    );
    assert_eq!(
        lab.logins(),
        0,
        "credentials were offered to an unpinned host"
    );

    lab.trust(&[(&endpoint, "other_key")]);
    let impostor = lab.run(&lab.direct()).unwrap_err();
    assert!(
        impostor.starts_with(&format!(
            "127.0.0.1:{} offered",
            lab.port
        )) && impostor.contains(&format!(
            "-p {} -l {} -- 127.0.0.1`, and check and accept the new key",
            lab.port,
            current_username()
        )),
        "{impostor}"
    );
    assert_eq!(lab.logins(), 0);

    lab.trust(&[]);
    lab.follow(&unenrolled);
    assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");
    assert_eq!(lab.logins(), 1);
}

/// OpenSSH files a `HostKeyAlias` key under the alias alone, whatever the
/// port.
#[test]
fn an_alias_goes_where_openssh_resolves_it_and_is_pinned_under_its_name() {
    let lab = Lab::start();
    let alias = aliased(&lab, "db.lab");
    let unenrolled = lab.run(&alias).unwrap_err();
    assert!(
        unenrolled.starts_with("remote_hmux_host_untrusted: db-trust has no enrolled")
            && unenrolled.contains("-- db.lab`"),
        "{unenrolled}"
    );
    let parts = serde_json::to_value(ssh_host_refusal(unenrolled.clone())).unwrap();
    assert_eq!(
        (&parts["reason"], &parts["name"], &parts["jumpHost"]),
        (&json!("unknown"), &json!("db-trust"), &json!(false))
    );
    assert_eq!(lab.logins(), 0);

    lab.follow(&unenrolled);
    let enrolled = std::fs::read_to_string(lab.known_hosts()).unwrap();
    assert!(enrolled.contains("\ndb-trust ssh-ed25519 "), "{enrolled}");
    let before = lab.logins();
    assert_eq!(lab.run(&alias).unwrap(), "routed");
    // The jump host, then the endpoint over the jump's forwarded stream.
    assert_eq!(lab.logins(), before + 2);
}

#[test]
fn a_host_trusted_for_remote_hmux_is_trusted_by_every_connection() {
    let lab = Lab::start();
    let local = lab.local();
    let direct = SshEndpoint {
        host: "127.0.0.1".into(),
        port: lab.port,
    };
    // Never trusted: the remote Hmux trust command and a command refuse alike.
    let user = current_username();
    let named = SavedAlias {
        known_as: Some("db-trust"),
        route_digest: None,
    };
    let saved = saved_host(&direct, &user, named, None);
    let russh = local.host_fingerprints(saved, None).unwrap_err();
    let command = lab.run(&lab.direct()).unwrap_err();
    assert_eq!(russh, command);

    lab.trust(&[
        (&format!("[127.0.0.1]:{}", lab.port), "host_key"),
        ("db-trust", "host_key"),
    ]);
    for (alias, opts) in [
        (None, lab.direct()),
        (Some("db.lab"), aliased(&lab, "db.lab")),
    ] {
        // What remote Hmux pins the Host to...
        let pins = local.host_fingerprints(saved, alias).unwrap();
        assert_eq!(lab.run_russh(&opts, pins.clone()).unwrap(), "routed");
        // ...is what a command checks, whether it is handed those pins or
        // looks them up itself.
        assert_eq!(lab.run(&opts).unwrap(), "routed");
        let handed = SshOptions {
            host_key_fingerprints: pins,
            ..opts
        };
        assert_eq!(lab.run(&handed).unwrap(), "routed");
    }
}

/// Nothing signs in to a server whose key is not the one on file.
#[test]
fn a_command_is_refused_at_a_key_that_is_not_on_file() {
    let lab = Lab::start();
    let endpoint = format!("[127.0.0.1]:{}", lab.port);
    let hosts = [lab.direct(), aliased(&lab, "db.lab")];
    for on_file in [&[][..], &[(endpoint.as_str(), "other_key")]] {
        lab.trust(on_file);
        for opts in &hosts {
            lab.run(opts).unwrap_err();
        }
        assert_eq!(lab.logins(), 0, "{on_file:?}: credentials were offered");
    }
    lab.trust(&[(&endpoint, "host_key"), ("db-trust", "host_key")]);
    let handed = SshOptions {
        host_key_fingerprints: vec![lab.pin("other_key")],
        ..lab.direct()
    };
    let refusal = lab.run(&handed).unwrap_err();
    assert!(
        refusal.contains("offered an SSH host key that is not trusted for it"),
        "{refusal}"
    );
}

/// Folders and files are read on the connection commands and terminals share.
#[test]
fn folders_and_files_are_read_as_they_are() {
    use std::os::unix::ffi::OsStrExt;
    let lab = Lab::start();
    lab.trust(&[(&format!("[127.0.0.1]:{}", lab.port), "host_key")]);
    let files = || {
        let config = config_from(&lab.direct(), &lab.local()).unwrap();
        let open = converse_with(config, Runs::Subsystem("sftp"), Duration::from_secs(20));
        Files::over(open.unwrap()).unwrap()
    };
    let sftp = files();
    let folder = lab.path("it's \\ a 폴더");
    std::fs::create_dir(&folder).unwrap();
    let content = (0..300_000_u32)
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    std::fs::write(folder.join("large"), &content).unwrap();
    std::fs::write(folder.join("empty"), "").unwrap();
    std::os::unix::fs::symlink("large", folder.join("link")).unwrap();
    std::os::unix::fs::symlink(&folder, lab.path("way")).unwrap();
    // More than one answer holds.
    for number in 0..500 {
        std::fs::write(folder.join(format!("file-{number}")), "").unwrap();
    }

    let real = std::fs::canonicalize(&folder).unwrap();
    assert_eq!(sftp.realpath(&lab.path("way")).unwrap(), real);
    assert!(sftp.stat(&lab.path("way")).unwrap().is_dir());
    let large = folder.join("large");
    let facts = sftp.stat(&large).unwrap();
    let written = std::fs::metadata(&large).unwrap().modified().unwrap();
    let written = written.duration_since(std::time::UNIX_EPOCH).unwrap();
    assert!(facts.is_file());
    assert_eq!(facts.size, Some(content.len() as u64));
    assert_eq!(facts.mtime, Some(written.as_secs()));

    let entries = sftp.readdir(&folder).unwrap();
    assert_eq!(entries.len(), 503);
    let link = entries
        .iter()
        .find(|(path, _)| *path == folder.join("link"));
    assert!(link.unwrap().1.is_symlink(), "a listing follows no link");

    for (start, most) in [
        (0, 65_536),
        (0, content.len() + 9),
        (1_100_000, 131_072),
        (7, 40_001),
    ] {
        let end = content.len().min(start + most);
        let read = sftp.read(&large, start as u64, most).unwrap();
        assert!(read == content[start..end], "{start} {most}");
    }
    assert!(sftp.read(&folder.join("empty"), 0, 10).unwrap().is_empty());

    let missing = sftp.stat(&folder.join("missing")).unwrap_err();
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    std::fs::set_permissions(folder.join("empty"), PermissionsExt::from_mode(0o0)).unwrap();
    if std::fs::File::open(folder.join("empty")).is_err() {
        let locked = sftp.read(&folder.join("empty"), 0, 1).unwrap_err();
        assert_eq!(locked.kind(), std::io::ErrorKind::PermissionDenied);
    }
    // A refusal ends nothing: the next question is answered.
    assert!(sftp.stat(&large).is_ok());

    // A Mac keeps no name that is not UTF-8.
    let odd = folder.join(std::ffi::OsStr::from_bytes(b"\xff"));
    if std::fs::write(&odd, "").is_ok() {
        assert_eq!(sftp.names(&folder).unwrap().len(), 504);
        assert_eq!(sftp.readdir(&folder).unwrap().len(), 503);
    }

    // sshd takes ten channels on a connection: each was closed again.
    for _ in 0..25 {
        files().stat(&large).unwrap();
    }
    assert_eq!(lab.run_shared(&lab.direct()).unwrap(), "routed");
    assert_eq!(lab.logins(), 1);
}

/// Servers that answer as OpenSSH's never does. Requests are numbered from 0.
#[test]
fn answers_are_taken_for_what_they_are() {
    let lab = Lab::start();
    lab.trust(&[(&format!("[127.0.0.1]:{}", lab.port), "host_key")]);
    let packet =
        |kind: u8, id: u32, body: &[u8]| string(&[&[kind][..], &id.to_be_bytes(), body].concat());
    // The version in an answer without a number, and the handle of the first.
    let opened = [string(&[2, 0, 0, 0, 3]), packet(102, 0, &string(b"h"))].concat();
    let ended = |id| packet(101, id, &1_u32.to_be_bytes());
    let named = |id, name: &[u8], times: u32| {
        let entry = [string(name), string(b""), vec![0; 4]].concat();
        let entries = entry.repeat(times as usize);
        packet(104, id, &[&times.to_be_bytes()[..], &entries].concat())
    };
    let data = |id, bytes: &[u8]| packet(103, id, &string(bytes));
    let served_by = |server: &str, answers: &[Vec<u8>]| {
        std::fs::write(lab.path("said"), [&opened[..], &answers.concat()].concat()).unwrap();
        let config = config_from(&lab.direct(), &lab.local()).unwrap();
        let open = converse_with(config, Runs::Subsystem(server), Duration::from_secs(20));
        Files::over(open.unwrap()).unwrap()
    };
    let served = |answers: &[Vec<u8>]| served_by("said", answers);
    let (path, block) = (Path::new("/x"), 32 * 1024);

    // The closing is answered too, or the client waits as long as it may.
    let listed = served(&[named(1, b"a", 1), ended(2), ended(3)]).names(path).unwrap();
    assert_eq!(listed.len(), 1);
    // Cut off after the second question, a listing is not a shorter one.
    let cut = served_by("cut", &[named(1, b"a", 1)]);
    cut.names(path).unwrap_err();
    assert!(cut.stat(path).is_err(), "nothing more is asked");
    // Nor is what a reader that passes over errors found until then.
    let found = cut.find(|cut| Ok(cut.names(path).unwrap_or_default()));
    assert!(found.unwrap_err().starts_with("Read files over SFTP: "));
    let endless = (1..60).map(|id| named(id, b".", 2_000)).collect::<Vec<_>>();
    let endless = served(&endless).names(path).unwrap_err();
    assert!(endless.to_string().contains("too many"), "{endless}");

    let (first, second) = (vec![1; block], vec![2; block]);
    let swapped = served(&[data(2, &second), data(1, &first), ended(3)]);
    assert!(swapped.read(path, 0, 2 * block).unwrap() == [first, second].concat());
    // The rest of a short answer is asked for again, up to the end.
    let short = served(&[data(1, b"abc"), data(2, b"de"), ended(3), ended(4)]);
    assert_eq!(short.read(path, 0, 10).unwrap(), b"abcde");
    for wrong in [
        data(9, b"abc"),
        data(0, b"abc"),
        data(1, b"longer than asked"),
    ] {
        assert!(served(&[wrong, ended(2)]).read(path, 0, 3).is_err());
    }
    let twice = served(&[data(1, b"abc"), data(1, b"abc")]);
    assert!(twice.read(path, 0, 2 * block).is_err());
}

/// The server has an ed25519 key as well, which a client asks for first by
/// itself.
#[test]
fn a_host_known_only_by_its_rsa_key_is_asked_for_that_key() {
    let lab = Lab::start();
    lab.trust(&[(&format!("[127.0.0.1]:{}", lab.port), "host_rsa")]);
    assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");
    let endpoint = SshEndpoint {
        host: "127.0.0.1".into(),
        port: lab.port,
    };
    let saved = saved_host(&endpoint, "", SavedAlias::default(), None);
    let pins = lab.local().host_fingerprints(saved, None).unwrap();
    assert_eq!(
        known_hosts::types_of(&pins, || panic!("the lookup knows the type")),
        ["ssh-rsa"]
    );
    assert_eq!(lab.run_russh(&lab.direct(), pins).unwrap(), "routed");
}

/// Both clients advise from the lookup of the machine that was dialled, not of
/// the one the configuration sends that address to. `ssh` refuses the server
/// until the old key is gone, also where that is of a type the server has no key
/// of, and following the advice works.
#[test]
fn a_changed_key_is_refused_with_the_line_to_remove_and_the_key_to_accept() {
    for old_key in ["other_key", "old_ecdsa"] {
        let lab = Lab::start();
        lab.configure("Host 127.0.0.1\n HostName elsewhere.invalid");
        let name = format!("[127.0.0.1]:{}", lab.port);
        lab.trust(&[(&name, old_key)]);
        let [_, (_, parts)] = lab.refusals(old_key).map(|(text, parts)| {
            assert!(
                text.contains("showed a different host key than the one on file"),
                "{text}"
            );
            assert_eq!((&parts["reason"], &parts["name"]), (&json!("changed"), &json!(name)));
            let old = &parts["onFile"][0];
            // The jump host's line comes first.
            assert_eq!(
                (&old["file"], &old["lines"]),
                (&json!(lab.known_hosts().display().to_string()), &json!([2]))
            );
            (text, parts)
        });
        let connect = parts["connect"].as_str().unwrap();
        assert!(connect.contains(" -o HostName=127.0.0.1 "), "{connect}");
        let before = std::fs::read_to_string(lab.known_hosts()).unwrap();
        let said = lab.run_as_told(connect);
        assert!(said.contains("HOST IDENTIFICATION HAS CHANGED"), "{old_key}: {said}");
        assert_eq!(std::fs::read_to_string(lab.known_hosts()).unwrap(), before);

        let forget = parts["onFile"][0]["forget"].as_str().unwrap();
        let removed = Command::new("/bin/sh").args(["-c", forget]).output().unwrap();
        assert!(removed.status.success(), "{forget}: {removed:?}");
        lab.follow(&format!("`{connect}`"));
        assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");
    }
}

/// A key on file for the machine's port 22 is another server's. `ssh` takes the
/// server on this port for a new one, so it is accepted beside that key.
#[test]
fn a_key_on_file_without_the_port_is_never_offered_for_removal() {
    for other_server in ["other_key", "old_ecdsa"] {
        let lab = Lab::start();
        lab.trust(&[("127.0.0.1", other_server)]);
        let [(_, parts), _] = lab.refusals(other_server).map(|(text, parts)| {
            assert!(
                text.contains("has no enrolled known_hosts key") && !text.contains("ssh-keygen"),
                "{text}"
            );
            assert_eq!(
                (&parts["reason"], &parts["name"]),
                (&json!("unknown"), &json!(format!("[127.0.0.1]:{}", lab.port)))
            );
            (text, parts)
        });
        lab.follow(&format!("`{}`", parts["connect"].as_str().unwrap()));
        assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");
        let kept = format!("127.0.0.1 {}", lab.key_line(other_server));
        let known_hosts = std::fs::read_to_string(lab.known_hosts()).unwrap();
        assert!(known_hosts.lines().any(|line| line == kept), "{known_hosts}");
    }
}

/// `ssh` refuses a revoked key whatever is on file, so the key that is on file
/// is not the one to remove.
#[test]
fn a_server_that_shows_a_revoked_key_comes_with_no_command() {
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let list = lab.path("revoked_list");
    std::fs::write(&list, format!("{}\n", lab.key_line("host_key"))).unwrap();
    let binary = lab.path("revoked_krl");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-k", "-f"])
        .args([&binary, &lab.path("host_key.pub")])
        .status()
        .unwrap();
    assert!(made.success());
    let marked = format!("@revoked {name}");
    for (marker, file) in [
        (Some(marked.as_str()), None),
        (Some("@revoked 127.0.0.1"), None),
        (None, Some(&list)),
        (None, Some(&binary)),
    ] {
        lab.configure(&file.map_or_else(String::new, |file| {
            format!("Host *\n RevokedHostKeys {}", file.display())
        }));
        let on_file = (name.as_str(), "other_key");
        lab.trust(&[&[on_file][..], &marker.map(|name| (name, "host_key")).into_iter().collect::<Vec<_>>()].concat());
        for (text, parts) in lab.refusals("other_key") {
            assert!(
                text.contains("marked as revoked") && !text.contains('`'),
                "{marker:?} {file:?}: {text}"
            );
            assert_eq!(
                parts,
                json!({ "name": name, "jumpHost": false, "reason": "shownRevoked" })
            );
        }
    }
    // With the good key removed, `ssh` still does not take the revoked one.
    lab.trust(&[]);
    let before = std::fs::read_to_string(lab.known_hosts()).unwrap();
    let said = lab.run_as_told(&format!(
        "ssh -o StrictHostKeyChecking=ask -o BatchMode=no -p {} -- 127.0.0.1",
        lab.port
    ));
    assert!(said.to_lowercase().contains("revoked"), "{said}");
    assert_eq!(std::fs::read_to_string(lab.known_hosts()).unwrap(), before);
}

/// A saved request can be older than known_hosts.
#[test]
fn a_key_accepted_since_the_request_is_not_offered_for_removal() {
    let lab = Lab::start();
    lab.trust(&[(&format!("[127.0.0.1]:{}", lab.port), "host_key")]);
    for (text, parts) in lab.refusals("other_key") {
        assert!(
            text.contains("this request was made with other keys") && !text.contains('`'),
            "{text}"
        );
        assert_eq!(parts, serde_json::Value::Null);
    }
}

/// A server has no key of a type it was asked for before the one it showed. It
/// may have one of a type that came later, or that this client cannot ask for.
#[test]
fn another_key_type_is_a_changed_key_only_where_it_was_asked_for_first() {
    let lab = Lab::start();
    let opts = lab.direct();
    let endpoint = SshEndpoint { host: opts.host.clone(), port: lab.port };
    lab.trust(&[(&format!("[127.0.0.1]:{}", lab.port), "host_rsa")]);
    let saved = saved_host(&endpoint, &opts.user, SavedAlias::default(), opts.auth.as_deref());
    let openssh = lab.local().openssh;
    let (_, known_host) = openssh.locate(saved, None, Duration::from_secs(10)).unwrap();
    let shown = ShownKey {
        key_type: Some("ssh-ed25519".into()),
        fingerprint: Some(lab.pin("host_key")),
        ..ShownKey::default()
    };
    for (asked, changed) in [
        (&["rsa-sha2-512", "ssh-ed25519"][..], true),
        (&["ssh-ed25519", "rsa-sha2-512"], false),
        (&["ssh-ed25519"], false),
    ] {
        let case = RejectedKey::of(&known_host, &shown, asked);
        let RejectedKey::Other(other) = &case else {
            panic!("{case:?}");
        };
        assert_eq!(matches!(other, OtherHostKey::Changed { .. }), changed, "{asked:?}");
        let connect = case.sentence();
        assert_eq!(connect.contains(" -o UpdateHostKeys=yes "), !changed, "{connect}");
    }
}

/// The app keeps the pins of a Host it knew, and known_hosts may change since.
#[test]
fn a_rejected_key_with_nothing_on_file_is_an_unknown_host() {
    let lab = Lab::start();
    let opts = SshOptions {
        host_key_fingerprints: vec![lab.pin("other_key")],
        ..lab.direct()
    };
    let refused = lab.run(&opts).unwrap_err();
    assert!(refused.contains("has no enrolled known_hosts key"), "{refused}");
    lab.follow(&refused);
}

#[test]
fn a_certificate_authority_does_not_hide_a_key_and_is_not_one() {
    let lab = Lab::start();
    let endpoint = format!("[127.0.0.1]:{}", lab.port);
    let authority = "@cert-authority [127.0.0.1]:*";

    lab.trust(&[(authority, "other_key"), (&endpoint, "host_key")]);
    assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");

    // Filed without the port it is found as well, as OpenSSH finds it.
    for authority in [authority, "@cert-authority 127.0.0.1"] {
        lab.trust(&[(authority, "other_key")]);
        let refusal = lab.run(&lab.direct()).unwrap_err();
        assert!(refusal.contains("certificate authority"), "{refusal}");
    }
    let only_authority = lab.run(&lab.direct()).unwrap_err();
    assert!(
        only_authority.contains("trusted only through a certificate authority"),
        "{only_authority}"
    );
    lab.follow(&only_authority);
    assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");
}

#[test]
fn a_revoked_key_is_refused_wherever_it_is_revoked() {
    let lab = Lab::start();
    let endpoint = format!("[127.0.0.1]:{}", lab.port);
    let refused = |how: &str| {
        let refusal = lab.run(&lab.direct()).unwrap_err();
        assert!(refusal.contains("marked as revoked"), "{how}: {refusal}");
    };

    lab.trust(&[("@revoked *", "host_key"), (&endpoint, "host_key")]);
    refused("known_hosts");

    lab.trust(&[(&endpoint, "host_key")]);
    let global = lab.path("global_hosts");
    std::fs::write(
        &global,
        format!("@revoked * {}\n", lab.key_line("host_key")),
    )
    .unwrap();
    refused("global known_hosts");
    std::fs::remove_file(global).unwrap();

    let list = lab.path("revoked");
    lab.configure(&format!("RevokedHostKeys {}", list.display()));
    let unreadable = lab.run(&lab.direct()).unwrap_err();
    assert!(
        unreadable.contains("RevokedHostKeys file") && unreadable.contains("could not be checked"),
        "{unreadable}"
    );
    std::fs::write(&list, format!("{}\n", lab.key_line("other_key"))).unwrap();
    assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");
    std::fs::write(&list, format!("{}\n", lab.key_line("host_key"))).unwrap();
    refused("a list of keys");
    for (key, revoked) in [("other_key", false), ("host_key", true)] {
        std::fs::remove_file(&list).unwrap();
        let made = Command::new("ssh-keygen")
            .args(["-q", "-k", "-f"])
            .arg(&list)
            .arg(lab.path(&format!("{key}.pub")))
            .status()
            .unwrap();
        assert!(made.success());
        if revoked {
            refused("a binary revocation list");
        } else {
            assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");
        }
    }
    assert_eq!(lab.logins(), 2);
}

/// The files are the ones OpenSSH reads for that Host and no other: named in
/// an included file, with a space and a token in the name, or kept by the
/// administrator.
#[test]
fn each_host_is_trusted_by_its_own_known_hosts_files() {
    let lab = Lab::start();
    let included = lab.path("included config");
    let own = lab.path("own known hosts.db-trust");
    std::fs::write(
        &included,
        format!(
            "Host own.lab\n UserKnownHostsFile \"{}/own known hosts.%k\"\n\
             Host forgetful.lab\n UserKnownHostsFile /dev/null {}\n",
            lab.directory.path().display(),
            lab.known_hosts().display()
        ),
    )
    .unwrap();
    lab.configure(&format!("Include \"{}\"", included.display()));
    std::fs::write(&own, format!("db-trust {}\n", lab.key_line("host_key"))).unwrap();

    assert_eq!(lab.run(&aliased(&lab, "own.lab")).unwrap(), "routed");
    let other = lab.run(&aliased(&lab, "db.lab")).unwrap_err();
    assert!(other.contains("no enrolled known_hosts key"), "{other}");
    // `ssh` stores an accepted key in the first file only.
    let forgetful = lab.run(&aliased(&lab, "forgetful.lab")).unwrap_err();
    assert!(
        forgetful.contains("a key you accept would be forgotten"),
        "{forgetful}"
    );

    let global = lab.path("global_hosts");
    std::fs::write(&global, format!("db-trust {}\n", lab.key_line("host_key"))).unwrap();
    assert_eq!(lab.run(&aliased(&lab, "db.lab")).unwrap(), "routed");
}

#[test]
fn a_hashed_entry_is_found_for_a_name_in_another_case() {
    let lab = Lab::start();
    lab.configure("HashKnownHosts yes");
    let endpoint = SshEndpoint {
        host: "LocalHost".into(),
        port: lab.port,
    };
    let refusal = lab
        .local()
        .host_fingerprints(saved_host(&endpoint, "", SavedAlias::default(), None), None)
        .unwrap_err();
    lab.follow(&refusal);
    let enrolled = std::fs::read_to_string(lab.known_hosts()).unwrap();
    assert!(enrolled.contains("\n|1|"), "{enrolled}");
    assert_eq!(
        lab.local()
            .host_fingerprints(saved_host(&endpoint, "", SavedAlias::default(), None), None)
            .unwrap()
            .len(),
        1
    );
}

/// Dure dials the address it was given, so the suggested command must not
/// follow a configuration that sends that name elsewhere.
#[test]
fn a_configured_name_does_not_move_the_command_to_another_machine() {
    let lab = Lab::start();
    lab.configure("Host 127.0.0.1\n HostName elsewhere.invalid");
    let refusal = lab.run(&lab.direct()).unwrap_err();
    assert!(refusal.contains("-o HostName=127.0.0.1 "), "{refusal}");
    lab.follow(&refusal);
    assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");
}

/// OpenSSH falls back to a key filed without its port, but only while none is
/// filed with it.
#[test]
fn a_key_filed_without_its_port_is_the_fallback_openssh_makes_it() {
    let lab = Lab::start();
    let endpoint = format!("[127.0.0.1]:{}", lab.port);

    lab.trust(&[("127.0.0.1", "host_key")]);
    assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");

    lab.trust(&[(&endpoint, "other_key"), ("127.0.0.1", "host_key")]);
    let changed = lab.run(&lab.direct()).unwrap_err();
    assert!(changed.contains("offered an SSH host key"), "{changed}");

    for revoked in ["@revoked 127.0.0.1", &format!("@revoked {endpoint}")] {
        lab.trust(&[("127.0.0.1", "host_key"), (revoked, "host_key")]);
        let refusal = lab.run(&lab.direct()).unwrap_err();
        assert!(
            refusal.contains("marked as revoked"),
            "{revoked}: {refusal}"
        );
    }
    assert_eq!(lab.logins(), 1);
}

/// Each setting keeps OpenSSH from asking, or makes it file the key elsewhere,
/// and the command still enrols it.
#[test]
fn the_suggested_command_works_whatever_the_configuration_says() {
    let lab = Lab::start();
    let own = lab.path("own_hosts");
    let keys = lab.path("command_keys");
    std::fs::write(
        &keys,
        format!("[127.0.0.1]:{} {}\n", lab.port, lab.key_line("host_key")),
    )
    .unwrap();
    for (setting, undone_by) in [
        (
            "NoHostAuthenticationForLocalhost yes".to_string(),
            " -o NoHostAuthenticationForLocalhost=no ",
        ),
        (
            format!("ControlPath {}/cm-%C", lab.home().display()),
            " -o ControlPath=none ",
        ),
        (
            format!("KnownHostsCommand /bin/cat {}", keys.display()),
            " -o KnownHostsCommand=none ",
        ),
        (
            format!(
                "Match user {}\n UserKnownHostsFile {} {}\nMatch all",
                current_username(),
                lab.known_hosts().display(),
                own.display()
            ),
            " -l ",
        ),
    ] {
        lab.trust(&[]);
        lab.configure(&setting);
        let refusal = lab.run(&lab.direct()).unwrap_err();
        assert!(refusal.contains(undone_by), "{refusal}");
        lab.follow(&refusal);
        assert_eq!(lab.run(&lab.direct()).unwrap(), "routed", "{setting}");
    }
}

/// `ssh` meets the jump host first, and its options do not reach that far.
#[test]
fn an_unknown_jump_host_is_named_before_the_host_behind_it() {
    let lab = Lab::start();
    let alias = aliased(&lab, "db.lab");
    lab.trust_only(&[("db-trust", "host_key")]);
    let refusal = lab.run(&alias).unwrap_err();
    assert!(
        refusal.contains("the jump host jump-trust has no enrolled")
            && refusal.contains("-- jump`"),
        "{refusal}"
    );
    let parts = serde_json::to_value(ssh_host_refusal(refusal.clone())).unwrap();
    assert_eq!(
        (&parts["reason"], &parts["name"], &parts["jumpHost"]),
        (&json!("unknown"), &json!("jump-trust"), &json!(true))
    );
    assert_eq!(lab.logins(), 0);
    lab.follow(&refusal);
    assert_eq!(lab.run(&alias).unwrap(), "routed");

    // Only `ssh` passes the jump host, so what only `ssh` can check is enough.
    lab.trust_only(&[
        ("@cert-authority jump-trust", "other_key"),
        ("db-trust", "host_key"),
    ]);
    let dialled = lab.run(&alias).unwrap_err();
    assert!(
        !dialled.contains("has no enrolled known_hosts key"),
        "{dialled}"
    );
}

/// `second` answers only to a connection that comes through `jump`, as one on
/// a private network does.
#[test]
fn an_unknown_later_jump_host_is_enrolled_through_the_hops_before_it() {
    let lab = Lab::start();
    lab.configure(&format!(
        "Host second\n HostName 127.0.0.1\n Port {}\n User {}\n IdentityFile {}\n \
         HostKeyAlias second-trust\n ProxyCommand false\n\
         Host chain.lab\n ProxyJump jump,second",
        lab.port,
        current_username(),
        lab.path("client_key").display()
    ));
    lab.trust(&[("db-trust", "host_key")]);
    let alias = aliased(&lab, "chain.lab");
    let refusal = lab.run(&alias).unwrap_err();
    assert!(
        refusal.contains("the jump host second-trust has no enrolled")
            && refusal.contains(" -J jump -- second`"),
        "{refusal}"
    );
    assert_eq!(lab.logins(), 0);
    lab.follow(&refusal);
    assert_eq!(lab.run(&alias).unwrap(), "routed");
}

/// Without its block the alias is only a name, and whoever answers to it would
/// be offered the Host's credentials.
#[test]
fn an_alias_gone_from_the_configuration_is_not_dialled() {
    let lab = Lab::start();
    let refusal = lab.run(&aliased(&lab, "localhost")).unwrap_err();
    assert!(
        refusal.starts_with("The SSH config no longer has an address for “localhost”"),
        "{refusal}"
    );

    // One that never named an address loses its account and its port.
    let bare = lab.options("bare", 2200, "ops", Some("bare"));
    lab.configure("Host bare\n Port 2200\n User ops");
    let known = lab.run(&bare).unwrap_err();
    assert!(known.contains("no enrolled known_hosts key"), "{known}");
    lab.configure("");
    let gone = lab.run(&bare).unwrap_err();
    assert!(
        gone.contains("port 22, but this Host was saved as ops at bare, port 2200"),
        "{gone}"
    );
    assert_eq!(lab.logins(), 0);
}

fn with_password(opts: SshOptions) -> SshOptions {
    SshOptions {
        auth: Some("password".into()),
        password: Some("saved-secret".into()),
        ..opts
    }
}

/// What the Host dialog is told about the alias of `opts`.
fn alias_report(lab: &Lab, opts: &SshOptions) -> serde_json::Value {
    let saved = SshConfigAliasHost {
        host: opts.host.clone(),
        port: opts.port.unwrap(),
        user: opts.user.clone(),
        auth: opts.auth.clone().unwrap(),
        known_hosts_name: opts.known_hosts_name.clone(),
        route_digest: opts.route_digest.clone(),
    };
    let alias = opts.ssh_config_alias.as_deref().unwrap();
    serde_json::to_value(lab.local().alias_route(alias, Some(&saved)).unwrap()).unwrap()
}

fn assert_asks(lab: &Lab, opts: &SshOptions) {
    let next = "Edit the Host to check the new address and save it";
    assert_asks_saying(lab, opts, "now leads to", next);
}

/// Both clients and the Host dialog refuse `opts`, saying `what` and `next`,
/// before anything logs in.
fn assert_asks_saying(lab: &Lab, opts: &SshOptions, what: &str, next: &str) {
    let logins = lab.logins();
    for refusal in [
        lab.run(opts).unwrap_err(),
        lab.local()
            .host_fingerprints(
                saved_host(
                    &SshEndpoint {
                        host: opts.host.clone(),
                        port: opts.port.unwrap(),
                    },
                    &opts.user,
                    saved_alias(&opts.known_hosts_name, &opts.route_digest),
                    opts.auth.as_deref(),
                ),
                opts.ssh_config_alias.as_deref(),
            )
            .unwrap_err(),
    ] {
        assert!(refusal.contains(what) && refusal.contains(next), "{refusal}");
    }
    assert_eq!(alias_report(lab, opts)["accepted"], false);
    assert_eq!(lab.logins(), logins);
}

/// Another address of the same machine, as at home and at the office. The
/// machine is known by a key that is trusted for both.
#[test]
fn a_key_login_follows_its_alias_to_another_address_of_the_same_machine() {
    let lab = Lab::start();
    let place = |host: &str| {
        lab.configure(&format!(
            "Host roaming\n HostName {host}\n Port {}\n User {}",
            lab.port,
            current_username()
        ));
    };
    let home = format!("[127.0.0.1]:{}", lab.port);
    let office = format!("[localhost]:{}", lab.port);
    let roaming = aliased(&lab, "roaming");
    place("localhost");

    // The office key is not trusted yet: that comes first, as for any Host.
    lab.trust(&[(&home, "host_key")]);
    let unknown = lab.run(&roaming).unwrap_err();
    assert!(unknown.contains("no enrolled known_hosts key"), "{unknown}");

    // A key filed without its port is no proof of the machine on that port.
    lab.trust(&[("127.0.0.1", "host_key"), (&office, "host_key")]);
    assert_asks(&lab, &roaming);

    lab.trust(&[(&home, "host_key"), (&office, "host_key")]);
    let pins = vec![lab.pin("host_key")];
    assert_eq!(lab.run(&roaming).unwrap(), "routed");
    assert_eq!(lab.run_russh(&roaming, pins).unwrap(), "routed");
    let report = alias_report(&lab, &roaming);
    assert_eq!((&report["accepted"], &report["host"]), (&true.into(), &"localhost".into()));

    // A saved password is for the address it was saved with.
    assert_asks(&lab, &with_password(aliased(&lab, "roaming")));

    // Another machine: its key is trusted, but not for the saved address.
    lab.trust(&[(&home, "other_key"), (&office, "host_key")]);
    assert_asks(&lab, &roaming);
    lab.trust(&[(&office, "host_key")]);
    assert_asks(&lab, &roaming);

    // One of the office's keys is the saved machine's, and the machine that
    // answers holds the other.
    lab.trust(&[
        (&home, "other_key"),
        (&office, "other_key"),
        (&office, "host_key"),
    ]);
    let logins = lab.logins();
    let moved = lab.run(&roaming).unwrap_err();
    assert!(moved.contains("now leads to"), "{moved}");
    assert_eq!(alias_report(&lab, &roaming)["accepted"], false);
    let endpoint = SshEndpoint {
        host: roaming.host.clone(),
        port: lab.port,
    };
    let alias = saved_alias(&roaming.known_hosts_name, &roaming.route_digest);
    let saved = saved_host(&endpoint, &roaming.user, alias, None);
    let pins = lab.local().host_fingerprints(saved, Some("roaming")).unwrap();
    assert_eq!(pins, [lab.pin("other_key")]);
    assert_eq!(lab.logins(), logins);
}

fn configure_named(lab: &Lab, host: &str, port: u16, name: &str) {
    lab.configure(&format!(
        "Host named\n HostName {host}\n Port {port}\n User {}\n HostKeyAlias {name}",
        current_username()
    ));
}

/// The saved machine is looked up under the name it was saved with, and not
/// taken for another because the configuration gives that the same address or
/// the same alias.
#[test]
fn a_machine_is_told_by_the_known_hosts_name_it_was_saved_with() {
    let lab = Lab::start();
    let named = || known_as(aliased(&lab, "named"), "box");
    lab.trust(&[("box", "host_key"), ("new-box", "host_rsa")]);

    // Another address of it, also before Dure was there once.
    configure_named(&lab, "localhost", lab.port, "box");
    assert_eq!(lab.run(&named()).unwrap(), "routed");

    configure_named(&lab, "localhost", lab.port, "new-box");
    assert_asks(&lab, &named());
}

/// One private address behind two jump hosts, each with its own machine.
#[test]
fn another_machine_at_the_same_address_is_not_the_saved_one() {
    let lab = Lab::start();
    let site_a = || known_as(aliased(&lab, "named"), "db-a");
    configure_named(&lab, "127.0.0.1", lab.port, "db-b");
    lab.trust(&[("db-a", "other_key"), ("db-b", "host_key")]);
    for opts in [site_a(), with_password(site_a())] {
        assert_asks(&lab, &opts);
        let refusal = lab.run(&opts).unwrap_err();
        assert!(
            refusal.contains("known as db-b, but") && refusal.contains("known as db-a."),
            "{refusal}"
        );
    }
    // Pins looked up before the configuration changed.
    let stale = lab.run_russh(&site_a(), vec![lab.pin("other_key")]);
    assert!(stale.unwrap_err().contains("now leads to"));
    // A Host saved without a name was known by its address.
    let unnamed = SshOptions {
        known_hosts_name: None,
        ..site_a()
    };
    assert_asks(&lab, &unnamed);
    assert_eq!(lab.logins(), 0);

    // Only the name is new: the machine holds the key it was saved with.
    lab.trust(&[("db-a", "host_key"), ("db-b", "host_key")]);
    assert_eq!(lab.run(&site_a()).unwrap(), "routed");
    let pins = vec![lab.pin("host_key")];
    assert_eq!(lab.run_russh(&site_a(), pins).unwrap(), "routed");
    assert_asks(&lab, &with_password(site_a()));
}

/// A name can hold the keys of a whole pool. Every one is trusted, and only
/// the one that was presented tells the node a Host was saved with.
#[test]
fn two_nodes_under_one_known_hosts_name_are_two_machines() {
    let (lab, other) = (Lab::start(), Lab::start());
    std::fs::copy(
        lab.path("client_key.pub"),
        other.path("authorized_keys"),
    )
    .unwrap();
    std::fs::copy(other.path("host_key.pub"), lab.path("node_key.pub")).unwrap();
    lab.trust(&[("pool", "host_key"), ("pool", "node_key")]);
    let saved_at = |port: u16| {
        let opts = lab.options("127.0.0.1", port, &current_username(), Some("named"));
        known_as(opts, "pool")
    };
    let pool = || vec![lab.pin("host_key"), lab.pin("node_key")];

    // Nothing was presented yet, so the name alone cannot tell.
    configure_named(&lab, "127.0.0.1", other.port, "pool");
    assert_asks(&lab, &saved_at(lab.port));
    let untold = lab.run_russh(&saved_at(lab.port), pool()).unwrap_err();
    assert!(untold.contains("now leads to"), "{untold}");

    // Either client records the key the saved node presents.
    for russh in [false, true] {
        let (saved, moved) = if russh { (&other, &lab) } else { (&lab, &other) };
        let opts = saved_at(saved.port);
        configure_named(&lab, "127.0.0.1", saved.port, "pool");
        let reached = if russh {
            lab.run_russh(&opts, pool())
        } else {
            lab.run(&opts)
        };
        assert_eq!(reached.unwrap(), "routed");

        configure_named(&lab, "127.0.0.1", moved.port, "pool");
        let logins = moved.logins();
        // Another order of the keys is another login, not the connection above:
        // what is still open stays with the machine it reached.
        let mut asked_anew = pool();
        asked_anew.reverse();
        for refusal in [
            lab.run(&opts).unwrap_err(),
            lab.run_russh(&opts, asked_anew).unwrap_err(),
        ] {
            assert!(refusal.contains("now leads to"), "{refusal}");
        }
        assert_eq!(alias_report(&lab, &opts)["accepted"], false);
        assert_eq!(moved.logins(), logins);
        // Saving the Host there accepts the other node.
        assert_eq!(lab.run(&saved_at(moved.port)).unwrap(), "routed");
    }
}

/// What the Host dialog saves for `opts`: the route its alias takes now.
fn with_route(lab: &Lab, opts: SshOptions) -> SshOptions {
    let route_digest = alias_report(lab, &opts)["routeDigest"].as_str().map(str::to_string);
    assert!(route_digest.is_some());
    SshOptions {
        route_digest,
        ..opts
    }
}

/// The alias `site`, to the lab's own address and known as `db`, with
/// `route` lines of its own.
fn configure_site(lab: &Lab, route: &str) {
    lab.configure(&format!(
        "Host site\n HostName 127.0.0.1\n Port {}\n User {}\n HostKeyAlias db\n{route}",
        lab.port,
        current_username()
    ));
}

fn site(lab: &Lab) -> SshOptions {
    let opts = lab.options("127.0.0.1", lab.port, &current_username(), Some("site"));
    known_as(opts, "db")
}

/// A route that keeps `site`'s address and name but reaches `server` through
/// the lab's jump host, as another site's jump host would.
fn through_another_jump_host(lab: &Lab, server: &Lab) -> String {
    let config = lab.home().join(".ssh").join("config");
    format!(
        " ProxyCommand ssh -F {} -W 127.0.0.1:{} jump",
        config.display(),
        server.port
    )
}

const ASK_AGAIN: &str = "Edit the Host and save it only if you made this change";

/// The accepted limit of #1218, closed by #1642: both servers' keys are
/// trusted by hand under one name, and only the jump host tells them apart.
#[test]
fn another_server_behind_another_jump_host_is_asked_about_when_both_are_trusted() {
    let (lab, other) = (Lab::start(), Lab::start());
    std::fs::copy(lab.path("client_key.pub"), other.path("authorized_keys")).unwrap();
    std::fs::copy(other.path("host_key.pub"), lab.path("node_key.pub")).unwrap();
    lab.trust(&[("db", "host_key"), ("db", "node_key")]);
    configure_site(&lab, " ProxyJump jump");
    let saved = with_route(&lab, site(&lab));
    let both = || vec![lab.pin("host_key"), lab.pin("node_key")];

    configure_site(&lab, &through_another_jump_host(&lab, &other));
    // Nothing was presented yet, and the name holds two keys of one type.
    for opts in [saved.clone(), with_password(saved.clone())] {
        assert_asks_saying(&lab, &opts, "through a different ProxyCommand", ASK_AGAIN);
    }
    assert_eq!(alias_report(&lab, &saved)["routeChange"], "command");
    let russh = lab.run_russh(&saved, both()).unwrap_err();
    assert!(russh.contains("through a different ProxyCommand"), "{russh}");

    // The saved server presented its key where the Host was saved.
    configure_site(&lab, " ProxyJump jump");
    assert_eq!(lab.run(&saved).unwrap(), "routed");
    configure_site(&lab, &through_another_jump_host(&lab, &other));
    for refusal in [
        lab.run(&saved).unwrap_err(),
        lab.run(&with_password(saved.clone())).unwrap_err(),
        lab.run_russh(&saved, both()).unwrap_err(),
    ] {
        assert!(refusal.contains("through a different ProxyCommand"), "{refusal}");
    }
    assert_eq!(alias_report(&lab, &saved)["accepted"], false);
    assert_eq!(other.logins(), 0);

    // Saving the Host with the new route accepts the other server.
    let resaved = with_route(&lab, saved);
    assert_eq!(lab.run(&resaved).unwrap(), "routed");
    assert_eq!(other.logins(), 1);
}

/// A config that adds a jump host only when away from the server's network.
#[test]
fn a_jump_host_used_only_when_away_reaches_the_same_server_without_a_question() {
    let lab = Lab::start();
    lab.trust(&[("db", "host_key")]);
    configure_site(&lab, "");
    let saved = with_route(&lab, site(&lab));
    configure_site(&lab, " ProxyJump jump");
    for opts in [saved.clone(), with_password(saved.clone())] {
        let report = alias_report(&lab, &opts);
        assert_eq!((&report["accepted"], &report["routeChange"]), (&true.into(), &"jump".into()));
        let endpoint = SshEndpoint {
            host: opts.host.clone(),
            port: lab.port,
        };
        let alias = saved_alias(&opts.known_hosts_name, &opts.route_digest);
        let saved = saved_host(&endpoint, &opts.user, alias, opts.auth.as_deref());
        let pins = lab.local().host_fingerprints(saved, Some("site")).unwrap();
        assert_eq!(pins, [lab.pin("host_key")]);
    }
    assert_eq!(lab.run(&saved).unwrap(), "routed");
    let pins = vec![lab.pin("host_key")];
    assert_eq!(lab.run_russh(&saved, pins).unwrap(), "routed");
}

/// Such as a known_hosts file per site, chosen with the jump host.
#[test]
fn keys_in_other_known_hosts_files_prove_the_server_only_once_it_presented_its_key() {
    let lab = Lab::start();
    lab.trust(&[("db", "host_key")]);
    configure_site(&lab, "");
    let saved = with_route(&lab, site(&lab));
    let elsewhere = lab.path("site_known_hosts");
    std::fs::write(&elsewhere, format!("db {}\n", lab.key_line("host_key"))).unwrap();
    std::fs::set_permissions(&elsewhere, PermissionsExt::from_mode(0o600)).unwrap();
    let other_files = format!(" UserKnownHostsFile {}", elsewhere.display());

    configure_site(&lab, &other_files);
    assert_asks_saying(&lab, &saved, "in a different known_hosts file", ASK_AGAIN);
    assert_eq!(alias_report(&lab, &saved)["routeChange"], "knownHostsFiles");
    let pins = || vec![lab.pin("host_key")];
    let russh = lab.run_russh(&saved, pins()).unwrap_err();
    assert!(russh.contains("in a different known_hosts file"), "{russh}");

    configure_site(&lab, "");
    assert_eq!(lab.run(&saved).unwrap(), "routed");
    configure_site(&lab, &other_files);
    assert_eq!(lab.run(&saved).unwrap(), "routed");
    assert_eq!(lab.run_russh(&saved, pins()).unwrap(), "routed");
}

/// Every route a connection learns in this test process.
fn learned_at(lab: &Lab) -> Vec<serde_json::Value> {
    use std::sync::Mutex;
    static LEARNED: Mutex<Vec<hmux_ssh_transport::LearnedRoute>> = Mutex::new(Vec::new());
    hmux_ssh_transport::tell_learned_routes_to(|learned| {
        LEARNED.lock().unwrap().push(learned.clone());
    });
    let learned = LEARNED.lock().unwrap();
    learned
        .iter()
        .filter(|learned| learned.port == lab.port)
        .map(|learned| serde_json::to_value(RouteLearned::from(learned)).unwrap())
        .collect()
}

/// The lead's rule on #1642 for Hosts saved before route digests: the route
/// is recorded only from a connection that reached the saved place at a key
/// Dure pins for the Host there.
#[test]
fn a_host_saved_without_a_route_learns_it_only_at_a_pinned_key_where_saved() {
    let lab = Lab::start();
    configure_site(&lab, " ProxyJump jump");
    let old = site(&lab);
    assert!(learned_at(&lab).is_empty());
    let route = alias_report(&lab, &old)["routeDigest"].clone();

    // A stranger at the saved place teaches nothing.
    lab.trust(&[("db", "other_key")]);
    assert!(lab.run(&old).is_err());
    let pins = vec![lab.pin("other_key")];
    assert!(lab.run_russh(&old, pins).is_err());
    assert!(learned_at(&lab).is_empty());

    // Neither does another address of the same machine.
    lab.trust(&[("db", "host_key")]);
    lab.configure(&format!(
        "Host site\n HostName localhost\n Port {}\n User {}\n HostKeyAlias db\n ProxyJump jump",
        lab.port,
        current_username()
    ));
    assert_eq!(lab.run(&old).unwrap(), "routed");
    assert!(learned_at(&lab).is_empty());

    // The saved machine at its pinned key, over either client.
    configure_site(&lab, " ProxyJump jump");
    assert_eq!(lab.run(&old).unwrap(), "routed");
    let pins = vec![lab.pin("host_key")];
    assert_eq!(lab.run_russh(&old, pins.clone()).unwrap(), "routed");
    let expected = json!({
        "sshConfigAlias": "site",
        "host": "127.0.0.1",
        "port": lab.port,
        "user": current_username(),
        "knownHostsName": "db",
        "routeDigest": route,
    });
    assert_eq!(learned_at(&lab), [expected.clone(), expected]);

    // A Host saved with a route has nothing to learn.
    let routed = with_route(&lab, old);
    assert_eq!(lab.run(&routed).unwrap(), "routed");
    assert_eq!(lab.run_russh(&routed, pins).unwrap(), "routed");
    assert_eq!(learned_at(&lab).len(), 2);
}

/// Such as another machine that got its address for a while.
#[test]
fn a_stranger_at_the_saved_address_does_not_become_the_saved_machine() {
    let (lab, stranger) = (Lab::start(), Lab::start());
    lab.trust(&[("box", "host_key")]);
    let opts = lab.options("127.0.0.1", stranger.port, &current_username(), Some("named"));
    let saved = known_as(opts, "box");
    configure_named(&lab, "127.0.0.1", stranger.port, "box");
    for refusal in [
        lab.run(&saved).unwrap_err(),
        lab.run_russh(&saved, vec![lab.pin("host_key")]).unwrap_err(),
    ] {
        assert!(refusal.contains("host key that is not trusted for it"), "{refusal}");
    }
    // The machine itself, at its new address.
    configure_named(&lab, "127.0.0.1", lab.port, "box");
    assert_eq!(lab.run(&saved).unwrap(), "routed");
    let pins = vec![lab.pin("host_key")];
    assert_eq!(lab.run_russh(&saved, pins).unwrap(), "routed");
}

/// Saving the Host again accepts where the alias leads now.
#[test]
fn an_alias_that_leads_elsewhere_is_dialled_once_the_host_is_saved_again() {
    let lab = Lab::start();
    lab.trust(&[("db-trust", "host_key")]);
    let alias = aliased(&lab, "db.lab");
    // A wildcard block names it, which Dure's own scan cannot read.
    let report = alias_report(&lab, &alias);
    assert_eq!(report["host"], alias.host);
    assert_eq!(report["port"], lab.port);
    assert_eq!(report["user"], alias.user);
    assert_eq!(report["accepted"], true);

    // Nothing but a `Match` block changes.
    lab.configure("Match originalhost db.lab\n HostName localhost\nMatch all");
    assert_asks(&lab, &with_password(aliased(&lab, "db.lab")));
    let report = alias_report(&lab, &with_password(aliased(&lab, "db.lab")));
    assert_eq!(report["knownHostsName"], "db-trust");
    let again = lab.options(report["host"].as_str().unwrap(), lab.port, &alias.user, Some("db.lab"));
    let again = known_as(again, "db-trust");
    // The server takes no passwords, but it is asked now.
    let tried = lab.run(&with_password(again)).unwrap_err();
    assert!(tried.starts_with("SSH authentication for "), "{tried}");

    // Another account is another place, whatever the login.
    lab.configure("Match originalhost db.lab\n User someone-else\nMatch all");
    assert_asks(&lab, &alias);

    lab.configure("");
    let lost = alias_report(&lab, &aliased(&lab, "gone.example"));
    assert_eq!(
        lost["lost"],
        "`ssh -G gone.example` names the host gone.example, and the Host was saved with 127.0.0.1"
    );
    // One that keeps its route but drops its address leads to its own name,
    // which is a change like any other.
    lab.configure("Host private.example\n ProxyJump jump");
    let private = alias_report(&lab, &aliased(&lab, "private.example"));
    assert_eq!(private["host"], "private.example");
    assert_eq!((&private["accepted"], &private["lost"]), (&false.into(), &serde_json::Value::Null));
}

/// The route the app names for an alias: its jump hosts in order, a command
/// without its text, or none.
#[test]
fn an_alias_report_names_the_route_it_goes_through() {
    let lab = Lab::start();
    lab.configure(
        "Host chain.lab\n ProxyJump jump,ops@second:2200\n\
         Host commanded.example\n HostName 127.0.0.1\n ProxyCommand nc %h %p\n\
         Host direct.example\n HostName 127.0.0.1",
    );
    let report = |alias: &str| {
        serde_json::to_value(lab.local().alias_route(alias, None).unwrap()).unwrap()
    };
    let chain = report("chain.lab");
    assert_eq!(
        chain["proxy"],
        json!({ "kind": "jump", "hops": ["jump", "ops@second:2200"] })
    );
    assert_eq!(chain["refusal"], serde_json::Value::Null);
    assert_eq!(report("db.lab")["proxy"], json!({ "kind": "jump", "hops": ["jump"] }));
    assert_eq!(report("commanded.example")["proxy"], json!({ "kind": "command" }));
    let direct = report("direct.example");
    assert_eq!(direct["proxy"], serde_json::Value::Null);
    assert_eq!((&direct["host"], &direct["port"]), (&json!("127.0.0.1"), &json!(22)));
}

/// A key question about `opts`' Host, as the app asks it: where the Host is
/// and how it is reached, without its login.
fn question(opts: &SshOptions) -> KeyQuestion {
    serde_json::from_value(asked(opts)).unwrap()
}

fn asked(opts: &SshOptions) -> serde_json::Value {
    json!({
        "host": opts.host,
        "port": opts.port.unwrap(),
        "user": opts.user,
        "auth": opts.auth.as_deref().unwrap_or("auto"),
        "sshConfigAlias": opts.ssh_config_alias,
        "knownHostsName": opts.known_hosts_name,
        "routeDigest": opts.route_digest,
    })
}

/// The question the app asks with a fingerprint: it names the registered Host
/// a key is accepted for.
fn question_for_host(opts: &SshOptions, host_id: &str) -> KeyQuestion {
    let mut asked = asked(opts);
    asked["hostId"] = json!(host_id);
    serde_json::from_value(asked).unwrap()
}

#[test]
fn a_key_question_carries_no_login() {
    for secret in ["password", "secretId", "passphrase", "keyPath"] {
        let mut asked = json!({ "host": "db.example", "port": 22, "user": "dev", "auth": "password" });
        asked[secret] = json!("kept by the app");
        assert!(serde_json::from_value::<KeyQuestion>(asked).is_err(), "{secret}");
    }
}

/// What `dure client host add` reports: the key the Host's server shows, read
/// without logging in, and what a person does about it.
#[test]
fn adding_a_host_reports_the_key_its_server_shows_and_what_to_do() {
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let check = |opts: &SshOptions| serde_json::to_value(lab.local().check_key(&question(opts))).unwrap();
    let known = |key: &str, key_type: &str| {
        json!({ "state": "known", "fingerprint": lab.pin(key), "keyType": key_type })
    };

    // Nothing on file: the person checks and accepts it with the command.
    let unknown = check(&lab.direct());
    assert_eq!(unknown["state"], "unknown", "{unknown}");
    assert_eq!(unknown["fingerprint"], lab.pin("host_key"));
    assert_eq!(unknown["keyType"], "ssh-ed25519");
    assert_eq!(unknown["refusal"]["reason"], "unknown");
    assert_eq!(unknown["command"], unknown["refusal"]["connect"]);
    let advice = unknown["advice"].as_str().unwrap();
    let command = unknown["command"].as_str().unwrap();
    assert!(advice.contains(&format!("`{command}`")), "{advice}");
    lab.follow(advice);
    assert_eq!(check(&lab.direct()), known("host_key", "ssh-ed25519"));

    // Another key of that type on file, or the one it shows revoked: whoever
    // runs the server says what to do, and the answer names no command.
    lab.trust(&[(&name, "other_key")]);
    let changed = check(&lab.direct());
    let shown = lab.pin("host_key");
    assert_eq!(
        (&changed["state"], &changed["reason"], &changed["fingerprint"]),
        (&json!("changed"), &json!("changed"), &json!(shown)),
        "{changed}"
    );
    lab.trust(&[(&name, "other_key"), ("@revoked *", "host_key")]);
    let revoked = check(&lab.direct());
    assert_eq!((&revoked["state"], &revoked["reason"]), (&json!("changed"), &json!("revoked")));
    for answer in [&changed, &revoked] {
        let mut keys = answer.as_object().unwrap().keys().collect::<Vec<_>>();
        keys.sort();
        assert_eq!(keys, ["advice", "fingerprint", "keyType", "reason", "state"], "{answer}");
        let advice = answer["advice"].as_str().unwrap();
        assert!(!advice.contains('`') && !advice.contains("ssh"), "{advice}");
    }

    // Known by its RSA key only, it is asked for that type first.
    lab.trust(&[(&name, "host_rsa")]);
    assert_eq!(check(&lab.direct()), known("host_rsa", "ssh-rsa"));

    // A server that does not answer can't be checked, and how it failed is
    // not said.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let unchecked = check(&lab.options("127.0.0.1", closed, &current_username(), None));
    assert_eq!(
        unchecked,
        json!({
            "state": "unchecked",
            "advice": "127.0.0.1 could not be reached, so its host key was not read.",
            "detail": null,
            "unreached": true,
        })
    );

    assert_eq!(lab.logins(), 0, "checking a key logged in");
}

/// A Host behind a jump host is checked through it, under its own
/// `HostKeyAlias`. Only the jump host is logged in to, as for any connection.
#[test]
fn a_host_behind_a_jump_host_is_checked_through_it() {
    let lab = Lab::start();
    let alias = aliased(&lab, "db.lab");
    let check = || {
        let before = lab.logins();
        let check = serde_json::to_value(lab.local().check_key(&question(&alias))).unwrap();
        (check, lab.logins() - before)
    };

    let (unknown, logins) = check();
    assert_eq!(logins, 1, "only the jump host is logged in to");
    assert_eq!(unknown["state"], "unknown", "{unknown}");
    assert_eq!(unknown["fingerprint"], lab.pin("host_key"));
    assert_eq!(unknown["refusal"]["name"], "db-trust");
    assert_eq!(unknown["refusal"]["jumpHost"], false);

    lab.trust(&[("db-trust", "host_key")]);
    assert_eq!(check().0["state"], "known");

    // A jump host that is not trusted is named, and nothing is dialled.
    lab.trust_only(&[("db-trust", "host_key")]);
    let (jump, logins) = check();
    assert_eq!(logins, 0);
    assert_eq!(jump["state"], "unknown", "{jump}");
    assert_eq!(jump["fingerprint"], serde_json::Value::Null);
    assert_eq!(jump["refusal"]["name"], "jump-trust");
    assert_eq!(jump["refusal"]["jumpHost"], true);
    assert_eq!(jump["command"], jump["refusal"]["connect"]);
    assert!(jump["advice"].as_str().unwrap().starts_with("the jump host jump-trust "), "{jump}");

    // Past the jump host, the server that gives no answer is unreached; a jump
    // host that refuses the sign-in says nothing of the server behind it.
    lab.trust(&[]);
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    lab.configure(&format!("Host db.lab\n Port {closed}"));
    let away = SshOptions { port: Some(closed), ..alias.clone() };
    let gone = serde_json::to_value(lab.local().check_key(&question(&away))).unwrap();
    assert_eq!(gone["state"], "unchecked", "{gone}");
    assert_eq!(gone["unreached"], true, "{gone}");
    lab.configure("Host jump\n PubkeyAuthentication no");
    let (refused, _) = check();
    assert_eq!(refused["state"], "unchecked", "{refused}");
    assert_eq!(refused.get("unreached"), None, "{refused}");
    assert!(refused["detail"].as_str().unwrap().contains("refused the sign-in"), "{refused}");

    // A route that fails is said by Dure; what its proxy printed is the detail.
    lab.trust(&[]);
    lab.configure("Host db.lab\n ProxyCommand /bin/sh -c 'echo the proxy gave up >&2; exit 1'");
    let (failed, _) = check();
    assert_eq!(failed["state"], "unchecked", "{failed}");
    assert_eq!(failed["advice"], "db.lab could not be reached, so its host key was not read.");
    assert!(failed["detail"].as_str().unwrap().contains("the proxy gave up"), "{failed}");
    assert_eq!(failed.get("unreached"), None, "{failed}");
}

/// How a machine that takes TCP connections, and no SSH ones, treats each.
#[derive(Clone, Copy, Debug)]
enum Takes {
    /// Closes it, as `sshd` past its MaxStartups or a penalty does.
    AndCloses,
    /// Says that it speaks SSH, and closes it.
    ABannerAndCloses,
    /// Keeps it open without a word.
    AndStaysSilent,
}

const TAKES: [Takes; 3] = [Takes::AndCloses, Takes::ABannerAndCloses, Takes::AndStaysSilent];

/// The port of a machine that `takes` connections until the tests end, and how
/// many it took.
fn machine_that(takes: Takes) -> (u16, &'static AtomicUsize) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let taken: &'static AtomicUsize = Box::leak(Box::default());
    std::thread::spawn(move || {
        let mut silent = Vec::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            taken.fetch_add(1, Ordering::SeqCst);
            match takes {
                Takes::AndCloses => {}
                Takes::ABannerAndCloses => stream.write_all(b"SSH-2.0-OpenSSH_9.6\r\n").unwrap(),
                Takes::AndStaysSilent => silent.push(stream),
            }
        }
    });
    (port, taken)
}

fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// The check of each of `hosts`, all at once: a silent one takes its whole time.
fn checks(lab: &Lab, hosts: &[SshOptions]) -> Vec<serde_json::Value> {
    std::thread::scope(|scope| {
        let checks: Vec<_> = hosts
            .iter()
            .map(|host| scope.spawn(|| serde_json::to_value(lab.local().check_key(&question(host))).unwrap()))
            .collect();
        checks.into_iter().map(|check| check.join().unwrap()).collect()
    })
}

/// A server is unreached only where no TCP connection to it stood (#4297). One
/// that took the connection answered, whatever came of it.
#[test]
fn a_server_that_took_the_connection_is_not_unreached() {
    let lab = Lab::start();
    let at = |port| lab.options("127.0.0.1", port, &current_username(), None);
    let machines = TAKES.map(machine_that);
    let hosts: Vec<_> = machines.iter().map(|(port, _)| at(*port)).collect();
    for ((takes, (_, taken)), check) in TAKES.iter().zip(&machines).zip(checks(&lab, &hosts)) {
        assert_eq!(taken.load(Ordering::SeqCst), 1, "{takes:?}");
        assert_eq!(check["state"], "unchecked", "{takes:?}: {check}");
        assert_eq!(check.get("unreached"), None, "{takes:?}: {check}");
    }

    let nowhere = lab.options("no-such-host.invalid", 22, &current_username(), None);
    for check in checks(&lab, &[at(closed_port()), nowhere]) {
        assert_eq!(check["unreached"], true, "{check}");
    }
}

/// Behind jump hosts too: the last one says that it could not connect to the
/// server, or the machine before a jump host that it could not connect to that.
#[test]
fn a_server_behind_a_jump_host_is_unreached_only_where_a_hop_could_not_connect() {
    let lab = Lab::start();
    let machines = TAKES.map(machine_that);
    let mut config = String::new();
    let mut hosts = Vec::new();
    let mut unreached = Vec::new();
    let mut host = |name: &str, port: u16, jump: &str, gone: bool| {
        config += &format!("Host {name}.lab\n Port {port}\n ProxyJump {jump}\n");
        let alias = aliased(&lab, &format!("{name}.lab"));
        hosts.push(SshOptions { port: Some(port), ..alias });
        unreached.push((name.to_string(), gone));
    };
    let mut hops = String::new();
    for (index, (port, _)) in machines.iter().enumerate() {
        hops += &format!("Host hop{index}\n HostName 127.0.0.1\n Port {port}\n HostKeyAlias jump-trust\n");
        host(&format!("server{index}"), *port, "jump", false);
        host(&format!("first{index}"), lab.port, &format!("hop{index}"), false);
        host(&format!("second{index}"), lab.port, &format!("jump,hop{index}"), false);
    }
    let closed = closed_port();
    hops += &format!("Host gone\n HostName 127.0.0.1\n Port {closed}\n HostKeyAlias jump-trust\n");
    host("server-gone", closed, "jump", true);
    host("first-gone", lab.port, "gone", true);
    host("second-gone", lab.port, "jump,gone", true);
    lab.configure(&format!("{hops}{config}"));

    for ((name, gone), check) in unreached.iter().zip(checks(&lab, &hosts)) {
        assert_eq!(check["state"], "unchecked", "{name}: {check}");
        assert_eq!(check.get("unreached"), gone.then_some(&json!(true)), "{name}: {check}");
    }
    for (takes, (_, taken)) in TAKES.iter().zip(&machines) {
        assert_eq!(taken.load(Ordering::SeqCst), 3, "{takes:?}");
    }
}

/// A Host without a trusted key is refused before anything is dialled. The
/// check that follows still tells its server gone from one that answers.
#[test]
fn a_host_without_a_trusted_key_is_unreached_only_where_its_server_is_gone() {
    let lab = Lab::start();
    let (closes, taken) = machine_that(Takes::AndCloses);
    let at = |port| lab.options("127.0.0.1", port, &current_username(), None);
    let hosts = [at(closed_port()), at(closes), lab.direct()];
    for host in &hosts {
        let refused = lab.run(host).unwrap_err();
        assert!(refused.starts_with("remote_hmux_host_untrusted: "), "{refused}");
    }
    assert_eq!(taken.load(Ordering::SeqCst), 0, "a refused Host was dialled");

    let [gone, closes, lives] = checks(&lab, &hosts).try_into().unwrap();
    assert_eq!(gone["unreached"], true, "{gone}");
    assert_eq!(closes.get("unreached"), None, "{closes}");
    assert_eq!((&lives["state"], lives.get("unreached")), (&json!("unknown"), None), "{lives}");
}

/// A key check through a jump host, like any connection through it, leaves
/// known_hosts as it was, also where the person's config lets ssh learn keys.
#[test]
fn a_route_through_a_jump_host_writes_no_known_hosts() {
    let lab = Lab::start();
    let alias = aliased(&lab, "db.lab");
    lab.configure("Host jump\n UpdateHostKeys yes");
    // Only the jump host's Ed25519 key is on file. It also has an RSA one,
    // which its ssh would learn; a key on file under another name, as the
    // endpoint's would be here, keeps ssh from learning any.
    lab.trust(&[]);
    let before = std::fs::read(lab.known_hosts()).unwrap();

    let checked = serde_json::to_value(lab.local().check_key(&question(&alias))).unwrap();
    assert_eq!(checked["state"], "unknown", "{checked}");
    assert_eq!(checked["fingerprint"], lab.pin("host_key"));

    assert_eq!(
        String::from_utf8(std::fs::read(lab.known_hosts()).unwrap()).unwrap(),
        String::from_utf8(before).unwrap()
    );
}

/// What `dure profiles add` pins: the keys a connection to the Host trusts,
/// looked up where that connection looks them up.
#[test]
fn a_profile_pins_the_keys_a_connection_trusts_for_the_host() {
    let lab = Lab::start();
    let address = format!("[127.0.0.1]:{}", lab.port);
    let alias = aliased(&lab, "db.lab");
    let keys = |opts: &SshOptions| serde_json::to_value(lab.local().trusted_keys(&question(opts))).unwrap();
    let key = |name: &str, key_type: &str| {
        let blob = lab.key_line(name).split_whitespace().nth(1).unwrap().to_string();
        json!({ "keyType": key_type, "blob": blob, "fingerprint": lab.pin(name) })
    };

    // Under the alias's HostKeyAlias, not the address it dials; a Host saved
    // without the alias has the address's own.
    lab.trust(&[("db-trust", "host_key"), (&address, "other_key")]);
    assert_eq!(keys(&alias), json!({ "state": "trusted", "keys": [key("host_key", "ssh-ed25519")] }));
    assert_eq!(keys(&lab.direct()), json!({ "state": "trusted", "keys": [key("other_key", "ssh-ed25519")] }));

    // Nothing on file, only a certificate authority, or only revoked keys:
    // nothing to pin, and why.
    for (entries, reason, command) in [
        (vec![], "unknown", true),
        (vec![("@cert-authority db-trust", "other_key")], "certificateAuthority", true),
        (vec![("db-trust", "host_key"), ("@revoked db-trust", "host_key")], "revoked", false),
    ] {
        lab.trust(&entries);
        let untrusted = keys(&alias);
        assert_eq!(untrusted["state"], "untrusted", "{untrusted}");
        assert_eq!(untrusted["refusal"]["reason"], reason);
        let advice = untrusted["advice"].as_str().unwrap();
        match untrusted["refusal"]["connect"].as_str() {
            Some(connect) => assert!(command && advice.contains(&format!("`{connect}`")), "{advice}"),
            None => assert!(!command && !advice.contains('`'), "{advice}"),
        }
    }
    assert_eq!(lab.logins(), 0);
}

/// What `dure client host add --fingerprint` answers for `opts`' Host, in an
/// app that has started.
fn given(lab: &Lab, opts: &SshOptions, fingerprint: &str) -> serde_json::Value {
    lab.start_app();
    serde_json::to_value(lab.local().check_given_key(&question_for_host(opts, "host-1"), fingerprint)).unwrap()
}

/// A Host removed while its key was checked: the accept, which takes the same
/// lock, is refused and leaves no line that no row would show.
#[test]
fn a_host_removed_while_its_key_was_checked_gets_no_line() {
    let lab = Lab::start();
    let opts = lab.direct();
    lab.start_app();
    assert_eq!(lab.dure_keys().forget_removed_host("host-removed").unwrap(), 0);
    let answer = serde_json::to_value(
        lab.local().check_given_key(&question_for_host(&opts, "host-removed"), &lab.pin("host_key")),
    )
    .unwrap();
    assert_eq!(answer["given"]["outcome"], "refused", "{answer}");
    assert!(answer["given"]["advice"].as_str().unwrap().contains("removed"), "{answer}");
    let written = std::fs::read_to_string(lab.dure_known_hosts()).unwrap_or_default();
    assert!(!written.contains("host=host-removed"), "{written}");
}

/// The person's own files, which nothing here may change.
fn persons_files(lab: &Lab) -> (Vec<u8>, bool) {
    (
        std::fs::read(lab.known_hosts()).unwrap(),
        lab.path("global_hosts").exists(),
    )
}

/// A fingerprint given before Dure showed the key: the key is kept in Dure's
/// own known_hosts, and every connection and profile trusts it from then on.
#[test]
fn a_fingerprint_given_first_is_trusted_by_every_connection() {
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let opts = lab.direct();
    // Before the app has read the Hosts it knew, nothing is taken.
    let early = serde_json::to_value(
        lab.local().check_given_key(&question_for_host(&opts, "host-1"), &lab.pin("host_key")),
    )
    .unwrap();
    assert_eq!(early["given"]["outcome"], "refused", "{early}");
    assert!(!lab.dure_known_hosts().exists());
    // A fresh install: nothing registered when the app starts.
    lab.start_app();
    let before = persons_files(&lab);

    let accepted = given(&lab, &opts, &lab.pin("host_key"));
    assert_eq!(
        (&accepted["state"], &accepted["fingerprint"], &accepted["given"]["outcome"]),
        (&json!("known"), &json!(lab.pin("host_key")), &json!("accepted")),
        "{accepted}"
    );
    assert!(accepted["given"]["at"].is_string(), "{accepted}");
    let kept = std::fs::read_to_string(lab.dure_known_hosts()).unwrap();
    let blob = lab.key_line("host_key").split_whitespace().nth(1).unwrap().to_string();
    assert!(
        kept.starts_with(&format!("{name} ssh-ed25519 {blob} accepted-in-dure via=fingerprint at=")),
        "{kept}"
    );
    assert_eq!(kept.lines().count(), 1, "{kept}");

    // A command, remote Hmux and the profile's pins all take it.
    assert_eq!(lab.run(&opts).unwrap(), "routed");
    let endpoint = SshEndpoint {
        host: "127.0.0.1".into(),
        port: lab.port,
    };
    let user = current_username();
    let saved = saved_host(&endpoint, &user, SavedAlias::default(), None);
    let pins = lab.local().host_fingerprints(saved, None).unwrap();
    assert_eq!(pins, [lab.pin("host_key")]);
    assert_eq!(lab.run_russh(&opts, pins).unwrap(), "routed");
    let keys = serde_json::to_value(lab.local().trusted_keys(&question(&opts))).unwrap();
    assert_eq!(keys["keys"][0]["fingerprint"], lab.pin("host_key"), "{keys}");

    // Given again, it is trusted already, and nothing is added.
    let again = given(&lab, &opts, &lab.pin("host_key"));
    assert_eq!(again["given"]["outcome"], "alreadyTrusted", "{again}");
    assert_eq!(std::fs::read_to_string(lab.dure_known_hosts()).unwrap(), kept);
    assert_eq!(persons_files(&lab), before);
}

/// A fingerprint counts only when it was given before Dure printed that key:
/// one an agent copied from a receipt or a mismatch stands for nobody's check.
#[test]
fn a_fingerprint_dure_printed_is_never_taken() {
    let lab = Lab::start();
    let opts = lab.direct();
    let shown = lab.pin("host_key");

    let unknown = serde_json::to_value(lab.local().check_key(&question(&opts))).unwrap();
    assert_eq!(unknown["fingerprint"], shown, "{unknown}");
    let refused = given(&lab, &opts, &shown);
    assert_eq!(
        (&refused["state"], &refused["given"]["outcome"]),
        (&json!("unknown"), &json!("shownBefore")),
        "{refused}"
    );
    assert!(!lab.dure_known_hosts().exists());

    // A mismatch prints the key the server showed, which is then refused too.
    let fresh = Lab::start();
    let opts = fresh.direct();
    let mismatch = given(&fresh, &opts, &fresh.pin("other_key"));
    assert_eq!(mismatch["given"]["outcome"], "mismatch", "{mismatch}");
    assert_eq!(mismatch["fingerprint"], fresh.pin("host_key"));
    let copied = given(&fresh, &opts, &fresh.pin("host_key"));
    assert_eq!(copied["given"]["outcome"], "shownBefore", "{copied}");
    assert!(!fresh.dure_known_hosts().exists());
    for lab in [&lab, &fresh] {
        assert_eq!(lab.logins(), 0, "a key check logged in");
    }
}

/// A key that replaces one Dure trusted or reported for the name is never taken
/// from a fingerprint, also after the old line was removed with `ssh-keygen -R`
/// from either file: only a person accepts a replacement.
#[test]
fn a_replaced_key_is_never_taken_from_a_fingerprint() {
    let forget = |name: &str, file: &Path| {
        let removed = Command::new("ssh-keygen").args(["-R", name, "-f"]).arg(file).output().unwrap();
        assert!(removed.status.success(), "{removed:?}");
    };
    // Kept in Dure's file, reported changed by `host add`.
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let opts = lab.direct();
    std::fs::create_dir_all(lab.dure_known_hosts().parent().unwrap()).unwrap();
    std::fs::write(lab.dure_known_hosts(), format!("{name} {}\n", lab.key_line("other_key"))).unwrap();
    let changed = serde_json::to_value(lab.local().check_key(&question(&opts))).unwrap();
    assert_eq!(changed["state"], "changed", "{changed}");
    // A connection's refusal names Dure's file only in its parts, for the app.
    let refused = lab.run(&opts).unwrap_err();
    let parts = serde_json::to_value(ssh_host_refusal(refused.clone())).unwrap();
    let dure = lab.dure_known_hosts().display().to_string();
    let kept_by_dure = parts["onFile"].as_array().unwrap().iter().find(|old| old["file"] == json!(dure));
    assert_eq!(kept_by_dure.map(|old| (&old["keptBy"], &old["forget"])), Some((&json!("dure"), &json!(null))), "{parts}");
    assert!(!refused.contains(&dure) && !refused.contains(".dure"), "{refused}");
    forget(&name, &lab.dure_known_hosts());
    let unknown = serde_json::to_value(lab.local().check_key(&question(&opts))).unwrap();
    assert_eq!(unknown["state"], "unknown", "{unknown}");
    let refused = given(&lab, &opts, &lab.pin("host_key"));
    assert_eq!(refused["given"]["outcome"], "replaced", "{refused}");
    let advice = refused["given"]["advice"].as_str().unwrap();
    assert!(!advice.contains("ssh-keygen") && !advice.contains('`'), "{advice}");
    let server_blob = lab.key_line("host_key").split_whitespace().nth(1).unwrap().to_string();
    assert!(!std::fs::read_to_string(lab.dure_known_hosts()).unwrap().contains(&server_blob));

    // Kept in the person's file and seen only by a connection, which refused
    // the server's key.
    let lab = Lab::start();
    let opts = lab.direct();
    let name = format!("[127.0.0.1]:{}", lab.port);
    lab.trust(&[(&name, "other_key")]);
    assert!(lab.run(&opts).unwrap_err().contains("not trusted for it"));
    forget(&name, &lab.known_hosts());
    let refused = given(&lab, &opts, &lab.pin("host_key"));
    assert_eq!(refused["given"]["outcome"], "replaced", "{refused}");
    assert!(!lab.dure_known_hosts().exists());
}

/// Dure's key only fills a gap: where the person's files hold another key for
/// the name, theirs is the key, and the server showing Dure's reads changed.
#[test]
fn a_key_accepted_in_dure_gives_way_to_the_persons_files() {
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let opts = lab.direct();
    let check = || serde_json::to_value(lab.local().check_key(&question(&opts))).unwrap();
    assert_eq!(given(&lab, &opts, &lab.pin("host_key"))["given"]["outcome"], "accepted");

    // The person's revocation holds for Dure's key too, and taking it back is
    // theirs.
    lab.trust(&[("@revoked *", "host_key")]);
    let revoked = check();
    assert_eq!((&revoked["state"], &revoked["reason"]), (&json!("changed"), &json!("revoked")), "{revoked}");
    assert!(lab.run(&opts).is_err());
    lab.trust(&[]);
    assert_eq!(check()["state"], "known");

    // Another key of theirs: theirs is the key, and Dure's line is retired.
    lab.trust(&[(&name, "other_key")]);
    let changed = check();
    assert_eq!((&changed["state"], &changed["reason"]), (&json!("changed"), &json!("changed")), "{changed}");
    let blob = lab.key_line("host_key").split_whitespace().nth(1).unwrap().to_string();
    assert!(!std::fs::read_to_string(lab.dure_known_hosts()).unwrap().contains(&blob));

    // When theirs goes, the retired line fills no gap, and the key it held is
    // not taken from a fingerprint again.
    let removed = Command::new("ssh-keygen").args(["-R", &name, "-f"]).arg(lab.known_hosts()).output().unwrap();
    assert!(removed.status.success(), "{removed:?}");
    assert_eq!(check()["state"], "unknown");
    assert_eq!(given(&lab, &opts, &lab.pin("host_key"))["given"]["outcome"], "replaced");
}

/// A key accepted in Dure never covers a jump host, which `ssh` checks against
/// the person's files, and a jump host's key is never taken from a fingerprint.
#[test]
fn a_jump_host_is_never_trusted_from_dures_file() {
    let lab = Lab::start();
    let alias = aliased(&lab, "db.lab");
    lab.trust_only(&[]);
    std::fs::create_dir_all(lab.dure_known_hosts().parent().unwrap()).unwrap();
    std::fs::write(lab.dure_known_hosts(), format!("jump-trust {}\n", lab.key_line("host_key"))).unwrap();
    let kept = std::fs::read_to_string(lab.dure_known_hosts()).unwrap();

    let refused = given(&lab, &alias, &lab.pin("host_key"));
    assert_eq!(refused["state"], "unknown", "{refused}");
    assert_eq!(refused["refusal"]["jumpHost"], true, "{refused}");
    assert_eq!(refused["given"]["outcome"], "notUnknown", "{refused}");
    assert!(
        refused["advice"].as_str().unwrap().ends_with(
            "A key accepted in Dure doesn't cover a jump host; ssh checks it against your own \
             known_hosts."
        ),
        "{refused}"
    );
    let connection = lab.run(&alias).unwrap_err();
    assert!(connection.contains("doesn't cover a jump host"), "{connection}");
    assert_eq!(std::fs::read_to_string(lab.dure_known_hosts()).unwrap(), kept);
    assert_eq!(lab.logins(), 0);
}

/// A name whose line could trust more than that name is never written.
#[test]
fn a_name_with_a_comma_is_never_written() {
    let lab = Lab::start();
    lab.configure(&format!(
        "Host comma.example\n HostName 127.0.0.1\n Port {}\n HostKeyAlias db,evil",
        lab.port
    ));
    let opts = known_as(
        lab.options("127.0.0.1", lab.port, &current_username(), Some("comma.example")),
        "db,evil",
    );
    let refused = given(&lab, &opts, &lab.pin("host_key"));
    assert_eq!(refused["given"]["outcome"], "refused", "{refused}");
    assert!(!lab.dure_known_hosts().exists());
}

/// A key accepted in Dure under `[host]:port` comes before a key filed without
/// the port, which is the port 22 server's, as one accepted with `ssh` would.
/// A revocation filed without the port holds for it all the same.
#[test]
fn a_key_accepted_on_its_own_port_comes_before_one_filed_without_it() {
    let lab = Lab::start();
    let opts = lab.direct();
    lab.trust(&[("127.0.0.1", "other_key")]);

    let accepted = given(&lab, &opts, &lab.pin("host_key"));
    assert_eq!(accepted["given"]["outcome"], "accepted", "{accepted}");
    assert_eq!(lab.run(&opts).unwrap(), "routed");

    lab.trust(&[("127.0.0.1", "other_key"), ("@revoked 127.0.0.1", "host_key")]);
    let revoked = serde_json::to_value(lab.local().check_key(&question(&opts))).unwrap();
    assert_eq!((&revoked["state"], &revoked["reason"]), (&json!("changed"), &json!("revoked")), "{revoked}");
}

/// A fingerprint Dure printed under one name is refused under another name of
/// the same server.
#[test]
fn a_fingerprint_printed_for_one_name_is_not_taken_for_another() {
    let lab = Lab::start();
    let printed = serde_json::to_value(lab.local().check_key(&question(&lab.direct()))).unwrap();
    assert_eq!(printed["fingerprint"], lab.pin("host_key"), "{printed}");
    let other_name = lab.options("localhost", lab.port, &current_username(), None);
    let refused = given(&lab, &other_name, &lab.pin("host_key"));
    assert_eq!(refused["given"]["outcome"], "shownBefore", "{refused}");
    assert!(!lab.dure_known_hosts().exists());
}

/// A key a connection refused is kept as changed for the name, by a command and
/// by remote Hmux, also where the connection carried its pins in the request:
/// the fingerprint its refusal printed never stands for one a person gave.
#[test]
fn a_key_a_connection_refused_is_never_taken_from_a_fingerprint() {
    let changed_for = |lab: &Lab, name: &str| {
        lab.dure_keys().lock().unwrap().record().unwrap().of(name).changed
    };
    for client in ["command", "remote Hmux"] {
        let lab = Lab::start();
        let name = format!("[127.0.0.1]:{}", lab.port);
        lab.trust(&[(&name, "other_key")]);
        let pins = vec![lab.pin("other_key")];
        let opts = SshOptions {
            host_key_fingerprints: pins.clone(),
            ..lab.direct()
        };
        let refused = match client {
            "command" => lab.run(&opts).unwrap_err(),
            _ => lab.run_russh(&opts, pins).unwrap_err(),
        };
        assert!(refused.contains(&lab.pin("host_key")), "{client}: {refused}");
        assert!(changed_for(&lab, &name).contains(&lab.pin("host_key")), "{client}");

        let removed = Command::new("ssh-keygen").args(["-R", &name, "-f"]).arg(lab.known_hosts()).output().unwrap();
        assert!(removed.status.success(), "{removed:?}");
        let taken = given(&lab, &lab.direct(), &lab.pin("host_key"));
        assert_eq!(taken["given"]["outcome"], "replaced", "{client}: {taken}");
        assert!(!lab.dure_known_hosts().exists(), "{client}");
    }
}

/// A Host registered before Dure kept a record: earlier releases printed its
/// fingerprints without keeping any, so none is taken for its name. A name
/// first seen after the app started takes one.
#[test]
fn a_host_registered_before_the_record_takes_no_fingerprint() {
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    // As an earlier release left it: the Host in the app's registry, a key it
    // printed, and no record.
    lab.register("lab");
    lab.trust(&[(&name, "other_key")]);
    let printed = serde_json::to_value(lab.local_before_the_record().check_key(&question(&lab.direct()))).unwrap();
    assert_eq!((&printed["state"], &printed["fingerprint"]), (&json!("changed"), &json!(lab.pin("host_key"))), "{printed}");
    assert!(!lab.dure_dir().exists());
    lab.start_app();

    let removed = Command::new("ssh-keygen").args(["-R", &name, "-f"]).arg(lab.known_hosts()).output().unwrap();
    assert!(removed.status.success(), "{removed:?}");
    let refused = given(&lab, &lab.direct(), &lab.pin("host_key"));
    assert_eq!(refused["given"]["outcome"], "shownBefore", "{refused}");
    assert!(!lab.dure_known_hosts().exists());

    // Another name, new to this install, with a key nobody printed here (the
    // server's RSA key: the refusal above printed its Ed25519 one).
    let new_name = lab.options("localhost", lab.port, &current_username(), None);
    let accepted = given(&lab, &new_name, &lab.pin("host_rsa"));
    assert_eq!(accepted["given"]["outcome"], "accepted", "{accepted}");
}

/// A record deleted while the anchor beside its folder stays is made again
/// from the Hosts registered then, so their names stay seen.
#[test]
fn a_deleted_record_is_made_again_from_the_registered_hosts() {
    for gone in ["record", "folder"] {
        let lab = Lab::start();
        let name = format!("[127.0.0.1]:{}", lab.port);
        lab.register("lab");
        lab.start_app();
        lab.trust(&[(&name, "other_key")]);
        let changed = serde_json::to_value(lab.local().check_key(&question(&lab.direct()))).unwrap();
        assert_eq!(changed["state"], "changed", "{changed}");
        let removed = Command::new("ssh-keygen").args(["-R", &name, "-f"]).arg(lab.known_hosts()).output().unwrap();
        assert!(removed.status.success(), "{removed:?}");
        match gone {
            "record" => std::fs::remove_file(lab.dure_dir().join("key-record.json")).unwrap(),
            _ => std::fs::remove_dir_all(lab.dure_dir()).unwrap(),
        }
        let refused = given(&lab, &lab.direct(), &lab.pin("host_key"));
        assert_eq!(refused["given"]["outcome"], "shownBefore", "{gone}: {refused}");
    }
}

/// A fingerprint Dure could not keep a record of is never printed: not by a
/// check, nor by either client's refusal.
#[test]
fn a_fingerprint_not_kept_is_never_printed() {
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    std::fs::create_dir_all(lab.dure_dir().join("key-record.json")).unwrap();
    let unknown = serde_json::to_value(lab.local().check_key(&question(&lab.direct()))).unwrap();
    assert_eq!(unknown["state"], "unchecked", "{unknown}");
    assert!(!unknown.to_string().contains(&lab.pin("host_key")), "{unknown}");

    lab.trust(&[(&name, "other_key")]);
    let pins = vec![lab.pin("other_key")];
    let opts = SshOptions {
        host_key_fingerprints: pins.clone(),
        ..lab.direct()
    };
    for refused in [lab.run(&opts).unwrap_err(), lab.run_russh(&opts, pins).unwrap_err()] {
        assert!(refused.contains("offered an SSH host key that is not trusted for it"), "{refused}");
        assert!(!refused.contains("SHA256:"), "{refused}");
    }
}

/// The server shows one key of its own choosing. A fingerprint of another of
/// its keys is checked by asking for that type alone; where none matches, the
/// keys it read are kept as shown.
#[test]
fn a_fingerprint_of_another_key_type_is_asked_for() {
    let lab = Lab::start();
    let opts = lab.direct();
    let accepted = given(&lab, &opts, &lab.pin("host_rsa"));
    assert_eq!(
        (&accepted["given"]["outcome"], &accepted["keyType"], &accepted["fingerprint"]),
        (&json!("accepted"), &json!("ssh-rsa"), &json!(lab.pin("host_rsa"))),
        "{accepted}"
    );
    assert_eq!(lab.run(&opts).unwrap(), "routed");

    let fresh = Lab::start();
    let opts = fresh.direct();
    let mismatch = given(&fresh, &opts, &fresh.pin("old_ecdsa"));
    assert_eq!(mismatch["given"]["outcome"], "mismatch", "{mismatch}");
    for read in ["host_key", "host_rsa"] {
        let again = given(&fresh, &opts, &fresh.pin(read));
        assert_eq!(again["given"]["outcome"], "shownBefore", "{read}: {again}");
    }
    assert_eq!(fresh.logins(), 0);
}

/// Where only Dure kept the old key and the Host's ssh keeps no keys, the
/// advice says why a key accepted with ssh would not stick.
#[test]
fn a_changed_key_kept_only_by_dure_names_a_config_that_keeps_no_keys() {
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    lab.configure("Host 127.0.0.1\n UserKnownHostsFile /dev/null");
    std::fs::create_dir_all(lab.dure_dir()).unwrap();
    std::fs::write(lab.dure_known_hosts(), format!("{name} {}\n", lab.key_line("other_key"))).unwrap();
    let refused = lab.run(&lab.direct()).unwrap_err();
    assert!(refused.contains("keeps no known_hosts file"), "{refused}");
    let parts = serde_json::to_value(ssh_host_refusal(refused.clone())).unwrap();
    assert_eq!((&parts["reason"], &parts["keepsKeys"]), (&json!("changed"), &json!(false)), "{parts}");
}

/// What a check for the registered Host `host-1` answers, with its card.
fn checked(lab: &Lab, opts: &SshOptions) -> serde_json::Value {
    serde_json::to_value(lab.local().check_key(&question_for_host(opts, "host-1"))).unwrap()
}

/// A person's answer on the card about `fingerprint` for `host-1`.
fn answered(lab: &Lab, opts: &SshOptions, fingerprint: &str, accept: bool) -> serde_json::Value {
    serde_json::to_value(lab.local().answer_key_ask(&question_for_host(opts, "host-1"), fingerprint, accept))
        .unwrap()
}

/// An unknown key of a registered Host waits on a card. Accepting it there
/// keeps exactly that key in Dure's own known_hosts, for every connection,
/// and the person's own files stay as they were.
#[test]
fn a_key_a_person_accepts_on_the_card_is_trusted_by_every_connection() {
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let opts = lab.direct();
    let shown = lab.pin("host_key");
    let before = persons_files(&lab);

    let unknown = checked(&lab, &opts);
    assert_eq!((&unknown["state"], &unknown["ask"]["state"]), (&json!("unknown"), &json!("waiting")), "{unknown}");
    // A check without a registered Host asks nothing.
    let unasked = serde_json::to_value(lab.local().check_key(&question(&opts))).unwrap();
    assert!(unasked.get("ask").is_none(), "{unasked}");
    let asks = lab.dure_keys().key_asks().unwrap();
    assert_eq!(asks.len(), 1);
    assert_eq!((asks[0].name.as_str(), asks[0].host_id.as_str(), asks[0].fingerprint.as_str()), (name.as_str(), "host-1", shown.as_str()));
    // Checked again, the same key keeps its card as it was.
    assert_eq!(checked(&lab, &opts)["ask"], unknown["ask"]);

    // An answer about another key is not this card's.
    assert_eq!(answered(&lab, &opts, &lab.pin("other_key"), true)["outcome"], "stale");
    let accepted = answered(&lab, &opts, &shown, true);
    assert_eq!(accepted["outcome"], "accepted", "{accepted}");
    let kept = std::fs::read_to_string(lab.dure_known_hosts()).unwrap();
    let blob = lab.key_line("host_key").split_whitespace().nth(1).unwrap().to_string();
    assert!(
        kept.starts_with(&format!("{name} ssh-ed25519 {blob} accepted-in-dure via=app at=")) && kept.ends_with(" host=host-1\n"),
        "{kept}"
    );
    assert!(lab.dure_keys().key_asks().unwrap().is_empty());
    assert_eq!(lab.dure_keys().accepted().unwrap()[0].via, "app");
    assert_eq!(checked(&lab, &opts)["state"], "known");
    assert_eq!(lab.run(&opts).unwrap(), "routed");
    // Answered again, the card is gone.
    assert_eq!(answered(&lab, &opts, &shown, true)["outcome"], "stale");
    assert_eq!(persons_files(&lab), before);
    assert_eq!(lab.logins(), 1, "only the connection logged in");
}

/// A decline holds for its key: a later check shows no new card for it, and
/// a fingerprint given for it is refused. The person asks again from the
/// Host's row.
#[test]
fn a_declined_key_asks_no_more_until_the_person_asks_again() {
    let lab = Lab::start();
    let opts = lab.direct();
    let shown = lab.pin("host_key");
    lab.start_app();
    checked(&lab, &opts);
    assert_eq!(answered(&lab, &opts, &shown, false)["outcome"], "declined");
    let again = checked(&lab, &opts);
    assert_eq!((&again["state"], &again["ask"]["state"]), (&json!("unknown"), &json!("declined")), "{again}");
    let refused = given(&lab, &opts, &shown);
    assert_eq!((&refused["given"]["outcome"], &refused["ask"]["state"]), (&json!("shownBefore"), &json!("declined")), "{refused}");
    // Declined, it can't be accepted.
    assert_eq!(answered(&lab, &opts, &shown, true)["outcome"], "stale");
    assert!(!lab.dure_known_hosts().exists());
    let name = format!("[127.0.0.1]:{}", lab.port);
    assert!(lab.dure_keys().lock().unwrap().ask_again("host-1", &name, &shown).unwrap());
    assert_eq!(checked(&lab, &opts)["ask"]["state"], "waiting");
    assert_eq!(answered(&lab, &opts, &shown, true)["outcome"], "accepted");
}

/// A fingerprint given that the server's key doesn't match puts the key on a
/// card that names the fingerprint given.
#[test]
fn a_fingerprint_that_doesnt_match_puts_the_key_on_a_card_that_names_it() {
    let lab = Lab::start();
    let opts = lab.direct();
    let mismatch = given(&lab, &opts, &lab.pin("other_key"));
    assert_eq!((&mismatch["given"]["outcome"], &mismatch["ask"]["state"]), (&json!("mismatch"), &json!("waiting")), "{mismatch}");
    let asks = lab.dure_keys().key_asks().unwrap();
    assert_eq!(asks[0].fingerprint, lab.pin("host_key"));
    assert_eq!(
        serde_json::to_value(&asks[0].earlier).unwrap(),
        json!([{ "fingerprint": lab.pin("other_key"), "how": "given" }])
    );
}

/// The card's key is judged again, with the files as they are, before it is
/// written: one the person trusted meanwhile is not added again, and one that
/// another key on file now stops is not written.
#[test]
fn a_card_answered_after_the_persons_files_changed_writes_nothing() {
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let opts = lab.direct();
    checked(&lab, &opts);
    lab.trust(&[(&name, "host_key")]);
    assert_eq!(answered(&lab, &opts, &lab.pin("host_key"), true)["outcome"], "alreadyTrusted");
    assert!(lab.dure_keys().key_asks().unwrap().is_empty());

    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let opts = lab.direct();
    checked(&lab, &opts);
    lab.trust(&[(&name, "other_key")]);
    let answer = answered(&lab, &opts, &lab.pin("host_key"), true);
    assert_eq!(answer["outcome"], "notUnknown", "{answer}");
    assert!(!lab.dure_known_hosts().exists());
    assert!(lab.dure_keys().key_asks().unwrap().is_empty());
}

/// A card answered after its Host's settings sent it to another known_hosts
/// name is stale, and nothing is written under either name.
#[test]
fn a_card_for_a_host_now_looked_up_under_another_name_is_stale() {
    let lab = Lab::start();
    let opts = lab.direct();
    checked(&lab, &opts);
    // The same server, saved under another address: its key is looked up
    // under `[localhost]:<port>` now.
    let elsewhere = lab.options("localhost", lab.port, &current_username(), None);
    let answer = serde_json::to_value(
        lab.local().answer_key_ask(&question_for_host(&elsewhere, "host-1"), &lab.pin("host_key"), true),
    )
    .unwrap();
    assert_eq!(answer["outcome"], "stale", "{answer}");
    assert!(!lab.dure_known_hosts().exists());
    assert!(lab.dure_keys().key_asks().unwrap().is_empty());
}

/// Removing a Host ends the card it waits on, and a card standing when its
/// Host went writes nothing.
#[test]
fn a_removed_hosts_card_is_gone_and_writes_nothing() {
    let lab = Lab::start();
    let opts = lab.direct();
    checked(&lab, &opts);
    lab.dure_keys().forget_removed_host("host-1").unwrap();
    assert!(lab.dure_keys().key_asks().unwrap().is_empty());
    assert!(checked(&lab, &opts).get("ask").is_none());
    assert!(!lab.dure_known_hosts().exists());
}

/// A phone's answer to the ask for `host-1` that the phone showed as `shown`.
fn phone_answer(shown: &serde_json::Value, accept: bool) -> dure_hub_protocol::ssh_key_ask::SshKeyAnswer {
    dure_hub_protocol::ssh_key_ask::SshKeyAnswer {
        host_id: shown["host_id"].as_str().unwrap().to_string(),
        name: shown["name"].as_str().unwrap().to_string(),
        fingerprint: shown["fingerprint"].as_str().unwrap().to_string(),
        since: shown["since"].as_str().unwrap().to_string(),
        accept,
    }
}

/// The Host `host-1` as the main window describes it for the phones.
fn described_host(opts: &SshOptions) -> super::phone::KeyAskHost {
    super::phone::KeyAskHost {
        question: question_for_host(opts, "host-1"),
        label: "Lab box".to_string(),
        asked_by: Some("builder-2".to_string()),
    }
}

fn paired() -> PhonePermission {
    PhonePermission::always()
}

/// A key that waits on the person reaches their own phone with what Dure's
/// files say, and the phone's answer is the card's own: only for a Host the
/// main window described since the app started, only for the ask the phone
/// showed, and kept as accepted on the phone.
#[test]
fn a_phone_accepts_the_ask_it_showed_for_a_host_the_main_window_described() {
    use dure_hub_protocol::ssh_key_ask::SshKeyAnswerOutcome as Outcome;
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let opts = lab.direct();
    let shown_key = lab.pin("host_key");
    let before = persons_files(&lab);
    let unknown = checked(&lab, &opts);
    assert_eq!(unknown["ask"]["state"], "waiting", "{unknown}");
    let since = unknown["ask"]["since"].as_str().unwrap();

    // Before the main window describes the Host, the phone is shown nothing,
    // and an answer goes to the computer.
    let described = super::phone::Described::default();
    assert!(described.asks(&lab.dure_keys()).is_empty());
    let answer = phone_answer(
        &json!({ "host_id": "host-1", "name": name, "fingerprint": shown_key, "since": since }),
        true,
    );
    assert_eq!(described.answer(&lab.local(), &answer, &paired()).outcome, Outcome::CheckOnComputer);

    described.replace(vec![described_host(&opts)]).unwrap();
    let asks = serde_json::to_value(described.asks(&lab.dure_keys())).unwrap();
    assert_eq!(
        asks,
        json!([{
            "host_id": "host-1", "host_label": "Lab box", "name": name, "key_type": "ssh-ed25519",
            "fingerprint": shown_key, "since": since, "asked_by": "builder-2", "plain": true,
        }])
    );
    let shown = &asks[0];

    // Any of the four facts changed is another ask.
    for (field, value) in [
        ("since", json!("2026-01-01T00:00:00Z")),
        ("name", json!("127.0.0.1")),
        ("fingerprint", json!(lab.pin("other_key"))),
    ] {
        let mut other = shown.clone();
        other[field] = value;
        assert_eq!(described.answer(&lab.local(), &phone_answer(&other, true), &paired()).outcome, Outcome::Stale, "{field}");
        assert_eq!(described.answer(&lab.local(), &phone_answer(&other, false), &paired()).outcome, Outcome::Stale, "{field}");
    }
    let mut elsewhere = shown.clone();
    elsewhere["host_id"] = json!("host-2");
    assert_eq!(described.answer(&lab.local(), &phone_answer(&elsewhere, true), &paired()).outcome, Outcome::CheckOnComputer);
    assert!(lab.dure_keys().accepted().unwrap().is_empty());

    // A phone that was removed meanwhile accepts nothing and declines nothing.
    let removed = PhonePermission::told_by(|| false);
    for accept in [true, false] {
        assert_eq!(described.answer(&lab.local(), &phone_answer(shown, accept), &removed).outcome, Outcome::Stale);
    }
    // Also where its answer waits for Dure's key files meanwhile.
    for accept in [true, false] {
        let there = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let still = std::sync::Arc::clone(&there);
        let permission = PhonePermission::told_by(move || still.load(std::sync::atomic::Ordering::SeqCst));
        let keys = lab.dure_keys();
        let held = keys.lock().unwrap();
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| described.answer(&lab.local(), &phone_answer(shown, accept), &permission).outcome);
            std::thread::sleep(Duration::from_millis(700));
            assert!(!waits.is_finished(), "it did not wait");
            there.store(false, std::sync::atomic::Ordering::SeqCst);
            drop(held);
            assert_eq!(waits.join().unwrap(), Outcome::Stale);
        });
    }
    assert!(lab.dure_keys().accepted().unwrap().is_empty());
    assert_eq!(described.asks(&lab.dure_keys()).len(), 1, "the person is still asked");
    assert_eq!(described.answer(&lab.local(), &phone_answer(shown, true), &paired()).outcome, Outcome::Accepted);
    let kept = std::fs::read_to_string(lab.dure_known_hosts()).unwrap();
    assert!(kept.contains(" accepted-in-dure via=phone at=") && kept.ends_with(" host=host-1\n"), "{kept}");
    assert_eq!(lab.dure_keys().accepted().unwrap()[0].via, "phone");
    assert!(described.asks(&lab.dure_keys()).is_empty());
    assert_eq!(checked(&lab, &opts)["state"], "known");
    // Answered again, the ask is gone.
    assert_eq!(described.answer(&lab.local(), &phone_answer(shown, true), &paired()).outcome, Outcome::Stale);
    assert_eq!(persons_files(&lab), before);
    assert_eq!(lab.logins(), 0, "nothing logged in");
}

/// An ask the card asks twice about, here a fingerprint given that didn't
/// match, is shown on the phone as not plain. The phone may decline it, and
/// never accept it: the person accepts it on the computer.
#[test]
fn a_phone_never_accepts_an_ask_the_card_asks_twice_about() {
    use dure_hub_protocol::ssh_key_ask::SshKeyAnswerOutcome as Outcome;
    let lab = Lab::start();
    let opts = lab.direct();
    let mismatch = given(&lab, &opts, &lab.pin("old_ecdsa"));
    assert_eq!(mismatch["given"]["outcome"], "mismatch", "{mismatch}");
    let described = super::phone::Described::default();
    described.replace(vec![described_host(&opts)]).unwrap();
    let asks = serde_json::to_value(described.asks(&lab.dure_keys())).unwrap();
    assert_eq!(asks[0]["plain"], false, "{asks}");
    let shown = &asks[0];

    assert_eq!(described.answer(&lab.local(), &phone_answer(shown, true), &paired()).outcome, Outcome::CheckOnComputer);
    assert!(lab.dure_keys().accepted().unwrap().is_empty());
    assert_eq!(described.answer(&lab.local(), &phone_answer(shown, false), &paired()).outcome, Outcome::Declined);
    assert!(described.asks(&lab.dure_keys()).is_empty());
    let declined = lab.dure_keys().key_asks().unwrap();
    assert_eq!(serde_json::to_value(&declined[0]).unwrap()["state"], "declined");
}

/// What the main window describes is checked whole: each Host by its ID, and
/// no more than a phone is ever shown asks for.
#[test]
fn the_main_window_describes_each_host_by_its_id() {
    let lab = Lab::start();
    let opts = lab.direct();
    let described = super::phone::Described::default();
    let mut without_id = described_host(&opts);
    without_id.question = question(&opts);
    let refused = described.replace(vec![described_host(&opts), without_id]).unwrap_err();
    assert!(refused.starts_with("ssh_host_key_ask_hosts_invalid"), "{refused}");
    let twice = described.replace(vec![described_host(&opts), described_host(&opts)]).unwrap_err();
    assert!(twice.starts_with("ssh_host_key_ask_hosts_invalid"), "{twice}");
    let many = (0..65).map(|_| described_host(&opts)).collect();
    assert!(described.replace(many).is_err());
}

/// What a phone is told about a Host names it only by the known_hosts name
/// it showed: never the SSH config alias or the address the main window keeps
/// (the lead's 2c-1 gate). A label Dure gave an unnamed Host, `user@host` or
/// `user@host:port`, is not passed on either.
#[test]
fn a_phone_is_never_told_the_alias_or_the_user_that_logs_in() {
    use dure_hub_protocol::ssh_key_ask::SshKeyAnswerOutcome as Outcome;
    let lab = Lab::start();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let opts = lab.direct();
    let unknown = checked(&lab, &opts);
    let since = unknown["ask"]["since"].as_str().unwrap();
    let shown = json!({ "host_id": "host-1", "name": name, "fingerprint": lab.pin("host_key"), "since": since });

    // An alias that leads nowhere the Host was saved: its configuration
    // can't be followed, and the advice names the ask, not the alias.
    let mut aliased = asked(&opts);
    aliased["hostId"] = json!("host-1");
    aliased["sshConfigAlias"] = json!("alias-only-the-desktop-knows");
    let described = super::phone::Described::default();
    described
        .replace(vec![super::phone::KeyAskHost {
            question: serde_json::from_value(aliased).unwrap(),
            label: "Lab box".to_string(),
            asked_by: None,
        }])
        .unwrap();
    let refused = described.answer(&lab.local(), &phone_answer(&shown, true), &paired());
    assert_eq!(refused.outcome, Outcome::Refused, "{refused:?}");
    let advice = refused.advice.unwrap();
    assert!(advice.contains(&name) && !advice.contains("alias-only"), "{advice}");
    assert!(lab.dure_keys().accepted().unwrap().is_empty());

    for label in [format!("{}@127.0.0.1", opts.user), format!("{}@127.0.0.1:{}", opts.user, lab.port)] {
        described
            .replace(vec![super::phone::KeyAskHost { label: label.clone(), ..described_host(&opts) }])
            .unwrap();
        let asks = serde_json::to_value(described.asks(&lab.dure_keys())).unwrap();
        assert!(asks[0].get("host_label").is_none(), "{label}: {asks}");
        assert_eq!(asks[0]["name"], json!(name));
    }
}

/// What `dure profiles add` has the app pin (#2232): the keys a connection
/// trusts for the Host, in the bytes the CLI writes from `/ssh/hosts/get`,
/// under Dure's lock. Only those keys, under that name, and never for a Host
/// being removed; a withdrawal waits for the pin and goes over its copy, and
/// a pin after a withdrawal no longer finds the key trusted.
#[test]
fn the_app_pins_a_profiles_keys_from_what_it_trusts_under_its_lock() {
    use super::trust::profile_pin::PinRequest;
    let lab = Lab::start();
    let opts = lab.direct();
    let name = format!("[127.0.0.1]:{}", lab.port);
    let accepted = given(&lab, &opts, &lab.pin("host_key"));
    assert_eq!(accepted["given"]["outcome"], "accepted", "{accepted}");
    let asked = question_for_host(&opts, "host-1");
    let request = |name: &str, fingerprints: &[String]| -> PinRequest {
        serde_json::from_value(json!({ "profileId": "vm-1", "name": name, "fingerprints": fingerprints }))
            .unwrap()
    };
    let pin = |request: &PinRequest| serde_json::to_value(lab.local().pin_profile(&asked, request)).unwrap();
    let copy = lab.home().join(".dure").join("backend-ssh").join("vm-1.known_hosts");
    let trusted = serde_json::to_value(lab.local().trusted_keys(&question(&opts))).unwrap();
    let cli_would_write: String = trusted["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| format!("{name} {} {}\n", key["keyType"].as_str().unwrap(), key["blob"].as_str().unwrap()))
        .collect();
    let host_key = vec![lab.pin("host_key")];

    // The lock another writer holds is waited for.
    let held = lab.dure_keys();
    let locked = held.lock().unwrap();
    let (done, waiting) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| done.send(pin(&request(&name, &host_key))).unwrap());
        std::thread::sleep(Duration::from_millis(300));
        assert!(waiting.try_recv().is_err(), "the pin went ahead of the lock's holder");
        drop(locked);
        let pinned = waiting.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(
            pinned,
            json!({ "state": "pinned", "changed": true,
                    "keys": [{ "keyType": "ssh-ed25519", "fingerprint": lab.pin("host_key") }] })
        );
    });
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), cli_would_write);
    assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(pin(&request(&name, &host_key))["changed"], false);

    // Other keys, or another name: the copy stays as it was.
    let other_key = vec![lab.pin("other_key")];
    for refused in [
        request(&name, &other_key),
        request(&name, &[lab.pin("host_key"), lab.pin("other_key")]),
        request("[127.0.0.2]:22", &host_key),
    ] {
        let answer = pin(&refused);
        assert_eq!(answer["code"], "ssh_host_keys_changed", "{answer}");
    }
    let malformed = pin(&request("db.*", &host_key));
    assert_eq!(malformed["code"], "invalid_request", "{malformed}");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), cli_would_write);

    // Withdrawn with its Host: the copy loses the key, a Host being removed
    // pins nothing, and once it is registered again its key isn't trusted.
    assert_eq!(lab.dure_keys().forget_removed_host("host-1").unwrap(), 1);
    assert!(!std::fs::read_to_string(&copy).unwrap().contains(&cli_would_write));
    assert_eq!(pin(&request(&name, &host_key))["code"], "ssh_host_not_found");
    lab.dure_keys().host_registered("host-1");
    assert_eq!(pin(&request(&name, &host_key))["code"], "ssh_host_keys_changed");
    assert_eq!(lab.logins(), 0, "a pin logged in");
}

/// More than a channel's window holds, so the server reads while this side
/// still sends. A refused save ends before it has read the content.
#[test]
fn a_file_is_saved_over_the_connection() {
    let lab = Lab::start();
    let opts = SshOptions {
        host_key_fingerprints: vec![lab.pin("host_key")],
        ..lab.direct()
    };
    let save = |path: &Path, content: &str| {
        crate::remote_save::write_remote(
            |command, input| {
                let config = config_from(&opts, &lab.local())?;
                run_with(config, command, input, budget_for(input)).map(|said| said.stdout)
            },
            path.to_str().unwrap(),
            content,
        )
    };
    let folder = lab.path("work");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("it's a file");
    std::fs::write(&path, "before").unwrap();
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o640)).unwrap();
    let content = "a 'line' with $HOME and 두레\r\n".repeat(150_000);

    assert_eq!(save(&path, &content), Ok(content.len() as u64));
    assert!(std::fs::read_to_string(&path).unwrap() == content);
    let saved = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(saved & 0o7777, 0o640);

    assert!(save(&folder, &content).is_err());
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
}
