//! One authoritative reset for device-local connection state.
//!
//! The configuration directory contains the SSH server inventory, its private
//! keys, paired Hub tokens, and remembered Hub layouts. Renaming that directory
//! makes the visible transition from the complete old snapshot to no snapshot
//! one filesystem operation; deleting each store in turn would expose a
//! half-reset device when a later delete fails.
//!
//! The push key's folder ([`crate::push_key`]) is a folder of its own,
//! outside the configuration directory that may move into the App Group. The
//! reset takes that folder the same way, right after, so "device keys will be
//! deleted" stays true for the push key too. The tokens and keys the
//! platform's credential store keeps ([`crate::credential_store`]), the push
//! key among them, go once the configuration folder that named them has left
//! its path; a push key whose folder went without it is never used again.
//!
//! On Android the configuration directory is the app's whole data folder,
//! which an app may not rename. Android erases that folder itself
//! ([`android`]), with the WebView's files and the Keystore key.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

const QUARANTINE_SUFFIX: &str = ".device-reset";
#[cfg(target_os = "android")]
pub(crate) mod android;

static CONFIG_MUTATION_LOCK: Mutex<()> = Mutex::new(());
static CONFIG_GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
pub(crate) struct ConfigGeneration(u64);

#[derive(Debug)]
pub enum DeviceResetError {
    InvalidConfigRoot,
    MutationSuperseded,
    Io {
        operation: &'static str,
        source: io::Error,
    },
    /// Android was asked to erase the app's data and did not.
    #[cfg(target_os = "android")]
    NotErased,
}

impl std::fmt::Display for DeviceResetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfigRoot => formatter.write_str("the app config directory has no name"),
            Self::MutationSuperseded => {
                formatter.write_str("device configuration was reset during this operation")
            }
            Self::Io { operation, source } => write!(formatter, "{operation} failed: {source}"),
            #[cfg(target_os = "android")]
            Self::NotErased => formatter.write_str(
                "Android didn't clear Dure's data. Clear it in this phone's settings, under Dure's storage",
            ),
        }
    }
}

impl std::error::Error for DeviceResetError {}

impl DeviceResetError {
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidConfigRoot => "device_reset_invalid_config_root",
            Self::MutationSuperseded => "device_reset_superseded_mutation",
            Self::Io { .. } => "device_reset_io",
            #[cfg(target_os = "android")]
            Self::NotErased => "device_reset_not_erased",
        }
    }
}

pub(crate) fn current_generation() -> ConfigGeneration {
    ConfigGeneration(CONFIG_GENERATION.load(Ordering::Acquire))
}

pub(crate) fn mutation_guard(
    generation: ConfigGeneration,
) -> Result<MutexGuard<'static, ()>, DeviceResetError> {
    let guard = config_guard();
    if generation.0 == CONFIG_GENERATION.load(Ordering::Acquire) {
        Ok(guard)
    } else {
        Err(DeviceResetError::MutationSuperseded)
    }
}

/// Removes all device-local connection state: each of `roots` (the
/// configuration directory first, then the push key folder and the copies of
/// received files) as one visible snapshot change.
///
/// A failed cleanup leaves only the quarantined snapshot. The ordinary store
/// paths already read as empty, and the next call finishes removing that
/// quarantine before attempting another reset. A root that fails does not
/// keep the next one: each is attempted, and the first failure is returned.
///
/// The credentials go once the configuration folder has left its path,
/// whatever became of deleting it or the other folders: a pairing after it
/// starts from an empty folder and must not find the old ones. A folder
/// still in place keeps them with it.
#[cfg_attr(target_os = "android", allow(dead_code))] // Android erases it all ([`android`]).
pub fn reset(roots: &[PathBuf]) -> Result<(), DeviceResetError> {
    let _guard = config_guard();
    let mut result = Ok(());
    let mut config_left = false;
    for (place, root) in roots.iter().enumerate() {
        let (left, outcome) = reset_root(root);
        config_left |= place == 0 && left;
        result = result.and(outcome);
    }
    if let (true, Some(config)) = (config_left, roots.first()) {
        result = result.and(forget_credentials(config));
    }
    crate::work_catalog::WORK.reset();
    CONFIG_GENERATION.fetch_add(1, Ordering::AcqRel);
    result
}

/// Move `root` out of its path and delete it: whether it left its path (it
/// was moved, or nothing was there), and how the whole of it went.
fn reset_root(root: &Path) -> (bool, Result<(), DeviceResetError>) {
    let quarantine = match quarantine_path(root) {
        Ok(quarantine) => quarantine,
        Err(error) => return (false, Err(error)),
    };
    if let Err(error) = remove_snapshot(&quarantine) {
        return (false, Err(error));
    }
    match fs::rename(root, &quarantine) {
        Ok(()) => (true, remove_snapshot(&quarantine)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (true, Ok(())),
        Err(source) => (
            false,
            Err(DeviceResetError::Io {
                operation: "quarantine device configuration",
                source,
            }),
        ),
    }
}

/// Forget every credential the platform's store keeps for this phone, with
/// its mark in the emptied configuration folder `config` until that is
/// done, so a pairing after the reset never finds one ([`credential_store`]).
/// A failure is returned; the clear finishes before the store is next used.
///
/// [`credential_store`]: crate::credential_store
fn forget_credentials(config: &Path) -> Result<(), DeviceResetError> {
    crate::credential_store::forget_all(config).map_err(|error| DeviceResetError::Io {
        operation: "delete the device's credentials",
        source: io::Error::other(error),
    })
}

fn config_guard() -> MutexGuard<'static, ()> {
    match CONFIG_MUTATION_LOCK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn quarantine_path(config_root: &Path) -> Result<PathBuf, DeviceResetError> {
    let mut name: OsString = config_root
        .file_name()
        .ok_or(DeviceResetError::InvalidConfigRoot)?
        .to_os_string();
    name.push(QUARANTINE_SUFFIX);
    Ok(config_root.with_file_name(name))
}

fn remove_snapshot(path: &Path) -> Result<(), DeviceResetError> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(DeviceResetError::Io {
            operation: "delete quarantined device configuration",
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reset_removes_the_complete_device_snapshot() {
        // Given
        let directory = tempfile::tempdir().expect("tempdir");
        let root = directory.path().join("dev.hebbian.ide.mobile");
        fs::create_dir_all(root.join("identities")).expect("create identities");
        for relative in [
            "servers.json",
            "hubs.json",
            "layouts.json",
            "identities/server.attach.key",
        ] {
            fs::write(root.join(relative), b"private device state").expect("seed state");
        }

        let push = directory.path().join("dev.hebbian.ide.mobile.push");
        fs::create_dir_all(&push).expect("create push key folder");
        fs::write(push.join("push-key.p8"), b"private key").expect("seed push key");

        // When
        reset(&[root.clone(), push.clone()]).expect("reset device");

        // Then
        for removed in [&root, &push] {
            assert!(!removed.exists());
            assert!(!quarantine_path(removed).expect("quarantine path").exists());
        }
    }

    #[test]
    fn reset_finishes_cleanup_left_by_an_interrupted_reset() {
        // Given
        let directory = tempfile::tempdir().expect("tempdir");
        let root = directory.path().join("dev.hebbian.ide.mobile");
        let quarantine = quarantine_path(&root).expect("quarantine path");
        fs::create_dir_all(quarantine.join("identities")).expect("create quarantine");
        fs::write(
            quarantine.join("identities/server.attach.key"),
            b"private key",
        )
        .expect("seed interrupted reset");

        // When
        reset(std::slice::from_ref(&root)).expect("finish reset");

        // Then
        assert!(!quarantine.exists());
        assert!(!root.exists());
    }

    mod with_a_credential_store {
        use super::*;
        use crate::credential_store::memory::MemoryStore;
        use crate::credential_store::{testing, CredentialKind, CredentialStore};

        fn holding_a_key() -> &'static MemoryStore {
            let store: &'static MemoryStore = Box::leak(Box::default());
            store
                .write(CredentialKind::SshKey, "pairing-identity.key", b"key")
                .unwrap();
            store
        }

        #[cfg(unix)]
        fn set_mode(path: &Path, mode: u32) {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }

        #[cfg(unix)]
        #[test]
        fn forgets_once_the_folder_left_its_path_though_deleting_it_failed() {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("dev.hebbian.ide.mobile");
            let locked_in = root.join("identities");
            fs::create_dir_all(&locked_in).unwrap();
            fs::write(locked_in.join("server.attach.key"), b"key").unwrap();
            // Its contents cannot be deleted, so removing the quarantine fails.
            set_mode(&locked_in, 0o555);
            let credentials = holding_a_key();
            let _store = testing::use_store(credentials);

            let result = reset(std::slice::from_ref(&root));
            set_mode(&quarantine_path(&root).unwrap().join("identities"), 0o755);
            if result.is_ok() {
                // Run as root, which deletes it anyway: nothing to show here.
                return;
            }
            assert!(credentials
                .names(CredentialKind::SshKey)
                .unwrap()
                .is_empty());
            // Done: the emptied folder keeps no mark.
            assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        }

        #[cfg(unix)]
        #[test]
        fn keeps_the_credentials_while_the_folder_is_in_place() {
            let directory = tempfile::tempdir().unwrap();
            let parent = directory.path().join("config");
            let root = parent.join("dev.hebbian.ide.mobile");
            fs::create_dir_all(&root).unwrap();
            // The folder cannot be moved out of the way.
            set_mode(&parent, 0o555);
            let credentials = holding_a_key();
            let _store = testing::use_store(credentials);

            let result = reset(std::slice::from_ref(&root));
            set_mode(&parent, 0o755);
            if result.is_ok() {
                return;
            }
            assert!(root.exists());
            assert_eq!(
                credentials.names(CredentialKind::SshKey).unwrap(),
                ["pairing-identity.key"]
            );
        }

        #[test]
        fn resets_without_a_store_and_marks_its_clear_for_when_there_is_one() {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("dev.hebbian.ide.mobile");
            fs::create_dir_all(root.join("identities")).unwrap();
            let credentials = holding_a_key();
            *credentials.unavailable.lock().unwrap() = true;
            let _store = testing::use_store(credentials);
            reset(std::slice::from_ref(&root)).unwrap();
            assert!(!root.join("identities").exists());
            // A clear marked for every kind.
            assert_eq!(
                fs::read_dir(&root).unwrap().count(),
                CredentialKind::ALL.len()
            );

            // The next run with a store clears it before anything is read.
            drop(_store);
            *credentials.unavailable.lock().unwrap() = false;
            let _store = testing::use_store(credentials);
            crate::credential_store::start_clear(&root, false).unwrap();
            assert!(credentials
                .names(CredentialKind::SshKey)
                .unwrap()
                .is_empty());
        }
    }

    #[test]
    fn a_mutation_started_before_reset_cannot_recreate_device_state() {
        // Given
        let directory = tempfile::tempdir().expect("tempdir");
        let root = directory.path().join("dev.hebbian.ide.mobile");
        fs::create_dir_all(&root).expect("create config root");
        let generation = current_generation();
        let writer_root = root.clone();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (continue_tx, continue_rx) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            started_tx.send(()).expect("announce writer");
            continue_rx.recv().expect("resume writer");
            let guard = mutation_guard(generation)?;
            fs::write(writer_root.join("servers.json"), b"late state")
                .expect("write permitted state");
            drop(guard);
            Ok::<(), DeviceResetError>(())
        });
        started_rx.recv().expect("writer started");

        // When
        reset(std::slice::from_ref(&root)).expect("reset device");
        continue_tx.send(()).expect("resume writer");
        let result = writer.join().expect("join writer");

        // Then
        assert!(matches!(result, Err(DeviceResetError::MutationSuperseded)));
        assert!(!root.exists());
    }
}
