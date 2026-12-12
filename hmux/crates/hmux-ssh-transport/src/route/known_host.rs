//! How OpenSSH decides whether a Host's key is trusted, and the command a
//! person trusts a new one with.
//!
//! Everything here is what `ssh -G` reports for that Host: the name its key is
//! filed under, the known_hosts files that are read for it, and its list of
//! revoked keys. A key Dure accepts is one `ssh` accepts, and a key `ssh`
//! stores is one Dure finds.

use super::resolve::Resolution;
use crate::session::{SshEndpoint, openssh_host_key_algorithms};
use std::path::{Path, PathBuf};

/// Where OpenSSH looks up the key of one Host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KnownHost {
    /// The name its key is filed under: `HostKeyAlias` as it is, whatever the
    /// port, otherwise the host name, as `[name]:port` away from port 22.
    pub entry: String,
    /// The bare host name, for an address away from port 22. OpenSSH falls
    /// back to it while no key is filed under `entry`.
    pub entry_without_port: Option<String>,
    /// The files `ssh` reads for it. An accepted key is stored in the first.
    pub user_files: Vec<PathBuf>,
    /// The files it reads besides, which the machine's administrator keeps.
    pub global_files: Vec<PathBuf>,
    /// `RevokedHostKeys`: keys no file may vouch for.
    pub revoked_keys: Option<PathBuf>,
    /// Whether a `KnownHostsCommand` may vouch for it as well.
    pub known_hosts_command: bool,
    /// How a person connects to it with `ssh`.
    pub connect: ConnectCommand,
}

impl KnownHost {
    pub(super) fn new(resolution: &Resolution, mut connect: ConnectCommand) -> Self {
        // OpenSSH files an address under the name it resolved, in lower case.
        let host = resolution.host_name.to_ascii_lowercase();
        let (entry, entry_without_port) = match (&resolution.host_key_alias, resolution.port) {
            (Some(alias), _) => (alias.clone(), None),
            (None, 22) => (host, None),
            (None, port) => (format!("[{host}]:{port}"), Some(host)),
        };
        if resolution.trusts_localhost {
            connect = connect.with_option("NoHostAuthenticationForLocalhost=no".into());
        }
        Self {
            entry,
            entry_without_port,
            user_files: resolution.user_known_hosts.clone(),
            global_files: resolution.global_known_hosts.clone(),
            revoked_keys: resolution.revoked_host_keys.clone(),
            known_hosts_command: resolution.known_hosts_command,
            connect,
        }
    }

    /// Whether `ssh` keeps a key a person accepts. `UserKnownHostsFile none`
    /// and `/dev/null` forget it again.
    #[must_use]
    pub fn remembers_accepted_keys(&self) -> bool {
        self.user_files
            .first()
            .is_some_and(|file| file != Path::new("/dev/null"))
    }
}

/// The `ssh` command that reaches a Host and asks about its key.
///
/// It names `StrictHostKeyChecking=ask` and `BatchMode=no` so the person
/// always sees the key and decides, also where their configuration would
/// refuse a new key outright, accept one without asking, or never ask.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectCommand {
    options: Vec<String>,
    destination: String,
}

impl ConnectCommand {
    /// `ssh` to a config alias, which names its own account and port.
    #[must_use]
    pub fn to_alias(alias: &str) -> Self {
        Self::to(alias, None, None)
    }

    /// `ssh` to the account `user` at an address.
    #[must_use]
    pub fn to_address(endpoint: &SshEndpoint, user: &str) -> Self {
        let port = (endpoint.port != 22).then(|| endpoint.port.to_string());
        Self::to(&endpoint.host, port.as_deref(), Some(user))
    }

    pub(super) fn to(destination: &str, port: Option<&str>, user: Option<&str>) -> Self {
        let mut options = ["-o", "StrictHostKeyChecking=ask", "-o", "BatchMode=no"]
            .map(String::from)
            .to_vec();
        if let Some(port) = port {
            options.extend(["-p".into(), port.into()]);
        }
        if let Some(user) = user.filter(|user| !user.is_empty()) {
            options.extend(["-l".into(), user.into()]);
        }
        Self {
            options,
            destination: destination.to_string(),
        }
    }

    pub(super) fn with_option(mut self, option: String) -> Self {
        self.options.extend(["-o".into(), option]);
        self
    }

    /// The same command for a Host whose certificate is trusted: the server
    /// shows its own key instead, which is what known_hosts can keep.
    #[must_use]
    pub fn asking_for_a_plain_key(self) -> Self {
        let algorithms = openssh_host_key_algorithms();
        self.with_option(format!("HostKeyAlgorithms={algorithms}"))
    }

    /// The same command for a Host that a `KnownHostsCommand` vouches for, so
    /// that its key is asked about and kept in known_hosts.
    #[must_use]
    pub fn without_known_hosts_command(self) -> Self {
        self.with_option("KnownHostsCommand=none".into())
    }
}

impl std::fmt::Display for ConnectCommand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ssh")?;
        for option in &self.options {
            write!(formatter, " {}", shell_word(option))?;
        }
        write!(formatter, " -- {}", shell_word(&self.destination))
    }
}

/// `word` as a person can paste it: as it is when a shell reads it literally,
/// otherwise in single quotes.
fn shell_word(word: &str) -> String {
    let literal = |byte: u8| byte.is_ascii_alphanumeric() || b"._-:,=/@%+".contains(&byte);
    if !word.is_empty() && word.bytes().all(literal) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(host: &str, port: u16, user: &str) -> String {
        let endpoint = SshEndpoint {
            host: host.into(),
            port,
        };
        ConnectCommand::to_address(&endpoint, user).to_string()
    }

    #[test]
    fn the_connect_command_always_asks_and_never_reads_the_host_as_an_option() {
        const ASKING: &str = "ssh -o StrictHostKeyChecking=ask -o BatchMode=no";
        assert_eq!(
            address("10.0.0.5", 2222, "ops"),
            format!("{ASKING} -p 2222 -l ops -- 10.0.0.5")
        );
        assert_eq!(address("10.0.0.5", 22, ""), format!("{ASKING} -- 10.0.0.5"));
        assert_eq!(
            ConnectCommand::to_alias("db.corp").to_string(),
            format!("{ASKING} -- db.corp")
        );
    }

    #[test]
    fn what_a_shell_would_act_on_is_quoted() {
        for (host, quoted) in [
            ("a;rm -rf ~", "'a;rm -rf ~'"),
            ("$(id)", "'$(id)'"),
            ("it's", "'it'\\''s'"),
        ] {
            let command = address(host, 22, "");
            assert!(command.ends_with(&format!(" -- {quoted}")), "{command}");
        }
        assert!(address("10.0.0.5", 22, "a b").contains(" -l 'a b' "));
    }
}
