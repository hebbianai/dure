//! Reaching an SSH endpoint the way `ssh <alias>` reaches it.
//!
//! A Host registered from an `~/.ssh/config` alias is resolved by OpenSSH
//! each time a connection is dialled. `ssh -G` names the address, the account
//! and the route: a jump host (`ProxyJump`, any number of hops) or a program
//! (`ProxyCommand`). It also names where the endpoint's host key is trusted
//! (`known_host`), which holds for a Host without an alias too.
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

mod known_host;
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

pub use known_host::{ConnectCommand, KnownHost};
#[cfg(unix)]
use proxy::PendingProxy;
#[cfg(unix)]
pub use proxy::{ProxyStream, RouteProcess};
pub use resolve::JumpHost;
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
    /// For a config alias, `ssh -G` decides, and it must answer within
    /// `limit`. Without one nothing is asked, so a client with no OpenSSH of
    /// its own, such as a phone, dials the address it was given.
    pub fn resolve(
        &self,
        endpoint: &SshEndpoint,
        user: &str,
        limit: Duration,
    ) -> Result<Destination, SshTransportError> {
        match self {
            Self::Direct => Ok(Destination::direct(endpoint.clone(), user)),
            Self::ConfigAlias { alias, openssh } => {
                let (destination, _) = openssh.resolve(alias, limit)?;
                destination.still_names(alias, endpoint)?;
                Ok(destination)
            }
        }
    }

    /// The command a person reaches `user` at `endpoint` with over this route.
    #[must_use]
    pub fn connect_command(&self, endpoint: &SshEndpoint, user: &str) -> ConnectCommand {
        match self {
            Self::Direct => ConnectCommand::to_address(endpoint, user),
            Self::ConfigAlias { alias, .. } => ConnectCommand::to_alias(alias),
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
        Self::new("ssh", home_directory().join(".ssh").join("config"))
    }

    /// A given client and user configuration file, which need not exist.
    #[must_use]
    pub fn new(program: impl Into<PathBuf>, user_config: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            user_config: user_config.into(),
        }
    }

    /// Where `ssh <alias>` goes and where its key is trusted, as `ssh -G`
    /// says within `limit`. A client that cannot be run, or does not answer,
    /// is a refusal: the alias is never dialled on a guess.
    pub fn resolve(
        &self,
        alias: &str,
        limit: Duration,
    ) -> Result<(Destination, KnownHost), SshTransportError> {
        validate_alias(alias).map_err(|detail| route_error(alias, detail))?;
        resolve::alias(self, alias, limit).map_err(|detail| route_error(alias, detail))
    }

    /// [`Self::resolve`] for a Host registered at `endpoint` for `user`,
    /// through its alias when it has one. A Host without one is dialled at
    /// that address, and OpenSSH still says where its key is trusted.
    pub fn locate(
        &self,
        endpoint: &SshEndpoint,
        user: &str,
        alias: Option<&str>,
        limit: Duration,
    ) -> Result<(Destination, KnownHost), SshTransportError> {
        if let Some(alias) = alias {
            let (destination, known_host) = self.resolve(alias, limit)?;
            destination.still_names(alias, endpoint)?;
            return Ok((destination, known_host));
        }
        let known_host = validate_word(&endpoint.host)
            .and_then(|()| resolve::address(self, endpoint, user, limit))
            .map_err(|detail| SshTransportError::KnownHosts {
                detail: format!("{}: {detail}", endpoint.host),
            })?;
        Ok((Destination::direct(endpoint.clone(), user), known_host))
    }

    /// Where the key of one of a destination's [`Destination::jump_hosts`] is
    /// trusted, as `ssh -G` says within `limit`.
    pub fn locate_jump_host(
        &self,
        hop: &JumpHost,
        limit: Duration,
    ) -> Result<KnownHost, SshTransportError> {
        resolve::jump_host(self, hop, limit).map_err(|detail| SshTransportError::KnownHosts {
            detail: format!("{}: {detail}", hop.destination),
        })
    }
}

/// Where a connection goes.
#[derive(Debug)]
pub struct Destination {
    /// The address the SSH client reaches.
    pub endpoint: SshEndpoint,
    /// The account it authenticates as.
    pub user: String,
    /// The host name the configuration itself gives, before a search list
    /// completes it.
    configured_host: String,
    proxy: Option<PendingProxy>,
}

impl Destination {
    fn direct(endpoint: SshEndpoint, user: &str) -> Self {
        Self {
            configured_host: endpoint.host.clone(),
            endpoint,
            user: user.to_string(),
            proxy: None,
        }
    }

    /// Refuses an alias the configuration no longer defines. OpenSSH then
    /// takes the alias itself for a host name, and whoever answers to it would
    /// be offered the credentials saved for `registered`.
    fn still_names(&self, alias: &str, registered: &SshEndpoint) -> Result<(), SshTransportError> {
        if self.configured_host.eq_ignore_ascii_case(alias)
            && !registered.host.eq_ignore_ascii_case(alias)
        {
            return Err(route_error(
                alias,
                format!(
                    "the SSH config gives it no address any more, so OpenSSH would connect to a \
                     host named {alias} instead of {}. Restore the alias, or edit the Host to \
                     enter its address by hand",
                    registered.host
                ),
            ));
        }
        Ok(())
    }

    /// The proxy the route goes through, as `ProxyJump bastion` or
    /// `ProxyCommand`, or `None` for a direct one.
    #[must_use]
    pub fn proxy(&self) -> Option<&str> {
        self.proxy.as_ref().map(PendingProxy::description)
    }

    /// The `ProxyJump` hosts on the way, first to last. OpenSSH connects to
    /// them by itself and refuses one whose key is not known yet.
    #[must_use]
    pub fn jump_hosts(&self) -> &[JumpHost] {
        self.proxy.as_ref().map_or(&[], PendingProxy::jump_hosts)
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

fn home_directory() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("~"), PathBuf::from)
}

fn route_error(alias: &str, detail: String) -> SshTransportError {
    SshTransportError::Route {
        alias: alias.to_string(),
        detail,
    }
}

/// Longest alias accepted, matching the registered Host's own bound.
const MAX_ALIAS_BYTES: usize = 512;

fn validate_alias(alias: &str) -> Result<(), String> {
    validate_word(alias).map_err(|reason| format!("the alias {reason}"))
}

/// Whether `word` can be handed to `ssh` as a destination. OpenSSH itself
/// rejects whitespace in one, and a leading `-` would read as an option.
fn validate_word(word: &str) -> Result<(), String> {
    if word.is_empty()
        || word.len() > MAX_ALIAS_BYTES
        || word.starts_with('-')
        || word.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("must be one bounded word that is not an option".into());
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

    fn endpoint(host: &str) -> SshEndpoint {
        SshEndpoint {
            host: host.into(),
            port: 2222,
        }
    }

    #[test]
    fn a_direct_host_is_dialled_at_its_address_without_asking_openssh() {
        let destination = SshRoute::Direct
            .resolve(&endpoint("10.0.0.5"), "dev", Duration::ZERO)
            .unwrap();
        assert_eq!(destination.endpoint, endpoint("10.0.0.5"));
        assert_eq!(destination.user, "dev");
        assert!(destination.proxy().is_none());
    }

    #[test]
    fn an_alias_the_config_lost_is_not_dialled_as_a_host_name() {
        // What `ssh -G db.corp` answers once nothing defines the alias.
        let lost = Destination::direct(endpoint("db.corp"), "dev");
        let error = lost
            .still_names("DB.Corp", &endpoint("10.0.0.5"))
            .unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_route_unavailable");
        assert!(error.to_string().contains("instead of 10.0.0.5"), "{error}");
        // An alias that never had another address keeps working.
        assert!(lost.still_names("db.corp", &endpoint("db.corp")).is_ok());
        let found = Destination::direct(endpoint("10.0.0.9"), "dev");
        assert!(found.still_names("db.corp", &endpoint("10.0.0.5")).is_ok());
    }
}
