//! Backend profiles' pinned host keys: `<app root>/backend-ssh/<profile>.known_hosts`.
//!
//! `dure profiles add` and `dure backend install` pin the keys the app
//! trusts for a Host there, and a profile's connections trust only its copy.
//! The app writes the copy itself, under Dure's lock, from the keys it
//! trusts at that moment ([`pin`], #2232). A key taken back in Dure, by Stop
//! trusting or with its Host, is taken out of every copy under the same lock
//! (#1935), so a pin and a withdrawal never overlap. Each profile pinned to
//! the key then stops connecting until it is pinned again, which after a
//! withdrawal only a person on the key card can bring back.
//!
//! A CLI from before #2232, or one talking to an app before it, writes the
//! copy itself without Dure's lock (`cli/lib/backend-profile-files.mjs`). So
//! a copy is replaced only while it still holds what was read, the copies
//! are gone over on both sides of Dure dropping its own trust in a key
//! ([`take_out_around`]), and a withdrawn key stays listed and is swept out
//! of every copy at the next start ([`super::withdrawn`]).
//!
//! A taken key's line becomes a comment naming it: the copy stays a file
//! every reader opens, and every reader refuses a copy that pins no key
//! (`dure_backend_client::pinned_keys`). A copy that can't be read fails the
//! take-out; only one no connection would read either (a link, anything but
//! a regular file, one too large) pins nothing.

use super::listing::fingerprint_of;
use super::replace_unless;
use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const DIRECTORY: &str = "backend-ssh";
const SUFFIX: &str = ".known_hosts";
/// Copies read for one listing of the keys accepted in Dure.
const MAX_LISTED: usize = 256;
/// The largest copy a profile's connection reads.
const MAX_COPY_BYTES: u64 = 1024 * 1024;
/// Reads of a copy the CLI keeps replacing before a take-out gives up.
const ATTEMPTS: usize = 3;

/// Told the app root and the profiles a take-out took a key from.
type TellLost = Box<dyn Fn(&Path, &[String]) + Send + Sync>;

static ON_LOST: OnceLock<TellLost> = OnceLock::new();

/// Calls `tell` with the app root and the profiles each time a take-out
/// takes a key from them. The app's backend transport ends its own links
/// to them there (`dure_backend_transport`); the Windows app has none.
#[cfg(any(test, not(windows)))]
pub(crate) fn tell_lost_to(tell: impl Fn(&Path, &[String]) + Send + Sync + 'static) {
    let _ = ON_LOST.set(Box::new(tell));
}

/// One profile's copy.
struct Copy {
    profile: String,
    path: PathBuf,
}

fn unreadable(path: &Path, error: &std::io::Error) -> String {
    format!("{} can't be read: {error}", path.display())
}

/// Whether `profile` names a copy: a profile ID as backend profiles have
/// them, which is a plain file name.
fn plain(profile: &str) -> bool {
    !profile.is_empty()
        && profile.len() <= 128
        && profile
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Every profile's copy under the app root `root`, by profile. A folder that
/// isn't there holds none; one that can't be listed is an error, never an
/// empty folder.
fn copies(root: &Path) -> Result<Vec<Copy>, String> {
    let dir = root.join(DIRECTORY);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(unreadable(&dir, &error)),
    };
    let mut copies = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| unreadable(&dir, &error))?;
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(profile) = file_name.strip_suffix(SUFFIX) else {
            continue;
        };
        if plain(profile) {
            copies.push(Copy {
                profile: profile.to_string(),
                path: entry.path(),
            });
        }
    }
    copies.sort_by(|left, right| left.profile.cmp(&right.profile));
    Ok(copies)
}

/// A copy's bytes, where it is a regular file (never through a link) that a
/// connection would read whole. `None` where none is there, or where no
/// connection would read it. Any other failure is an error.
fn read_copy(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // Never through a link, and never waiting on a pipe put in its place.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound || is_link(&error) => {
            return Ok(None)
        }
        Err(error) => return Err(unreadable(path, &error)),
    };
    let metadata = file.metadata().map_err(|error| unreadable(path, &error))?;
    if !metadata.is_file() || metadata.len() > MAX_COPY_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(MAX_COPY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| unreadable(path, &error))?;
    Ok((bytes.len() as u64 <= MAX_COPY_BYTES).then_some(bytes))
}

/// Whether opening without following links met one.
#[cfg(unix)]
fn is_link(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP)
}

#[cfg(not(unix))]
fn is_link(_error: &std::io::Error) -> bool {
    false
}

/// The type and fingerprint of the key a copy's line pins. A comment, a
/// marker line (`@revoked`, `@cert-authority`) or anything else pins none.
fn pinned_key(line: &str) -> Option<(&str, String)> {
    let mut parts = line.split_whitespace();
    let names = parts.next()?;
    if names.starts_with('@') || names.starts_with('#') {
        return None;
    }
    let key_type = parts.next()?;
    Some((key_type, fingerprint_of(key_type, parts.next()?)?))
}

/// The fingerprints of the keys a copy's bytes pin.
fn fingerprints_in(copy: &[u8]) -> BTreeSet<String> {
    String::from_utf8_lossy(copy)
        .lines()
        .filter_map(|line| pinned_key(line).map(|(_, fingerprint)| fingerprint))
        .collect()
}

/// Each profile's pinned fingerprints, for the keys accepted in Dure. A
/// copy that can't be read is left out of the listing.
pub(super) fn pinned(root: &Path) -> Vec<(String, BTreeSet<String>)> {
    copies(root)
        .unwrap_or_default()
        .into_iter()
        .take(MAX_LISTED)
        .filter_map(|copy| {
            let bytes = read_copy(&copy.path).ok().flatten()?;
            Some((copy.profile, fingerprints_in(&bytes)))
        })
        .collect()
}

/// Puts `copy` in place as profile `profile`'s copy under the app root
/// `root`, unless it holds exactly that already, under Dure's lock. Answers
/// whether it changed. Where the copy it replaced pinned a key `copy` does
/// not, the app's links to the profile end, as after a take-out. A copy an
/// older CLI replaces meanwhile is read again.
#[cfg(any(test, not(windows)))]
pub(super) fn pin(root: &Path, profile: &str, copy: &[u8]) -> Result<bool, String> {
    if !plain(profile) {
        return Err(format!(
            "{} can't name a backend profile's pinned keys",
            profile.escape_default()
        ));
    }
    let dir = root.join(DIRECTORY);
    super::create_owner_dir(&dir)?;
    let path = dir.join(format!("{profile}{SUFFIX}"));
    for _ in 0..ATTEMPTS {
        let before = read_copy(&path)?;
        if before.as_deref() == Some(copy) {
            return Ok(false);
        }
        if replace_copy(&path, before.as_deref(), copy)? {
            let kept = fingerprints_in(copy);
            let lost = before.is_some_and(|before| !fingerprints_in(&before).is_subset(&kept));
            if lost {
                tell(root, &[profile.to_string()]);
            }
            return Ok(true);
        }
    }
    Err(format!(
        "{} kept changing while Dure pinned keys in it",
        path.display()
    ))
}

/// Tells the app the profiles under `root` that lost a key.
fn tell(root: &Path, profiles: &[String]) {
    if let (false, Some(tell)) = (profiles.is_empty(), ON_LOST.get()) {
        tell(root, profiles);
    }
}

#[cfg(not(windows))]
impl super::Locked<'_> {
    /// Pins `copy`, which holds the keys `fingerprints` that Dure trusts
    /// now, as profile `profile`'s copy. A listed withdrawn key among them is
    /// swept out of every copy and leaves the list before the copy is
    /// written, so no copy gets it while it is listed. Answers whether the
    /// copy changed; the windows then read again which profiles pin a key.
    pub(in crate::ssh) fn pin_profile(
        &self,
        profile: &str,
        copy: &[u8],
        fingerprints: &BTreeSet<String>,
    ) -> Result<bool, String> {
        let root = self
            .keys
            .dir
            .parent()
            .ok_or("Dure's SSH trust folder has no app root")?;
        let again = self.sweep_before_trusting(fingerprints)?;
        self.unlist(&again)?;
        let changed = pin(root, profile, copy)?;
        if changed {
            super::listing::changed(&self.keys.dir);
        }
        Ok(changed)
    }
}

/// Takes the keys `fingerprints` out of every profile's copy under the app
/// root `root` on both sides of `drop_trust`, which drops Dure's own trust in
/// them. Where the second pass fails, `keep_trust` puts that trust back, so
/// the withdrawal fails whole, as when the first pass does, and the person's
/// retry finishes it; where that fails too, both failures are told. Copies
/// either pass rewrote have lost the keys.
pub(super) fn take_out_around(
    root: &Path,
    fingerprints: &BTreeSet<String>,
    drop_trust: impl FnOnce() -> Result<(), String>,
    keep_trust: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    take_out(root, fingerprints)?;
    drop_trust()?;
    take_out(root, fingerprints)
        .map(drop)
        .map_err(|failure| match keep_trust() {
            Ok(()) => failure,
            Err(kept) => {
                format!("{failure}, and Dure's own trust in the key can't be put back: {kept}")
            }
        })
}

/// Takes the keys `fingerprints` out of every profile's copy under the app
/// root `root`, and answers the profiles that pinned one.
pub(super) fn take_out(
    root: &Path,
    fingerprints: &BTreeSet<String>,
) -> Result<Vec<String>, String> {
    if fingerprints.is_empty() {
        return Ok(Vec::new());
    }
    let mut lost = Vec::new();
    let taken = copies(root).and_then(|copies| {
        copies.into_iter().try_for_each(|copy| {
            if take_out_of(&copy.path, fingerprints)? {
                lost.push(copy.profile);
            }
            Ok(())
        })
    });
    // Copies already rewritten when a later one fails have lost the key too.
    tell(root, &lost);
    taken.map(|()| lost)
}

/// Takes `fingerprints` out of the copy at `path`. Answers whether it held
/// one; a copy the CLI replaced meanwhile is read again.
fn take_out_of(path: &Path, fingerprints: &BTreeSet<String>) -> Result<bool, String> {
    for _ in 0..ATTEMPTS {
        let Some(before) = read_copy(path)? else {
            return Ok(false);
        };
        let Some(after) = without(&before, fingerprints) else {
            return Ok(false);
        };
        if replace_copy(path, Some(&before), &after)? {
            return Ok(true);
        }
    }
    Err(format!(
        "{} kept changing while Dure took a key out of it",
        path.display()
    ))
}

/// Puts `after` in place of the copy at `path` while it still holds
/// `before`, or still holds none a connection reads. Answers whether it did.
fn replace_copy(path: &Path, before: Option<&[u8]>, after: &[u8]) -> Result<bool, String> {
    let dir = path
        .parent()
        .ok_or("a profile's pinned keys have no folder")?;
    replace_unless(dir, path, after, || {
        read_copy(path).ok().flatten().as_deref() != before
    })
}

/// `copy` with each line that pins one of `fingerprints` turned into a
/// comment naming that key, or `None` where no line pins one. Every other
/// byte stays as it was.
fn without(copy: &[u8], fingerprints: &BTreeSet<String>) -> Option<Vec<u8>> {
    let mut kept = Vec::with_capacity(copy.len());
    let mut took = false;
    for line in copy.split_inclusive(|byte| *byte == b'\n') {
        let taken = std::str::from_utf8(line)
            .ok()
            .and_then(pinned_key)
            .filter(|(_, fingerprint)| fingerprints.contains(fingerprint));
        match taken {
            Some((key_type, fingerprint)) => {
                took = true;
                kept.extend_from_slice(
                    format!("# Dure stopped trusting {key_type} {fingerprint}\n").as_bytes(),
                );
            }
            None => kept.extend_from_slice(line),
        }
    }
    took.then_some(kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    /// A well-formed ed25519 host key: its known_hosts blob and fingerprint.
    fn ed25519(seed: u8) -> (String, String) {
        let mut wire = 11_u32.to_be_bytes().to_vec();
        wire.extend_from_slice(b"ssh-ed25519");
        wire.extend_from_slice(&32_u32.to_be_bytes());
        wire.extend_from_slice(&[seed; 32]);
        let blob = base64::engine::general_purpose::STANDARD.encode(&wire);
        let fingerprint = fingerprint_of("ssh-ed25519", &blob).unwrap();
        (blob, fingerprint)
    }

    /// A profile's copy, owner-only, as `dure profiles add` writes it.
    fn write_copy(root: &Path, profile: &str, text: &str) -> PathBuf {
        let dir = root.join(DIRECTORY);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{profile}{SUFFIX}"));
        std::fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        path
    }

    /// The profiles the app was told lost a key under `root`. Other tests
    /// take keys out of their own roots at the same time: only `root`'s are
    /// counted.
    fn told_under(root: &Path) -> Vec<Vec<String>> {
        static TOLD: std::sync::Mutex<Vec<(PathBuf, Vec<String>)>> =
            std::sync::Mutex::new(Vec::new());
        tell_lost_to(|root, profiles| {
            TOLD.lock()
                .unwrap()
                .push((root.to_path_buf(), profiles.to_vec()))
        });
        TOLD.lock()
            .unwrap()
            .iter()
            .filter(|(told, _)| told == root)
            .map(|(_, profiles)| profiles.clone())
            .collect()
    }

    fn set(fingerprints: &[&str]) -> BTreeSet<String> {
        fingerprints
            .iter()
            .map(|fingerprint| fingerprint.to_string())
            .collect()
    }

    #[test]
    fn a_taken_key_leaves_every_profile_that_pinned_it_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let (taken, taken_fingerprint) = ed25519(1);
        let (other, other_fingerprint) = ed25519(2);
        let db = write_copy(
            root.path(),
            "db",
            &format!("# kept\ndb.example ssh-ed25519 {taken}\ndb.example ssh-ed25519 {other}"),
        );
        let web = write_copy(
            root.path(),
            "web",
            &format!("[web.example]:2222 ssh-ed25519 {taken}\n"),
        );
        let api = write_copy(
            root.path(),
            "api",
            &format!("api.example ssh-ed25519 {other}\n"),
        );
        let untouched = std::fs::read(&api).unwrap();

        let lost = take_out(root.path(), &set(&[&taken_fingerprint])).unwrap();

        assert_eq!(lost, vec!["db".to_string(), "web".to_string()]);
        assert_eq!(
            std::fs::read_to_string(&db).unwrap(),
            format!(
                "# kept\n# Dure stopped trusting ssh-ed25519 {taken_fingerprint}\ndb.example ssh-ed25519 {other}"
            )
        );
        assert_eq!(
            std::fs::read_to_string(&web).unwrap(),
            format!("# Dure stopped trusting ssh-ed25519 {taken_fingerprint}\n")
        );
        assert_eq!(std::fs::read(&api).unwrap(), untouched);
        assert_eq!(
            pinned(root.path()),
            vec![
                ("api".to_string(), set(&[&other_fingerprint])),
                ("db".to_string(), set(&[&other_fingerprint])),
                ("web".to_string(), BTreeSet::new()),
            ]
        );
        // Nothing left to take: nothing is written.
        assert!(take_out(root.path(), &set(&[&taken_fingerprint]))
            .unwrap()
            .is_empty());
        assert!(std::fs::read_dir(root.path().join(DIRECTORY))
            .unwrap()
            .all(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(SUFFIX)));
    }

    #[test]
    fn the_app_is_told_each_profile_that_lost_a_key() {
        let root = tempfile::tempdir().unwrap();
        let told = || told_under(root.path());
        let (taken, taken_fingerprint) = ed25519(9);
        let (other, _) = ed25519(10);
        write_copy(
            root.path(),
            "db",
            &format!("db.example ssh-ed25519 {taken}\n"),
        );
        write_copy(
            root.path(),
            "web",
            &format!("web.example ssh-ed25519 {other}\n"),
        );

        // Asked first: the listener is there from then on.
        assert!(told().is_empty());
        take_out(root.path(), &set(&[&taken_fingerprint])).unwrap();
        assert_eq!(told(), vec![vec!["db".to_string()]]);
        // Nothing taken: nothing told.
        take_out(root.path(), &set(&[&taken_fingerprint])).unwrap();
        assert_eq!(told().len(), 1);
    }

    #[test]
    fn a_pin_writes_the_copy_once_and_ends_links_only_where_it_drops_a_key() {
        let root = tempfile::tempdir().unwrap();
        let (first, _) = ed25519(21);
        let (second, second_fingerprint) = ed25519(22);
        let both = format!("vm.example ssh-ed25519 {first}\nvm.example ssh-ed25519 {second}\n");
        let one = format!("vm.example ssh-ed25519 {second}\n");
        let path = root.path().join(DIRECTORY).join(format!("vm-1{SUFFIX}"));

        assert!(pin(root.path(), "vm-1", both.as_bytes()).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), both);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(&root.path().join(DIRECTORY)), 0o700);
            // The same keys again leave the file as it is, its identity too,
            // so neither a consent nor an exact route sees a change.
            let inode = std::fs::metadata(&path).unwrap().ino();
            assert!(!pin(root.path(), "vm-1", both.as_bytes()).unwrap());
            assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
        }
        // A pin that adds a key ends nothing; one that drops a key ends the
        // profile's links, as a take-out does.
        assert!(told_under(root.path()).is_empty());
        assert!(pin(root.path(), "vm-1", one.as_bytes()).unwrap());
        assert_eq!(told_under(root.path()), vec![vec!["vm-1".to_string()]]);
        assert_eq!(
            pinned(root.path()),
            vec![("vm-1".to_string(), set(&[&second_fingerprint]))]
        );

        for refused in ["", "../vm-1", "vm/1", &"a".repeat(129)] {
            assert!(
                pin(root.path(), refused, one.as_bytes()).is_err(),
                "{refused}"
            );
        }
    }

    /// The rule every profile reader holds a copy to: owner-only, not empty.
    #[cfg(unix)]
    #[test]
    fn a_copy_that_lost_its_only_key_is_still_one_every_reader_opens() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let (taken, taken_fingerprint) = ed25519(3);
        let copy = write_copy(
            root.path(),
            "vm-1",
            &format!("vm.example ssh-ed25519 {taken}\n"),
        );

        take_out(root.path(), &set(&[&taken_fingerprint])).unwrap();

        let metadata = std::fs::symlink_metadata(&copy).unwrap();
        assert!(metadata.is_file());
        assert_eq!(metadata.permissions().mode() & 0o077, 0);
        assert!(metadata.len() > 0);
    }

    /// A profile's own connections (`hmux remote-managed-attach`) find no
    /// key for the server in a copy that lost its only one, and so refuse
    /// it, where before they found the key.
    #[test]
    fn a_profiles_connection_refuses_the_server_once_its_key_is_taken() {
        let root = tempfile::tempdir().unwrap();
        let (taken, taken_fingerprint) = ed25519(4);
        let copy = write_copy(
            root.path(),
            "vm-1",
            &format!("vm.example ssh-ed25519 {taken}\n"),
        );
        assert!(
            hmux_ssh_transport::HostKeyPolicy::from_known_hosts_file("vm.example", 22, &copy).is_ok()
        );

        take_out(root.path(), &set(&[&taken_fingerprint])).unwrap();

        let Err(refused) =
            hmux_ssh_transport::HostKeyPolicy::from_known_hosts_file("vm.example", 22, &copy)
        else {
            panic!("a copy without the key trusts no server");
        };
        assert!(
            refused.to_string().contains("no key for vm.example"),
            "{refused}"
        );
    }

    #[test]
    fn a_copy_the_cli_replaced_after_it_was_read_keeps_the_clis_write() {
        let root = tempfile::tempdir().unwrap();
        let (taken, taken_fingerprint) = ed25519(5);
        let (other, _) = ed25519(6);
        let copy = write_copy(
            root.path(),
            "vm-1",
            &format!("vm.example ssh-ed25519 {taken}\n"),
        );
        let before = read_copy(&copy).unwrap().unwrap();
        let after = without(&before, &set(&[&taken_fingerprint])).unwrap();
        // `dure profiles add` pins the profile again before the rename.
        let repinned = format!("vm.example ssh-ed25519 {other}\n");
        std::fs::write(&copy, &repinned).unwrap();

        assert!(!replace_copy(&copy, Some(&before), &after).unwrap());
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), repinned);
        // Read again, it holds no taken key.
        assert!(!take_out_of(&copy, &set(&[&taken_fingerprint])).unwrap());
    }

    /// `dure profiles add` asked the app before Dure's line went, and its
    /// copy lands after the first pass: the second pass, once the line went,
    /// takes the key out of it.
    #[test]
    fn a_copy_pinned_while_dure_drops_its_trust_loses_the_key_too() {
        let root = tempfile::tempdir().unwrap();
        let (taken, taken_fingerprint) = ed25519(11);
        let (other, other_fingerprint) = ed25519(12);
        let db = write_copy(
            root.path(),
            "db",
            &format!("db.example ssh-ed25519 {taken}\n"),
        );
        let mut dropped = false;

        take_out_around(
            root.path(),
            &set(&[&taken_fingerprint]),
            || {
                // The first pass is done: db lost the key, vm-1 isn't there.
                assert!(!std::fs::read_to_string(&db).unwrap().contains(&taken));
                write_copy(
                    root.path(),
                    "vm-1",
                    &format!("vm.example ssh-ed25519 {taken}\nvm.example ssh-ed25519 {other}\n"),
                );
                dropped = true;
                Ok(())
            },
            || panic!("both passes went through"),
        )
        .unwrap();

        assert!(dropped);
        assert_eq!(
            pinned(root.path()),
            vec![
                ("db".to_string(), BTreeSet::new()),
                ("vm-1".to_string(), set(&[&other_fingerprint])),
            ]
        );
    }

    /// A second pass that fails puts Dure's trust back, so the withdrawal
    /// fails whole and the person's retry finishes it; a first pass that
    /// fails never drops it.
    #[cfg(unix)]
    #[test]
    fn a_pass_that_fails_leaves_dure_trusting_the_key() {
        use std::os::unix::fs::PermissionsExt as _;
        // A superuser reads any copy.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let (taken, taken_fingerprint) = ed25519(13);
        let unopened = |root: &Path, profile: &str| {
            let copy = write_copy(root, profile, &format!("vm.example ssh-ed25519 {taken}\n"));
            std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o000)).unwrap();
            copy
        };

        // Where putting the trust back fails too, both failures are told.
        let other = tempfile::tempdir().unwrap();
        let failed = take_out_around(
            other.path(),
            &set(&[&taken_fingerprint]),
            || {
                unopened(other.path(), "vm-1");
                Ok(())
            },
            || Err("Dure's known_hosts can't be written".to_string()),
        );
        let failed = failed.unwrap_err();
        assert!(failed.contains("can't be read"), "{failed}");
        assert!(
            failed.contains("Dure's known_hosts can't be written"),
            "{failed}"
        );
        let copy = other.path().join(DIRECTORY).join(format!("vm-1{SUFFIX}"));
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600)).unwrap();

        let root = tempfile::tempdir().unwrap();
        let (mut dropped, mut kept) = (false, false);

        let failed = take_out_around(
            root.path(),
            &set(&[&taken_fingerprint]),
            || {
                unopened(root.path(), "vm-1");
                dropped = true;
                Ok(())
            },
            || {
                kept = true;
                Ok(())
            },
        );
        assert!(failed.is_err(), "{failed:?}");
        assert!(dropped && kept);

        // The first pass fails: Dure's trust is never dropped.
        let failed = take_out_around(
            root.path(),
            &set(&[&taken_fingerprint]),
            || panic!("the first pass failed"),
            || panic!("nothing was dropped"),
        );
        assert!(failed.is_err(), "{failed:?}");

        let copy = root.path().join(DIRECTORY).join(format!("vm-1{SUFFIX}"));
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(std::fs::read_to_string(&copy).unwrap().contains(&taken));
    }

    /// A folder or copy that can't be read may still hold a key a profile
    /// connects with: the take-out fails, so Dure keeps trusting the key and
    /// the person tries again.
    #[cfg(unix)]
    #[test]
    fn a_copy_that_cant_be_read_fails_the_take_out() {
        use std::os::unix::fs::PermissionsExt as _;
        // A superuser reads any folder.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let (taken, taken_fingerprint) = ed25519(8);
        let copy = write_copy(
            root.path(),
            "vm-1",
            &format!("vm.example ssh-ed25519 {taken}\n"),
        );
        let dir = copy.parent().unwrap().to_path_buf();
        let mode = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };

        // A folder that can't be listed, though its copies can be opened.
        mode(&dir, 0o300);
        let unlisted = take_out(root.path(), &set(&[&taken_fingerprint]));
        mode(&dir, 0o700);
        assert!(unlisted.is_err(), "{unlisted:?}");

        // A copy that can't be opened.
        mode(&copy, 0o000);
        let unopened = take_out(root.path(), &set(&[&taken_fingerprint]));
        mode(&copy, 0o600);
        assert!(unopened.is_err(), "{unopened:?}");

        assert!(std::fs::read_to_string(&copy).unwrap().contains(&taken));
        assert_eq!(
            take_out(root.path(), &set(&[&taken_fingerprint])).unwrap(),
            vec!["vm-1"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_where_a_copy_would_be_is_left_as_it_is() {
        let root = tempfile::tempdir().unwrap();
        let (taken, taken_fingerprint) = ed25519(7);
        let target = root.path().join("elsewhere");
        std::fs::write(&target, format!("vm.example ssh-ed25519 {taken}\n")).unwrap();
        std::fs::create_dir(root.path().join(DIRECTORY)).unwrap();
        let link = root.path().join(DIRECTORY).join(format!("vm-1{SUFFIX}"));
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(take_out(root.path(), &set(&[&taken_fingerprint]))
            .unwrap()
            .is_empty());
        assert!(pinned(root.path()).is_empty());
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            format!("vm.example ssh-ed25519 {taken}\n")
        );
    }
}
