//! Establishing the SSH session and the exec channel, with russh.
//!
//! russh rather than libssh2 for two reasons that are both about where this
//! code has to run. libssh2 is a C library that brings OpenSSL, and a phone
//! build cannot carry that. And it takes a
//! session-wide lock on every read and write, so one blocking read starves
//! every other channel on the same session; a client that attaches to several
//! sessions at once would serialize on it.
//!
//! russh is not the pure-Rust story it is sometimes described as: it refuses to
//! build without `ring` or `aws-lc-rs`, both of which compile native code. What
//! it does have is a build that works with an ordinary cross toolchain, which
//! is verified against `aarch64-apple-ios` and `aarch64-linux-android`.

use crate::channel::{ChannelEvent, ExecChannelReader, ExecChannelWriter};
use crate::dialer::{OpenDeadline, OpenFailure};
use crate::error::SshTransportError;
use crate::route::{
    Destination, HostKey, OpenSsh, ProxyStream, RejectedKey, SavedHost, ShownKey, SshRoute, name_of,
};
use crate::sign_in::{SignedIn, sign_in};
pub use hmux_client::gateway_invocation::GatewayLogin;
use russh::client::{Handle, Msg};
use russh::keys::{Algorithm, HashAlg, PrivateKey, PublicKeyOrCertificate, decode_secret_key};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf, kex};
use std::borrow::Cow;
use std::cell::Cell;
use std::fmt;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncWrite, AsyncWriteExt};

/// The host-key preference a phone asks with, shared with the system OpenSSH
/// operations that mint its pins. A computer's asks the same but for the last
/// ([`host_key_algorithms`]).
const HOST_KEY_ALGORITHMS: &[Algorithm] = &[
    Algorithm::Ed25519,
    Algorithm::Ecdsa {
        curve: russh::keys::ssh_key::EcdsaCurve::NistP256,
    },
    Algorithm::Ecdsa {
        curve: russh::keys::ssh_key::EcdsaCurve::NistP384,
    },
    Algorithm::Ecdsa {
        curve: russh::keys::ssh_key::EcdsaCurve::NistP521,
    },
    #[cfg(feature = "rsa")]
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha512),
    },
    #[cfg(feature = "rsa")]
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha256),
    },
    #[cfg(feature = "rsa")]
    Algorithm::Rsa { hash: None },
];

/// OpenSSH projection of [`HOST_KEY_ALGORITHMS`].
#[must_use]
pub fn openssh_host_key_algorithms() -> String {
    HOST_KEY_ALGORITHMS
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<_>>()
        .join(",")
}

/// Moves the algorithms that prove a key of a `known` type to the front, each
/// group in the order it had. A server with several host keys shows the one it
/// is asked for first, so without this one that is known only by its RSA key
/// would show another and look like a stranger. OpenSSH orders its own list
/// the same way.
fn ask_for_known_types_first<T: AsRef<str>>(algorithms: &mut [T], known: &[String]) {
    algorithms.sort_by_key(|algorithm| {
        let key_type = key_type_of(algorithm.as_ref());
        !known.iter().any(|known| known == key_type)
    });
}

/// The type of the keys a host key algorithm proves.
#[must_use]
pub fn key_type_of(algorithm: &str) -> &str {
    match algorithm {
        "rsa-sha2-512" | "rsa-sha2-256" => "ssh-rsa",
        other => other,
    }
}

/// The algorithms of the client's list that prove a key of `key_type`, in
/// their order; none for a type it does not ask for.
#[must_use]
pub fn host_key_algorithms_for(key_type: &str) -> Vec<&'static str> {
    HOST_KEY_ALGORITHMS
        .iter()
        .map(AsRef::as_ref)
        .filter(|algorithm| key_type_of(algorithm) == key_type)
        .collect()
}

/// Where keys of `key_type` come in the order the client asks for host keys,
/// with no type known first, as a phone asks; `None` for a type it does not
/// ask for.
#[must_use]
pub fn host_key_type_rank(key_type: &str) -> Option<usize> {
    HOST_KEY_ALGORITHMS
        .iter()
        .position(|algorithm| key_type_of(algorithm.as_ref()) == key_type)
}

/// The host key algorithms a connection asks for, those of `known_types`
/// first. Only a phone still takes an RSA key's proof signed with SHA-1; the
/// same key proves itself with SHA-2 to a computer.
#[must_use]
pub fn host_key_algorithms(known_types: &[String]) -> Vec<&'static str> {
    let sha1 = cfg!(any(target_os = "ios", target_os = "android"));
    let mut algorithms = HOST_KEY_ALGORITHMS
        .iter()
        .filter(|algorithm| sha1 || !matches!(algorithm, Algorithm::Rsa { hash: None }))
        .map(AsRef::as_ref)
        .collect::<Vec<_>>();
    ask_for_known_types_first(&mut algorithms, known_types);
    algorithms
}

/// russh's key exchanges, and the NIST curves it knows and leaves off: some
/// servers offer nothing newer.
fn key_exchanges() -> Vec<kex::Name> {
    let mut exchanges = russh::Preferred::DEFAULT.kex.into_owned();
    let before_finite_field = exchanges
        .iter()
        .position(|name| *name == kex::DH_GEX_SHA256)
        .unwrap_or(0);
    exchanges.splice(
        before_finite_field..before_finite_field,
        [
            kex::ECDH_SHA2_NISTP256,
            kex::ECDH_SHA2_NISTP384,
            kex::ECDH_SHA2_NISTP521,
        ],
    );
    exchanges
}

/// How often a quiet connection is asked whether it is still there, unless its
/// config says otherwise. It ends when the question after the third without an
/// answer is due.
pub(crate) const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);

/// A client that asks for host keys proven with `algorithms`, in their order.
pub(crate) fn client_config(
    algorithms: &[&str],
    keepalive_interval: Duration,
) -> Arc<russh::client::Config> {
    let asked = algorithms.iter().filter_map(|name| name.parse().ok());
    Arc::new(russh::client::Config {
        // A phone's connection dies quietly. Without keepalives a session that
        // has already gone away stays open until a write eventually fails.
        keepalive_interval: Some(keepalive_interval),
        keepalive_max: 3,
        preferred: russh::Preferred {
            kex: Cow::Owned(key_exchanges()),
            key: Cow::Owned(asked.collect()),
            ..russh::Preferred::default()
        },
        ..russh::client::Config::default()
    })
}

/// Where the session lives.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SshEndpoint {
    pub host: String,
    pub port: u16,
}

/// How to prove who we are to sshd.
///
/// No `Debug` derive: the whole point of this type is that it holds key
/// material, and a struct that logs itself is how key material escapes.
#[derive(Clone)]
pub enum SshAuthentication {
    /// An OpenSSH-format private key, as text.
    PrivateKey {
        openssh_pem: String,
        passphrase: Option<String>,
    },
    /// As the person's own `ssh` signs in: with nothing, which some servers
    /// take, then with each key of their SSH agent where `agent` allows it,
    /// then with `keys`, OpenSSH-format private keys as text. A key that needs
    /// a passphrase is passed over.
    Automatic {
        agent: bool,
        keys: Vec<String>,
    },
    Password(String),
}

/// Which credential a connection authenticates with, without its secret: the
/// public key's fingerprint for a private key, the method otherwise.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum CredentialIdentity {
    PublicKey(String),
    /// A key this transport cannot read, and so never signs in with.
    UnreadableKey,
    /// Whether the agent may sign is part of it, so a connection that must not
    /// use the agent never shares one that may have.
    Automatic {
        agent: bool,
        keys: Vec<CredentialIdentity>,
    },
    Password,
}

/// Which key an OpenSSH-format private key is. Its public half is in the
/// clear, so even an encrypted one is read without its passphrase; a key in
/// another format is decoded for it.
fn key_identity(openssh_pem: &str, passphrase: Option<&str>) -> CredentialIdentity {
    PrivateKey::from_openssh(openssh_pem)
        .map(|key| key.public_key().clone())
        .or_else(|_| decode_secret_key(openssh_pem, passphrase).map(|key| key.public_key().clone()))
        .map_or(CredentialIdentity::UnreadableKey, |key| {
            CredentialIdentity::PublicKey(key.fingerprint(HashAlg::Sha256).to_string())
        })
}

impl SshAuthentication {
    /// The same login, the person's SSH agent left out.
    #[must_use]
    pub(crate) fn without_agent(mut self) -> Self {
        if let Self::Automatic { agent, .. } = &mut self {
            *agent = false;
        }
        self
    }

    /// Whether any configured key is locked without a passphrase. Automatic
    /// login may still succeed with a different key.
    #[must_use]
    pub fn needs_passphrase(&self) -> bool {
        fn locked(pem: &str) -> bool {
            pem.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----")
                || pem.contains("Proc-Type: 4,ENCRYPTED")
                || PrivateKey::from_openssh(pem).is_ok_and(|key| key.is_encrypted())
        }
        match self {
            Self::PrivateKey {
                openssh_pem,
                passphrase: None,
            } => locked(openssh_pem),
            Self::Automatic { keys, .. } => keys.iter().any(|pem| locked(pem)),
            Self::PrivateKey { .. } | Self::Password(_) => false,
        }
    }

    /// The type of the key it signs with, as known_hosts writes one, such as
    /// `ssh-ed25519`. `None` for another method, and for a key this client can't
    /// read. One without RSA still names an RSA key.
    #[must_use]
    pub fn key_type(&self) -> Option<String> {
        let Self::PrivateKey {
            openssh_pem,
            passphrase,
        } = self
        else {
            return None;
        };
        if openssh_pem
            .trim_start()
            .starts_with("-----BEGIN RSA PRIVATE KEY-----")
        {
            return Some("ssh-rsa".to_string());
        }
        PrivateKey::from_openssh(openssh_pem)
            .map(|key| key.algorithm())
            .or_else(|_| {
                decode_secret_key(openssh_pem, passphrase.as_deref()).map(|key| key.algorithm())
            })
            .ok()
            .map(|algorithm| key_type_of(algorithm.as_str()).to_string())
    }

    /// Which credential this is.
    pub(crate) fn identity(&self) -> CredentialIdentity {
        match self {
            Self::PrivateKey {
                openssh_pem,
                passphrase,
            } => key_identity(openssh_pem, passphrase.as_deref()),
            Self::Automatic { agent, keys } => CredentialIdentity::Automatic {
                agent: *agent,
                keys: keys.iter().map(|key| key_identity(key, None)).collect(),
            },
            Self::Password(_) => CredentialIdentity::Password,
        }
    }
}

impl fmt::Debug for SshAuthentication {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let method = match self {
            Self::PrivateKey { .. } => "private-key",
            Self::Automatic { .. } => "automatic",
            Self::Password(_) => "password",
        };
        formatter
            .debug_struct("SshAuthentication")
            .field("method", &method)
            .finish_non_exhaustive()
    }
}

/// The pinned key a host presented and was accepted with
/// ([`HostKeyPolicy::accepted`]). It names what a connection verified, so it
/// plays no part in which policy is which.
#[derive(Clone, Debug, Default)]
pub struct AcceptedKey(Arc<std::sync::Mutex<Option<String>>>);

impl AcceptedKey {
    /// The key's `SHA256:` fingerprint, once a host was accepted with it.
    #[must_use]
    pub fn fingerprint(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn record(&self, fingerprint: &str) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(fingerprint.to_string());
    }
}

impl PartialEq for AcceptedKey {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for AcceptedKey {}

impl std::hash::Hash for AcceptedKey {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

/// Which host keys to accept, as `SHA256:...` fingerprints.
///
/// There is deliberately no "accept anything" variant. A relay attach carries
/// a session's entire input stream, and a client that accepts any host key
/// hands that stream to whoever answers the address — which is exactly the
/// position a phone on a hostile network is in. Pinning is the only mode.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct HostKeyPolicy {
    pinned: Vec<String>,
    /// The pinned key the host presented and was accepted with, once a
    /// connection made with this policy, or a clone of it, was.
    accepted: AcceptedKey,
    /// The types of the pinned keys, such as `ssh-rsa`, where they are known.
    known_types: Vec<String>,
    /// The OpenSSH client whose known_hosts the pins were read from.
    openssh: Option<OpenSsh>,
    /// Whether a refusal names the key it refused where nothing keeps it.
    names_refused_keys: bool,
}

impl HostKeyPolicy {
    #[must_use]
    pub fn pinned(fingerprints: impl IntoIterator<Item = String>) -> Self {
        Self {
            pinned: fingerprints.into_iter().collect(),
            known_types: Vec::new(),
            openssh: None,
            names_refused_keys: false,
            accepted: AcceptedKey::default(),
        }
    }

    /// Where a connection made with this policy, or a clone of it, records
    /// the one pinned key its host presented and was accepted with: what
    /// that connection verified, of everything pinned (#2247).
    #[must_use]
    pub fn accepted(&self) -> &AcceptedKey {
        &self.accepted
    }

    /// Names a refused key in the refusal even where nothing keeps a record
    /// of it, for the person's own device, which reads the key to decide on
    /// it. Without this, such a refusal leaves the fingerprint out: one
    /// printed unrecorded could later be passed off as one a person checked.
    #[must_use]
    pub fn naming_refused_keys(mut self) -> Self {
        self.names_refused_keys = true;
        self
    }

    /// Asks the host for its keys of these types first
    /// ([`ask_for_known_types_first`]). Each type counts once, however many keys
    /// it has ([`Self::tells_saved_machine`]).
    #[must_use]
    pub fn of_types(mut self, known_types: impl IntoIterator<Item = String>) -> Self {
        self.known_types.clear();
        for known_type in known_types {
            if !self.known_types.contains(&known_type) {
                self.known_types.push(known_type);
            }
        }
        self
    }

    /// Asks `openssh`, whose known_hosts the pins come from, how a person
    /// enrols another key when the host offers one.
    #[must_use]
    pub fn enrolled_with(mut self, openssh: OpenSsh) -> Self {
        self.openssh = Some(openssh);
        self
    }

    /// Resolve exact endpoint keys from one stable owner-only OpenSSH trust
    /// file, then retain only their SHA-256 fingerprints.
    pub fn from_known_hosts_file(
        host: &str,
        port: u16,
        path: &Path,
    ) -> Result<Self, SshTransportError> {
        let name = name_of(host, port);
        let before = known_hosts_metadata(path)?;
        // Port 22 makes russh match the name exactly as it is written.
        let keys =
            russh::keys::known_hosts::known_host_keys_path(&name, 22, path).map_err(|error| {
                SshTransportError::KnownHosts {
                    detail: error.to_string(),
                }
            })?;
        let after = known_hosts_metadata(path)?;
        if !same_known_hosts_file(&before, &after) {
            return Err(SshTransportError::KnownHosts {
                detail: "the trust file changed while it was read".into(),
            });
        }
        if keys.is_empty() {
            return Err(SshTransportError::KnownHosts {
                detail: format!("no key for {name}"),
            });
        }
        let types = keys
            .iter()
            .map(|(_, key)| key.algorithm().as_str().to_string())
            .collect::<Vec<_>>();
        Ok(Self::pinned(
            keys.into_iter()
                .map(|(_, key)| key.fingerprint(HashAlg::Sha256).to_string()),
        )
        .of_types(types))
    }

    fn accepts(&self, fingerprint: &str) -> bool {
        self.pinned.iter().any(|pinned| pinned == fingerprint)
    }

    /// Whether the key `fingerprint` a host presents is accepted, recording
    /// it as [`Self::accepted`] when it is.
    fn admits(&self, fingerprint: &str) -> bool {
        let accepted = self.accepts(fingerprint);
        if accepted {
            self.accepted.record(fingerprint);
        }
        accepted
    }

    /// Whether a machine that presented the pinned key `fingerprint` is the one
    /// a Host was saved with. `saved` is the key that was presented there.
    /// Without one, the pins tell it only while they hold one key of each type,
    /// read from the known_hosts files the Host was saved with
    /// (`saved_known_hosts`).
    fn tells_saved_machine(
        &self,
        saved: Option<&str>,
        fingerprint: &str,
        saved_known_hosts: bool,
    ) -> bool {
        match saved {
            Some(saved) => saved == fingerprint,
            None => saved_known_hosts && self.pinned.len() == self.known_types.len(),
        }
    }
}

const MAX_KNOWN_HOSTS_BYTES: u64 = 1024 * 1024;

fn known_hosts_metadata(path: &Path) -> Result<std::fs::Metadata, SshTransportError> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| SshTransportError::KnownHosts {
            detail: error.to_string(),
        })?;
    let unsafe_file = !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() == 0
        || metadata.len() > MAX_KNOWN_HOSTS_BYTES;
    #[cfg(unix)]
    let unsafe_file = unsafe_file
        || metadata.mode() & 0o077 != 0
        // SAFETY: `geteuid` reads process identity and has no preconditions.
        || metadata.uid() != unsafe { libc::geteuid() };
    if unsafe_file {
        return Err(SshTransportError::KnownHosts {
            detail: "the trust file must be an owner-only regular file".into(),
        });
    }
    Ok(metadata)
}

#[cfg(unix)]
fn same_known_hosts_file(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.size() == right.size()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

#[cfg(not(unix))]
fn same_known_hosts_file(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.len() == right.len()
        && left.modified().ok() == right.modified().ok()
        && left.created().ok() == right.created().ok()
}

/// How often it is asked whether a connection that is being made is still wanted.
const STILL_WANTED_INTERVAL: Duration = Duration::from_millis(100);

/// Whether a connection is still wanted. It is asked before anything signs in, the
/// hosts on the way included, again and again while the connection is made or waited
/// for, and right before a command starts. What was asked for and given up meanwhile goes no further.
///
/// It is asked on the thread that serves the connection, so whoever answers must not
/// wait for that thread.
#[derive(Clone, Default)]
pub struct StillWanted(Option<Arc<dyn Fn() -> bool + Send + Sync>>);

impl StillWanted {
    #[must_use]
    pub fn new(wanted: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(wanted)))
    }

    #[must_use]
    pub fn says_so(&self) -> bool {
        self.0.as_ref().is_none_or(|wanted| wanted())
    }

    pub(crate) fn or_refuse(&self) -> Result<(), SshTransportError> {
        if self.says_so() {
            Ok(())
        } else {
            Err(SshTransportError::NotWanted)
        }
    }

    /// How long to wait, of `left`, before asking again. All of it for one that always
    /// is wanted.
    pub(crate) fn step(&self, left: Duration) -> Duration {
        match self.0 {
            Some(_) => left.min(STILL_WANTED_INTERVAL),
            None => left,
        }
    }

    /// Answers once the connection is not wanted any more: never for one that always
    /// is.
    async fn given_up(&self) {
        if self.0.is_none() {
            std::future::pending::<()>().await;
        }
        while self.says_so() {
            tokio::time::sleep(STILL_WANTED_INTERVAL).await;
        }
    }
}

impl fmt::Debug for StillWanted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("StillWanted(..)")
    }
}

/// Everything needed to reach a gateway.
#[derive(Clone, Debug)]
pub struct SshExecConfig {
    pub endpoint: SshEndpoint,
    /// How the endpoint is reached: dialled directly unless set.
    pub route: SshRoute,
    pub user: String,
    pub authentication: SshAuthentication,
    pub host_key: HostKeyPolicy,
    /// The command sshd runs. The default is the gateway; it is configurable
    /// because a deployment may install it under a path.
    pub command: String,
    /// Whether [`Self::command`] names a subsystem of the server instead, such
    /// as `sftp`.
    pub subsystem: bool,
    pub connect_timeout: Duration,
    /// How often a quiet connection is asked whether it is still there. What
    /// runs over it ends after four times this without an answer.
    pub keepalive_interval: Duration,
    /// How long a writer waits for a stalled channel to drain before giving
    /// up. `None` waits forever. Bounding it is safe here in a way that
    /// `SO_SNDTIMEO` is not: the wait happens before a frame is admitted, so
    /// expiry cannot leave a partial frame on the wire.
    pub write_admission_timeout: Option<Duration>,
    /// Always, unless whoever asks for the connection may give it up.
    pub still_wanted: StillWanted,
    /// Which gateway invocation [`Self::command`] was composed as, so the two
    /// builders below can each change one half of it.
    gateway: GatewayRequest,
}

/// The two halves of a gateway exec command a client chooses.
#[derive(Clone, Copy, Debug, Default)]
struct GatewayRequest {
    controller: bool,
    opened_for: Option<GatewayLogin>,
}

impl GatewayRequest {
    fn command(self) -> String {
        if let Some(login) = self.opened_for {
            hmux_client::gateway_invocation::gateway_invocation_for(login, self.controller)
        } else if self.controller {
            CONTROLLER_GATEWAY_COMMAND.to_string()
        } else {
            DEFAULT_GATEWAY_COMMAND.to_string()
        }
    }
}

/// The gateway command: a first-class Hmux client on the session's machine,
/// not a byte pump. It reads the manifests, dials the local socket itself, and
/// only then bridges frames — so the capability token never crosses SSH.
///
/// The same string `hmux pair` pins in `authorized_keys`, and deliberately not
/// a second literal that merely looks like it. Where the forced command applies
/// this value is discarded; where something else authenticates the connection
/// — Tailscale SSH serves the session itself and never reads `authorized_keys`
/// — this is what actually runs. See [`hmux_client::gateway_invocation`].
pub const DEFAULT_GATEWAY_COMMAND: &str = hmux_client::gateway_invocation::GATEWAY_INVOCATION;
const CONTROLLER_GATEWAY_COMMAND: &str =
    hmux_client::gateway_invocation::CONTROLLER_GATEWAY_INVOCATION;

impl SshExecConfig {
    #[must_use]
    pub fn new(
        endpoint: SshEndpoint,
        user: impl Into<String>,
        authentication: SshAuthentication,
        host_key: HostKeyPolicy,
    ) -> Self {
        Self {
            endpoint,
            route: SshRoute::Direct,
            user: user.into(),
            authentication,
            host_key,
            command: DEFAULT_GATEWAY_COMMAND.to_string(),
            subsystem: false,
            connect_timeout: Duration::from_secs(20),
            keepalive_interval: KEEPALIVE_INTERVAL,
            write_admission_timeout: None,
            still_wanted: StillWanted::default(),
            gateway: GatewayRequest::default(),
        }
    }

    /// Request the controller ceiling from an ordinary SSH exec gateway.
    ///
    /// A forced command remains authoritative and can keep an enrolled key
    /// observer-only; the gateway then returns a typed authorization refusal.
    #[must_use]
    pub fn with_controller_gateway(mut self) -> Self {
        self.gateway.controller = true;
        self.command = self.gateway.command();
        self
    }

    /// Say on the gateway's command line who it is opened for, to a gateway
    /// that knows how
    /// ([`hmux_client::gateway_invocation::gateway_invocation_for`]).
    ///
    /// For our own programs, which log in as the person: the desktop app and
    /// the CLI open it for the person, a phone hub for the phone it serves.
    /// Never for a phone's own key: its key's line says what it may do.
    ///
    /// The person's SSH agent signs for the person only: opened for a phone,
    /// an automatic login keeps to its keys.
    #[must_use]
    pub fn opened_for(mut self, login: GatewayLogin) -> Self {
        if login == GatewayLogin::Phone {
            self.authentication = self.authentication.without_agent();
        }
        self.gateway.opened_for = Some(login);
        self.command = self.gateway.command();
        self
    }
}

/// A host key the endpoint showed.
#[derive(Clone)]
struct OfferedKey {
    fingerprint: String,
    shown: ShownKey,
}

pub(crate) struct ClientHandler {
    host_key: HostKeyPolicy,
    offered_key: Arc<std::sync::Mutex<Option<OfferedKey>>>,
}

impl russh::client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // The client never advertises host-certificate algorithms (russh's
        // default), so a conforming server offers a plain key. Trust is a
        // pinned key fingerprint; there is no certificate authority to check.
        let PublicKeyOrCertificate::PublicKey {
            key: server_public_key,
            ..
        } = server_key
        else {
            return Ok(false);
        };
        let fingerprint = server_public_key.fingerprint(HashAlg::Sha256).to_string();
        let accepted = self.host_key.admits(&fingerprint);
        // Recorded even when accepted, so a rejection can name what the host
        // actually offered. russh reports a refusal as a generic connection
        // error, and "could not connect" sends the user to the wrong fix.
        *self.offered_key.lock().expect("offered key lock") = Some(OfferedKey {
            shown: server_public_key
                .to_bytes()
                .ok()
                .and_then(|key| HostKey::from_wire(&key))
                .map_or_else(ShownKey::default, ShownKey::from),
            fingerprint,
        });
        Ok(accepted)
    }
}

/// One exec channel on an already authenticated session, split into the
/// halves the pump drives. The session may carry any number of these.
pub(crate) struct ExecChannel {
    pub(crate) reader: RusshChannelReader,
    pub(crate) writer: RusshChannelWriter,
    pub(crate) prelude: Vec<ChannelEvent>,
}

pub(crate) type SessionChannel = (ChannelReadHalf, ChannelWriteHalf<Msg>);

/// Starts the configured command on a channel, which is closed where that
/// fails: a refused one would keep its place among the server's sessions.
pub(crate) async fn open_exec(
    (mut read, write): SessionChannel,
    config: &SshExecConfig,
    deadline: OpenDeadline,
) -> Result<ExecChannel, SshTransportError> {
    // No `request_pty`, and that is a precondition rather than an omission. A
    // PTY would put a line discipline between the gateway and this stream:
    // ONLCR would rewrite \n inside a frame payload, ^C would be interpreted
    // rather than delivered, and the 8-bit-clean byte stream the frame codec
    // requires would be gone. An exec channel without a PTY is a raw pipe.
    let starting = start_exec(&mut read, &write, config);
    let started = tokio::time::timeout_at(deadline.at.into(), starting).await;
    let late = |_| Err(deadline.expired("opening the SSH exec channel"));
    match started.unwrap_or_else(late) {
        Ok(prelude) => Ok(ExecChannel {
            reader: RusshChannelReader { read },
            writer: RusshChannelWriter::new(write),
            prelude,
        }),
        Err(error) => {
            // The caller hears of it first; a dead connection takes no close.
            tokio::task::spawn_local(async move {
                let _ = write.close().await;
            });
            Err(error)
        }
    }
}

pub(crate) type AuthenticatedSession = Handle<ClientHandler>;

/// How long a connection that has opened channels may take for the next one
/// before another connection is asked.
const SILENCE_LIMIT: Duration = Duration::from_secs(5);

/// A connection that serves channels.
pub(crate) struct ServingSession {
    session: AuthenticatedSession,
    /// Whether it has answered for a channel yet. Until then the server may
    /// still be setting up the login, which can take it longer.
    answered: Cell<bool>,
}

impl ServingSession {
    pub(crate) fn new(session: AuthenticatedSession) -> Self {
        Self {
            session,
            answered: Cell::new(false),
        }
    }
}

impl std::ops::Deref for ServingSession {
    type Target = AuthenticatedSession;

    fn deref(&self) -> &Self::Target {
        &self.session
    }
}

/// How long before its deadline a handshake through a proxy gives up: what is
/// left is for saying where the route stopped, since the caller waits no
/// longer than the deadline itself.
const STOPPED_ROUTE_REPORT: Duration = Duration::from_millis(250);

/// A connection that has signed in, unless it is given up before that. What was begun
/// for it then ends with it: the `ssh` of a jump host too.
pub(crate) async fn connect_authenticated(
    config: &SshExecConfig,
    deadline: Instant,
) -> Result<Handle<ClientHandler>, SshTransportError> {
    tokio::select! {
        biased;
        () = config.still_wanted.given_up() => Err(SshTransportError::NotWanted),
        connected = connect_wanted(config, deadline) => connected,
    }
}

async fn connect_wanted(
    config: &SshExecConfig,
    deadline: Instant,
) -> Result<Handle<ClientHandler>, SshTransportError> {
    let (session, signed_in) = connect_as(config, &config.authentication, deadline).await?;
    let SignedIn::HungUpOnAgent(why) = signed_in else {
        return Ok(session);
    };
    drop(session);
    let key_files = config.authentication.clone().without_agent();
    match connect_as(config, &key_files, deadline).await {
        Ok((session, _)) => Ok(session),
        Err(SshTransportError::Authentication { user, .. }) => {
            Err(SshTransportError::Authentication {
                user,
                agent: Some(why),
            })
        }
        Err(error) => Err(error),
    }
}

/// One connection, and how `authentication` went on it.
async fn connect_as(
    config: &SshExecConfig,
    authentication: &SshAuthentication,
    deadline: Instant,
) -> Result<(Handle<ClientHandler>, SignedIn), SshTransportError> {
    let (destination, proxy) = open_route(config, deadline).await?;
    let target = format!(
        "{}:{}",
        destination.endpoint.host, destination.endpoint.port
    );
    let offered_key = Arc::new(std::sync::Mutex::new(None));
    let handler = ClientHandler {
        host_key: config.host_key.clone(),
        offered_key: Arc::clone(&offered_key),
    };

    let client = client_config(
        &host_key_algorithms(&config.host_key.known_types),
        config.keepalive_interval,
    );
    let process = proxy.as_ref().map(ProxyStream::process);
    let connected = match proxy {
        None => {
            russh::client::connect(
                client,
                (
                    destination.endpoint.host.as_str(),
                    destination.endpoint.port,
                ),
                handler,
            )
            .await
        }
        Some(proxy) => {
            let process = proxy.process();
            match connect_over(proxy, client, handler, deadline).await {
                Some(connected) => connected,
                None => return Err(process.never_reached(target, true)),
            }
        }
    };
    let offered = offered_key.lock().expect("offered key lock").clone();
    if let Some(offered) = &offered {
        require_saved_machine(config, &destination, &offered.fingerprint)?;
    }
    let mut session = match connected {
        Ok(session) => session,
        Err(error) => {
            return Err(match offered {
                Some(offered) => SshTransportError::HostKeyRejected {
                    target,
                    fingerprint: kept_fingerprint(config, &offered).await,
                    advice: advice_for_rejected_key(config, offered.shown, deadline).await,
                },
                None => SshTransportError::not_connected(target, &error, |error| {
                    process
                        .as_ref()
                        .map_or_else(|| error.to_string(), |process| process.explain(error))
                }),
            });
        }
    };

    config.still_wanted.or_refuse()?;
    let signed_in = sign_in(
        &mut session,
        authentication,
        &destination.user,
        &target,
        deadline,
    )
    .await?;
    Ok((session, signed_in))
}

/// The SSH handshake over a route's `proxy`. `None` when it goes on for so
/// long that only the time to say where the route stopped is left.
pub(crate) async fn connect_over<H>(
    proxy: ProxyStream,
    client: Arc<russh::client::Config>,
    handler: H,
    deadline: Instant,
) -> Option<Result<Handle<H>, russh::Error>>
where
    H: russh::client::Handler<Error = russh::Error> + Send + 'static,
{
    let stream = match proxy.into_async() {
        Ok(stream) => stream,
        Err(error) => return Some(Err(russh::Error::IO(error))),
    };
    let connecting = russh::client::connect_stream(client, stream, handler);
    let give_up = deadline
        .checked_sub(STOPPED_ROUTE_REPORT)
        .unwrap_or(deadline);
    tokio::time::timeout_at(give_up.into(), connecting)
        .await
        .ok()
}

/// Refuses the machine that presented `fingerprint` where a Host's alias leads
/// elsewhere than the Host was saved with, unless that is the saved machine.
/// No login has been tried there yet. A route that takes only the way there
/// ([`SshRoute::PinnedAlias`]) leaves the machine to the pinned keys.
fn require_saved_machine(
    config: &SshExecConfig,
    destination: &Destination,
    fingerprint: &str,
) -> Result<(), SshTransportError> {
    let SshRoute::ConfigAlias { alias, .. } = &config.route else {
        return Ok(());
    };
    let saved = Saved::of(config);
    let saved = saved.host();
    let policy = &config.host_key;
    let where_saved = destination.is_where_saved(saved);
    destination
        .presentation(alias, saved)
        .note(fingerprint, policy.accepts(fingerprint));
    let is_saved_machine = || {
        policy.accepts(fingerprint)
            && policy.tells_saved_machine(
                saved.place(alias).presented().as_deref(),
                fingerprint,
                destination.reads_saved_known_hosts(saved),
            )
    };
    if where_saved || is_saved_machine() {
        return Ok(());
    }
    Err(destination.moved(alias, saved))
}

/// What a configuration's Host was saved with, for the blocking pool.
struct Saved {
    endpoint: SshEndpoint,
    user: String,
    route: SshRoute,
    sends_password: bool,
}

impl Saved {
    fn of(config: &SshExecConfig) -> Self {
        Self {
            endpoint: config.endpoint.clone(),
            user: config.user.clone(),
            route: config.route.clone(),
            sends_password: matches!(config.authentication, SshAuthentication::Password(_)),
        }
    }

    fn host(&self) -> SavedHost<'_> {
        SavedHost {
            endpoint: &self.endpoint,
            user: &self.user,
            reached: self.route.saved(),
            sends_password: self.sends_password,
        }
    }
}

/// The fingerprint of the refused key `offered`, once it is kept beside the
/// Dure file the pins were read with. Empty where it could not be kept, and
/// where nothing keeps it unless the policy names refused keys, so a refusal
/// never prints one that is not kept.
async fn kept_fingerprint(config: &SshExecConfig, offered: &OfferedKey) -> String {
    let fingerprint = offered.fingerprint.clone();
    if config.host_key.accepts(&fingerprint) {
        // Not this key's refusal: the connection failed after it.
        return fingerprint;
    }
    let accepted_keys = config
        .host_key
        .openssh
        .as_ref()
        .and_then(OpenSsh::accepted_keys)
        .map(Path::to_path_buf);
    let Some(accepted_keys) = accepted_keys else {
        return if config.host_key.names_refused_keys {
            fingerprint
        } else {
            String::new()
        };
    };
    let name = Saved::of(config).host().name();
    let printed = fingerprint.clone();
    let kept = tokio::task::spawn_blocking(move || {
        crate::route::keep_rejected(&accepted_keys, &name, &printed)
    })
    .await
    .unwrap_or(false);
    if kept { fingerprint } else { String::new() }
}

/// What the person does about the rejected key `shown`, from what OpenSSH has on
/// file for the endpoint. `None` where no OpenSSH enrolled the pins, and
/// when it does not say in time.
async fn advice_for_rejected_key(
    config: &SshExecConfig,
    shown: ShownKey,
    deadline: Instant,
) -> Option<String> {
    let openssh = config.host_key.openssh.clone()?;
    let alias = config.route.alias().map(str::to_string);
    let saved = Saved::of(config);
    let asked = host_key_algorithms(&config.host_key.known_types);
    let limit = deadline.saturating_duration_since(Instant::now()) / 2;
    let advice = tokio::task::spawn_blocking(move || {
        let (_, known_host) = openssh.locate(saved.host(), alias.as_deref(), limit).ok()?;
        Some(RejectedKey::of(&known_host, &shown, &asked).advice())
    });
    // The refusal itself must not wait for files that are slow to read.
    tokio::time::timeout(limit, advice).await.ok()?.ok()?
}

/// Where the connection goes and the stream to it. A config alias is resolved
/// by `ssh -G` on the blocking pool, bounded by what is left of the caller's
/// deadline, so an abandoned attempt neither blocks this runtime nor leaves
/// `ssh` running past it.
async fn open_route(
    config: &SshExecConfig,
    deadline: Instant,
) -> Result<(Destination, Option<ProxyStream>), SshTransportError> {
    let route = config.route.clone();
    let saved = Saved::of(config);
    let limit = deadline.saturating_duration_since(Instant::now());
    let still_wanted = config.still_wanted.clone();
    tokio::task::spawn_blocking(move || {
        let mut destination = route.resolve(saved.host(), limit)?;
        // This goes on by itself where the caller gave up, and the way there may sign
        // in to a jump host.
        still_wanted.or_refuse()?;
        let proxy = destination.open()?;
        Ok((destination, proxy))
    })
    .await
    .map_err(|error| SshTransportError::runtime(io::Error::other(error)))?
}

/// A channel for a command. A server that says nothing about it is not waited
/// for until `deadline`: a computer that slept finds its connections silent.
pub(crate) async fn open_session_channel(
    session: &Rc<ServingSession>,
    config: &SshExecConfig,
    deadline: OpenDeadline,
) -> Result<SessionChannel, OpenFailure> {
    let asked = Rc::clone(session);
    let mut opening = Box::pin(async move {
        let opened = asked.channel_open_session().await;
        asked.answered.set(true);
        opened
    });
    let give_up = if session.answered.get() {
        deadline.at.min(Instant::now() + SILENCE_LIMIT)
    } else {
        deadline.at
    };
    match tokio::time::timeout_at(give_up.into(), &mut opening).await {
        Ok(Ok(channel)) => Ok(channel.split()),
        Ok(Err(error)) => {
            let failure = SshTransportError::Exec {
                command: config.command.clone(),
                detail: error.to_string(),
            };
            Err(match error {
                // More than `MaxSessions`. What runs there already goes on.
                russh::Error::ChannelOpenFailure(_) => OpenFailure::Full(failure),
                _ => OpenFailure::ConnectionGone(failure),
            })
        }
        Err(_) => {
            // One that the server still opens is closed again.
            tokio::task::spawn_local(async move {
                if let Ok(channel) = opening.await {
                    let _ = channel.close().await;
                }
            });
            let late = deadline.expired("opening the SSH exec channel");
            Err(if Instant::now() < deadline.at {
                OpenFailure::Silent(late)
            } else {
                OpenFailure::Refused(late)
            })
        }
    }
}

/// Starts the configured command on a channel, and returns what arrived before
/// the server confirmed it.
pub(crate) async fn start_exec(
    read: &mut ChannelReadHalf,
    write: &ChannelWriteHalf<Msg>,
    config: &SshExecConfig,
) -> Result<Vec<ChannelEvent>, SshTransportError> {
    config.still_wanted.or_refuse()?;
    let sent = if config.subsystem {
        write.request_subsystem(true, config.command.as_str()).await
    } else {
        write.exec(true, config.command.as_bytes()).await
    };
    sent.map_err(|error| SshTransportError::Exec {
        command: config.command.clone(),
        detail: error.to_string(),
    })?;

    let mut events = Vec::new();
    loop {
        let Some(message) = read.wait().await else {
            // It was sent, so it may have started all the same.
            return Err(SshTransportError::CommandLost {
                detail: "the channel closed before the server confirmed the command".to_string(),
            });
        };
        match message {
            ChannelMsg::Success => break,
            ChannelMsg::Failure => {
                return Err(SshTransportError::Exec {
                    command: config.command.clone(),
                    detail: if config.subsystem {
                        format!("the server has no {} subsystem", config.command)
                    } else {
                        "the server refused the exec request".to_string()
                    },
                });
            }
            // Nothing should arrive before the confirmation, but a message
            // consumed here would be gone for good, so anything that does is
            // handed to the pump rather than dropped.
            other => {
                if let Some(event) = classify(other) {
                    events.push(event);
                }
            }
        }
    }

    Ok(events)
}

pub(crate) fn classify(message: ChannelMsg) -> Option<ChannelEvent> {
    match message {
        ChannelMsg::Data { data } => Some(ChannelEvent::Data(data.to_vec())),
        // Stream 2 only. Any other extended stream is not something an Hmux
        // gateway produces, and guessing at it would risk feeding it to the
        // frame decoder.
        ChannelMsg::ExtendedData { data, ext: 1 } => Some(ChannelEvent::Diagnostic(data.to_vec())),
        ChannelMsg::ExitStatus { exit_status } => Some(ChannelEvent::Exited(exit_status)),
        ChannelMsg::ExitSignal {
            signal_name,
            error_message,
            ..
        } => Some(ChannelEvent::Signalled(
            format!("the remote command died on {signal_name:?}: {error_message}").into_bytes(),
        )),
        ChannelMsg::Eof => Some(ChannelEvent::EndOfData),
        ChannelMsg::Close => Some(ChannelEvent::Ended),
        _ => None,
    }
}

pub(crate) struct RusshChannelReader {
    read: ChannelReadHalf,
}

impl ExecChannelReader for RusshChannelReader {
    async fn next_event(&mut self) -> ChannelEvent {
        loop {
            // `wait` is a receive on a tokio channel, so dropping this future
            // -- which the pump does on every detach -- leaves any unreceived
            // message queued rather than losing it.
            let Some(message) = self.read.wait().await else {
                return ChannelEvent::Ended;
            };
            if let Some(event) = classify(message) {
                return event;
            }
        }
    }
}

pub(crate) struct RusshChannelWriter {
    write: ChannelWriteHalf<Msg>,
    /// russh's own `AsyncWrite` half. Boxed because the concrete type is
    /// opaque and `AsyncWriteExt::write` needs `Unpin`.
    stream: Pin<Box<dyn AsyncWrite>>,
}

impl RusshChannelWriter {
    fn new(write: ChannelWriteHalf<Msg>) -> Self {
        let stream = Box::pin(write.make_writer());
        Self { write, stream }
    }
}

impl ExecChannelWriter for RusshChannelWriter {
    async fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Deliberately one `write`, not `write_all`. russh chops this at the
        // channel's window and reports what it took; that count is what the
        // all-or-nothing frame contract is built on.
        self.stream.write(bytes).await
    }

    async fn finish(&mut self) -> io::Result<()> {
        self.write.eof().await.map_err(io::Error::other)
    }

    async fn close(&mut self) {
        let _ = self.write.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    use std::fs::Permissions;
    use std::fs::write;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    /// A connection records the one pinned key its host was accepted with,
    /// for whoever holds the policy it was made with; a refused key is not
    /// recorded, and what was accepted plays no part in which policy is
    /// which (#2247).
    #[test]
    fn a_policy_records_only_the_key_a_host_was_accepted_with() {
        let pins = || ["SHA256:one".to_string(), "SHA256:two".to_string()];
        let policy = HostKeyPolicy::pinned(pins());
        let connection = policy.clone();
        assert!(!connection.admits("SHA256:other"));
        assert_eq!(policy.accepted().fingerprint(), None);
        assert!(connection.admits("SHA256:two"));
        assert_eq!(
            policy.accepted().fingerprint().as_deref(),
            Some("SHA256:two")
        );
        assert_eq!(policy, HostKeyPolicy::pinned(pins()));
    }

    fn config() -> SshExecConfig {
        SshExecConfig::new(
            SshEndpoint {
                host: "server.example".to_string(),
                port: 22,
            },
            "developer",
            SshAuthentication::Password("test-only".to_string()),
            HostKeyPolicy::pinned(["SHA256:test".to_string()]),
        )
    }

    fn private_key() -> (SshAuthentication, String) {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("client key");
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let openssh_pem = key
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .expect("client key encodes")
            .to_string();
        (
            SshAuthentication::PrivateKey {
                openssh_pem,
                passphrase: None,
            },
            fingerprint,
        )
    }

    /// A key is known by its public fingerprint alone; a credential without a
    /// key, by its method.
    #[test]
    fn a_credential_is_identified_by_its_public_key_or_its_method() {
        let (first, fingerprint) = private_key();
        let (second, _) = private_key();
        assert_eq!(first.identity(), CredentialIdentity::PublicKey(fingerprint));
        assert_eq!(first.identity(), first.clone().identity());
        assert_ne!(first.identity(), second.identity());

        assert_eq!(
            SshAuthentication::PrivateKey {
                openssh_pem: "not a key".to_string(),
                passphrase: None,
            }
            .identity(),
            CredentialIdentity::UnreadableKey
        );
        let automatic = |agent, keys: &[&SshAuthentication]| {
            let keys = keys.iter().map(|key| match key {
                SshAuthentication::PrivateKey { openssh_pem, .. } => openssh_pem.clone(),
                other => panic!("not a key: {other:?}"),
            });
            SshAuthentication::Automatic {
                agent,
                keys: keys.collect(),
            }
        };
        let with_agent = automatic(true, &[&first]);
        assert_eq!(with_agent.identity(), automatic(true, &[&first]).identity());
        assert_ne!(
            with_agent.identity(),
            automatic(true, &[&second]).identity()
        );
        assert_ne!(
            with_agent.identity(),
            automatic(false, &[&first]).identity(),
            "a login without the agent shares no connection the agent may have signed"
        );
        assert_ne!(with_agent.identity(), first.identity());
        assert_eq!(
            SshAuthentication::Password("one".to_string()).identity(),
            SshAuthentication::Password("two".to_string()).identity()
        );
        assert_ne!(
            automatic(true, &[]).identity(),
            SshAuthentication::Password("one".to_string()).identity()
        );
    }

    #[test]
    fn automatic_login_finds_a_locked_key_among_damaged_keys() {
        let locked = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
            .unwrap()
            .encrypt(&mut rand::rng(), "test passphrase")
            .unwrap()
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap()
            .to_string();
        let automatic = |keys| SshAuthentication::Automatic { agent: false, keys };
        let damaged = "damaged".to_string();
        assert!(!automatic(vec![damaged.clone()]).needs_passphrase());
        assert!(automatic(vec![locked.clone()]).needs_passphrase());
        assert!(automatic(vec![damaged, locked]).needs_passphrase());
    }

    #[test]
    fn the_agent_signs_for_the_person_and_never_for_a_phone() {
        let opened_for = |login| {
            let mut config = config();
            config.authentication = SshAuthentication::Automatic {
                agent: true,
                keys: vec!["key".to_string()],
            };
            match config.opened_for(login).authentication {
                SshAuthentication::Automatic { agent, keys } => (agent, keys.len()),
                other => panic!("another login: {other:?}"),
            }
        };
        assert_eq!(opened_for(GatewayLogin::Person), (true, 1));
        assert_eq!(opened_for(GatewayLogin::Phone), (false, 1));
    }

    #[test]
    fn controller_attach_uses_the_explicit_controller_gateway_ceiling() {
        assert_eq!(config().command, DEFAULT_GATEWAY_COMMAND);
        assert_eq!(
            config().with_controller_gateway().command,
            CONTROLLER_GATEWAY_COMMAND
        );
    }

    /// Who a gateway is opened for is kept whichever ceiling is asked for
    /// after it, as the attach functions ask for one on a config they were
    /// given, and the last one said is the one sent.
    #[test]
    fn who_a_gateway_is_opened_for_survives_the_controller_ceiling_in_either_order() {
        use hmux_client::gateway_invocation::gateway_invocation_for;
        for login in [GatewayLogin::Person, GatewayLogin::Phone] {
            assert_eq!(
                config().opened_for(login).command,
                gateway_invocation_for(login, false)
            );
            for composed in [
                config().opened_for(login).with_controller_gateway(),
                config().with_controller_gateway().opened_for(login),
            ] {
                assert_eq!(composed.command, gateway_invocation_for(login, true));
            }
        }
        assert_eq!(
            config()
                .opened_for(GatewayLogin::Person)
                .opened_for(GatewayLogin::Phone)
                .command,
            gateway_invocation_for(GatewayLogin::Phone, false)
        );
    }

    #[test]
    fn russh_and_openssh_share_one_host_key_preference() {
        let config = client_config(&host_key_algorithms(&[]), KEEPALIVE_INTERVAL);
        let (sha_1, asked): (Vec<_>, Vec<_>) = HOST_KEY_ALGORITHMS
            .iter()
            .partition(|algorithm| algorithm.as_ref() == "ssh-rsa");
        assert_eq!(config.preferred.key.iter().collect::<Vec<_>>(), asked);
        assert_eq!(sha_1.len(), usize::from(cfg!(feature = "rsa")));
        let rsa = if cfg!(feature = "rsa") {
            ",rsa-sha2-512,rsa-sha2-256,ssh-rsa"
        } else {
            ""
        };
        assert_eq!(
            openssh_host_key_algorithms(),
            format!("ssh-ed25519,ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,ecdsa-sha2-nistp521{rsa}")
        );
        assert_eq!(
            host_key_algorithms_for("ssh-rsa").is_empty(),
            rsa.is_empty()
        );
    }

    #[cfg(feature = "rsa")]
    #[test]
    fn a_host_is_asked_first_for_the_key_types_it_is_known_by() {
        let asked = |known: &[&str]| {
            let known = known.iter().map(|known| (*known).to_string());
            let algorithms = host_key_algorithms(&known.collect::<Vec<_>>());
            client_config(&algorithms, KEEPALIVE_INTERVAL)
                .preferred
                .key
                .iter()
                .map(|algorithm| algorithm.as_str().to_string())
                .collect::<Vec<_>>()
                .join(",")
        };
        // An RSA key on file proves itself with SHA-2, never with SHA-1.
        assert_eq!(
            asked(&["ssh-rsa"]),
            "rsa-sha2-512,rsa-sha2-256,ssh-ed25519,ecdsa-sha2-nistp256,\
             ecdsa-sha2-nistp384,ecdsa-sha2-nistp521"
        );
        assert!(
            asked(&["ssh-rsa", "ecdsa-sha2-nistp384"])
                .starts_with("ecdsa-sha2-nistp384,rsa-sha2-512,")
        );
        // An unfamiliar type changes nothing.
        assert_eq!(asked(&["ssh-future"]), asked(&[]));
    }

    /// Two keys of one type are a pool of machines, also for a caller that names a
    /// type for each key: nothing tells which of them a Host was saved with.
    #[test]
    fn two_keys_of_one_type_never_tell_the_saved_machine() {
        let pinned = |pins: [&str; 2], types: [&str; 2]| {
            HostKeyPolicy::pinned(pins.map(str::to_string)).of_types(types.map(str::to_string))
        };
        let pool = pinned(["one", "two"], ["ssh-ed25519", "ssh-ed25519"]);
        assert!(!pool.tells_saved_machine(None, "two", true));
        assert!(pool.tells_saved_machine(Some("two"), "two", true));
        let machine = pinned(["one", "two"], ["ssh-ed25519", "ecdsa-sha2-nistp256"]);
        assert!(machine.tells_saved_machine(None, "two", true));
    }

    #[test]
    fn authentication_debug_never_exposes_material() {
        let automatic = SshAuthentication::Automatic {
            agent: true,
            keys: vec!["secret".into()],
        };
        assert!(!format!("{automatic:?}").contains("secret"));
        let key = SshAuthentication::PrivateKey {
            openssh_pem: "secret".into(),
            passphrase: Some("passphrase".into()),
        };
        let debug = format!("{key:?}");
        assert!(debug.contains("private-key"));
        assert!(!debug.contains("secret"));
        assert!(!debug.contains("passphrase"));
    }

    #[test]
    fn known_hosts_file_selects_only_the_exact_endpoint() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("known_hosts");
        write(
            &path,
            concat!(
                "[server.example]:2222 ssh-ed25519 ",
                "AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ\n",
            ),
        )
        .unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();

        let policy = HostKeyPolicy::from_known_hosts_file("server.example", 2222, &path).unwrap();
        let key = russh::keys::parse_public_key_base64(
            "AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ",
        )
        .unwrap();
        assert!(policy.accepts(&key.fingerprint(HashAlg::Sha256).to_string()));

        let error = HostKeyPolicy::from_known_hosts_file("other.example", 2222, &path).unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_host_trust_unavailable");
        let error = HostKeyPolicy::from_known_hosts_file("server.example", 22, &path).unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_host_trust_unavailable");

        #[cfg(unix)]
        {
            std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
            let error =
                HostKeyPolicy::from_known_hosts_file("server.example", 2222, &path).unwrap_err();
            assert_eq!(error.code(), "hmux_ssh_host_trust_unavailable");
        }
    }
}
