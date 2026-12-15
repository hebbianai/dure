//! Keys Dure stopped trusting, kept so that every backend profile's pinned
//! copy can be swept of them again (#2232): `<Dure home>/ssh/withdrawn-keys.json`.
//!
//! A withdrawal lists its keys before it takes them out of the copies, so a
//! withdrawal cut short after Dure's own line went still reaches every copy
//! at the next start. A sweep takes every listed key out of every copy: at
//! the app's start, in each withdrawal, and before a key leaves the list.
//! That reaches a copy an older CLI wrote after a withdrawal, or one whose
//! CLI was stopped before it took the copy away.
//!
//! A key leaves the list once Dure trusts it again: a person accepts it, or
//! a pin finds it trusted. Any copy that holds it then got it while Dure did
//! not trust it, so the sweep before goes first, and the key leaves the list
//! only once that trust stands. A key an older app accepted again leaves at
//! the start sweep without one: copies an older CLI pinned since then hold
//! it rightly.
//!
//! Changed only under Dure's lock. It can't live in `key-record.json`, which
//! older apps refuse with a field they don't know; this file's own reader
//! ignores fields it doesn't know, so it can grow. A list that can't be read
//! is left as it is and lists nothing: a withdrawal still takes its own keys
//! out of every copy.

use super::{profile_pins, read_bounded, replace, DureKeys, Locked};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;

const FILE: &str = "withdrawn-keys.json";
const VERSION: u32 = 1;
/// Keys kept. One more takes the oldest's place.
const MAX_KEPT: usize = 1024;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
struct Listed {
    version: u32,
    keys: Vec<Withdrawn>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Withdrawn {
    fingerprint: String,
    key_type: String,
    /// When, as `YYYY-MM-DDTHH:MM:SSZ`.
    at: String,
}

/// `listed` with `keys` listed last, each once, keeping the newest
/// [`MAX_KEPT`].
fn with_listed(mut listed: Listed, keys: impl IntoIterator<Item = Withdrawn>) -> Listed {
    for key in keys {
        listed
            .keys
            .retain(|listed| listed.fingerprint != key.fingerprint);
        listed.keys.push(key);
    }
    let over = listed.keys.len().saturating_sub(MAX_KEPT);
    listed.keys.drain(..over);
    listed
}

impl Listed {
    fn fingerprints(&self) -> BTreeSet<String> {
        self.keys
            .iter()
            .map(|key| key.fingerprint.clone())
            .collect()
    }
}

/// What a withdrawal listed, and the list as it was before, to put back
/// where the withdrawal fails.
pub(super) struct Listing {
    before: Listed,
    added: Vec<Withdrawn>,
    pub(super) listed: BTreeSet<String>,
}

impl Locked<'_> {
    fn withdrawn_path(&self) -> PathBuf {
        self.keys.dir.join(FILE)
    }

    /// The list as it is on disk now, empty where there is none. `None`
    /// where it can't be read, which is logged.
    fn withdrawn(&self) -> Option<Listed> {
        let read = read_bounded(&self.withdrawn_path()).and_then(|bytes| match bytes {
            None => Ok(Listed {
                version: VERSION,
                keys: Vec::new(),
            }),
            Some(bytes) => serde_json::from_slice::<Listed>(&bytes)
                .map_err(|error| format!("it is not one Dure wrote: {error}"))
                .and_then(|listed| match listed.version {
                    VERSION => Ok(listed),
                    other => Err(format!(
                        "it is version {other}, which this app does not read"
                    )),
                }),
        });
        read.map_err(|failure| {
            eprintln!("[ssh] Dure's list of withdrawn host keys was not read, so it lists none: {failure}")
        })
        .ok()
    }

    fn write_withdrawn(&self, listed: &Listed) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(listed).map_err(|error| {
            format!("Dure's list of withdrawn host keys can't be written: {error}")
        })?;
        replace(&self.keys.dir, &self.withdrawn_path(), &json)
    }

    /// Lists `keys`, each a fingerprint and its key type, as withdrawn now.
    /// Answers every key listed then, with the list as it was before, or
    /// `None` where it couldn't be read or written, which is logged.
    pub(super) fn list_withdrawn<'k>(
        &self,
        keys: impl IntoIterator<Item = (&'k str, &'k str)>,
    ) -> Option<Listing> {
        let before = self.withdrawn()?;
        let at = super::asks::now();
        let added: Vec<Withdrawn> = keys
            .into_iter()
            .map(|(fingerprint, key_type)| Withdrawn {
                fingerprint: fingerprint.to_string(),
                key_type: key_type.to_string(),
                at: at.clone(),
            })
            .collect();
        let listed = with_listed(before.clone(), added.iter().cloned());
        if let Err(failure) = self.write_withdrawn(&listed) {
            eprintln!("[ssh] a withdrawn host key was not listed: {failure}");
            return None;
        }
        Some(Listing {
            listed: listed.fingerprints(),
            before,
            added,
        })
    }

    /// Puts the list back as it was before `listing`, for a withdrawal that
    /// failed. A key whose line in Dure's known_hosts went all the same,
    /// because Dure's trust in it couldn't be put back, stays listed, so the
    /// next start still sweeps it; where that file can't be read, every key
    /// stays listed.
    pub(super) fn put_back_withdrawn(&self, listing: Listing) {
        let Ok(lines) = self.keys.accepted_lines() else {
            return;
        };
        let trusted: BTreeSet<String> = lines.into_iter().map(|key| key.fingerprint).collect();
        let untrusted = listing
            .added
            .into_iter()
            .filter(|key| !trusted.contains(&key.fingerprint));
        if let Err(failure) = self.write_withdrawn(&with_listed(listing.before, untrusted)) {
            eprintln!("[ssh] a host key Dure still trusts stays listed as withdrawn: {failure}");
        }
    }

    /// Before Dure trusts the keys `fingerprints` again: each listed one is
    /// swept out of every copy, since a copy holding it got it while Dure did
    /// not trust it. Answers the listed ones, which leave the list with
    /// [`Self::unlist`] once that trust stands.
    pub(super) fn sweep_before_trusting(
        &self,
        fingerprints: &BTreeSet<String>,
    ) -> Result<BTreeSet<String>, String> {
        let (Some(root), Some(listed)) = (self.keys.dir.parent(), self.withdrawn()) else {
            return Ok(BTreeSet::new());
        };
        let again: BTreeSet<String> = listed
            .fingerprints()
            .intersection(fingerprints)
            .cloned()
            .collect();
        if !again.is_empty() {
            profile_pins::take_out(root, &again)?;
        }
        Ok(again)
    }

    /// Takes the keys `fingerprints` off the list, now that Dure trusts them
    /// again.
    pub(super) fn unlist(&self, fingerprints: &BTreeSet<String>) -> Result<(), String> {
        if fingerprints.is_empty() {
            return Ok(());
        }
        let Some(mut listed) = self.withdrawn() else {
            return Ok(());
        };
        listed
            .keys
            .retain(|key| !fingerprints.contains(&key.fingerprint));
        self.write_withdrawn(&listed)
    }
}

impl DureKeys {
    /// The fingerprints listed as withdrawn now.
    #[cfg(test)]
    pub(super) fn withdrawn_fingerprints(&self) -> BTreeSet<String> {
        self.lock()
            .unwrap()
            .withdrawn()
            .map(|listed| listed.fingerprints())
            .unwrap_or_default()
    }

    /// Takes every listed key out of every copy, once the app starts. A key
    /// Dure's own known_hosts trusts again, which an older app accepted,
    /// leaves the list instead; where that file can't be read, every listed
    /// key is swept and none leaves the list.
    pub(super) fn sweep_withdrawn(&self) -> Result<(), String> {
        let Some(root) = self.dir.parent() else {
            return Ok(());
        };
        if !self.dir.join(FILE).exists() {
            return Ok(());
        }
        let locked = self.lock()?;
        let Some(mut listed) = locked.withdrawn() else {
            return Ok(());
        };
        match self.accepted_lines() {
            Ok(lines) => {
                let trusted: BTreeSet<String> =
                    lines.into_iter().map(|key| key.fingerprint).collect();
                let before = listed.keys.len();
                listed
                    .keys
                    .retain(|key| !trusted.contains(&key.fingerprint));
                if listed.keys.len() != before {
                    locked.write_withdrawn(&listed)?;
                }
            }
            Err(failure) => eprintln!(
                "[ssh] Dure's known_hosts was not read, so every withdrawn key is swept: {failure}"
            ),
        }
        profile_pins::take_out(root, &listed.fingerprints()).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::key;
    use super::*;

    fn write_copy(root: &std::path::Path, profile: &str, text: &str) -> PathBuf {
        let dir = root.join("backend-ssh");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{profile}.known_hosts"));
        std::fs::write(&path, text).unwrap();
        path
    }

    fn listed(keys: &DureKeys) -> BTreeSet<String> {
        keys.withdrawn_fingerprints()
    }

    #[test]
    fn a_listed_key_is_swept_out_of_a_copy_written_after_its_withdrawal() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let (taken, taken_fingerprint) = key(b"withdrawn-swept");
        let (other, other_fingerprint) = key(b"withdrawn-kept");
        keys.lock()
            .unwrap()
            .list_withdrawn([(taken_fingerprint.as_str(), "ssh-ed25519")])
            .unwrap();
        // An older CLI pins the key after Dure stopped trusting it.
        let copy = write_copy(
            root.path(),
            "vm-1",
            &format!("vm.example ssh-ed25519 {taken}\nvm.example ssh-ed25519 {other}\n"),
        );

        keys.sweep_withdrawn().unwrap();

        assert_eq!(
            profile_pins::pinned(root.path()),
            vec![("vm-1".to_string(), BTreeSet::from([other_fingerprint]))]
        );
        assert!(!std::fs::read_to_string(&copy).unwrap().contains(&taken));
        assert_eq!(listed(&keys), BTreeSet::from([taken_fingerprint]));
    }

    /// The app's start sweeps before it seeds the record, which waits on
    /// `ssh -G` for each Host; even where Dure's own known_hosts can't be
    /// read, every listed key leaves every copy.
    #[cfg(unix)]
    #[test]
    fn the_apps_start_sweeps_every_listed_key_out_of_every_copy() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let (taken, taken_fingerprint) = key(b"swept-at-start");
        keys.lock()
            .unwrap()
            .list_withdrawn([(taken_fingerprint.as_str(), "ssh-ed25519")])
            .unwrap();
        write_copy(
            root.path(),
            "vm-1",
            &format!("vm.example ssh-ed25519 {taken}\n"),
        );

        keys.make_record_at_start(None).unwrap();

        assert_eq!(
            profile_pins::pinned(root.path()),
            vec![("vm-1".to_string(), BTreeSet::new())]
        );

        // Dure's own known_hosts can't be read: the key is swept all the
        // same, and stays listed.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        write_copy(
            root.path(),
            "vm-2",
            &format!("vm.example ssh-ed25519 {taken}\n"),
        );
        std::fs::write(keys.known_hosts(), "").unwrap();
        let mode = |mode| {
            std::fs::set_permissions(keys.known_hosts(), std::fs::Permissions::from_mode(mode))
                .unwrap()
        };
        mode(0o000);
        let swept = keys.sweep_withdrawn();
        mode(0o600);
        swept.unwrap();
        assert!(profile_pins::pinned(root.path())
            .iter()
            .all(|(_, pinned)| pinned.is_empty()));
        assert_eq!(listed(&keys), BTreeSet::from([taken_fingerprint]));
    }

    #[test]
    fn a_key_leaves_the_list_once_trusted_again_after_a_sweep() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let (taken, taken_fingerprint) = key(b"withdrawn-again");
        let locked = keys.lock().unwrap();
        locked
            .list_withdrawn([(taken_fingerprint.as_str(), "ssh-ed25519")])
            .unwrap();
        // Pinned while Dure did not trust it, under another Host's name.
        write_copy(
            root.path(),
            "db",
            &format!("db.example ssh-ed25519 {taken}\n"),
        );

        let again = locked
            .sweep_before_trusting(&BTreeSet::from([taken_fingerprint.clone()]))
            .unwrap();
        assert_eq!(again, BTreeSet::from([taken_fingerprint.clone()]));
        // Still listed until Dure's trust in it stands.
        assert!(locked
            .withdrawn()
            .unwrap()
            .fingerprints()
            .contains(&taken_fingerprint));
        locked.unlist(&again).unwrap();

        assert_eq!(
            profile_pins::pinned(root.path()),
            vec![("db".to_string(), BTreeSet::new())]
        );
        drop(locked);
        assert!(listed(&keys).is_empty());
    }

    #[test]
    fn the_list_keeps_the_newest_keys_and_puts_back_what_a_failed_withdrawal_listed() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let locked = keys.lock().unwrap();
        let fingerprints: Vec<String> = (0..=MAX_KEPT).map(|n| format!("SHA256:{n}")).collect();
        let listing = locked
            .list_withdrawn(
                fingerprints
                    .iter()
                    .map(|fingerprint| (fingerprint.as_str(), "ssh-ed25519")),
            )
            .unwrap();
        assert_eq!(listing.listed.len(), MAX_KEPT);
        assert!(!listing.listed.contains("SHA256:0"));
        assert!(listing.listed.contains(&format!("SHA256:{MAX_KEPT}")));
    }

    /// A withdrawal that failed puts the list back, but a key whose line in
    /// Dure's known_hosts went anyway, because its trust couldn't be put
    /// back, stays listed for the next start's sweep.
    #[test]
    fn a_failed_withdrawal_takes_off_the_list_only_keys_dure_trusts_again() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let locked = keys.lock().unwrap();
        let (_, earlier) = key(b"listed-earlier");
        let (back_blob, trusted_again) = key(b"line-put-back");
        let (_, line_gone) = key(b"line-gone");
        locked
            .list_withdrawn([(earlier.as_str(), "ssh-ed25519")])
            .unwrap();
        std::fs::write(
            keys.known_hosts(),
            format!(
                "db.example ssh-ed25519 {back_blob} accepted-in-dure via=app at=2026-12-16T00:00:00Z host=host-1\n"
            ),
        )
        .unwrap();

        let failed = locked
            .list_withdrawn([
                (trusted_again.as_str(), "ssh-ed25519"),
                (line_gone.as_str(), "ssh-ed25519"),
            ])
            .unwrap();
        assert_eq!(failed.listed.len(), 3);
        locked.put_back_withdrawn(failed);

        assert_eq!(
            locked.withdrawn().unwrap().fingerprints(),
            BTreeSet::from([earlier, line_gone])
        );
    }

    #[test]
    fn a_list_that_cant_be_read_is_left_as_it_is_and_lists_nothing() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        std::fs::create_dir_all(root.path().join("ssh")).unwrap();
        let path = root.path().join("ssh").join(FILE);
        for unread in [&b"not json"[..], br#"{"version":2,"keys":[]}"#] {
            std::fs::write(&path, unread).unwrap();
            let locked = keys.lock().unwrap();
            assert!(locked.withdrawn().is_none());
            assert!(locked
                .list_withdrawn([("SHA256:x", "ssh-ed25519")])
                .is_none());
            assert!(locked
                .sweep_before_trusting(&BTreeSet::from(["SHA256:x".to_string()]))
                .unwrap()
                .is_empty());
            locked
                .unlist(&BTreeSet::from(["SHA256:x".to_string()]))
                .unwrap();
            drop(locked);
            keys.sweep_withdrawn().unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), unread);
        }
        // A later field is read past.
        std::fs::write(
            &path,
            br#"{"version":1,"keys":[{"fingerprint":"SHA256:y","keyType":"ssh-ed25519","at":"2026-12-16T00:00:00Z","by":"later"}],"later":true}"#,
        )
        .unwrap();
        assert_eq!(listed(&keys), BTreeSet::from(["SHA256:y".to_string()]));
    }
}
