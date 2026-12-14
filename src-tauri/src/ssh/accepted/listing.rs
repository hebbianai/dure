//! The keys accepted in Dure as the SSH hosts list shows them, and taking them
//! back: a person stops trusting one, or removes or re-addresses its Host.
//!
//! A key taken back stays in the record as trusted for its name, so a
//! fingerprint given on the command line never brings it back. New
//! connections ask again; open ones stay until they close. Backend profiles
//! that pinned a copy keep it (#1935), and the Host's key details name them.
//!
//! These answer the app's windows only, never the CLI's control server.

use super::{read_bounded, replace, DureKeys, Locked, Said};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::OnceLock;

/// Every window hears this when Dure's known_hosts changes.
const ACCEPTED_KEYS_EVENT: &str = "dure://ssh/accepted-keys-changed";

/// Backend profiles' pinned copies, under the app root.
const PROFILE_PINS_DIRECTORY: &str = "backend-ssh";
/// Pinned copies read for one listing.
const MAX_PROFILE_PINS: usize = 256;

static ON_CHANGE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Calls `tell` each time a line goes into or out of Dure's known_hosts, from
/// any caller: an accept, a connection retiring a line, or a take-back.
fn tell_changes_to(tell: impl Fn() + Send + Sync + 'static) {
    let _ = ON_CHANGE.set(Box::new(tell));
}

/// Every window of `app` reads the keys accepted in Dure again when they
/// change.
pub(crate) fn tell_windows_of_changes(app: &tauri::AppHandle) {
    use tauri::Emitter as _;
    let app = app.clone();
    tell_changes_to(move || {
        if let Err(error) = app.emit(ACCEPTED_KEYS_EVENT, ()) {
            eprintln!("[ssh] the windows were not told that Dure's known_hosts changed: {error}");
        }
    });
}

pub(super) fn changed() {
    if let Some(tell) = ON_CHANGE.get() {
        tell();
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
    /// How it was accepted: `fingerprint`, given on the command line.
    pub(crate) via: String,
    /// When, as `YYYY-MM-DDTHH:MM:SSZ`.
    pub(crate) at: String,
    /// The Host it was accepted for.
    pub(crate) host_id: String,
    /// Backend profiles holding their own copy of the key, which taking it
    /// back here leaves.
    pub(crate) pinned_by_profiles: Vec<String>,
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
    })
}

/// The SHA256 fingerprint of a known_hosts key of `key_type`.
fn fingerprint_of(key_type: &str, blob: &str) -> Option<String> {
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
        let Some(bytes) = read_bounded(&self.known_hosts())? else {
            return Ok(Vec::new());
        };
        let mut keys: Vec<AcceptedKey> =
            String::from_utf8_lossy(&bytes).lines().filter_map(parse).collect();
        if !keys.is_empty() {
            let pins = self.dir.parent().map(profile_pins).unwrap_or_default();
            for key in &mut keys {
                key.pinned_by_profiles = pins
                    .iter()
                    .filter(|(_, keys)| keys.contains(&key.fingerprint))
                    .map(|(profile, _)| profile.clone())
                    .collect();
            }
        }
        Ok(keys)
    }

    /// Takes back what `goes` picks, under the lock.
    fn take_back(&self, goes: impl Fn(&AcceptedKey) -> bool) -> Result<Vec<AcceptedKey>, String> {
        self.lock()?.take_out(goes)
    }
}

impl Locked<'_> {
    /// Takes out of Dure's known_hosts every line of its own that `goes`
    /// picks, and answers the keys that went. Each stays in the record as
    /// trusted for its name. Taking trust back never waits on the record: a
    /// record that can't be read takes no fingerprint anyway.
    fn take_out(&self, goes: impl Fn(&AcceptedKey) -> bool) -> Result<Vec<AcceptedKey>, String> {
        let path = self.keys.known_hosts();
        let Some(bytes) = read_bounded(&path)? else {
            return Ok(Vec::new());
        };
        let mut gone = Vec::new();
        let mut kept = String::new();
        for line in String::from_utf8_lossy(&bytes).lines() {
            match parse(line).filter(|key| goes(key)) {
                Some(key) => gone.push(key),
                None => {
                    kept.push_str(line);
                    kept.push('\n');
                }
            }
        }
        if gone.is_empty() {
            return Ok(gone);
        }
        replace(&self.keys.dir, &path, kept.as_bytes())?;
        changed();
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

/// Each backend profile's pinned keys: `<root>/backend-ssh/<profile>.known_hosts`.
/// A copy that can't be read names no profile; revoked and certificate
/// authority lines pin nothing.
fn profile_pins(root: &Path) -> Vec<(String, BTreeSet<String>)> {
    let Ok(entries) = std::fs::read_dir(root.join(PROFILE_PINS_DIRECTORY)) else {
        return Vec::new();
    };
    let mut pins: Vec<(String, BTreeSet<String>)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let file_name = entry.file_name().into_string().ok()?;
            let profile = file_name.strip_suffix(".known_hosts")?;
            let plain = !profile.is_empty()
                && profile.len() <= 128
                && profile
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
            plain.then(|| (profile.to_string(), entry.path()))
        })
        .take(MAX_PROFILE_PINS)
        .filter_map(|(profile, path)| {
            let bytes = read_bounded(&path).ok()??;
            let keys = String::from_utf8_lossy(&bytes)
                .lines()
                .filter_map(|line| {
                    let mut parts = line.split_whitespace();
                    let names = parts.next()?;
                    if names.starts_with('@') || names.starts_with('#') {
                        return None;
                    }
                    fingerprint_of(parts.next()?, parts.next()?)
                })
                .collect::<BTreeSet<_>>();
            Some((profile, keys))
        })
        .collect();
    pins.sort();
    pins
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
/// removed or dialled at another address. Answers how many lines went.
#[tauri::command]
pub(crate) async fn ssh_host_keys_forget(host_id: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || match DureKeys::of_user() {
        Some(keys) => Ok(keys.take_back(|key| key.host_id == host_id)?.len()),
        None => Ok(0),
    })
    .await
    .map_err(|error| format!("ssh_host_keys_forget_task_failed: {error}"))?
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
        let pins = root.path().join(PROFILE_PINS_DIRECTORY);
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
        use std::sync::atomic::{AtomicUsize, Ordering};
        static TOLD: AtomicUsize = AtomicUsize::new(0);
        tell_changes_to(|| {
            TOLD.fetch_add(1, Ordering::SeqCst);
        });
        let root = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(root.path().join("ssh"));
        let before = TOLD.load(Ordering::SeqCst);
        accept(&keys, "db.example", b"db", "host-1");
        assert!(TOLD.load(Ordering::SeqCst) > before);
        let before = TOLD.load(Ordering::SeqCst);
        keys.take_back(|key| key.host_id == "host-1").unwrap();
        assert!(TOLD.load(Ordering::SeqCst) > before);
    }
}
