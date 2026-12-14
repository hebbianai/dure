//! A backend profile's SSH link, end to end through real OpenSSH: it follows
//! its SSH config alias (#1906), and it ends when the link goes quiet (#1947).
//!
//! Two private `sshd`s on loopback play two machines with their own host
//! keys, and a TCP listener behind `ssh -W` plays the backend. The lab's
//! client config stands in for the person's own: the `ssh` this crate runs is
//! a wrapper that hands `ssh -G` that config and runs every connection as it
//! was asked. Profiles are saved at 192.0.2.x (TEST-NET-1, which answers
//! nobody), so a profile connects only where its alias leads.
#![cfg(unix)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use dure_backend_client::{PersistentConnection, RuntimeConfig, selected_profile};
use serde_json::{Value, json};

const START_TIMEOUT: Duration = Duration::from_secs(15);
const BACKEND_ANSWER: &[u8] = b"{\"answered\":true}\n";

/// Choosing a port and binding it are two steps; keep them single-file here.
static START_LOCK: Mutex<()> = Mutex::new(());

/// Located like hmux's route lab: a missing one fails loudly rather than skip.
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
    let output = Command::new("id").arg("-un").output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn keygen(path: &Path) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "route-lab", "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "ssh-keygen failed for {}", path.display());
}

fn write_private(path: &Path, source: &str, mode: u32) {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .unwrap();
    file.write_all(source.as_bytes()).unwrap();
}

/// One machine: a private `sshd` with its own host key.
struct Machine {
    port: u16,
    host_key: String,
    log: PathBuf,
    /// The only handle that may stop the server: never a pattern kill.
    server: Child,
}

impl Machine {
    fn start(directory: &Path, name: &str) -> Self {
        let host_key = directory.join(format!("{name}_host_key"));
        keygen(&host_key);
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
                 AllowTcpForwarding yes\n\
                 LogLevel VERBOSE\n",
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

    fn logins(&self) -> String {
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
    }
}

/// The backend behind `ssh -W`: it answers every line with one frame and
/// counts the connections that reach it.
struct Backend {
    port: u16,
    connections: Arc<AtomicUsize>,
}

impl Backend {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&connections);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                counted.fetch_add(1, Ordering::SeqCst);
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    for line in BufReader::new(stream).lines() {
                        if line.is_err() || writer.write_all(BACKEND_ANSWER).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        Self { port, connections }
    }
}

/// A link to a machine that can go quiet the way one does through a laptop's
/// sleep or a NAT that forgot it: nothing is closed, and nothing gets through
/// any more. A connection made after that gets through again.
struct Link {
    port: u16,
    quiet_flags: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
}

impl Link {
    fn to(machine: &Machine) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let machine_port = machine.port;
        let quiet_flags = Arc::new(Mutex::new(Vec::new()));
        let accepted = Arc::clone(&quiet_flags);
        thread::spawn(move || {
            for client in listener.incoming() {
                let Ok(client) = client else { return };
                let server = TcpStream::connect(("127.0.0.1", machine_port)).unwrap();
                let quiet = Arc::new(AtomicBool::new(false));
                accepted.lock().unwrap().push(Arc::clone(&quiet));
                let back = (server.try_clone().unwrap(), client.try_clone().unwrap());
                let back_quiet = Arc::clone(&quiet);
                thread::spawn(move || carry(client, server, &quiet));
                thread::spawn(move || carry(back.0, back.1, &back_quiet));
            }
        });
        Self { port, quiet_flags }
    }

    /// Every connection made so far gets nothing through any more.
    fn go_quiet(&self) {
        for quiet in self.quiet_flags.lock().unwrap().iter() {
            quiet.store(true, Ordering::SeqCst);
        }
    }
}

/// Copies `from` to `to` until either ends, and drops what it reads once the
/// link went quiet.
fn carry(mut from: TcpStream, mut to: TcpStream, quiet: &AtomicBool) {
    let mut buffer = [0; 16 * 1024];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        if !quiet.load(Ordering::SeqCst) && to.write_all(&buffer[..read]).is_err() {
            return;
        }
    }
    if !quiet.load(Ordering::SeqCst) {
        let _ = to.shutdown(Shutdown::Write);
    }
}

struct Lab {
    directory: tempfile::TempDir,
    user: String,
    machine: Machine,
    other_machine: Machine,
    backend: Backend,
}

/// A profile saved at `host:port`, pinned to `pinned_key` under that name,
/// following `alias` when there is one.
struct Saved<'a> {
    id: &'a str,
    host: &'a str,
    port: u16,
    pinned_key: &'a str,
    alias: Option<&'a str>,
}

impl Lab {
    fn start() -> Self {
        // Under /tmp, like the pinned material: short, and no white space.
        let directory = tempfile::Builder::new()
            .prefix("dure-route-lab-")
            .tempdir_in("/tmp")
            .unwrap();
        let path = directory.path();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        keygen(&path.join("client_key"));
        std::fs::copy(path.join("client_key.pub"), path.join("authorized_keys")).unwrap();
        let machine = Machine::start(path, "machine");
        let other_machine = Machine::start(path, "other");
        let lab = Self {
            user: current_username(),
            machine,
            other_machine,
            backend: Backend::start(),
            directory,
        };
        lab.write_client_config();
        lab.write_ssh_wrapper();
        lab
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    /// What the person's own SSH configuration would say. `proxied` adds
    /// everything a profile must never take from it.
    fn write_client_config(&self) {
        let marker = |name: &str| self.path(name).display().to_string();
        std::fs::write(
            self.path("ssh_config"),
            format!(
                "Host moved\n  HostName 127.0.0.1\n  Port {port}\n\
                 Host stranger\n  HostName 127.0.0.1\n  Port {other_port}\n\
                 Host proxied\n  HostName 127.0.0.1\n  Port {port}\n\
                 \x20 User someone-else\n\
                 \x20 ProxyCommand /bin/sh -c 'touch {proxy_ran}; exit 1'\n\
                 \x20 PermitLocalCommand yes\n\
                 \x20 LocalCommand touch {local_ran}\n\
                 \x20 IdentityAgent {no_agent}\n\
                 \x20 HostKeyAlias wrong-name\n\
                 \x20 StrictHostKeyChecking no\n",
                port = self.machine.port,
                other_port = self.other_machine.port,
                proxy_ran = marker("proxy-ran"),
                local_ran = marker("local-ran"),
                no_agent = marker("no-agent"),
            ),
        )
        .unwrap();
    }

    /// `ssh -G` reads the lab config instead of the person's, and records the
    /// alias it was asked about; every connection runs as it was asked.
    fn write_ssh_wrapper(&self) {
        write_private(
            &self.path("ssh"),
            &format!(
                "#!/bin/sh\n\
                 unset SSH_AUTH_SOCK\n\
                 if [ \"$1\" = \"-G\" ]; then\n\
                 \x20 printf '%s\\n' \"$3\" >> '{lookups}'\n\
                 \x20 exec ssh -F '{config}' \"$@\"\n\
                 fi\n\
                 exec ssh \"$@\"\n",
                lookups = self.path("lookups").display(),
                config = self.path("ssh_config").display(),
            ),
            0o700,
        );
    }

    fn lookups(&self) -> Vec<String> {
        std::fs::read_to_string(self.path("lookups"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// A Dure home holding exactly these profiles, as `dure profiles add`
    /// writes them.
    fn dure_home(&self, profiles: &[Saved<'_>]) -> PathBuf {
        let root = self.path(&format!("home-{}", profiles[0].id));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut catalog = Vec::new();
        let mut references = Vec::new();
        let mut routes = Vec::new();
        for saved in profiles {
            let name = if saved.port == 22 {
                saved.host.to_string()
            } else {
                format!("[{}]:{}", saved.host, saved.port)
            };
            let known_hosts = root.join(format!("{}.known_hosts", saved.id));
            write_private(
                &known_hosts,
                &format!("{name} {}\n", saved.pinned_key),
                0o600,
            );
            let identity = root.join(format!("{}.key", saved.id));
            std::fs::copy(self.path("client_key"), &identity).unwrap();
            std::fs::set_permissions(&identity, std::fs::Permissions::from_mode(0o600)).unwrap();
            references.push(json!({
                "reference": format!("known-hosts-profile:{}", saved.id),
                "kind": "known_hosts_file",
                "path": known_hosts,
            }));
            references.push(json!({
                "reference": format!("credential-profile:{}", saved.id),
                "kind": "identity_file",
                "path": identity,
            }));
            if let Some(alias) = saved.alias {
                routes.push(json!({ "profileId": saved.id, "sshConfigAlias": alias }));
            }
            catalog.push(self.profile(saved));
        }
        let write_catalog = |name: &str, value: Value| {
            write_private(&root.join(name), &format!("{value}\n"), 0o600);
        };
        write_catalog(
            "backend-profiles.json",
            json!({ "schemaVersion": 1, "kind": "dure.backend_profiles", "profiles": catalog }),
        );
        write_catalog(
            "backend-ssh-references.json",
            json!({
                "schemaVersion": 1,
                "kind": "dure.backend_ssh_references",
                "references": references,
            }),
        );
        if !routes.is_empty() {
            write_catalog(
                "backend-ssh-routes.json",
                json!({ "schemaVersion": 1, "kind": "dure.backend_ssh_routes", "routes": routes }),
            );
        }
        root
    }

    fn profile(&self, saved: &Saved<'_>) -> Value {
        json!({
            "id": saved.id,
            "default": false,
            "transport": {
                "kind": "ssh",
                "host": saved.host,
                "port": saved.port,
                "user": self.user,
                "endpoint": { "kind": "tcp", "host": "127.0.0.1", "port": self.backend.port },
                "connectTimeoutMs": 5_000,
            },
            "auth": {
                "kind": "identity_file",
                "reference": format!("credential-profile:{}", saved.id),
            },
            "trust": {
                "kind": "known_hosts",
                "reference": format!("known-hosts-profile:{}", saved.id),
            },
            "expected": {
                "backendId": "route-lab",
                "generation": "route-lab-v1",
                "protocol": {
                    "minimum": { "major": 1, "minor": 0 },
                    "maximum": { "major": 1, "minor": 0 }
                },
                "capabilities": ["backend.connection.persistent"],
            },
            "deadlineMs": 10_000,
        })
    }

    /// `work` on one new connection over profile `id`, closed afterwards.
    fn on_connection<T>(
        &self,
        root: &Path,
        id: &str,
        work: impl AsyncFnOnce(&mut PersistentConnection) -> Result<T, String>,
    ) -> Result<T, String> {
        let config = RuntimeConfig {
            ssh_command: self.path("ssh"),
            ..RuntimeConfig::default()
        };
        let selected = selected_profile(root, &config, Some(id)).map_err(|error| error.code)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            let mut connection = PersistentConnection::connect(&selected, &config, deadline)
                .await
                .map_err(|error| error.code)?;
            let result = work(&mut connection).await;
            connection.close().await;
            result
        })
    }

    /// One request over profile `id`, and what came back.
    fn exchange(&self, root: &Path, id: &str) -> Result<Vec<u8>, String> {
        self.on_connection(root, id, request)
    }
}

/// One request on `connection`, and what came back.
async fn request(connection: &mut PersistentConnection) -> Result<Vec<u8>, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    connection
        .exchange(b"{}\n", deadline)
        .await
        .map_err(|error| error.code)
}

#[test]
fn a_profile_whose_alias_moved_to_another_address_of_the_same_machine_connects() {
    let lab = Lab::start();
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[
        Saved {
            id: "moved",
            host: "192.0.2.1",
            port: lab.machine.port,
            pinned_key: &key,
            alias: Some("moved"),
        },
        // Saved on port 22, so its keys are filed under the bare address.
        Saved {
            id: "moved-from-22",
            host: "192.0.2.2",
            port: 22,
            pinned_key: &key,
            alias: Some("moved"),
        },
    ]);
    for id in ["moved", "moved-from-22"] {
        assert_eq!(
            lab.exchange(&root, id).as_deref(),
            Ok(BACKEND_ANSWER),
            "{id}; sshd log: {}",
            lab.machine.logins()
        );
    }
    assert_eq!(lab.backend.connections.load(Ordering::SeqCst), 2);
    assert_eq!(lab.lookups(), ["moved", "moved"]);
}

#[test]
fn an_alias_that_leads_to_a_machine_with_another_key_is_refused() {
    let lab = Lab::start();
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[Saved {
        id: "stranger",
        host: "192.0.2.1",
        port: lab.machine.port,
        pinned_key: &key,
        alias: Some("stranger"),
    }]);
    assert_eq!(
        lab.exchange(&root, "stranger"),
        Err("backend_transport_ssh_failed".to_string())
    );
    assert_eq!(lab.backend.connections.load(Ordering::SeqCst), 0);
    assert_eq!(lab.other_machine.logins(), "", "nothing logs in there");
}

#[test]
fn a_config_that_adds_proxy_command_and_other_options_has_no_effect() {
    let lab = Lab::start();
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[Saved {
        id: "proxied",
        host: "192.0.2.1",
        port: lab.machine.port,
        pinned_key: &key,
        alias: Some("proxied"),
    }]);
    assert_eq!(
        lab.exchange(&root, "proxied").as_deref(),
        Ok(BACKEND_ANSWER)
    );
    assert!(!lab.path("proxy-ran").exists(), "ProxyCommand ran");
    assert!(!lab.path("local-ran").exists(), "LocalCommand ran");
    let logins = lab.machine.logins();
    assert!(
        logins.contains(&format!("Accepted publickey for {} ", lab.user)),
        "logged in as the saved user: {logins}"
    );
}

#[test]
fn a_profile_without_an_alias_is_unchanged() {
    let lab = Lab::start();
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[Saved {
        id: "direct",
        host: "127.0.0.1",
        port: lab.machine.port,
        pinned_key: &key,
        alias: None,
    }]);
    assert_eq!(lab.exchange(&root, "direct").as_deref(), Ok(BACKEND_ANSWER));
    assert!(lab.lookups().is_empty(), "no alias was looked up");

    // Saved where nothing answers, it still dials only that address.
    let unreachable = lab.dure_home(&[Saved {
        id: "unreachable",
        host: "192.0.2.1",
        port: lab.machine.port,
        pinned_key: &key,
        alias: None,
    }]);
    assert_eq!(
        lab.exchange(&unreachable, "unreachable"),
        Err("backend_transport_ssh_failed".to_string())
    );
    assert!(lab.lookups().is_empty(), "no alias was looked up");
}

/// Longer than ssh takes to give up on a server that stopped answering its
/// keepalives, so the request ends because ssh noticed, not at its deadline.
const QUIET_REQUEST_DEADLINE: Duration = Duration::from_secs(150);

#[test]
#[ignore = "waits out ssh's keepalive window, about a minute"]
fn a_link_that_goes_quiet_ends_the_request_long_before_its_deadline() {
    let lab = Lab::start();
    let link = Link::to(&lab.machine);
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[Saved {
        id: "quiet",
        host: "127.0.0.1",
        port: link.port,
        pinned_key: &key,
        alias: None,
    }]);
    let (answer, ended, waited) = lab
        .on_connection(&root, "quiet", async |connection| {
            let answer = request(connection).await?;
            link.go_quiet();
            let asked = tokio::time::Instant::now();
            let ended = connection
                .exchange(b"{}\n", asked + QUIET_REQUEST_DEADLINE)
                .await
                .map_err(|error| error.code);
            Ok((answer, ended, asked.elapsed()))
        })
        .unwrap();
    assert_eq!(answer, BACKEND_ANSWER);
    eprintln!("the quiet link ended the request after {waited:?}: {ended:?}");
    assert_eq!(ended, Err("backend_transport_ssh_failed".to_string()));
    assert!(waited < Duration::from_secs(75), "waited {waited:?}");
    // What the next request does: a new connection, which gets through.
    assert_eq!(lab.exchange(&root, "quiet").as_deref(), Ok(BACKEND_ANSWER));
}
