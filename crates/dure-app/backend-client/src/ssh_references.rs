use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use dure_private_files::LeftFolders;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;

use super::pinned_keys::{PinnedKey, every_key_under, keys_under};
use super::{
    DureBackendTransportError, FileIdentity, MAX_SSH_REFERENCE_CATALOG_BYTES, ProfileAuth,
    ProfileTransport, ProfileTrust, SelectedProfile, SshReferences, pinned_keys, ssh_route,
    valid_profile_id,
};

#[cfg(test)]
mod tests;

pub const CATALOG_FILE: &str = "backend-ssh-references.json";
const MAX_REFERENCES: usize = 64;
const MAX_MATERIAL_BYTES: u64 = 1024 * 1024;
const PINNED_MATERIAL_PARENT: &str = "/tmp";
const PINNED_MATERIAL_PREFIX: &str = "dure-ssh-material-";
const KNOWN_HOSTS_NAME: &str = "known_hosts";
const IDENTITY_NAME: &str = "identity";

/// The folders [`pin_with_hook`] and the CLI's `pinBackendSshMaterial` make,
/// where their process ended before it removed them. `ssh` reads what is in
/// one before it logs in, so none is needed a day later, also where its
/// connection still runs.
const LEFT_MATERIAL: LeftFolders<'static> = LeftFolders {
    prefix: PINNED_MATERIAL_PREFIX,
    files: &[
        KNOWN_HOSTS_NAME,
        IDENTITY_NAME,
        ssh_route::ROUTE_REPORT_FILE,
        // The CLI's names for the first two.
        "knownHostsFile",
        "identityFile",
    ],
    unchanged_for: Duration::from_secs(24 * 60 * 60),
};

/// Removes the temporary SSH folders that a Dure process which ended left
/// more than a day ago, and returns how many. For a program's start.
#[must_use]
pub fn remove_left_ssh_folders() -> usize {
    LEFT_MATERIAL.remove_from(Path::new(PINNED_MATERIAL_PARENT))
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    schema_version: u16,
    kind: String,
    references: Vec<Entry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    reference: String,
    kind: Kind,
    path: PathBuf,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    IdentityFile,
    KnownHostsFile,
}

pub struct Compatibility {
    pub profile_id: Option<String>,
    pub known_hosts_file: Option<PathBuf>,
    pub identity_file: Option<PathBuf>,
}

/// The folders this process's connections hold, for
/// [`remove_held_ssh_folders`].
static HELD: Mutex<Held> = Mutex::new(Held {
    ended: false,
    folders: Vec::new(),
});

struct Held {
    /// No more are made: the program is ending.
    ended: bool,
    folders: Vec<Weak<TempDir>>,
}

impl Held {
    /// A folder of its own for one connection, listed before anything is in
    /// it.
    fn new_folder() -> Result<Arc<TempDir>, DureBackendTransportError> {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        if held.ended {
            return Err(unavailable());
        }
        let folder = tempfile::Builder::new()
            .prefix(PINNED_MATERIAL_PREFIX)
            .tempdir_in(PINNED_MATERIAL_PARENT)
            .map(Arc::new)
            .map_err(|_| unavailable())?;
        held.folders.retain(|folder| folder.strong_count() > 0);
        held.folders.push(Arc::downgrade(&folder));
        Ok(folder)
    }
}

/// Removes the temporary SSH folders this process's connections still hold,
/// which each does until its first answer, and lets no new one be opened: for
/// a program that ends without dropping them, as the desktop app does.
pub fn remove_held_ssh_folders() {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.ended = true;
    for folder in held.folders.drain(..).filter_map(|folder| folder.upgrade()) {
        let _ = std::fs::remove_dir_all(folder.path());
    }
}

/// What one `ssh` is started with, under plain names in a folder of its own:
/// a copy of the pinned host keys, and a link to the profile's key file.
pub struct PinnedSshReferences {
    owner: Arc<TempDir>,
    known_hosts_file: PathBuf,
    identity_file: Option<PathBuf>,
}

impl PinnedSshReferences {
    /// Where the route command of a profile that follows an SSH config alias
    /// reports a refusal: in this call's own owner-only folder, gone with it.
    pub fn route_report(&self) -> PathBuf {
        self.owner.path().join(ssh_route::ROUTE_REPORT_FILE)
    }

    pub fn known_hosts_file(&self) -> &Path {
        &self.known_hosts_file
    }

    pub fn identity_file(&self) -> Option<&Path> {
        self.identity_file.as_deref()
    }
}

pub fn unavailable() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_reference_unavailable",
        "the backend SSH reference is unavailable",
    )
}

/// A profile whose pinned copy of host keys is gone, or holds none: Dure
/// stopped trusting every key it pinned, or it was never pinned again after
/// a refused refresh (#2232).
pub fn not_pinned() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_host_key_not_pinned",
        "the backend profile pins no host key",
    )
}

fn same_snapshot(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.len() == right.len()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

fn current_user_owns(uid: u32) -> bool {
    uid == unsafe { libc::geteuid() }
}

fn owner_only_regular(metadata: &std::fs::Metadata, maximum: u64) -> bool {
    metadata.is_file()
        && current_user_owns(metadata.uid())
        && metadata.mode() & 0o077 == 0
        && metadata.len() > 0
        && metadata.len() <= maximum
}

fn owner_only_directory(metadata: &std::fs::Metadata) -> bool {
    metadata.is_dir() && current_user_owns(metadata.uid()) && metadata.mode() & 0o777 == 0o700
}

pub(crate) fn valid_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|value| value.len() <= 1024 && !value.chars().any(char::is_control))
}

fn material_identity(path: PathBuf) -> Result<FileIdentity, DureBackendTransportError> {
    material_identity_with_hook(path, || {})
}

/// The identity of the known_hosts file a profile pins its host keys in.
/// One that isn't there, or pins no key, is refused as
/// [`not_pinned`]; any other failure as [`unavailable`].
fn pinned_known_hosts(path: PathBuf) -> Result<FileIdentity, DureBackendTransportError> {
    if valid_path(&path)
        && std::fs::symlink_metadata(&path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(not_pinned());
    }
    let (identity, source) = material_with_hook(path, || {})?;
    if !pinned_keys::pins_a_key(&source) {
        return Err(not_pinned());
    }
    Ok(identity)
}

pub(crate) fn material_identity_with_hook(
    path: PathBuf,
    after_open: impl FnOnce(),
) -> Result<FileIdentity, DureBackendTransportError> {
    material_with_hook(path, after_open).map(|(identity, _)| identity)
}

/// A material file's identity and the bytes it was taken from.
fn material_with_hook(
    path: PathBuf,
    after_open: impl FnOnce(),
) -> Result<(FileIdentity, Vec<u8>), DureBackendTransportError> {
    if !valid_path(&path) {
        return Err(unavailable());
    }
    let path_before = std::fs::symlink_metadata(&path).map_err(|_| unavailable())?;
    if !owner_only_regular(&path_before, MAX_MATERIAL_BYTES) {
        return Err(unavailable());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|_| unavailable())?;
    let before = file.metadata().map_err(|_| unavailable())?;
    if !owner_only_regular(&before, MAX_MATERIAL_BYTES) || !same_snapshot(&path_before, &before) {
        return Err(unavailable());
    }
    after_open();
    let mut source = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(MAX_MATERIAL_BYTES + 1)
        .read_to_end(&mut source)
        .map_err(|_| unavailable())?;
    let after = file.metadata().map_err(|_| unavailable())?;
    let path_after = std::fs::symlink_metadata(&path).map_err(|_| unavailable())?;
    if source.len() as u64 != before.len()
        || !owner_only_regular(&after, MAX_MATERIAL_BYTES)
        || !owner_only_regular(&path_after, MAX_MATERIAL_BYTES)
        || !same_snapshot(&before, &after)
        || !same_snapshot(&after, &path_after)
    {
        return Err(unavailable());
    }
    let identity = FileIdentity {
        path,
        digest: Sha256::digest(&source).into(),
        device: after.dev(),
        inode: after.ino(),
        size: after.len(),
        modified_seconds: after.mtime(),
        modified_nanoseconds: after.mtime_nsec(),
        changed_seconds: after.ctime(),
        changed_nanoseconds: after.ctime_nsec(),
    };
    Ok((identity, source))
}

fn matches_identity(metadata: &std::fs::Metadata, identity: &FileIdentity) -> bool {
    metadata.dev() == identity.device
        && metadata.ino() == identity.inode
        && metadata.len() == identity.size
        && metadata.mtime() == identity.modified_seconds
        && metadata.mtime_nsec() == identity.modified_nanoseconds
        && metadata.ctime() == identity.changed_seconds
        && metadata.ctime_nsec() == identity.changed_nanoseconds
}

fn same_open_material(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.len() == right.len()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && ((left.ctime() == right.ctime() && left.ctime_nsec() == right.ctime_nsec())
            || right.nlink() < left.nlink())
}

fn read_exact_material(
    identity: &FileIdentity,
    after_open: &impl Fn(&Path),
) -> Result<Vec<u8>, DureBackendTransportError> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(&identity.path)
        .map_err(|_| unavailable())?;
    let before = file.metadata().map_err(|_| unavailable())?;
    if !owner_only_regular(&before, MAX_MATERIAL_BYTES) || !matches_identity(&before, identity) {
        return Err(unavailable());
    }
    after_open(&identity.path);
    let mut source = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(MAX_MATERIAL_BYTES + 1)
        .read_to_end(&mut source)
        .map_err(|_| unavailable())?;
    let after = file.metadata().map_err(|_| unavailable())?;
    if source.len() as u64 != before.len()
        || !owner_only_regular(&after, MAX_MATERIAL_BYTES)
        || !same_open_material(&before, &after)
        || <[u8; 32]>::from(Sha256::digest(&source)) != identity.digest
    {
        return Err(unavailable());
    }
    Ok(source)
}

fn write_snapshot(
    root: &Path,
    name: &str,
    source: &[u8],
) -> Result<PathBuf, DureBackendTransportError> {
    let path = root.join(name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|_| unavailable())?;
    file.write_all(source).map_err(|_| unavailable())?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|_| unavailable())?;
    let metadata = file.metadata().map_err(|_| unavailable())?;
    if !owner_only_regular(&metadata, MAX_MATERIAL_BYTES)
        || metadata.len() != source.len() as u64
        || metadata.mode() & 0o777 != 0o600
    {
        return Err(unavailable());
    }
    Ok(path)
}

/// The path of the key file `identity` was selected as, with every link on the
/// way resolved once, after a check that it is still exactly that file. A
/// profile's path that is itself a link is refused, as when it was selected.
fn checked_identity(
    identity: &FileIdentity,
    after_open: &impl Fn(&Path),
) -> Result<PathBuf, DureBackendTransportError> {
    let path = std::fs::symlink_metadata(&identity.path)
        .ok()
        .filter(std::fs::Metadata::is_file)
        .and_then(|_| std::fs::canonicalize(&identity.path).ok())
        .filter(|path| valid_path(path))
        .ok_or_else(unavailable)?;
    let resolved = FileIdentity {
        path: path.clone(),
        ..identity.clone()
    };
    read_exact_material(&resolved, &|_: &Path| after_open(&identity.path))?;
    Ok(path)
}

/// A link to the key file at `path`. `ssh` follows it and checks the file's
/// own mode, and the link's plain name keeps white space and the characters
/// `ssh` expands (`%`, `$`) out of its options.
fn link_identity(root: &Path, path: &Path) -> Result<PathBuf, DureBackendTransportError> {
    let link = root.join(IDENTITY_NAME);
    std::os::unix::fs::symlink(path, &link).map_err(|_| unavailable())?;
    Ok(link)
}

/// The keys `selected`'s copy pins that one connection can be held to
/// ([`keys_under`]).
pub fn pinned_keys_of(
    selected: &SelectedProfile,
) -> Result<Vec<PinnedKey>, DureBackendTransportError> {
    keys_of(selected, keys_under)
}

/// Every key the server of `selected` could prove, or none where its copy
/// doesn't say ([`every_key_under`]).
pub fn every_pinned_key_of(
    selected: &SelectedProfile,
) -> Result<Vec<PinnedKey>, DureBackendTransportError> {
    keys_of(selected, every_key_under)
}

/// What `read` finds in `selected`'s copy under the name its `ssh` looks up,
/// from the bytes the copy's digest is of.
fn keys_of(
    selected: &SelectedProfile,
    read: fn(&[u8], &str) -> Vec<PinnedKey>,
) -> Result<Vec<PinnedKey>, DureBackendTransportError> {
    let (ProfileTransport::Ssh { host, port, .. }, Some(references)) =
        (&selected.profile.transport, &selected.ssh_references)
    else {
        return Err(unavailable());
    };
    let copy = read_exact_material(&references.known_hosts_file, &|_: &Path| {})?;
    let name = ssh_route::profile_known_hosts_name(host, *port);
    Ok(read(&copy, &name))
}

#[cfg(test)]
pub(crate) fn pin_with_hook(
    references: &SshReferences,
    after_open: impl Fn(&Path),
) -> Result<PinnedSshReferences, DureBackendTransportError> {
    pin(references, None, after_open)
}

/// What one `ssh` is started with. `only` replaces what the profile's copy
/// pins, for a connection that is held to part of it.
pub(crate) fn pin(
    references: &SshReferences,
    only: Option<&str>,
    after_open: impl Fn(&Path),
) -> Result<PinnedSshReferences, DureBackendTransportError> {
    let known_hosts_source = read_exact_material(&references.known_hosts_file, &after_open)?;
    let identity = references
        .identity_file
        .as_ref()
        .map(|identity| checked_identity(identity, &after_open))
        .transpose()?;
    let owner = Held::new_folder()?;
    std::fs::set_permissions(owner.path(), std::fs::Permissions::from_mode(0o700))
        .map_err(|_| unavailable())?;
    let owner_metadata = std::fs::symlink_metadata(owner.path()).map_err(|_| unavailable())?;
    if !owner_only_directory(&owner_metadata) {
        return Err(unavailable());
    }
    let known_hosts = only.map_or(known_hosts_source.as_slice(), str::as_bytes);
    let known_hosts_file = write_snapshot(owner.path(), KNOWN_HOSTS_NAME, known_hosts)?;
    let identity_file = identity
        .map(|identity| link_identity(owner.path(), &identity))
        .transpose()?;
    Ok(PinnedSshReferences {
        owner,
        known_hosts_file,
        identity_file,
    })
}

fn valid_reference(reference: &str, prefix: &str) -> bool {
    reference.strip_prefix(prefix).is_some_and(valid_profile_id)
}

fn parse_catalog(source: &[u8]) -> Result<BTreeMap<String, Entry>, DureBackendTransportError> {
    let catalog: Catalog = serde_json::from_slice(source).map_err(|_| unavailable())?;
    if catalog.schema_version != 1
        || catalog.kind != "dure.backend_ssh_references"
        || catalog.references.len() > MAX_REFERENCES
    {
        return Err(unavailable());
    }
    let mut references = BTreeMap::new();
    for entry in catalog.references {
        let valid_kind = match entry.kind {
            Kind::IdentityFile => valid_reference(&entry.reference, "credential-profile:"),
            Kind::KnownHostsFile => valid_reference(&entry.reference, "known-hosts-profile:"),
        };
        if !valid_kind
            || !valid_path(&entry.path)
            || references.insert(entry.reference.clone(), entry).is_some()
        {
            return Err(unavailable());
        }
    }
    Ok(references)
}

/// An owner-only catalog beside the profiles, or `None` where there is none.
pub(crate) fn read_catalog(path: &Path) -> Result<Option<Vec<u8>>, DureBackendTransportError> {
    read_catalog_with_hook(path, || {})
}

pub(crate) fn read_catalog_with_hook(
    path: &Path,
    after_open: impl FnOnce(),
) -> Result<Option<Vec<u8>>, DureBackendTransportError> {
    let path_before = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    if !owner_only_regular(&path_before, MAX_SSH_REFERENCE_CATALOG_BYTES) {
        return Err(unavailable());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| unavailable())?;
    let before = file.metadata().map_err(|_| unavailable())?;
    if !owner_only_regular(&before, MAX_SSH_REFERENCE_CATALOG_BYTES)
        || !same_snapshot(&path_before, &before)
    {
        return Err(unavailable());
    }
    after_open();
    let mut source = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(MAX_SSH_REFERENCE_CATALOG_BYTES + 1)
        .read_to_end(&mut source)
        .map_err(|_| unavailable())?;
    let after = file.metadata().map_err(|_| unavailable())?;
    let path_after = std::fs::symlink_metadata(path).map_err(|_| unavailable())?;
    if source.len() as u64 != before.len()
        || !owner_only_regular(&after, MAX_SSH_REFERENCE_CATALOG_BYTES)
        || !owner_only_regular(&path_after, MAX_SSH_REFERENCE_CATALOG_BYTES)
        || !same_snapshot(&before, &after)
        || !same_snapshot(&after, &path_after)
    {
        return Err(unavailable());
    }
    Ok(Some(source))
}

fn reference_path(
    references: &BTreeMap<String, Entry>,
    reference: &str,
    expected_kind: Kind,
) -> Result<PathBuf, DureBackendTransportError> {
    references
        .get(reference)
        .filter(|entry| entry.kind == expected_kind)
        .map(|entry| entry.path.clone())
        .ok_or_else(unavailable)
}

fn from_catalog(
    root: &Path,
    auth: &ProfileAuth,
    trust: &ProfileTrust,
) -> Result<Option<SshReferences>, DureBackendTransportError> {
    let Some(source) = read_catalog(&root.join(CATALOG_FILE))? else {
        return Ok(None);
    };
    let references = parse_catalog(&source)?;
    let ProfileTrust::KnownHosts { reference } = trust else {
        return Err(unavailable());
    };
    let known_hosts_file = pinned_known_hosts(reference_path(
        &references,
        reference,
        Kind::KnownHostsFile,
    )?)?;
    let identity_file = match auth {
        ProfileAuth::IdentityFile { reference } => Some(material_identity(reference_path(
            &references,
            reference,
            Kind::IdentityFile,
        )?)?),
        ProfileAuth::SshAgent => None,
        ProfileAuth::Peer => return Err(unavailable()),
    };
    Ok(Some(SshReferences {
        known_hosts_file,
        identity_file,
        ssh_config_alias: None,
    }))
}

pub fn resolve(
    root: &Path,
    selected_profile_id: &str,
    auth: &ProfileAuth,
    trust: &ProfileTrust,
    compatibility: Compatibility,
) -> Result<SshReferences, DureBackendTransportError> {
    if let Some(references) = from_catalog(root, auth, trust)? {
        return Ok(SshReferences {
            ssh_config_alias: ssh_route::followed_alias(root, selected_profile_id)?,
            ..references
        });
    }
    if compatibility.profile_id.as_deref() != Some(selected_profile_id) {
        return Err(unavailable());
    }
    from_paths(
        auth,
        compatibility.known_hosts_file.ok_or_else(unavailable)?,
        compatibility.identity_file,
        None,
    )
}

pub(crate) fn from_paths(
    auth: &ProfileAuth,
    known_hosts: PathBuf,
    identity: Option<PathBuf>,
    ssh_config_alias: Option<String>,
) -> Result<SshReferences, DureBackendTransportError> {
    let known_hosts_file = pinned_known_hosts(known_hosts)?;
    let identity_file = match auth {
        ProfileAuth::IdentityFile { .. } => {
            Some(material_identity(identity.ok_or_else(unavailable)?)?)
        }
        ProfileAuth::SshAgent => None,
        ProfileAuth::Peer => return Err(unavailable()),
    };
    Ok(SshReferences {
        known_hosts_file,
        identity_file,
        ssh_config_alias,
    })
}
