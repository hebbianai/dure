//! How a hub reaches a remote box itself, once its screen is gone (#1246).
//!
//! The screen reaches its remote boxes with what their SSH Hosts were added
//! with ([`SshAccess`](crate::layout::SshAccess)). A hub another process hosts
//! is told each box by its id and name in the layout, and, beside it, how to
//! reach the box, as this module says it. That is for the hub alone: nothing a
//! phone is sent is made of these types.
//!
//! No secret is among the fields, and no name of one. A box that signs in with
//! a password, which only the screen can read, is told by that fact alone.

use crate::layout::{RemoteHost, SidebarLayout, SshAccess};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

/// One remote box, by its id in the layout, and how it signs in.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct BoxAccess {
    pub id: String,
    #[serde(flatten)]
    pub login: BoxLogin,
}

/// How a box signs in, as its SSH Host was added.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "auth", rename_all = "snake_case")]
pub enum BoxLogin {
    /// With the key file it names.
    Key(BoxAddress),
    /// With the key file it names, or one of the person's usual ones.
    Auto(BoxAddress),
    /// With a password the screen keeps. A hub never reaches it.
    Password,
}

/// Where a box is, and the key file it signs in with.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct BoxAddress {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_path: Option<String>,
    /// The SSH config alias whose route reaches it, when it came from one.
    pub ssh_config_alias: Option<String>,
    /// The known_hosts name of the machine it led to when the Host was saved.
    pub known_hosts_name: Option<String>,
    /// How the alias reached that machine then, as an opaque digest.
    pub route_digest: Option<String>,
}

/// The id and the kind of login alone: an address, an account or a path never
/// reaches a log through these types.
impl fmt::Debug for BoxAccess {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "BoxAccess({}, {:?})", self.id, self.login)
    }
}

impl fmt::Debug for BoxLogin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Key(_) => "key",
            Self::Auto(_) => "auto",
            Self::Password => "password",
        })
    }
}

impl fmt::Debug for BoxAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BoxAddress(..)")
    }
}

impl BoxAccess {
    /// How `host` is reached, as the screen published it. None for one the
    /// screen says no access of, or signs in to in a way this does not know.
    fn of(host: &RemoteHost) -> Option<Self> {
        let ssh = host.ssh.as_ref()?;
        let address = || BoxAddress {
            host: ssh.host.clone(),
            port: ssh.port,
            user: ssh.user.clone(),
            key_path: ssh.key_path.clone(),
            ssh_config_alias: ssh.ssh_config_alias.clone(),
            known_hosts_name: ssh.known_hosts_name.clone(),
            route_digest: ssh.route_digest.clone(),
        };
        let login = match ssh.auth.as_str() {
            "key" => BoxLogin::Key(address()),
            "auto" => BoxLogin::Auto(address()),
            "password" => BoxLogin::Password,
            _ => return None,
        };
        Some(Self {
            id: host.id.clone(),
            login,
        })
    }

    /// The same as a Host carries it, without a secret. None where it is reached
    /// with one.
    pub(crate) fn as_ssh(&self) -> Option<SshAccess> {
        let (auth, address) = match &self.login {
            BoxLogin::Key(address) => ("key", address),
            BoxLogin::Auto(address) => ("auto", address),
            BoxLogin::Password => return None,
        };
        Some(SshAccess {
            host: address.host.clone(),
            port: address.port,
            user: address.user.clone(),
            auth: auth.to_string(),
            secret_id: None,
            key_path: address.key_path.clone(),
            ssh_config_alias: address.ssh_config_alias.clone(),
            known_hosts_name: address.known_hosts_name.clone(),
            route_digest: address.route_digest.clone(),
        })
    }

    /// How each remote box of `layout` is reached.
    #[must_use]
    pub fn of_layout(layout: &SidebarLayout) -> Vec<Self> {
        layout.remote_hosts.iter().filter_map(Self::of).collect()
    }
}

/// Reads a list of boxes, leaving out one this hub can't read: a later screen
/// may sign in to a box in a way it does not know, and the layout beside the
/// list is still good.
pub fn readable<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<BoxAccess>, D::Error> {
    let boxes = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(boxes
        .into_iter()
        .filter_map(|one| serde_json::from_value(one).ok())
        .collect())
}

#[cfg(test)]
#[path = "box_access_tests.rs"]
mod tests;
