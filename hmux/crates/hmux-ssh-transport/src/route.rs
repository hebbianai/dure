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
//! A Host is saved with an address and an account ([`SavedHost`]). When the
//! configuration leads elsewhere since, a Host that logs in with a password,
//! or as another user, is refused until the person has seen the new address
//! and saved it. One that logs in with an agent or a key may go to another
//! address of the same machine. That is the machine whose key was presented
//! where the Host was saved ([`Place::presented`]). Before one was, only
//! known_hosts can tell, so the caller that reads it chooses the pins.
//!
//! When the route goes through a proxy, the proxy OpenSSH itself would start
//! is started here, with its standard input and output on one end of a socket
//! pair, and the SSH client runs over the other end. Every connection, direct
//! or proxied, checks the endpoint's host key against its known_hosts pins,
//! and that pin is what guarantees the endpoint whatever the route.
//!
//! The jump hosts Dure starts for `ProxyJump` read a `-F` profile that puts
//! `StrictHostKeyChecking yes` and `BatchMode yes` ahead of the user's own
//! configuration, and keepalives after it. OpenSSH hands `-F` on to every hop
//! it starts, so each jump host's key must already be known, nothing may
//! prompt, and a hop whose server stops answering ends in about a minute
//! unless the configuration sets its own `ServerAlive*`. A `ProxyCommand` is
//! the user's own program and runs as written. Dure cannot reach inside it,
//! so for that route the endpoint pin is the guarantee, and a libssh2 session
//! over it notices a link that went quiet only when the command ends.
//!
//! Starting a proxy needs a Unix socket pair. On other platforms an alias is
//! still resolved, and a direct one is dialled at the address OpenSSH names.
//! A proxied one is refused rather than dialled directly.

mod known_host;
mod presented;
mod process;
#[cfg(unix)]
mod proxy;
mod rejected;
mod resolve;
mod trusted;
#[cfg(not(unix))]
mod unsupported;
mod worded;

use crate::error::SshTransportError;
use crate::session::SshEndpoint;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) use known_host::name_of;
pub use known_host::{ConnectCommand, KnownHost, OnFile, OtherHostKey};
pub use presented::Place;
#[cfg(unix)]
use proxy::PendingProxy;
#[cfg(unix)]
pub use proxy::{ProxyStream, RouteProcess};
pub(crate) use rejected::keep_rejected;
pub use rejected::{RejectedKey, RejectedKeyReport, ShownKey, report_rejected_keys_to};
pub use resolve::{JumpHost, PrintedConfig};
pub use trusted::{
    HostKey, Untrusted, forget_known_host_lookups, keys_of_one_machine, trusted_fingerprints,
    trusted_keys, types_of,
};
pub use trusted::{filed_in, superseded_in_dure};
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
    /// Go where OpenSSH sends this config alias, the way it sends it, for a
    /// Host saved with the known_hosts name `known_as`.
    ConfigAlias {
        alias: String,
        known_as: Option<String>,
        openssh: OpenSsh,
    },
}

impl SshRoute {
    /// The route of a Host: the one `openssh` resolves for its SSH config
    /// alias when it follows one.
    pub fn for_config_alias(
        alias: Option<&str>,
        known_as: Option<&str>,
        openssh: &OpenSsh,
    ) -> Result<Self, SshTransportError> {
        match alias {
            None => Ok(Self::Direct),
            Some(alias) => Self::config_alias(alias, known_as, openssh.clone()),
        }
    }

    /// The route `openssh` resolves for `alias`, for a Host saved with the
    /// known_hosts name `known_as`.
    pub fn config_alias(
        alias: &str,
        known_as: Option<&str>,
        openssh: OpenSsh,
    ) -> Result<Self, SshTransportError> {
        validate_alias(alias).map_err(|detail| route_error(alias, detail))?;
        Ok(Self::ConfigAlias {
            alias: alias.to_string(),
            known_as: known_as.map(str::to_string),
            openssh,
        })
    }

    /// The known_hosts name a Host that follows an alias was saved with.
    #[must_use]
    pub fn known_as(&self) -> Option<&str> {
        match self {
            Self::Direct => None,
            Self::ConfigAlias { known_as, .. } => known_as.as_deref(),
        }
    }

    /// The config alias the route follows.
    #[must_use]
    pub fn alias(&self) -> Option<&str> {
        match self {
            Self::Direct => None,
            Self::ConfigAlias { alias, .. } => Some(alias),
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
        }
    }
}

/// What a Host was saved with.
#[derive(Clone, Copy, Debug)]
pub struct SavedHost<'a> {
    pub endpoint: &'a SshEndpoint,
    pub user: &'a str,
    /// The known_hosts name its key was filed under, when one was saved. The
    /// same address can stand for another machine behind another jump host.
    pub known_as: Option<&'a str>,
    /// Whether it logs in with a password, which the machine it reaches
    /// receives.
    pub sends_password: bool,
}

impl SavedHost<'_> {
    /// The known_hosts name of the machine it was saved with.
    #[must_use]
    pub fn name(&self) -> String {
        self.known_as.map_or_else(
            || known_host::name_of(&self.endpoint.host, self.endpoint.port),
            str::to_string,
        )
    }

    /// Where `alias` led when the Host was saved.
    #[must_use]
    pub fn place(&self, alias: &str) -> Place {
        Place::new(alias, self.user, self.endpoint, self.name())
    }
}

/// The OpenSSH client that resolves and runs a route.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OpenSsh {
    program: PathBuf,
    user_config: PathBuf,
    accepted_keys: Option<PathBuf>,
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
        }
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
    /// same machine.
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
    proxy: Option<PendingProxy>,
}

impl Destination {
    fn direct(endpoint: SshEndpoint, user: &str) -> Self {
        Self {
            known_as: known_host::name_of(&endpoint.host, endpoint.port),
            configured: endpoint.clone(),
            endpoint,
            user: user.to_string(),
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
    /// names, and knows the machine there by the same name.
    #[must_use]
    pub fn is_where_saved(&self, saved: SavedHost<'_>) -> bool {
        self.arrival().is_where_saved(saved)
    }

    /// Where `alias`, which this was resolved for, leads.
    #[must_use]
    pub fn place(&self, alias: &str) -> Place {
        Place::new(alias, &self.user, &self.configured, self.known_as.clone())
    }

    fn arrival(&self) -> Arrival<'_> {
        Arrival {
            user: &self.user,
            configured: &self.configured,
            known_as: &self.known_as,
            proxied: self.proxy.is_some(),
        }
    }

    /// Refuses a lost alias, and any place but the one `saved` names when the
    /// login sends a password, the account is another one, or the alias is
    /// only a name, whose port may be lost as well.
    fn require_saved(&self, alias: &str, saved: SavedHost<'_>) -> Result<(), SshTransportError> {
        self.require_defined(alias, &saved.endpoint.host)?;
        let bound = saved.sends_password || self.user != saved.user || self.is_own_name(alias);
        if bound && !self.is_where_saved(saved) {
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
        self.proxy.as_ref().map(PendingProxy::route)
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
/// saved: the account, the address the configuration gives, and the
/// known_hosts name of the machine there. A [`Destination`] and a
/// [`PrintedConfig`] are both compared through this one rule.
#[derive(Clone, Copy)]
struct Arrival<'a> {
    user: &'a str,
    configured: &'a SshEndpoint,
    known_as: &'a str,
    /// Whether the route goes through a `ProxyJump` or `ProxyCommand`.
    proxied: bool,
}

impl Arrival<'_> {
    fn is_own_name(self, alias: &str) -> bool {
        !self.proxied && self.configured.host.eq_ignore_ascii_case(alias)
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
        self.is_at_saved_address(saved) && self.known_as == saved.name()
    }

    fn is_at_saved_address(self, saved: SavedHost<'_>) -> bool {
        self.configured
            .host
            .eq_ignore_ascii_case(&saved.endpoint.host)
            && self.configured.port == saved.endpoint.port
            && self.user == saved.user
    }

    fn moved(self, alias: &str, saved: SavedHost<'_>) -> SshTransportError {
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
    fn an_alias_is_one_word_that_cannot_become_an_option() {
        let route = |alias| SshRoute::for_config_alias(alias, None, &OpenSsh::of_user());
        assert_eq!(route(Some("db.corp")).unwrap().alias(), Some("db.corp"));
        for alias in ["", "-oProxyCommand=x", "two words", "tab\there", "line\n"] {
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
            known_as: None,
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
            known_as: None,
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
            known_as,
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
