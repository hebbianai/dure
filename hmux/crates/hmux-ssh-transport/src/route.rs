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
//! A Host is saved with an address and an account ([`SavedHost`]), and with
//! how its alias reached the machine there ([`RouteDigest`]). When the
//! configuration leads to another address since, a Host that logs in with a
//! password, or as another user, is refused until the person has seen the new
//! address and saved it. One that logs in with an agent or a key may go to
//! another address of the same machine, and any Host may reach its saved
//! address by another route. Either way it must be the same machine: the one
//! whose key was presented where the Host was saved ([`Place::presented`]).
//! Before one was, only known_hosts can tell, and only the files the Host was
//! saved with. [`OpenSsh::locate_saved_machine`] holds to all of that and gives
//! the pins.
//!
//! When the route goes through a proxy, the proxy OpenSSH itself would start
//! is started here, with its standard input and output on one end of a socket
//! pair, and the SSH client runs over the other end. Every connection, direct
//! or proxied, checks the endpoint's host key against its known_hosts pins,
//! and that pin is what guarantees the endpoint whatever the route.
//!
//! The jump hosts of a `ProxyJump` are each an `ssh` of its own (`chain`) that
//! reads a `-F` profile with `StrictHostKeyChecking yes` and `BatchMode yes`
//! ahead of the user's own configuration, and keepalives after it. So each jump
//! host's key must already be known, nothing may prompt, and a hop whose server
//! stops answering ends in about a minute unless the configuration sets its own
//! `ServerAlive*`. Each hop's log tells where a route stopped and why
//! (`hop_log`). A `ProxyCommand` is
//! the user's own program and runs as written. Dure cannot reach inside it,
//! so for that route the endpoint pin is the guarantee, and only the endpoint's
//! own connection notices a link that went quiet.
//!
//! Starting a proxy needs a Unix socket pair. On other platforms an alias is
//! still resolved, and a direct one is dialled at the address OpenSSH names.
//! A proxied one is refused rather than dialled directly.

mod accepted;
#[cfg(unix)]
mod chain;
mod digest;
#[cfg(unix)]
mod hop_log;
mod known_host;
mod located;
mod presented;
mod process;
#[cfg(unix)]
mod proxy;
mod rejected;
mod resolve;
#[cfg(unix)]
mod stdio;
mod trusted;
#[cfg(not(unix))]
mod unsupported;
mod worded;

use crate::error::SshTransportError;
use crate::session::SshEndpoint;
use serde::Serialize;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use accepted::{AcceptedKeys, AcceptedKeysLock};
pub use digest::RouteDigest;
pub(crate) use known_host::name_of;
pub use known_host::{ConnectCommand, KnownHost, OnFile, OtherHostKey};
pub use located::{Located, NotLocated};
pub use presented::{LearnedRoute, Place, Presentation, tell_learned_routes_to};

#[cfg(unix)]
use proxy::PendingProxy;
#[cfg(unix)]
pub(crate) use proxy::{ProxyStream, RouteProcess};
#[cfg(unix)]
pub use proxy::{RouteFolders, end_routes};
pub(crate) use rejected::keep_rejected;
pub use rejected::{RejectedKey, RejectedKeyReport, ShownKey, report_rejected_keys_to};
#[cfg(windows)]
pub use resolve::computers_config;
pub use resolve::{JumpHost, PrintedConfig};
#[cfg(unix)]
pub use stdio::{Joined, Joint, Stopper};
pub use trusted::filed_in;
pub use trusted::{
    HostKey, Untrusted, forget_known_host_lookups, trusted_fingerprints, trusted_keys, types_of,
};
#[cfg(not(unix))]
use unsupported::PendingProxy;
#[cfg(not(unix))]
pub(crate) use unsupported::ProxyStream;

/// How a connection reaches its endpoint.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum SshRoute {
    /// Dial the endpoint's address.
    #[default]
    Direct,
    /// Go where OpenSSH sends this config alias, the way it sends it, for a
    /// Host saved with the known_hosts name `known_as` and the
    /// [`RouteDigest`] text `route_digest`.
    ConfigAlias {
        alias: String,
        known_as: Option<String>,
        route_digest: Option<String>,
        openssh: OpenSsh,
    },
    /// Take only the way there from this config alias, for a connection whose
    /// pinned keys alone tell the machine: a backend profile's. Every jump
    /// host on the way is checked before any of them is reached.
    ///
    /// Nothing is saved about the machine the alias led to: no known_hosts
    /// name and no route digest. The pinned keys tell it instead. They are
    /// the keys the app trusted for the Host when it pinned them, and nothing
    /// adds a key to them afterwards, so any other machine is refused before
    /// a login, whatever route the alias takes now. A changed route can then
    /// only delay or refuse a connection. Where the name holds a pool of
    /// machines' keys, every one of them was pinned, and any of them is
    /// accepted, as it is for a profile that dials that name directly. The
    /// route's own checks still hold: an alias the configuration lost is
    /// refused, and so is one that names another account.
    PinnedAlias { alias: String, openssh: OpenSsh },
}

impl SshRoute {
    /// The route of a Host: the one `openssh` resolves for its SSH config
    /// alias when it follows one.
    pub fn for_config_alias(
        alias: Option<&str>,
        saved: SavedAlias<'_>,
        openssh: &OpenSsh,
    ) -> Result<Self, SshTransportError> {
        match alias {
            None => Ok(Self::Direct),
            Some(alias) => Self::config_alias(alias, saved, openssh.clone()),
        }
    }

    /// The route `openssh` resolves for `alias`, for a Host saved with what
    /// `saved` says about the machine there.
    pub fn config_alias(
        alias: &str,
        saved: SavedAlias<'_>,
        openssh: OpenSsh,
    ) -> Result<Self, SshTransportError> {
        validate_alias(alias).map_err(|detail| route_error(alias, detail))?;
        Ok(Self::ConfigAlias {
            alias: alias.to_string(),
            known_as: saved.known_as.map(str::to_string),
            route_digest: saved.route_digest.map(str::to_string),
            openssh,
        })
    }

    /// The way `openssh` takes to `alias`, for a connection whose pinned keys
    /// alone tell the machine ([`Self::PinnedAlias`]).
    pub fn pinned_alias(alias: &str, openssh: OpenSsh) -> Result<Self, SshTransportError> {
        validate_alias(alias).map_err(|detail| route_error(alias, detail))?;
        Ok(Self::PinnedAlias {
            alias: alias.to_string(),
            openssh,
        })
    }

    /// What a Host that follows an alias saved about the machine it led to.
    #[must_use]
    pub fn saved(&self) -> SavedAlias<'_> {
        match self {
            Self::Direct | Self::PinnedAlias { .. } => SavedAlias::default(),
            Self::ConfigAlias {
                known_as,
                route_digest,
                ..
            } => SavedAlias {
                known_as: known_as.as_deref(),
                route_digest: route_digest.as_deref(),
            },
        }
    }

    /// The config alias the route follows.
    #[must_use]
    pub fn alias(&self) -> Option<&str> {
        match self {
            Self::Direct => None,
            Self::ConfigAlias { alias, .. } | Self::PinnedAlias { alias, .. } => Some(alias),
        }
    }

    /// Where a connection to the Host `saved` goes. For a config alias,
    /// `ssh -G` decides, and it must answer within `limit`. Without one
    /// nothing is asked, so a client with no OpenSSH of its own, such as a
    /// phone, dials the address it was given.
    pub fn resolve(
        &self,
        saved: SavedHost<'_>,
        limit: Duration,
    ) -> Result<Destination, SshTransportError> {
        match self {
            Self::Direct => Ok(Destination::direct(saved.endpoint.clone(), saved.user)),
            Self::ConfigAlias { alias, openssh, .. } => {
                let (destination, _) = openssh.resolve(alias, limit)?;
                destination.require_saved(alias, saved)?;
                Ok(destination)
            }
            Self::PinnedAlias { alias, openssh } => {
                let deadline = Instant::now() + limit;
                saved.require_words(alias)?;
                let (destination, _) = openssh.resolve(alias, limit)?;
                destination.require_saved(alias, saved)?;
                let left = deadline.saturating_duration_since(Instant::now());
                if let Some(untrusted) = openssh.untrusted_jump_host(&destination, left)? {
                    let UntrustedJumpHost {
                        name,
                        known_host,
                        why,
                    } = untrusted;
                    let reason = why.reason(&format!("the jump host {name}"), &known_host);
                    return Err(SshTransportError::JumpHostUntrusted { name, reason });
                }
                Ok(destination)
            }
        }
    }
}

/// What a Host that follows an alias saved about the machine the alias led to.
/// A Host saved before Dure kept one of them has none of it.
#[derive(Clone, Copy, Debug, Default)]
pub struct SavedAlias<'a> {
    /// The known_hosts name its key was filed under. The same address can
    /// stand for another machine behind another jump host.
    pub known_as: Option<&'a str>,
    /// How the alias reached it, as [`RouteDigest`] text.
    pub route_digest: Option<&'a str>,
}

/// What a Host was saved with.
#[derive(Clone, Copy, Debug)]
pub struct SavedHost<'a> {
    pub endpoint: &'a SshEndpoint,
    pub user: &'a str,
    /// What it saved about the machine its SSH config alias led to.
    pub reached: SavedAlias<'a>,
    /// Whether it logs in with a password, which the machine it reaches
    /// receives.
    pub sends_password: bool,
}

impl SavedHost<'_> {
    /// The known_hosts name of the machine it was saved with.
    #[must_use]
    pub fn name(&self) -> String {
        self.reached.known_as.map_or_else(
            || known_host::name_of(&self.endpoint.host, self.endpoint.port),
            str::to_string,
        )
    }

    /// Refuses a saved address or account that `ssh` would read as an option
    /// or a shell would act on, and a port no server has, for a Host that
    /// follows `alias`, before any of them is put in a command.
    fn require_words(&self, alias: &str) -> Result<(), SshTransportError> {
        validate_word(&self.endpoint.host)
            .map_err(|reason| format!("the saved address {reason}"))
            .and_then(|()| validate_user(self.user))
            .and_then(|()| match self.endpoint.port {
                0 => Err("the saved port must not be 0".to_string()),
                _ => Ok(()),
            })
            .map_err(|detail| route_error(alias, detail))
    }

    /// Where `alias` led when the Host was saved.
    #[must_use]
    pub fn place(&self, alias: &str) -> Place {
        let route_digest = self.reached.route_digest.map(str::to_string);
        Place::new(alias, self.user, self.endpoint, self.name(), route_digest)
    }
}

/// The OpenSSH client that resolves and runs a route.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OpenSsh {
    program: PathBuf,
    user_config: PathBuf,
    accepted_keys: Option<PathBuf>,
    #[cfg(windows)]
    leaves_out_computers_config: bool,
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
            accepted_keys: None,
            #[cfg(windows)]
            leaves_out_computers_config: false,
        }
    }

    /// The same client, reading the person's config alone and not the
    /// computer's ([`computers_config`]).
    #[cfg(windows)]
    #[must_use]
    pub fn without_the_computers_config(mut self) -> Self {
        self.leaves_out_computers_config = true;
        self
    }

    /// The same client, also trusting the keys a person accepted in Dure,
    /// which `file` keeps in known_hosts form, for the Hosts it reaches
    /// itself ([`KnownHost::accepted_in_dure`]).
    #[must_use]
    pub fn with_accepted_keys(mut self, file: impl Into<PathBuf>) -> Self {
        self.accepted_keys = Some(file.into());
        self
    }

    /// Dure's file of keys a person accepted, where this client trusts them.
    #[must_use]
    pub fn accepted_keys(&self) -> Option<&Path> {
        self.accepted_keys.as_deref()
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

    /// [`Self::resolve`] for the Host `saved`, through its alias when it has
    /// one. A Host without one is dialled at its address, and OpenSSH still
    /// says where its key is trusted. Where a destination is not the saved one
    /// ([`Destination::is_where_saved`]), the caller makes sure that it is the
    /// same machine, as [`Self::locate_saved_machine`] does.
    pub fn locate(
        &self,
        saved: SavedHost<'_>,
        alias: Option<&str>,
        limit: Duration,
    ) -> Result<(Destination, KnownHost), SshTransportError> {
        let SavedHost { endpoint, user, .. } = saved;
        if let Some(alias) = alias {
            let (destination, known_host) = self.resolve(alias, limit)?;
            destination.require_saved(alias, saved)?;
            return Ok((destination, known_host));
        }
        let known_host = validate_word(&endpoint.host)
            .and_then(|()| validate_user(user))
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

    /// The first of `destination`'s jump hosts whose key `ssh` would refuse,
    /// and why, all looked up within `limit`. Every hop is checked, the last
    /// as much as the first: neither Dure nor the endpoint's own command gets
    /// past any of them. A hop only a certificate authority or a
    /// `KnownHostsCommand` vouches for is left to `ssh`, which checks it.
    pub fn untrusted_jump_host(
        &self,
        destination: &Destination,
        limit: Duration,
    ) -> Result<Option<UntrustedJumpHost>, SshTransportError> {
        let deadline = Instant::now() + limit;
        for hop in destination.jump_hosts() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SshTransportError::Timeout {
                    phase: "checking the jump hosts",
                    after: limit,
                });
            }
            let known_host = self.locate_jump_host(hop, left)?;
            match trusted_fingerprints(&known_host) {
                Ok(_) | Err(Untrusted::ByAuthority | Untrusted::ByCommand) => {}
                Err(why) => {
                    return Ok(Some(UntrustedJumpHost {
                        name: hop.written.clone(),
                        known_host,
                        why,
                    }));
                }
            }
        }
        Ok(None)
    }
}

/// A jump host whose key `ssh` would refuse.
#[derive(Debug)]
pub struct UntrustedJumpHost {
    /// As the configuration names it.
    pub name: String,
    pub known_host: KnownHost,
    pub why: Untrusted,
}

/// Where a connection goes.
#[derive(Debug)]
pub struct Destination {
    /// The address the SSH client reaches.
    pub endpoint: SshEndpoint,
    /// The account it authenticates as.
    pub user: String,
    /// The address the configuration itself gives, before a search list
    /// completes its name, which can differ from one network to the next. A
    /// Host is saved with this one.
    pub configured: SshEndpoint,
    /// The known_hosts name of the machine there.
    pub known_as: String,
    /// How the alias reaches it, where an alias was resolved.
    pub route_digest: Option<RouteDigest>,
    /// The proxy the route goes through, kept after it is started.
    route: Option<ProxyRoute>,
    proxy: Option<PendingProxy>,
}

impl Destination {
    fn direct(endpoint: SshEndpoint, user: &str) -> Self {
        Self {
            known_as: known_host::name_of(&endpoint.host, endpoint.port),
            configured: endpoint.clone(),
            endpoint,
            user: user.to_string(),
            route_digest: None,
            route: None,
            proxy: None,
        }
    }

    /// Whether `alias` is only a host name to OpenSSH: the configuration gives
    /// it no address and no proxy, as it gives one that was removed.
    #[must_use]
    pub fn is_own_name(&self, alias: &str) -> bool {
        self.arrival().is_own_name(alias)
    }

    /// Refuses an alias the configuration no longer defines, for a Host saved
    /// with the address `saved_host`. OpenSSH then takes the alias itself for
    /// a host name, and whoever answers to it would be offered the Host's
    /// credentials.
    pub fn require_defined(&self, alias: &str, saved_host: &str) -> Result<(), SshTransportError> {
        self.arrival().require_defined(alias, saved_host)
    }

    /// Whether the configuration leads to the address and account `saved`
    /// names, knows the machine there by the same name, and reaches it the
    /// same way. Where it does not, the caller makes sure that it is the same
    /// machine.
    #[must_use]
    pub fn is_where_saved(&self, saved: SavedHost<'_>) -> bool {
        self.arrival().is_where_saved(saved)
    }

    /// What differs in how the alias reaches the address and machine name
    /// `saved` names, if only that differs. `None` elsewhere, and where
    /// nothing differs.
    #[must_use]
    pub fn route_change(&self, saved: SavedHost<'_>) -> Option<RouteChange> {
        self.arrival().route_change(saved)
    }

    /// Whether OpenSSH checks the machine's key in the known_hosts files
    /// `saved` was saved with. Only then do the keys filed there under its
    /// saved name tell its machine; otherwise only the key it presented does.
    #[must_use]
    pub fn reads_saved_known_hosts(&self, saved: SavedHost<'_>) -> bool {
        self.arrival().reads_saved_known_hosts(saved)
    }

    /// Where `alias`, which this was resolved for, leads.
    #[must_use]
    pub fn place(&self, alias: &str) -> Place {
        let route_digest = self.route_digest.as_ref().map(RouteDigest::to_string);
        Place::new(
            alias,
            &self.user,
            &self.configured,
            self.known_as.clone(),
            route_digest,
        )
    }

    /// What a connection to `saved` through `alias` notes about the key the
    /// machine at its end presents. Both SSH clients note it the same way.
    #[must_use]
    pub fn presentation(&self, alias: &str, saved: SavedHost<'_>) -> Presentation {
        let where_saved = self.is_where_saved(saved);
        let learns = self
            .route_digest
            .as_ref()
            .filter(|_| where_saved && saved.reached.route_digest.is_none())
            .map(|route_digest| LearnedRoute {
                alias: alias.to_string(),
                host: saved.endpoint.host.clone(),
                port: saved.endpoint.port,
                user: saved.user.to_string(),
                known_hosts_name: saved.reached.known_as.map(str::to_string),
                route_digest: route_digest.to_string(),
            });
        Presentation {
            place: if where_saved {
                saved.place(alias)
            } else {
                self.place(alias)
            },
            where_saved,
            learns,
        }
    }

    fn arrival(&self) -> Arrival<'_> {
        Arrival {
            user: &self.user,
            configured: &self.configured,
            known_as: &self.known_as,
            route_digest: self.route_digest.as_ref(),
            route: self.route.as_ref(),
        }
    }

    /// Refuses a lost alias, and any address or machine name but the ones
    /// `saved` names when the login sends a password, the account is another
    /// one, or the alias is only a name, whose port may be lost as well.
    /// Another route to the saved address is left to the check for the same
    /// machine.
    fn require_saved(&self, alias: &str, saved: SavedHost<'_>) -> Result<(), SshTransportError> {
        self.require_defined(alias, &saved.endpoint.host)?;
        let bound = saved.sends_password || self.user != saved.user || self.is_own_name(alias);
        if bound && !self.arrival().is_at_saved_name(saved) {
            return Err(self.moved(alias, saved));
        }
        Ok(())
    }

    /// The refusal of a destination the person has not accepted for `saved`.
    /// Saving the Host again accepts it.
    #[must_use]
    pub fn moved(&self, alias: &str, saved: SavedHost<'_>) -> SshTransportError {
        self.arrival().moved(alias, saved)
    }

    /// The proxy the route goes through, or `None` for a direct one.
    #[must_use]
    pub fn proxy(&self) -> Option<&ProxyRoute> {
        self.route.as_ref()
    }

    /// The jump hosts on the way, first to last: the ones `ProxyJump` lists,
    /// after those the first of them is itself reached through. OpenSSH logs in
    /// to them and refuses one whose key is not known yet.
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
    pub(crate) fn open(&mut self) -> Result<Option<ProxyStream>, SshTransportError> {
        self.proxy.take().map(PendingProxy::start).transpose()
    }
}

/// The proxy a route goes through, as the configuration names it. The text of
/// a `ProxyCommand` stays with `ssh`, which runs it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProxyRoute {
    /// `ProxyJump`: the hosts on the way, first to last, as it lists them.
    Jump(Vec<String>),
    /// `ProxyCommand`.
    Command,
}

impl fmt::Display for ProxyRoute {
    /// As `ProxyJump bastion,second` or `ProxyCommand`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Jump(hops) => write!(f, "ProxyJump {}", hops.join(",")),
            Self::Command => f.write_str("ProxyCommand"),
        }
    }
}

/// Where a connection logs in, as it is compared with where a Host was
/// saved: the account, the address the configuration gives, the known_hosts
/// name of the machine there, and how the alias reaches it. A [`Destination`]
/// and a [`PrintedConfig`] are both compared through this one rule.
#[derive(Clone, Copy)]
struct Arrival<'a> {
    user: &'a str,
    configured: &'a SshEndpoint,
    known_as: &'a str,
    route_digest: Option<&'a RouteDigest>,
    /// The `ProxyJump` or `ProxyCommand` the route goes through, if any.
    route: Option<&'a ProxyRoute>,
}

/// What differs, for the person, in how an alias reaches the address and
/// machine name a Host was saved with.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RouteChange {
    /// It goes through a `ProxyJump` other than the one it took then.
    Jump,
    /// Through a `ProxyCommand` other than the one it took then.
    Command,
    /// Directly, where it went through a proxy then.
    Direct,
    /// The same route, with the key checked in other known_hosts files.
    KnownHostsFiles,
}

impl Arrival<'_> {
    fn is_own_name(self, alias: &str) -> bool {
        self.route.is_none() && self.configured.host.eq_ignore_ascii_case(alias)
    }

    fn require_defined(self, alias: &str, saved_host: &str) -> Result<(), SshTransportError> {
        if self.is_own_name(alias) && !saved_host.eq_ignore_ascii_case(alias) {
            return Err(SshTransportError::AliasLost {
                alias: alias.to_string(),
                saved_host: saved_host.to_string(),
            });
        }
        Ok(())
    }

    fn is_where_saved(self, saved: SavedHost<'_>) -> bool {
        self.is_at_saved_name(saved)
            && self.compares_digest(saved, RouteDigest::takes_route_of)
            && self.reads_saved_known_hosts(saved)
    }

    /// At the saved address, as the saved account, and at a machine known by
    /// the saved name, whatever way the alias reaches it.
    fn is_at_saved_name(self, saved: SavedHost<'_>) -> bool {
        self.is_at_saved_address(saved) && self.known_as == saved.name()
    }

    fn reads_saved_known_hosts(self, saved: SavedHost<'_>) -> bool {
        self.compares_digest(saved, RouteDigest::reads_files_of)
    }

    fn route_change(self, saved: SavedHost<'_>) -> Option<RouteChange> {
        if !self.is_at_saved_name(saved) {
            return None;
        }
        if !self.compares_digest(saved, RouteDigest::takes_route_of) {
            return Some(match self.route {
                None => RouteChange::Direct,
                Some(ProxyRoute::Jump(_)) => RouteChange::Jump,
                Some(ProxyRoute::Command) => RouteChange::Command,
            });
        }
        (!self.reads_saved_known_hosts(saved)).then_some(RouteChange::KnownHostsFiles)
    }

    /// Whether `same` holds for how the alias reaches the machine now and how
    /// it did when `saved` was saved. A Host saved without a digest has
    /// nothing to compare, and keeps being reached as before.
    fn compares_digest(
        self,
        saved: SavedHost<'_>,
        same: fn(&RouteDigest, &RouteDigest) -> bool,
    ) -> bool {
        let Some(text) = saved.reached.route_digest else {
            return true;
        };
        // Text this client never writes matches no route.
        let saved = RouteDigest::parse(text);
        matches!((self.route_digest, &saved), (Some(now), Some(saved)) if same(now, saved))
    }

    fn is_at_saved_address(self, saved: SavedHost<'_>) -> bool {
        self.configured
            .host
            .eq_ignore_ascii_case(&saved.endpoint.host)
            && self.configured.port == saved.endpoint.port
            && self.user == saved.user
    }

    fn moved(self, alias: &str, saved: SavedHost<'_>) -> SshTransportError {
        if let Some(change) = self.route_change(saved) {
            // Neither the address nor the name tells the two apart.
            return SshTransportError::AliasRerouted {
                alias: alias.to_string(),
                saved: format!(
                    "{} at {}, port {}",
                    saved.user, saved.endpoint.host, saved.endpoint.port
                ),
                change,
                through: self.route.cloned(),
            };
        }
        // Where the address is the same, only the name tells the two apart.
        let same_address = self.is_at_saved_address(saved);
        let shown = |user: &str, endpoint: &SshEndpoint, name: &str| {
            let place = format!("{user} at {}, port {}", endpoint.host, endpoint.port);
            if same_address {
                format!("{place}, known as {name}")
            } else {
                place
            }
        };
        SshTransportError::AliasMoved {
            alias: alias.to_string(),
            now: shown(self.user, self.configured, self.known_as),
            saved: shown(saved.user, saved.endpoint, &saved.name()),
        }
    }
}

/// Without a proxy profile, leave the usual config to ssh so it also
/// reads the system file. A different home must never pick up ours.
#[cfg(any(not(unix), test))]
fn explicit_config<'a>(config: &'a Path, usual: &Path) -> Option<&'a Path> {
    (config != usual).then_some(config)
}

/// Where `ssh` keeps the person's files. The client of Windows never reads
/// `HOME`, which Git's shell may set to another folder.
fn home_directory() -> PathBuf {
    let [first, second] = if cfg!(windows) {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    std::env::var_os(first)
        .or_else(|| std::env::var_os(second))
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

/// What OpenSSH refuses in a host name and in an account, because a shell
/// would act on it. An account can hold a `$`, and a `\\` after a domain.
const HOST_SHELL_CHARACTERS: &str = "'`\"$\\;&<>|(){}";
const USER_SHELL_CHARACTERS: &str = "'`\";&<>|(){}";

/// Whether `word` can be handed to `ssh` as a destination. OpenSSH itself
/// refuses the same ones, and a leading `-` would read as an option.
fn validate_word(word: &str) -> Result<(), String> {
    if word.is_empty()
        || word.len() > MAX_ALIAS_BYTES
        || word.starts_with('-')
        || word.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("must be one bounded word that is not an option".into());
    }
    if word.contains(|c| HOST_SHELL_CHARACTERS.contains(c)) {
        return Err("holds a character that OpenSSH refuses in a host name".into());
    }
    Ok(())
}

/// The same for the account, which may be empty where none is saved.
fn validate_user(user: &str) -> Result<(), String> {
    if user.starts_with('-')
        || user.ends_with('\\')
        || user.contains(|c: char| c.is_control() || USER_SHELL_CHARACTERS.contains(c))
        || user
            .split_whitespace()
            .skip(1)
            .any(|word| word.starts_with('-'))
    {
        return Err("the user name holds characters that OpenSSH refuses in one".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_supplied_config_is_not_replaced_by_the_ssh_clients_own() {
        let usual = Path::new("C:/Users/Dev/.ssh/config");
        let supplied = Path::new("C:/Other home/.ssh/config");
        assert_eq!(explicit_config(usual, usual), None);
        assert_eq!(explicit_config(supplied, usual), Some(supplied));
    }

    /// Named, the person's config is the only one that `ssh` reads.
    #[cfg(windows)]
    #[test]
    fn the_computers_config_is_left_out_by_naming_the_persons() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        let named = || {
            let alone = OpenSsh::new("ssh", &config).without_the_computers_config();
            let profile = unsupported::Profile::write(&alone).unwrap();
            profile
                .arguments()
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(named(), [Path::new("-F"), Path::new("none")]);
        std::fs::write(&config, "").unwrap();
        assert_eq!(named(), [Path::new("-F"), &config]);
    }

    #[test]
    fn an_alias_is_one_word_that_cannot_become_an_option() {
        let route =
            |alias| SshRoute::for_config_alias(alias, SavedAlias::default(), &OpenSsh::of_user());
        assert_eq!(route(Some("db.corp")).unwrap().alias(), Some("db.corp"));
        for alias in [
            "",
            "-bastion",
            "-oProxyCommand=x",
            "two words",
            "tab\there",
            "line\n",
        ] {
            let error = route(Some(alias)).unwrap_err();
            assert_eq!(error.code(), "hmux_ssh_route_unavailable", "{alias:?}");
        }
        assert!(validate_alias(&"a".repeat(MAX_ALIAS_BYTES + 1)).is_err());
        assert_eq!(route(None).unwrap(), SshRoute::Direct);
    }

    fn endpoint(host: &str) -> SshEndpoint {
        SshEndpoint {
            host: host.into(),
            port: 2222,
        }
    }

    #[test]
    fn a_direct_host_is_dialled_at_its_address_without_asking_openssh() {
        let saved = SavedHost {
            endpoint: &endpoint("10.0.0.5"),
            user: "dev",
            reached: SavedAlias::default(),
            sends_password: true,
        };
        let destination = SshRoute::Direct.resolve(saved, Duration::ZERO).unwrap();
        assert_eq!(destination.endpoint, endpoint("10.0.0.5"));
        assert_eq!(destination.user, "dev");
        assert!(destination.proxy().is_none());
    }

    /// What a connection to a Host saved as `user` at `host` says about an
    /// alias that leads to `now`.
    fn refusal(now: &Destination, host: &str, user: &str, sends_password: bool) -> Option<String> {
        let saved = SavedHost {
            endpoint: &endpoint(host),
            user,
            reached: SavedAlias::default(),
            sends_password,
        };
        now.require_saved("db.corp", saved)
            .err()
            .map(|error| error.to_string())
    }

    #[test]
    fn a_saved_password_or_another_account_goes_only_where_the_host_was_saved() {
        let to = |host: &str, user: &str| Destination::direct(endpoint(host), user);
        let mut other_port = to("10.0.0.5", "dev");
        other_port.configured.port = 22;
        let other_user = to("10.0.0.5", "root");
        for (moved, sends_password) in [
            (&to("10.0.0.9", "dev"), true),
            (&other_port, true),
            (&other_user, true),
            (&other_user, false),
        ] {
            let error = refusal(moved, "10.0.0.5", "dev", sends_password).unwrap();
            assert!(
                error.contains("saved as dev at 10.0.0.5, port 2222"),
                "{error}"
            );
        }
        // A key may follow to another address of the machine, which is for the
        // reader of known_hosts to say.
        for moved in [to("10.0.0.9", "dev"), other_port] {
            assert_eq!(refusal(&moved, "10.0.0.5", "dev", false), None);
        }
        let found = to("10.0.0.5", "dev");
        assert_eq!(refusal(&found, "10.0.0.5", "dev", true), None);
    }

    /// Such as one private address behind another jump host.
    #[test]
    fn the_same_address_under_another_known_hosts_name_is_another_place() {
        let mut now = Destination::direct(endpoint("10.0.0.5"), "dev");
        now.known_as = "db-b".into();
        let at = endpoint("10.0.0.5");
        let saved = |known_as, sends_password| SavedHost {
            endpoint: &at,
            user: "dev",
            reached: SavedAlias {
                known_as,
                route_digest: None,
            },
            sends_password,
        };
        assert!(now.is_where_saved(saved(Some("db-b"), true)));
        for known_as in [Some("db-a"), None] {
            assert!(!now.is_where_saved(saved(known_as, false)));
        }
        let error = now
            .require_saved("db.corp", saved(Some("db-a"), true))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("known as db-b, but") && error.contains("known as db-a."),
            "{error}"
        );

        let presented = |alias, known_as| saved(known_as, false).place(alias).presented();
        now.place("presented-test").record_presented("SHA256:b");
        let recorded = presented("presented-test", Some("db-b"));
        assert_eq!(recorded.as_deref(), Some("SHA256:b"));
        assert_eq!(presented("presented-test", Some("db-a")), None);
        assert_eq!(presented("another-alias", Some("db-b")), None);
    }

    /// How an alias that reaches `10.0.0.5:2222` as `dev` with `extra` in its
    /// `ssh -G` output gets there.
    fn printed(extra: &str) -> resolve::Resolution {
        let printed = format!(
            "user dev\nhostname 10.0.0.5\nport 2222\n\
             userknownhostsfile /home/dev/.ssh/known_hosts\n{extra}"
        );
        resolve::read(&printed).unwrap()
    }

    fn digest(extra: &str) -> RouteDigest {
        RouteDigest::of(&printed(extra))
    }

    /// Where an alias leads now: the saved address and name, the way `extra`
    /// in its `ssh -G` output says.
    fn arriving(extra: &str) -> Destination {
        let resolution = printed(extra);
        let mut now = Destination::direct(endpoint("10.0.0.5"), "dev");
        now.route_digest = Some(RouteDigest::of(&resolution));
        now.route = resolution.proxy.as_ref().map(resolve::Proxy::route);
        now
    }

    fn saved_with<'a>(
        at: &'a SshEndpoint,
        route_digest: Option<&'a str>,
        sends_password: bool,
    ) -> SavedHost<'a> {
        SavedHost {
            endpoint: at,
            user: "dev",
            reached: SavedAlias {
                known_as: None,
                route_digest,
            },
            sends_password,
        }
    }

    /// Such as a config that moved from `ProxyJump site-a` to `site-b`.
    #[test]
    fn another_route_to_the_saved_address_is_left_to_the_check_for_the_same_machine() {
        let at = endpoint("10.0.0.5");
        let site_a = digest("proxyjump site-a\n").to_string();
        let now = arriving("proxyjump site-b\n");
        for sends_password in [true, false] {
            let saved = saved_with(&at, Some(&site_a), sends_password);
            assert!(!now.is_where_saved(saved));
            // The same files: the keys under the saved name still tell it.
            assert!(now.reads_saved_known_hosts(saved));
            // A password is not refused for the route alone, so the jump host
            // used only when away keeps working for the same machine.
            assert!(now.require_saved("db.corp", saved).is_ok());
            let asked = now.moved("db.corp", saved);
            assert_eq!(asked.code(), "hmux_ssh_alias_rerouted");
            let words = asked.to_string();
            assert!(
                words.contains("now reaches dev at 10.0.0.5, port 2222 through ProxyJump site-b")
                    && words.ends_with("save it only if you made this change"),
                "{words}"
            );
        }
        let same = saved_with(&at, Some(&site_a), true);
        assert!(arriving("proxyjump site-a\n").is_where_saved(same));
    }

    #[test]
    fn keys_in_other_known_hosts_files_prove_nothing_about_the_saved_machine() {
        let at = endpoint("10.0.0.5");
        let direct = digest("").to_string();
        let per_site = arriving("userknownhostsfile /home/dev/.ssh/known_hosts_site_b\n");
        let saved = saved_with(&at, Some(&direct), false);
        assert!(!per_site.is_where_saved(saved));
        assert!(!per_site.reads_saved_known_hosts(saved));
        assert_eq!(
            per_site.moved("db.corp", saved).code(),
            "hmux_ssh_alias_rerouted"
        );
    }

    /// The Host dialog and the refusal name what changed.
    #[test]
    fn names_what_changed_in_the_way_to_the_saved_place() {
        let at = endpoint("10.0.0.5");
        let jump = digest("proxyjump site-a\n").to_string();
        let direct = digest("").to_string();
        for (saved, now, change, words) in [
            (
                &jump,
                "proxyjump site-b\n",
                RouteChange::Jump,
                "through ProxyJump site-b,",
            ),
            (
                &jump,
                "proxycommand nc %h %p\n",
                RouteChange::Command,
                "a different ProxyCommand",
            ),
            (
                &jump,
                "",
                RouteChange::Direct,
                "directly, without the ProxyJump",
            ),
            (
                &direct,
                "proxyjump site-b\n",
                RouteChange::Jump,
                "through ProxyJump site-b,",
            ),
            (
                &jump,
                "proxyjump site-a\nuserknownhostsfile /home/dev/.ssh/site_b\n",
                RouteChange::KnownHostsFiles,
                "in a different known_hosts file",
            ),
        ] {
            let saved = saved_with(&at, Some(saved), false);
            let now = arriving(now);
            assert_eq!(now.route_change(saved), Some(change));
            let refusal = now.moved("db.corp", saved).to_string();
            assert!(refusal.contains(words), "{refusal}");
        }
        // Nothing differs, or more than the way does.
        let saved = saved_with(&at, Some(&jump), false);
        assert_eq!(arriving("proxyjump site-a\n").route_change(saved), None);
        let mut moved = arriving("proxyjump site-b\n");
        moved.configured.host = "10.0.0.9".into();
        assert_eq!(moved.route_change(saved), None);
        assert_eq!(moved.moved("db.corp", saved).code(), "hmux_ssh_alias_moved");
        assert_eq!(
            serde_json::to_value(RouteChange::KnownHostsFiles).unwrap(),
            "knownHostsFiles"
        );
    }

    #[test]
    fn a_host_saved_without_a_route_digest_compares_none() {
        let at = endpoint("10.0.0.5");
        let now = arriving("proxyjump site-b\n");
        let saved = saved_with(&at, None, true);
        assert!(now.is_where_saved(saved));
        assert!(now.reads_saved_known_hosts(saved));
        // Text this client never writes matches no route.
        for written in ["", "garbage", "0.0"] {
            let saved = saved_with(&at, Some(written), false);
            assert!(!now.is_where_saved(saved), "{written:?}");
            assert!(!now.reads_saved_known_hosts(saved), "{written:?}");
        }
    }

    /// A key seen over another route is never taken for the saved machine's.
    #[test]
    fn a_presented_key_is_recorded_where_it_was_presented() {
        let at = endpoint("10.0.0.5");
        let (site_a, site_b) = ("proxyjump site-a\n", "proxyjump site-b\n");
        let saved_text = digest(site_a).to_string();
        let saved = saved_with(&at, Some(&saved_text), false);
        let alias = "presentation-test";
        // A stranger where the Host was saved is not recorded there.
        arriving(site_a)
            .presentation(alias, saved)
            .note("SHA256:x", false);
        assert_eq!(saved.place(alias).presented(), None);
        arriving(site_a)
            .presentation(alias, saved)
            .note("SHA256:a", true);
        assert_eq!(saved.place(alias).presented().as_deref(), Some("SHA256:a"));
        // Over another route any key is recorded, but there only.
        let other = arriving(site_b);
        other.presentation(alias, saved).note("SHA256:b", false);
        assert_eq!(other.place(alias).presented().as_deref(), Some("SHA256:b"));
        assert_eq!(saved.place(alias).presented().as_deref(), Some("SHA256:a"));
    }

    fn learned_by(alias: &str) -> Vec<LearnedRoute> {
        static LEARNED: std::sync::Mutex<Vec<LearnedRoute>> = std::sync::Mutex::new(Vec::new());
        tell_learned_routes_to(|learned| LEARNED.lock().unwrap().push(learned.clone()));
        let learned = LEARNED.lock().unwrap();
        learned
            .iter()
            .filter(|learned| learned.alias == alias)
            .cloned()
            .collect()
    }

    /// The lead's rule for Hosts saved before route digests (#1642): only a
    /// connection that reached the saved place at a key it pins teaches one.
    #[test]
    fn a_host_saved_without_a_route_learns_it_only_at_a_pinned_key_where_saved() {
        let at = endpoint("10.0.0.5");
        let route = digest("proxyjump site-a\n");
        let now = arriving("proxyjump site-a\n");
        let old = saved_with(&at, None, true);
        let alias = "learning-test";
        assert!(learned_by(alias).is_empty());
        now.presentation(alias, old).note("SHA256:stranger", false);
        assert!(
            learned_by(alias).is_empty(),
            "an unpinned key teaches nothing"
        );

        now.presentation(alias, old).note("SHA256:a", true);
        assert_eq!(
            learned_by(alias),
            [LearnedRoute {
                alias: alias.into(),
                host: "10.0.0.5".into(),
                port: 2222,
                user: "dev".into(),
                known_hosts_name: None,
                route_digest: route.to_string(),
            }]
        );

        // Another address, or a Host that has a route, learns nothing.
        let elsewhere_alias = "learning-elsewhere-test";
        let mut elsewhere = arriving("proxyjump site-a\n");
        elsewhere.configured = endpoint("10.0.0.9");
        elsewhere
            .presentation(elsewhere_alias, old)
            .note("SHA256:a", true);
        let text = route.to_string();
        let routed = saved_with(&at, Some(&text), true);
        assert!(now.is_where_saved(routed));
        now.presentation(elsewhere_alias, routed)
            .note("SHA256:a", true);
        assert!(learned_by(elsewhere_alias).is_empty());
    }

    #[test]
    fn an_alias_the_config_lost_is_refused_for_every_login() {
        // What `ssh -G db.corp` answers once nothing defines the alias.
        let lost = Destination::direct(endpoint("DB.Corp"), "dev");
        for sends_password in [true, false] {
            let error = refusal(&lost, "10.0.0.5", "dev", sends_password).unwrap();
            assert!(error.contains("no longer has an address"), "{error}");
            // An alias that never had another address keeps working, until it
            // loses its account or its port.
            assert_eq!(refusal(&lost, "db.corp", "dev", sends_password), None);
            let error = refusal(&lost, "db.corp", "ops", sends_password).unwrap();
            assert!(error.contains("now leads to dev at DB.Corp"), "{error}");
        }
    }

    #[test]
    fn a_name_openssh_refuses_is_refused_before_it_is_put_in_a_command() {
        for host in ["x&calc", "a;b", "$(id)", "a`b", "a|b", "a\"b", "a\\b"] {
            assert!(validate_word(host).is_err(), "{host}");
        }
        for host in ["db.corp", "10.0.0.5", "fe80::1%en0", "a_b"] {
            assert!(validate_word(host).is_ok(), "{host}");
        }
        for user in ["x&calc", "-l", "a -b", "a\"b", "a\\", "a\nb"] {
            assert!(validate_user(user).is_err(), "{user}");
        }
        for user in ["", "dev", "svc$", "CORP\\dev", "a b", "dev@corp"] {
            assert!(validate_user(user).is_ok(), "{user}");
        }
    }
}
