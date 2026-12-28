//! Where a Host's connection goes, and the keys its endpoint must offer.
//!
//! A Host registered from an SSH config alias goes where `ssh -G <alias>`
//! says, through the alias's route (`hmux_ssh_transport::SshRoute`). Any other
//! Host is dialled at its address. Either way the endpoint's key is pinned:
//! to the fingerprints the request carries, or, when it carries none, to the
//! keys OpenSSH trusts for it (`super::known_hosts`).

use super::accepted::{DureKeys, Said};
use super::known_hosts;
use hmux_ssh_transport::{
    filed_in, Destination, KnownHost, LearnedRoute, Located, NotLocated, OpenSsh, ProxyRoute,
    RouteChange, SavedAlias, SavedHost, SshEndpoint, SshTransportError, UntrustedJumpHost,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How long resolving an alias may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Keep the cause alongside the desktop's diagnostic until the caller
/// decides what it can report. A phone must never receive the diagnostic.
#[derive(Debug)]
pub(crate) enum ConfigError {
    Route(String),
    Untrusted(String, hmux_ssh_transport::Untrusted),
    Password(String),
    KeyFile(String),
    Invalid(String),
}

impl From<ConfigError> for String {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::Untrusted(detail, _why) => detail,
            ConfigError::Route(detail)
            | ConfigError::Password(detail)
            | ConfigError::KeyFile(detail)
            | ConfigError::Invalid(detail) => detail,
        }
    }
}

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

    /// Where a Host goes, and where OpenSSH trusts its key
    /// ([`OpenSsh::locate_saved_machine`]), or the refusal as the app words it.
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
        self.locate_for_config(saved, ssh_config_alias, limit)
            .map_err(Into::into)
    }

    fn locate_for_config(
        &self,
        saved: SavedHost<'_>,
        ssh_config_alias: Option<&str>,
        limit: Duration,
    ) -> Result<Located, ConfigError> {
        self.openssh
            .locate_saved_machine(saved, ssh_config_alias, limit.min(CONNECT_TIMEOUT))
            .map_err(|failure| match failure {
                NotLocated::Route(error) => ConfigError::Route(error.to_string()),
                NotLocated::Untrusted { known_host, why } => {
                    ConfigError::Untrusted(known_hosts::refusal(&known_host, false, &why), why)
                }
            })
    }

    /// The first jump host on the way to `destination` that `ssh` would not
    /// pass, and why: neither Dure nor the endpoint's own command gets past it.
    /// The route owner checks every hop, as it does for a backend profile.
    pub(super) fn untrusted_jump_host(
        &self,
        destination: &Destination,
    ) -> Result<Option<UntrustedJumpHost>, String> {
        self.openssh
            .untrusted_jump_host(destination, CONNECT_TIMEOUT)
            .map_err(|error| error.to_string())
    }

    /// The keys the endpoint must offer, when `ssh` can get that far. A jump
    /// host `ssh` would refuse is named first, with the command that enrols it.
    pub(super) fn pins(&self, located: &Located) -> Result<Vec<String>, ConfigError> {
        if let Some(jump_host) = self
            .untrusted_jump_host(&located.destination)
            .map_err(ConfigError::Route)?
        {
            let UntrustedJumpHost {
                known_host, why, ..
            } = jump_host;
            let refusal = known_hosts::refusal(&known_host, true, &why);
            return Err(ConfigError::Untrusted(
                format!("{refusal}{}", self.jump_host_note(&known_host)),
                why,
            ));
        }
        self.retire_superseded(&located.known_host);
        let pins = located.pins().map_err(|why| {
            ConfigError::Untrusted(known_hosts::refusal(&located.known_host, false, &why), why)
        })?;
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

    /// The keys a Host's endpoint must offer.
    pub(crate) fn host_fingerprints(
        &self,
        saved: SavedHost<'_>,
        ssh_config_alias: Option<&str>,
    ) -> Result<Vec<String>, String> {
        self.pins_for_config(saved, ssh_config_alias)
            .map_err(Into::into)
    }

    pub(crate) fn pins_for_config(
        &self,
        saved: SavedHost<'_>,
        ssh_config_alias: Option<&str>,
    ) -> Result<Vec<String>, ConfigError> {
        let located = self.locate_for_config(saved, ssh_config_alias, CONNECT_TIMEOUT)?;
        self.pins(&located)
    }
}

/// Removes the folders that routes of a process which ended first left, and
/// returns how many. This app's own go with it ([`hmux_ssh_transport::end_routes`]).
pub(crate) fn remove_left_route_folders() -> usize {
    // Dure follows no route through a jump host on Windows, so none is left.
    #[cfg(windows)]
    return 0;
    #[cfg(unix)]
    {
        let folders = hmux_ssh_transport::RouteFolders::of_this_account();
        let files: Vec<&str> = folders.files.iter().map(String::as_str).collect();
        dure_private_files::LeftFolders {
            prefix: folders.prefix,
            files: &files,
            unchanged_for: folders.needed_for,
        }
        .remove_from(&folders.parent)
    }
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

/// Tells the windows of `app` each route a connection learns for a Host saved
/// before Dure kept one.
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
