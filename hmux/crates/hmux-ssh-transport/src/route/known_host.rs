//! How OpenSSH decides whether a Host's key is trusted, and the command a
//! person trusts a new one with.
//!
//! Everything here is what `ssh -G` reports for that Host: the name its key is
//! filed under, the known_hosts files that are read for it, and its list of
//! revoked keys. A key Dure accepts is one `ssh` accepts, and a key `ssh`
//! stores is one Dure finds.

use super::resolve::Resolution;
use super::trusted::Filed;
use crate::session::{SshEndpoint, openssh_host_key_algorithms};
use std::collections::BTreeSet;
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
    /// Dure's own file of keys a person accepted in Dure
    /// ([`super::OpenSsh::with_accepted_keys`]). Its keys count only while the
    /// files above hold none for `entry`, and only for a Host Dure reaches
    /// itself: `ssh` checks a jump host and never reads this file.
    pub accepted_in_dure: Option<PathBuf>,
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
            accepted_in_dure: None,
            connect,
        }
    }

    /// The same Host, also trusting the keys a person accepted in Dure that
    /// `file` keeps.
    #[must_use]
    pub(super) fn with_accepted_in_dure(mut self, file: Option<&Path>) -> Self {
        self.accepted_in_dure = file.map(Path::to_path_buf);
        self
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

    /// The same command logging in with the key file at `path` and no other,
    /// as a caller that names its own key does.
    #[must_use]
    pub fn with_identity_file(self, path: &str) -> Self {
        let mut command = self.with_option("IdentitiesOnly=yes".into());
        command.options.extend(["-i".into(), path.into()]);
        command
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

    /// The same command letting `ssh` add the server's other host keys once it
    /// has logged in, checking the server by the key it knows.
    #[must_use]
    pub fn adding_host_keys(self) -> Self {
        self.with_option("UpdateHostKeys=yes".into())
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

/// What a person does about a server that showed a host key other than the
/// ones on file for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OtherHostKey {
    /// The server may still have the key on file, of a type this client did not
    /// ask for first. `ssh` adds the others only after checking the server by
    /// the key it knows, so this is also the safe guess where the type shown is
    /// not known.
    AnotherType {
        name: String,
        /// The type shown, as `ED25519`, `ECDSA` or `RSA`, where it is known.
        shown: Option<String>,
        /// The types on file, named the same way.
        known: Vec<String>,
        /// The command that logs in and adds the others.
        connect: String,
    },
    /// The server no longer has the key on file: it was changed, or this is
    /// another machine.
    Changed {
        name: String,
        /// Where the old key is on file.
        on_file: Vec<OnFile>,
        /// The command that shows the new key to accept.
        connect: String,
        /// Whether `ssh` keeps a key accepted with `connect`
        /// ([`KnownHost::remembers_accepted_keys`]).
        keeps_keys: bool,
    },
}

/// Where an old key is on file, and how to remove it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OnFile {
    pub file: String,
    pub lines: Vec<usize>,
    /// The command that removes it, or `None` for a file the machine's
    /// administrator keeps, or Dure's own.
    pub forget: Option<String>,
    /// Whether it is Dure's own file of keys a person accepted in Dure. What
    /// to do there is the person's, in the app: the sentence never names it.
    pub kept_by_dure: bool,
}

impl OtherHostKey {
    /// A server whose old key is on file where `filed` says ([`super::filed_at`]).
    pub(super) fn changed(known_host: &KnownHost, filed: &[Filed]) -> Self {
        Self::Changed {
            name: known_host.entry.clone(),
            on_file: filed
                .iter()
                .map(|filed| OnFile {
                    file: filed.file.display().to_string(),
                    lines: filed.lines.clone(),
                    forget: (!filed.global && !filed.dure)
                        .then(|| forget_command(&filed.name, &filed.file)),
                    kept_by_dure: filed.dure,
                })
                .collect(),
            connect: known_host.connect.to_string(),
            keeps_keys: known_host.remembers_accepted_keys(),
        }
    }

    /// A server that showed a key of `shown_type` (as `ssh-ed25519`), with keys
    /// of `known_types` on file that it was not asked for first.
    pub(super) fn another_type(
        known_host: &KnownHost,
        shown_type: Option<&str>,
        known_types: &BTreeSet<String>,
    ) -> Self {
        // Two ECDSA keys of different curves are named by their curves.
        let short = |key_type: &str| key_type_name(key_type, false);
        let collides = shown_type
            .is_some_and(|shown| known_types.iter().any(|known| short(known) == short(shown)));
        let named = |key_type: &str| key_type_name(key_type, collides);
        let mut known = known_types
            .iter()
            .map(|known| named(known))
            .collect::<Vec<_>>();
        known.dedup();
        Self::AnotherType {
            name: known_host.entry.clone(),
            shown: shown_type.map(named),
            known,
            connect: known_host.connect.clone().adding_host_keys().to_string(),
        }
    }

    /// What to do, in English.
    #[must_use]
    pub fn sentence(&self) -> String {
        match self {
            Self::AnotherType {
                name,
                shown,
                known,
                connect,
            } => {
                let shown = shown
                    .as_ref()
                    .map_or_else(|| "another".to_owned(), |shown| format!("an {shown}"));
                let on_file = match known.as_slice() {
                    [one] => format!("its {one} key is"),
                    many => format!("its {} keys are", many.join(" and ")),
                };
                format!(
                    "{name} showed {shown} host key, but only {on_file} on file. Connect once \
                     with `{connect}` and log in fully. ssh checks the server by the key it knows \
                     and adds the others. Then try again. If ssh says the key has changed, ask \
                     whoever runs the server first. If this message comes back after a full \
                     login, that key may be on file under another name, and ssh does not add it \
                     twice: copy its line in known_hosts and put {name} in place of the name \
                     it starts with."
                )
            }
            Self::Changed {
                name,
                on_file,
                connect,
                keeps_keys,
            } => {
                // A key the person accepted in Dure counts only while no file of
                // theirs holds one, so accepting the new key with `ssh` is
                // enough there.
                let removal = on_file
                    .iter()
                    .filter(|on_file| !on_file.kept_by_dure)
                    .map(|on_file| {
                        let lines = lines_text(&on_file.lines);
                        let file = &on_file.file;
                        match &on_file.forget {
                            Some(forget) => format!(" ({file}, {lines}) with `{forget}`"),
                            None => format!(
                                " ({file}, {lines}), which whoever manages this computer has to \
                                 change"
                            ),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" and");
                if removal.is_empty() && !keeps_keys {
                    return format!(
                        "{name} showed a different host key than the one on file. Ask whoever \
                         runs the server whether it was changed. The SSH config keeps no \
                         known_hosts file for {name}, so a key accepted with ssh would be \
                         forgotten: only if they confirm it, put a real file first in its \
                         UserKnownHostsFile, then connect once with `{connect}`, and check and \
                         accept the new key."
                    );
                }
                if removal.is_empty() {
                    return format!(
                        "{name} showed a different host key than the one on file. Ask whoever \
                         runs the server whether it was changed. Only if they confirm it, \
                         connect once with `{connect}`, and check and accept the new key."
                    );
                }
                format!(
                    "{name} showed a different host key than the one on file. Ask whoever runs \
                     the server whether it was changed. Only if they confirm it, remove the old \
                     key{removal}, then connect once with `{connect}`, and check and accept the \
                     new key. Removing a line forgets every server it names, and each of the \
                     others is asked about again."
                )
            }
        }
    }
}

/// `line 3`, `lines 3 and 7`, `lines 3, 5 and 7`.
fn lines_text(lines: &[usize]) -> String {
    match lines {
        [one] => format!("line {one}"),
        [rest @ .., last] => {
            let rest = rest.iter().map(ToString::to_string).collect::<Vec<_>>();
            format!("lines {} and {last}", rest.join(", "))
        }
        [] => "no line".to_owned(),
    }
}

/// The command that removes the keys filed under `name` from `file`.
fn forget_command(name: &str, file: &Path) -> String {
    forget_command_in(Shell::HERE, name, file)
}

fn forget_command_in(shell: Shell, name: &str, file: &Path) -> String {
    format!(
        "ssh-keygen -R {} -f {}",
        shell.word(name),
        shell.word(&file.display().to_string())
    )
}

/// A key type as `ssh` names it to a person: `ED25519`, `ECDSA`, `RSA`, with
/// an ECDSA key's curve where `with_curve`.
fn key_type_name(key_type: &str, with_curve: bool) -> String {
    let name = match key_type {
        "ssh-ed25519" => "ED25519",
        "ssh-rsa" => "RSA",
        "ssh-dss" => "DSA",
        "ecdsa-sha2-nistp256" if with_curve => "ECDSA P-256",
        "ecdsa-sha2-nistp384" if with_curve => "ECDSA P-384",
        "ecdsa-sha2-nistp521" if with_curve => "ECDSA P-521",
        other if other.starts_with("ecdsa-sha2-") => "ECDSA",
        other if other.starts_with("sk-ssh-ed25519") => "ED25519-SK",
        other if other.starts_with("sk-ecdsa-sha2-") => "ECDSA-SK",
        other => other,
    };
    name.to_owned()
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
    fn the_command_that_forgets_a_hosts_keys_names_its_file() {
        assert_eq!(
            forget_command_in(
                Shell::Posix,
                "[db.example]:2222",
                Path::new("/home/me/.ssh/known_hosts")
            ),
            "ssh-keygen -R '[db.example]:2222' -f /home/me/.ssh/known_hosts"
        );
        assert_eq!(lines_text(&[3]), "line 3");
        assert_eq!(lines_text(&[3, 5, 7]), "lines 3, 5 and 7");
    }

    #[test]
    fn another_key_type_is_told_from_a_changed_key() {
        let known_host = KnownHost {
            entry: "db.corp".into(),
            entry_without_port: None,
            user_files: vec!["/home/me/.ssh/known_hosts".into()],
            global_files: Vec::new(),
            revoked_keys: None,
            known_hosts_command: false,
            accepted_in_dure: None,
            connect: ConnectCommand::to_alias("db"),
        };
        let types = |names: &[&str]| {
            names
                .iter()
                .map(ToString::to_string)
                .collect::<BTreeSet<_>>()
        };
        let rsa = types(&["ssh-rsa"]);
        let another = OtherHostKey::another_type(&known_host, Some("ssh-ed25519"), &rsa);
        assert!(
            matches!(&another, OtherHostKey::AnotherType { shown: Some(shown), known, connect, .. }
                if shown == "ED25519" && known == &["RSA"] && connect.contains("-o UpdateHostKeys=yes -- db")),
            "{another:?}"
        );
        assert!(
            another.sentence().starts_with(
                "db.corp showed an ED25519 host key, but only its RSA key is on file."
            ),
            "{}",
            another.sentence()
        );
        let unread = OtherHostKey::another_type(&known_host, None, &rsa);
        assert!(
            unread
                .sentence()
                .starts_with("db.corp showed another host key")
        );
        let curves = OtherHostKey::another_type(
            &known_host,
            Some("ecdsa-sha2-nistp384"),
            &types(&["ecdsa-sha2-nistp256"]),
        );
        assert!(
            curves.sentence().starts_with(
                "db.corp showed an ECDSA P-384 host key, but only its ECDSA P-256 key is on file."
            ),
            "{}",
            curves.sentence()
        );

        let filed = [
            Filed {
                file: "/home/me/.ssh/known_hosts".into(),
                name: "db.corp".into(),
                lines: vec![3],
                global: false,
                dure: false,
            },
            Filed {
                file: "/etc/ssh/ssh_known_hosts".into(),
                name: "db.corp".into(),
                lines: vec![1, 9],
                global: true,
                dure: false,
            },
            Filed {
                file: "/home/me/.dure/ssh/known_hosts".into(),
                name: "db.corp".into(),
                lines: vec![2],
                global: false,
                dure: true,
            },
        ];
        let changed = OtherHostKey::changed(&known_host, &filed);
        let OtherHostKey::Changed { on_file, .. } = &changed else {
            panic!("{changed:?}");
        };
        assert_eq!(on_file.len(), 3);
        assert!(on_file[1].forget.is_none());
        assert!(on_file[2].forget.is_none() && on_file[2].kept_by_dure);
        let sentence = changed.sentence();
        assert!(
            sentence.contains("remove the old key (/home/me/.ssh/known_hosts, line 3) with `ssh-keygen -R db.corp -f /home/me/.ssh/known_hosts` and (/etc/ssh/ssh_known_hosts, lines 1 and 9), which whoever manages this computer has to change, then connect once with `ssh "),
            "{sentence}"
        );
        assert!(!sentence.contains(".dure"), "{sentence}");

        // Kept only by Dure: the person accepts the new key with `ssh`, and
        // nothing names Dure's file.
        let changed = OtherHostKey::changed(&known_host, &filed[2..]);
        let sentence = changed.sentence();
        assert!(
            sentence.contains("Only if they confirm it, connect once with `ssh ")
                && !sentence.contains("ssh-keygen")
                && !sentence.contains(".dure"),
            "{sentence}"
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
