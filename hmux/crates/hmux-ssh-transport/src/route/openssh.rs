//! What OpenSSH says about an alias's route, and the proxy it would start.
//!
//! Everything here but [`open`] is pure, so OpenSSH's rules are tested
//! without a process: how `ssh -G` reports a route, which `%` tokens a route
//! may use, and the command OpenSSH builds for `ProxyJump`.

use super::OpenSsh;
use super::proxy::{self, ProxyStream};
use crate::session::SshEndpoint;
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// The profile every OpenSSH process of a route reads with `-F`. The first
/// value OpenSSH obtains for an option wins, so these two rules come ahead of
/// the user's configuration and hold on every hop, while everything else is
/// the user's own. `-F` skips the system file, so it is included last, where
/// OpenSSH would otherwise read it.
fn profile(user_config: &Path) -> Result<String, String> {
    let user_config = user_config
        .to_str()
        .filter(|path| !path.chars().any(|c| c == '"' || c.is_control()))
        .ok_or("the user's SSH configuration path cannot be written to a profile")?;
    Ok(format!(
        "# Written by Dure to follow an SSH config alias's route.\n\
         # Every hop's host key must already be known, and nothing may prompt.\n\
         StrictHostKeyChecking yes\n\
         BatchMode yes\n\
         Include \"{user_config}\"\n\
         Include /etc/ssh/ssh_config\n"
    ))
}

/// How an alias leaves this machine, as `ssh -G` reports it.
#[derive(Debug, PartialEq)]
enum Proxy {
    /// The `ProxyJump` hop list, before `%` tokens are expanded.
    Jump(String),
    /// The `ProxyCommand`, before `%` tokens are expanded.
    Command(String),
}

/// The route in `ssh -G` output: `None` when the alias is dialled directly.
fn proxy_of(resolution: &str) -> Result<Option<Proxy>, String> {
    let mut jump = None;
    let mut command = None;
    let mut passes_descriptor = false;
    for line in resolution.lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        let value = value.trim();
        if value.eq_ignore_ascii_case("none") {
            continue;
        }
        match key {
            "proxyjump" => jump = Some(value.to_string()),
            "proxycommand" => command = Some(value.to_string()),
            "proxyusefdpass" => passes_descriptor = value.eq_ignore_ascii_case("yes"),
            _ => {}
        }
    }
    match (jump, command) {
        (Some(_), Some(_)) => Err("OpenSSH reported both ProxyJump and ProxyCommand".into()),
        (Some(hops), None) => Ok(Some(Proxy::Jump(hops))),
        // A command that hands back a connected descriptor has no stream
        // to run the SSH client over.
        (None, Some(_)) if passes_descriptor => {
            Err("ProxyCommand with ProxyUseFdpass is not supported".into())
        }
        (None, Some(command)) => Ok(Some(Proxy::Command(command))),
        (None, None) => Ok(None),
    }
}

/// Values for the tokens `ProxyJump` and `ProxyCommand` accept.
struct Tokens<'a> {
    endpoint: &'a SshEndpoint,
    user: &'a str,
    alias: &'a str,
}

/// Expands `%%`, `%h`, `%p`, `%r` and `%n`, the tokens ssh_config(5) allows
/// in a route; any other token is refused, as OpenSSH refuses it.
fn expand(template: &str, tokens: &Tokens<'_>) -> Result<String, String> {
    let mut expanded = String::with_capacity(template.len());
    let mut characters = template.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            expanded.push(character);
            continue;
        }
        match characters.next() {
            Some('%') => expanded.push('%'),
            Some('h') => expanded.push_str(&tokens.endpoint.host),
            Some('p') => expanded.push_str(&tokens.endpoint.port.to_string()),
            Some('r') => expanded.push_str(tokens.user),
            Some('n') => expanded.push_str(tokens.alias),
            Some(other) => return Err(format!("the route uses the unknown token %{other}")),
            None => return Err("the route ends in a lone %".into()),
        }
    }
    Ok(expanded)
}

/// The arguments OpenSSH gives itself for `ProxyJump a,b,c`: connect to the
/// last hop through the others and forward to the endpoint, as
/// `ssh -l USER -p PORT -J a,b -W '[%h]:%p' c` with the profile handed on.
fn jump_arguments(
    profile: &Path,
    hops: &str,
    endpoint: &SshEndpoint,
) -> Result<Vec<OsString>, String> {
    let (earlier, last) = match hops.rsplit_once(',') {
        Some((earlier, last)) => (Some(earlier), last),
        None => (None, hops),
    };
    let last = Hop::parse(last)?;
    let mut arguments: Vec<OsString> = vec!["-F".into(), profile.into()];
    if let Some(user) = last.user {
        arguments.extend(["-l".into(), user.into()]);
    }
    if let Some(port) = last.port {
        arguments.extend(["-p".into(), port.into()]);
    }
    if let Some(earlier) = earlier {
        arguments.extend(["-J".into(), earlier.into()]);
    }
    arguments.extend([
        "-W".into(),
        format!("[{}]:{}", endpoint.host, endpoint.port).into(),
        last.destination.into(),
    ]);
    Ok(arguments)
}

/// One `ProxyJump` hop, split as OpenSSH splits `[user@]host[:port]`. An
/// `ssh://` hop is already a destination `ssh` accepts as written.
struct Hop<'a> {
    user: Option<&'a str>,
    destination: &'a str,
    port: Option<&'a str>,
}

impl<'a> Hop<'a> {
    fn parse(hop: &'a str) -> Result<Self, String> {
        let invalid = || format!("the ProxyJump hop {hop:?} is not [user@]host[:port]");
        if hop.starts_with("ssh://") {
            return Ok(Self {
                user: None,
                destination: hop,
                port: None,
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
            user,
            destination: host,
            port,
        })
    }
}

/// How OpenSSH runs a `ProxyCommand`: `exec` under the user's shell.
fn shell_arguments(command: &str) -> (OsString, [OsString; 2]) {
    let shell = std::env::var_os("SHELL")
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    (shell, ["-c".into(), format!("exec {command}").into()])
}

/// `ssh -G` reads files and may run `Match exec`; it is not allowed to
/// hold a connection attempt for longer than this.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);

/// The proxy stream for `alias`, or `None` when OpenSSH dials it directly.
pub(super) fn open(
    openssh: &OpenSsh,
    alias: &str,
    endpoint: &SshEndpoint,
    user: &str,
) -> Result<Option<ProxyStream>, String> {
    let mut profile_file = tempfile::Builder::new()
        .prefix("hmux-ssh-route-")
        .suffix(".conf")
        .tempfile()
        .map_err(|error| format!("could not write the route profile: {error}"))?;
    profile_file
        .write_all(profile(&openssh.user_config)?.as_bytes())
        .and_then(|()| profile_file.flush())
        .map_err(|error| format!("could not write the route profile: {error}"))?;

    let mut resolve = Command::new(&openssh.program);
    resolve
        .arg("-F")
        .arg(profile_file.path())
        .arg("-G")
        .arg("--")
        .arg(alias);
    let resolution = proxy::output_within(resolve, RESOLVE_TIMEOUT)
        .map_err(|error| format!("`ssh -G {alias}` failed: {error}"))?;
    let Some(route) = proxy_of(&resolution)? else {
        return Ok(None);
    };

    let tokens = Tokens {
        endpoint,
        user,
        alias,
    };
    let (command, description) = match route {
        Proxy::Jump(hops) => {
            let mut command = Command::new(&openssh.program);
            command.args(jump_arguments(
                profile_file.path(),
                &expand(&hops, &tokens)?,
                endpoint,
            )?);
            (command, format!("ProxyJump {hops}"))
        }
        Proxy::Command(template) => {
            let (shell, arguments) = shell_arguments(&expand(&template, &tokens)?);
            let mut command = Command::new(shell);
            command.args(arguments);
            (command, "ProxyCommand".to_string())
        }
    };
    proxy::spawn(command, description, profile_file)
        .map(Some)
        .map_err(|error| format!("could not start the proxy: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint() -> SshEndpoint {
        SshEndpoint {
            host: "10.0.0.5".into(),
            port: 2222,
        }
    }

    fn arguments(hops: &str) -> Vec<String> {
        jump_arguments(Path::new("/profile.conf"), hops, &endpoint())
            .unwrap()
            .into_iter()
            .map(|argument| argument.into_string().unwrap())
            .collect()
    }

    #[test]
    fn the_profile_puts_the_trust_rules_ahead_of_the_users_configuration() {
        let text = profile(Path::new("/home/dev one/.ssh/config")).unwrap();
        let lines: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
        assert_eq!(
            lines,
            [
                "StrictHostKeyChecking yes",
                "BatchMode yes",
                "Include \"/home/dev one/.ssh/config\"",
                "Include /etc/ssh/ssh_config",
            ]
        );
        assert!(profile(Path::new("/home/\"quoted\"/.ssh/config")).is_err());
    }

    #[test]
    fn reads_the_route_from_ssh_g_output() {
        let jump =
            "user dev\nhostname 10.0.0.5\nproxyusefdpass no\nproxyjump bob@bastion:2200,second\n";
        assert_eq!(
            proxy_of(jump).unwrap(),
            Some(Proxy::Jump("bob@bastion:2200,second".into()))
        );
        let command = "proxyusefdpass no\nproxycommand nc -X 5 -x proxy:1080 %h %p\n";
        assert_eq!(
            proxy_of(command).unwrap(),
            Some(Proxy::Command("nc -X 5 -x proxy:1080 %h %p".into()))
        );
        assert_eq!(
            proxy_of("user dev\nhostname 10.0.0.5\nport 22\n").unwrap(),
            None
        );
        assert_eq!(
            proxy_of("proxyjump none\nproxycommand none\n").unwrap(),
            None
        );
    }

    #[test]
    fn refuses_a_route_it_cannot_run_a_stream_over() {
        let passed = "proxyusefdpass yes\nproxycommand fdpass-helper %h\n";
        assert!(proxy_of(passed).unwrap_err().contains("ProxyUseFdpass"));
        // OpenSSH never hands a descriptor back from its own jump command.
        assert_eq!(
            proxy_of("proxyusefdpass yes\nproxyjump bastion\n").unwrap(),
            Some(Proxy::Jump("bastion".into()))
        );
        assert!(proxy_of("proxyjump a\nproxycommand b\n").is_err());
    }

    #[test]
    fn expands_the_tokens_a_route_accepts() {
        let endpoint = endpoint();
        let tokens = Tokens {
            endpoint: &endpoint,
            user: "dev",
            alias: "db",
        };
        assert_eq!(
            expand("%r@jump-%n %h:%p 100%%", &tokens).unwrap(),
            "dev@jump-db 10.0.0.5:2222 100%"
        );
        assert!(expand("%C", &tokens).unwrap_err().contains("%C"));
        assert!(expand("trailing %", &tokens).is_err());
    }

    #[test]
    fn builds_the_command_openssh_builds_for_one_hop() {
        assert_eq!(
            arguments("bastion"),
            ["-F", "/profile.conf", "-W", "[10.0.0.5]:2222", "bastion"]
        );
        assert_eq!(
            arguments("ops@bastion:2200"),
            [
                "-F",
                "/profile.conf",
                "-l",
                "ops",
                "-p",
                "2200",
                "-W",
                "[10.0.0.5]:2222",
                "bastion",
            ]
        );
    }

    #[test]
    fn reaches_the_last_hop_through_the_earlier_ones() {
        assert_eq!(
            arguments("first,ops@second,[fd00::1]:2200"),
            [
                "-F",
                "/profile.conf",
                "-p",
                "2200",
                "-J",
                "first,ops@second",
                "-W",
                "[10.0.0.5]:2222",
                "fd00::1",
            ]
        );
        assert_eq!(
            arguments("first,ssh://ops@second:2200"),
            [
                "-F",
                "/profile.conf",
                "-J",
                "first",
                "-W",
                "[10.0.0.5]:2222",
                "ssh://ops@second:2200",
            ]
        );
    }

    #[test]
    fn refuses_a_hop_that_is_not_an_address() {
        for hops in [
            "",
            "a,",
            "bastion:ssh",
            "-oProxyCommand=x",
            "-l@bastion",
            "[fd00::1",
        ] {
            assert!(
                jump_arguments(Path::new("/p"), hops, &endpoint()).is_err(),
                "{hops:?}"
            );
        }
    }
}
