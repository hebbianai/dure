//! One system-ssh process for a remote pairing mutation.
//!
//! OpenSSH remains the authentication and routing authority. In particular,
//! config aliases stay opaque rather than being flattened into a second,
//! incomplete implementation of ProxyJump/Match/IdentityFile semantics. Where
//! an alias leads is asked of OpenSSH too (`ssh -G`), before a key is installed
//! through it.

use super::inventory::{HostTarget, InventoryHost, SshInvocation};
use base64::Engine as _;
use hmux_client::online_pairing::pairing_time_remaining;
use hmux_ssh_transport::{
    ConnectCommand, HostKey, KnownHost, PrintedConfig, SavedAlias, SavedHost, ShownKey,
    SshEndpoint, host_key_algorithms_for, openssh_host_key_algorithms,
};
#[cfg(test)]
use std::ffi::OsStr;
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Overrides the ssh executable, for tests and operators with a wrapper.
const SSH_PROGRAM_ENV: &str = "HMUX_PAIRING_SSH";
const MAX_DEBUG_LOG_BYTES: u64 = 64 * 1024;
const MAX_STDOUT_BYTES: u64 = 256 * 1024;
const MAX_STDERR_BYTES: u64 = 64 * 1024;
const DEBUG_LOG_POLL: Duration = Duration::from_millis(10);

/// A SHA-256 host-key pin parsed once at the OpenSSH process boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HostKeyPin(String);

impl HostKeyPin {
    fn parse(value: &str) -> Result<Self, String> {
        let encoded = value
            .strip_prefix("SHA256:")
            .ok_or_else(|| format!("OpenSSH reported a non-SHA256 host-key pin: {value}"))?;
        let digest = base64::engine::general_purpose::STANDARD_NO_PAD
            .decode(encoded)
            .map_err(|error| format!("OpenSSH reported an invalid host-key pin: {error}"))?;
        if digest.len() != 32 {
            return Err(format!(
                "OpenSSH reported a {}-byte SHA-256 host-key pin",
                digest.len()
            ));
        }
        Ok(Self(value.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

pub(crate) struct SystemSsh {
    program: String,
    connect_timeout_seconds: u32,
}

/// How the key of the server a pairing command reaches is checked: the
/// known_hosts name and files OpenSSH uses for that command, and the options
/// that make `ssh` check the key where the SSH config would skip that, for
/// `localhost` or behind a `ProxyCommand` (the desktop's own list, which names
/// only options `ssh -G` reports turned on).
#[derive(Debug)]
pub(crate) struct KeyRoute {
    pub(crate) known_host: KnownHost,
    pub(crate) checks: Vec<&'static str>,
}

impl KeyRoute {
    fn of(host: &InventoryHost, printed: &PrintedConfig) -> Self {
        let connect = match &host.target {
            HostTarget::Remote(SshInvocation::ConfigAlias(alias)) => {
                ConnectCommand::to_alias(alias).as_user(&host.user)
            }
            HostTarget::Remote(SshInvocation::Explicit) | HostTarget::ThisLaptop => {
                let endpoint = SshEndpoint {
                    host: host.host.clone(),
                    port: host.port,
                };
                let connect =
                    ConnectCommand::to_address(&endpoint, &host.user).without_ssh_config();
                // The key file pairing's own command logs in with, so that a
                // command that must log in fully can.
                match host.key_path.as_deref().filter(|_| host.auth == "key") {
                    Some(key_path) => {
                        connect.with_identity_file(&expand_home(key_path).to_string_lossy())
                    }
                    None => connect,
                }
            }
        };
        Self {
            known_host: printed.known_host(connect),
            checks: printed.checks_again_with().to_vec(),
        }
    }
}

/// What lets `ssh` accept one key and no other, so that the connection proves
/// the server holds it: a known_hosts file holding only that key, filed under
/// `*` for whatever name `ssh` looks the server up by, no other file, no DNS
/// record, no command and no Kerberos exchange vouching for a server, and the
/// check made for `localhost` as for any server.
pub(crate) struct Proof {
    _known_hosts: tempfile::NamedTempFile,
    host_key_algorithms: String,
    options: Vec<String>,
}

impl Proof {
    fn new(route: &KeyRoute, key: &HostKey, host_key_algorithms: String) -> Result<Self, String> {
        let mut known_hosts = tempfile::NamedTempFile::new()
            .map_err(|error| format!("could not create a known_hosts file: {error}"))?;
        writeln!(known_hosts, "* {} {}", key.key_type, key.blob)
            .and_then(|()| known_hosts.flush())
            .map_err(|error| format!("could not write a known_hosts file: {error}"))?;
        let mut options = vec![
            format!("UserKnownHostsFile=\"{}\"", option_path(known_hosts.path())),
            format!("GlobalKnownHostsFile={NO_FILE}"),
            "VerifyHostKeyDNS=no".to_owned(),
            "CheckHostIP=no".to_owned(),
            "NoHostAuthenticationForLocalhost=no".to_owned(),
        ];
        if route.known_host.known_hosts_command {
            options.push("KnownHostsCommand=none".to_owned());
        }
        options.extend(route.checks.iter().map(|option| (*option).to_owned()));
        Ok(Self {
            _known_hosts: known_hosts,
            host_key_algorithms,
            options,
        })
    }
}

/// `path` as an OpenSSH option value reads it, in double quotes: OpenSSH reads
/// a backslash there as an escape, so a Windows path is given with slashes,
/// and expands `%` tokens, so a `%` is doubled.
fn option_path(path: &Path) -> String {
    let path = path.display().to_string().replace('%', "%%");
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path
    }
}

/// A file name OpenSSH reads as no file.
const NO_FILE: &str = if cfg!(windows) { "none" } else { "/dev/null" };

/// The keys a connection may be proved with, one per attempt, the route they
/// are known for, and which key types it asks the server for.
#[derive(Clone, Copy)]
pub(crate) struct Candidates<'a> {
    pub(crate) route: &'a KeyRoute,
    pub(crate) keys: &'a [HostKey],
    pub(crate) asking: Asking,
}

/// Which host keys a connection asks the server for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Asking {
    /// Every type, in the order the phone asks: the key the server proves is
    /// the one it will show the phone.
    AsThePhone,
    /// Only the type of the key tried.
    ForTheKeyTried,
}

/// Why a pairing command did not run.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) message: String,
    /// How `ssh` refused the server's key, where it did.
    pub(crate) refused: Option<Refused>,
    /// The key the server showed, as `ssh` wrote it, for what to say about a
    /// refused one.
    pub(crate) shown: ShownKey,
}

/// How `ssh` refused a server's key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refused {
    /// The server showed a key other than the ones tried.
    OtherKey,
    /// The server has no key of a type asked for.
    NoKeyType,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            refused: None,
            shown: ShownKey::default(),
        }
    }
}

impl From<Failure> for String {
    fn from(failure: Failure) -> Self {
        failure.message
    }
}

/// How waiting for the remote command ended without it.
enum Waited {
    /// `ssh` exited first: the server could not be reached, or `refused` the
    /// key it showed.
    Ended {
        message: String,
        refused: Option<Refused>,
        shown: ShownKey,
    },
    Failed(String),
}

impl SystemSsh {
    pub(crate) fn from_environment(connect_timeout_seconds: u32) -> Self {
        Self {
            program: std::env::var(SSH_PROGRAM_ENV).unwrap_or_else(|_| "ssh".into()),
            connect_timeout_seconds,
        }
    }

    /// Runs a mutation on the server a route reaches once `ssh` itself has
    /// proved that server holds one of the `candidates`, tried in their order.
    ///
    /// Each attempt lets `ssh` accept that one key and no other ([`Proof`]).
    /// The key whose attempt reaches the remote command is the pin `authorize`
    /// is given. Only an attempt whose key `ssh` refused tries the next one;
    /// any other failure is the answer.
    ///
    /// Input is withheld until OpenSSH has authenticated and sent the remote
    /// command, then `authorize` runs while that process is blocked on stdin.
    /// A rejected or unrecordable identity terminates this exact child without
    /// mutating authorized_keys.
    pub(crate) fn run_authenticated<F>(
        &self,
        host: &InventoryHost,
        remote_arguments: &[&str],
        input: &str,
        deadline: Option<Instant>,
        candidates: Candidates<'_>,
        authorize: F,
    ) -> Result<String, Failure>
    where
        F: FnOnce(&HostKeyPin) -> Result<(), String>,
    {
        let deadline = self.bounded(deadline);
        let Candidates {
            route,
            keys,
            asking,
        } = candidates;
        let mut other_key = None;
        for key in keys {
            pairing_time_remaining(deadline).map_err(str::to_owned)?;
            let pin = HostKeyPin::parse(&key.fingerprint)?;
            let algorithms = match asking {
                Asking::AsThePhone => openssh_host_key_algorithms(),
                Asking::ForTheKeyTried => host_key_algorithms_for(&key.key_type).join(","),
            };
            if algorithms.is_empty() {
                return Err(format!(
                    "pairing does not ask a server for {} host keys",
                    key.key_type
                )
                .into());
            }
            let proof = Proof::new(route, key, algorithms)?;
            let debug_log = tempfile::NamedTempFile::new().map_err(|error| {
                format!("could not create the private OpenSSH debug log: {error}")
            })?;
            let mut child =
                self.spawn(host, remote_arguments, Some(debug_log.path()), Some(&proof))?;
            match self.wait_for_command(&mut child, debug_log.path(), host, deadline) {
                Ok(()) => {}
                Err(Waited::Ended {
                    message,
                    refused: Some(Refused::OtherKey),
                    shown,
                }) => {
                    other_key = Some(Failure {
                        message,
                        refused: Some(Refused::OtherKey),
                        shown,
                    });
                    continue;
                }
                Err(Waited::Ended {
                    message,
                    refused,
                    shown,
                }) => {
                    return Err(Failure {
                        message,
                        refused,
                        shown,
                    });
                }
                Err(Waited::Failed(error)) => {
                    terminate(&mut child);
                    return Err(error.into());
                }
            }
            if let Err(error) = authorize(&pin) {
                terminate(&mut child);
                return Err(error.into());
            }
            return Ok(self.send_and_finish(child, host, input, deadline)?);
        }
        Err(other_key
            .unwrap_or_else(|| format!("there is no key to check {} with", host.name).into()))
    }

    /// Where OpenSSH looks up the key of the server pairing's command
    /// reaches: the name and the known_hosts files `ssh -G` names for that
    /// command ([`KnownHost`]). A Host with explicit coordinates is dialled as
    /// saved, without the SSH config (`-F none`).
    ///
    /// A Host reached through an SSH config alias is refused when the alias no
    /// longer leads where the Host was saved. The phone is given the saved
    /// address, so a key installed through the alias must land on the machine
    /// there and nowhere else.
    ///
    /// OpenSSH is asked about the very command [`Self::run_authenticated`]
    /// then runs (`ssh -G` with the same arguments, `-l` included), so `Match`
    /// blocks resolve as they will for it. The answer is compared as the
    /// desktop compares its own connections: account, address, port and the
    /// known_hosts name of the machine there ([`PrintedConfig::is_where_saved`]).
    /// A Host saved without a name is checked under its address's name, as
    /// the desktop checks it.
    pub(crate) fn require_saved_destination(
        &self,
        host: &InventoryHost,
        remote_arguments: &[&str],
        deadline: Option<Instant>,
    ) -> Result<KeyRoute, String> {
        let deadline = self.bounded(deadline);
        let HostTarget::Remote(SshInvocation::ConfigAlias(alias)) = &host.target else {
            let printed = self.print_config(host, remote_arguments, &[], deadline)?;
            return Ok(KeyRoute::of(host, &printed));
        };
        let endpoint = SshEndpoint {
            host: host.host.clone(),
            port: host.port,
        };
        let mut printed = self.print_config(host, remote_arguments, &[], deadline)?;
        if printed.canonicalizes() {
            let options = ["-o", "CanonicalizeHostname=no"];
            printed = printed.configured_as(self.print_config(
                host,
                remote_arguments,
                &options,
                deadline,
            )?);
        }
        let saved = SavedHost {
            endpoint: &endpoint,
            user: &host.user,
            // The registry carries no route digest: pairing compares the name.
            reached: SavedAlias {
                known_as: host.known_hosts_name.as_deref(),
                route_digest: None,
            },
            // Pairing logs in with `BatchMode`, never with a password.
            sends_password: false,
        };
        let route = KeyRoute::of(host, &printed);
        if printed.is_where_saved(saved) {
            return Ok(route);
        }
        // OpenSSH writes an address literal in its standard form
        // (`2001:db8::5`, `127.0.0.1`), and a Host imported before the app
        // saved what `ssh -G` prints keeps the form its config gave. Without
        // that answer the Host is refused as it was saved.
        let written = self
            .saved_as_openssh_writes_it(host, remote_arguments, deadline)
            .ok()
            .map(|written| SshEndpoint {
                host: written.host_name().to_owned(),
                port: host.port,
            })
            .filter(|written| written.host != endpoint.host);
        let as_written = written
            .as_ref()
            .map(|endpoint| SavedHost { endpoint, ..saved });
        if as_written.is_some_and(|as_written| printed.is_where_saved(as_written)) {
            return Ok(route);
        }
        Err(refusal(alias, &printed, saved, as_written))
    }

    /// [`KeyRoute`] for `host`'s command, from `ssh -G` with the same
    /// arguments, wherever its SSH config alias leads now.
    pub(crate) fn key_route(
        &self,
        host: &InventoryHost,
        remote_arguments: &[&str],
        deadline: Option<Instant>,
    ) -> Result<KeyRoute, String> {
        let printed = self.print_config(host, remote_arguments, &[], self.bounded(deadline))?;
        Ok(KeyRoute::of(host, &printed))
    }

    /// What `ssh -G` prints for the saved coordinates dialled directly, as
    /// pairing dials a Host entered by hand.
    fn saved_as_openssh_writes_it(
        &self,
        host: &InventoryHost,
        remote_arguments: &[&str],
        deadline: Instant,
    ) -> Result<PrintedConfig, String> {
        let explicit = InventoryHost {
            target: HostTarget::Remote(SshInvocation::Explicit),
            ..host.clone()
        };
        self.print_config(&explicit, remote_arguments, &[], deadline)
    }

    /// What `ssh -G` prints for the pairing command with `options` added.
    fn print_config(
        &self,
        host: &InventoryHost,
        remote_arguments: &[&str],
        options: &[&str],
        deadline: Instant,
    ) -> Result<PrintedConfig, String> {
        pairing_time_remaining(deadline).map_err(str::to_owned)?;
        let invocation = self.command(host, remote_arguments, None, None)?;
        let mut child = Command::new(invocation.get_program())
            .arg("-G")
            .args(options)
            .args(invocation.get_args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("could not run {}: {error}", self.program))?;
        let readers = match OutputReaders::start(&mut child) {
            Ok(readers) => readers,
            Err(error) => {
                terminate(&mut child);
                return Err(error);
            }
        };
        let status = match wait_until(&mut child, deadline) {
            Ok(status) => status,
            Err(error) => {
                let _ = readers.finish(deadline);
                return Err(format!(
                    "OpenSSH could not say where it would connect for {}: {error}",
                    host.name
                ));
            }
        };
        let output = readers.finish(deadline)?;
        if !status.success() {
            return Err(format!(
                "OpenSSH could not say where it would connect for {} ({status}): {}",
                host.name,
                first_line(&output.stderr)
            ));
        }
        PrintedConfig::parse(&output.stdout)
            .map_err(|error| format!("OpenSSH's answer for {} was unusable: {error}", host.name))
    }

    fn spawn(
        &self,
        host: &InventoryHost,
        remote_arguments: &[&str],
        debug_log: Option<&Path>,
        proof: Option<&Proof>,
    ) -> Result<Child, String> {
        let mut command = self.command(host, remote_arguments, debug_log, proof)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("could not run {}: {error}", self.program))
    }

    fn command(
        &self,
        host: &InventoryHost,
        remote_arguments: &[&str],
        debug_log: Option<&Path>,
        proof: Option<&Proof>,
    ) -> Result<Command, String> {
        let invocation = match &host.target {
            HostTarget::Remote(invocation) => invocation,
            HostTarget::ThisLaptop => {
                return Err("system ssh cannot target this laptop's in-process row".into());
            }
        };
        let mut command = Command::new(&self.program);
        if matches!(invocation, SshInvocation::Explicit) {
            // Explicit inventory coordinates are the complete route. Reading
            // Host/Match rules here could silently add ProxyJump, HostName or
            // HostKeyAlias and mutate a different endpoint.
            command.arg("-F").arg("none");
        }
        command
            // Pairing has no terminal for prompts. Unknown or changed host
            // identities fail before mutation instead of silently becoming
            // trust-on-first-use.
            .arg("-o")
            .arg("BatchMode=yes")
            .arg("-o")
            .arg("StrictHostKeyChecking=yes")
            .arg("-o")
            .arg(format!("ConnectTimeout={}", self.connect_timeout_seconds))
            .arg("-o")
            .arg("ConnectionAttempts=1")
            // A multiplexed master would skip the handshake whose key we need.
            .arg("-o")
            .arg("ControlMaster=no")
            .arg("-o")
            .arg("ControlPath=none")
            // Pairing must not mutate trust files or execute config side effects.
            .arg("-o")
            .arg("UpdateHostKeys=no")
            .arg("-o")
            .arg("ClearAllForwardings=yes")
            .arg("-o")
            .arg("PermitLocalCommand=no")
            .arg("-o")
            .arg("RequestTTY=no")
            .arg("-o")
            .arg("FingerprintHash=sha256")
            .arg("-o")
            .arg(format!(
                "HostKeyAlgorithms={}",
                proof.map_or_else(openssh_host_key_algorithms, |proof| proof
                    .host_key_algorithms
                    .clone())
            ))
            // SSH config owns routing and authentication, not the byte
            // protocol this command must run after authentication.
            .arg("-o")
            .arg("SessionType=default")
            .arg("-o")
            .arg("StdinNull=no")
            .arg("-o")
            .arg("ForkAfterAuthentication=no")
            // A config-level RemoteCommand cannot coexist with a command after
            // the destination. Supplying our command as the command-line
            // option makes this pairing protocol the first and only value.
            .arg("-o")
            .arg(format!(
                "RemoteCommand={}",
                remote_command(remote_arguments)
            ));
        for option in proof.iter().flat_map(|proof| &proof.options) {
            command.arg("-o").arg(option);
        }
        if let Some(path) = debug_log {
            command.arg("-v").arg("-E").arg(path);
        }
        match invocation {
            SshInvocation::Explicit => {
                command.arg("-p").arg(host.port.to_string());
                if host.auth == "key" {
                    if let Some(key_path) = &host.key_path {
                        command
                            .arg("-o")
                            .arg("IdentitiesOnly=yes")
                            .arg("-i")
                            .arg(expand_home(key_path));
                    }
                }
            }
            SshInvocation::ConfigAlias(_) => {
                // Routing and authentication stay config-owned, while the
                // account whose authorized_keys is mutated is pairing state.
                command.arg("-l").arg(&host.user);
            }
        }
        command.arg("--");
        match invocation {
            SshInvocation::Explicit => {
                command.arg(format!("{}@{}", host.user, host.host));
            }
            SshInvocation::ConfigAlias(alias) => {
                command.arg(alias);
            }
        }
        Ok(command)
    }

    /// Waits until `ssh` has authenticated and sent the remote command, as
    /// the line it writes then says.
    fn wait_for_command(
        &self,
        child: &mut Child,
        debug_log: &Path,
        host: &InventoryHost,
        deadline: Instant,
    ) -> Result<(), Waited> {
        loop {
            pairing_time_remaining(deadline).map_err(|error| Waited::Failed(error.to_owned()))?;
            let log = read_bounded_debug_log(debug_log).map_err(Waited::Failed)?;
            if command_sent(&log) {
                return Ok(());
            }
            let ended = child.try_wait().map_err(|error| {
                Waited::Failed(format!("could not observe ssh to {}: {error}", host.host))
            })?;
            if let Some(status) = ended {
                // What ssh wrote just before it exited.
                let log = read_bounded_debug_log(debug_log).map_err(Waited::Failed)?;
                return Err(Waited::Ended {
                    message: format!(
                        "ssh to {} ended ({status}) before it ran the remote command: {}",
                        host.host,
                        last_line(&log)
                    ),
                    refused: refused_by(&log),
                    shown: shown_key(&log),
                });
            }
            thread::sleep(DEBUG_LOG_POLL);
        }
    }

    fn send_and_finish(
        &self,
        mut child: Child,
        host: &InventoryHost,
        input: &str,
        deadline: Instant,
    ) -> Result<String, String> {
        if let Err(error) = pairing_time_remaining(deadline) {
            terminate(&mut child);
            return Err(error.to_owned());
        }
        let readers = match OutputReaders::start(&mut child) {
            Ok(readers) => readers,
            Err(error) => {
                terminate(&mut child);
                return Err(error);
            }
        };
        let write_result = child
            .stdin
            .take()
            .ok_or_else(|| "ssh stdin was not available".to_string())
            .and_then(|mut stdin| {
                stdin.write_all(input.as_bytes()).map_err(|error| {
                    format!("could not send the request to {}: {error}", host.host)
                })
            });
        if let Err(error) = write_result {
            terminate(&mut child);
            let _ = readers.finish(deadline);
            return Err(error);
        }
        let status = match wait_until(&mut child, deadline) {
            Ok(status) => status,
            Err(error) => {
                terminate(&mut child);
                let _ = readers.finish(deadline);
                return Err(format!("ssh to {} failed: {error}", host.host));
            }
        };
        let output = readers.finish(deadline)?;
        if !status.success() {
            return Err(format!(
                "ssh to {}@{}:{} failed ({}): {}",
                host.user,
                host.host,
                host.port,
                status,
                first_line(&output.stderr)
            ));
        }
        Ok(output.stdout)
    }

    /// The caller's deadline, if any, within this process's own bound.
    fn bounded(&self, deadline: Option<Instant>) -> Instant {
        // ProxyJump may consume one connection timeout per hop. This is one
        // whole-process bound shared by connect, authentication, and command.
        let operation_deadline = Instant::now()
            + Duration::from_secs(u64::from(self.connect_timeout_seconds).saturating_mul(3) + 5);
        deadline.map_or(operation_deadline, |deadline| {
            deadline.min(operation_deadline)
        })
    }
}

/// How `ssh` refused the server's key, as the line it writes then says.
fn refused_by(log: &str) -> Option<Refused> {
    log.lines().find_map(|line| {
        if line == "Host key verification failed." {
            Some(Refused::OtherKey)
        } else if line.starts_with("Unable to negotiate with ")
            && line.contains(": no matching host key type found.")
        {
            Some(Refused::NoKeyType)
        } else {
            None
        }
    })
}

/// The last key the server showed, from the line `ssh` writes: its type and its
/// fingerprint. `ssh` names the list of revoked keys that a refused one is in.
fn shown_key(log: &str) -> ShownKey {
    let mut words = log
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("debug1: Server host key: "))
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned);
    ShownKey {
        key_type: words.next(),
        fingerprint: words.next(),
        key: None,
        revoked: log
            .lines()
            .any(|line| line.starts_with("Host key ") && line.contains(" revoked by file ")),
    }
}

/// Whether `ssh` has sent the remote command. It writes that line itself; a
/// line still being written does not count.
fn command_sent(log: &str) -> bool {
    let complete = log.rfind('\n').map_or("", |end| &log[..=end]);
    complete
        .lines()
        .any(|line| line.starts_with("debug1: Sending command: "))
}

fn remote_command(arguments: &[&str]) -> String {
    // RemoteCommand expands OpenSSH percent tokens; the ordinary command argv
    // path did not. Doubling keeps a user-supplied command byte-equivalent.
    arguments.join(" ").replace('%', "%%")
}

struct CapturedOutput {
    stdout: String,
    stderr: String,
}

struct OutputReaders {
    stdout: JoinHandle<io::Result<BoundedOutput>>,
    stderr: JoinHandle<io::Result<BoundedOutput>>,
}

impl OutputReaders {
    fn start(child: &mut Child) -> Result<Self, String> {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ssh stdout was not available".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "ssh stderr was not available".to_string())?;
        Ok(Self {
            stdout: thread::spawn(move || read_bounded(stdout, MAX_STDOUT_BYTES)),
            stderr: thread::spawn(move || read_bounded(stderr, MAX_STDERR_BYTES)),
        })
    }

    fn finish(self, deadline: Instant) -> Result<CapturedOutput, String> {
        while !self.stdout.is_finished() || !self.stderr.is_finished() {
            if Instant::now() >= deadline {
                return Err("ssh output pipes remained open after the pairing deadline".into());
            }
            thread::sleep(DEBUG_LOG_POLL);
        }
        let stdout = join_output(self.stdout, "stdout")?;
        let stderr = join_output(self.stderr, "stderr")?;
        Ok(CapturedOutput { stdout, stderr })
    }
}

struct BoundedOutput {
    bytes: Vec<u8>,
    exceeded_limit: bool,
}

fn read_bounded(mut reader: impl Read, limit: u64) -> io::Result<BoundedOutput> {
    let mut bytes = Vec::new();
    (&mut reader).take(limit + 1).read_to_end(&mut bytes)?;
    let exceeded_limit = bytes.len() as u64 > limit;
    bytes.truncate(limit as usize);
    if exceeded_limit {
        io::copy(&mut reader, &mut io::sink())?;
    }
    Ok(BoundedOutput {
        bytes,
        exceeded_limit,
    })
}

fn join_output(
    reader: JoinHandle<io::Result<BoundedOutput>>,
    stream: &str,
) -> Result<String, String> {
    let output = reader
        .join()
        .map_err(|_| format!("ssh {stream} reader panicked"))?
        .map_err(|error| format!("could not read ssh {stream}: {error}"))?;
    if output.exceeded_limit {
        return Err(format!("ssh {stream} exceeded the pairing output limit"));
    }
    Ok(String::from_utf8_lossy(&output.bytes).into_owned())
}

/// Why a Host whose SSH config alias leads elsewhere is not paired, and what
/// lets it pair. `as_written` is `saved` with its address as OpenSSH writes it.
fn refusal(
    alias: &str,
    printed: &PrintedConfig,
    saved: SavedHost<'_>,
    as_written: Option<SavedHost<'_>>,
) -> String {
    const NOTHING_INSTALLED: &str =
        "Nothing was installed, because the phone is given the saved address";
    if let Err(lost) = printed.require_defined(alias, &saved.endpoint.host) {
        return format!("{lost}. {NOTHING_INSTALLED}");
    }
    let at_saved_address = printed.is_at_saved_address(saved)
        || as_written.is_some_and(|as_written| printed.is_at_saved_address(as_written));
    if saved.reached.known_as.is_none() && at_saved_address {
        // Only the name differs from the one a Host saved without a name is
        // checked under. Editing such a Host records none; importing the alias
        // again makes it follow the alias, with the name.
        return format!(
            "OpenSSH knows the machine \u{201c}{alias}\u{201d} leads to as {}, and this Host \
             was saved before Dure recorded that name. {NOTHING_INSTALLED}. Import \
             \u{201c}{alias}\u{201d} again from ~/.ssh/config to record it, then pair again",
            printed.known_as()
        );
    }
    // The desktop keeps the saved address where the alias leads to another
    // address of the same machine, and then saving changes nothing.
    format!(
        "{}. If the Host still shows the saved address after that, pairing needs the alias \
         to lead there again. {NOTHING_INSTALLED}",
        printed.moved(alias, saved)
    )
}

fn wait_until(child: &mut Child, deadline: Instant) -> Result<ExitStatus, String> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) => {
                terminate(child);
                return Err(format!("could not observe the child process: {error}"));
            }
        }
        if Instant::now() >= deadline {
            terminate(child);
            return Err("the whole-process pairing deadline elapsed".into());
        }
        thread::sleep(DEBUG_LOG_POLL);
    }
}

fn read_bounded_debug_log(path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|error| format!("could not read the OpenSSH debug log: {error}"))?
        .take(MAX_DEBUG_LOG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("could not read the OpenSSH debug log: {error}"))?;
    if bytes.len() as u64 > MAX_DEBUG_LOG_BYTES {
        return Err("OpenSSH debug output exceeded the pairing limit".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn terminate(child: &mut Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn first_line(text: &str) -> String {
    text.trim().lines().next().unwrap_or("").trim().to_owned()
}

fn last_line(text: &str) -> String {
    text.trim()
        .lines()
        .next_back()
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(invocation: SshInvocation) -> InventoryHost {
        InventoryHost {
            id: "a".into(),
            name: "build box".into(),
            host: "decoy.example".into(),
            port: 2222,
            user: "decoy-user".into(),
            auth: "key".into(),
            key_path: Some("/decoy/key".into()),
            known_hosts_name: None,
            target: HostTarget::Remote(invocation),
        }
    }

    fn args(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(OsStr::to_string_lossy)
            .map(|argument| argument.into_owned())
            .collect()
    }

    #[test]
    fn a_config_alias_is_the_only_destination_authority() {
        let ssh = SystemSsh {
            program: "ssh".into(),
            connect_timeout_seconds: 10,
        };
        let args = args(
            &ssh.command(
                &remote(SshInvocation::ConfigAlias("build-via-bastion".into())),
                &["hmux", "pair", "apply-authorized-key"],
                None,
                None,
            )
            .unwrap(),
        );

        assert!(
            args.windows(2)
                .any(|pair| pair == ["--", "build-via-bastion"])
        );
        assert!(!args.iter().any(|argument| argument == "decoy.example"));
        assert!(!args.iter().any(|argument| argument == "/decoy/key"));
        assert!(!args.iter().any(|argument| argument == "-p"));
        assert!(!args.iter().any(|argument| argument == "-F"));
        assert!(args.windows(2).any(|pair| pair == ["-l", "decoy-user"]));
        assert_eq!(args.last().map(String::as_str), Some("build-via-bastion"));
        assert!(
            args.iter()
                .any(|argument| { argument == "RemoteCommand=hmux pair apply-authorized-key" })
        );
    }

    #[test]
    fn an_explicit_host_keeps_its_coordinates_and_key() {
        let ssh = SystemSsh {
            program: "ssh".into(),
            connect_timeout_seconds: 10,
        };
        let args = args(
            &ssh.command(
                &remote(SshInvocation::Explicit),
                &["hmux", "pair", "apply-authorized-key"],
                None,
                None,
            )
            .unwrap(),
        );

        assert!(args.windows(2).any(|pair| pair == ["-p", "2222"]));
        assert!(args.windows(2).any(|pair| pair == ["-F", "none"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-o", "IdentitiesOnly=yes"])
        );
        assert!(args.windows(2).any(|pair| pair == ["-i", "/decoy/key"]));
        assert!(args.iter().any(|argument| {
            argument == &format!("HostKeyAlgorithms={}", openssh_host_key_algorithms())
        }));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--", "decoy-user@decoy.example"])
        );
    }

    #[test]
    fn the_remote_command_is_sent_once_ssh_writes_that_line_itself() {
        assert!(command_sent(
            "debug1: Server host key: ssh-ed25519 SHA256:x\n\
             debug1: Sending command: hmux pair apply-authorized-key\n"
        ));
        assert!(!command_sent(
            "debug1: a message that quotes \"debug1: Sending command: x\"\n"
        ));
        // A line still being written does not count.
        assert!(!command_sent("debug1: Sending command: hmux pair"));
    }

    #[test]
    fn remote_command_escapes_openssh_percent_tokens() {
        assert_eq!(
            remote_command(&["/tmp/100%/hmux", "pair"]),
            "/tmp/100%%/hmux pair"
        );
    }

    #[test]
    fn the_process_deadline_stops_the_exact_owned_child() {
        let mut child = Command::new("sh").args(["-c", "sleep 60"]).spawn().unwrap();
        let error = wait_until(&mut child, Instant::now() + Duration::from_millis(50)).unwrap_err();
        assert!(error.contains("deadline"), "{error}");
        assert!(
            child.try_wait().unwrap().is_some(),
            "the timed-out child must already be reaped"
        );
    }
}

#[cfg(all(test, unix))]
mod deadline_tests;
#[cfg(all(test, unix))]
mod destination_tests;
#[cfg(all(test, unix))]
mod fixture;
#[cfg(all(test, unix))]
mod proof_tests;
