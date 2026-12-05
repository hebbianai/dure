//! Reaching an SSH endpoint the way `ssh <alias>` reaches it.
//!
//! A Host registered from an `~/.ssh/config` alias can sit behind a jump host
//! (`ProxyJump`, any number of hops) or behind a program (`ProxyCommand`).
//! OpenSSH stays the authority on that route: `ssh -G` resolves the alias each
//! time a connection is dialled, and the proxy OpenSSH itself would start is
//! started here, with its standard input and output on one end of a socket
//! pair. The SSH client runs over the other end, so authentication and the
//! endpoint's pinned host key are exactly what they are for a direct dial.
//!
//! Every hop of a `ProxyJump` route is held to the rule the endpoint is held
//! to: its host key must already be in known_hosts, and nothing may prompt.
//! OpenSSH hands `-F` on to each hop it starts, so one profile that puts
//! `StrictHostKeyChecking yes` and `BatchMode yes` ahead of the user's own
//! configuration covers the whole chain. A `ProxyCommand` is the user's own
//! program and runs as written, as it does under `ssh <alias>`.

#[cfg(unix)]
mod openssh;
#[cfg(unix)]
mod proxy;
#[cfg(not(unix))]
mod unsupported;

use crate::error::SshTransportError;
use crate::session::SshEndpoint;
use std::path::PathBuf;

#[cfg(unix)]
pub use proxy::{ProxyStream, RouteProcess};
#[cfg(not(unix))]
pub use unsupported::{ProxyStream, RouteProcess};

/// How a connection reaches its endpoint.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum SshRoute {
    /// Dial the endpoint's address.
    #[default]
    Direct,
    /// Take the route OpenSSH takes for this config alias.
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
        validate_alias(alias).map_err(|detail| SshTransportError::Route {
            alias: alias.to_string(),
            detail,
        })?;
        Ok(Self::ConfigAlias {
            alias: alias.to_string(),
            openssh,
        })
    }

    /// The stream to `endpoint` when this route runs through a proxy, or
    /// `None` when the caller dials the endpoint's address itself. `user` is
    /// the account the SSH client will authenticate as, which OpenSSH's `%r`
    /// names in a route.
    pub fn open(
        &self,
        endpoint: &SshEndpoint,
        user: &str,
    ) -> Result<Option<ProxyStream>, SshTransportError> {
        let Self::ConfigAlias { alias, openssh } = self else {
            return Ok(None);
        };
        open(openssh, alias, endpoint, user).map_err(|detail| SshTransportError::Route {
            alias: alias.clone(),
            detail,
        })
    }
}

#[cfg(unix)]
fn open(
    openssh: &OpenSsh,
    alias: &str,
    endpoint: &SshEndpoint,
    user: &str,
) -> Result<Option<ProxyStream>, String> {
    openssh::open(openssh, alias, endpoint, user)
}

/// Without a socket pair to hand a proxy, the address is dialled as before
/// and an alias's route is not followed yet (#1216).
#[cfg(not(unix))]
fn open(
    _openssh: &OpenSsh,
    _alias: &str,
    _endpoint: &SshEndpoint,
    _user: &str,
) -> Result<Option<ProxyStream>, String> {
    Ok(None)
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
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("~"), PathBuf::from);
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
}
