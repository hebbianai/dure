//! The lookups over a real `ssh-keygen`, in scratch files only.

use super::*;
use crate::{ConnectCommand, KnownHost, Untrusted, trusted_fingerprints};
use std::fs::File;

static ASKED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// `ssh-keygen` is asked about `file`.
pub(super) fn asked(file: &Path) {
    ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(file.to_path_buf());
}

/// How often `ssh-keygen` was asked about `file`. Other tests ask about other
/// files at the same time.
fn times_asked(file: &Path) -> usize {
    ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|asked| asked.as_path() == file)
        .count()
}

/// A real public key line's type and blob, made in `scratch`.
fn public_key(scratch: &Path) -> String {
    let key = scratch.join("host-key");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
        .arg(&key)
        .status()
        .unwrap();
    assert!(made.success());
    let public = fs::read_to_string(key.with_extension("pub")).unwrap();
    let mut fields = public.split_whitespace();
    format!("{} {}", fields.next().unwrap(), fields.next().unwrap())
}

fn known_host(file: &Path) -> KnownHost {
    KnownHost {
        entry: "db.corp".into(),
        entry_without_port: None,
        user_files: vec![file.to_path_buf()],
        global_files: Vec::new(),
        revoked_keys: None,
        known_hosts_command: false,
        accepted_in_dure: None,
        connect: ConnectCommand::to_alias("db"),
    }
}

#[test]
fn an_unchanged_file_is_answered_without_asking_again() {
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("known_hosts");
    fs::write(&file, format!("db.corp {}\n", public_key(scratch.path()))).unwrap();
    let first = trusted_fingerprints(&known_host(&file)).unwrap();
    assert_eq!(first.len(), 1);
    let asked = times_asked(&file);
    assert_eq!(trusted_fingerprints(&known_host(&file)).unwrap(), first);
    assert_eq!(times_asked(&file), asked);
    // Dure's own write forgets every answer.
    forget_known_host_lookups();
    assert_eq!(trusted_fingerprints(&known_host(&file)).unwrap(), first);
    assert_eq!(times_asked(&file), asked + 1);
}

/// A key taken out within the same second, the file kept to the same size
/// and its write time put back: only its bytes changed. The very next lookup
/// trusts it no more.
#[test]
fn a_withdrawn_key_is_gone_on_the_very_next_lookup() {
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("known_hosts");
    let line = format!("db.corp {}\n", public_key(scratch.path()));
    fs::write(&file, &line).unwrap();
    assert_eq!(trusted_fingerprints(&known_host(&file)).unwrap().len(), 1);
    let written = fs::metadata(&file).unwrap().modified().unwrap();
    let withdrawn = format!("#{}\n", "x".repeat(line.len() - 2));
    assert_eq!(withdrawn.len(), line.len());
    fs::write(&file, &withdrawn).unwrap();
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(written)
        .unwrap();
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), written);
    assert_eq!(
        trusted_fingerprints(&known_host(&file)),
        Err(Untrusted::Unknown)
    );
}

#[test]
fn a_file_that_cannot_be_read_here_is_left_to_ssh_keygen_alone() {
    let scratch = tempfile::tempdir().unwrap();
    let missing = scratch.path().join("known_hosts");
    // Nothing to hash: every lookup asks, and nothing is kept.
    for _ in 0..2 {
        assert!(lines_for("db.corp", &missing).is_ok());
    }
    assert_eq!(times_asked(&missing), 2);
    assert!(
        !lookups()
            .keys()
            .any(|(_, file)| file.as_path() == missing.as_path())
    );
}
