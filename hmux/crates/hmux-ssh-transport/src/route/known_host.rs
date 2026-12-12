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
    /// port, otherwise the host name in lower case, as `[name]:port` away
    /// from port 22.
    pub entry: String,
    /// The files `ssh` reads for it and stores an accepted key in.
    pub user_files: Vec<PathBuf>,
    /// The files it reads besides, which the machine's administrator keeps.
    pub global_files: Vec<PathBuf>,
    /// `RevokedHostKeys`: keys no file may vouch for.
    pub revoked_keys: Option<PathBuf>,
    /// How a person connects to it with `ssh`.
    pub connect: ConnectCommand,
}

impl KnownHost {
    pub(super) fn new(
        resolution: &Resolution,
        endpoint: &SshEndpoint,
        connect: ConnectCommand,
    ) -> Self {
        Self {
            entry: resolution
                .host_key_alias
                .clone()
                .unwrap_or_else(|| address_entry(endpoint)),
            user_files: resolution.user_known_hosts.clone(),
            global_files: resolution.global_known_hosts.clone(),
            revoked_keys: resolution.revoked_host_keys.clone(),
            connect,
        }
    }

    /// Whether `ssh` keeps a key a person accepts. `UserKnownHostsFile none`
    /// and `/dev/null` forget it again.
    #[must_use]
    pub fn remembers_accepted_keys(&self) -> bool {
        self.user_files
            .iter()
            .any(|file| file != Path::new("/dev/null"))
    }
}

/// OpenSSH files an address in lower case and names its port unless it is 22.
fn address_entry(endpoint: &SshEndpoint) -> String {
    let host = endpoint.host.to_ascii_lowercase();
    match endpoint.port {
        22 => host,
        port => format!("[{host}]:{port}"),
    }
}

/// The `ssh` command that reaches a Host and asks about its key.
///
/// `StrictHostKeyChecking=ask` is named so the person always sees the key and
/// decides, also where their configuration would refuse a new key outright or
/// accept one without asking.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectCommand {
    options: Vec<String>,
    destination: String,
}

impl ConnectCommand {
    /// `ssh <alias>` for a Host registered from a config alias, otherwise
    /// `ssh` to its address.
    #[must_use]
    pub fn to(endpoint: &SshEndpoint, alias: Option<&str>) -> Self {
        let mut options = vec!["-o".into(), "StrictHostKeyChecking=ask".into()];
        if alias.is_none() && endpoint.port != 22 {
            options.extend(["-p".into(), endpoint.port.to_string()]);
        }
        Self {
            options,
            destination: alias.unwrap_or(&endpoint.host).to_string(),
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

    fn endpoint(host: &str, port: u16) -> SshEndpoint {
        SshEndpoint {
            host: host.into(),
            port,
        }
    }

    #[test]
    fn an_address_is_filed_in_lower_case_with_its_port() {
        assert_eq!(address_entry(&endpoint("DB.Corp", 22)), "db.corp");
        assert_eq!(
            address_entry(&endpoint("10.0.0.5", 2222)),
            "[10.0.0.5]:2222"
        );
    }

    #[test]
    fn the_connect_command_always_asks_and_never_reads_the_host_as_an_option() {
        let address = ConnectCommand::to(&endpoint("10.0.0.5", 2222), None);
        assert_eq!(
            address.to_string(),
            "ssh -o StrictHostKeyChecking=ask -p 2222 -- 10.0.0.5"
        );
        let standard = ConnectCommand::to(&endpoint("10.0.0.5", 22), None);
        assert_eq!(
            standard.to_string(),
            "ssh -o StrictHostKeyChecking=ask -- 10.0.0.5"
        );
        // OpenSSH names the alias's own port.
        let alias = ConnectCommand::to(&endpoint("10.0.0.5", 2222), Some("db.corp"));
        assert_eq!(
            alias.to_string(),
            "ssh -o StrictHostKeyChecking=ask -- db.corp"
        );
    }

    #[test]
    fn a_host_name_a_shell_would_act_on_is_quoted() {
        for (host, quoted) in [
            ("a;rm -rf ~", "'a;rm -rf ~'"),
            ("$(id)", "'$(id)'"),
            ("it's", "'it'\\''s'"),
        ] {
            let command = ConnectCommand::to(&endpoint(host, 22), None).to_string();
            assert!(command.ends_with(&format!(" -- {quoted}")), "{command}");
        }
    }
}
