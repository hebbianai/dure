//! What `ssh -G` says about a Host.
//!
//! `ssh -G` prints the configuration `ssh <host>` would use, with `Include`,
//! `Match`, wildcard blocks and `%` tokens already applied. The address,
//! account, route and where the host key is trusted are taken from it as they
//! are.

use super::known_host::entry_of;
use super::process;
use super::{
    Arrival, ConnectCommand, Destination, KnownHost, OpenSsh, PendingProxy, ProxyRoute,
    RouteDigest, SavedHost,
};
use crate::error::SshTransportError;
use crate::session::SshEndpoint;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

#[cfg(unix)]
use super::proxy::Profile;
#[cfg(not(unix))]
use super::unsupported::Profile;

/// How an alias leaves this machine.
#[derive(Debug, PartialEq)]
pub(super) enum Proxy {
    /// The `ProxyJump` hop list, before `%` tokens are expanded.
    Jump(String),
    /// The `ProxyCommand`, before `%` tokens are expanded.
    Command(String),
}

impl Proxy {
    /// The route as the configuration names it.
    pub(super) fn route(&self) -> ProxyRoute {
        match self {
            Self::Jump(hops) => ProxyRoute::Jump(hops.split(',').map(str::to_string).collect()),
            Self::Command(_) => ProxyRoute::Command,
        }
    }
}

/// The parts of `ssh -G` output a connection needs.
#[derive(Debug, PartialEq)]
pub(super) struct Resolution {
    pub(super) host_name: String,
    pub(super) port: u16,
    pub(super) user: String,
    pub(super) host_key_alias: Option<String>,
    pub(super) user_known_hosts: Vec<PathBuf>,
    pub(super) global_known_hosts: Vec<PathBuf>,
    pub(super) revoked_host_keys: Option<PathBuf>,
    pub(super) known_hosts_command: bool,
    /// Where `ssh` looks for a connection that is open already.
    pub(super) control_path: Option<String>,
    #[cfg_attr(not(unix), allow(dead_code))]
    identity_agent: Option<String>,
    /// The options that undo what would keep `ssh` from checking the key.
    pub(super) checks_again_with: Vec<&'static str>,
    /// Whether the host name may have been completed from a search list.
    canonicalizes: bool,
    pub(super) proxy: Option<Proxy>,
    /// Whether the `ProxyCommand` hands back a connected descriptor.
    passes_descriptor: bool,
}

impl Resolution {
    pub(super) fn endpoint(&self) -> SshEndpoint {
        SshEndpoint {
            host: self.host_name.clone(),
            port: self.port,
        }
    }

    /// The options whose value can depend on the hop before this host (`%j`,
    /// and `%C`, which hashes it), as configuration lines that hold what `ssh`
    /// made of them. `ControlPath` is the one people set that way: it names the
    /// connection a hop can share. A value no quoted word can hold is left to
    /// the configuration.
    #[cfg(unix)]
    pub(super) fn tied_to_the_way(&self) -> Vec<String> {
        let quoted = |value: &str| {
            (!value.contains(['"', '\\']) && !value.contains(char::is_control))
                .then(|| format!("\"{}\"", value.replace('%', "%%")))
        };
        let path = |path: &PathBuf| path.to_str().and_then(quoted);
        let known_hosts: Option<Vec<String>> = self.user_known_hosts.iter().map(path).collect();
        [
            ("ControlPath", self.control_path.as_deref().and_then(quoted)),
            (
                "IdentityAgent",
                self.identity_agent.as_deref().and_then(quoted),
            ),
            (
                "UserKnownHostsFile",
                known_hosts
                    .map(|files| files.join(" "))
                    .filter(|files| !files.is_empty()),
            ),
            (
                "RevokedHostKeys",
                self.revoked_host_keys.as_ref().and_then(path),
            ),
        ]
        .into_iter()
        .filter_map(|(option, value)| Some(format!("{option} {}", value?)))
        .collect()
    }
}

/// Reads `ssh -G` output for a route Dure follows itself.
fn parse(output: &str) -> Result<Resolution, String> {
    let resolution = read(output)?;
    // A command that hands back a connected descriptor has no stream to run
    // the SSH client over.
    if resolution.passes_descriptor && matches!(resolution.proxy, Some(Proxy::Command(_))) {
        return Err("ProxyCommand with ProxyUseFdpass is not supported".into());
    }
    Ok(resolution)
}

/// Reads `ssh -G` output, whoever follows the route it names.
pub(super) fn read(output: &str) -> Result<Resolution, String> {
    let mut host_name = None;
    let mut port = None;
    let mut user = None;
    let mut host_key_alias = None;
    let mut user_known_hosts = Vec::new();
    let mut global_known_hosts = Vec::new();
    let mut revoked_host_keys = None;
    let mut known_hosts_command = false;
    let mut control_path = None;
    let mut identity_agent = None;
    let mut checks_again_with = Vec::new();
    let mut canonicalizes = false;
    let mut jump = None;
    let mut command = None;
    let mut passes_descriptor = false;
    for line in output.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        let value = value.trim();
        let set = !value.eq_ignore_ascii_case("none");
        match key {
            "hostname" => host_name = Some(value.to_string()),
            "port" => port = value.parse::<u16>().ok(),
            "user" => user = Some(value.to_string()),
            // Printed only when it is set, so `none` is a name like another.
            "hostkeyalias" => host_key_alias = Some(value.to_string()),
            "userknownhostsfile" => user_known_hosts = files(value),
            "globalknownhostsfile" => global_known_hosts = files(value),
            // One file, so its spaces are its own.
            "revokedhostkeys" if set => revoked_host_keys = Some(expand(value)),
            "knownhostscommand" => known_hosts_command = set,
            "nohostauthenticationforlocalhost" if is_on(value) => {
                checks_again_with.push("NoHostAuthenticationForLocalhost=no");
            }
            "nohostauthenticationforproxycommand" if is_on(value) => {
                checks_again_with.push("NoHostAuthenticationForProxyCommand=no");
            }
            // A connection shared with an earlier `ssh` checks no key at all.
            "controlpath" if set => {
                control_path = Some(value.to_string());
                checks_again_with.push("ControlPath=none");
            }
            // `none` turns the agent off, so it is a value like another.
            "identityagent" => identity_agent = Some(value.to_string()),
            // A server proved by Kerberos alone shows no host key to check.
            // Only builds that offer GSSAPI key exchange print the option.
            "gssapikeyexchange" if is_on(value) => {
                checks_again_with.push("GSSAPIKeyExchange=no");
            }
            "canonicalizehostname" => canonicalizes = is_on(value) || value == "always",
            "proxyjump" if set => jump = Some(value.to_string()),
            "proxycommand" if set => command = Some(value.to_string()),
            "proxyusefdpass" => passes_descriptor = is_on(value),
            _ => {}
        }
    }
    let proxy = match (jump, command) {
        (Some(_), Some(_)) => return Err("OpenSSH reported both ProxyJump and ProxyCommand".into()),
        (Some(hops), None) => Some(Proxy::Jump(hops)),
        (None, Some(command)) => Some(Proxy::Command(command)),
        (None, None) => None,
    };
    let missing = |field: &str| format!("OpenSSH did not report its {field}");
    Ok(Resolution {
        host_name: host_name
            .filter(|name| !name.is_empty())
            .ok_or_else(|| missing("host name"))?,
        port: port
            .filter(|port| *port != 0)
            .ok_or_else(|| missing("port"))?,
        user: user
            .filter(|user| !user.is_empty())
            .ok_or_else(|| missing("user"))?,
        host_key_alias,
        user_known_hosts,
        global_known_hosts,
        revoked_host_keys,
        known_hosts_command,
        control_path,
        identity_agent,
        checks_again_with,
        canonicalizes,
        proxy,
        passes_descriptor,
    })
}

/// What `ssh -G` printed for a command its caller ran itself, with arguments
/// of its own that a `Match` block may test, and whether that command goes
/// where a Host was saved. The caller's own `ssh` follows the route.
#[derive(Debug)]
pub struct PrintedConfig {
    user: String,
    configured: SshEndpoint,
    known_as: String,
    route_digest: RouteDigest,
    canonicalizes: bool,
    route: Option<ProxyRoute>,
    resolution: Resolution,
}

impl PrintedConfig {
    /// Reads the output of `ssh -G`.
    pub fn parse(output: &str) -> Result<Self, String> {
        let resolution = read(output)?;
        Ok(Self {
            known_as: entry_of(&resolution),
            route_digest: RouteDigest::of(&resolution),
            user: resolution.user.clone(),
            configured: resolution.endpoint(),
            canonicalizes: resolution.canonicalizes,
            route: resolution.proxy.as_ref().map(Proxy::route),
            resolution,
        })
    }

    /// The `-o` options that make `ssh` check the server's key where this
    /// configuration would skip that check, as [`KnownHost::connect`] names
    /// them. Only an option `ssh -G` reports turned on is among them, so the
    /// client knows every one.
    #[must_use]
    pub fn checks_again_with(&self) -> &[&'static str] {
        &self.resolution.checks_again_with
    }

    /// Where OpenSSH looks up the key of the machine this command reaches,
    /// with `connect` for the command a person trusts a new key with.
    #[must_use]
    pub fn known_host(&self, connect: ConnectCommand) -> KnownHost {
        KnownHost::new(&self.resolution, connect)
    }

    /// Whether a search list may have completed the host name. The name the
    /// configuration gives is then the one printed for the same command with
    /// `-o CanonicalizeHostname=no` ([`Self::configured_as`]).
    #[must_use]
    pub fn canonicalizes(&self) -> bool {
        self.canonicalizes
    }

    /// This, with the host name `uncompleted` printed for the same command
    /// with `-o CanonicalizeHostname=no`.
    #[must_use]
    pub fn configured_as(mut self, uncompleted: Self) -> Self {
        self.configured.host = uncompleted.configured.host;
        self
    }

    /// The host name the configuration gives.
    #[must_use]
    pub fn host_name(&self) -> &str {
        &self.configured.host
    }

    /// The known_hosts name OpenSSH checks the machine's key under.
    #[must_use]
    pub fn known_as(&self) -> &str {
        &self.known_as
    }

    /// [`Destination::require_defined`], for this command.
    pub fn require_defined(&self, alias: &str, saved_host: &str) -> Result<(), SshTransportError> {
        self.arrival().require_defined(alias, saved_host)
    }

    /// [`Destination::is_where_saved`], for this command.
    #[must_use]
    pub fn is_where_saved(&self, saved: SavedHost<'_>) -> bool {
        self.arrival().is_where_saved(saved)
    }

    /// Whether this command logs in at the account and address `saved` names,
    /// whatever the machine there is known as.
    #[must_use]
    pub fn is_at_saved_address(&self, saved: SavedHost<'_>) -> bool {
        self.arrival().is_at_saved_address(saved)
    }

    /// [`Destination::moved`], for this command.
    #[must_use]
    pub fn moved(&self, alias: &str, saved: SavedHost<'_>) -> SshTransportError {
        self.arrival().moved(alias, saved)
    }

    fn arrival(&self) -> Arrival<'_> {
        Arrival {
            user: &self.user,
            configured: &self.configured,
            known_as: &self.known_as,
            route_digest: Some(&self.route_digest),
            route: self.route.as_ref(),
        }
    }
}

/// `ssh -G` prints some switches as `yes` and others as `true`.
fn is_on(value: &str) -> bool {
    value.eq_ignore_ascii_case("yes") || value.eq_ignore_ascii_case("true")
}

/// The files one line lists. OpenSSH prints them separated by spaces and
/// unquoted, so a word that cannot begin a path continues the one before it.
fn files(value: &str) -> Vec<PathBuf> {
    let mut files: Vec<String> = Vec::new();
    for word in value.split(' ') {
        match files.last_mut() {
            Some(file) if !begins_path(word) => {
                file.push(' ');
                file.push_str(word);
            }
            _ => files.push(word.to_string()),
        }
    }
    files
        .iter()
        .filter(|file| !file.is_empty() && !file.eq_ignore_ascii_case("none"))
        .map(|file| expand(file))
        .collect()
}

fn begins_path(word: &str) -> bool {
    let drive = matches!(word.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    drive
        || word.starts_with(['/', '\\', '~'])
        || word.starts_with(PROGRAM_DATA)
        || word.eq_ignore_ascii_case("none")
}

/// How OpenSSH for Windows writes the folder that holds the machine's files.
const PROGRAM_DATA: &str = "__PROGRAMDATA__";

fn program_data() -> String {
    std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into())
}

/// The computer's own config, which `ssh` reads after the person's.
#[cfg(windows)]
#[must_use]
pub fn computers_config() -> PathBuf {
    PathBuf::from(program_data() + "\\ssh\\ssh_config")
}

/// Releases of OpenSSH differ in whether `ssh -G` expands a leading `~`, and
/// the one for Windows prints [`PROGRAM_DATA`] as it is.
fn expand(file: &str) -> PathBuf {
    if let Some(rest) = file.strip_prefix(PROGRAM_DATA) {
        return PathBuf::from(program_data() + rest);
    }
    match file.strip_prefix("~/") {
        Some(rest) => super::home_directory().join(rest),
        None => PathBuf::from(file),
    }
}

/// One question after another to the same client, all within one limit.
pub(super) struct Questions<'a> {
    pub(super) openssh: &'a OpenSsh,
    pub(super) profile: Profile,
    deadline: Instant,
}

impl<'a> Questions<'a> {
    fn within(openssh: &'a OpenSsh, limit: Duration) -> Result<Self, String> {
        Ok(Self {
            openssh,
            profile: Profile::write(openssh)?,
            deadline: Instant::now() + limit,
        })
    }

    /// Asks `ssh -G` about `destination`, with `options` ahead of it.
    fn ask(&self, options: &[&str], destination: &str) -> Result<Resolution, String> {
        let mut command = Command::new(&self.openssh.program);
        command
            .args(self.profile.arguments())
            .arg("-G")
            .args(options)
            .args(["--", destination]);
        let left = self.deadline.saturating_duration_since(Instant::now());
        let output = process::output_within(command, left)
            .map_err(|error| format!("`ssh -G {destination}` failed: {error}"))?;
        parse(&output)
    }

    /// Asks about a jump host as the `ssh` that follows the route does, with
    /// the hop's own account and port, and the hops before it.
    pub(super) fn about_hop(&self, hop: &JumpHost) -> Result<Resolution, String> {
        let mut options = Vec::new();
        if let Some(port) = &hop.port {
            options.extend(["-p", port.as_str()]);
        }
        if let Some(user) = &hop.user {
            options.extend(["-l", user.as_str()]);
        }
        if let Some(earlier) = &hop.through {
            options.extend(["-J", earlier.as_str()]);
        }
        self.ask(&options, &hop.destination)
    }

    /// The host name the configuration gives `destination`, where `resolution`
    /// answers the same question. A search list completes a name that has no
    /// other, so the name is only told apart from it without one.
    fn configured_host(
        &self,
        resolution: &Resolution,
        options: &[&str],
        destination: &str,
    ) -> Result<String, String> {
        if !resolution.canonicalizes {
            return Ok(resolution.host_name.clone());
        }
        let options = [options, &["-o", "CanonicalizeHostname=no"]].concat();
        Ok(self.ask(&options, destination)?.host_name)
    }
}

/// Where `ssh <alias>` goes and where its key is trusted, within `limit`.
pub(super) fn alias(
    openssh: &OpenSsh,
    alias: &str,
    limit: Duration,
) -> Result<(Destination, KnownHost), String> {
    let questions = Questions::within(openssh, limit)?;
    let mut resolution = questions.ask(&[], alias)?;
    let known_host = KnownHost::new(&resolution, ConnectCommand::to_alias(alias))
        .with_accepted_in_dure(openssh.accepted_keys());
    let configured = SshEndpoint {
        host: questions.configured_host(&resolution, &[], alias)?,
        port: resolution.port,
    };
    let endpoint = resolution.endpoint();
    let route_digest = RouteDigest::of(&resolution);
    let route = resolution.proxy.as_ref().map(Proxy::route);
    let proxy = resolution
        .proxy
        .take()
        .map(|proxy| PendingProxy::new(proxy, alias, &endpoint, &resolution.user, questions))
        .transpose()?;
    let destination = Destination {
        endpoint,
        user: resolution.user,
        configured,
        known_as: known_host.entry.clone(),
        route_digest: Some(route_digest),
        route,
        proxy,
    };
    Ok((destination, known_host))
}

/// Where the key of the Host at `endpoint` is trusted, within `limit`. The
/// address is the Host's own, so only the trust is taken from OpenSSH.
pub(super) fn address(
    openssh: &OpenSsh,
    endpoint: &SshEndpoint,
    user: &str,
    limit: Duration,
) -> Result<KnownHost, String> {
    let questions = Questions::within(openssh, limit)?;
    let port = endpoint.port.to_string();
    let mut options = vec!["-p", &port];
    if !user.is_empty() {
        options.extend(["-l", user]);
    }
    let mut connect = ConnectCommand::to_address(endpoint, user);
    let held = format!("HostName={}", endpoint.host.replace('%', "%%"));
    let mut resolution = questions.ask(&options, &endpoint.host)?;
    let configured_host = questions.configured_host(&resolution, &options, &endpoint.host)?;
    if !configured_host.eq_ignore_ascii_case(&endpoint.host) {
        // The configuration sends this name to another machine. Dure dials the
        // address it was given, so `ssh` has to be held to it as well. The
        // name OpenSSH then resolves is another spelling of that address.
        options.extend(["-o", &held]);
        resolution = questions.ask(&options, &endpoint.host)?;
        connect = connect.with_option(held.clone());
    }
    Ok(KnownHost::new(&resolution, connect).with_accepted_in_dure(openssh.accepted_keys()))
}

/// Where the key of a jump host is trusted, within `limit`, by the files the
/// `ssh` that follows the route reads. As there, no key a person accepted in
/// Dure counts for it.
pub(super) fn jump_host(
    openssh: &OpenSsh,
    hop: &JumpHost,
    limit: Duration,
) -> Result<KnownHost, String> {
    let resolution = Questions::within(openssh, limit)?.about_hop(hop)?;
    let mut connect =
        ConnectCommand::to(&hop.destination, hop.port.as_deref(), hop.user.as_deref());
    if let Some(earlier) = &hop.through {
        connect = connect.through(earlier);
    }
    Ok(KnownHost::new(&resolution, connect))
}

/// One `ProxyJump` hop, split as OpenSSH splits `[user@]host[:port]`. An
/// `ssh://` hop is already a destination `ssh` accepts as written.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JumpHost {
    /// The hop as the configuration names it, to be shown: without control
    /// characters, which `ssh` refuses in one anyway.
    pub(super) written: String,
    pub(super) user: Option<String>,
    pub(super) destination: String,
    pub(super) port: Option<String>,
    /// The hops before it, as `ProxyJump` lists them. It may be reachable
    /// only through those.
    pub(super) through: Option<String>,
    /// Whether its `ssh` may ride on a connection that is open already.
    #[cfg(unix)]
    pub(super) may_share: bool,
    /// [`Resolution::tied_to_the_way`], for a hop reached through another.
    #[cfg(unix)]
    pub(super) tied_options: Vec<String>,
}

/// Only a platform that follows proxies reads hops.
#[cfg(unix)]
impl JumpHost {
    /// The hops of a `ProxyJump` value whose tokens are expanded, in the order
    /// they are taken.
    pub(super) fn list(hops: &str) -> Result<Vec<Self>, String> {
        let hops = hops.split(',').collect::<Vec<_>>();
        hops.iter()
            .enumerate()
            .map(|(at, hop)| {
                Ok(Self {
                    through: (at > 0).then(|| hops[..at].join(",")),
                    ..Self::parse(hop)?
                })
            })
            .collect()
    }

    pub(super) fn parse(hop: &str) -> Result<Self, String> {
        let invalid = || format!("the ProxyJump hop {hop:?} is not [user@]host[:port]");
        if let Some(authority) = hop.strip_prefix("ssh://") {
            let host = authority.rsplit('@').next().unwrap_or(authority);
            if authority.starts_with('-') || host.starts_with('-') {
                return Err(invalid());
            }
            return Ok(Self {
                written: hop.chars().filter(|c| !c.is_control()).collect(),
                user: None,
                destination: hop.into(),
                port: None,
                through: None,
                may_share: false,
                tied_options: Vec::new(),
            });
        }
        let (user, address) = match hop.rsplit_once('@') {
            Some((user, address)) => (Some(user).filter(|user| !user.is_empty()), address),
            None => (None, hop),
        };
        let (host, port) = match address.strip_prefix('[') {
            Some(bracketed) => {
                let (host, rest) = bracketed.split_once(']').ok_or_else(invalid)?;
                match rest {
                    "" => (host, None),
                    rest => (host, Some(rest.strip_prefix(':').ok_or_else(invalid)?)),
                }
            }
            None => match address.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (address, None),
            },
        };
        if host.is_empty()
            || host.starts_with('-')
            || user.is_some_and(|user| user.starts_with('-'))
            || port.is_some_and(|port| port.parse::<u16>().is_err())
        {
            return Err(invalid());
        }
        Ok(Self {
            written: hop.chars().filter(|c| !c.is_control()).collect(),
            user: user.map(String::from),
            destination: host.into(),
            port: port.map(String::from),
            through: None,
            may_share: false,
            tied_options: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESOLVED: &str = "user ops\nhostname db.corp.internal\nport 2200\n\
                            stricthostkeychecking true\nproxyusefdpass no\n\
                            globalknownhostsfile /etc/ssh/ssh_known_hosts /etc/ssh/ssh_known_hosts2\n\
                            userknownhostsfile /home/me/.ssh/known_hosts\nrevokedhostkeys none\n";

    #[test]
    fn takes_the_address_account_and_key_name_openssh_resolved() {
        let resolution = parse(RESOLVED).unwrap();
        assert_eq!(
            resolution,
            Resolution {
                host_name: "db.corp.internal".into(),
                port: 2200,
                user: "ops".into(),
                host_key_alias: None,
                user_known_hosts: vec!["/home/me/.ssh/known_hosts".into()],
                global_known_hosts: vec![
                    "/etc/ssh/ssh_known_hosts".into(),
                    "/etc/ssh/ssh_known_hosts2".into(),
                ],
                revoked_host_keys: None,
                known_hosts_command: false,
                control_path: None,
                identity_agent: None,
                checks_again_with: Vec::new(),
                canonicalizes: false,
                proxy: None,
                passes_descriptor: false,
            }
        );
        let aliased = parse(&format!("{RESOLVED}hostkeyalias db-trust\n")).unwrap();
        assert_eq!(aliased.host_key_alias.as_deref(), Some("db-trust"));
        // `HostKeyAlias none` files the key under that very name.
        let none = parse(&format!("{RESOLVED}hostkeyalias none\n")).unwrap();
        assert_eq!(none.host_key_alias.as_deref(), Some("none"));
        let switches = parse(&format!(
            "{RESOLVED}canonicalizehostname always\nnohostauthenticationforlocalhost yes\n\
             nohostauthenticationforproxycommand yes\ncontrolpath /tmp/cm-%C\n\
             knownhostscommand /usr/bin/keys %H\ngssapikeyexchange yes\n"
        ))
        .unwrap();
        assert!(switches.canonicalizes && switches.known_hosts_command);
        assert_eq!(
            switches.checks_again_with,
            [
                "NoHostAuthenticationForLocalhost=no",
                "NoHostAuthenticationForProxyCommand=no",
                "ControlPath=none",
                "GSSAPIKeyExchange=no"
            ]
        );
        assert!(parse("user ops\nport 22\n").is_err());
    }

    /// As `ssh -G` prints them, with the tokens replaced.
    #[cfg(unix)]
    #[test]
    fn options_that_can_name_the_way_are_kept_as_resolved() {
        let shared =
            format!("{RESOLVED}controlpath /home/me/my sockets/5b9a-100%\nidentityagent none\n");
        assert_eq!(
            parse(&shared).unwrap().tied_to_the_way(),
            [
                "ControlPath \"/home/me/my sockets/5b9a-100%%\"",
                "IdentityAgent \"none\"",
                "UserKnownHostsFile \"/home/me/.ssh/known_hosts\"",
            ]
        );
        let unquotable = format!("{RESOLVED}controlpath /home/me/\"sockets\"/cm\n");
        assert_eq!(
            parse(&unquotable).unwrap().tied_to_the_way(),
            ["UserKnownHostsFile \"/home/me/.ssh/known_hosts\""]
        );
    }

    #[test]
    fn reads_the_files_openssh_lists_without_quotes() {
        let paths = |value: &str| {
            files(value)
                .into_iter()
                .map(|path| path.to_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            paths("/a/known_hosts /b/with some space/hosts /c"),
            ["/a/known_hosts", "/b/with some space/hosts", "/c"]
        );
        assert_eq!(
            paths("C:\\Users\\Some One/.ssh/known_hosts D:\\hosts"),
            ["C:\\Users\\Some One/.ssh/known_hosts", "D:\\hosts"]
        );
        // What OpenSSH for Windows prints, where global revocations are kept.
        let machine =
            paths("__PROGRAMDATA__\\ssh/ssh_known_hosts __PROGRAMDATA__\\ssh/ssh_known_hosts2");
        assert_eq!(machine.len(), 2, "{machine:?}");
        for (file, name) in machine.iter().zip(["ssh_known_hosts", "ssh_known_hosts2"]) {
            assert!(
                !file.starts_with("__") && file.ends_with(&format!("\\ssh/{name}")),
                "{file}"
            );
        }
        assert!(paths("none").is_empty());
        assert_eq!(paths("/dev/null"), ["/dev/null"]);
        assert!(!paths("~/.ssh/known_hosts")[0].starts_with('~'));
        let revoked = parse(&format!("{RESOLVED}revokedhostkeys /etc/my revoked keys\n")).unwrap();
        assert_eq!(
            revoked.revoked_host_keys,
            Some("/etc/my revoked keys".into())
        );
    }

    #[test]
    fn reads_the_route() {
        let jump = format!("{RESOLVED}proxyjump bob@bastion:2200,second\n");
        assert_eq!(
            parse(&jump).unwrap().proxy,
            Some(Proxy::Jump("bob@bastion:2200,second".into()))
        );
        let command = format!("{RESOLVED}proxycommand nc -X 5 -x proxy:1080 %h %p\n");
        assert_eq!(
            parse(&command).unwrap().proxy,
            Some(Proxy::Command("nc -X 5 -x proxy:1080 %h %p".into()))
        );
        let none = format!("{RESOLVED}proxyjump none\nproxycommand none\n");
        assert_eq!(parse(&none).unwrap().proxy, None);
    }

    #[test]
    fn names_the_route_by_its_hops_and_never_by_its_command() {
        let jump = Proxy::Jump("bob@bastion:2200,second".into()).route();
        assert_eq!(
            jump,
            ProxyRoute::Jump(vec!["bob@bastion:2200".into(), "second".into()])
        );
        assert_eq!(jump.to_string(), "ProxyJump bob@bastion:2200,second");
        let command = Proxy::Command("nc -X 5 -x proxy:1080 %h %p".into()).route();
        assert_eq!(command, ProxyRoute::Command);
        assert_eq!(command.to_string(), "ProxyCommand");
    }

    #[test]
    fn refuses_a_route_it_cannot_run_a_stream_over() {
        let passed = format!("{RESOLVED}proxyusefdpass yes\nproxycommand fdpass-helper %h\n");
        assert!(parse(&passed).unwrap_err().contains("ProxyUseFdpass"));
        // The caller's own `ssh` can, so its printed configuration is read.
        assert!(PrintedConfig::parse(&passed).is_ok());
        // OpenSSH never hands a descriptor back from its own jump command.
        let jump = format!("{RESOLVED}proxyusefdpass yes\nproxyjump bastion\n");
        assert_eq!(
            parse(&jump).unwrap().proxy,
            Some(Proxy::Jump("bastion".into()))
        );
        assert!(parse(&format!("{RESOLVED}proxyjump a\nproxycommand b\n")).is_err());
    }
}
