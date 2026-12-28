//! A backend profile's SSH link, end to end through real OpenSSH: it follows
//! its SSH config alias (#1906) along the alias's route (#2232), and it ends
//! when the link goes quiet (#1947).
//!
//! Two private `sshd`s on loopback play two machines with their own host
//! keys, and a TCP listener behind `ssh -W` plays the backend. A profile that
//! follows an alias takes its route from Hmux's `ssh-route-stdio` as its
//! `ProxyCommand`; here a script stands in for Hmux, which carries the
//! connection to where the lab's client config sends the alias, or reports a
//! lost alias as Hmux does. Hmux's own lab runs the real route command through
//! jump hosts. Profiles are saved at 192.0.2.x (TEST-NET-1, which answers
//! nobody), so a profile connects only where its route leads.
#![cfg(unix)]

// The control plane's tests write their fixtures the same way.
#[path = "../../control-plane/src/fixture_executable.rs"]
mod fixture_executable;
#[path = "support/sshd.rs"]
mod sshd;

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use dure_backend_client::{PersistentConnection, RuntimeConfig, pinned_keys_of, selected_profile};
use fixture_executable::write_fixture_executable;
use serde_json::{Value, json};
use sshd::{Machine, current_username, keygen};

const BACKEND_ANSWER: &[u8] = b"{\"answered\":true}\n";

/// Writes a new owner-only file.
fn write_private(path: &Path, source: &str) {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(source.as_bytes()).unwrap();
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
        let machine = Machine::start(path, "machine", "AllowTcpForwarding yes\n");
        let other_machine = Machine::start(path, "other", "AllowTcpForwarding yes\n");
        let lab = Self {
            user: current_username(),
            machine,
            other_machine,
            backend: Backend::start(),
            directory,
        };
        lab.write_client_config();
        lab.write_route_command(&lab.path("hmux"));
        lab
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    /// What the person's own SSH configuration would say. `odd` adds what a
    /// profile must never take from it.
    fn write_client_config(&self) {
        let marker = |name: &str| self.path(name).display().to_string();
        std::fs::write(
            self.path("ssh_config"),
            format!(
                "Host moved\n  HostName 127.0.0.1\n  Port {port}\n\
                 Host stranger\n  HostName 127.0.0.1\n  Port {other_port}\n\
                 Host odd\n  HostName 127.0.0.1\n  Port {port}\n\
                 \x20 User someone-else\n\
                 \x20 PermitLocalCommand yes\n\
                 \x20 LocalCommand touch {local_ran}\n\
                 \x20 IdentityAgent {no_agent}\n\
                 \x20 HostKeyAlias wrong-name\n\
                 \x20 StrictHostKeyChecking no\n",
                port = self.machine.port,
                other_port = self.other_machine.port,
                local_ran = marker("local-ran"),
                no_agent = marker("no-agent"),
            ),
        )
        .unwrap();
    }

    /// Writes the stand-in for Hmux at `path`: it publishes
    /// `ssh-route-stdio`, records each alias it is asked about, and carries
    /// the connection to the address the lab config gives the alias. An alias
    /// the config doesn't define is reported lost, as Hmux reports it.
    fn write_route_command(&self, path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_fixture_executable(
            path,
            format!(
                "#!/bin/bash\n\
                 if [ \"$1\" = capabilities ]; then\n\
                 \x20 printf '%s' '{{\"schemaVersion\":2,\"capabilities\":[\"ssh_route_stdio_v1\"]}}'\n\
                 \x20 exit 0\n\
                 fi\n\
                 [ \"$1\" = ssh-route-stdio ] || exit 2\n\
                 shift\n\
                 while [ $# -gt 1 ]; do\n\
                 \x20 case \"$1\" in --alias) alias=$2 ;; --report) report=$2 ;; esac\n\
                 \x20 shift 2\n\
                 done\n\
                 printf '%s\\n' \"$alias\" >> '{lookups}'\n\
                 answer=$(ssh -G -F '{config}' -- \"$alias\") || exit 1\n\
                 host=$(printf '%s\\n' \"$answer\" | awk '$1 == \"hostname\" {{ print $2 }}')\n\
                 port=$(printf '%s\\n' \"$answer\" | awk '$1 == \"port\" {{ print $2 }}')\n\
                 if [ \"$host\" = \"$alias\" ]; then\n\
                 \x20 umask 077\n\
                 \x20 printf '%s' '{{\"schemaVersion\":1,\"code\":\"hmux_ssh_alias_lost\",\"message\":\"the SSH config lost the alias\"}}' > \"$report\"\n\
                 \x20 exit 1\n\
                 fi\n\
                 exec 3<>\"/dev/tcp/$host/$port\" || exit 1\n\
                 cat <&3 &\n\
                 cat >&3\n",
                lookups = self.path("lookups").display(),
                config = self.path("ssh_config").display(),
            ),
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
            write_private(&known_hosts, &format!("{name} {}\n", saved.pinned_key));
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
            write_private(&root.join(name), &format!("{value}\n"));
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
        self.on_connection_through(root, id, Some(&self.path("hmux")), work)
    }

    /// [`Self::on_connection`], with `route_command` standing for Hmux.
    fn on_connection_through<T>(
        &self,
        root: &Path,
        id: &str,
        route_command: Option<&Path>,
        work: impl AsyncFnOnce(&mut PersistentConnection) -> Result<T, String>,
    ) -> Result<T, String> {
        let config = RuntimeConfig {
            route_command: route_command.map(Path::to_path_buf),
            ..RuntimeConfig::default()
        };
        self.on_connection_with(root, id, &config, work)
    }

    /// [`Self::on_connection`], dialled as `config` says.
    fn on_connection_with<T>(
        &self,
        root: &Path,
        id: &str,
        config: &RuntimeConfig,
        work: impl AsyncFnOnce(&mut PersistentConnection) -> Result<T, String>,
    ) -> Result<T, String> {
        let selected = selected_profile(root, config, Some(id)).map_err(|error| error.code)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            let mut connection = PersistentConnection::connect(&selected, config, deadline)
                .await
                .map_err(|error| error.code)?;
            let result = work(&mut connection).await;
            connection.close().await;
            result
        })
    }

    /// A profile saved at `machine`'s own address, pinned to `pinned_key`.
    fn direct_home(&self, id: &str, machine: &Machine, pinned_key: &str) -> PathBuf {
        self.dure_home(&[Saved {
            id,
            host: "127.0.0.1",
            port: machine.port,
            pinned_key,
            alias: None,
        }])
    }

    /// `ssh` behind `script`, which runs first.
    fn ssh_after(&self, script: &str) -> RuntimeConfig {
        let command = self.path("ssh-after");
        let _ = std::fs::remove_file(&command);
        write_fixture_executable(&command, format!("#!/bin/sh\n{script}\nexec ssh \"$@\"\n"));
        RuntimeConfig {
            ssh_command: command,
            ..RuntimeConfig::default()
        }
    }

    /// One request over profile `id`, and what came back.
    fn exchange(&self, root: &Path, id: &str) -> Result<Vec<u8>, String> {
        self.on_connection(root, id, request)
    }

    /// [`Self::exchange`], with `route_command` standing for Hmux.
    fn exchange_through(
        &self,
        root: &Path,
        id: &str,
        route_command: Option<&Path>,
    ) -> Result<Vec<u8>, String> {
        self.on_connection_through(root, id, route_command, request)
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
fn only_the_route_comes_from_the_config_the_login_and_the_pins_stay_the_profiles() {
    let lab = Lab::start();
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[Saved {
        id: "odd",
        host: "192.0.2.1",
        port: lab.machine.port,
        pinned_key: &key,
        alias: Some("odd"),
    }]);
    assert_eq!(lab.exchange(&root, "odd").as_deref(), Ok(BACKEND_ANSWER));
    assert!(!lab.path("local-ran").exists(), "LocalCommand ran");
    let logins = lab.machine.logins();
    assert!(
        logins.contains(&format!("Accepted publickey for {} ", lab.user)),
        "logged in as the saved user: {logins}"
    );
}

#[test]
fn a_route_refusal_is_read_from_its_report_and_nothing_is_dialled() {
    let lab = Lab::start();
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[Saved {
        id: "lost",
        host: "192.0.2.1",
        port: lab.machine.port,
        pinned_key: &key,
        alias: Some("lost-alias"),
    }]);
    assert_eq!(
        lab.exchange(&root, "lost"),
        Err("backend_transport_ssh_route_refused".to_string())
    );
    assert_eq!(lab.lookups(), ["lost-alias"]);
    assert_eq!(lab.machine.logins(), "", "nothing logs in");
}

#[test]
fn a_profile_that_follows_an_alias_needs_an_hmux_that_follows_routes() {
    let lab = Lab::start();
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[Saved {
        id: "moved",
        host: "192.0.2.1",
        port: lab.machine.port,
        pinned_key: &key,
        alias: Some("moved"),
    }]);
    let older = lab.path("older-hmux");
    write_fixture_executable(
        &older,
        "#!/bin/sh\nprintf '%s' '{\"schemaVersion\":2,\"capabilities\":[\"pairing_v1\"]}'\n",
    );
    for route_command in [None, Some(older.as_path())] {
        assert_eq!(
            lab.exchange_through(&root, "moved", route_command),
            Err("backend_transport_ssh_route_unsupported".to_string())
        );
    }
    assert!(lab.lookups().is_empty(), "no route was asked for");
    assert_eq!(lab.backend.connections.load(Ordering::SeqCst), 0);
}

/// The `ProxyCommand` reaches the person's shell whole, wherever Hmux lives:
/// spaces, quotes, `%`, `$` and non-ASCII characters in its path.
#[test]
fn an_hmux_at_an_odd_path_is_run_as_written() {
    let lab = Lab::start();
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[Saved {
        id: "moved",
        host: "192.0.2.1",
        port: lab.machine.port,
        pinned_key: &key,
        alias: Some("moved"),
    }]);
    let odd = lab.path("Dure's \"app\" 100% $HOME é/hmux");
    lab.write_route_command(&odd);
    assert_eq!(
        lab.exchange_through(&root, "moved", Some(&odd)).as_deref(),
        Ok(BACKEND_ANSWER)
    );
    assert_eq!(lab.lookups(), ["moved"]);
}

/// A key file keeps its own path, whatever is in it: `ssh` is given a link
/// with a plain name.
#[test]
fn a_key_at_an_odd_path_logs_in() {
    let lab = Lab::start();
    let root = lab.direct_home("odd-key", &lab.machine, &lab.machine.host_key);
    let odd = root.join("my keys %h 100%");
    std::fs::create_dir(&odd).unwrap();
    let key = odd.join("it's \"mine\" ${HOME}");
    std::fs::rename(root.join("odd-key.key"), &key).unwrap();
    let catalog = root.join("backend-ssh-references.json");
    let mut references: Value = serde_json::from_slice(&std::fs::read(&catalog).unwrap()).unwrap();
    for entry in references["references"].as_array_mut().unwrap() {
        if entry["kind"] == "identity_file" {
            entry["path"] = json!(key);
        }
    }
    std::fs::write(&catalog, references.to_string()).unwrap();
    assert_eq!(
        lab.exchange(&root, "odd-key").as_deref(),
        Ok(BACKEND_ANSWER)
    );
}

/// An encrypted key asks for nothing: the agent that holds it signs.
#[test]
fn an_encrypted_key_logs_in_through_the_agent_that_holds_it() {
    let lab = Lab::start();
    let root = lab.direct_home("encrypted", &lab.machine, &lab.machine.host_key);
    let key = root.join("encrypted.key");
    let socket = lab.path("agent");
    let mut agent = Command::new("ssh-agent")
        .args(["-D", "-a"])
        .arg(&socket)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    while !socket.exists() {
        assert!(agent.try_wait().unwrap().is_none(), "ssh-agent ended");
        thread::sleep(Duration::from_millis(20));
    }
    let added = Command::new("ssh-add")
        .arg("-q")
        .arg(&key)
        .env("SSH_AUTH_SOCK", &socket)
        .status();
    let encrypted = Command::new("ssh-keygen")
        .args(["-q", "-p", "-P", "", "-N", "secret", "-f"])
        .arg(&key)
        .status();
    let agent_of_the_person =
        lab.ssh_after(&format!("export SSH_AUTH_SOCK='{}'", socket.display()));
    let through = lab.on_connection_with(&root, "encrypted", &agent_of_the_person, request);
    let without = lab.on_connection_with(
        &root,
        "encrypted",
        &lab.ssh_after("unset SSH_AUTH_SOCK"),
        request,
    );
    agent.kill().unwrap();
    agent.wait().unwrap();
    assert!(added.unwrap().success() && encrypted.unwrap().success());
    assert_eq!(through.as_deref(), Ok(BACKEND_ANSWER));
    assert_eq!(without, Err("backend_transport_ssh_failed".to_string()));
}

/// The key file is replaced after it was checked and before `ssh` reads it.
/// `ssh` then offers the new key, and still only to the pinned machine.
#[test]
fn the_pinned_host_key_decides_also_for_a_key_replaced_at_the_last_moment() {
    let lab = Lab::start();
    let next = lab.path("next_key");
    keygen(&next);
    let next_public = std::fs::read_to_string(next.with_extension("pub")).unwrap();
    let mut authorized = std::fs::read_to_string(lab.path("authorized_keys")).unwrap();
    authorized.push_str(&next_public);
    std::fs::write(lab.path("authorized_keys"), authorized).unwrap();
    for (id, machine, expected) in [
        ("pinned", &lab.machine, Ok(BACKEND_ANSWER)),
        (
            "stranger",
            &lab.other_machine,
            Err("backend_transport_ssh_failed"),
        ),
    ] {
        let root = lab.direct_home(id, machine, &lab.machine.host_key);
        let replaced = lab.ssh_after(&format!(
            "cp '{}' '{id_next}' && chmod 600 '{id_next}' && mv '{id_next}' '{}'",
            next.display(),
            root.join(format!("{id}.key")).display(),
            id_next = root.join("next").display(),
        ));
        let answer = lab.on_connection_with(&root, id, &replaced, request);
        assert_eq!(
            answer.as_deref().map_err(String::as_str),
            expected,
            "{id}; sshd log: {}",
            machine.logins()
        );
    }
    assert!(lab.machine.logins().contains("Accepted publickey"));
    assert_eq!(lab.other_machine.logins(), "", "nothing logs in there");
}

/// An address that changed hands leaves both machines' keys filed under its
/// name, and a usual connection takes either. One held to a key is answered
/// only by the machine that holds that key, so whoever says which machine it
/// reached never names the other.
#[test]
fn a_connection_held_to_one_pinned_key_reaches_only_its_machine() {
    let lab = Lab::start();
    for (id, machine, other) in [
        ("first", &lab.machine, &lab.other_machine),
        ("second", &lab.other_machine, &lab.machine),
    ] {
        let both = format!(
            "{}\n[127.0.0.1]:{} {}",
            other.host_key, machine.port, machine.host_key
        );
        let root = lab.direct_home(id, machine, &both);
        let config = RuntimeConfig::default();
        let selected = selected_profile(&root, &config, Some(id)).unwrap();
        assert_eq!(lab.exchange(&root, id).as_deref(), Ok(BACKEND_ANSWER));

        let keys = pinned_keys_of(&selected).unwrap();
        assert_eq!(keys.len(), 2, "{id}");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for key in keys {
            let answer = runtime.block_on(async {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
                let mut connection =
                    PersistentConnection::connect_pinned_to(&selected, &config, deadline, &key)
                        .await
                        .unwrap();
                let answer = request(&mut connection).await;
                connection.close().await;
                answer
            });
            let held = format!("{} {}", key.key_type, key.blob);
            let expected = if held == machine.host_key {
                Ok(BACKEND_ANSWER)
            } else {
                assert_eq!(held, other.host_key);
                Err("backend_transport_ssh_failed")
            };
            assert_eq!(answer.as_deref().map_err(String::as_str), expected, "{id}");
        }
    }
}

/// What proves the machine at the other end is `ssh`'s own check of the one
/// key this connection was given. That holds only on a connection of its own:
/// one opened earlier was checked against something else. And only while `ssh`
/// never adds a key the server offers, and asks nobody else about one. `ssh`
/// itself says here what the options come to, whatever list they are in.
#[test]
fn a_connection_held_to_one_key_shares_none_and_learns_no_key() {
    let lab = Lab::start();
    let root = lab.direct_home("held", &lab.machine, &lab.machine.host_key);
    let arguments = lab.path("arguments");
    let pinned = lab.path("pinned");
    let config = lab.ssh_after(&format!(
        "printf '%s\\n' \"$@\" > '{}'\n\
         for argument in \"$@\"; do\n\
         \x20 case \"$argument\" in UserKnownHostsFile=*) cp \"${{argument#*=}}\" '{}' ;; esac\n\
         done",
        arguments.display(),
        pinned.display(),
    ));
    let selected = selected_profile(&root, &config, Some("held")).unwrap();
    let key = pinned_keys_of(&selected).unwrap().remove(0);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let answer = runtime.block_on(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let mut connection =
            PersistentConnection::connect_pinned_to(&selected, &config, deadline, &key)
                .await
                .unwrap();
        let answer = request(&mut connection).await;
        connection.close().await;
        answer
    });
    assert_eq!(answer.as_deref(), Ok(BACKEND_ANSWER));
    assert_eq!(
        std::fs::read_to_string(&pinned).unwrap(),
        format!(
            "[127.0.0.1]:{} {}\n",
            lab.machine.port, lab.machine.host_key
        ),
        "the one key and nothing else"
    );

    let arguments = std::fs::read_to_string(&arguments).unwrap();
    let said = Command::new("ssh")
        .arg("-G")
        .args(arguments.lines())
        .output()
        .unwrap();
    assert!(said.status.success());
    let said = String::from_utf8(said.stdout).unwrap();
    let option = |name: &str| {
        said.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
            .filter(|value| *value != "none")
    };
    for (name, value) in [
        // No connection of somebody else's, nor one left open for the next.
        ("controlmaster", Some("false")),
        ("controlpath", None),
        ("controlpersist", Some("no")),
        // Nothing but the file it was given vouches for the server.
        ("stricthostkeychecking", Some("true")),
        ("updatehostkeys", Some("false")),
        ("verifyhostkeydns", Some("false")),
        ("globalknownhostsfile", Some("/dev/null")),
        ("knownhostscommand", None),
        ("hostkeyalias", None),
    ] {
        assert_eq!(option(name), value, "{name}");
    }
    assert!(
        option("userknownhostsfile").is_some_and(|files| !files.contains(' ')),
        "one known_hosts file"
    );
}

/// The desktop app ends without dropping its connections: it removes their
/// folders first, and a connection that is up needs nothing in its folder.
#[test]
fn a_program_that_ends_can_remove_the_folders_its_connections_hold() {
    for case in [
        "a_connection_that_is_up_needs_nothing_in_its_folder",
        "a_folder_goes_while_its_connection_still_waits",
    ] {
        let ended = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", case, "--ignored"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ended.stdout);
        assert!(
            ended.status.success() && said.contains("1 passed"),
            "{said}"
        );
    }
}

#[test]
#[ignore = "ends its process's connections, so the test above runs it in its own"]
fn a_connection_that_is_up_needs_nothing_in_its_folder() {
    held_folder_is_removed(false);
}

/// As when an app quits offline.
#[test]
#[ignore = "ends its process's connections, so the test above runs it in its own"]
fn a_folder_goes_while_its_connection_still_waits() {
    held_folder_is_removed(true);
}

fn held_folder_is_removed(still_waits: bool) {
    let lab = Lab::start();
    let root = lab.direct_home("held", &lab.machine, &lab.machine.host_key);
    let arguments = lab.path("arguments");
    // Written whole before `ssh` starts.
    let config = lab.ssh_after(&format!(
        "printf '%s\\n' \"$@\" > '{0}.next' && mv '{0}.next' '{0}'",
        arguments.display()
    ));
    if still_waits {
        lab.machine.freeze();
    }
    let ended = lab.on_connection_with(&root, "held", &config, async |connection| {
        if !still_waits {
            request(connection).await?;
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !arguments.exists() {
            assert!(std::time::Instant::now() < deadline, "ssh never started");
            thread::sleep(Duration::from_millis(10));
        }
        let written = std::fs::read_to_string(&arguments).unwrap();
        let link = written
            .lines()
            .find_map(|line| line.strip_prefix("IdentityFile="))
            .map(PathBuf::from)
            .unwrap();
        assert!(link.is_symlink(), "{}", link.display());
        dure_backend_client::remove_held_ssh_folders();
        assert!(!link.parent().unwrap().exists());
        if !still_waits {
            assert_eq!(request(connection).await.as_deref(), Ok(BACKEND_ANSWER));
        }
        Ok(())
    });
    assert_eq!(ended, Ok(()));
    assert!(root.join("held.key").is_file(), "the key itself stays");
    // The program is ending: nothing new is opened, so nothing new is left.
    assert_eq!(
        lab.on_connection_with(&root, "held", &config, request),
        Err("backend_transport_reference_unavailable".to_string())
    );
}

// The lab's ssh alone sees this directory as its login account's home
// (support/login_home.c). Setting HOME alone wouldn't move OpenSSH's defaults.
#[cfg(target_os = "linux")]
mod login {
    use super::*;

    fn dial(lab: &Lab, auto: bool, port: u16) -> Result<Vec<u8>, String> {
        let root = lab.dure_home(&[Saved {
            id: "login",
            host: "127.0.0.1",
            port,
            pinned_key: &lab.machine.host_key,
            alias: None,
        }]);
        if auto {
            let path = root.join("backend-profiles.json");
            let mut catalog: Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            catalog["profiles"][0]["auth"] = json!({"kind":"ssh_agent"});
            std::fs::write(path, catalog.to_string()).unwrap();
        } else {
            // Only this untrusted key may be offered, even beside a working default.
            std::fs::copy(lab.path("other_key"), root.join("login.key")).unwrap();
        }
        let config = RuntimeConfig {
            ssh_command: lab.path("login-ssh"),
            ..RuntimeConfig::default()
        };
        lab.on_connection_with(&root, "login", &config, async |connection| {
            connection
                .exchange(
                    b"{}\n",
                    tokio::time::Instant::now() + Duration::from_secs(10),
                )
                .await
                .map_err(|error| {
                    assert_eq!(error.code, "backend_transport_ssh_failed");
                    error.message
                })
        })
    }

    fn client() -> Lab {
        let lab = Lab::start();
        assert!(
            Command::new("sh")
                .arg("tests/support/login_home.sh")
                .arg(lab.directory.path())
                .status()
                .unwrap()
                .success()
        );
        std::fs::create_dir(lab.path(".ssh")).unwrap();
        keygen(&lab.path("other_key"));
        lab
    }

    #[test]
    fn auto_uses_the_agent_then_default_keys() {
        for (agent, default) in [
            (Some("client_key"), false),
            (None, true),
            (Some("other_key"), true),
        ] {
            let lab = client();
            if let Some(key) = agent {
                std::fs::copy(lab.path(key), lab.path("agent_key")).unwrap();
            }
            if default {
                std::fs::copy(lab.path("client_key"), lab.path(".ssh/id_ed25519")).unwrap();
            }
            assert_eq!(
                dial(&lab, true, lab.machine.port).as_deref(),
                Ok(BACKEND_ANSWER)
            );
            if agent.is_some() && default {
                let log = std::fs::read_to_string(&lab.machine.log).unwrap();
                assert!(log.contains("Failed publickey"));
            }
        }
    }

    #[test]
    fn auto_explains_refused_and_locked_keys_without_printing_diagnostics() {
        for key in [None, Some("other_key"), Some("client_key")] {
            let lab = client();
            let default = lab.path(".ssh/id_ed25519");
            if let Some(name) = key {
                std::fs::copy(lab.path(name), &default).unwrap();
                if name == "client_key" {
                    assert!(
                        Command::new("ssh-keygen")
                            .args(["-q", "-p", "-P", "", "-N", "locked", "-f"])
                            .arg(&default)
                            .output()
                            .unwrap()
                            .status
                            .success()
                    );
                }
            }
            let message = dial(&lab, true, lab.machine.port).unwrap_err();
            assert!(message.contains("default keys in ~/.ssh"), "{message}");
            assert!(message.contains("passphrase") && message.contains("ssh-add"));
            assert!(message.contains("Key file") && !message.contains("/tmp/"));
        }
    }

    #[test]
    fn max_auth_tries_is_a_login_refusal_before_the_working_default() {
        let mut lab = client();
        lab.machine = Machine::start(lab.directory.path(), "limited", "MaxAuthTries 1\n");
        std::fs::copy(lab.path("other_key"), lab.path("agent_key")).unwrap();
        std::fs::copy(lab.path("client_key"), lab.path(".ssh/id_ed25519")).unwrap();
        let message = dial(&lab, true, lab.machine.port).unwrap_err();
        assert!(
            std::fs::read_to_string(&lab.machine.log)
                .unwrap()
                .contains("maximum authentication attempts")
        );
        assert!(message.contains("Key file"), "{message}");
    }

    #[test]
    fn key_file_never_tries_a_working_default() {
        let lab = client();
        std::fs::copy(lab.path("client_key"), lab.path(".ssh/id_ed25519")).unwrap();
        let message = dial(&lab, false, lab.machine.port).unwrap_err();
        assert!(
            message.contains("Key file") && !message.contains("default keys"),
            "{message}"
        );
        assert!(lab.machine.logins().is_empty());
        assert!(
            std::fs::read_to_string(&lab.machine.log)
                .unwrap()
                .contains("Failed publickey")
        );
    }

    #[test]
    fn an_unreachable_server_is_still_a_connection_failure() {
        let lab = client();
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let message = dial(&lab, true, port).unwrap_err();
        assert_eq!(message, "the SSH backend connection ended unexpectedly");
    }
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

/// The real Hmux: the one `DURE_QA_HMUX_BIN` names, or the one the hmux
/// workspace built into this target folder (`cargo build -p hmux-cli --bin hmux`).
fn built_hmux() -> PathBuf {
    if let Some(hmux) = std::env::var_os("DURE_QA_HMUX_BIN") {
        return PathBuf::from(hmux);
    }
    let tests = std::env::current_exe().unwrap();
    let profile = tests.parent().and_then(Path::parent).unwrap();
    let hmux = profile.join("hmux");
    assert!(hmux.is_file(), "build hmux first: {}", hmux.display());
    hmux
}

/// Through the real `hmux ssh-route-stdio`, a profile whose Host sits behind
/// a jump host reaches its backend: `other_machine` is the jump host, trusted
/// in the person's own known_hosts, and the backend's machine is pinned by the
/// profile alone. Both log the client in, the jump host first. Where the jump
/// host stops the route, the error names it.
#[test]
#[ignore = "needs a built hmux: DURE_QA_HMUX_BIN, or one in the same target folder"]
fn a_profile_behind_a_jump_host_reaches_its_backend_through_hmux() {
    let lab = Lab::start();
    let home = lab.path("home");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    let jump_known_hosts = lab.path("jump_known_hosts");
    write_private(
        &jump_known_hosts,
        &format!("jump-trust {}\n", lab.other_machine.host_key),
    );
    write_private(
        &home.join(".ssh/config"),
        &format!(
            "Host jumpbox\n  HostName 127.0.0.1\n  Port {jump_port}\n  User {user}\n\
             \x20 IdentityFile {key}\n  IdentitiesOnly yes\n  HostKeyAlias jump-trust\n\
             \x20 UserKnownHostsFile {jump_known_hosts}\n\
             Host behind\n  HostName 127.0.0.1\n  Port {port}\n  ProxyJump jumpbox\n",
            jump_port = lab.other_machine.port,
            user = lab.user,
            key = lab.path("client_key").display(),
            jump_known_hosts = jump_known_hosts.display(),
            port = lab.machine.port,
        ),
    );
    // The route command reads the lab's config as the person's own.
    let hmux = lab.path("hmux-with-lab-home");
    write_fixture_executable(
        &hmux,
        format!(
            "#!/bin/sh\nHOME='{home}' exec '{hmux}' \"$@\"\n",
            home = home.display(),
            hmux = built_hmux().display(),
        ),
    );
    let key = lab.machine.host_key.clone();
    let root = lab.dure_home(&[Saved {
        id: "behind",
        host: "192.0.2.1",
        port: lab.machine.port,
        pinned_key: &key,
        alias: Some("behind"),
    }]);
    assert_eq!(
        lab.exchange_through(&root, "behind", Some(&hmux))
            .as_deref(),
        Ok(BACKEND_ANSWER)
    );
    assert_eq!(lab.backend.connections.load(Ordering::SeqCst), 1);
    for machine in [&lab.other_machine, &lab.machine] {
        let logins = machine.logins();
        assert!(
            logins.contains(&format!("Accepted publickey for {} ", lab.user)),
            "{logins}"
        );
    }

    // A jump host nobody trusts stops the route before it starts, and says so.
    std::fs::write(&jump_known_hosts, "").unwrap();
    assert_eq!(
        lab.exchange_through(&root, "behind", Some(&hmux)),
        Err("backend_transport_jump_host_untrusted".to_string())
    );
    let stopped_at = |failure: &str| {
        let stopped = lab.on_connection_through(&root, "behind", Some(&hmux), async |connection| {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            let error = connection.exchange(b"{}\n", deadline).await.unwrap_err();
            Ok((error.code, error.details.unwrap()["jumpHost"].clone()))
        });
        let (code, jump_host) = stopped.unwrap();
        assert_eq!(
            jump_host,
            json!({ "name": "jumpbox", "failure": failure }),
            "{code}"
        );
        code
    };
    assert_eq!(
        stopped_at("untrusted"),
        "backend_transport_jump_host_untrusted"
    );
    let write_jump_key = |key: &str| {
        std::fs::write(&jump_known_hosts, format!("jump-trust {key}\n")).unwrap();
    };
    write_jump_key(&lab.machine.host_key);
    assert_eq!(stopped_at("hostKey"), "backend_transport_ssh_route_failed");
    // The route gives up before the profile's own ssh does, and can say so.
    write_jump_key(&lab.other_machine.host_key);
    lab.other_machine.freeze();
    assert_eq!(stopped_at("timedOut"), "backend_transport_ssh_route_failed");
    assert_eq!(lab.backend.connections.load(Ordering::SeqCst), 1);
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
