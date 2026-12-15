//! The lookups over a real `ssh-keygen` and stand-ins for it, in scratch
//! files only.

use super::*;
use crate::{ConnectCommand, KnownHost, Untrusted, trusted_fingerprints};
use std::fs::File;

/// Held by every test here that reads or clears the memo, so that one test's
/// [`forget_known_host_lookups`] does not empty another's.
static MEMO: Mutex<()> = Mutex::new(());

fn memo() -> MutexGuard<'static, ()> {
    MEMO.lock().unwrap_or_else(PoisonError::into_inner)
}

fn kept(name: &str, file: &Path) -> bool {
    lookups().contains_key(&(name.to_owned(), file.to_path_buf()))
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

/// An executable stand-in for `ssh-keygen` at `path`. Another process writes
/// it: a write handle open here could leak into a sibling test's child and
/// make running it fail with ETXTBSY on Linux.
#[cfg(unix)]
fn stand_in(path: &Path, script: &str) -> PathBuf {
    let written = Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$1" > "$2" && chmod 700 "$2""#, "sh"])
        .arg(script)
        .arg(path)
        .status()
        .unwrap();
    assert!(written.success());
    path.to_path_buf()
}

/// How many times the stand-in at `count` ran.
#[cfg(unix)]
fn runs(count: &Path) -> usize {
    fs::read_to_string(count).map_or(0, |runs| runs.lines().count())
}

#[cfg(unix)]
#[test]
fn an_unchanged_file_is_answered_without_asking_again() {
    let _memo = memo();
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("known_hosts");
    fs::write(&file, format!("db.corp {}\n", public_key(scratch.path()))).unwrap();
    let count = scratch.path().join("runs");
    let keygen = stand_in(
        &scratch.path().join("ssh-keygen"),
        &format!(
            "#!/bin/sh\necho run >> '{}'\nexec ssh-keygen \"$@\"\n",
            count.display()
        ),
    );
    let first = lines_from(keygen.as_os_str(), "db.corp", &file).unwrap();
    assert!(first.contains("found: line 1"), "{first}");
    assert_eq!(runs(&count), 1);
    assert_eq!(
        lines_from(keygen.as_os_str(), "db.corp", &file).unwrap(),
        first
    );
    assert_eq!(runs(&count), 1);
    // Dure's own write forgets every answer.
    forget_known_host_lookups();
    assert_eq!(
        lines_from(keygen.as_os_str(), "db.corp", &file).unwrap(),
        first
    );
    assert_eq!(runs(&count), 2);
}

/// A key taken out in place within the same second, the file kept to the same
/// size and its write time put back: only its bytes changed. The very next
/// lookup trusts it no more.
#[test]
fn a_withdrawn_key_is_gone_on_the_very_next_lookup() {
    let _memo = memo();
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("known_hosts");
    let line = format!("db.corp {}\n", public_key(scratch.path()));
    fs::write(&file, &line).unwrap();
    assert_eq!(trusted_fingerprints(&known_host(&file)).unwrap().len(), 1);
    assert!(kept("db.corp", &file));
    let (trusted, _) = read_whole(&file).unwrap();

    let withdrawn = format!("#{}\n", "x".repeat(line.len() - 2));
    assert_eq!(withdrawn.len(), line.len());
    fs::write(&file, &withdrawn).unwrap();
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(trusted.modified.unwrap())
        .unwrap();
    let (now, _) = read_whole(&file).unwrap();
    // Everything but the digest is as it was when the key was trusted.
    assert_eq!(
        FileState {
            digest: trusted.digest,
            ..now.clone()
        },
        trusted
    );
    assert_ne!(now.digest, trusted.digest);
    assert!(kept("db.corp", &file));

    assert_eq!(
        trusted_fingerprints(&known_host(&file)),
        Err(Untrusted::Unknown)
    );
}

/// `ssh-keygen` ending any other way than found (0) or not found (1) says
/// nothing about bytes that were read: the file is unreadable, whatever it
/// printed, and nothing is kept.
#[cfg(unix)]
#[test]
fn a_failed_run_on_a_readable_file_is_an_error_and_never_kept() {
    let _memo = memo();
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("known_hosts");
    fs::write(&file, format!("db.corp {}\n", public_key(scratch.path()))).unwrap();
    let crashed = stand_in(
        &scratch.path().join("crashed"),
        "#!/bin/sh\necho '# Host db.corp found: line 9'\necho 'mmap failed' >&2\nexit 255\n",
    );
    let killed = stand_in(&scratch.path().join("killed"), "#!/bin/sh\nkill -9 $$\n");

    let failure = lines_from(crashed.as_os_str(), "db.corp", &file).unwrap_err();
    assert!(failure.contains("mmap failed"), "{failure}");
    assert!(lines_from(killed.as_os_str(), "db.corp", &file).is_err());
    assert!(!kept("db.corp", &file));
}

/// A file too large to copy is read by `ssh-keygen` alone, as without a memo,
/// and its answer is used as it is and never kept.
#[cfg(unix)]
#[test]
fn a_file_that_is_not_copied_is_left_to_ssh_keygen_alone() {
    let _memo = memo();
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("known_hosts");
    File::create(&file)
        .unwrap()
        .set_len(MAX_COPIED_BYTES + 1)
        .unwrap();
    assert!(read_whole(&file).is_none());
    let count = scratch.path().join("runs");
    let keygen = stand_in(
        &scratch.path().join("ssh-keygen"),
        &format!(
            "#!/bin/sh\necho run >> '{}'\necho '# Host db.corp found: line 1'\nexit 255\n",
            count.display()
        ),
    );
    for _ in 0..2 {
        assert_eq!(
            lines_from(keygen.as_os_str(), "db.corp", &file).unwrap(),
            "# Host db.corp found: line 1"
        );
    }
    assert_eq!(runs(&count), 2);
    assert!(!kept("db.corp", &file));
}

/// Something other than a regular file in the file's place is not read here,
/// and a FIFO does not block the read.
#[cfg(unix)]
#[test]
fn only_a_regular_file_is_copied() {
    let scratch = tempfile::tempdir().unwrap();
    let fifo = scratch.path().join("known_hosts");
    let made = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(made.success());
    assert!(read_whole(&fifo).is_none());
    assert!(read_whole(scratch.path()).is_none());
}
