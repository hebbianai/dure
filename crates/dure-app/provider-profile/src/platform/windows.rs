use super::*;
use dure_private_files::FileId;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

/// Whether `provider` can have further accounts beside the person's own login.
pub(crate) fn multiple_accounts_of(provider: &str) -> Result<(), String> {
    if matches!(provider, "codex" | "claude") {
        return Ok(());
    }
    Err(typed_error(
        "credential_multiple_accounts_unsupported",
        "Only Codex and Claude can have several accounts on Windows yet.",
    ))
}

const CHANGED_BY_OTHERS: &str = "other accounts on this computer may change it";
const SOMEONE_ELSES: &str = "it belongs to another account of this computer";

/// Reading an account's sign-in to send it to a server.
pub(super) fn may_send_sign_in() -> Result<(), String> {
    Err(typed_error(
        "credential_transfer_unavailable",
        "Dure can't send an account's sign-in to a server from Windows yet",
    ))
}

/// Let nobody else open `path`, a folder or file of this account's own. One
/// that others may only read is closed, and one a program running as
/// administrator made changes hands. What another account may have changed is
/// refused: closed, it would pass for this account's own.
pub(super) fn restrict_mode(path: &Path, _mode: u32) -> io::Result<()> {
    let entry = Entry::closed_at(path)?;
    if entry.owner_only() {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        why_not_closed(&entry).unwrap_or(CHANGED_BY_OTHERS),
    ))
}

/// Why an entry can't be closed where taking others' access away won't help.
fn why_not_closed(entry: &Entry) -> Option<&'static str> {
    entry
        .way_out()
        .or_else(|| (!entry.is_this_accounts()).then_some(SOMEONE_ELSES))
}

/// Whether [`restrict_mode`] refused what other accounts may change.
pub(super) fn changed_by_others(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|reason| reason.to_string() == CHANGED_BY_OTHERS)
}

/// A sign-in is a real file of this account with one name, closed to others
/// where they could only read it. No file is no sign-in: the provider can keep
/// it in Windows' credential store.
pub(super) fn close_sign_in(credential: &Path, label: &str) -> Result<(), String> {
    let entry = match Entry::at(credential) {
        Ok(entry) => entry,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect credential file: {error}"),
            ));
        }
    };
    if !entry.metadata().is_file()
        || entry.is_link()
        || !entry.is_this_accounts()
        || entry.links() != 1
    {
        return Err(typed_error(
            "credential_file_untrusted",
            format!("{label} credential must be a real file owned by the current user"),
        ));
    }
    restrict_mode(credential, 0o600).map_err(|error| {
        not_secured(
            "credential_file_untrusted",
            &format!("{label} credential"),
            credential,
            &error,
        )
    })
}

/// Closes a folder of accounts, as each start on one of them does: what is read
/// in it can start programs in the person's other accounts.
pub(super) fn close_directory(path: &Path, label: &str) -> Result<(), String> {
    restrict_mode(path, 0o700)
        .map_err(|error| not_secured("credential_directory_untrusted", label, path, &error))
}

/// The settings in `folder`, which say what a provider starts and where it signs
/// in. Closing the folder leaves an entry that only such a file has, so one that
/// others may change is refused, and so is another account's: an owner can always
/// take the access back. Who may read them stays as it is.
pub(super) fn own_settings(folder: &Path) -> Result<(), String> {
    let files = kept_settings::CODEX_FILES
        .iter()
        .chain(kept_settings::CLAUDE_FILES)
        .map(|file| file.name);
    for name in files.chain([claude_shared_state::STATE_FILE]) {
        let what = || {
            let folder = folder.file_name().unwrap_or_default().to_string_lossy();
            format!("{name} in {folder}")
        };
        match Entry::at(&folder.join(name)) {
            Ok(entry) if !entry.is_this_accounts() => {
                return Err(typed_error(
                    "credential_overlay_source_untrusted",
                    format!("{}: {SOMEONE_ELSES}", what()),
                ));
            }
            Ok(entry) if entry.others_may_write() => return Err(changeable_by_others(&what())),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(typed_error(
                    "credential_overlay_io",
                    format!("inspect {name}: {error}"),
                ));
            }
        }
    }
    Ok(())
}

/// Whether others may change a settings file or the sign-in in `folder`, asked
/// before the folder is closed. A file moved in from another folder brings that
/// folder's access along. Closing ends it, and what others wrote would pass for
/// this account's own. A folder that others may change isn't closed at all, and
/// its own refusal names it.
pub(super) fn judge_before_closing(folder: &Path) -> Result<(), String> {
    if !Entry::at(folder)
        .is_ok_and(|entry| entry.is_this_accounts() && !entry.others_may_write_inside())
    {
        return Ok(());
    }
    own_settings(folder)?;
    for policy in [&CODEX_OVERLAY_POLICY, &CLAUDE_OVERLAY_POLICY] {
        let sign_in = folder.join(policy.credential_file_name);
        if Entry::at(&sign_in).is_ok_and(|entry| entry.others_may_write()) {
            let folder = folder.file_name().unwrap_or_default().to_string_lossy();
            return Err(changeable_by_others(&format!(
                "{} in {folder}",
                policy.credential_file_name
            )));
        }
    }
    Ok(())
}

/// Closes the folder of accounts, `account` in it and its sign-in, or says which
/// of them or of its settings other accounts may change, before a program is
/// started on them that isn't a launch.
pub(super) fn close_account(
    account_root: &Path,
    account: &Path,
    policy: &OverlayPolicy,
) -> Result<(), String> {
    judge_before_closing(account)?;
    for (label, path) in [
        ("account root", account_root),
        ("profile directory", account),
    ] {
        close_directory(path, label)?;
    }
    close_sign_in(
        &account.join(policy.credential_file_name),
        policy.credential_label,
    )
}

/// Dure's own folder, made when it is missing. Others may read the names in it,
/// and what lies in it is closed by itself.
pub(super) fn own_dure_root(path: &Path) -> Result<PathBuf, String> {
    changed_by_nobody_else(path, "Dure's own folder", create_private_directory)
}

/// The person's own folder of the provider, made when it is missing. Who may
/// read it stays as it is: a provider's sandbox can run commands as an account
/// of its own that reads there. Nobody else may change it, since accounts take
/// their settings from it.
pub(super) fn own_provider_directory(path: &Path) -> Result<PathBuf, String> {
    let directory = changed_by_nobody_else(path, "your user folder's", reserve_shared_directory)?;
    own_settings(&directory)?;
    Ok(directory)
}

/// The backend shows a refusal only without a path, so it says whose folder
/// this is and its name.
fn changed_by_nobody_else(
    path: &Path,
    whose: &str,
    make: fn(&Path) -> io::Result<()>,
) -> Result<PathBuf, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let label = &format!("{whose} {name}");
    match make(path) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
            return Err(typed_error(
                "credential_directory_create_failed",
                format!("{label}: {error}"),
            ));
        }
        _ => {}
    }
    let directory = require_owned_real_directory(path, label)?;
    match Entry::at(&directory) {
        Ok(entry) if entry.is_this_accounts() && !entry.others_may_write_inside() => Ok(directory),
        entry => {
            let why = entry.ok().and_then(|entry| why_not_closed(&entry));
            Err(match why {
                Some(why) => {
                    typed_error("credential_directory_untrusted", format!("{label}: {why}"))
                }
                None => changeable_by_others(label),
            })
        }
    }
}

/// A new folder that accounts share, in the provider's own folder. It takes
/// that folder's access list, as what the provider makes there does.
pub(super) fn reserve_shared_directory(path: &Path) -> io::Result<()> {
    std::fs::create_dir(path)
}

/// A new file that accounts share, by the same rule.
pub(super) fn reserve_shared_file(path: &Path) -> io::Result<()> {
    File::create_new(path)?.sync_all()
}

/// Who may use an entry: whether others may change it. Who may read it can
/// change while a start runs: closing a folder hands that down to what is in it.
pub(super) type Access = bool;

/// Make a folder that was removed again. One that stands there by now stays as
/// it is.
pub(super) fn make_directory_again(path: &Path, _access: Access) -> io::Result<()> {
    create_private_directory(path)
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

/// A lock file that the provider itself also makes and takes. It has the access
/// of the folder it is in, whoever makes it: only who may change that folder
/// can put another in its place.
pub(super) fn open_providers_lock(path: &Path) -> io::Result<File> {
    open_without_following(path, OpenOptions::new().read(true).write(true).create(true))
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
    others_may_write: bool,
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
            others_may_write: entry.others_may_write(),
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

    pub(super) fn access(self) -> Access {
        self.others_may_write
    }

    pub(super) fn others_may_change(self) -> bool {
        self.others_may_write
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
    let [folder, login] = invocation.login_directories(account);
    for directory in [account, &folder, &login] {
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

/// The ledger has two u64 fields, and a file's identity here needs three. They
/// hold a fingerprint of it.
pub(crate) fn ledger_id(entry: &Entry) -> (u64, u64) {
    use sha2::{Digest, Sha256};
    let id = entry.id();
    let mut hash = Sha256::new();
    hash.update(id.volume.to_be_bytes());
    hash.update(id.file.to_be_bytes());
    let digest = hash.finalize();
    let word = |at: usize| u64::from_be_bytes(std::array::from_fn(|byte| digest[at + byte]));
    (word(0), word(8))
}

/// Windows manages the path to the user's profile and owns the profile itself.
/// Nobody else may write to it or to the folders below it. Outside a profile, check
/// all the way to the root and fail closed on an unverified ancestor.
pub(crate) fn profile_root() -> Option<PathBuf> {
    let profile = PathBuf::from(std::env::var_os("USERPROFILE")?);
    dunce::canonicalize(profile).ok()
}

pub(crate) fn safe_parent(folder: &Path, _above: usize) -> io::Result<bool> {
    let entry = Entry::at(folder)?;
    Ok(!entry.is_link()
        && entry.metadata().is_dir()
        && !entry.others_may_write()
        && (entry.is_this_accounts()
            || (entry.is_the_systems() && profile_root().as_deref() == Some(folder))))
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

pub(crate) fn new_private_file(new: &Path) -> io::Result<File> {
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
