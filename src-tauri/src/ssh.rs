use std::{
    collections::HashMap,
    ops::Deref,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ssh2::Session;

use crate::secrets;
use base64::Engine;

pub(crate) mod accepted;
pub(crate) mod command;
pub(crate) mod known_hosts;
mod liveness;
// It reaches the hub, which the Windows build has none of.
#[cfg(unix)]
pub(crate) mod phone;
pub(crate) mod refusal;
pub(crate) mod route;
pub(crate) mod trust;
pub(crate) mod target;
pub(crate) mod host_location;
pub mod directory;
pub(crate) use command::{
    exec_once_within, upload, ExecBudget, ExecBudgetName, UploadCheck, DEFAULT_BUDGET,
};
pub use command::exec_once;
#[cfg(all(test, unix))]
mod route_tests;
#[cfg(test)]
mod sftp_pool_tests;

/// How long an authenticated session may sit unused before it is closed
/// rather than reused. Long enough to cover a poller cadence, short enough
/// that a box which silently went away is not trusted for long.
const POOL_IDLE_TTL: Duration = Duration::from_secs(90);
/// Idle sessions kept per target. Concurrent callers each get their own
/// session; anything beyond this is closed on release instead of parked.
const POOL_MAX_IDLE_PER_TARGET: usize = 3;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshOptions {
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    /// "auto" (agent + default keys) | "password" | "key"
    pub auth: Option<String>,
    /// OS credential store account. `password` is only a legacy migration
    /// fallback and is never written by current frontends.
    pub secret_id: Option<String>,
    pub password: Option<String>,
    pub key_path: Option<String>,
    /// Whether a phone asked for what is done there: the person's SSH agent
    /// then signs nothing. A request never says so itself.
    #[serde(skip)]
    pub(crate) for_phone: bool,
    #[serde(default)]
    pub host_key_fingerprints: Vec<String>,
    /// The `~/.ssh/config` alias the Host was registered from, whose
    /// `ProxyJump` or `ProxyCommand` route the connection follows.
    pub ssh_config_alias: Option<String>,
    /// The known_hosts name of the machine that alias led to when the Host was
    /// saved.
    pub known_hosts_name: Option<String>,
    /// How the alias reached it then ([`hmux_ssh_transport::RouteDigest`]).
    #[serde(default)]
    pub route_digest: Option<String>,
}

impl SshOptions {
    pub(crate) fn for_a_phone(self) -> Self {
        Self {
            for_phone: true,
            ..self
        }
    }
}

#[derive(Serialize, Clone)]
pub struct ExecResult {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

/// How long a session's blocking steps may take, its key exchange included:
/// through a route, that also covers the proxy reaching the endpoint.
pub(crate) const SESSION_TIMEOUT_MS: u32 = 20_000;

pub(crate) fn connect(opts: &SshOptions) -> Result<Session, String> {
    connect_from(opts, &route::Local::of_user())
}

/// A session whose endpoint offered a pinned key and accepted `opts`'
/// credentials. Nothing is sent before the key is checked.
fn connect_from(opts: &SshOptions, local: &route::Local) -> Result<Session, String> {
    let mut sess = Session::new().map_err(|e| e.to_string())?;
    let attached = route::attach(&mut sess, opts, local)?;
    sess.set_timeout(SESSION_TIMEOUT_MS);
    sess.handshake()
        .map_err(|e| attached.explain(format!("handshake: {e}")))?;
    attached.verify(&sess)?;

    let user = attached.user();
    match opts.auth.as_deref().unwrap_or("auto") {
        "password" => {
            let stored_password;
            let password = if let Some(password) = opts.password.as_deref() {
                password
            } else if let Some(secret_id) = opts.secret_id.as_deref() {
                stored_password = secrets::get_ssh_secret(secret_id)?.ok_or_else(|| {
                    "password auth: could not find the saved password".to_string()
                })?;
                &stored_password
            } else {
                return Err("password auth: no saved password is available".into());
            };
            sess.userauth_password(user, password)
                .map_err(|e| format!("password auth: {e}"))?
        }
        "key" => {
            let raw = opts.key_path.as_deref().unwrap_or("").trim();
            if raw.is_empty() {
                return Err("key auth: the private key path is empty".into());
            }
            let key = command::expand_path(raw);
            if !key.exists() {
                return Err(format!(
                    "key auth: private key file not found: {}",
                    key.display()
                ));
            }
            // 공개키(.pub)가 있으면 명시적으로 함께 넘긴다 — libssh2가 파생에
            // 실패하는 백엔드 대비. 없으면 None(개인키에서 파생).
            let pub_key = key.with_extension("pub");
            let pub_ref = if pub_key.exists() { Some(pub_key.as_path()) } else { None };
            sess.userauth_pubkey_file(user, pub_ref, &key, None)
                .map_err(|e| format!("key auth ({}): {e}", key.display()))?
        }
        _ => {
            let mut tried: Vec<String> = Vec::new();
            // "none" auth first — Tailscale SSH and similar setups accept it.
            // Querying the auth method list performs the none-auth attempt.
            let auth_list = sess.auth_methods(user).map(|m| m.to_string());
            if !sess.authenticated() {
                match &auth_list {
                    Ok(m) => tried.push(format!("none (server allows: {m})")),
                    Err(e) => tried.push(format!("none ({e})")),
                }
                match sess.userauth_agent(user) {
                    Ok(()) => {}
                    Err(e) => tried.push(format!("ssh-agent ({e})")),
                }
            }
            if !sess.authenticated() {
                for key in command::default_private_keys() {
                    if !key.exists() {
                        continue;
                    }
                    match sess.userauth_pubkey_file(user, None, &key, None) {
                        Ok(()) => break,
                        Err(e) => tried.push(format!("{} ({e})", key.display())),
                    }
                }
            }
            if !sess.authenticated() {
                let joined = tried.join("; ");
                let hint = if joined.contains("Waiting for USERAUTH")
                    || joined.contains("Failed getting response")
                {
                    "\nHint: the server disconnected during authentication. Check that the username exactly matches the remote account (case-sensitive)."
                } else {
                    ""
                };
                return Err(format!("Authentication failed for '{user}'; attempted: {joined}{hint}"));
            }
        }
    }
    if !sess.authenticated() {
        return Err("authentication failed".into());
    }
    liveness::configure(&sess);
    Ok(sess)
}

fn host_key_fingerprint(key: &[u8]) -> String {
    format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(key))
    )
}

/// One-shot SSH work (a git status, a directory listing, an installer step)
/// used to pay a TCP connect, a key exchange and an authentication chain per
/// call, and a workspace with a few pollers and a few panes made dozens of
/// such calls per minute. Authenticated sessions are parked here between
/// calls instead, keyed by everything that decides who the session is.
///
/// Secrets are not part of the key: a session already authenticated is the
/// proof, and a changed password only matters for the next fresh connection.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct PoolKey {
    host: String,
    port: u16,
    user: String,
    auth: String,
    secret_id: Option<String>,
    key_path: Option<String>,
    host_key_fingerprints: Vec<String>,
    /// Two private networks can each have a box at the same address.
    ssh_config_alias: Option<String>,
    known_hosts_name: Option<String>,
    route_digest: Option<String>,
}

impl PoolKey {
    fn of(opts: &SshOptions) -> Self {
        let mut host_key_fingerprints = opts.host_key_fingerprints.clone();
        host_key_fingerprints.sort();
        Self {
            host: opts.host.clone(),
            port: opts.port.unwrap_or(22),
            user: opts.user.clone(),
            auth: opts.auth.clone().unwrap_or_else(|| "auto".to_string()),
            secret_id: opts.secret_id.clone(),
            key_path: opts.key_path.clone(),
            host_key_fingerprints,
            ssh_config_alias: opts.ssh_config_alias.clone(),
            known_hosts_name: opts.known_hosts_name.clone(),
            route_digest: opts.route_digest.clone(),
        }
    }
}

struct IdleSession {
    session: Session,
    parked_at: Instant,
}

static POOL: Mutex<Option<HashMap<PoolKey, Vec<IdleSession>>>> = Mutex::new(None);

/// libssh2 session error codes (libssh2.h) that mean the transport itself is
/// unusable, as opposed to a remote answer such as an SFTP miss or a refused
/// channel. The `ssh2` crate does not re-export the constants.
const LIBSSH2_TRANSPORT_ERRORS: [i32; 9] = [
    -7,  // LIBSSH2_ERROR_SOCKET_SEND
    -8,  // LIBSSH2_ERROR_KEY_EXCHANGE_FAILURE
    -9,  // LIBSSH2_ERROR_TIMEOUT
    -12, // LIBSSH2_ERROR_DECRYPT
    -13, // LIBSSH2_ERROR_SOCKET_DISCONNECT
    -14, // LIBSSH2_ERROR_PROTO
    -30, // LIBSSH2_ERROR_SOCKET_TIMEOUT
    -39, // LIBSSH2_ERROR_BAD_USE
    -43, // LIBSSH2_ERROR_SOCKET_RECV
];

fn transport_failed(sess: &Session) -> bool {
    match ssh2::Error::last_session_error(sess).map(|error| error.code()) {
        Some(ssh2::ErrorCode::Session(code)) => LIBSSH2_TRANSPORT_ERRORS.contains(&code),
        _ => false,
    }
}

fn with_pool<T>(f: impl FnOnce(&mut HashMap<PoolKey, Vec<IdleSession>>) -> T) -> T {
    let mut guard = match POOL.lock() {
        Ok(guard) => guard,
        // A panic while holding the pool lock loses at most parked sessions.
        Err(poisoned) => poisoned.into_inner(),
    };
    let pool = guard.get_or_insert_with(HashMap::new);
    let now = Instant::now();
    pool.retain(|_, idle| {
        idle.retain(|entry| now.duration_since(entry.parked_at) < POOL_IDLE_TTL);
        !idle.is_empty()
    });
    f(pool)
}

fn take_idle(key: &PoolKey) -> Option<Session> {
    with_pool(|pool| pool.get_mut(key).and_then(Vec::pop).map(|entry| entry.session))
}

fn park(key: PoolKey, session: Session) {
    with_pool(|pool| {
        let idle = pool.entry(key).or_default();
        if idle.len() < POOL_MAX_IDLE_PER_TARGET {
            idle.push(IdleSession {
                session,
                parked_at: Instant::now(),
            });
        }
    });
}

/// An authenticated session on loan from the pool. Dropping it parks the
/// session for the next caller unless the transport proved broken.
pub(crate) struct PooledSession {
    session: Option<Session>,
    key: PoolKey,
    /// Whether this session was parked before: a failure on a reused session
    /// may be staleness rather than the remote's answer, and is retried once
    /// on a fresh connection when nothing has been executed yet.
    reused: bool,
    broken: bool,
}

impl PooledSession {
    fn fresh(key: PoolKey, session: Session) -> Self {
        Self {
            session: Some(session),
            key,
            reused: false,
            broken: false,
        }
    }

    /// Whether this session was parked before rather than opened for this call.
    pub(crate) fn is_reused(&self) -> bool {
        self.reused
    }

    /// Mark the transport unusable; the session is closed instead of parked.
    pub(crate) fn poison(&mut self) {
        self.broken = true;
    }

    fn session(&self) -> &Session {
        self.session
            .as_ref()
            .expect("a pooled session is present until drop")
    }
}

impl Deref for PooledSession {
    type Target = Session;

    fn deref(&self) -> &Session {
        self.session()
    }
}

impl Drop for PooledSession {
    fn drop(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        session.set_blocking(true);
        // Discarded rather than parked: anything this loan poisoned, and
        // anything whose last libssh2 error was the socket itself. A session
        // the peer dropped silently shows up as a timeout on its next use,
        // which is that, so it is not handed out a third time.
        if self.broken || transport_failed(&session) {
            return;
        }
        park(self.key.clone(), session);
    }
}

/// An authenticated session for one bounded piece of work: a parked one for
/// this target when there is one, otherwise a new connection.
pub(crate) fn acquire(opts: &SshOptions) -> Result<PooledSession, String> {
    let key = PoolKey::of(opts);
    if let Some(session) = take_idle(&key) {
        return Ok(PooledSession {
            session: Some(session),
            key,
            reused: true,
            broken: false,
        });
    }
    let session = connect(opts)?;
    Ok(PooledSession::fresh(key, session))
}

/// A new connection for this target, bypassing anything parked. For work that
/// hands the session to something that owns it beyond one call.
pub(crate) fn acquire_fresh(opts: &SshOptions) -> Result<PooledSession, String> {
    let key = PoolKey::of(opts);
    let session = connect(opts)?;
    Ok(PooledSession::fresh(key, session))
}

/// The SFTP subsystem on a pooled session, for one bounded piece of work.
/// The subsystem is declared first so it closes before the session is parked.
pub(crate) struct PooledSftp {
    sftp: ssh2::Sftp,
    _session: PooledSession,
}

impl PooledSftp {
    fn open(mut session: PooledSession) -> Result<Self, String> {
        match session.sftp() {
            Ok(sftp) => Ok(Self {
                sftp,
                _session: session,
            }),
            Err(error) => {
                session.poison();
                Err(format!("Open SFTP: {error}"))
            }
        }
    }
}

impl Deref for PooledSftp {
    type Target = ssh2::Sftp;

    fn deref(&self) -> &ssh2::Sftp {
        &self.sftp
    }
}

/// Open SFTP on a pooled session. libssh2 reports every failure to open the
/// subsystem channel as a plain channel failure, including a socket that went
/// away while the session was parked, so the release-time transport check
/// cannot see it. A session that fails here is closed instead of parked, and
/// a reused one is replaced once by a fresh connection: nothing ran remotely.
pub(crate) fn acquire_sftp(opts: &SshOptions) -> Result<PooledSftp, String> {
    let session = acquire(opts)?;
    let reused = session.is_reused();
    match PooledSftp::open(session) {
        Err(_) if reused => PooledSftp::open(acquire_fresh(opts)?),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A parked session belongs to one machine, also where two share an
    /// address behind their own jump hosts.
    #[test]
    fn a_parked_session_is_kept_for_the_machine_it_reached() {
        let key = |alias: &str, name: &str| {
            let opts = serde_json::json!({
                "host": "10.0.0.5", "user": "ops",
                "sshConfigAlias": alias, "knownHostsName": name,
            });
            PoolKey::of(&serde_json::from_value(opts).unwrap())
        };
        assert_eq!(key("db", "site-a"), key("db", "site-a"));
        assert_ne!(key("db", "site-a"), key("db", "site-b"));
        assert_ne!(key("db", "site-a"), key("web", "site-a"));
    }
}
