//! What `ssh -G` says about a Host.
//!
//! `ssh -G` prints the configuration `ssh <host>` would use, with `Include`,
//! `Match`, wildcard blocks and `%` tokens already applied. The address,
//! account, route and where the host key is trusted are taken from it as they
//! are.

use super::process;
use super::{ConnectCommand, Destination, KnownHost, OpenSsh, PendingProxy};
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
    pub(super) fn description(&self) -> String {
        match self {
            Self::Jump(hops) => format!("ProxyJump {hops}"),
            Self::Command(_) => "ProxyCommand".to_string(),
        }
    }
}

/// The parts of `ssh -G` output a connection needs.
#[derive(Debug, PartialEq)]
pub(super) struct Resolution {
    host_name: String,
    port: u16,
    user: String,
    pub(super) host_key_alias: Option<String>,
    pub(super) user_known_hosts: Vec<PathBuf>,
    pub(super) global_known_hosts: Vec<PathBuf>,
    pub(super) revoked_host_keys: Option<PathBuf>,
    proxy: Option<Proxy>,
}

fn parse(output: &str) -> Result<Resolution, String> {
    let mut host_name = None;
    let mut port = None;
    let mut user = None;
    let mut host_key_alias = None;
    let mut user_known_hosts = Vec::new();
    let mut global_known_hosts = Vec::new();
    let mut revoked_host_keys = None;
    let mut jump = None;
    let mut command = None;
    let mut passes_descriptor = false;
    for line in output.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        let value = value.trim();
        match key {
            "hostname" => host_name = Some(value.to_string()),
            "port" => port = value.parse::<u16>().ok(),
            "user" => user = Some(value.to_string()),
            "hostkeyalias" if !value.eq_ignore_ascii_case("none") => {
                host_key_alias = Some(value.to_string());
            }
            "userknownhostsfile" => user_known_hosts = files(value),
            "globalknownhostsfile" => global_known_hosts = files(value),
            // One file, so its spaces are its own.
            "revokedhostkeys" if !value.eq_ignore_ascii_case("none") => {
                revoked_host_keys = Some(expand_home(value));
            }
            "proxyjump" if !value.eq_ignore_ascii_case("none") => jump = Some(value.to_string()),
            "proxycommand" if !value.eq_ignore_ascii_case("none") => {
                command = Some(value.to_string());
            }
            "proxyusefdpass" => passes_descriptor = value.eq_ignore_ascii_case("yes"),
            _ => {}
        }
    }
    let proxy = match (jump, command) {
        (Some(_), Some(_)) => return Err("OpenSSH reported both ProxyJump and ProxyCommand".into()),
        (Some(hops), None) => Some(Proxy::Jump(hops)),
        // A command that hands back a connected descriptor has no stream
        // to run the SSH client over.
        (None, Some(_)) if passes_descriptor => {
            return Err("ProxyCommand with ProxyUseFdpass is not supported".into());
        }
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
        proxy,
    })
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
        .map(|file| expand_home(file))
        .collect()
}

fn begins_path(word: &str) -> bool {
    let drive = matches!(word.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    drive || word.starts_with(['/', '\\', '~']) || word.eq_ignore_ascii_case("none")
}

/// Releases of OpenSSH differ in whether `ssh -G` expands a leading `~`.
fn expand_home(file: &str) -> PathBuf {
    match file.strip_prefix("~/") {
        Some(rest) => super::home_directory().join(rest),
        None => PathBuf::from(file),
    }
}

/// Asks `ssh -G` about `destination`, with `options` ahead of it.
fn ask(
    openssh: &OpenSsh,
    profile: &Profile,
    options: &[String],
    destination: &str,
    limit: Duration,
) -> Result<Resolution, String> {
    let mut command = Command::new(&openssh.program);
    command
        .args(profile.arguments())
        .arg("-G")
        .args(options)
        .args(["--", destination]);
    let output = process::output_within(command, limit)
        .map_err(|error| format!("`ssh -G {destination}` failed: {error}"))?;
    parse(&output)
}

/// Where `ssh <alias>` goes and where its key is trusted, within `limit`.
pub(super) fn alias(
    openssh: &OpenSsh,
    alias: &str,
    limit: Duration,
) -> Result<(Destination, KnownHost), String> {
    let profile = Profile::write(openssh)?;
    let mut resolution = ask(openssh, &profile, &[], alias, limit)?;
    let endpoint = SshEndpoint {
        host: resolution.host_name.clone(),
        port: resolution.port,
    };
    let known_host = KnownHost::new(
        &resolution,
        &endpoint,
        ConnectCommand::to(&endpoint, Some(alias)),
    );
    let proxy = resolution
        .proxy
        .take()
        .map(|proxy| PendingProxy::new(proxy, alias, &endpoint, &resolution.user, openssh, profile))
        .transpose()?;
    let destination = Destination {
        endpoint,
        user: resolution.user,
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
    let deadline = Instant::now() + limit;
    let profile = Profile::write(openssh)?;
    let mut options = vec!["-p".to_string(), endpoint.port.to_string()];
    if !user.is_empty() {
        options.extend(["-l".into(), user.into()]);
    }
    let mut connect = ConnectCommand::to(endpoint, None);
    let mut resolution = ask(openssh, &profile, &options, &endpoint.host, limit)?;
    if !resolution.host_name.eq_ignore_ascii_case(&endpoint.host) {
        // The configuration sends this name to another machine. Dure dials the
        // address it was given, so `ssh` has to be held to it as well.
        let held = format!("HostName={}", endpoint.host.replace('%', "%%"));
        options.extend(["-o".into(), held.clone()]);
        let left = deadline.saturating_duration_since(Instant::now());
        resolution = ask(openssh, &profile, &options, &endpoint.host, left)?;
        connect = connect.with_option(held);
    }
    Ok(KnownHost::new(&resolution, endpoint, connect))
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
                proxy: None,
            }
        );
        let aliased = parse(&format!("{RESOLVED}hostkeyalias db-trust\n")).unwrap();
        assert_eq!(aliased.host_key_alias.as_deref(), Some("db-trust"));
        assert!(parse("user ops\nport 22\n").is_err());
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
    fn refuses_a_route_it_cannot_run_a_stream_over() {
        let passed = format!("{RESOLVED}proxyusefdpass yes\nproxycommand fdpass-helper %h\n");
        assert!(parse(&passed).unwrap_err().contains("ProxyUseFdpass"));
        // OpenSSH never hands a descriptor back from its own jump command.
        let jump = format!("{RESOLVED}proxyusefdpass yes\nproxyjump bastion\n");
        assert_eq!(
            parse(&jump).unwrap().proxy,
            Some(Proxy::Jump("bastion".into()))
        );
        assert!(parse(&format!("{RESOLVED}proxyjump a\nproxycommand b\n")).is_err());
    }
}
