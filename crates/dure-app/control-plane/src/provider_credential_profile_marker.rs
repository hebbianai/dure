use dure_private_files::Entry;
use std::ffi::CStr;
#[cfg(unix)]
use std::ffi::CString;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use dure_app::{
    PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1, ProviderCredentialProfileDirectoryNameV1,
    ProviderCredentialProfileV1, ProviderIdV1,
};
use sha2::{Digest, Sha256};

use super::ProviderCredentialProfileErrorV1;

pub(super) const PROFILE_GENERATION_FILE_NAME: &CStr = c".dure-profile-generation-v1";
const MAX_PROFILE_GENERATION_FILE_BYTES: u64 = 192;

pub(super) struct ProfileDirectoryObservation {
    pub(super) canonical_path: PathBuf,
    directory: File,
    pub(super) device: u64,
    pub(super) inode: u64,
}

pub(super) fn observe_profile_directory(
    home: &Path,
    profile_directory_name: &ProviderCredentialProfileDirectoryNameV1,
    error: ProviderCredentialProfileErrorV1,
) -> Result<ProfileDirectoryObservation, ProviderCredentialProfileErrorV1> {
    let accounts = home.join("accounts");
    let accounts_metadata = Entry::kept_at(&accounts).map_err(|_| error)?;
    if !owner_directory(&accounts_metadata) {
        return Err(error);
    }
    let canonical_accounts = dunce::canonicalize(&accounts).map_err(|_| error)?;
    let profile = accounts.join(profile_directory_name.as_str());
    let before = Entry::kept_at(&profile).map_err(|_| error)?;
    if !owner_directory(&before) {
        return Err(error);
    }
    let canonical_path = dunce::canonicalize(&profile).map_err(|_| error)?;
    if canonical_path.parent() != Some(canonical_accounts.as_path()) {
        return Err(error);
    }
    let after = Entry::kept_at(&canonical_path).map_err(|_| error)?;
    if !owner_directory(&after) || before.id() != after.id() {
        return Err(error);
    }
    #[cfg(windows)]
    let directory =
        hmux_local_platform::private_storage::open_entry(&canonical_path).map_err(|_| error)?;
    #[cfg(unix)]
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(&canonical_path)
        .map_err(|_| error)?;
    let opened = Entry::of(&directory).map_err(|_| error)?;
    if !owner_directory(&opened) || opened.id() != after.id() {
        return Err(error);
    }
    Ok(ProfileDirectoryObservation {
        canonical_path,
        directory,
        device: after.id().volume,
        // The existing account record holds a 64-bit file number. Never
        // truncate a larger identity into another account's.
        inode: after.id().file.try_into().map_err(|_| error)?,
    })
}

pub(super) fn reobserve_same_profile_directory(
    home: &Path,
    profile_directory_name: &ProviderCredentialProfileDirectoryNameV1,
    before: &ProfileDirectoryObservation,
    error: ProviderCredentialProfileErrorV1,
) -> Result<ProfileDirectoryObservation, ProviderCredentialProfileErrorV1> {
    let after = observe_profile_directory(home, profile_directory_name, error)?;
    if before.canonical_path != after.canonical_path
        || before.device != after.device
        || before.inode != after.inode
    {
        return Err(error);
    }
    Ok(after)
}

/// The generation a profile folder holds.
pub(super) struct PublishedProfileGeneration {
    pub(super) generation: String,
    /// No earlier than when an account ID was last given this generation: the
    /// marker's change time. The marker is written once, a copy of it is a new
    /// file, and a registration that gives an ID this generation anew renews
    /// it (`renew_profile_generation`). Only moving the folder keeps it.
    pub(super) since_unix_ms: i64,
}

/// Marks the folder's generation as given to an account ID now, by moving its
/// marker's change time forward. Its content stays.
pub(super) fn renew_profile_generation(
    observation: &ProfileDirectoryObservation,
    error: ProviderCredentialProfileErrorV1,
) -> Result<(), ProviderCredentialProfileErrorV1> {
    #[cfg(unix)]
    let renewed = open_profile_generation_file(&observation.directory)
        .and_then(|marker| marker.set_modified(std::time::SystemTime::now()));
    #[cfg(windows)]
    let renewed = observation.in_directory(|folder| {
        let marker = open_profile_generation_file(folder, true)?;
        marker.set_modified(std::time::SystemTime::now())
    });
    renewed.map_err(|_| error)
}

pub(super) fn read_profile_generation(
    observation: &ProfileDirectoryObservation,
    provider_id: &ProviderIdV1,
    reference_id: &str,
    error: ProviderCredentialProfileErrorV1,
) -> Result<Option<String>, ProviderCredentialProfileErrorV1> {
    Ok(
        read_published_profile_generation(observation, provider_id, reference_id, error)?
            .map(|published| published.generation),
    )
}

pub(super) fn read_published_profile_generation(
    observation: &ProfileDirectoryObservation,
    provider_id: &ProviderIdV1,
    reference_id: &str,
    error: ProviderCredentialProfileErrorV1,
) -> Result<Option<PublishedProfileGeneration>, ProviderCredentialProfileErrorV1> {
    #[cfg(unix)]
    let opened = open_profile_generation_file(&observation.directory);
    #[cfg(windows)]
    let opened = observation.in_directory(|folder| open_profile_generation_file(folder, false));
    let mut file = match opened {
        Ok(file) => file,
        Err(file_error) if file_error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(error),
    };
    let entry = Entry::of(&file).map_err(|_| error)?;
    let metadata = entry.metadata();
    if !crate::private_record::private_file(&entry)
        || metadata.len() > MAX_PROFILE_GENERATION_FILE_BYTES
    {
        return Err(error);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    Read::by_ref(&mut file)
        .take(MAX_PROFILE_GENERATION_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| error)?;
    if bytes.len() as u64 > MAX_PROFILE_GENERATION_FILE_BYTES {
        return Err(error);
    }
    let content = std::str::from_utf8(&bytes).map_err(|_| error)?;
    let generation = content.strip_suffix('\n').ok_or(error)?;
    let profile = ProviderCredentialProfileV1 {
        schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
        provider_id: provider_id.clone(),
        reference_id: reference_id.into(),
        credential_generation: generation.into(),
    };
    profile.validate().map_err(|_| error)?;
    Ok(Some(PublishedProfileGeneration {
        generation: profile.credential_generation,
        since_unix_ms: changed_unix_ms(metadata),
    }))
}

/// A file's change time in Unix milliseconds, as the file system stamped it.
/// File systems may stamp it from a coarser clock than `SystemTime::now`.
#[cfg(unix)]
pub(super) fn changed_unix_ms(metadata: &fs::Metadata) -> i64 {
    metadata.ctime() * 1000 + metadata.ctime_nsec() / 1_000_000
}

/// Windows exposes creation and last-write times, not Unix ctime. Take
/// the later so copying a marker with its write time or renewing it both
/// start a new interval. An unreadable time can never predate a host.
#[cfg(windows)]
pub(super) fn changed_unix_ms(metadata: &fs::Metadata) -> i64 {
    let stamp = || {
        metadata
            .created()
            .ok()?
            .max(metadata.modified().ok()?)
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis()
            .try_into()
            .ok()
    };
    stamp().unwrap_or(i64::MAX)
}

pub(super) fn publish_profile_generation(
    observation: &ProfileDirectoryObservation,
    provider_id: &ProviderIdV1,
    reference_id: &str,
    expected_generation: &str,
    error: ProviderCredentialProfileErrorV1,
) -> Result<(), ProviderCredentialProfileErrorV1> {
    if let Some(existing) = read_profile_generation(observation, provider_id, reference_id, error)?
    {
        return if existing == expected_generation {
            Ok(())
        } else {
            Err(error)
        };
    }
    publish_new(observation, expected_generation, error)?;
    match read_profile_generation(observation, provider_id, reference_id, error)? {
        Some(generation) if generation == expected_generation => Ok(()),
        _ => Err(error),
    }
}

#[cfg(unix)]
fn publish_new(
    observation: &ProfileDirectoryObservation,
    expected_generation: &str,
    error: ProviderCredentialProfileErrorV1,
) -> Result<(), ProviderCredentialProfileErrorV1> {
    let file_name = PROFILE_GENERATION_FILE_NAME.to_str().map_err(|_| error)?;
    let temporary_name =
        CString::new(format!("{file_name}.{}.tmp", random_hex::<12>(error)?)).map_err(|_| error)?;
    let descriptor = unsafe {
        libc::openat(
            observation.directory.as_raw_fd(),
            temporary_name.as_ptr(),
            libc::O_CLOEXEC | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_WRONLY,
            0o600,
        )
    };
    if descriptor < 0 {
        return Err(error);
    }
    let mut temporary = unsafe { File::from_raw_fd(descriptor) };
    let write_result = temporary
        .write_all(format!("{expected_generation}\n").as_bytes())
        .and_then(|()| temporary.sync_all());
    drop(temporary);
    if write_result.is_err() {
        unlink_profile_entry(&observation.directory, &temporary_name);
        return Err(error);
    }
    let link_result = unsafe {
        libc::linkat(
            observation.directory.as_raw_fd(),
            temporary_name.as_ptr(),
            observation.directory.as_raw_fd(),
            PROFILE_GENERATION_FILE_NAME.as_ptr(),
            0,
        )
    };
    let link_error = (link_result < 0).then(io::Error::last_os_error);
    unlink_profile_entry(&observation.directory, &temporary_name);
    if link_error
        .as_ref()
        .is_some_and(|link_error| link_error.raw_os_error() != Some(libc::EEXIST))
    {
        return Err(error);
    }
    observation.directory.sync_all().map_err(|_| error)?;
    Ok(())
}

#[cfg(windows)]
impl ProfileDirectoryObservation {
    /// Windows has no openat here. Check the name against the held folder
    /// on both sides, even on a missing marker. A swap and restoration
    /// entirely within a call cannot be seen by these checks.
    fn in_directory<T>(&self, operation: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
        let check = || {
            let held = Entry::of(&self.directory)?;
            let named =
                Entry::at(&self.canonical_path).map_err(|_| io::ErrorKind::PermissionDenied)?;
            if !owner_directory(&named) || !owner_directory(&held) || named.id() != held.id() {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            Ok(())
        };
        check()?;
        let result = operation(&self.canonical_path);
        check()?;
        result
    }
}

#[cfg(windows)]
fn open_profile_generation_file(folder: &Path, renew: bool) -> io::Result<File> {
    let name = PROFILE_GENERATION_FILE_NAME
        .to_str()
        .map_err(io::Error::other)?;
    let file = dure_private_files::open_without_following(
        &folder.join(name),
        OpenOptions::new().read(true).write(renew),
    )?;
    if !crate::private_record::private_file(&Entry::of(&file)?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

#[cfg(windows)]
fn publish_new(
    observation: &ProfileDirectoryObservation,
    expected_generation: &str,
    error: ProviderCredentialProfileErrorV1,
) -> Result<(), ProviderCredentialProfileErrorV1> {
    let name = PROFILE_GENERATION_FILE_NAME.to_str().map_err(|_| error)?;
    let temporary = format!("{name}.{}.tmp", random_hex::<12>(error)?);
    let mut file = observation
        .in_directory(|folder| dure_private_files::create_private_file(&folder.join(&temporary)))
        .map_err(|_| error)?;
    let written = writeln!(file, "{expected_generation}").and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() {
        let _ = observation.in_directory(|folder| fs::remove_file(folder.join(&temporary)));
        return Err(error);
    }
    match observation.in_directory(|folder| {
        crate::private_record::place_new(&folder.join(&temporary), &folder.join(name))
    }) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(error),
    }
    crate::private_record::sync_directory(&observation.canonical_path).map_err(|_| error)
}

pub(super) fn new_credential_generation(
    provider_id: &ProviderIdV1,
    reference_id: &str,
) -> Result<String, ProviderCredentialProfileErrorV1> {
    let nonce = random_hex::<32>(ProviderCredentialProfileErrorV1::Unavailable)?;
    let digest = Sha256::digest(
        format!(
            "provider-credential-profile/v2\0{}\0{reference_id}\0{nonce}",
            provider_id.as_str()
        )
        .as_bytes(),
    );
    Ok(format!("credential-v2-{digest:x}"))
}

fn owner_directory(entry: &Entry) -> bool {
    entry.metadata().is_dir() && !entry.is_link() && entry.owner_only()
}

#[cfg(unix)]
fn open_profile_generation_file(directory: &File) -> io::Result<File> {
    let descriptor = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            PROFILE_GENERATION_FILE_NAME.as_ptr(),
            libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_RDONLY,
        )
    };
    if descriptor < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(descriptor) })
    }
}

#[cfg(unix)]
fn unlink_profile_entry(directory: &File, name: &CStr) {
    unsafe {
        libc::unlinkat(directory.as_raw_fd(), name.as_ptr(), 0);
    }
}

fn random_hex<const N: usize>(
    error: ProviderCredentialProfileErrorV1,
) -> Result<String, ProviderCredentialProfileErrorV1> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|_| error)?;
    let mut encoded = String::with_capacity(N * 2);
    for byte in bytes {
        write!(&mut encoded, "{byte:02x}").map_err(|_| error)?;
    }
    Ok(encoded)
}
