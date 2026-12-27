//! Dure's file beside a person's own, over the real `ssh-keygen`. Every file is
//! a scratch one, never the user's.

use super::*;
use crate::route::{ConnectCommand, Untrusted, trusted_fingerprints};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

const NAME: &str = "[home.test]:2222";

/// A person's known_hosts, Dure's folder, and two machines' host keys.
struct Desk {
    directory: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        let desk = Self {
            directory: tempfile::tempdir().unwrap(),
        };
        for machine in ["accepted", "theirs"] {
            let made = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
                .arg(desk.path(machine))
                .status()
                .unwrap();
            assert!(made.success());
        }
        desk.trust(&[]);
        desk
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn keys(&self) -> AcceptedKeys {
        AcceptedKeys::at(self.path("ssh"))
    }

    /// The lines a person accepted in Dure.
    fn accept(&self, lines: &str) {
        fs::create_dir(self.path("ssh")).unwrap();
        fs::write(self.keys().known_hosts(), lines).unwrap();
    }

    fn line(&self, name: &str, machine: &str) -> String {
        let key = fs::read_to_string(self.path(&format!("{machine}.pub"))).unwrap();
        format!("{name} {}\n", key.trim())
    }

    /// The person's own file holds these `(name, machine)` lines.
    fn trust(&self, entries: &[(&str, &str)]) {
        let lines: String = entries
            .iter()
            .map(|(name, machine)| self.line(name, machine))
            .collect();
        fs::write(self.path("known_hosts"), lines).unwrap();
        forget_known_host_lookups();
    }

    fn pin(&self, machine: &str) -> String {
        let key = fs::read_to_string(self.path(&format!("{machine}.pub"))).unwrap();
        let blob = key.split_whitespace().nth(1).unwrap();
        crate::HostKey::from_wire(
            &base64::Engine::decode(&base64::engine::general_purpose::STANDARD, blob).unwrap(),
        )
        .unwrap()
        .fingerprint
    }

    fn known_host(&self) -> KnownHost {
        KnownHost {
            entry: NAME.into(),
            entry_without_port: None,
            user_files: vec![self.path("known_hosts")],
            global_files: Vec::new(),
            revoked_keys: None,
            known_hosts_command: false,
            accepted_in_dure: Some(self.keys().known_hosts()),
            connect: ConnectCommand::to_alias("home"),
        }
    }

    /// What a connection trusts, as it looks: it takes out what is superseded
    /// first, and goes on where that fails.
    fn pins(&self) -> Result<Vec<String>, Untrusted> {
        let known_host = self.known_host();
        let _ = self.keys().retire_superseded(&known_host);
        trusted_fingerprints(&known_host)
    }
}

#[test]
fn a_key_accepted_in_dure_goes_once_the_person_has_their_own() {
    let desk = Desk::new();
    let other = desk.line("other.test", "accepted");
    desk.accept(&(desk.line(NAME, "accepted") + &other));
    assert_eq!(desk.pins(), Ok(vec![desk.pin("accepted")]));

    desk.trust(&[(NAME, "theirs")]);
    assert_eq!(desk.pins(), Ok(vec![desk.pin("theirs")]));
    assert_eq!(
        fs::read_to_string(desk.keys().known_hosts()).unwrap(),
        other
    );

    desk.trust(&[]);
    assert_eq!(
        desk.pins(),
        Err(Untrusted::Unknown),
        "it fills no gap again"
    );
}

/// Where nothing can be written, the person's key is still the only one, and the
/// next connection tries to take Dure's out again.
#[test]
fn a_folder_that_cannot_be_written_never_trusts_the_old_key() {
    let desk = Desk::new();
    let keys = desk.keys();
    let line = desk.line(NAME, "accepted");
    desk.accept(&line);
    let mode = |mode| {
        fs::set_permissions(desk.path("ssh"), fs::Permissions::from_mode(mode)).unwrap();
    };
    desk.trust(&[(NAME, "theirs")]);

    mode(0o500);
    assert!(keys.retire_superseded(&desk.known_host()).is_err());
    assert_eq!(desk.pins(), Ok(vec![desk.pin("theirs")]));
    assert_eq!(fs::read_to_string(keys.known_hosts()).unwrap(), line);

    mode(0o700);
    assert_eq!(desk.pins(), Ok(vec![desk.pin("theirs")]));
    assert_eq!(fs::read_to_string(keys.known_hosts()).unwrap(), "");
}

#[test]
fn one_writer_at_a_time() {
    let desk = Desk::new();
    desk.accept("");
    let held = desk.keys().lock().unwrap();
    let another = File::open(desk.path("ssh").join(".lock")).unwrap();
    let refused = another.try_lock_exclusive().unwrap_err();
    assert_eq!(
        refused.raw_os_error(),
        fs2::lock_contended_error().raw_os_error()
    );
    drop(held);
    another.try_lock_exclusive().unwrap();
}

/// A process that is stopped while it holds the lock holds up no connection, and
/// the person's key still is the only one.
#[test]
fn a_lock_nobody_lets_go_of_is_not_waited_for() {
    let desk = Desk::new();
    let line = desk.line(NAME, "accepted");
    desk.accept(&line);
    desk.trust(&[(NAME, "theirs")]);
    let held = desk.keys().lock().unwrap();
    let refused = desk.keys().retire_superseded(&desk.known_host());
    assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(desk.pins(), Ok(vec![desk.pin("theirs")]));
    drop(held);
    assert!(desk.keys().retire_superseded(&desk.known_host()).unwrap());
}

/// A name with nothing superseded takes no lock, and makes no folder.
#[test]
fn a_connection_that_changes_nothing_leaves_nothing() {
    let desk = Desk::new();
    desk.trust(&[(NAME, "theirs")]);
    assert_eq!(desk.pins(), Ok(vec![desk.pin("theirs")]));
    assert!(!desk.path("ssh").exists());
}
