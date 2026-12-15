//! The SSH private keys this device authenticates with.
//!
//! # A software key, and the screens say so
//!
//! On iOS the key is a Keychain item kept to this device, in the app's own
//! access group; on Android it is a file sealed under a key that cannot
//! leave this device's Keystore ([`crate::credential_store`]). Either way a
//! backup cannot carry it to another device. A phone writes a key nowhere
//! else: one its store does not keep is an error that says to reset the
//! device. Elsewhere (a desktop build) it is an ordinary file in the app's
//! config directory, left out of device backups ([`crate::device_backup`]),
//! as is a key an older phone build left until the next start moves it in.
//! Other apps cannot read it — but anything running as this app can,
//! because in every case it is a software key, not one held in the Secure
//! Enclave or the Keystore.
//!
//! That is a deliberate, temporary trade and it is written into the product,
//! not just into this comment: [`crate::device_identity`] still reports
//! `NotProvisioned`, and the pairing and SSH key screens say both where the
//! key is kept and that it is a software key (`mobile/src/sshKeyNotice.ts`).
//! They name the phone's own store, the only place a phone writes the key. A
//! screen that passed a software key off as hardware-backed is the specific
//! outcome this module refuses to produce.
//!
//! The real answer — a Secure Enclave / Keystore-bound `ecdsa-sha2-nistp256`
//! key that russh signs through, behind a Tauri mobile plugin that does not
//! exist for either platform — is scoped in `device_identity`.
//!
//! # Why there is still a second key slot, and why it is now optional in
//! practice as well as in the type
//!
//! The gateway is meant to be reached through a forced command
//! (`command="\"$HOME/.local/bin/hmux\" mobile-gateway",restrict` is what
//! `hmux pair` installs), and a forced command *replaces* whatever the client
//! asked to run — on the hosts where it applies at all. That used to
//! mean one key could serve only one mode, because listing was an argv flag the
//! client could never get past sshd. It no longer is: the listing request is a
//! document on the channel ([`crate::catalog::list_request`]), so **one key
//! serves both modes** and the ordinary setup stores only an attach key.
//!
//! The list slot is kept for the server an operator hardened by hand — a key
//! whose own forced command pins `--list`, which still works and still needs its
//! own line. When no list key is stored the attach key is reused, which is now
//! the normal path rather than a fallback with a caveat.

use crate::credential_store::{self, CredentialError, CredentialKind, Holder};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Which of a server's two possible keys is wanted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyRole {
    /// Authorized for the attach command.
    Attach,
    /// Authorized for a hand-hardened key whose own forced command pins
    /// `--list`. Optional, and normally absent: the listing request travels on
    /// the channel, so [`Self::Attach`] answers it. Falls back to
    /// [`Self::Attach`].
    List,
}

#[derive(Debug)]
pub enum IdentityStoreError {
    /// No key of this role is stored for this server.
    Missing { server_id: String },
    /// The stored text is not an OpenSSH private key at all. Checked on the
    /// way *in* so the failure names the paste, not the handshake.
    NotAPrivateKey,
    /// This phone's credential store did not keep the key, so nothing holds
    /// it: the store's error, and what to do about it.
    NotKept(credential_store::NotKept),
    Io {
        operation: &'static str,
        source: io::Error,
    },
}

impl std::fmt::Display for IdentityStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing { server_id } => {
                write!(formatter, "no SSH key is stored for server {server_id}")
            }
            Self::NotAPrivateKey => formatter.write_str(
                "that is not an OpenSSH private key (it must begin with -----BEGIN and contain PRIVATE KEY)",
            ),
            Self::NotKept(error) => write!(formatter, "keep the SSH key failed: {error}"),
            Self::Io { operation, source } => write!(formatter, "{operation} failed: {source}"),
        }
    }
}

impl std::error::Error for IdentityStoreError {}

/// The header every key this client accepts carries.
///
/// russh decodes OpenSSH-format keys. A PuTTY `.ppk`, an SSH *public* key, or
/// an `authorized_keys` line are all things a user might paste, and all three
/// are well-formed text that fails much later inside the handshake with a
/// message about the key material rather than about the paste.
const PEM_HEADER: &str = "-----BEGIN";
const PEM_PRIVATE: &str = "PRIVATE KEY";

/// Rejects anything that is obviously not a private key.
///
/// Deliberately a shape check and not a parse: parsing here would need russh's
/// decoder and would fail for a *correct* encrypted key with no passphrase
/// supplied yet, which is a legitimate thing to store.
pub fn validate_private_key(text: &str) -> Result<(), IdentityStoreError> {
    let trimmed = text.trim();
    if trimmed.starts_with(PEM_HEADER) && trimmed.contains(PEM_PRIVATE) {
        Ok(())
    } else {
        Err(IdentityStoreError::NotAPrivateKey)
    }
}

/// The pairing identity's file name. Not built from [`stable_digest`] like a
/// server key: it names no server, and a fixed name is what lets a person
/// answer "which key does this phone pair with" by looking.
const PAIRING_IDENTITY_FILE: &str = "pairing-identity.key";

fn key_path(root: &Path, server_id: &str, role: KeyRole) -> PathBuf {
    // The id is hashed rather than used as a file name. Server ids are
    // client-generated UUIDs today, but a `../` or a `/` in one would escape
    // the directory, and a store that is only safe because of who happens to
    // write to it is not safe.
    let digest = stable_digest(server_id);
    let suffix = match role {
        KeyRole::Attach => "attach",
        KeyRole::List => "list",
    };
    root.join(format!("{digest}.{suffix}.key"))
}

/// A short, filesystem-safe, collision-resistant-enough name for an id.
///
/// FNV-1a rather than a cryptographic hash: this is a *naming* function, not a
/// security boundary — the ids it names are chosen by this app, and a
/// collision would mean two of the user's own servers sharing a key file. 64
/// bits is far past what a hand-entered server list can reach.
fn stable_digest(value: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Writes a key, replacing any previous one for that server and role.
///
/// Replacing the attach key also drops a list key that was the same key. A
/// typed-in host used to be stored under both roles at once, and `load`'s
/// list-to-attach fallback already covers a host with one key; a copy left in
/// the list slot would make the listing dial with the key just replaced while
/// the screen shows the new key's public half as the line to register. A list
/// key of its own — the two-key setup — is not the same bytes and stays.
pub fn store(
    root: &Path,
    server_id: &str,
    role: KeyRole,
    private_key_pem: &str,
) -> Result<(), IdentityStoreError> {
    validate_private_key(private_key_pem)?;
    fs::create_dir_all(root).map_err(|source| IdentityStoreError::Io {
        operation: "create the SSH key directory",
        source,
    })?;
    let path = key_path(root, server_id, role);
    if role == KeyRole::Attach {
        drop_list_copy_of(root, server_id, &path)?;
    }
    write_slot(&path, private_key_pem.trim_end().as_bytes())
}

/// Removes the list key when it is byte-for-byte the attach key at `attach_path`.
fn drop_list_copy_of(
    root: &Path,
    server_id: &str,
    attach_path: &Path,
) -> Result<(), IdentityStoreError> {
    let list_path = key_path(root, server_id, KeyRole::List);
    let (Some(list), Some(attach)) = (read_slot(&list_path)?, read_slot(attach_path)?) else {
        return Ok(());
    };
    if list != attach {
        return Ok(());
    }
    remove_slot(&list_path)
}

/// Where a key is staged before it replaces the live one.
fn staging_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    path.with_file_name(name)
}

/// Writes key material to `path` without ever leaving it readable. The SSH
/// keys here and the push key ([`crate::push_key`]) both go through it, so
/// private key material has one way onto disk.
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
pub(crate) fn write_private_file(path: &Path, contents: &[u8]) -> Result<(), IdentityStoreError> {
    let staging = staging_path(path);
    match fs::remove_file(&staging) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(IdentityStoreError::Io {
                operation: "clear the staged private key",
                source,
            });
        }
    }

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    restrict_new_file(&mut options);
    let mut file = options
        .open(&staging)
        .map_err(|source| IdentityStoreError::Io {
            operation: "create the private key file",
            source,
        })?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .map_err(|source| IdentityStoreError::Io {
            operation: "write the private key",
            source,
        })?;
    drop(file);

    fs::rename(&staging, path)
        .and_then(|()| sync_folder(path))
        .map_err(|source| IdentityStoreError::Io {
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

/// Reads the key for `role`, falling back to the attach key for a list request.
///
/// The fallback is one-directional. An attach must never silently use the list
/// key: under the two-key setup that key is pinned to `--list`, so the attach
/// would run a listing, and a handshake reply that is a catalog document is
/// far more confusing than a missing key.
pub fn load(root: &Path, server_id: &str, role: KeyRole) -> Result<String, IdentityStoreError> {
    match read_slot(&key_path(root, server_id, role)) {
        Ok(Some(key)) => Ok(key),
        Ok(None) if role == KeyRole::List => {
            match read_slot(&key_path(root, server_id, KeyRole::Attach))? {
                Some(key) => Ok(key),
                None => Err(IdentityStoreError::Missing {
                    server_id: server_id.to_string(),
                }),
            }
        }
        Ok(None) => Err(IdentityStoreError::Missing {
            server_id: server_id.to_string(),
        }),
        Err(error) => Err(error),
    }
}

fn read_key(path: &Path) -> Result<Option<String>, IdentityStoreError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(IdentityStoreError::Io {
            operation: "read the SSH key",
            source,
        }),
    }
}

// # Key slots
//
// A key is kept under its file's name: where the platform has a credential
// store ([`crate::credential_store`]), as a credential there and nowhere
// else; where it has none, in the file at `path`. A file beside a store is
// what an older build left, and wins over the store until the move at start
// takes it in ([`move_keys`]) or a write replaces it. Every error the store
// answers is an error, so a key is "not there" only when the store says so,
// and only then is a pairing identity minted.

/// The credential name for the key at `path`: its file name.
fn slot_name(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()
}

fn store_error(operation: &'static str, error: impl std::fmt::Display) -> IdentityStoreError {
    IdentityStoreError::Io {
        operation,
        source: io::Error::other(error.to_string()),
    }
}

/// The store SSH keys are kept in, where this app has one.
fn key_store() -> Option<&'static dyn credential_store::CredentialStore> {
    credential_store::platform(CredentialKind::SshKey)
}

fn read_slot(path: &Path) -> Result<Option<String>, IdentityStoreError> {
    if let Some(key) = read_key(path)? {
        return Ok(Some(key));
    }
    let (Some(store), Some(name)) = (key_store(), slot_name(path)) else {
        return Ok(None);
    };
    let Some(bytes) = store
        .read(CredentialKind::SshKey, name)
        .map_err(|error| store_error("read the SSH key", error))?
    else {
        return Ok(None);
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| store_error("read the SSH key", CredentialError::NotReadBack))
}

/// Keep `contents` as the key at `path`: in the store where there is one,
/// and nowhere else, so a key the store does not keep is the store's error
/// with what to do, and no file holds it; a file an older build left goes
/// once the store gives the key back the same. Without a store, the file
/// holds it.
fn write_slot(path: &Path, contents: &[u8]) -> Result<(), IdentityStoreError> {
    let name = slot_name(path).ok_or_else(|| IdentityStoreError::Io {
        operation: "keep the SSH key",
        source: io::Error::from(io::ErrorKind::InvalidInput),
    })?;
    match credential_store::store_credential(key_store(), CredentialKind::SshKey, name, contents) {
        Ok(Holder::Store) => remove_files(path),
        Ok(Holder::Caller) => write_private_file(path, contents),
        Err(error) => Err(IdentityStoreError::NotKept(error)),
    }
}

fn remove_slot(path: &Path) -> Result<(), IdentityStoreError> {
    remove_files(path)?;
    let (Some(store), Some(name)) = (key_store(), slot_name(path)) else {
        return Ok(());
    };
    store
        .remove(CredentialKind::SshKey, name)
        .map_err(|error| store_error("delete the SSH key", error))
}

/// Whether a key is kept at `path`, without reading the key material.
fn slot_exists(path: &Path) -> bool {
    if path.exists() {
        return true;
    }
    match (key_store(), slot_name(path)) {
        (Some(store), Some(name)) => store
            .names(CredentialKind::SshKey)
            .is_ok_and(|names| names.iter().any(|kept| kept == name)),
        _ => false,
    }
}

/// Remove the key file at `path` and its staging file: a crash between
/// create and rename leaves a complete private key at that name, and a copy
/// that outlives the slot naming it is a file nobody will think to delete.
fn remove_files(path: &Path) -> Result<(), IdentityStoreError> {
    for target in [staging_path(path), path.to_path_buf()] {
        match fs::remove_file(target) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(IdentityStoreError::Io {
                    operation: "delete the SSH key",
                    source,
                });
            }
        }
    }
    Ok(())
}

/// At start, move the keys an older build wrote as files into the credential
/// store, where there is one. A key's file goes only once the store gives it
/// back the same; one that fails stays a file, and is tried again at the next
/// start. A staging file an older build left ([`settle_staged`]) is settled
/// first. Each file is tried; the first failure is returned.
pub fn move_keys(root: &Path) -> Result<(), IdentityStoreError> {
    let mut outcome = settle_staged(root);
    let Some(store) = key_store() else {
        return outcome;
    };
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return outcome,
        Err(source) => {
            return outcome.and(Err(IdentityStoreError::Io {
                operation: "read the SSH key directory",
                source,
            }));
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = slot_name(&path) else {
            continue;
        };
        if !name.ends_with(".key") {
            continue;
        }
        let key = match read_key(&path) {
            Ok(Some(key)) => key,
            Ok(None) => continue,
            Err(error) => {
                outcome = outcome.and(Err(error));
                continue;
            }
        };
        if credential_store::keep(store, CredentialKind::SshKey, name, key.as_bytes()).is_ok() {
            outcome = outcome.and(remove_files(&path));
        }
    }
    outcome
}

/// A private key from its first line to its last: a staged copy cut off
/// part way is no key to keep.
fn whole_private_key(text: &str) -> bool {
    let trimmed = text.trim();
    validate_private_key(trimmed).is_ok()
        && trimmed.lines().last().is_some_and(|last| {
            last.starts_with("-----END ") && last.ends_with(" PRIVATE KEY-----")
        })
}

/// Settle the staging files (`*.key.new`) an older build left when it
/// stopped between writing a key and putting it in place. Where a key is
/// kept under that name already (a file, or in the store), the staged copy
/// goes. Otherwise the staged key is kept under that name, as a key just
/// written is ([`write_slot`]), and its staging file goes; one that is not a
/// whole private key goes unkept.
fn settle_staged(root: &Path) -> Result<(), IdentityStoreError> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(IdentityStoreError::Io {
                operation: "read the SSH key directory",
                source,
            });
        }
    };
    let mut outcome = Ok(());
    for entry in entries.flatten() {
        let staged = entry.path();
        let Some(key_name) = slot_name(&staged)
            .and_then(|name| name.strip_suffix(".new"))
            .filter(|name| name.ends_with(".key"))
        else {
            continue;
        };
        let key_path = staged.with_file_name(key_name);
        outcome = outcome.and(settle(&staged, &key_path));
    }
    outcome
}

fn settle(staged: &Path, key_path: &Path) -> Result<(), IdentityStoreError> {
    if read_slot(key_path)?.is_none() {
        if let Some(key) = read_key(staged)?.filter(|key| whole_private_key(key)) {
            return write_slot(key_path, key.trim_end().as_bytes());
        }
    }
    match fs::remove_file(staged) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(IdentityStoreError::Io {
            operation: "delete the staged SSH key",
            source,
        }),
    }
}

/// The one key this install pairs with, created on first use.
///
/// # Why this is not a fresh key per pairing
///
/// It was, and that made the laptop's "remove this phone" a half-truth. Each
/// pairing installed its own `authorized_keys` line on every configured
/// server, so a phone that had paired three times held three keys and removing
/// the device took one of them — the phone kept walking in through the others.
/// The owner reported it as "some of them still work" and the servers agreed:
/// seven pairing lines on one box, five on another (2026-09-05).
///
/// The laptop groups a phone's records by public-key fingerprint, so one
/// durable key is what makes one phone one identity there. Pairing again
/// re-uses this key rather than adding to the pile.
///
/// # What it costs
///
/// Per-pairing keys could, in principle, be revoked one at a time. Nothing
/// asked for that: a pairing is not a session, and the operator's unit of
/// thought is the phone. What the granularity actually bought was an
/// unrevocable pile.
///
/// The key lives in the same directory as the per-server keys, so
/// `device_reset` — which renames the whole config root — takes it too. That
/// is the property the reset screen promises: after it, this is a new phone,
/// and the laptop will file its next pairing under a new identity.
pub fn pairing_identity(
    root: &Path,
    generate: impl FnOnce() -> Result<String, IdentityStoreError>,
) -> Result<String, IdentityStoreError> {
    let path = root.join(PAIRING_IDENTITY_FILE);
    if let Some(stored) = read_slot(&path)? {
        // Validated on the way out as well as in: a truncated or hand-edited
        // file must fail here, where the message is about the stored key,
        // rather than inside a handshake that will name the network instead.
        validate_private_key(&stored)?;
        return Ok(stored);
    }
    let minted = generate()?;
    validate_private_key(&minted)?;
    fs::create_dir_all(root).map_err(|source| IdentityStoreError::Io {
        operation: "create the SSH key directory",
        source,
    })?;
    write_slot(&path, minted.trim_end().as_bytes())?;
    Ok(minted)
}

/// Drops this install's pairing identity, so the next pairing mints a new one.
///
/// Called when the last computer that filed this phone under the key has
/// removed it ([`crate::unpair::take_back_grant`]), so the next pairing starts
/// as a new phone. Missing is success — there is nothing to drop on a phone
/// that has never paired.
pub fn forget_pairing_identity(root: &Path) -> Result<(), IdentityStoreError> {
    remove_slot(&root.join(PAIRING_IDENTITY_FILE))
}

/// Whether a key of this role is stored, without reading the key material.
///
/// The UI needs to render "this server has a key" on every list row, and
/// loading private keys into memory to draw a label is how key material ends
/// up somewhere it was never meant to be.
#[must_use]
pub fn has_key(root: &Path, server_id: &str, role: KeyRole) -> bool {
    slot_exists(&key_path(root, server_id, role))
}

/// Deletes both keys for a server. Called when the server entry goes away, so
/// that removing a server does not leave its key on disk.
pub fn forget(root: &Path, server_id: &str) -> Result<(), IdentityStoreError> {
    for role in [KeyRole::Attach, KeyRole::List] {
        remove_slot(&key_path(root, server_id, role))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str =
        "-----BEGIN OPENSSH PRIVATE KEY-----\nbody\n-----END OPENSSH PRIVATE KEY-----";

    #[test]
    fn a_stored_key_round_trips() {
        let directory = tempfile::tempdir().expect("tempdir");

        store(directory.path(), "server-a", KeyRole::Attach, KEY).expect("store");

        assert_eq!(
            load(directory.path(), "server-a", KeyRole::Attach).expect("load"),
            KEY
        );
    }

    /// A typed-in host used to be stored under both roles at once. Replacing
    /// the attach key must not leave that copy behind in the list slot: the
    /// listing would dial with the old key while the screen shows the new
    /// key's public half as the one to register.
    #[test]
    fn replacing_an_attach_key_drops_a_list_key_that_was_the_same_key() {
        let directory = tempfile::tempdir().expect("tempdir");
        const REPLACEMENT: &str =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nnext\n-----END OPENSSH PRIVATE KEY-----";
        store(directory.path(), "server-a", KeyRole::Attach, KEY).expect("store attach");
        store(directory.path(), "server-a", KeyRole::List, KEY).expect("store list");

        store(directory.path(), "server-a", KeyRole::Attach, REPLACEMENT).expect("replace");

        assert!(!has_key(directory.path(), "server-a", KeyRole::List));
        assert_eq!(
            load(directory.path(), "server-a", KeyRole::List).expect("list falls back"),
            REPLACEMENT
        );
        assert_eq!(
            load(directory.path(), "server-a", KeyRole::Attach).expect("attach"),
            REPLACEMENT
        );
    }

    /// A list key of its own — the two-key setup — is not touched by an
    /// attach replacement.
    #[test]
    fn replacing_an_attach_key_keeps_a_distinct_list_key() {
        let directory = tempfile::tempdir().expect("tempdir");
        const LIST: &str =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nlist\n-----END OPENSSH PRIVATE KEY-----";
        const REPLACEMENT: &str =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nnext\n-----END OPENSSH PRIVATE KEY-----";
        store(directory.path(), "server-a", KeyRole::Attach, KEY).expect("store attach");
        store(directory.path(), "server-a", KeyRole::List, LIST).expect("store list");

        store(directory.path(), "server-a", KeyRole::Attach, REPLACEMENT).expect("replace");

        assert!(has_key(directory.path(), "server-a", KeyRole::List));
        assert_eq!(
            load(directory.path(), "server-a", KeyRole::List).expect("list"),
            LIST
        );
    }

    #[test]
    fn a_missing_key_is_a_named_error_rather_than_an_empty_string() {
        let directory = tempfile::tempdir().expect("tempdir");

        let error = load(directory.path(), "server-a", KeyRole::Attach)
            .expect_err("no key must not read as an empty key");

        assert!(matches!(error, IdentityStoreError::Missing { .. }));
    }

    /// The two-key setup: a list request may borrow the attach key, because
    /// the common first-time setup is one unrestricted key.
    #[test]
    fn a_list_request_falls_back_to_the_attach_key() {
        let directory = tempfile::tempdir().expect("tempdir");
        store(directory.path(), "server-a", KeyRole::Attach, KEY).expect("store");

        assert_eq!(
            load(directory.path(), "server-a", KeyRole::List).expect("fallback"),
            KEY
        );
    }

    /// The reverse must never happen. A list key is pinned to `--list` under
    /// the hardened setup, so an attach borrowing it would run a listing and
    /// answer the handshake with a catalog document.
    #[test]
    fn an_attach_never_borrows_the_list_key() {
        let directory = tempfile::tempdir().expect("tempdir");
        store(directory.path(), "server-a", KeyRole::List, KEY).expect("store");

        let error = load(directory.path(), "server-a", KeyRole::Attach)
            .expect_err("an attach must not fall back to the list key");

        assert!(matches!(error, IdentityStoreError::Missing { .. }));
    }

    #[test]
    fn a_public_key_paste_is_refused_at_the_point_it_is_pasted() {
        let error = validate_private_key("ssh-ed25519 AAAAC3Nz… phone")
            .expect_err("a public key must be refused");

        assert!(matches!(error, IdentityStoreError::NotAPrivateKey));
    }

    #[test]
    fn an_encrypted_key_is_accepted_because_the_passphrase_comes_later() {
        validate_private_key(
            "-----BEGIN OPENSSH PRIVATE KEY-----\nencrypted-body\n-----END OPENSSH PRIVATE KEY-----",
        )
        .expect("an encrypted key is still a key");
    }

    /// A server id is used to *name* a file. It is a UUID today, but a store
    /// that is only safe because of who happens to write to it is not safe.
    #[test]
    fn a_traversing_server_id_cannot_escape_the_key_directory() {
        let directory = tempfile::tempdir().expect("tempdir");

        store(directory.path(), "../../escaped", KeyRole::Attach, KEY).expect("store");

        let written: Vec<_> = fs::read_dir(directory.path())
            .expect("read dir")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(written.len(), 1, "{written:?}");
        assert!(!written[0].to_string_lossy().contains(".."), "{written:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_written_key_is_not_readable_by_the_rest_of_the_machine() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().expect("tempdir");

        store(directory.path(), "server-a", KeyRole::Attach, KEY).expect("store");

        let path = key_path(directory.path(), "server-a", KeyRole::Attach);
        let mode = fs::metadata(&path).expect("metadata").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    }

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
        let destination = key_path(directory.path(), "server-a", KeyRole::Attach);
        fs::create_dir_all(directory.path()).expect("create the key directory");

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

    /// A symlink at the key path must not become a pipe for the private key to
    /// leave the app's directory. `fs::write` follows it and writes *through*
    /// it; a rename replaces the link.
    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_key_path_cannot_carry_the_key_out_of_the_directory() {
        let directory = tempfile::tempdir().expect("tempdir");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        let stolen = elsewhere.path().join("stolen");
        fs::write(&stolen, b"untouched").expect("seed the target");
        let destination = key_path(directory.path(), "server-a", KeyRole::Attach);
        fs::create_dir_all(directory.path()).expect("create the key directory");
        std::os::unix::fs::symlink(&stolen, &destination).expect("plant the symlink");

        store(directory.path(), "server-a", KeyRole::Attach, KEY).expect("store");

        assert_eq!(
            fs::read_to_string(&stolen).expect("read the planted target"),
            "untouched",
            "the private key was written through a planted symlink"
        );
        assert_eq!(
            fs::read_to_string(&destination).expect("read the key"),
            KEY,
            "the key must land at its own path"
        );
    }

    /// The same attack against the staging name. `create_new` refuses to open
    /// anything already there, and the removal that precedes it unlinks the
    /// link rather than following it.
    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_staging_path_cannot_carry_the_key_out_either() {
        let directory = tempfile::tempdir().expect("tempdir");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        let stolen = elsewhere.path().join("stolen");
        fs::write(&stolen, b"untouched").expect("seed the target");
        let destination = key_path(directory.path(), "server-a", KeyRole::Attach);
        fs::create_dir_all(directory.path()).expect("create the key directory");
        std::os::unix::fs::symlink(&stolen, staging_path(&destination)).expect("plant the symlink");

        store(directory.path(), "server-a", KeyRole::Attach, KEY).expect("store");

        assert_eq!(
            fs::read_to_string(&stolen).expect("read the planted target"),
            "untouched",
            "the private key was written through a planted staging symlink"
        );
    }

    /// Replacing a key must leave exactly one file behind. A staging file that
    /// survives is a second copy of a private key that nobody will think to
    /// delete.
    #[test]
    fn replacing_a_key_leaves_no_staged_copy_behind() {
        let directory = tempfile::tempdir().expect("tempdir");
        let replacement =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nsecond\n-----END OPENSSH PRIVATE KEY-----";

        store(directory.path(), "server-a", KeyRole::Attach, KEY).expect("first");
        store(directory.path(), "server-a", KeyRole::Attach, replacement).expect("second");

        let written: Vec<_> = fs::read_dir(directory.path())
            .expect("read dir")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(
            load(directory.path(), "server-a", KeyRole::Attach).expect("load"),
            replacement
        );
    }

    #[test]
    fn forgetting_a_server_removes_both_of_its_keys() {
        let directory = tempfile::tempdir().expect("tempdir");
        store(directory.path(), "server-a", KeyRole::Attach, KEY).expect("store");
        store(directory.path(), "server-a", KeyRole::List, KEY).expect("store");

        forget(directory.path(), "server-a").expect("forget");

        assert!(!has_key(directory.path(), "server-a", KeyRole::Attach));
        assert!(!has_key(directory.path(), "server-a", KeyRole::List));
    }

    #[test]
    fn forgetting_a_server_that_has_no_keys_is_not_an_error() {
        let directory = tempfile::tempdir().expect("tempdir");

        forget(directory.path(), "server-a")
            .expect("removing nothing is a state, not a transition");
    }

    /// 짝짓기마다 키를 새로 만들면 서버마다 줄이 하나씩 쌓이고, 노트북의
    /// "이 폰 삭제"는 그중 하나만 거둔다 — 지운 뒤에도 폰이 들어가는 그 상태다.
    /// 두 번째 짝짓기가 첫 번째와 같은 키를 써야 한 폰이 하나의 신원이 된다.
    #[test]
    fn pairing_twice_uses_the_same_identity() {
        let directory = tempfile::tempdir().expect("tempdir");
        let second = format!("{KEY}\n");

        let first = pairing_identity(directory.path(), || Ok(KEY.to_string())).expect("mint");
        let again = pairing_identity(directory.path(), || Ok(second.clone()))
            .expect("the stored key answers the second scan");

        assert_eq!(first.trim(), KEY);
        assert_eq!(
            again.trim(),
            KEY,
            "the second pairing must not mint a key the first pairing's servers never saw"
        );
    }

    /// 기기 초기화는 설정 디렉터리째 옮긴다. 그 뒤의 이 폰은 새 폰이어야 하고,
    /// 노트북은 다음 짝짓기를 새 신원으로 적는다.
    #[test]
    fn a_reset_config_directory_mints_a_new_identity() {
        let directory = tempfile::tempdir().expect("tempdir");
        pairing_identity(directory.path(), || Ok(KEY.to_string())).expect("mint");
        let fresh = directory.path().join("after-reset");

        let minted = pairing_identity(&fresh, || Ok(KEY.to_string())).expect("mint again");

        assert_eq!(minted.trim(), KEY);
        assert!(fresh.join(PAIRING_IDENTITY_FILE).exists());
    }

    /// 잘린 파일은 여기서 이름을 갖고 실패해야 한다. 그대로 들고 나가면
    /// 핸드셰이크가 네트워크 이야기를 하며 실패한다.
    #[test]
    fn a_stored_identity_that_is_not_a_key_is_refused_by_name() {
        let directory = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(directory.path()).expect("directory");
        fs::write(directory.path().join(PAIRING_IDENTITY_FILE), "잘린 파일").expect("write");

        let refusal = pairing_identity(directory.path(), || Ok(KEY.to_string()));

        assert!(matches!(refusal, Err(IdentityStoreError::NotAPrivateKey)));
    }

    mod with_a_credential_store {
        use super::*;
        use crate::credential_store::memory::MemoryStore;
        use crate::credential_store::{testing, CredentialStore, RESET_ADVICE};

        fn store() -> &'static MemoryStore {
            Box::leak(Box::new(MemoryStore::default()))
        }

        fn files(root: &Path) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(root)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        }

        #[test]
        fn keeps_keys_in_the_store_and_none_on_disk() {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let credentials = store();
            let _platform = testing::use_store(credentials);

            store_key(root, "server-1", KeyRole::Attach, KEY);
            assert_eq!(files(root), Vec::<String>::new());
            assert_eq!(load(root, "server-1", KeyRole::Attach).unwrap(), KEY);
            assert!(has_key(root, "server-1", KeyRole::Attach));
            assert!(!has_key(root, "server-1", KeyRole::List));
            // The list role falls back to the attach key, in the store too.
            assert_eq!(load(root, "server-1", KeyRole::List).unwrap(), KEY);

            let minted = pairing_identity(root, || Ok(KEY.to_string())).unwrap();
            assert_eq!(minted, KEY);
            assert_eq!(files(root), Vec::<String>::new());
            assert_eq!(
                pairing_identity(root, || panic!("minted twice")).unwrap(),
                KEY
            );

            forget(root, "server-1").unwrap();
            forget_pairing_identity(root).unwrap();
            assert!(credentials
                .names(CredentialKind::SshKey)
                .unwrap()
                .is_empty());
        }

        /// A phone's store is the only place a key goes. A server's key or
        /// the pairing identity it does not keep is the store's error, which
        /// says to reset the device, and nothing holds the key: no file, and
        /// no copy in the store.
        #[test]
        fn keeps_no_key_anywhere_when_the_store_does_not_keep_it() {
            for fault in ["refused", "corrupted", "unavailable"] {
                let directory = tempfile::tempdir().unwrap();
                let root = directory.path();
                let credentials = store();
                match fault {
                    "refused" => *credentials.refuse_writes.lock().unwrap() = true,
                    "corrupted" => *credentials.corrupt_writes.lock().unwrap() = true,
                    _ => *credentials.unavailable.lock().unwrap() = true,
                }
                let _platform = testing::use_store(credentials);

                let refusals = [
                    super::store(root, "server-1", KeyRole::Attach, KEY).map(|()| String::new()),
                    pairing_identity(root, || Ok(KEY.to_string())),
                ];
                for refusal in refusals {
                    let message = refusal.unwrap_err().to_string();
                    // One that cannot be read either says so first.
                    if fault != "unavailable" {
                        assert!(message.ends_with(RESET_ADVICE), "{fault}: {message}");
                    }
                }
                assert_eq!(files(root), Vec::<String>::new(), "{fault}");
                assert!(credentials.items.lock().unwrap().is_empty(), "{fault}");
                assert!(!has_key(root, "server-1", KeyRole::Attach), "{fault}");
            }
        }

        /// A key an older build staged is not lost to a store that does not
        /// keep it, nor put in a key file: it stays staged until one does.
        #[test]
        fn a_staged_key_waits_for_a_store_that_keeps_it() {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let credentials = store();
            *credentials.refuse_writes.lock().unwrap() = true;
            let _platform = testing::use_store(credentials);
            fs::write(root.join("b.key.new"), OTHER).unwrap();
            let refusal = move_keys(root).unwrap_err().to_string();
            assert!(refusal.ends_with(RESET_ADVICE), "{refusal}");
            assert_eq!(files(root), ["b.key.new"]);

            *credentials.refuse_writes.lock().unwrap() = false;
            move_keys(root).unwrap();
            assert_eq!(files(root), Vec::<String>::new());
            assert_eq!(
                read_slot(&root.join("b.key")).unwrap().as_deref(),
                Some(OTHER)
            );
        }

        #[test]
        fn says_a_key_cannot_be_read_while_the_phone_is_locked() {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let credentials = store();
            let _platform = testing::use_store(credentials);
            store_key(root, "server-1", KeyRole::Attach, KEY);
            *credentials.locked.lock().unwrap() = true;
            assert!(matches!(
                load(root, "server-1", KeyRole::Attach),
                Err(IdentityStoreError::Io { .. })
            ));
            // Not minted again: a locked store is not an empty one.
            assert!(pairing_identity(root, || panic!("minted while locked")).is_err());
        }

        #[test]
        fn a_refused_read_is_never_taken_for_no_key() {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let credentials = store();
            let _platform = testing::use_store(credentials);
            pairing_identity(root, || Ok(KEY.to_string())).unwrap();
            let kept = || {
                credentials
                    .items
                    .lock()
                    .unwrap()
                    .get(&(CredentialKind::SshKey, PAIRING_IDENTITY_FILE.to_string()))
                    .cloned()
            };
            assert_eq!(kept(), Some(KEY.as_bytes().to_vec()));

            // Reads refused while writes still go through: no new key.
            *credentials.refuse_reads.lock().unwrap() = true;
            let writes = *credentials.writes.lock().unwrap();
            assert!(pairing_identity(root, || panic!("minted over a kept key")).is_err());
            assert_eq!(*credentials.writes.lock().unwrap(), writes);
            assert_eq!(kept(), Some(KEY.as_bytes().to_vec()));

            // A refused removal is not a forget.
            *credentials.refuse_reads.lock().unwrap() = false;
            *credentials.refuse_removes.lock().unwrap() = true;
            assert!(forget_pairing_identity(root).is_err());
            assert_eq!(kept(), Some(KEY.as_bytes().to_vec()));
        }

        const OTHER: &str =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nother\n-----END OPENSSH PRIVATE KEY-----";

        #[test]
        fn settles_the_staged_keys_an_older_build_left() {
            for with_store in [true, false] {
                let directory = tempfile::tempdir().unwrap();
                let root = directory.path();
                // Without a store: a platform that has none keeps keys in files.
                let _platform = with_store.then(|| testing::use_store(store()));
                // Kept beside its staged copy: the staged copy goes.
                fs::write(root.join("a.key"), KEY).unwrap();
                fs::write(root.join("a.key.new"), OTHER).unwrap();
                // Staged alone: kept under its name.
                fs::write(root.join("b.key.new"), OTHER).unwrap();
                // Not a whole key: goes unkept.
                fs::write(root.join("c.key.new"), &KEY[..KEY.len() - 20]).unwrap();
                // Another file is not a staged key.
                fs::write(root.join("notes.new"), b"words").unwrap();

                move_keys(root).unwrap();

                let left = if with_store {
                    vec!["notes.new".to_string()]
                } else {
                    ["a.key", "b.key", "notes.new"].map(String::from).to_vec()
                };
                assert_eq!(files(root), left, "{with_store}");
                assert_eq!(
                    read_slot(&root.join("a.key")).unwrap().as_deref(),
                    Some(KEY)
                );
                assert_eq!(
                    read_slot(&root.join("b.key")).unwrap().as_deref(),
                    Some(OTHER)
                );
                assert_eq!(read_slot(&root.join("c.key")).unwrap(), None);
            }
        }

        #[test]
        fn a_key_in_the_store_wins_over_a_staged_copy() {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let credentials = store();
            let _platform = testing::use_store(credentials);
            pairing_identity(root, || Ok(KEY.to_string())).unwrap();
            fs::write(root.join("pairing-identity.key.new"), OTHER).unwrap();
            move_keys(root).unwrap();
            assert_eq!(files(root), Vec::<String>::new());
            assert_eq!(
                pairing_identity(root, || panic!("minted again")).unwrap(),
                KEY
            );
        }

        #[test]
        fn moves_an_older_builds_key_files_once_kept() {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            store_key(root, "server-1", KeyRole::Attach, KEY);
            pairing_identity(root, || Ok(KEY.to_string())).unwrap();
            assert_eq!(files(root).len(), 2);

            let refusing = store();
            *refusing.refuse_writes.lock().unwrap() = true;
            {
                let _platform = testing::use_store(refusing);
                move_keys(root).unwrap();
            }
            assert_eq!(files(root).len(), 2);

            let credentials = store();
            let _platform = testing::use_store(credentials);
            move_keys(root).unwrap();
            assert_eq!(files(root), Vec::<String>::new());
            assert_eq!(load(root, "server-1", KeyRole::Attach).unwrap(), KEY);
            assert_eq!(
                pairing_identity(root, || panic!("minted again")).unwrap(),
                KEY
            );
        }

        #[test]
        fn moves_an_older_builds_key_files_into_sealed_files() {
            use crate::credential_store::sealed_files::{gcm::GcmSealer, SealedFiles};
            use crate::credential_store::SEALED_FOLDER;
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("identities");
            store_key(&root, "server-1", KeyRole::Attach, KEY);
            pairing_identity(&root, || Ok(KEY.to_string())).unwrap();
            assert_eq!(files(&root).len(), 2);

            let sealed = directory.path().join(SEALED_FOLDER);
            let credentials: &'static SealedFiles<GcmSealer> = Box::leak(Box::new(
                SealedFiles::new(sealed.clone(), GcmSealer::default()),
            ));
            let _platform = testing::use_store(credentials);
            move_keys(&root).unwrap();
            assert_eq!(files(&root), Vec::<String>::new());
            assert_eq!(files(&sealed.join("ssh-key")).len(), 2);
            assert_eq!(load(&root, "server-1", KeyRole::Attach).unwrap(), KEY);
            assert_eq!(
                pairing_identity(&root, || panic!("minted again")).unwrap(),
                KEY
            );
            for file in files(&sealed.join("ssh-key")) {
                let bytes = fs::read(sealed.join("ssh-key").join(&file)).unwrap();
                assert!(!bytes
                    .windows(KEY.len())
                    .any(|window| window == KEY.as_bytes()));
            }
        }

        #[test]
        fn keeps_no_key_in_a_file_beside_sealed_ones() {
            use crate::credential_store::sealed_files::{gcm::GcmSealer, SealedFiles};
            use crate::credential_store::SEALED_FOLDER;
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("identities");
            let credentials: &'static SealedFiles<GcmSealer> = Box::leak(Box::new(
                SealedFiles::new(directory.path().join(SEALED_FOLDER), GcmSealer::default()),
            ));
            let _platform = testing::use_store(credentials);
            store_key(&root, "server-1", KeyRole::Attach, KEY);

            // The key the SSH keys were sealed under is gone: a new server's
            // key and a new pairing identity are refused, with what to do,
            // and no file holds either.
            credentials.sealer().lose_key();
            for refusal in [
                super::store(&root, "server-2", KeyRole::Attach, KEY).map(|_| ()),
                pairing_identity(&root, || Ok(KEY.to_string())).map(|_| ()),
            ] {
                let message = refusal.unwrap_err().to_string();
                assert!(message.contains("Reset device"), "{message}");
            }
            assert_eq!(files(&root), Vec::<String>::new());
        }

        /// Before anything is sealed, a keystore that cannot be reached
        /// leaves nothing to plain files either: a server's key and the
        /// pairing identity are refused, with what to do, and nothing holds
        /// either.
        #[test]
        fn keeps_no_key_in_a_file_when_the_keystore_cannot_be_reached() {
            use crate::credential_store::sealed_files::{gcm::GcmSealer, SealedFiles};
            use crate::credential_store::SEALED_FOLDER;
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("identities");
            let sealed = directory.path().join(SEALED_FOLDER);
            let credentials: &'static SealedFiles<GcmSealer> = Box::leak(Box::new(
                SealedFiles::new(sealed.clone(), GcmSealer::default()),
            ));
            *credentials.sealer().unreachable.lock().unwrap() = true;
            let _platform = testing::use_store(credentials);
            for refusal in [
                super::store(&root, "server-1", KeyRole::Attach, KEY).map(|_| ()),
                pairing_identity(&root, || Ok(KEY.to_string())).map(|_| ()),
            ] {
                let message = refusal.unwrap_err().to_string();
                assert!(message.ends_with(RESET_ADVICE), "{message}");
            }
            assert_eq!(files(&root), Vec::<String>::new());
            assert!(!sealed.exists());
        }

        #[test]
        fn replacing_the_attach_key_drops_a_list_copy_in_the_store() {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let _platform = testing::use_store(store());
            store_key(root, "server-1", KeyRole::List, KEY);
            store_key(root, "server-1", KeyRole::Attach, KEY);
            let next =
                "-----BEGIN OPENSSH PRIVATE KEY-----\nnext\n-----END OPENSSH PRIVATE KEY-----";
            store_key(root, "server-1", KeyRole::Attach, next);
            assert!(!has_key(root, "server-1", KeyRole::List));
            assert_eq!(load(root, "server-1", KeyRole::List).unwrap(), next);
        }

        fn store_key(root: &Path, server_id: &str, role: KeyRole, key: &str) {
            super::store(root, server_id, role, key).unwrap();
        }
    }
}
