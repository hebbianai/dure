//! Where a saved Host is taken to be, over the real `ssh -G` and `ssh-keygen`.
//! The config and known_hosts are scratch files, never the user's `~/.ssh`.
//! `ssh` also reads the machine's own `/etc/ssh/ssh_config`, as it does for
//! every connection, after the options set here. Nothing here dials: the
//! `.test` names resolve nowhere.

use super::*;
use crate::{SavedAlias, SshEndpoint};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const LIMIT: Duration = Duration::from_secs(30);
const HOME: &str = "[home.test]:2222";
const OFFICE: &str = "[office.test]:2222";

/// A person's SSH config and known_hosts, and two machines' host keys.
struct Desk {
    directory: tempfile::TempDir,
}

impl Desk {
    /// Each test names its own `alias`: the key a machine presented is kept
    /// for the whole process.
    fn with_alias(alias: &str, host_name: &str) -> Self {
        let desk = Self {
            directory: tempfile::tempdir().unwrap(),
        };
        for machine in ["saved", "another"] {
            let made = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
                .arg(desk.path(machine))
                .status()
                .unwrap();
            assert!(made.success());
        }
        desk.configure(alias, host_name, "known_hosts");
        desk.trust(&[]);
        desk
    }

    /// `alias` leads to `host_name`, whose key is checked in the file
    /// `known_hosts` of this desk.
    fn configure(&self, alias: &str, host_name: &str, known_hosts: &str) {
        fs::write(
            self.path("config"),
            format!(
                "Host {alias}\n HostName {host_name}\n Port 2222\n User dev\n\
                 Host *\n UserKnownHostsFile \"{}\"\n GlobalKnownHostsFile none\n \
                 KnownHostsCommand none\n RevokedHostKeys none\n",
                self.path(known_hosts).display()
            ),
        )
        .unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    /// `(name, machine)` lines, in the file `file` of this desk.
    fn file_keys(&self, file: &str, entries: &[(&str, &str)]) {
        let lines = entries
            .iter()
            .map(|(name, machine)| {
                let key = fs::read_to_string(self.path(&format!("{machine}.pub"))).unwrap();
                format!("{name} {}\n", key.trim())
            })
            .collect::<String>();
        fs::write(self.path(file), lines).unwrap();
    }

    fn trust(&self, entries: &[(&str, &str)]) {
        self.file_keys("known_hosts", entries);
    }

    /// The machine's fingerprint, as `ssh-keygen -l` prints it.
    fn pin(&self, machine: &str) -> String {
        let printed = Command::new("ssh-keygen")
            .arg("-lf")
            .arg(self.path(&format!("{machine}.pub")))
            .output()
            .unwrap();
        let printed = String::from_utf8(printed.stdout).unwrap();
        printed.split_whitespace().nth(1).unwrap().to_string()
    }

    fn openssh(&self) -> OpenSsh {
        OpenSsh::new("ssh", self.path("config"))
    }

    /// Where the Host saved as `dev` at `home.test` goes, through `alias`.
    fn locate(&self, alias: &str, sends_password: bool) -> Result<Located, NotLocated> {
        let home = home();
        let saved = SavedHost {
            sends_password,
            ..at_home(&home)
        };
        self.openssh()
            .locate_saved_machine(saved, Some(alias), LIMIT)
    }
}

fn home() -> SshEndpoint {
    SshEndpoint {
        host: "home.test".into(),
        port: 2222,
    }
}

/// The Host saved as `dev` at `home`, which logs in with a key.
fn at_home(home: &SshEndpoint) -> SavedHost<'_> {
    SavedHost {
        endpoint: home,
        user: "dev",
        reached: SavedAlias::default(),
        sends_password: false,
    }
}

fn route_code(refused: Result<Located, NotLocated>) -> &'static str {
    match refused {
        Err(NotLocated::Route(error)) => error.code(),
        other => panic!("expected a refused route, got {other:?}"),
    }
}

#[test]
fn a_host_where_it_was_saved_is_pinned_to_the_keys_trusted_there() {
    let desk = Desk::with_alias("at-home", "home.test");
    let unknown = desk.locate("at-home", false).unwrap();
    assert_eq!(unknown.pins(), Err(Untrusted::Unknown));

    desk.trust(&[(HOME, "saved")]);
    let located = desk.locate("at-home", true).unwrap();
    assert_eq!(located.same_machine, None);
    assert_eq!(located.pins(), Ok(vec![desk.pin("saved")]));
}

/// Dure's own file of keys a person accepted pins a Host their files say
/// nothing about.
#[test]
fn a_key_accepted_in_dure_pins_the_host() {
    let desk = Desk::with_alias("accepted", "home.test");
    desk.file_keys("accepted_in_dure", &[(HOME, "saved")]);
    let home = home();
    let openssh = desk
        .openssh()
        .with_accepted_keys(desk.path("accepted_in_dure"));
    for alias in [None, Some("accepted")] {
        let located = openssh
            .locate_saved_machine(at_home(&home), alias, LIMIT)
            .unwrap();
        assert_eq!(located.pins(), Ok(vec![desk.pin("saved")]), "{alias:?}");
    }
}

/// The office knows two machines by one name. Only the key the saved machine
/// is known by at home pins the Host there.
#[test]
fn an_alias_that_leads_elsewhere_is_pinned_to_the_saved_machine_alone() {
    let desk = Desk::with_alias("roams", "office.test");
    desk.trust(&[(HOME, "saved"), (OFFICE, "saved"), (OFFICE, "another")]);
    let located = desk.locate("roams", false).unwrap();
    assert_eq!(located.destination.endpoint.host, "office.test");
    assert_eq!(located.same_machine, Some(vec![desk.pin("saved")]));
    assert_eq!(located.pins(), Ok(vec![desk.pin("saved")]));
    let keys = located.trusted_keys().unwrap();
    let pins = keys.iter().map(|key| &key.fingerprint).collect::<Vec<_>>();
    assert_eq!(pins, [&desk.pin("saved")]);

    // A saved password is for the address it was saved with.
    assert_eq!(
        route_code(desk.locate("roams", true)),
        "hmux_ssh_alias_moved"
    );
}

#[test]
fn an_alias_that_leads_to_another_machine_is_refused() {
    let desk = Desk::with_alias("moved", "office.test");
    for trusted in [
        // Trusted there, but nothing says it is the saved machine.
        &[(OFFICE, "another")][..],
        &[(HOME, "saved"), (OFFICE, "another")],
        // Two keys of one type at home are not one machine's.
        &[(HOME, "saved"), (HOME, "another"), (OFFICE, "saved")],
    ] {
        desk.trust(trusted);
        let refused = desk.locate("moved", false);
        assert_eq!(route_code(refused), "hmux_ssh_alias_moved", "{trusted:?}");
    }
}

/// The refusal carries which name has no key, for the caller to word.
#[test]
fn an_alias_that_leads_to_an_unknown_machine_names_it() {
    let desk = Desk::with_alias("unknown", "office.test");
    desk.trust(&[(HOME, "saved")]);
    match desk.locate("unknown", false) {
        Err(NotLocated::Untrusted { known_host, why }) => {
            assert_eq!(
                (known_host.entry.as_str(), why),
                (OFFICE, Untrusted::Unknown)
            );
        }
        other => panic!("expected an untrusted machine, got {other:?}"),
    }
}

/// Once the saved machine presented its key, that key tells it in place of the
/// ones filed under its name.
#[test]
fn the_key_the_saved_machine_presented_decides() {
    let desk = Desk::with_alias("presented", "office.test");
    let home = home();
    let place = at_home(&home).place("presented");

    // Two keys of one type at home say nothing until one was presented.
    desk.trust(&[(HOME, "saved"), (HOME, "another"), (OFFICE, "saved")]);
    place.record_presented(&desk.pin("saved"));
    let located = desk.locate("presented", false).unwrap();
    assert_eq!(located.pins(), Ok(vec![desk.pin("saved")]));

    // The files alone would follow it: the one key at home is at the office.
    desk.trust(&[(HOME, "saved"), (OFFICE, "saved")]);
    place.record_presented(&desk.pin("another"));
    assert_eq!(
        route_code(desk.locate("presented", false)),
        "hmux_ssh_alias_moved"
    );
}

/// Keys in other known_hosts files than the Host was saved with say nothing
/// about its machine, at its own address too.
#[test]
fn keys_in_other_known_hosts_files_do_not_tell_the_saved_machine() {
    let desk = Desk::with_alias("refiled", "home.test");
    desk.trust(&[(HOME, "saved")]);
    desk.file_keys("other_known_hosts", &[(HOME, "saved")]);
    let located = desk.locate("refiled", false).unwrap();
    let route_digest = located.destination.route_digest.unwrap().to_string();
    let home = home();
    let saved = SavedHost {
        reached: SavedAlias {
            known_as: None,
            route_digest: Some(&route_digest),
        },
        ..at_home(&home)
    };
    let locate = || {
        desk.openssh()
            .locate_saved_machine(saved, Some("refiled"), LIMIT)
    };
    assert_eq!(locate().unwrap().same_machine, None);

    desk.configure("refiled", "home.test", "other_known_hosts");
    assert_eq!(route_code(locate()), "hmux_ssh_alias_rerouted");

    // The key it presented where it was saved does.
    saved.place("refiled").record_presented(&desk.pin("saved"));
    assert_eq!(locate().unwrap().pins(), Ok(vec![desk.pin("saved")]));
}
