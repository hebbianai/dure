//! The desktop's libssh2 connection against a real OpenSSH server.
//!
//! One private `sshd` on loopback plays the jump host and the endpoint, and
//! its log counts logins. The client's home, config and known_hosts are the
//! lab's, never the user's.

use super::route::Local;
use super::{connect_from, exec_on, SshOptions};
use hmux_ssh_transport::{OpenSsh, SshEndpoint};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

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

fn keygen(path: &Path) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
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
        keygen(&path.join("host_key"));
        keygen(&path.join("client_key"));
        keygen(&path.join("other_key"));
        std::fs::copy(path.join("client_key.pub"), path.join("authorized_keys")).unwrap();
        std::fs::write(
            path.join("sshd_config"),
            format!(
                "ListenAddress 127.0.0.1\nHostKey {d}/host_key\n\
                 AuthorizedKeysFile {d}/authorized_keys\nPasswordAuthentication no\n\
                 KbdInteractiveAuthentication no\nUsePAM no\nStrictModes no\n\
                 AllowTcpForwarding yes\nLogLevel VERBOSE\n",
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

    /// The jump host is trusted by its `HostKeyAlias`; `*.lab` names the
    /// endpoint's real address, port, account and key name only in a
    /// wildcard block.
    fn write_client_home(&self) {
        let ssh = self.home().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::set_permissions(&ssh, PermissionsExt::from_mode(0o700)).unwrap();
        self.trust(&[]);
        std::fs::write(
            ssh.join("config"),
            format!(
                "Host jump\n HostName 127.0.0.1\n Port {port}\n User {user}\n \
                 IdentityFile {d}/client_key\n IdentitiesOnly yes\n HostKeyAlias jump-trust\n \
                 UserKnownHostsFile {known_hosts}\n StrictHostKeyChecking yes\n\
                 Host *.lab\n HostName 127.0.0.1\n Port {port}\n User {user}\n \
                 HostKeyAlias db-trust\n ProxyJump jump\n",
                port = self.port,
                user = current_username(),
                d = self.directory.path().display(),
                known_hosts = ssh.join("known_hosts").display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(ssh.join("config"), PermissionsExt::from_mode(0o600)).unwrap();
    }

    /// known_hosts holds the jump host's key and these `(name, key)` lines.
    fn trust(&self, entries: &[(&str, &str)]) {
        let mut lines = format!("jump-trust {}\n", self.key_line("host_key"));
        for (name, key) in entries {
            lines.push_str(&format!("{name} {}\n", self.key_line(key)));
        }
        std::fs::write(self.home().join(".ssh").join("known_hosts"), lines).unwrap();
    }

    fn local(&self) -> Local {
        Local {
            openssh: OpenSsh::new("ssh", self.home().join(".ssh").join("config")),
            home: self.home(),
        }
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
            passphrase: None,
            host_key_fingerprints: Vec::new(),
            ssh_config_alias: alias.map(str::to_string),
        }
    }

    fn direct(&self) -> SshOptions {
        self.options("127.0.0.1", self.port, &current_username(), None)
    }

    fn run(&self, opts: &SshOptions) -> Result<String, String> {
        let session = connect_from(opts, &self.local())?;
        Ok(exec_on(&session, "printf routed")?.stdout)
    }

    fn logins(&self) -> usize {
        std::thread::sleep(Duration::from_millis(200));
        std::fs::read_to_string(self.path("sshd.log"))
            .unwrap_or_default()
            .matches("Accepted publickey")
            .count()
    }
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
    assert!(
        unenrolled.contains(&format!("`ssh -p {} 127.0.0.1`", lab.port)),
        "{unenrolled}"
    );
    assert_eq!(
        lab.logins(),
        0,
        "credentials were offered to an unpinned host"
    );

    lab.trust(&[(&endpoint, "other_key")]);
    let impostor = lab.run(&lab.direct()).unwrap_err();
    assert!(impostor.starts_with("ssh host key rejected"), "{impostor}");
    assert_eq!(lab.logins(), 0);

    lab.trust(&[(&endpoint, "host_key")]);
    assert_eq!(lab.run(&lab.direct()).unwrap(), "routed");
    assert_eq!(lab.logins(), 1);
}

#[test]
fn an_alias_goes_where_openssh_resolves_it_and_is_pinned_under_its_name() {
    let lab = Lab::start();
    // Registered at an address, port and account that are all wrong: only
    // `ssh -G db.lab` names the real ones.
    let alias = lab.options("registered.invalid", 1, "registered-user", Some("db.lab"));
    let unenrolled = lab.run(&alias).unwrap_err();
    assert!(
        unenrolled.contains(&format!("[db-trust]:{} has no enrolled", lab.port))
            && unenrolled.contains("Connect once with `ssh db.lab`"),
        "{unenrolled}"
    );

    lab.trust(&[(&format!("[db-trust]:{}", lab.port), "host_key")]);
    assert_eq!(lab.run(&alias).unwrap(), "routed");
    // The jump host, then the endpoint over the jump's forwarded stream.
    assert_eq!(lab.logins(), 2);
}

#[test]
fn a_host_trusted_for_remote_hmux_is_trusted_by_every_libssh2_connection() {
    let lab = Lab::start();
    let local = lab.local();
    let direct = SshEndpoint {
        host: "127.0.0.1".into(),
        port: lab.port,
    };
    let aliased = SshEndpoint {
        host: "registered.invalid".into(),
        port: 1,
    };
    let alias = lab.options("registered.invalid", 1, "registered-user", Some("db.lab"));

    // Never trusted: the remote Hmux trust command and libssh2 refuse alike.
    let russh = local.host_fingerprints(&direct, None).unwrap_err();
    let libssh2 = lab.run(&lab.direct()).unwrap_err();
    assert_eq!(russh, libssh2);

    lab.trust(&[
        (&format!("[127.0.0.1]:{}", lab.port), "host_key"),
        (&format!("[db-trust]:{}", lab.port), "host_key"),
    ]);
    for (endpoint, alias, opts) in [
        (&direct, None, lab.direct()),
        (&aliased, Some("db.lab"), alias),
    ] {
        // What remote Hmux pins the Host to...
        let pins = local.host_fingerprints(endpoint, alias).unwrap();
        // ...is what libssh2 checks, whether it is handed those pins or
        // looks them up itself.
        assert_eq!(lab.run(&opts).unwrap(), "routed");
        let handed = SshOptions {
            host_key_fingerprints: pins,
            ..opts
        };
        assert_eq!(lab.run(&handed).unwrap(), "routed");
    }
}
