use super::*;
use std::fs::DirBuilder;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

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

    pub(super) fn access(self) -> Access {
        self.mode & 0o7777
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

/// A sign-in is a real file of this account with one name. Its mode is set so
/// that nobody else reads it. No file is no sign-in.
pub(super) fn close_sign_in(credential: &Path, label: &str) -> Result<(), String> {
    let metadata = match std::fs::symlink_metadata(credential) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect credential file: {error}"),
            ));
        }
    };
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != 1
    {
        return Err(typed_error(
            "credential_file_untrusted",
            format!("{label} credential must be a real file owned by the current user"),
        ));
    }
    if metadata.permissions().mode() & 0o7777 != 0o600 {
        std::fs::set_permissions(credential, std::fs::Permissions::from_mode(0o600)).map_err(
            |error| {
                typed_error(
                    "credential_overlay_io",
                    format!("secure credential file: {error}"),
                )
            },
        )?;
    }
    Ok(())
}

/// Dure's own folder, made when it is missing.
pub(super) fn own_dure_root(path: &Path) -> Result<PathBuf, String> {
    create_or_require_owned_directory(path, "Dure root", 0o700)
}

/// The person's own folder of the provider, made when it is missing.
pub(super) fn own_provider_directory(path: &Path) -> Result<PathBuf, String> {
    create_or_require_owned_directory(path, "canonical provider state", 0o700)
}

/// A new folder that accounts share, in the provider's own folder.
pub(super) fn reserve_shared_directory(path: &Path) -> std::io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).inspect_err(|_| {
        let _ = std::fs::remove_dir(path);
    })
}

/// A new file that accounts share, in the provider's own folder.
pub(super) fn reserve_shared_file(path: &Path) -> std::io::Result<()> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .and_then(|()| file.sync_all())
        .inspect_err(|_| {
            let _ = std::fs::remove_file(path);
        })
}

/// Who may use an entry: its mode.
pub(super) type Access = u32;

/// Make a folder that was removed again, with the mode it had. One that stands
/// there by now stays as it is.
pub(super) fn make_directory_again(path: &Path, access: Access) -> std::io::Result<()> {
    // Set the old mode on the directory handle so the umask cannot narrow it.
    DirBuilder::new().mode(0o700).create(path)?;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?
        .set_permissions(std::fs::Permissions::from_mode(access))
}

/// A lock file that the provider itself also makes and takes.
pub(super) fn open_providers_lock(path: &Path) -> std::io::Result<File> {
    open_lock(path)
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
    DirBuilder::new().recursive(true).mode(0o700).create(path)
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
