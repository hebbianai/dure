//! Where a libssh2 session goes, the stream it runs over, and the keys it
//! must be offered.
//!
//! A Host registered from an SSH config alias goes where `ssh -G <alias>`
//! says, through the alias's route (`hmux_ssh_transport::SshRoute`). Any other
//! Host is dialled at its address. Either way the endpoint's key is pinned:
//! to the fingerprints the request carries, or, when it carries none, to the
//! keys known_hosts holds under the name OpenSSH uses (`super::known_hosts`).

use super::known_hosts;
use super::SshOptions;
use hmux_ssh_transport::{Destination, OpenSsh, RouteProcess, SshEndpoint, SshRoute};
use serde::Serialize;
use ssh2::Session;
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

/// How long dialling, and resolving an alias before it, may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The OpenSSH client and home a connection is resolved and pinned with.
pub(crate) struct Local {
    pub(super) openssh: OpenSsh,
    pub(super) home: PathBuf,
}

impl Local {
    pub(crate) fn of_user() -> Result<Self, String> {
        Ok(Self {
            openssh: OpenSsh::of_user(),
            home: dirs::home_dir().ok_or_else(|| {
                "remote_hmux_host_untrusted: home directory is unavailable".to_string()
            })?,
        })
    }

    /// Where a Host registered at `endpoint` goes, through its alias when it
    /// has one.
    pub(super) fn resolve(
        &self,
        endpoint: &SshEndpoint,
        user: &str,
        ssh_config_alias: Option<&str>,
    ) -> Result<Destination, String> {
        let route = match ssh_config_alias {
            None => SshRoute::Direct,
            Some(alias) => SshRoute::config_alias(alias, self.openssh.clone())
                .map_err(|error| error.to_string())?,
        };
        route
            .resolve(endpoint, user, CONNECT_TIMEOUT)
            .map_err(|error| error.to_string())
    }

    /// The keys a Host's endpoint must offer. The russh trust command and
    /// every libssh2 connection that carries no fingerprints both take this
    /// one lookup, so a Host trusted for remote Hmux is trusted here too.
    #[cfg(not(windows))]
    pub(super) fn host_fingerprints(
        &self,
        endpoint: &SshEndpoint,
        ssh_config_alias: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let destination = self.resolve(endpoint, "", ssh_config_alias)?;
        self.pins(&destination)
    }

    fn pins(&self, destination: &Destination) -> Result<Vec<String>, String> {
        known_hosts::fingerprints_in(&destination.known_host, &self.home)
    }
}

/// What a session was given: its stream's route, the keys its endpoint must
/// offer, and the account to authenticate as.
pub(super) struct Attached {
    proxy: Option<RouteProcess>,
    pins: Vec<String>,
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
            Ok(())
        } else {
            Err(format!(
                "ssh host key rejected: {fingerprint} is not registered"
            ))
        }
    }

    pub(super) fn user(&self) -> &str {
        &self.user
    }
}

/// Gives `session` its stream: the Host's route when it has one. Nothing is
/// dialled for a Host whose key is not pinned.
pub(super) fn attach(
    session: &mut Session,
    opts: &SshOptions,
    local: &Local,
) -> Result<Attached, String> {
    let endpoint = SshEndpoint {
        host: opts.host.clone(),
        port: opts.port.unwrap_or(22),
    };
    let mut destination = local.resolve(&endpoint, &opts.user, opts.ssh_config_alias.as_deref())?;
    let pins = if opts.host_key_fingerprints.is_empty() {
        local.pins(&destination)?
    } else {
        opts.host_key_fingerprints.clone()
    };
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
        pins,
        user: destination.user,
    })
}

fn dial(endpoint: &SshEndpoint) -> Result<TcpStream, String> {
    use std::net::ToSocketAddrs;
    let addr = format!("{}:{}", endpoint.host, endpoint.port);
    let address = match addr.parse() {
        Ok(address) => address,
        Err(_) => addr
            .to_socket_addrs()
            .map_err(|e| format!("resolve {addr}: {e}"))?
            .next()
            .ok_or_else(|| format!("resolve {addr}: no address"))?,
    };
    let tcp = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)
        .map_err(|e| format!("connect {addr}: {e}"))?;
    tcp.set_nodelay(true).ok();
    Ok(tcp)
}

/// What registration needs to know about an alias before saving it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SshConfigAliasRoute {
    /// The proxy it goes through, as `ProxyJump bastion` or `ProxyCommand`.
    route: Option<String>,
    /// Why Dure cannot follow that route on this platform.
    refusal: Option<String>,
}

/// Resolves `alias` the way a connection to it will, so a Host is not saved
/// for a route this platform refuses or an alias OpenSSH cannot resolve.
#[tauri::command]
pub(crate) async fn ssh_config_alias_route(alias: String) -> Result<SshConfigAliasRoute, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let destination = OpenSsh::of_user()
            .resolve(&alias, CONNECT_TIMEOUT)
            .map_err(|error| error.to_string())?;
        Ok(SshConfigAliasRoute {
            route: destination.proxy().map(str::to_string),
            refusal: destination.refusal().map(|error| error.to_string()),
        })
    })
    .await
    .map_err(|error| format!("ssh_config_alias_route_task_failed: {error}"))?
}
