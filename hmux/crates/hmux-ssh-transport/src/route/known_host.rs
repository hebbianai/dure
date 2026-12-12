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
        let entry = entry_of(resolution);
        let entry_without_port = (resolution.host_key_alias.is_none() && resolution.port != 22)
            .then(|| resolution.host_name.to_ascii_lowercase());
        for option in &resolution.checks_again_with {
            connect = connect.with_option((*option).into());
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

/// The name OpenSSH files the key of the machine `resolution` reaches under.
pub(super) fn entry_of(resolution: &Resolution) -> String {
    resolution
        .host_key_alias
        .clone()
        .unwrap_or_else(|| name_of(&resolution.host_name, resolution.port))
}

/// The name OpenSSH files the key of an address under, in lower case.
pub(super) fn name_of(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    match port {
        22 => host,
        port => format!("[{host}]:{port}"),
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
        // A shared connection and a DNS record would each spare the key the
        // question.
        let mut options = [
            "-o",
            "StrictHostKeyChecking=ask",
            "-o",
            "BatchMode=no",
            "-o",
            "ControlPath=none",
            "-o",
            "VerifyHostKeyDNS=no",
        ]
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

    /// The same command logging in as `user`, as a caller that names the
    /// account itself does.
    #[must_use]
    pub fn as_user(mut self, user: &str) -> Self {
        if !user.is_empty() {
            self.options.extend(["-l".into(), user.into()]);
        }
        self
    }

    /// The same command without the SSH config, for a caller that dials the
    /// address it was given and nothing the config adds.
    #[must_use]
    pub fn without_ssh_config(mut self) -> Self {
        self.options.splice(0..0, ["-F".into(), "none".into()]);
        self
    }

    /// The same command through the jump hosts `hops`, for a hop behind them.
    pub(super) fn through(mut self, hops: &str) -> Self {
        self.options.extend(["-J".into(), hops.into()]);
        self
    }

    /// The same command with `-o option`, unless it has it already.
    #[must_use]
    pub fn with_option(mut self, option: String) -> Self {
        if !self.options.contains(&option) {
            self.options.extend(["-o".into(), option]);
        }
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
        formatter.write_str(&self.in_shell(Shell::HERE))
    }
}

impl ConnectCommand {
    fn in_shell(&self, shell: Shell) -> String {
        let mut command = String::from("ssh");
        let last = ["--", &self.destination];
        for word in self.options.iter().map(String::as_str).chain(last) {
            command.push(' ');
            command.push_str(&shell.word(word));
        }
        command
    }
}

/// The shells a person pastes the command into.
#[derive(Clone, Copy)]
enum Shell {
    Posix,
    /// cmd.exe or PowerShell.
    Windows,
}

impl Shell {
    const HERE: Self = if cfg!(windows) {
        Self::Windows
    } else {
        Self::Posix
    };

    /// `word` as it is when the shell reads it literally, otherwise quoted.
    ///
    /// Both Windows shells read double quotes and neither reads the other's
    /// way to escape one. No name with a double quote gets this far: OpenSSH
    /// refuses them, and so does [`super::OpenSsh::locate`]. PowerShell splits
    /// an unquoted word at its commas. It also expands a `$` inside an account
    /// name, which then names no account: no quotes keep one in both shells.
    fn word(self, word: &str) -> String {
        let marks: &[u8] = match self {
            Self::Posix => b"._-:,=/@%+",
            Self::Windows => b"._-:=/+",
        };
        let literal = |byte: u8| byte.is_ascii_alphanumeric() || marks.contains(&byte);
        if !word.is_empty() && word.bytes().all(literal) {
            return word.to_string();
        }
        match self {
            Self::Posix => format!("'{}'", word.replace('\'', "'\\''")),
            Self::Windows => format!("\"{word}\""),
        }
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
        ConnectCommand::to_address(&endpoint, user).in_shell(Shell::Posix)
    }

    #[test]
    fn the_connect_command_always_asks_and_never_reads_the_host_as_an_option() {
        const ASKING: &str = "ssh -o StrictHostKeyChecking=ask -o BatchMode=no -o ControlPath=none \
                              -o VerifyHostKeyDNS=no";
        assert_eq!(
            address("10.0.0.5", 2222, "ops"),
            format!("{ASKING} -p 2222 -l ops -- 10.0.0.5")
        );
        assert_eq!(address("10.0.0.5", 22, ""), format!("{ASKING} -- 10.0.0.5"));
        assert_eq!(
            ConnectCommand::to_alias("db.corp").in_shell(Shell::Posix),
            format!("{ASKING} -- db.corp")
        );
        assert_eq!(
            ConnectCommand::to("second", None, None)
                .through("bob@first:2200")
                .in_shell(Shell::Posix),
            format!("{ASKING} -J bob@first:2200 -- second")
        );
    }

    /// cmd.exe runs what follows an unquoted `&`, and PowerShell makes a list
    /// of words with commas.
    #[test]
    fn windows_shells_read_the_command_as_one_program_and_its_words() {
        let command = ConnectCommand::to("x&calc", None, Some("CORP\\dev"))
            .with_option("HostKeyAlgorithms=ssh-ed25519,rsa-sha2-512".into());
        assert_eq!(
            command.in_shell(Shell::Windows),
            "ssh -o StrictHostKeyChecking=ask -o BatchMode=no -o ControlPath=none \
             -o VerifyHostKeyDNS=no -l \"CORP\\dev\" \
             -o \"HostKeyAlgorithms=ssh-ed25519,rsa-sha2-512\" -- \"x&calc\""
        );
        let plain = ConnectCommand::to_alias("db.corp");
        assert_eq!(plain.in_shell(Shell::Windows), plain.in_shell(Shell::Posix));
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
