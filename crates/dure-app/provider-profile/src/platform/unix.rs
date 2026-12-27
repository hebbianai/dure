use super::*;
use std::os::unix::fs::OpenOptionsExt;

/// Give `path` the mode `mode` unless it has it. Setting the mode a file
/// already has still changes its attributes, and a running provider that
/// watches its home takes that for a change: Codex reports its skills changed
/// and redraws an idle screen, so a move or a switch no longer finds the Agent
/// as it was previewed (#2662).
pub(super) fn restrict_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    if std::fs::metadata(path)?.permissions().mode() & 0o7777 == mode {
        return Ok(());
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Converge one authorized profile and return the exact environment for exec.
pub fn prepare_provider_profile_launch(
    provider: &str,
    dure_home: &Path,
    platform_home: &Path,
    account_directory: &Path,
    codex_notify_command: Option<&str>,
) -> Result<PreparedProviderProfileLaunch, String> {
    let dure_home = require_owned_real_directory(dure_home, "Dure root")?;
    let account_root = require_owned_real_directory(&dure_home.join("accounts"), "account root")?;
    let before = require_owned_real_directory(account_directory, "profile directory")?;
    let expected_prefix = format!("{provider}-");
    if before.parent() != Some(account_root.as_path())
        || !before
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(&expected_prefix))
    {
        return Err(typed_error(
            "credential_directory_untrusted",
            "profile is outside the provider account root",
        ));
    }
    let before_metadata = std::fs::symlink_metadata(&before).map_err(|error| {
        typed_error(
            "credential_directory_untrusted",
            format!("inspect profile directory: {error}"),
        )
    })?;
    let unrefreshed =
        prepare_provider_profile_directory(provider, platform_home, &before, codex_notify_command)?;
    let after = require_owned_real_directory(account_directory, "profile directory")?;
    let after_metadata = std::fs::symlink_metadata(&after).map_err(|error| {
        typed_error(
            "credential_directory_untrusted",
            format!("inspect profile directory: {error}"),
        )
    })?;
    if before != after
        || before_metadata.dev() != after_metadata.dev()
        || before_metadata.ino() != after_metadata.ino()
    {
        return Err(typed_error(
            "credential_directory_untrusted",
            "profile changed while it was prepared",
        ));
    }
    let home = platform_home
        .to_str()
        .ok_or_else(|| typed_error("credential_directory_untrusted", "home is not UTF-8"))?;
    let environment = provider_state_environment(provider, home, after.clone())?;
    Ok(PreparedProviderProfileLaunch {
        directory: after,
        directory_device: after_metadata.dev(),
        directory_inode: after_metadata.ino(),
        environment,
        unrefreshed,
    })
}

pub(super) fn staged_entry(file: File, _path: &Path) -> std::io::Result<Entry> {
    Entry::of(&file)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FileGeneration {
    device: u64,
    inode: u64,
    pub(super) length: u64,
    pub(super) mode: u32,
    pub(super) link_count: u64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    changed_seconds: i64,
    changed_nanoseconds: i64,
}

impl FileGeneration {
    pub(super) fn of(entry: &Entry) -> Self {
        Self::from(entry.metadata())
    }

    pub(super) fn owner_only(self) -> bool {
        self.mode & 0o077 == 0
    }

    pub(super) fn private_copy(self) -> bool {
        self.mode & 0o7777 == 0o600
    }

    pub(super) fn from(metadata: &std::fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            length: metadata.len(),
            mode: metadata.mode(),
            link_count: metadata.nlink(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        }
    }

    pub(super) fn identity(self) -> (u64, u64) {
        (self.device, self.inode)
    }

    pub(super) fn payload(self) -> (u64, u32, i64, i64) {
        (
            self.length,
            self.mode,
            self.modified_seconds,
            self.modified_nanoseconds,
        )
    }

    pub(super) fn order(self) -> (i64, i64) {
        (self.modified_seconds, self.modified_nanoseconds)
    }
}

pub(super) fn open_lock(lock_path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(lock_path)
}

pub(super) fn prepare_links(
    home: &Path,
    account_directory: &Path,
    policy: &OverlayPolicy,
    fault: &mut FaultInjection,
) -> Result<LinkedProfile, String> {
    let account_root = require_owned_real_directory(
        account_directory.parent().ok_or_else(|| {
            typed_error(
                "credential_directory_untrusted",
                "profile has no account root",
            )
        })?,
        "account root",
    )?;
    restrict_mode(&account_root, 0o700).map_err(|error| {
        typed_error(
            "credential_overlay_io",
            format!("secure account root: {error}"),
        )
    })?;
    let account_directory = require_owned_real_directory(account_directory, "profile directory")?;
    let profile_name = account_directory
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            typed_error(
                "credential_directory_untrusted",
                "profile name is not valid UTF-8",
            )
        })?;
    let lock = lock_profile(&account_root, profile_name)?;

    let entries = overlay_topology::SharedEntries::inspect(home, &account_directory, policy)?;
    restrict_mode(&account_directory, 0o700).map_err(|error| {
        typed_error(
            "credential_overlay_io",
            format!("secure profile directory: {error}"),
        )
    })?;
    let credential = account_directory.join(policy.credential_file_name);
    match std::fs::symlink_metadata(&credential) {
        Ok(metadata) => {
            if !metadata.is_file()
                || metadata.file_type().is_symlink()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.nlink() != 1
            {
                return Err(typed_error(
                    "credential_file_untrusted",
                    format!(
                        "{} credential must be a real file owned by the current user",
                        policy.credential_label
                    ),
                ));
            }
            if metadata.permissions().mode() & 0o7777 != 0o600 {
                std::fs::set_permissions(&credential, std::fs::Permissions::from_mode(0o600))
                    .map_err(|error| {
                        typed_error(
                            "credential_overlay_io",
                            format!("secure credential file: {error}"),
                        )
                    })?;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect credential file: {error}"),
            ));
        }
    }

    let mut transaction = OverlayTransaction::default();
    let canonical = overlay_topology::publish_shared_links(
        home,
        &account_directory,
        policy,
        entries,
        &mut transaction,
        fault,
    )?;
    Ok(LinkedProfile {
        transaction,
        _lock: lock,
        account: account_directory,
        canonical,
    })
}

pub(super) fn trust_lock(folder: &Path) -> std::io::Result<File> {
    File::open(folder)
}

pub(super) fn claude_lock_folder(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}

pub(super) fn require_private_login(
    invocation: &dure_app::ProviderAccountInvocationV1,
    account: &Path,
) -> Result<(), dure_app::ProviderAccountLoginRefusalV1> {
    invocation.require_private_login(account)
}

pub(crate) type CacheStamp = Vec<crate::conversation_files::Stamp>;
pub(crate) use crate::conversation_files::stamps as cache_stamp;

pub(crate) fn ledger_id(entry: &Entry) -> (u64, u64) {
    (entry.metadata().dev(), entry.metadata().ino())
}

pub(crate) fn safe_parent(folder: &Path, above: usize) -> std::io::Result<bool> {
    let user = unsafe { libc::geteuid() };
    let metadata = std::fs::symlink_metadata(folder)?;
    let (owner, mode) = (metadata.uid(), metadata.mode());
    let (open, sticky) = (mode & 0o022 != 0, mode & 0o1000 != 0);
    let safe = if above == 0 {
        owner == user && !open && !sticky
    } else {
        (owner == user || owner == 0) && (!open || sticky)
    };

    Ok(safe)
}

pub(crate) fn private_folders(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

pub(crate) fn new_private_file(new: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(new)
}
