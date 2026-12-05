//! Reaching an SSH endpoint the way `ssh <alias>` reaches it.
//!
//! A Host registered from an `~/.ssh/config` alias is resolved by OpenSSH
//! each time a connection is dialled. `ssh -G` names the address, the account,
//! the name the endpoint's host key is pinned under, and the route: a jump
//! host (`ProxyJump`, any number of hops) or a program (`ProxyCommand`).
//! Nothing here parses the user's configuration, so a `Match` block or a
//! wildcard `HostName` resolves exactly as it does for `ssh <alias>`.
//!
//! When the route goes through a proxy, the proxy OpenSSH itself would start
//! is started here, with its standard input and output on one end of a socket
//! pair, and the SSH client runs over the other end. Every connection, direct
//! or proxied, checks the endpoint's host key against its known_hosts pins,
//! and that pin is what guarantees the endpoint whatever the route.
//!
//! The jump hosts Dure starts for `ProxyJump` read a `-F` profile that puts
//! `StrictHostKeyChecking yes` and `BatchMode yes` ahead of the user's own
//! configuration. OpenSSH hands `-F` on to every hop it starts, so each jump
//! host's key must already be known and nothing may prompt. A `ProxyCommand`
//! is the user's own program and runs as written. Dure cannot reach inside
//! it, so for that route the endpoint pin is the guarantee.
//!
//! Starting a proxy needs a Unix socket pair. On other platforms an alias is
//! still resolved, and a direct one is dialled at the address OpenSSH names.
//! A proxied one is refused rather than dialled directly.

mod process;
#[cfg(unix)]
mod proxy;
mod resolve;
#[cfg(not(unix))]
mod unsupported;

use crate::error::SshTransportError;
use crate::session::SshEndpoint;
use std::path::PathBuf;
use std::time::Duration;

#[cfg(unix)]
use proxy::PendingProxy;
#[cfg(unix)]
pub use proxy::{ProxyStream, RouteProcess};
#[cfg(not(unix))]
use unsupported::PendingProxy;
#[cfg(not(unix))]
pub use unsupported::{ProxyStream, RouteProcess};

/// How a connection reaches its endpoint.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum SshRoute {
    /// Dial the endpoint's address.
    #[default]
    Direct,
    /// Go where OpenSSH sends this config alias, the way it sends it.
    ConfigAlias { alias: String, openssh: OpenSsh },
}

impl SshRoute {
    /// The route of a Host: its SSH config alias's when it was registered
    /// from one, read from the user's own OpenSSH configuration.
    pub fn for_config_alias(alias: Option<&str>) -> Result<Self, SshTransportError> {
        match alias {
            None => Ok(Self::Direct),
            Some(alias) => Self::config_alias(alias, OpenSsh::of_user()),
        }
    }

    /// The route `openssh` resolves for `alias`.
    pub fn config_alias(alias: &str, openssh: OpenSsh) -> Result<Self, SshTransportError> {
        validate_alias(alias).map_err(|detail| route_error(alias, detail))?;
        Ok(Self::ConfigAlias {
            alias: alias.to_string(),
            openssh,
        })
    }

    /// Where a connection to a Host registered at `endpoint` for `user` goes.
    /// For a config alias, `ssh -G` decides, and it must answer within `limit`.
    pub fn resolve(
        &self,
        endpoint: &SshEndpoint,
        user: &str,
        limit: Duration,
    ) -> Result<Destination, SshTransportError> {
        match self {
            Self::Direct => Ok(Destination::direct(endpoint.clone(), user)),
            Self::ConfigAlias { alias, openssh } => openssh.resolve(alias, limit),
        }
    }
}

/// The OpenSSH client that resolves and runs a route.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OpenSsh {
    program: PathBuf,
    user_config: PathBuf,
}

impl OpenSsh {
    /// `ssh` from `PATH`, reading the user's `~/.ssh/config` as `ssh` does.
    #[must_use]
    pub fn of_user() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map_or_else(|| PathBuf::from("~"), PathBuf::from);
        Self::new("ssh", home.join(".ssh").join("config"))
    }

    /// A given client and user configuration file, which need not exist.
    #[must_use]
    pub fn new(program: impl Into<PathBuf>, user_config: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            user_config: user_config.into(),
        }
    }

    /// Where `ssh <alias>` goes, as `ssh -G` says within `limit`. A client
    /// that cannot be run, or does not answer, is a refusal: the alias is
    /// never dialled on a guess.
    pub fn resolve(&self, alias: &str, limit: Duration) -> Result<Destination, SshTransportError> {
        validate_alias(alias).map_err(|detail| route_error(alias, detail))?;
        resolve::destination(self, alias, limit).map_err(|detail| route_error(alias, detail))
    }
}

/// Where a connection goes, and how a person makes its host key trusted.
#[derive(Debug)]
pub struct Destination {
    /// The address the SSH client reaches.
    pub endpoint: SshEndpoint,
    /// The account it authenticates as.
    pub user: String,
    /// Where the endpoint's host key is pinned.
    pub known_host: KnownHost,
    proxy: Option<PendingProxy>,
}

impl Destination {
    fn direct(endpoint: SshEndpoint, user: &str) -> Self {
        let enrol = match endpoint.port {
            22 => format!("ssh {}", endpoint.host),
            port => format!("ssh -p {port} {}", endpoint.host),
        };
        Self {
            known_host: KnownHost {
                name: endpoint.host.clone(),
                port: endpoint.port,
                enrol,
            },
            endpoint,
            user: user.to_string(),
            proxy: None,
        }
    }

    /// The proxy the route goes through, as `ProxyJump bastion` or
    /// `ProxyCommand`, or `None` for a direct one.
    #[must_use]
    pub fn proxy(&self) -> Option<&str> {
        self.proxy.as_ref().map(PendingProxy::description)
    }

    /// Why this platform cannot follow the route, if it cannot.
    #[must_use]
    pub fn refusal(&self) -> Option<SshTransportError> {
        self.proxy.as_ref().and_then(PendingProxy::refusal)
    }

    /// The stream to the endpoint: the route's proxy, started, or `None` when
    /// the caller dials `endpoint` itself.
    pub fn open(&mut self) -> Result<Option<ProxyStream>, SshTransportError> {
        self.proxy.take().map(PendingProxy::start).transpose()
    }
}

/// The name OpenSSH looks the endpoint's host key up under.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KnownHost {
    /// The alias's `HostKeyAlias`, otherwise the host name.
    pub name: String,
    pub port: u16,
    /// The command a person runs to see the key and accept it.
    pub enrol: String,
}

impl KnownHost {
    /// The entry name in a known_hosts file: `name`, or `[name]:port`.
    #[must_use]
    pub fn lookup(&self) -> String {
        match self.port {
            22 => self.name.clone(),
            port => format!("[{}]:{port}", self.name),
        }
    }
}

fn route_error(alias: &str, detail: String) -> SshTransportError {
    SshTransportError::Route {
        alias: alias.to_string(),
        detail,
    }
}

/// Longest alias accepted, matching the registered Host's own bound.
const MAX_ALIAS_BYTES: usize = 512;

/// Whether `alias` can be handed to `ssh` as a destination. OpenSSH itself
/// rejects whitespace in one, and a leading `-` would read as an option.
fn validate_alias(alias: &str) -> Result<(), String> {
    if alias.is_empty()
        || alias.len() > MAX_ALIAS_BYTES
        || alias.starts_with('-')
        || alias.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("the alias must be one bounded word that is not an option".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alias_is_one_word_that_cannot_become_an_option() {
        assert!(SshRoute::for_config_alias(Some("db.corp")).is_ok());
        for alias in ["", "-oProxyCommand=x", "two words", "tab\there", "line\n"] {
            let error = SshRoute::for_config_alias(Some(alias)).unwrap_err();
            assert_eq!(error.code(), "hmux_ssh_route_unavailable", "{alias:?}");
        }
        assert!(validate_alias(&"a".repeat(MAX_ALIAS_BYTES + 1)).is_err());
        assert_eq!(SshRoute::for_config_alias(None).unwrap(), SshRoute::Direct);
    }

    #[test]
    fn a_direct_host_is_pinned_and_enrolled_under_its_address() {
        let endpoint = |port| SshEndpoint {
            host: "10.0.0.5".into(),
            port,
        };
        let destination = SshRoute::Direct
            .resolve(&endpoint(2222), "dev", Duration::from_secs(1))
            .unwrap();
        assert_eq!(destination.endpoint, endpoint(2222));
        assert_eq!(destination.user, "dev");
        assert_eq!(destination.known_host.lookup(), "[10.0.0.5]:2222");
        assert_eq!(destination.known_host.enrol, "ssh -p 2222 10.0.0.5");
        assert!(destination.proxy().is_none());
        let standard = Destination::direct(endpoint(22), "dev");
        assert_eq!(standard.known_host.lookup(), "10.0.0.5");
        assert_eq!(standard.known_host.enrol, "ssh 10.0.0.5");
    }
}
