//! A private key kept under a file's name: the SSH keys this phone signs in
//! with ([`crate::identity_store`]) and its push key ([`crate::push_key`]).
//!
//! Where the platform has a credential store ([`crate::credential_store`]),
//! the key is kept there, as a credential named by the file, and nowhere
//! else: one the store does not keep is the store's error, which says to
//! reset the device, and no file holds it ([`KeySlot::write`]). Where it has
//! none (a desktop), the file holds it, written private
//! ([`write_private_file`]).
//!
//! A file beside a store is what an older build left. It wins over the store
//! until the move at start takes it in ([`KeySlot::move_in`]) or a write
//! replaces it. Every error the store answers is an error, so a key is "not
//! there" only when the store says so.

use crate::credential_store::{self, CredentialKind, CredentialStore, Holder, NotKept};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// A step that failed, and why.
#[derive(Debug)]
pub(crate) struct KeySlotError {
    pub operation: &'static str,
    pub source: io::Error,
}

impl fmt::Display for KeySlotError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} failed: {}", self.operation, self.source)
    }
}

impl std::error::Error for KeySlotError {}

impl KeySlotError {
    /// The store's refusal, when the step that failed is a key the store did
    /// not keep ([`KeySlot::write`]): a caller can say what to do about it.
    pub fn not_kept(&self) -> Option<NotKept> {
        self.source.get_ref()?.downcast_ref::<NotKept>().copied()
    }
}

/// A kind of key kept in slots: the credential kind the store keeps it as,
/// and what an error calls reading, keeping and deleting one.
pub(crate) struct KeyKind {
    pub credential: CredentialKind,
    pub read: &'static str,
    pub keep: &'static str,
    pub delete: &'static str,
}

/// The key of a kind named by the file at a path.
#[derive(Clone, Copy)]
pub(crate) struct KeySlot<'a> {
    kind: &'static KeyKind,
    path: &'a Path,
}

impl<'a> KeySlot<'a> {
    pub const fn new(kind: &'static KeyKind, path: &'a Path) -> Self {
        Self { kind, path }
    }

    /// The credential name: the file's name.
    fn name(self) -> Option<&'a str> {
        self.path.file_name()?.to_str()
    }

    /// The store this kind is kept in, where this app has one.
    fn store(self) -> Option<&'static dyn CredentialStore> {
        credential_store::platform(self.kind.credential)
    }

    fn failed(operation: &'static str, error: impl fmt::Display) -> KeySlotError {
        KeySlotError {
            operation,
            source: io::Error::other(error.to_string()),
        }
    }

    /// The key: the file an older build left, else what the store keeps.
    pub fn read(self) -> Result<Option<Vec<u8>>, KeySlotError> {
        if let Some(key) = read_file(self.path, self.kind.read)? {
            return Ok(Some(key));
        }
        let (Some(store), Some(name)) = (self.store(), self.name()) else {
            return Ok(None);
        };
        store
            .read(self.kind.credential, name)
            .map_err(|error| Self::failed(self.kind.read, error))
    }

    /// Keep `contents` as the key: in the store where there is one, and
    /// nowhere else, so a key the store does not keep is the store's error
    /// with what to do, and no file holds it; a file an older build left goes
    /// once the store gives the key back the same. Without a store, the file
    /// holds it.
    pub fn write(self, contents: &[u8]) -> Result<(), KeySlotError> {
        let name = self.name().ok_or_else(|| KeySlotError {
            operation: self.kind.keep,
            source: io::Error::from(io::ErrorKind::InvalidInput),
        })?;
        match credential_store::store_credential(self.store(), self.kind.credential, name, contents)
        {
            Ok(Holder::Store) => self.remove_file(),
            Ok(Holder::Caller) => write_private_file(self.path, contents),
            Err(error) => Err(KeySlotError {
                operation: self.kind.keep,
                source: io::Error::other(error),
            }),
        }
    }

    /// Delete the key: its file and what the store keeps.
    pub fn remove(self) -> Result<(), KeySlotError> {
        self.remove_file()?;
        let (Some(store), Some(name)) = (self.store(), self.name()) else {
            return Ok(());
        };
        store
            .remove(self.kind.credential, name)
            .map_err(|error| Self::failed(self.kind.delete, error))
    }

    /// Whether a key is kept here, without reading it.
    pub fn exists(self) -> bool {
        if self.path.exists() {
            return true;
        }
        match (self.store(), self.name()) {
            (Some(store), Some(name)) => store
                .names(self.kind.credential)
                .is_ok_and(|names| names.iter().any(|kept| kept == name)),
            _ => false,
        }
    }

    /// At start, move the key an older build wrote as a file into the store,
    /// where there is one. The file goes only once the store gives the key
    /// back the same; one the store does not keep stays a file, and is tried
    /// again at the next start.
    pub fn move_in(self) -> Result<(), KeySlotError> {
        let (Some(store), Some(name)) = (self.store(), self.name()) else {
            return Ok(());
        };
        let Some(key) = read_file(self.path, self.kind.read)? else {
            return Ok(());
        };
        if credential_store::keep(store, self.kind.credential, name, &key).is_err() {
            return Ok(());
        }
        self.remove_file()
    }

    /// Remove the key's file and its staging file: a crash between create
    /// and rename leaves a complete private key at that name, and a copy that
    /// outlives the slot naming it is a file nobody will think to delete.
    fn remove_file(self) -> Result<(), KeySlotError> {
        remove_private_file(self.path).map_err(|source| KeySlotError {
            operation: self.kind.delete,
            source,
        })
    }
}

/// The bytes of the file at `path`, or `None` when there is none.
pub(crate) fn read_file(
    path: &Path,
    operation: &'static str,
) -> Result<Option<Vec<u8>>, KeySlotError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(KeySlotError { operation, source }),
    }
}

/// Where a private file is staged before it replaces the live one.
pub(crate) fn staging_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    path.with_file_name(name)
}

/// Remove the private file at `path` and its staging file
/// ([`write_private_file`]). Each is tried; the first failure is returned.
pub(crate) fn remove_private_file(path: &Path) -> io::Result<()> {
    let staged = remove_staged(path);
    staged.and(remove_if_there(path))
}

/// Remove the copy a write staged for `path` and never put in place.
pub(crate) fn remove_staged(path: &Path) -> io::Result<()> {
    remove_if_there(&staging_path(path))
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        outcome => outcome,
    }
}

/// Writes private bytes to `path` without ever leaving them readable. Key
/// files ([`KeySlot`]), the push key's epoch and grant record
/// ([`crate::push_key`]) and Android's sealed credentials
/// ([`crate::credential_store::sealed_files`]) all go through it, so private
/// material has one way onto disk.
///
/// # Why not `fs::write` and then `set_permissions`
///
/// `fs::write` creates with `0666 & !umask`, so on a machine whose umask is
/// `022` the private key exists at `0644` for the whole of the write and until
/// the `chmod` lands. That window is short and it is real: on a desktop dev run
/// the config directory is an ordinary home directory, and any process on the
/// box wins the race by simply reading the file. The mode therefore comes from
/// `OpenOptions::mode` at *creation*, which the kernel applies before the file
/// descriptor exists — there is no moment at which the file is both present and
/// wide.
///
/// # Why a staging file and a rename
///
/// Two properties, neither of which writing in place has:
///
/// - **Replacing a key is atomic.** A crash mid-write leaves the previous key
///   whole rather than a truncated one, which the SSH handshake would reject
///   with a message about the key material.
/// - **It is on disk before anything counts on it.** The file is flushed
///   before the rename and its folder after it, so a caller that deletes
///   another copy once this one is written (the move into a credential store)
///   never loses both to a power loss.
/// - **A symlink planted at the key path cannot carry the key out of the
///   directory.** `fs::write` follows a symlink and writes *through* it;
///   `fs::rename` replaces the link itself. The staging file is created with
///   `create_new`, which refuses to follow anything already at that name, and
///   the stale-staging removal before it is `remove_file`, which unlinks a
///   symlink rather than its target. If something re-plants between the two,
///   `create_new` fails and the write is refused — the one outcome that is
///   never "the key was written somewhere else".
pub(crate) fn write_private_file(path: &Path, contents: &[u8]) -> Result<(), KeySlotError> {
    let staging = staging_path(path);
    match fs::remove_file(&staging) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(KeySlotError {
                operation: "clear the staged private key",
                source,
            });
        }
    }

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    restrict_new_file(&mut options);
    let mut file = options.open(&staging).map_err(|source| KeySlotError {
        operation: "create the private key file",
        source,
    })?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .map_err(|source| KeySlotError {
            operation: "write the private key",
            source,
        })?;
    drop(file);

    fs::rename(&staging, path)
        .and_then(|()| sync_folder(path))
        .map_err(|source| KeySlotError {
            operation: "commit the private key",
            source,
        })
}

/// The folder holding `path`, on disk: its new name survives a power loss,
/// so a caller that deletes another copy once this one is written never
/// loses both.
#[cfg(unix)]
fn sync_folder(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(folder) => fs::File::open(folder)?.sync_all(),
        None => Ok(()),
    }
}

/// Windows cannot open a folder to flush it; its renames are journaled.
#[cfg(not(unix))]
fn sync_folder(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Asks the kernel for `0600` at creation time, where the platform has modes.
#[cfg(unix)]
fn restrict_new_file(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

/// Windows has no mode bits to set here; the per-app container is the boundary.
/// Present so the caller is not `cfg`-shaped, and so this file compiles on the
/// desktop targets `cargo test` runs on.
#[cfg(not(unix))]
fn restrict_new_file(_options: &mut OpenOptions) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mode must come from the *create*, not from a `chmod` afterwards.
    ///
    /// A permissive umask is what makes the difference observable: a
    /// `fs::write` creates at `0666 & !umask`, so under umask `000` the file
    /// sits at `0666` until the `chmod` lands. This test reads the mode of the
    /// staged file — the one the write actually goes to — while it still
    /// exists, which is the window the old shape left open.
    #[cfg(unix)]
    #[test]
    fn the_staged_key_is_private_from_the_moment_it_exists() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().expect("tempdir");
        let destination = directory.path().join("server.attach.key");

        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        restrict_new_file(&mut options);
        let staging = staging_path(&destination);
        let file = options.open(&staging).expect("create the staged key");

        let mode = file.metadata().expect("metadata").permissions().mode();
        assert_eq!(
            mode & 0o777,
            0o600,
            "the staged key was {mode:o} before a single byte was written"
        );
    }

    #[test]
    fn removing_a_private_file_takes_its_staged_copy_too() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("push-key.p8");
        fs::write(&path, b"key").unwrap();
        fs::write(staging_path(&path), b"staged").unwrap();

        remove_private_file(&path).unwrap();

        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
        // Nothing there is not an error.
        remove_private_file(&path).unwrap();
    }
}
