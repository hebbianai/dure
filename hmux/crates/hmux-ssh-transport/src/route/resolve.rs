//! What `ssh -G` says about an alias.
//!
//! `ssh -G` prints the configuration `ssh <alias>` would use, with `Include`,
//! `Match`, wildcard blocks and `%` tokens in `HostName` already applied. The
//! address, account, host-key name and route are taken from it as they are.

use super::process;
use super::{Destination, KnownHost, OpenSsh, PendingProxy};
use crate::session::SshEndpoint;
use std::process::Command;
use std::time::Duration;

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
struct Resolution {
    host_name: String,
    port: u16,
    user: String,
    host_key_alias: Option<String>,
    proxy: Option<Proxy>,
}

fn parse(output: &str) -> Result<Resolution, String> {
    let mut host_name = None;
    let mut port = None;
    let mut user = None;
    let mut host_key_alias = None;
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
    let missing = |field: &str| format!("OpenSSH did not report the alias's {field}");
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
        proxy,
    })
}

/// Where `ssh <alias>` goes, within `limit`.
pub(super) fn destination(
    openssh: &OpenSsh,
    alias: &str,
    limit: Duration,
) -> Result<Destination, String> {
    let profile = Profile::write(openssh)?;
    let mut command = Command::new(&openssh.program);
    command.args(profile.arguments()).args(["-G", "--", alias]);
    let output = process::output_within(command, limit)
        .map_err(|error| format!("`ssh -G {alias}` failed: {error}"))?;
    let resolution = parse(&output)?;
    let endpoint = SshEndpoint {
        host: resolution.host_name,
        port: resolution.port,
    };
    let known_host = KnownHost {
        name: resolution
            .host_key_alias
            .unwrap_or_else(|| endpoint.host.clone()),
        port: endpoint.port,
        enrol: format!("ssh {alias}"),
    };
    let proxy = resolution
        .proxy
        .map(|proxy| PendingProxy::new(proxy, alias, &endpoint, &resolution.user, openssh, profile))
        .transpose()?;
    Ok(Destination {
        endpoint,
        user: resolution.user,
        known_host,
        proxy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESOLVED: &str = "user ops\nhostname db.corp.internal\nport 2200\n\
                            stricthostkeychecking true\nproxyusefdpass no\n";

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
                proxy: None,
            }
        );
        let aliased = parse(&format!("{RESOLVED}hostkeyalias db-trust\n")).unwrap();
        assert_eq!(aliased.host_key_alias.as_deref(), Some("db-trust"));
        assert!(parse("user ops\nport 22\n").is_err());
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
