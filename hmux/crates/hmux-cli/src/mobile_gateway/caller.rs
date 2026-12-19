//! Who opened this gateway, read from its own command line, once, as it starts.
//!
//! # Why the command line
//!
//! A phone's key is bound to a forced command. Whatever the phone asks sshd
//! for — a shell, a command, a subsystem, an empty command — the line its key
//! is bound to runs as written. So the gateway's command line is the one fact
//! about a connection that its phone can't change, and it says what the
//! connection may start, end or type into. The environment can't say who: a
//! shell request leaves `SSH_ORIGINAL_COMMAND` unset, so a gateway that went
//! by that variable took such a phone for the person. Here the variable only
//! refuses, and only a line that says nothing
//! ([`forced_command_replaced_a_request`]); so does the account such a line
//! runs in ([`Account`]). The listing reports the same variable on its own,
//! and nothing decides by the report.
//!
//! # What the line says
//!
//! - `--login person`: the desktop app and the CLI over the person's own
//!   login, for themselves. Everything.
//! - `--login phone`: a phone a computer's phone hub serves, through that
//!   computer's own gateway or one the hub opens on another Host over the
//!   person's login. What its pairing allows, like a phone's key line.
//! - Neither: a phone's key line as pairing writes it, or an older Dure that
//!   predates `--login`. A line with `--allow-create` is a phone's that may
//!   start sessions, because no Dure ever sent that option. A line without it
//!   can be either, so it is served as an older Dure only where no phone may
//!   have opened it: sshd replaced no request with it, and no phone key of
//!   this account would open the gateway with it ([`Account`]). Both are read
//!   once, when the gateway starts.
//!
//! `--role` is the other half of a line, and it is read where an attach is
//! admitted: it decides whether an attach may type, not what this decides.

use super::{ErrorCode, GatewayRefusal};
use crate::pairing::authorized_keys::AuthorizedKeysFile;
use crate::pairing::devices::DeviceRegistry;
use crate::pairing::entry::forced_command_of;
use clap::ValueEnum;
use std::path::{Path, PathBuf};

/// Who our own programs say opened the gateway (`--login`).
///
/// The spellings are [`hmux_client::gateway_invocation`]'s, which the
/// programs that send them use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum GatewayLogin {
    /// The person's own login.
    Person,
    /// A phone that a computer's phone hub serves.
    Phone,
}

/// What a request asks the gateway to do to this box's sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    /// Start a session.
    Start,
    /// End a session that was started and never shown.
    End,
    /// Type into a session by request rather than through an attach.
    Type,
}

/// What a gateway's command line says of who opened it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Line {
    login: Option<GatewayLogin>,
    allow_create: bool,
}

/// What this gateway's command line lets its caller do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Caller {
    line: Line,
    /// For a line that says nothing: whether a phone may have opened it, as
    /// read when the gateway started. `false` for every other line.
    phone_may_have_opened: bool,
}

/// Why a caller may not make a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Withheld {
    /// The line is a phone's and doesn't allow it.
    Phone,
    /// Nothing on the line says who this is, and a phone may have opened it.
    Unnamed,
}

impl Line {
    /// A line that says neither who opened the gateway nor that it may start
    /// sessions.
    const SAYS_NOTHING: Self = Self {
        login: None,
        allow_create: false,
    };

    /// The line a gateway command line is, or `None` for one that doesn't
    /// parse as the gateway.
    ///
    /// Read word by word, as a shell reads the plain words pairing writes. A
    /// gateway's options that a shell would read otherwise (quoted, escaped,
    /// expanded or joined by an operator) are not read at all: such a line
    /// gets `None`, as one that doesn't parse.
    fn of_command(command: &str) -> Option<Self> {
        let (_, options) = command.split_once("mobile-gateway")?;
        if options.contains(|character: char| SHELL_READS.contains(character)) {
            return None;
        }
        let words: Vec<&str> = command
            .split_whitespace()
            .map(|word| word.trim_matches(|quote| quote == '"' || quote == '\''))
            .collect();
        let gateway = words.iter().position(|word| *word == "mobile-gateway")?;
        let argv = std::iter::once("hmux").chain(words[gateway..].iter().copied());
        match <crate::Cli as clap::Parser>::try_parse_from(argv)
            .ok()?
            .command
        {
            crate::Command::MobileGateway(args) => Some(Self {
                login: args.login,
                allow_create: args.allow_create,
            }),
            _ => None,
        }
    }
}

impl Caller {
    /// The caller of the gateway this process serves, read once, as it
    /// starts: a phone whose key line is removed while its connection is open
    /// changes nothing by it.
    pub(crate) fn of_this_gateway(login: Option<GatewayLogin>, allow_create: bool) -> Self {
        Self::read(
            Line {
                login,
                allow_create,
            },
            forced_command_replaced_a_request,
            || Account::of_this_process().has_unnamed_phone(),
        )
    }

    /// The caller `line` makes, asking whether sshd replaced a request with
    /// it, and then the account, only for a line that says nothing.
    fn read(
        line: Line,
        replaced_a_request: impl FnOnce() -> bool,
        unnamed_phone: impl FnOnce() -> bool,
    ) -> Self {
        Self {
            line,
            phone_may_have_opened: line == Line::SAYS_NOTHING
                && (replaced_a_request() || unnamed_phone()),
        }
    }

    /// Whether this caller may make `change`.
    pub(super) fn may(self, change: Change) -> Result<(), GatewayRefusal> {
        self.decide(change)
            .map_err(|withheld| refusal(change, withheld))
    }

    fn decide(self, change: Change) -> Result<(), Withheld> {
        let paired_for = change == Change::Start && self.line.allow_create;
        match self.line.login {
            Some(GatewayLogin::Person) => Ok(()),
            _ if paired_for => Ok(()),
            Some(GatewayLogin::Phone) => Err(Withheld::Phone),
            // No Dure sends `--allow-create`: this line is a phone's.
            None if self.line.allow_create => Err(Withheld::Phone),
            None if self.phone_may_have_opened => Err(Withheld::Unnamed),
            None => Ok(()),
        }
    }
}

/// Whether `SSH_ORIGINAL_COMMAND` is set: sshd sets it when it runs a forced
/// command in place of a request, an older hub sets it for the gateway it
/// opens, and a process can inherit it.
///
/// The variable never grants and never names anybody. When it's set, a line
/// that says nothing is refused, so setting it only refuses its setter. Taken
/// away (a shell request leaves it unset), it leaves the account check to
/// apply. With `--login` or `--allow-create` on the line it isn't read at
/// all. It is set for a phone's key, an older hub's gateway, and a person's
/// key with a wrapper command, where a current Dure says `--login person`.
fn forced_command_replaced_a_request() -> bool {
    std::env::var_os("SSH_ORIGINAL_COMMAND").is_some()
}

/// Characters by which a shell reads a word other than as written.
const SHELL_READS: &str = "\"'\\$`;&|<>(){}*?[]~#!";

fn refusal(change: Change, withheld: Withheld) -> GatewayRefusal {
    let phone = match change {
        Change::Start => {
            "a phone's key starts sessions only if it was paired for that, with --allow-create"
        }
        Change::End => "a phone's key ends no session through this gateway",
        Change::Type => "a phone's key types only through an attach its pairing allows",
    };
    let message = match withheld {
        Withheld::Phone => phone.to_string(),
        // A phone's line that says nothing is the likelier caller, so it is
        // told first.
        Withheld::Unnamed => {
            format!("{phone}. If this came from Dure on a computer: Update Dure")
        }
    };
    GatewayRefusal::new(ErrorCode::AuthorizationDenied, message)
}

/// The account this gateway runs as, as far as its phone keys go.
struct Account {
    home: Option<PathBuf>,
}

impl Account {
    /// The account whose home is `$HOME`. sshd sets it for every login.
    fn of_this_process() -> Self {
        Self {
            home: dirs::home_dir(),
        }
    }

    #[cfg(test)]
    fn in_home(home: &Path) -> Self {
        Self {
            home: Some(home.to_path_buf()),
        }
    }

    /// Whether a phone key of this account would open the gateway with a line
    /// that says nothing of who opened it and doesn't let it start sessions.
    ///
    /// Read from the files sshd reads keys from by default, and from Hmux's
    /// own record of the phones paired from this account, which pairing
    /// writes on the computer that paired them. A file that isn't there holds
    /// no such key; one that can't be read is taken to hold one, as is an
    /// account whose home is unknown.
    fn has_unnamed_phone(&self) -> bool {
        let Some(home) = &self.home else {
            return true;
        };
        AuthorizedKeysFile::read_by_sshd_by_default(home)
            .iter()
            .any(|file| key_file_binds_unnamed_phone(file))
            || record_binds_unnamed_phone(home)
    }
}

fn key_file_binds_unnamed_phone(file: &Path) -> bool {
    match std::fs::read(file) {
        Ok(bytes) => String::from_utf8_lossy(&bytes)
            .lines()
            .any(binds_unnamed_phone),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

fn record_binds_unnamed_phone(home: &Path) -> bool {
    match DeviceRegistry::load(DeviceRegistry::path_in_home(home)) {
        Ok(record) => record
            .devices()
            .iter()
            .any(|device| binds_unnamed_phone(&device.authorized_keys_entry)),
        Err(_) => true,
    }
}

/// Whether `line` binds its key to the gateway with a line that says nothing
/// of who opened it and doesn't let it start sessions. A gateway line that
/// can't be read counts as one.
fn binds_unnamed_phone(line: &str) -> bool {
    forced_command_of(line).is_some_and(|command| {
        command.contains("mobile-gateway")
            && Line::of_command(&command).is_none_or(|line| line == Line::SAYS_NOTHING)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_client::gateway_invocation::{
        LOGIN_OPTION, PERSON_LOGIN, PHONE_LOGIN, pairing_invocation,
    };

    const LOGINS: [Option<GatewayLogin>; 3] =
        [None, Some(GatewayLogin::Person), Some(GatewayLogin::Phone)];
    const CHANGES: [Change; 3] = [Change::Start, Change::End, Change::Type];
    const ANSWERS: [bool; 2] = [false, true];

    /// What a caller gets for `change`, with sshd having replaced a request
    /// or not and the account holding an unnamed phone or not.
    fn decided(
        login: Option<GatewayLogin>,
        allow_create: bool,
        change: Change,
        replaced_a_request: bool,
        unnamed_phone: bool,
    ) -> Result<(), Withheld> {
        Caller::read(
            Line {
                login,
                allow_create,
            },
            || replaced_a_request,
            || unnamed_phone,
        )
        .decide(change)
    }

    #[test]
    fn the_persons_own_login_makes_every_change() {
        for allow_create in ANSWERS {
            for change in CHANGES {
                for replaced_a_request in ANSWERS {
                    for unnamed_phone in ANSWERS {
                        assert_eq!(
                            decided(
                                Some(GatewayLogin::Person),
                                allow_create,
                                change,
                                replaced_a_request,
                                unnamed_phone
                            ),
                            Ok(())
                        );
                    }
                }
            }
        }
    }

    /// A phone, named by the hub or by its key line, starts a session only if
    /// its line has `--allow-create`, and ends or types into none by request.
    #[test]
    fn a_phone_starts_sessions_only_if_its_line_allows_it() {
        for login in [Some(GatewayLogin::Phone), None] {
            for replaced_a_request in ANSWERS {
                for unnamed_phone in ANSWERS {
                    let decided = |allow_create, change| {
                        decided(
                            login,
                            allow_create,
                            change,
                            replaced_a_request,
                            unnamed_phone,
                        )
                    };
                    for change in [Change::End, Change::Type] {
                        assert_eq!(
                            decided(true, change),
                            Err(Withheld::Phone),
                            "{login:?} {change:?}"
                        );
                    }
                    assert_eq!(decided(true, Change::Start), Ok(()));
                    if login.is_some() {
                        for change in CHANGES {
                            assert_eq!(decided(false, change), Err(Withheld::Phone), "{change:?}");
                        }
                    }
                }
            }
        }
    }

    /// A line that says nothing is an older Dure's where no phone may have
    /// opened it: sshd replaced no request with it and the account holds no
    /// unnamed phone. Everywhere else it is refused.
    #[test]
    fn a_line_that_says_nothing_is_refused_where_a_phone_may_have_opened_it() {
        for change in CHANGES {
            for replaced_a_request in ANSWERS {
                for unnamed_phone in ANSWERS {
                    let expected = if replaced_a_request || unnamed_phone {
                        Err(Withheld::Unnamed)
                    } else {
                        Ok(())
                    };
                    assert_eq!(
                        decided(None, false, change, replaced_a_request, unnamed_phone),
                        expected,
                        "{change:?} {replaced_a_request} {unnamed_phone}"
                    );
                }
            }
        }
    }

    /// The variable, and then the account, are read only for a line that
    /// can't say on its own, and only once, whatever is asked after.
    #[test]
    fn the_variable_and_the_account_are_read_once_and_only_for_a_line_that_says_nothing() {
        for login in LOGINS {
            for allow_create in ANSWERS {
                for replaced in ANSWERS {
                    let (mut variable_reads, mut account_reads) = (0, 0);
                    let caller = Caller::read(
                        Line {
                            login,
                            allow_create,
                        },
                        || {
                            variable_reads += 1;
                            replaced
                        },
                        || {
                            account_reads += 1;
                            true
                        },
                    );
                    for change in CHANGES {
                        let _ = caller.decide(change);
                    }
                    let says_nothing = login.is_none() && !allow_create;
                    assert_eq!(
                        (variable_reads, account_reads),
                        (
                            usize::from(says_nothing),
                            usize::from(says_nothing && !replaced)
                        ),
                        "{login:?} {allow_create} {replaced}"
                    );
                }
            }
        }
    }

    /// A phone's key line removed after the gateway started leaves the
    /// account as the gateway read it then.
    #[test]
    fn a_key_line_removed_after_the_gateway_started_changes_nothing_it_decides() {
        let watching = format!(
            "command=\"{}\",restrict ssh-ed25519 AAAA",
            pairing_invocation(false, false).replace('"', "\\\"")
        );
        let home = home_with(&[(".ssh/authorized_keys", watching.as_str())]);
        let account = Account::in_home(home.path());
        let caller = Caller::read(Line::SAYS_NOTHING, || false, || account.has_unnamed_phone());
        std::fs::remove_file(home.path().join(".ssh/authorized_keys")).unwrap();
        assert!(!account.has_unnamed_phone());
        for change in CHANGES {
            assert_eq!(caller.decide(change), Err(Withheld::Unnamed), "{change:?}");
        }
    }

    #[test]
    fn the_spellings_our_programs_send_parse_as_the_logins_they_name() {
        for (spelling, login) in [
            (PERSON_LOGIN, GatewayLogin::Person),
            (PHONE_LOGIN, GatewayLogin::Phone),
        ] {
            let command = format!("hmux mobile-gateway {LOGIN_OPTION} {spelling}");
            assert_eq!(
                Line::of_command(&command),
                Some(Line {
                    login: Some(login),
                    allow_create: false
                })
            );
        }
    }

    /// Each line pairing writes, read back from a key file: the two without
    /// `--allow-create` are phones an older Dure can't be told from.
    #[test]
    fn a_pairing_line_without_allow_create_is_an_unnamed_phone() {
        for typing in [false, true] {
            for allow_create in [false, true] {
                let line = format!(
                    "command=\"{}\",restrict ssh-ed25519 AAAA hmux-pairing:phone",
                    pairing_invocation(typing, allow_create).replace('"', "\\\"")
                );
                assert_eq!(binds_unnamed_phone(&line), !allow_create, "{line}");
            }
        }
        for not_a_phone in [
            "ssh-ed25519 AAAA person@laptop",
            "command=\"git-shell -c \\\"$SSH_ORIGINAL_COMMAND\\\"\" ssh-ed25519 AAAA",
            "command=\"hmux mobile-gateway --login person\",restrict ssh-ed25519 AAAA",
        ] {
            assert!(!binds_unnamed_phone(not_a_phone), "{not_a_phone}");
        }
        // A gateway line this build can't read is taken to be one, as is one
        // whose options a shell would read otherwise than word by word.
        for unreadable in [
            "command=\"hmux mobile-gateway --no-such-option\",restrict ssh-ed25519 AAAA",
            "command=\"hmux mobile-gateway --workspace 'x --login person'\",restrict ssh-ed25519 AAAA",
            "command=\"hmux mobile-gateway --workspace \\\"x --allow-create\\\"\",restrict ssh-ed25519 AAAA",
            "command=\"hmux mobile-gateway $OPTIONS\",restrict ssh-ed25519 AAAA",
            "command=\"hmux mobile-gateway; hmux mobile-gateway --login person\",restrict ssh-ed25519 AAAA",
        ] {
            assert!(binds_unnamed_phone(unreadable), "{unreadable}");
        }
    }

    fn home_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        for (name, contents) in files {
            let path = home.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        home
    }

    fn record(entry: &str) -> String {
        serde_json::json!({
            "version": 1,
            "devices": [{
                "device_id": "phone",
                "device_name": "Phone",
                "fingerprint": "SHA256:x",
                "authorized_keys_entry": entry,
                "paired_at_unix_ms": 1,
                "hosts": []
            }]
        })
        .to_string()
    }

    #[test]
    fn an_account_holds_an_unnamed_phone_by_its_key_files_and_its_record() {
        let watching = format!(
            "command=\"{}\",restrict ssh-ed25519 AAAA",
            pairing_invocation(false, false).replace('"', "\\\"")
        );
        let starting = format!(
            "command=\"{}\",restrict ssh-ed25519 AAAA",
            pairing_invocation(false, true).replace('"', "\\\"")
        );
        let starting_record = record(&starting);
        let watching_record = record(&watching);
        for (files, holds) in [
            (vec![], false),
            (
                vec![(".ssh/authorized_keys", "ssh-ed25519 AAAA person\n")],
                false,
            ),
            (vec![(".ssh/authorized_keys", starting.as_str())], false),
            (vec![(".ssh/authorized_keys", watching.as_str())], true),
            (vec![(".ssh/authorized_keys2", watching.as_str())], true),
            (
                vec![(".hmux/paired-devices.json", starting_record.as_str())],
                false,
            ),
            (
                vec![(".hmux/paired-devices.json", watching_record.as_str())],
                true,
            ),
            (vec![(".hmux/paired-devices.json", "not a record")], true),
        ] {
            let home = home_with(&files);
            assert_eq!(
                Account::in_home(home.path()).has_unnamed_phone(),
                holds,
                "{files:?}"
            );
        }
    }

    #[test]
    fn a_key_file_that_cant_be_read_holds_one() {
        let home = tempfile::tempdir().unwrap();
        // A directory where the file would be can't be read by anyone.
        std::fs::create_dir_all(home.path().join(".ssh/authorized_keys")).unwrap();
        assert!(Account::in_home(home.path()).has_unnamed_phone());
        assert!(Account { home: None }.has_unnamed_phone());
    }
}
