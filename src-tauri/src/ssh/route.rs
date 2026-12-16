//! Where a libssh2 session goes, the stream it runs over, and the keys it
//! must be offered.
//!
//! A Host registered from an SSH config alias goes where `ssh -G <alias>`
//! says, through the alias's route (`hmux_ssh_transport::SshRoute`). Any other
//! Host is dialled at its address. Either way the endpoint's key is pinned:
//! to the fingerprints the request carries, or, when it carries none, to the
//! keys OpenSSH trusts for it (`super::known_hosts`).

use super::accepted::{DureKeys, Said};
use super::known_hosts;
use super::SshOptions;
use hmux_ssh_transport::{
    ask_for_known_types_first, filed_in, Destination, HostKey, KnownHost, LearnedRoute, OpenSsh,
    Presentation, ProxyRoute, RejectedKey, RouteChange, RouteProcess, SavedAlias, SavedHost,
    ShownKey, SshEndpoint, SshTransportError, Untrusted,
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

/// The Host a request describes, which saved what it `reached` through its
/// SSH config alias and logs in with `auth`.
pub(crate) fn saved_host<'a>(
    endpoint: &'a SshEndpoint,
    user: &'a str,
    reached: SavedAlias<'a>,
    auth: Option<&str>,
) -> SavedHost<'a> {
    SavedHost {
        endpoint,
        user,
        reached,
        sends_password: auth == Some("password"),
    }
}

/// What a request carries about the machine a Host's SSH config alias led to
/// when it was saved: its known_hosts name and how the alias reached it.
pub(crate) fn saved_alias<'a>(
    known_hosts_name: &'a Option<String>,
    route_digest: &'a Option<String>,
) -> SavedAlias<'a> {
    SavedAlias {
        known_as: known_hosts_name.as_deref(),
        route_digest: route_digest.as_deref(),
    }
}

/// The OpenSSH client a connection is resolved and pinned with.
pub(crate) struct Local {
    pub(crate) openssh: OpenSsh,
    /// Where keys a person accepted in Dure are kept, and what Dure said about
    /// each name. The client above reads the keys.
    pub(crate) dure_keys: Option<DureKeys>,
}

/// Where a Host goes now.
pub(super) struct Located {
    pub(super) destination: Destination,
    pub(super) known_host: KnownHost,
    /// The keys that tell the machine the Host was saved with, where its alias
    /// leads to another address of that.
    pub(super) same_machine: Option<Vec<String>>,
}

impl Local {
    pub(crate) fn of_user() -> Self {
        Self::with(OpenSsh::of_user(), DureKeys::of_user())
    }

    /// `openssh`, also trusting the keys `dure_keys` keeps.
    pub(crate) fn with(openssh: OpenSsh, dure_keys: Option<DureKeys>) -> Self {
        let openssh = match &dure_keys {
            Some(keys) => openssh.with_accepted_keys(keys.known_hosts()),
            None => openssh,
        };
        Self { openssh, dure_keys }
    }

    /// Where a Host goes, and where OpenSSH trusts its key. An alias that
    /// leads to another machine than the Host was saved with is refused until
    /// the person has seen that: agents run on the saved one, and login files
    /// are copied to the one that is reached.
    pub(super) fn locate(
        &self,
        saved: SavedHost<'_>,
        ssh_config_alias: Option<&str>,
    ) -> Result<Located, String> {
        self.locate_within(saved, ssh_config_alias, CONNECT_TIMEOUT)
    }

    /// [`Self::locate`] with `ssh -G` answering within `limit`.
    pub(super) fn locate_within(
        &self,
        saved: SavedHost<'_>,
        ssh_config_alias: Option<&str>,
        limit: Duration,
    ) -> Result<Located, String> {
        let (destination, known_host) = self
            .openssh
            .locate(saved, ssh_config_alias, limit.min(CONNECT_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let mut same_machine = None;
        if let Some(alias) = ssh_config_alias.filter(|_| !destination.is_where_saved(saved)) {
            let keys = self.keys_of_saved_machine(saved, alias, &destination, &known_host)?;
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

    /// The keys trusted for `now` that tell the machine the Host was saved
    /// with: the one it presented there, or, before it did, those filed under
    /// the name it was saved with, in the known_hosts files it was saved with.
    /// What the configuration says is not enough, also not a `HostKeyAlias`.
    /// Fails for a machine whose key is not trusted at all, with the way to
    /// enrol it.
    fn keys_of_saved_machine(
        &self,
        saved: SavedHost<'_>,
        alias: &str,
        destination: &Destination,
        now: &KnownHost,
    ) -> Result<Vec<String>, String> {
        let mut keys = known_hosts::fingerprints(now)?;
        let saved_keys = match saved.place(alias).presented() {
            Some(key) => vec![key],
            None if destination.reads_saved_known_hosts(saved) => {
                known_hosts::keys_of_one_machine(&saved.name(), now)
            }
            // Keys in other files say nothing about the saved machine.
            None => Vec::new(),
        };
        keys.retain(|key| saved_keys.contains(key));
        Ok(keys)
    }

    /// The first jump host on the way to `destination` that `ssh` would not
    /// pass, and why: neither Dure nor the endpoint's own command gets past it.
    pub(super) fn untrusted_jump_host(
        &self,
        destination: &Destination,
    ) -> Result<Option<(KnownHost, Untrusted)>, String> {
        for hop in destination.jump_hosts() {
            let jump_host = self
                .openssh
                .locate_jump_host(hop, CONNECT_TIMEOUT)
                .map_err(|error| error.to_string())?;
            if let Some(why) = known_hosts::jump_host_untrusted(&jump_host) {
                return Ok(Some((jump_host, why)));
            }
        }
        Ok(None)
    }

    /// The keys the endpoint must offer, when `ssh` can get that far. A jump
    /// host `ssh` would refuse is named first, with the command that enrols it.
    fn pins(&self, located: &Located) -> Result<Vec<String>, String> {
        if let Some((jump_host, why)) = self.untrusted_jump_host(&located.destination)? {
            let refusal = known_hosts::refusal(&jump_host, true, &why);
            return Err(format!("{refusal}{}", self.jump_host_note(&jump_host)));
        }
        self.retire_superseded(&located.known_host);
        let pins = match &located.same_machine {
            Some(keys) => keys.clone(),
            None => known_hosts::fingerprints(&located.known_host)?,
        };
        // Once trusted for the name, a key that goes from there is never
        // replaced by a fingerprint from the command line.
        self.remember(&located.known_host.entry, Said::Trusted(&pins));
        Ok(pins)
    }

    /// What a refusal at `jump_host` adds where Dure's file holds a key under
    /// its name: that key never covers a hop.
    pub(super) fn jump_host_note(&self, jump_host: &KnownHost) -> &'static str {
        let kept = self
            .dure_keys
            .as_ref()
            .is_some_and(|keys| filed_in(&jump_host.entry, &keys.known_hosts()));
        if kept {
            " A key accepted in Dure doesn't cover a jump host; ssh checks it against your own \
             known_hosts."
        } else {
            ""
        }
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
        self.pins(&located)
    }
}

/// What a session was given: its stream's route, the keys its endpoint must
/// offer, and the account to authenticate as.
pub(super) struct Attached {
    proxy: Option<RouteProcess>,
    target: String,
    pins: Vec<String>,
    /// The refusal of another machine, where an alias leads to another place
    /// than the Host was saved with.
    moved: Option<String>,
    /// What is noted about the key presented at the end of the alias.
    presentation: Option<Presentation>,
    known_host: KnownHost,
    /// The host key algorithms the session asks for, in their order.
    asked: Vec<&'static str>,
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
        let pinned = self.pins.contains(&fingerprint);
        if let Some(presentation) = &self.presentation {
            presentation.note(&fingerprint, pinned);
        }
        if pinned {
            return Ok(());
        }
        if let Some(moved) = &self.moved {
            return Err(moved.clone());
        }
        // The pins may come from a lookup that known_hosts has changed since.
        let shown = HostKey::from_wire(key).map_or_else(ShownKey::default, ShownKey::from);
        let case = RejectedKey::of(&self.known_host, &shown, &self.asked);
        // Kept before it is printed; left out where it could not be kept.
        let printed = match &self.known_host.accepted_in_dure {
            Some(file) if !matches!(case, RejectedKey::OnFile { .. }) => {
                super::accepted::keep_rejected_key(file, &self.known_host.entry, &fingerprint)
            }
            _ => true,
        };
        if let RejectedKey::Untrusted { known_host, why } = &case {
            return Err(known_hosts::refusal(known_host, false, why));
        }
        let rejected = SshTransportError::HostKeyRejected {
            target: self.target.clone(),
            fingerprint: if printed { fingerprint } else { String::new() },
            advice: Some(case.advice()),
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
    let saved = saved_host(
        &endpoint,
        &opts.user,
        saved_alias(&opts.known_hosts_name, &opts.route_digest),
        opts.auth.as_deref(),
    );
    let alias = opts.ssh_config_alias.as_deref();
    let located = local.locate(saved, alias)?;
    let pins = match &located.same_machine {
        // Also for pins from a lookup the alias has moved since.
        Some(keys) => keys.clone(),
        None if opts.host_key_fingerprints.is_empty() => local.pins(&located)?,
        None => opts.host_key_fingerprints.clone(),
    };
    // Pins carried in the request were trusted when they were read, and a
    // Dure line the person's own files stand in for goes now too.
    local.remember(&located.known_host.entry, Said::Trusted(&pins));
    local.retire_superseded(&located.known_host);
    let moved = located.same_machine.as_ref().and(alias);
    let moved = moved.map(|alias| located.destination.moved(alias, saved).to_string());
    let presentation = alias.map(|alias| located.destination.presentation(alias, saved));
    let Located {
        mut destination,
        known_host,
        ..
    } = located;
    let known_types = known_hosts::types_of(&pins, || {
        // Only to learn the types: a Host with none keeps the usual order.
        let _ = known_hosts::fingerprints(&known_host);
    });
    let (proxy, asked) = open_stream(session, &mut destination, &known_types)?;
    Ok(Attached {
        proxy,
        target: format!(
            "{}:{}",
            destination.endpoint.host, destination.endpoint.port
        ),
        pins,
        moved,
        presentation,
        known_host,
        asked,
        user: destination.user,
    })
}

/// Asks `session` for host keys of `known_types` first and gives it its
/// stream: the route's proxy, or the endpoint dialled. Returns the proxy and
/// the host key algorithms asked for, in their order.
pub(super) fn open_stream(
    session: &mut Session,
    destination: &mut Destination,
    known_types: &[String],
) -> Result<(Option<RouteProcess>, Vec<&'static str>), String> {
    let mut preference = HOST_KEY_PREFERENCE;
    ask_for_known_types_first(&mut preference, known_types);
    open_asking(session, destination, &preference, CONNECT_TIMEOUT)
}

/// [`open_stream`] asking only for host keys of `key_type`, such as
/// `ssh-rsa`. None where this client can't ask for that type.
pub(super) fn open_stream_for_type(
    session: &mut Session,
    destination: &mut Destination,
    key_type: &str,
    limit: Duration,
) -> Result<(Option<RouteProcess>, Vec<&'static str>), String> {
    let preference = HOST_KEY_PREFERENCE
        .into_iter()
        .filter(|algorithm| algorithm_key_type(algorithm) == key_type)
        .collect::<Vec<_>>();
    if preference.is_empty() {
        return Err(format!("Dure can't ask for a {key_type} host key"));
    }
    open_asking(session, destination, &preference, limit.min(CONNECT_TIMEOUT))
}

/// The key types this client can ask for, in its order.
pub(super) fn asked_key_types() -> Vec<&'static str> {
    let mut types = Vec::new();
    for algorithm in HOST_KEY_PREFERENCE {
        let key_type = algorithm_key_type(algorithm);
        if !types.contains(&key_type) {
            types.push(key_type);
        }
    }
    types
}

/// `name` as one of the host key algorithms this client asks for.
pub(super) fn known_algorithm(name: &str) -> Option<&'static str> {
    HOST_KEY_PREFERENCE.into_iter().find(|algorithm| *algorithm == name)
}

fn algorithm_key_type(algorithm: &'static str) -> &'static str {
    match algorithm {
        "rsa-sha2-512" | "rsa-sha2-256" => "ssh-rsa",
        other => other,
    }
}

fn open_asking(
    session: &mut Session,
    destination: &mut Destination,
    preference: &[&'static str],
    dial_limit: Duration,
) -> Result<(Option<RouteProcess>, Vec<&'static str>), String> {
    session
        .method_pref(ssh2::MethodType::HostKey, &preference.join(","))
        .map_err(|error| format!("host key preference: {error}"))?;
    // Not every build of the library asks for each of them.
    let supported = session.supported_algs(ssh2::MethodType::HostKey);
    let asked = preference
        .iter()
        .copied()
        .filter(|name| supported.as_ref().map_or(true, |names| names.contains(name)))
        .collect();
    let proxy = match destination.open().map_err(|error| error.to_string())? {
        Some(proxy) => {
            let process = proxy.process();
            session.set_tcp_stream(proxy);
            Some(process)
        }
        None => {
            session.set_tcp_stream(dial(&destination.endpoint, dial_limit)?);
            None
        }
    };
    Ok((proxy, asked))
}

/// The first address of the endpoint's name that answers, tried in turn as
/// `ssh` tries them, all within `limit`.
fn dial(endpoint: &SshEndpoint, limit: Duration) -> Result<TcpStream, String> {
    use std::net::ToSocketAddrs;
    let SshEndpoint { host, port } = endpoint;
    let addresses = (host.as_str(), *port)
        .to_socket_addrs()
        .map_err(|e| format!("resolve {host}:{port}: {e}"))?;
    let deadline = Instant::now() + limit;
    let mut failure = "no address".to_string();
    for address in addresses {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&address, left) {
            Ok(tcp) => {
                tcp.set_nodelay(true).ok();
                // Without it the session still works; a link that goes quiet
                // is then noticed only when the OS's retransmissions give up.
                super::liveness::bound_unacknowledged(&tcp).ok();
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
    pub(super) known_hosts_name: Option<String>,
    #[serde(default)]
    pub(super) route_digest: Option<String>,
}

/// What a Host that follows an alias is saved with.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SshConfigAliasRoute {
    /// The address, port and account `ssh -G` names.
    host: String,
    port: u16,
    user: String,
    /// The name its key is filed under. A Host is saved with it too.
    known_hosts_name: String,
    /// How the alias reaches it ([`hmux_ssh_transport::RouteDigest`]). A Host
    /// is saved with it too. It never leaves this computer.
    route_digest: Option<String>,
    /// What differs in how it reaches the saved address and machine, when
    /// only that does.
    route_change: Option<RouteChange>,
    /// Whether connections to the saved Host go there ([`Local::locate`]), or
    /// wait until the person has saved that address.
    accepted: bool,
    /// What `ssh -G` says about an alias the configuration lost since the Host
    /// was saved, for the log.
    lost: Option<String>,
    /// The proxy it goes through, if any.
    proxy: Option<AliasProxy>,
    /// Why Dure cannot follow that route on this platform.
    refusal: Option<String>,
}

/// The proxy an alias goes through, for the app to name.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum AliasProxy {
    /// `ProxyJump`: the hosts on the way, first to last.
    Jump { hops: Vec<String> },
    /// `ProxyCommand`.
    Command,
}

impl From<&ProxyRoute> for AliasProxy {
    fn from(route: &ProxyRoute) -> Self {
        match route {
            ProxyRoute::Jump(hops) => Self::Jump { hops: hops.clone() },
            ProxyRoute::Command => Self::Command,
        }
    }
}

impl Local {
    /// Whether `alias` leads to another place of the machine `saved` was saved
    /// with, as far as known_hosts and the last connection there tell.
    fn reaches_saved_machine(&self, saved: SavedHost<'_>, alias: &str) -> bool {
        let Ok(located) = self.locate(saved, Some(alias)) else {
            return false;
        };
        let keys = located.same_machine.unwrap_or_default();
        located
            .destination
            .place(alias)
            .presented()
            .is_none_or(|presented| keys.contains(&presented))
    }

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
        let endpoint = saved.map(|saved| SshEndpoint {
            host: saved.host.clone(),
            port: saved.port,
        });
        let saved = saved.zip(endpoint.as_ref()).map(|(saved, endpoint)| {
            let reached = saved_alias(&saved.known_hosts_name, &saved.route_digest);
            saved_host(endpoint, &saved.user, reached, Some(&saved.auth))
        });
        let accepted = saved.is_none_or(|saved| {
            destination.is_where_saved(saved) || self.reaches_saved_machine(saved, alias)
        });
        Ok(SshConfigAliasRoute {
            host,
            port: destination.configured.port,
            user: destination.user.clone(),
            known_hosts_name: destination.known_as.clone(),
            route_digest: destination.route_digest.as_ref().map(ToString::to_string),
            route_change: saved.and_then(|saved| destination.route_change(saved)),
            accepted,
            lost,
            proxy: destination.proxy().map(AliasProxy::from),
            refusal: destination.refusal().map(|error| error.to_string()),
        })
    }
}

/// Every window hears this when a connection learns the route of a Host saved
/// without one. The main window saves it with the Host.
const ROUTE_LEARNED_EVENT: &str = "dure://ssh/route-learned";

/// A [`LearnedRoute`], as the windows read it: the Host by what it was saved
/// with, and the route digest to save with it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RouteLearned<'a> {
    ssh_config_alias: &'a str,
    host: &'a str,
    port: u16,
    user: &'a str,
    known_hosts_name: Option<&'a str>,
    route_digest: &'a str,
}

impl<'a> From<&'a LearnedRoute> for RouteLearned<'a> {
    fn from(learned: &'a LearnedRoute) -> Self {
        Self {
            ssh_config_alias: &learned.alias,
            host: &learned.host,
            port: learned.port,
            user: &learned.user,
            known_hosts_name: learned.known_hosts_name.as_deref(),
            route_digest: &learned.route_digest,
        }
    }
}

/// Tells the windows of `app` each route a connection, libssh2 or russh,
/// learns for a Host saved before Dure kept one.
pub(crate) fn tell_windows_of_learned_routes(app: &tauri::AppHandle) {
    use tauri::Emitter as _;
    let app = app.clone();
    hmux_ssh_transport::tell_learned_routes_to(move |learned| {
        if let Err(error) = app.emit(ROUTE_LEARNED_EVENT, RouteLearned::from(learned)) {
            eprintln!("[ssh] the windows were not told a Host's route: {error}");
        }
    });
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
