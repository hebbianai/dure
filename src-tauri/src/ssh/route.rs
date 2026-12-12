//! Where a libssh2 session goes, the stream it runs over, and the keys it
//! must be offered.
//!
//! A Host registered from an SSH config alias goes where `ssh -G <alias>`
//! says, through the alias's route (`hmux_ssh_transport::SshRoute`). Any other
//! Host is dialled at its address. Either way the endpoint's key is pinned:
//! to the fingerprints the request carries, or, when it carries none, to the
//! keys OpenSSH trusts for it (`super::known_hosts`).

use super::known_hosts;
use super::SshOptions;
use hmux_ssh_transport::{
    ask_for_known_types_first, ConnectCommand, Destination, KnownHost, OpenSsh, RouteProcess,
    SavedHost, SshEndpoint, SshTransportError,
};
use serde::{Deserialize, Serialize};
use ssh2::Session;
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// How long dialling, and resolving an alias before it, may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The host key algorithms libssh2 is asked to use, best first.
const HOST_KEY_PREFERENCE: [&str; 6] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "rsa-sha2-512",
    "rsa-sha2-256",
];

/// The Host a request describes, which logs in with `auth`.
pub(crate) fn saved_host<'a>(
    endpoint: &'a SshEndpoint,
    user: &'a str,
    auth: Option<&str>,
) -> SavedHost<'a> {
    SavedHost {
        endpoint,
        user,
        sends_password: auth == Some("password"),
    }
}

/// The OpenSSH client a connection is resolved and pinned with.
pub(crate) struct Local {
    pub(crate) openssh: OpenSsh,
}

/// Where a Host goes now.
struct Located {
    destination: Destination,
    known_host: KnownHost,
    /// The keys that tell the machine the Host was saved with, where its alias
    /// leads to another address of that.
    same_machine: Option<Vec<String>>,
}

impl Local {
    pub(crate) fn of_user() -> Self {
        Self {
            openssh: OpenSsh::of_user(),
        }
    }

    /// Where a Host goes, and where OpenSSH trusts its key. An alias that
    /// leads to another machine than the Host was saved with is refused until
    /// the person has seen that: agents run on the saved one, and login files
    /// are copied to the one that is reached.
    fn locate(
        &self,
        saved: SavedHost<'_>,
        ssh_config_alias: Option<&str>,
    ) -> Result<Located, String> {
        let (destination, known_host) = self
            .openssh
            .locate(saved, ssh_config_alias, CONNECT_TIMEOUT)
            .map_err(|error| error.to_string())?;
        let mut same_machine = None;
        if let Some(alias) = ssh_config_alias.filter(|_| !destination.is_where_saved(saved)) {
            let keys = self.keys_of_saved_machine(saved, alias, &known_host)?;
            if keys.is_empty() {
                return Err(destination.moved(alias, saved).to_string());
            }
            same_machine = Some(keys);
        }
        Ok(Located {
            destination,
            known_host,
            same_machine,
        })
    }

    /// The keys trusted for `now` that are trusted for the saved address too,
    /// or were trusted for the alias while it led there. The machine that
    /// answers with one of them is the one the Host was saved with. What the
    /// configuration says is not enough, also not a `HostKeyAlias`. Fails for
    /// a machine whose key is not trusted at all, with the way to enrol it.
    fn keys_of_saved_machine(
        &self,
        saved: SavedHost<'_>,
        alias: &str,
        now: &KnownHost,
    ) -> Result<Vec<String>, String> {
        let mut keys = known_hosts::fingerprints(now)?;
        let mut saved_keys = known_hosts::trusted_where_saved(saved, alias);
        if let Ok((_, known_host)) = self.openssh.locate(saved, None, CONNECT_TIMEOUT) {
            saved_keys.extend(known_hosts::fingerprints(&known_host).unwrap_or_default());
        }
        keys.retain(|key| saved_keys.contains(key));
        Ok(keys)
    }

    /// The keys the endpoint must offer, when `ssh` can get that far. A jump
    /// host `ssh` would refuse is named first, with the command that enrols
    /// it: neither Dure nor the endpoint's own command gets past it.
    fn pins(
        &self,
        saved: SavedHost<'_>,
        ssh_config_alias: Option<&str>,
        located: &Located,
    ) -> Result<Vec<String>, String> {
        for hop in located.destination.jump_hosts() {
            let jump_host = self
                .openssh
                .locate_jump_host(hop, CONNECT_TIMEOUT)
                .map_err(|error| error.to_string())?;
            known_hosts::require_known_jump_host(&jump_host)?;
        }
        if let Some(keys) = &located.same_machine {
            return Ok(keys.clone());
        }
        let pins = known_hosts::fingerprints(&located.known_host)?;
        if let Some(alias) = ssh_config_alias {
            known_hosts::remember_where_saved(saved, alias, &pins);
        }
        Ok(pins)
    }

    /// The keys a Host's endpoint must offer. The russh trust command and
    /// every libssh2 connection that carries no fingerprints both take this
    /// one lookup, so a Host trusted for remote Hmux is trusted here too.
    #[cfg(not(windows))]
    pub(crate) fn host_fingerprints(
        &self,
        saved: SavedHost<'_>,
        ssh_config_alias: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let located = self.locate(saved, ssh_config_alias)?;
        self.pins(saved, ssh_config_alias, &located)
    }
}

/// What a session was given: its stream's route, the keys its endpoint must
/// offer, and the account to authenticate as.
pub(super) struct Attached {
    proxy: Option<RouteProcess>,
    target: String,
    pins: Vec<String>,
    connect: ConnectCommand,
    user: String,
}

impl Attached {
    /// `failure`, with what the route's proxy said, when the stream is one.
    pub(super) fn explain(&self, failure: String) -> String {
        match &self.proxy {
            Some(proxy) => proxy.explain(failure),
            None => failure,
        }
    }

    /// Refuses an endpoint whose key is not pinned.
    pub(super) fn verify(&self, session: &Session) -> Result<(), String> {
        let (key, _) = session
            .host_key()
            .ok_or_else(|| "ssh host key is unavailable after handshake".to_string())?;
        let fingerprint = super::host_key_fingerprint(key);
        if self.pins.contains(&fingerprint) {
            return Ok(());
        }
        let rejected = SshTransportError::HostKeyRejected {
            target: self.target.clone(),
            fingerprint,
            connect: Some(self.connect.clone()),
        };
        Err(format!("ssh host key rejected: {rejected}"))
    }

    pub(super) fn user(&self) -> &str {
        &self.user
    }
}

/// Gives `session` its stream, the Host's route when it has one, and the order
/// to ask for host keys in. Nothing is dialled for a Host whose key is not
/// pinned.
pub(super) fn attach(
    session: &mut Session,
    opts: &SshOptions,
    local: &Local,
) -> Result<Attached, String> {
    let endpoint = SshEndpoint {
        host: opts.host.clone(),
        port: opts.port.unwrap_or(22),
    };
    let saved = saved_host(&endpoint, &opts.user, opts.auth.as_deref());
    let alias = opts.ssh_config_alias.as_deref();
    let located = local.locate(saved, alias)?;
    let pins = if opts.host_key_fingerprints.is_empty() {
        local.pins(saved, alias, &located)?
    } else {
        opts.host_key_fingerprints.clone()
    };
    let mut preference = HOST_KEY_PREFERENCE;
    let Located {
        mut destination,
        known_host,
        ..
    } = located;
    let known_types = known_hosts::types_of(&pins, || {
        // Only to learn the types: a Host with none keeps the usual order.
        let _ = known_hosts::fingerprints(&known_host);
    });
    ask_for_known_types_first(&mut preference, &known_types);
    session
        .method_pref(ssh2::MethodType::HostKey, &preference.join(","))
        .map_err(|error| format!("host key preference: {error}"))?;
    let proxy = match destination.open().map_err(|error| error.to_string())? {
        Some(proxy) => {
            let process = proxy.process();
            session.set_tcp_stream(proxy);
            Some(process)
        }
        None => {
            session.set_tcp_stream(dial(&destination.endpoint)?);
            None
        }
    };
    Ok(Attached {
        proxy,
        target: format!(
            "{}:{}",
            destination.endpoint.host, destination.endpoint.port
        ),
        pins,
        connect: known_host.connect,
        user: destination.user,
    })
}

/// The first address of the endpoint's name that answers, tried in turn as
/// `ssh` tries them, all within one limit.
fn dial(endpoint: &SshEndpoint) -> Result<TcpStream, String> {
    use std::net::ToSocketAddrs;
    let SshEndpoint { host, port } = endpoint;
    let addresses = (host.as_str(), *port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve {host}:{port}: {e}"))?;
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut failure = "no address".to_string();
    for address in addresses {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&address, left) {
            Ok(tcp) => {
                tcp.set_nodelay(true).ok();
                return Ok(tcp);
            }
            Err(error) => failure = error.to_string(),
        }
    }
    Err(format!("connect {host}:{port}: {failure}"))
}

/// The Host an alias is looked up for, as it is saved.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SshConfigAliasHost {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) user: String,
    pub(super) auth: String,
}

/// What a Host that follows an alias is saved with.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SshConfigAliasRoute {
    /// The address, port and account `ssh -G` names.
    host: String,
    port: u16,
    user: String,
    /// Whether connections to the saved Host go there ([`Local::locate`]), or
    /// wait until the person has saved that address.
    accepted: bool,
    /// What `ssh -G` says about an alias the configuration lost since the Host
    /// was saved, for the log.
    lost: Option<String>,
    /// The proxy it goes through, as `ProxyJump bastion` or `ProxyCommand`.
    route: Option<String>,
    /// Why Dure cannot follow that route on this platform.
    refusal: Option<String>,
}

impl Local {
    /// Where `alias` leads now, for a Host that is being saved, or for one
    /// that is already.
    pub(super) fn alias_route(
        &self,
        alias: &str,
        saved: Option<&SshConfigAliasHost>,
    ) -> Result<SshConfigAliasRoute, SshTransportError> {
        let (destination, _) = self.openssh.resolve(alias, CONNECT_TIMEOUT)?;
        let host = destination.configured.host.clone();
        let lost = saved
            .filter(|saved| destination.require_defined(alias, &saved.host).is_err())
            .map(|saved| {
                format!(
                    "`ssh -G {alias}` names the host {host}, and the Host was saved with {}",
                    saved.host
                )
            });
        let accepted = saved.is_none_or(|saved| {
            let endpoint = SshEndpoint {
                host: saved.host.clone(),
                port: saved.port,
            };
            let host = saved_host(&endpoint, &saved.user, Some(&saved.auth));
            destination.is_where_saved(host) || self.locate(host, Some(alias)).is_ok()
        });
        Ok(SshConfigAliasRoute {
            host,
            port: destination.configured.port,
            user: destination.user.clone(),
            accepted,
            lost,
            route: destination.proxy().map(str::to_string),
            refusal: destination.refusal().map(|error| error.to_string()),
        })
    }
}

/// Resolves `alias` the way a connection to it will, so a Host is saved with
/// the address it really uses, and not at all for a route this platform
/// refuses or an alias OpenSSH cannot resolve.
#[tauri::command]
pub(crate) async fn ssh_config_alias_route(
    alias: String,
    saved: Option<SshConfigAliasHost>,
) -> Result<SshConfigAliasRoute, String> {
    tauri::async_runtime::spawn_blocking(move || {
        Local::of_user()
            .alias_route(&alias, saved.as_ref())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("ssh_config_alias_route_task_failed: {error}"))?
}
