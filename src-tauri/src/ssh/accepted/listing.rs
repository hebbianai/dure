//! The keys accepted in Dure as the SSH hosts list shows them, and taking them
//! back: a person stops trusting one, or removes or re-addresses its Host.
//!
//! A key taken back stays in the record as trusted for its name, so a
//! fingerprint given on the command line never brings it back. New
//! connections ask again; open ones stay until they close. Each backend
//! profile pinned to it loses its copy too, and stops connecting until it is
//! added again ([`profile_pins`]). The Host's key details name those profiles.
//! It stays listed as withdrawn until Dure trusts it again, so a copy that
//! gets it later loses it at the next start ([`super::withdrawn`]).
//!
//! Only the app's windows change them. The CLI's control server reads the
//! lines for `dure client host key --wait`, and changes nothing.

use super::{profile_pins, read_bounded, replace, DureKeys, Locked, Said};
use serde::Serialize;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

/// Every window hears this when Dure's known_hosts or its asks change.
const KEY_TRUST_EVENT: &str = "dure://ssh/key-trust-changed";

/// Told the folder whose known_hosts changed.
type Tell = Box<dyn Fn(&Path) + Send + Sync>;

static ON_CHANGE: OnceLock<Tell> = OnceLock::new();

/// Hosts removed while this app runs, by Dure's folder, until a Host with
/// the same ID is registered again (an SSH config alias's Host gets the ID it
/// had) or the removal fails. An accept that was still checking a key for one
/// is refused under the lock, so it never leaves a line no row shows.
static REMOVED: LazyLock<Mutex<HashSet<(PathBuf, String)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Calls `tell` with the folder each time a line goes into or out of its
/// known_hosts, from any caller (an accept, a connection retiring a line, or a
/// take-back), and each time its asks change.
fn tell_changes_to(tell: impl Fn(&Path) + Send + Sync + 'static) {
    let _ = ON_CHANGE.set(Box::new(tell));
}

/// Every window of `app` reads the keys accepted in Dure, and the asks, again
/// when they change.
pub(crate) fn tell_windows_of_changes(app: &tauri::AppHandle) {
    use tauri::Emitter as _;
    let app = app.clone();
    tell_changes_to(move |_| {
        if let Err(error) = app.emit(KEY_TRUST_EVENT, ()) {
            eprintln!("[ssh] the windows were not told that Dure's SSH key trust changed: {error}");
        }
        // The person's own phones too, once the writer lets go of the lock.
        #[cfg(unix)]
        crate::ssh::phone::publish_later(&app);
    });
}

pub(super) fn changed(dir: &Path) {
    if let Some(tell) = ON_CHANGE.get() {
        tell(dir);
    }
}

/// A key Dure's known_hosts trusts, as its Host's row shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AcceptedKey {
    /// The known_hosts name it is filed under.
    pub(crate) name: String,
    pub(crate) key_type: String,
    pub(crate) fingerprint: String,
    /// How it was accepted: `fingerprint`, given on the command line, or
    /// `app`, on the app's card.
    pub(crate) via: String,
    /// When, as `YYYY-MM-DDTHH:MM:SSZ`.
    pub(crate) at: String,
    /// The Host it was accepted for.
    pub(crate) host_id: String,
    /// Backend profiles pinned to the key, which lose it when it is taken
    /// back here.
    pub(crate) pinned_by_profiles: Vec<String>,
    /// Those of them that pin no other key, whose backends then connect no
    /// more until they are pinned again.
    pub(crate) only_key_of_profiles: Vec<String>,
}

/// Dure's own line: `<name> <type> <key> accepted-in-dure via=<how> at=<when>
/// host=<id>`. Any other line is not one Dure wrote, and is left as it is.
fn parse(line: &str) -> Option<AcceptedKey> {
    let mut parts = line.split_whitespace();
    let name = parts.next()?;
    let key_type = parts.next()?;
    let fingerprint = fingerprint_of(key_type, parts.next()?)?;
    if parts.next()? != "accepted-in-dure" {
        return None;
    }
    let (mut via, mut at, mut host_id) = (None, None, None);
    for part in parts {
        match part.split_once('=') {
            Some(("via", value)) => via = Some(value),
            Some(("at", value)) => at = Some(value),
            Some(("host", value)) => host_id = Some(value),
            _ => {}
        }
    }
    Some(AcceptedKey {
        name: name.to_string(),
        key_type: key_type.to_string(),
        fingerprint,
        via: via?.to_string(),
        at: at?.to_string(),
        host_id: host_id?.to_string(),
        pinned_by_profiles: Vec::new(),
        only_key_of_profiles: Vec::new(),
    })
}

/// The SHA256 fingerprint of a known_hosts key of `key_type`.
pub(super) fn fingerprint_of(key_type: &str, blob: &str) -> Option<String> {
    use base64::Engine as _;
    let wire = base64::engine::general_purpose::STANDARD.decode(blob).ok()?;
    hmux_ssh_transport::HostKey::from_wire(&wire)
        .filter(|key| key.key_type == key_type)
        .map(|key| key.fingerprint)
}

impl DureKeys {
    /// Every key Dure's known_hosts trusts, each with the backend profiles
    /// that pinned a copy.
    pub(crate) fn accepted(&self) -> Result<Vec<AcceptedKey>, String> {
        let mut keys = self.accepted_lines()?;
        if !keys.is_empty() {
            let pins = self
                .dir
                .parent()
                .map(profile_pins::pinned)
                .unwrap_or_default();
            for key in &mut keys {
                let pinning = pins
                    .iter()
                    .filter(|(_, keys)| keys.contains(&key.fingerprint));
                for (profile, keys) in pinning {
                    key.pinned_by_profiles.push(profile.clone());
                    if keys.len() == 1 {
                        key.only_key_of_profiles.push(profile.clone());
                    }
                }
            }
        }
        Ok(keys)
    }

    /// Every key Dure's known_hosts trusts, without the profiles. The file is
    /// only ever replaced whole, so this needs no lock.
    pub(super) fn accepted_lines(&self) -> Result<Vec<AcceptedKey>, String> {
        let Some(bytes) = read_bounded(&self.known_hosts())? else {
            return Ok(Vec::new());
        };
        Ok(String::from_utf8_lossy(&bytes).lines().filter_map(parse).collect())
    }

    /// Takes back what `goes` picks, under the lock. Where the lock can't be
    /// taken and no known_hosts exists, nothing was accepted to take back.
    fn take_back(&self, goes: impl Fn(&AcceptedKey) -> bool) -> Result<Vec<AcceptedKey>, String> {
        match self.lock() {
            Ok(locked) => locked.take_out(goes),
            Err(_) if !self.known_hosts().exists() => Ok(Vec::new()),
            Err(failure) => Err(failure),
        }
    }

    /// Takes back every key accepted for the Host `host_id`, which is being
    /// removed. It is marked removed first, so an accept still checking a key
    /// for it either wrote its line before this takes it out, or is refused.
    pub(crate) fn forget_removed_host(&self, host_id: &str) -> Result<usize, String> {
        REMOVED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((self.dir.clone(), host_id.to_string()));
        self.forget_host(host_id)
    }

    /// Whether the Host `host_id` was removed while this app runs. Its mark
    /// is kept in memory, so this needs no lock.
    pub(super) fn removed(&self, host_id: &str) -> bool {
        REMOVED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&(self.dir.clone(), host_id.to_string()))
    }

    /// The Host `host_id` is registered: newly, or still, after a removal that
    /// failed. Its keys may be accepted again.
    pub(crate) fn host_registered(&self, host_id: &str) {
        REMOVED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(self.dir.clone(), host_id.to_string()));
    }

    /// Takes back every key accepted for the Host `host_id`, and ends its
    /// asks, as it is removed or dialled elsewhere. A decline stays with its
    /// name. Answers how many lines went.
    pub(super) fn forget_host(&self, host_id: &str) -> Result<usize, String> {
        let locked = match self.lock() {
            Ok(locked) => locked,
            Err(_) if !self.known_hosts().exists() && !self.dir.join("key-asks.json").exists() => {
                return Ok(0)
            }
            Err(failure) => return Err(failure),
        };
        let gone = locked.take_out(|key| key.host_id == host_id)?;
        // A card left for it is never shown without its Host, nor answered.
        if let Err(failure) = locked.forget_asks(host_id) {
            eprintln!("[ssh] the ask of a Host that went was not ended: {failure}");
        }
        Ok(gone.len())
    }
}

impl Locked<'_> {
    /// Whether the Host `host_id` was removed while this app runs.
    pub(in crate::ssh) fn host_removed(&self, host_id: &str) -> bool {
        self.keys.removed(host_id)
    }

    /// Takes out of Dure's known_hosts every line of its own that `goes`
    /// picks, and answers the keys that went. Each stays in the record as
    /// trusted for its name, and leaves every backend profile pinned to it.
    /// Taking trust back never waits on the record: a record that can't be
    /// read takes no fingerprint anyway.
    fn take_out(&self, goes: impl Fn(&AcceptedKey) -> bool) -> Result<Vec<AcceptedKey>, String> {
        let path = self.keys.known_hosts();
        let Some(bytes) = read_bounded(&path)? else {
            return Ok(Vec::new());
        };
        let mut gone = Vec::new();
        let mut kept = String::new();
        let mut still_trusted = BTreeSet::new();
        for line in String::from_utf8_lossy(&bytes).lines() {
            match parse(line) {
                Some(key) if goes(&key) => gone.push(key),
                other => {
                    still_trusted.extend(other.map(|key| key.fingerprint));
                    kept.push_str(line);
                    kept.push('\n');
                }
            }
        }
        if gone.is_empty() {
            return Ok(gone);
        }
        // Listed first, so a withdrawal cut short once Dure's line went still
        // reaches every copy at the next start. A key Dure still trusts for
        // another Host leaves the copies all the same, and isn't listed.
        // The profiles lose every listed key first: where they can't, Dure
        // still trusts it, the list goes back, and the person is told and
        // tries again. They are gone over again once Dure's line went, for a
        // copy an older CLI pinned meanwhile.
        let drop_trust = || replace(&self.keys.dir, &path, kept.as_bytes());
        match self.keys.dir.parent() {
            Some(root) => {
                let listing = self.list_withdrawn(
                    gone.iter()
                        .filter(|key| !still_trusted.contains(&key.fingerprint))
                        .map(|key| (key.fingerprint.as_str(), key.key_type.as_str())),
                );
                let mut fingerprints: BTreeSet<String> =
                    gone.iter().map(|key| key.fingerprint.clone()).collect();
                if let Some(listing) = &listing {
                    fingerprints.extend(listing.listed.difference(&still_trusted).cloned());
                }
                let taken = profile_pins::take_out_around(root, &fingerprints, drop_trust, || {
                    replace(&self.keys.dir, &path, &bytes)
                });
                if let (Err(_), Some(listing)) = (&taken, listing) {
                    self.put_back_withdrawn(listing);
                }
                taken?;
            }
            None => drop_trust()?,
        }
        changed(&self.keys.dir);
        let kept_in_record = self.record().and_then(|mut record| {
            gone.iter().try_for_each(|key| {
                self.keep(&mut record, &key.name, Said::Trusted(std::slice::from_ref(&key.fingerprint)))
            })
        });
        if let Err(failure) = kept_in_record {
            eprintln!("[ssh] a key taken back from Dure's known_hosts was not kept in the record: {failure}");
        }
        Ok(gone)
    }
}

/// The keys accepted in Dure, for the SSH hosts list.
#[tauri::command]
pub(crate) async fn ssh_dure_accepted_keys() -> Result<Vec<AcceptedKey>, String> {
    tauri::async_runtime::spawn_blocking(|| match DureKeys::of_user() {
        Some(keys) => keys.accepted(),
        None => Ok(Vec::new()),
    })
    .await
    .map_err(|error| format!("ssh_dure_accepted_keys_task_failed: {error}"))?
}

/// Stops trusting the key `fingerprint` accepted in Dure for the Host
/// `host_id`. Answers how many lines went.
#[tauri::command]
pub(crate) async fn ssh_host_key_withdraw(host_id: String, fingerprint: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let keys = DureKeys::of_user().ok_or("Dure's home can't be found")?;
        let gone = keys.take_back(|key| key.host_id == host_id && key.fingerprint == fingerprint)?;
        Ok(gone.len())
    })
    .await
    .map_err(|error| format!("ssh_host_key_withdraw_task_failed: {error}"))?
}

/// Takes back every key accepted in Dure for the Host `host_id`, before it is
/// `removed` or dialled at another address. Answers how many lines went.
#[tauri::command]
pub(crate) async fn ssh_host_keys_forget(host_id: String, removed: bool) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || match DureKeys::of_user() {
        Some(keys) if removed => keys.forget_removed_host(&host_id),
        Some(keys) => keys.forget_host(&host_id),
        None => Ok(0),
    })
    .await
    .map_err(|error| format!("ssh_host_keys_forget_task_failed: {error}"))?
}

/// The Host `host_id` is registered, newly or still after a removal that
/// failed, so its key may be accepted again.
#[tauri::command]
pub(crate) fn ssh_host_registered(host_id: String) {
    if let Some(keys) = DureKeys::of_user() {
        keys.host_registered(&host_id);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::key;
    use super::super::{AcceptedLine, Via};
    use super::*;

    fn accept(keys: &DureKeys, name: &str, body: &[u8], host_id: &str) -> String {
        let (blob, fingerprint) = key(body);
        let line = AcceptedLine::new(
            name,
            "ssh-ed25519",
            &blob,
            &fingerprint,
            Via::Fingerprint,
            "2026-12-14T10:00:00Z",
            host_id,
        )
        .unwrap();
        let locked = keys.lock().unwrap();
        let mut record = locked.record().unwrap();
        locked
            .keep(&mut record, name, Said::Trusted(std::slice::from_ref(&fingerprint)))
            .unwrap();
        locked.add_line(&line).unwrap();
        fingerprint
    }

    #[test]
    fn a_hosts_row_lists_the_keys_accepted_for_it_and_the_profiles_that_pinned_them() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let db = accept(&keys, "[db.example]:2222", b"db", "host-1");
        let web = accept(&keys, "web.example", b"web", "host-2");
        // A line someone else wrote is not Dure's, and is listed for no Host.
        let mut text = std::fs::read_to_string(keys.known_hosts()).unwrap();
        let (other, _) = key(b"other");
        text.push_str(&format!("other.example ssh-ed25519 {other}\n"));
        std::fs::write(keys.known_hosts(), text).unwrap();
        let pins = root.path().join("backend-ssh");
        std::fs::create_dir(&pins).unwrap();
        let (db_blob, _) = key(b"db");
        std::fs::write(pins.join("db-backend.known_hosts"), format!("[db.example]:2222 ssh-ed25519 {db_blob}\n")).unwrap();
        // A revoked copy pins nothing.
        std::fs::write(
            pins.join("old.known_hosts"),
            format!("@revoked [db.example]:2222 ssh-ed25519 {db_blob}\n"),
        )
        .unwrap();

        let listed = keys.accepted().unwrap();
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert_eq!(
            listed[0],
            AcceptedKey {
                name: "[db.example]:2222".into(),
                key_type: "ssh-ed25519".into(),
                fingerprint: db,
                via: "fingerprint".into(),
                at: "2026-12-14T10:00:00Z".into(),
                host_id: "host-1".into(),
                pinned_by_profiles: vec!["db-backend".into()],
                only_key_of_profiles: vec!["db-backend".into()],
            }
        );
        assert_eq!(listed[1].fingerprint, web);
        assert!(listed[1].pinned_by_profiles.is_empty());
    }

    #[test]
    fn a_key_taken_back_leaves_every_other_line_and_stays_in_the_record() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let first = accept(&keys, "db.example", b"one", "host-1");
        let second = accept(&keys, "db.example", b"two", "host-1");
        let web = accept(&keys, "web.example", b"web", "host-2");
        let mut text = std::fs::read_to_string(keys.known_hosts()).unwrap();
        text.push_str("# kept as written\n");
        std::fs::write(keys.known_hosts(), &text).unwrap();
        // Forget the record, as if it had never heard of the key.
        let locked = keys.lock().unwrap();
        let mut record = locked.record().unwrap();
        record.names.clear();
        locked.write_record(&record).unwrap();
        drop(locked);

        let gone = keys
            .take_back(|key| key.host_id == "host-1" && key.fingerprint == first)
            .unwrap();
        assert_eq!(gone.len(), 1);
        let left: Vec<_> = keys.accepted().unwrap().into_iter().map(|key| key.fingerprint).collect();
        assert_eq!(left, vec![second.clone(), web.clone()]);
        assert!(std::fs::read_to_string(keys.known_hosts()).unwrap().contains("# kept as written"));
        let record = keys.lock().unwrap().record().unwrap();
        assert!(record.of("db.example").trusted.contains(&first));
        assert!(record.printed(&first));

        // Forgetting a Host takes every key accepted for it, and only those.
        assert_eq!(keys.take_back(|key| key.host_id == "host-1").unwrap().len(), 1);
        let left: Vec<_> = keys.accepted().unwrap().into_iter().map(|key| key.fingerprint).collect();
        assert_eq!(left, vec![web]);
        assert!(keys.lock().unwrap().record().unwrap().of("db.example").replaces());
        // Nothing left to take: no write.
        assert!(keys.take_back(|key| key.host_id == "host-1").unwrap().is_empty());
    }

    #[test]
    fn every_change_to_dures_known_hosts_is_told() {
        // Other tests write their own folders at the same time: only this
        // one's are counted.
        static TOLD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
        tell_changes_to(|dir| TOLD.lock().unwrap().push(dir.to_path_buf()));
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let told = || TOLD.lock().unwrap().iter().filter(|dir| **dir == keys.dir).count();
        accept(&keys, "db.example", b"db", "host-1");
        assert_eq!(told(), 1);
        keys.take_back(|key| key.host_id == "host-1").unwrap();
        assert_eq!(told(), 2);
        // Nothing to take: nothing told.
        keys.take_back(|key| key.host_id == "host-1").unwrap();
        assert_eq!(told(), 2);
    }

    #[test]
    fn a_removed_host_takes_its_keys_and_stays_removed() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        accept(&keys, "db.example", b"db", "host-gone");
        accept(&keys, "web.example", b"web", "host-kept");
        assert_eq!(keys.forget_removed_host("host-gone").unwrap(), 1);
        let left: Vec<_> = keys.accepted().unwrap().into_iter().map(|key| key.host_id).collect();
        assert_eq!(left, vec!["host-kept".to_string()]);
        let locked = keys.lock().unwrap();
        assert!(locked.host_removed("host-gone"));
        assert!(!locked.host_removed("host-kept"));
        // Another folder's Host of the same ID is not this one.
        let other = DureKeys::at(root.path().join("other"));
        assert!(!other.lock().unwrap().host_removed("host-gone"));
        drop(locked);
        // Registered again under its ID, as an alias's Host is, it takes keys.
        keys.host_registered("host-gone");
        assert!(!keys.lock().unwrap().host_removed("host-gone"));
    }

    /// Profile `profile`'s copy of the key `body`, filed under `name`, as
    /// `dure profiles add` writes it.
    fn pin_profile(root: &Path, profile: &str, name: &str, body: &[u8]) {
        let dir = root.join("backend-ssh");
        std::fs::create_dir_all(&dir).unwrap();
        let (blob, _) = key(body);
        std::fs::write(
            dir.join(format!("{profile}.known_hosts")),
            format!("{name} ssh-ed25519 {blob}\n"),
        )
        .unwrap();
    }

    #[test]
    fn stopping_trust_or_removing_its_host_takes_the_key_from_each_profile_pinned_to_it() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let db = accept(&keys, "db.example", b"db", "host-1");
        let web = accept(&keys, "web.example", b"web", "host-2");
        pin_profile(root.path(), "db-backend", "db.example", b"db");
        pin_profile(root.path(), "web-backend", "web.example", b"web");
        pin_profile(root.path(), "web-backup", "[web.example]:2222", b"web");
        let pinned = |profile: &str| {
            profile_pins::pinned(root.path())
                .into_iter()
                .find(|(pinned_by, _)| pinned_by == profile)
                .map(|(_, keys)| keys)
                .unwrap()
        };
        assert!(pinned("db-backend").contains(&db));

        // Stop trusting takes it from the profile the row named.
        assert_eq!(
            keys.take_back(|key| key.host_id == "host-1" && key.fingerprint == db)
                .unwrap()
                .len(),
            1
        );
        assert!(pinned("db-backend").is_empty());
        assert_eq!(
            keys.accepted().unwrap()[0].pinned_by_profiles,
            vec!["web-backend", "web-backup"]
        );

        // Removing a Host takes its key from every profile pinned to it.
        assert_eq!(keys.forget_removed_host("host-2").unwrap(), 1);
        assert!(!pinned("web-backend").contains(&web));
        assert!(!pinned("web-backup").contains(&web));
    }

    /// The profiles lose a key before Dure does: where one can't, Dure still
    /// trusts it, so the withdrawal is tried again rather than half done.
    #[cfg(unix)]
    #[test]
    fn a_key_a_profile_cant_lose_stays_trusted_and_the_withdrawal_fails() {
        use std::os::unix::fs::PermissionsExt as _;
        // A superuser writes in any folder.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let db = accept(&keys, "db.example", b"db", "host-1");
        pin_profile(root.path(), "db-backend", "db.example", b"db");
        let pins = root.path().join("backend-ssh");
        std::fs::set_permissions(&pins, std::fs::Permissions::from_mode(0o500)).unwrap();

        let refused = keys.take_back(|key| key.fingerprint == db);

        std::fs::set_permissions(&pins, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(refused.is_err(), "{refused:?}");
        let still = keys.accepted().unwrap();
        assert_eq!(still.len(), 1);
        assert_eq!(still[0].fingerprint, db);
        assert_eq!(still[0].pinned_by_profiles, vec!["db-backend"]);
        // Dure still trusts it, so it isn't listed as withdrawn either.
        assert!(keys.withdrawn_fingerprints().is_empty());
    }

    /// The copy an older CLI writes after a withdrawal, or one whose CLI was
    /// stopped before it took the copy away, loses the key at the next
    /// withdrawal and at the next start (#2232).
    #[test]
    fn a_withdrawn_key_stays_listed_and_leaves_a_copy_written_after_it() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let db = accept(&keys, "db.example", b"db", "host-1");
        let web = accept(&keys, "web.example", b"web", "host-2");
        let pinned = |profile: &str| {
            profile_pins::pinned(root.path())
                .into_iter()
                .find(|(pinned_by, _)| pinned_by == profile)
                .map(|(_, keys)| keys)
                .unwrap()
        };
        keys.take_back(|key| key.fingerprint == db).unwrap();
        assert_eq!(keys.withdrawn_fingerprints(), BTreeSet::from([db.clone()]));

        pin_profile(root.path(), "late", "db.example", b"db");
        keys.take_back(|key| key.fingerprint == web).unwrap();
        assert!(pinned("late").is_empty());
        assert_eq!(
            keys.withdrawn_fingerprints(),
            BTreeSet::from([db.clone(), web])
        );

        pin_profile(root.path(), "later", "db.example", b"db");
        assert!(pinned("later").contains(&db));
        keys.sweep_withdrawn().unwrap();
        assert!(pinned("later").is_empty());
    }

    /// Accepted again, a key leaves the list once every copy that took it
    /// while Dure didn't trust it has lost it; a copy pinned after that keeps
    /// it through the next start.
    #[test]
    fn a_key_accepted_again_leaves_the_list_after_the_copies_lose_it() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let db = accept(&keys, "db.example", b"db", "host-1");
        keys.take_back(|key| key.fingerprint == db).unwrap();
        pin_profile(root.path(), "meanwhile", "other.example", b"db");

        assert_eq!(accept(&keys, "db.example", b"db", "host-1"), db);

        assert!(keys.withdrawn_fingerprints().is_empty());
        let pins = profile_pins::pinned(root.path());
        assert_eq!(pins, vec![("meanwhile".to_string(), BTreeSet::new())]);
        pin_profile(root.path(), "after", "db.example", b"db");
        keys.sweep_withdrawn().unwrap();
        assert!(profile_pins::pinned(root.path())
            .iter()
            .any(|(profile, pinned)| profile == "after" && pinned.contains(&db)));
    }

    /// A key accepted for two Hosts and withdrawn for one leaves every copy,
    /// as before, but isn't listed: Dure still trusts it for the other.
    #[test]
    fn a_key_still_trusted_for_another_host_leaves_the_copies_unlisted() {
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let db = accept(&keys, "db.example", b"db", "host-1");
        accept(&keys, "db-alias.example", b"db", "host-2");
        pin_profile(root.path(), "db-backend", "db.example", b"db");

        keys.take_back(|key| key.host_id == "host-1").unwrap();

        assert!(keys.withdrawn_fingerprints().is_empty());
        assert_eq!(
            profile_pins::pinned(root.path()),
            vec![("db-backend".to_string(), BTreeSet::new())]
        );
        assert_eq!(keys.accepted().unwrap()[0].fingerprint, db);
    }

    #[test]
    fn a_folder_that_cant_be_locked_and_holds_no_keys_has_nothing_to_take_back() {
        let root = tempfile::tempdir().unwrap();
        // A file where the folder would be: no lock can be taken there.
        std::fs::write(root.path().join("ssh"), "").unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        assert!(keys.lock().is_err());
        assert_eq!(keys.forget_removed_host("host-1").unwrap(), 0);
    }
}
