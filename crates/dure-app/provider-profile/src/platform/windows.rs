use super::*;
use dure_private_files::FileId;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

pub(crate) fn multiple_accounts() -> String {
    typed_error(
        "credential_multiple_accounts_unsupported",
        "Several accounts aren't available on Windows yet.",
    )
}

pub fn prepare_provider_profile_launch(
    _provider: &str,
    _dure_home: &Path,
    _platform_home: &Path,
    _account_directory: &Path,
    _codex_notify_command: Option<&str>,
) -> Result<PreparedProviderProfileLaunch, String> {
    Err(multiple_accounts())
}

pub(super) fn prepare_links(
    _home: &Path,
    _account_directory: &Path,
    _policy: &OverlayPolicy,
    _fault: &mut FaultInjection,
) -> Result<LinkedProfile, String> {
    Err(multiple_accounts())
}

// Windows creates these directories private. A pre-existing one must
// already be private, since changing the read-only bit cannot secure it.
pub(super) fn restrict_mode(path: &Path, _mode: u32) -> io::Result<()> {
    dure_private_files::assert_owner_directory(path)
        .map_err(|error| io::Error::new(io::ErrorKind::PermissionDenied, error))
}

pub(super) fn open_lock(path: &Path) -> io::Result<File> {
    let file = match create_private_file(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            open_without_following(path, OpenOptions::new().read(true).write(true))?
        }
        result => result?,
    };
    let entry = Entry::of(&file)?;
    if !entry.metadata().is_file() || entry.is_link() || !entry.owner_only() || entry.links() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "lock file is not private",
        ));
    }
    Ok(file)
}

pub(super) fn trust_lock(folder: &Path) -> io::Result<File> {
    // Windows locks a range in a file. All edits in this folder use the
    // same private file, which stays in place across settings replacements.
    open_lock(&folder.join(".dure-trust.lock"))
}

pub(super) fn claude_lock_folder(path: &Path) -> io::Result<File> {
    // Keep the directory open for identity checks and to touch its mtime.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let file = OpenOptions::new()
        .access_mode(GENERIC_READ | FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let entry = Entry::of(&file)?;
    if entry.is_link() || !entry.metadata().is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(file)
}

// Windows can defer the final write time until the writer closes. Use
// that time for rollback, after verifying that the same private file remains.
pub(super) fn staged_entry(file: File, path: &Path) -> io::Result<Entry> {
    let staged = Entry::of(&file)?;
    drop(file);
    let entry = Entry::at(path)?;
    if entry.id() != staged.id() || entry.is_link() || !entry.owner_only() || entry.links() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "staged file changed",
        ));
    }
    Ok(entry)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FileGeneration {
    id: FileId,
    pub(super) length: u64,
    pub(super) link_count: u64,
    owner_only: bool,
    attributes: u32,
    modified: u64,
}

impl FileGeneration {
    pub(super) fn of(entry: &Entry) -> Self {
        let metadata = entry.metadata();
        Self {
            id: entry.id(),
            length: metadata.len(),
            link_count: entry.links(),
            owner_only: entry.owner_only(),
            attributes: metadata.file_attributes(),
            modified: metadata.last_write_time(),
        }
    }

    pub(super) fn owner_only(self) -> bool {
        self.owner_only
    }

    pub(super) fn private_copy(self) -> bool {
        self.owner_only
    }

    pub(super) fn identity(self) -> FileId {
        self.id
    }

    pub(super) fn payload(self) -> (u64, u32, bool, u64) {
        (self.length, self.attributes, self.owner_only, self.modified)
    }

    pub(super) fn order(self) -> (i64, i64) {
        // FILETIME counts 100 ns intervals since 1601.
        (
            (self.modified / 10_000_000) as i64 - 11_644_473_600,
            (self.modified % 10_000_000) as i64 * 100,
        )
    }
}

pub(super) fn require_private_login(
    invocation: &dure_app::ProviderAccountInvocationV1,
    account: &Path,
) -> Result<(), dure_app::ProviderAccountLoginRefusalV1> {
    use dure_app::ProviderAccountLoginRefusalV1::{Exposed, Unreadable, Untrusted};
    let folder = invocation.provider_folder(account);
    for directory in [account, &folder, &folder.join("antigravity-cli")] {
        match Entry::at(directory) {
            Ok(entry)
                if entry.metadata().is_dir() && !entry.is_link() && entry.is_this_accounts() => {}
            Ok(_) => return Err(Untrusted),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(Unreadable),
        }
    }
    for file in invocation.login_files(account).map_err(|_| Unreadable)? {
        let entry = Entry::at(&file).map_err(|_| Unreadable)?;
        if entry.is_link() || !entry.metadata().is_file() || !entry.is_this_accounts() {
            return Err(Untrusted);
        }
        if !entry.owner_only() {
            return Err(Exposed);
        }
    }
    Ok(())
}

pub(crate) type CacheStamp = FileGeneration;

pub(crate) fn cache_stamp(path: &Path) -> io::Result<CacheStamp> {
    Entry::at(path).map(|entry| FileGeneration::of(&entry))
}

// The ledger has two u64 fields. FileId is opaque and can hold a 128-bit
// file number in addition to its volume. Keep a 128-bit fingerprint of both.
// A changed representation invalidates old claims on the next inspection.
pub(crate) fn ledger_id(entry: &Entry) -> (u64, u64) {
    use sha2::{Digest, Sha256};
    use std::hash::{Hash, Hasher};

    #[derive(Default)]
    struct Fingerprint(Sha256);
    impl Hasher for Fingerprint {
        fn write(&mut self, bytes: &[u8]) {
            self.0.update(bytes);
        }

        fn finish(&self) -> u64 {
            word(&self.0.clone().finalize()[..8])
        }
    }
    fn word(bytes: &[u8]) -> u64 {
        bytes
            .iter()
            .fold(0, |value, &byte| (value << 8) | u64::from(byte))
    }
    let mut fingerprint = Fingerprint::default();
    entry.id().hash(&mut fingerprint);
    let digest = fingerprint.0.finalize();
    (word(&digest[..8]), word(&digest[8..16]))
}

/// Windows manages the path to the user's profile. Folders below that
/// boundary must themselves keep other users out. Outside a profile, check
/// all the way to the root and fail closed on an unverified ancestor.
pub(crate) fn profile_root() -> Option<PathBuf> {
    let profile = PathBuf::from(std::env::var_os("USERPROFILE")?);
    dunce::canonicalize(profile).ok()
}

pub(crate) fn safe_parent(folder: &Path, above: usize) -> io::Result<bool> {
    let entry = Entry::at(folder)?;
    Ok(!entry.is_link()
        && entry.metadata().is_dir()
        && (entry.owner_only()
            || (above > 0 && entry.is_the_systems() && profile_root().as_deref() == Some(folder))))
}

pub(crate) fn private_folders(path: &Path) -> io::Result<()> {
    let missing: Vec<_> = path
        .ancestors()
        .take_while(|folder| !folder.as_os_str().is_empty() && !folder.is_dir())
        .collect();
    for folder in missing.into_iter().rev() {
        match create_private_directory(folder) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && folder.is_dir() => {}
            result => result?,
        }
    }
    Ok(())
}

pub(crate) fn new_ledger(new: &Path) -> io::Result<File> {
    match create_private_file(new) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            // Never truncate an older file through a link.
            dure_private_files::assert_owner_regular_file(new)
                .map_err(|error| io::Error::new(io::ErrorKind::PermissionDenied, error))?;
            std::fs::remove_file(new)?;
            create_private_file(new)
        }
        result => result,
    }
}
