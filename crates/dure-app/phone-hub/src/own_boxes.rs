//! The remote boxes a hub reaches itself over SSH, while no screen is attached
//! (#1246). With the app open, its screen reaches them
//! ([`ScreenBoxes`](crate::screen_link::remote_boxes::ScreenBoxes)).
//!
//! A box is reached only for a phone that asks, and only as the hub is told of
//! it at that moment ([`KnownBoxes`]): one that is gone, that moved, or that
//! nothing may be kept for any more is never dialed from an older answer.
//!
//! # Whom it trusts
//!
//! A Host's key is looked up as the app looks it up, through the one shared rule
//! ([`OpenSsh::locate_saved_machine`]), in the person's own files and in the
//! keys they accepted in Dure. A Host without such a key is refused, never
//! trusted on first use. Nothing here is asked of anybody, and nothing adds a
//! key.
//!
//! # What it never has
//!
//! A password: a box that signs in with one is out of reach here. Nor RSA: this
//! build's SSH has none, so a box known only by an RSA key, or signed in to with
//! one, is too. Each is told by its own [`Unreached`].

use crate::box_access::{BoxAccess, BoxAddress, BoxLogin};
use crate::catalog::remote_entry_from;
use crate::host::{ListedBox, RemoteBoxes, RemoteGateway};
use crate::layout::RemoteHost;
use hmux_ssh_transport::{
    AcceptedKeys, CatalogError, HostKeyPolicy, NotLocated, OpenSsh, SavedAlias, SavedHost,
    SshAuthentication, SshEndpoint, SshExecConfig, SshExecDialer, SshRoute,
    host_key_algorithms_for, list_sessions_over_ssh, list_sessions_with_facts_over_ssh,
};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long resolving a box's route, and reading the keys on the way, may take.
const LOOKUP_LIMIT: Duration = Duration::from_secs(10);

/// The key files a person has under `~/.ssh`, in the order the app tries them.
/// The first there is the one that counts.
const USUAL_KEYS: [&str; 3] = ["id_ed25519", "id_rsa", "id_ecdsa"];

/// How the hub's remote boxes are reached, as it knows now.
pub trait KnownBoxes: Send + Sync {
    /// None for a box nothing is known of, or nothing may be kept for.
    fn access(&self, box_id: &str) -> Option<BoxAccess>;
}

/// Why this hub does not reach a box itself. A phone is told it, so it names no
/// address, account, alias or path: how a box is reached is the hub's alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unreached {
    /// The app did not say how, or it may not be kept any more.
    NotTold,
    /// It signs in with a password, which only the app can read.
    Password,
    /// The only host key on file for it is an RSA one.
    RsaHostKey,
    /// It signs in with an RSA key.
    RsaLogin,
    /// No key file to sign in with could be read.
    NoKeyFile,
    /// No host key is trusted for it, or for a jump host on the way.
    Untrusted,
    /// Its SSH configuration leads nowhere this hub follows.
    Route,
    /// It showed another host key than the trusted one. Nobody signed in.
    OtherHostKey,
    /// It refused the key the hub signs in with.
    LoginRefused,
    /// It could not be reached or did not answer, with the transport's code.
    Failed(&'static str),
}

impl Unreached {
    /// What became of a connection that failed with the transport's `code`.
    fn failed(code: &'static str) -> Self {
        match code {
            "hmux_ssh_host_key_rejected" => Self::OtherHostKey,
            "hmux_ssh_authentication_refused" => Self::LoginRefused,
            code => Self::Failed(code),
        }
    }
}

impl fmt::Display for Unreached {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotTold => "Open Dure on the computer to reach this server",
            Self::Password => {
                "This server signs in with a password. Open Dure on the computer to reach it"
            }
            Self::RsaHostKey => {
                "Only an RSA host key is on file for this server. Open Dure on the computer, or \
                 add an Ed25519 key to the server"
            }
            Self::RsaLogin => {
                "This server is signed in to with an RSA key. Open Dure on the computer, or sign \
                 in with an Ed25519 key"
            }
            Self::NoKeyFile => "The computer could not read the SSH key for this server",
            Self::Untrusted => {
                "The computer trusts no host key for this server yet. Open Dure there and accept it"
            }
            Self::Route => "The computer's SSH config for this server could not be followed",
            Self::OtherHostKey => {
                "This server showed another host key than the one the computer trusts. Open Dure \
                 there to check it"
            }
            Self::LoginRefused => "This server refused the computer's SSH key",
            Self::Failed(code) => {
                return write!(
                    formatter,
                    "The computer could not reach this server ({code})"
                );
            }
        })
    }
}

/// The SSH files of the person this hub runs as.
#[derive(Clone)]
pub struct PersonsSsh {
    openssh: OpenSsh,
    accepted: AcceptedKeys,
    /// Where `~` leads, for a key path and for the [`USUAL_KEYS`].
    home: PathBuf,
}

impl PersonsSsh {
    /// The files in the person's `home`, as the client `ssh` reads them, and the
    /// keys they accepted in the Dure of `dure_home`.
    #[must_use]
    pub fn of(ssh: impl Into<PathBuf>, home: PathBuf, dure_home: &Path) -> Self {
        let openssh = OpenSsh::new(ssh, home.join(".ssh").join("config"));
        Self::new(openssh, AcceptedKeys::at(dure_home.join("ssh")), home)
    }

    /// `openssh` as this person uses it, also trusting the keys they accepted in
    /// Dure, which the folder `accepted` keeps.
    fn new(openssh: OpenSsh, accepted: AcceptedKeys, home: PathBuf) -> Self {
        Self {
            openssh: openssh.with_accepted_keys(accepted.known_hosts()),
            accepted,
            home,
        }
    }

    /// How to open `address`, with the keys its endpoint must offer.
    fn config(&self, address: &BoxAddress, named: bool) -> Result<SshExecConfig, Unreached> {
        let endpoint = SshEndpoint {
            host: address.host.clone(),
            port: address.port,
        };
        let reached = SavedAlias {
            known_as: address.known_hosts_name.as_deref(),
            route_digest: address.route_digest.as_deref(),
        };
        let saved = SavedHost {
            endpoint: &endpoint,
            user: &address.user,
            reached,
            sends_password: false,
        };
        let alias = address.ssh_config_alias.as_deref();
        let located = self
            .openssh
            .locate_saved_machine(saved, alias, LOOKUP_LIMIT)
            .map_err(|failure| match failure {
                NotLocated::Route(_) => Unreached::Route,
                NotLocated::Untrusted { .. } => Unreached::Untrusted,
            })?;
        let jump_host = self
            .openssh
            .untrusted_jump_host(&located.destination, LOOKUP_LIMIT)
            .map_err(|_| Unreached::Route)?;
        if jump_host.is_some() {
            return Err(Unreached::Untrusted);
        }
        // Where it can't be taken out, the person's own key still is the only
        // one that counts for this connection.
        if let Err(error) = self.accepted.retire_superseded(&located.known_host) {
            eprintln!("[phone-hub] A host key Dure kept was not taken out: {error}");
        }
        let keys = located.trusted_keys().map_err(|_| Unreached::Untrusted)?;
        if keys
            .iter()
            .all(|key| host_key_algorithms_for(&key.key_type).is_empty())
        {
            return Err(Unreached::RsaHostKey);
        }
        let host_key = HostKeyPolicy::pinned(keys.iter().map(|key| key.fingerprint.clone()))
            .of_types(keys.iter().map(|key| key.key_type.clone()))
            .enrolled_with(self.openssh.clone());
        let authentication = self.key_file(address, named)?;
        let mut config =
            SshExecConfig::new(endpoint, address.user.clone(), authentication, host_key);
        config.route = SshRoute::for_config_alias(alias, reached, &self.openssh)
            .map_err(|_| Unreached::Route)?;
        Ok(config)
    }

    /// The key `address` is signed in to with: the file it names, which it must
    /// where the Host was added with one (`named`), or the first usual one.
    fn key_file(&self, address: &BoxAddress, named: bool) -> Result<SshAuthentication, Unreached> {
        let path = match &address.key_path {
            Some(path) => self.expanded(path),
            None if named => return Err(Unreached::NoKeyFile),
            None => USUAL_KEYS
                .iter()
                .map(|name| self.home.join(".ssh").join(name))
                .find(|path| path.is_file())
                .ok_or(Unreached::NoKeyFile)?,
        };
        let openssh_pem = std::fs::read_to_string(&path).map_err(|_| Unreached::NoKeyFile)?;
        let key = SshAuthentication::PrivateKey {
            openssh_pem,
            passphrase: None,
        };
        match key.key_type() {
            Some(key_type) if host_key_algorithms_for(&key_type).is_empty() => {
                Err(Unreached::RsaLogin)
            }
            _ => Ok(key),
        }
    }

    fn expanded(&self, path: &str) -> PathBuf {
        match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None if path == "~" => self.home.clone(),
            None => Path::new(path).to_path_buf(),
        }
    }
}

/// The boxes this hub reaches itself.
pub struct OwnBoxes {
    known: Arc<dyn KnownBoxes>,
    ssh: PersonsSsh,
}

impl OwnBoxes {
    #[must_use]
    pub fn new(known: Arc<dyn KnownBoxes>, ssh: PersonsSsh) -> Self {
        Self { known, ssh }
    }

    fn config(&self, host: &RemoteHost) -> Result<SshExecConfig, Unreached> {
        let access = self.known.access(&host.id).ok_or(Unreached::NotTold)?;
        match &access.login {
            BoxLogin::Key(address) => self.ssh.config(address, true),
            BoxLogin::Auto(address) => self.ssh.config(address, false),
            BoxLogin::Password => Err(Unreached::Password),
        }
    }
}

impl RemoteBoxes for OwnBoxes {
    fn catalog(&self, host: &RemoteHost, within: Duration) -> Result<ListedBox, String> {
        let until = Instant::now() + within;
        let left = || until.saturating_duration_since(Instant::now());
        let config = self.config(host).map_err(|why| why.to_string())?;
        let listed = match list_sessions_with_facts_over_ssh(config.clone(), left()) {
            Err(error) if error.is_unsupported_protocol_version() => {
                list_sessions_over_ssh(config, left())
            }
            listed => listed,
        };
        let sessions =
            listed.map_err(|error: CatalogError| Unreached::failed(error.code()).to_string())?;
        Ok(ListedBox::from(
            sessions
                .iter()
                .map(|session| remote_entry_from(session, &host.id, &host.name))
                .collect::<Vec<_>>(),
        ))
    }

    fn gateway(&self, host: &RemoteHost, writable: bool) -> Result<RemoteGateway, String> {
        let config = self.config(host).map_err(|why| why.to_string())?;
        let config = if writable {
            config.with_controller_gateway()
        } else {
            config
        };
        let ssh = SshExecDialer::open_halves(config)
            .map_err(|error| Unreached::failed(error.code()).to_string())?;
        Ok(RemoteGateway {
            reader: Box::new(ssh.reader),
            writer: Box::new(ssh.writer),
            interrupt: ssh.interrupt,
        })
    }
}

#[cfg(test)]
#[path = "own_boxes_tests.rs"]
mod tests;
