//! Codex removes a login before asking the person to sign in. Use a private
//! home inside the prepared account if it keeps its login in a file. Keyring
//! entries depend on the home path, and auto reads the keyring before the
//! file, so every other store runs directly in the account: there, canceling
//! still loses the login, because Codex signs out first.

#[cfg(unix)]
use std::fs::Permissions;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use dure_private_files::{
    Entry, assert_owner_directory, create_private_directory, create_private_file,
};
use dure_provider_profile::sign_in::{CodexSignIn, codex_sign_in};
use hmux_client::ProviderStateEnvironment;
use tokio::process::Command;

use super::{SignInFailureV1, parse_target, valid_sign_in_id};
use crate::provider_login_observation::CODEX_CREDENTIAL_FILE;

const PREFIX: &str = ".dure-sign-in-";

pub(super) struct Stage {
    account: PathBuf,
    lock: AccountLock,
    path: PathBuf,
    folder: File,
}

fn settings(account: &Path) -> io::Result<CodexSignIn> {
    #[cfg(test)]
    let system = account.join("etc/codex");
    #[cfg(not(test))]
    let system = dure_provider_profile::sign_in::codex_system_directory();
    codex_sign_in(account, &system)
}

impl Stage {
    pub(super) fn prepare(
        environment: &ProviderStateEnvironment,
        id: &str,
        command: &mut Command,
    ) -> Result<Option<Self>, SignInFailureV1> {
        let unavailable = || SignInFailureV1::new("provider_sign_in_unavailable", None);
        let account = PathBuf::from(
            environment
                .values()
                .get("CODEX_HOME")
                .ok_or_else(unavailable)?,
        );
        let CodexSignIn::File(settings) = settings(&account).map_err(|_| unavailable())? else {
            return Ok(None);
        };
        let lock = lock_account(&account).map_err(|error| {
            let running = error.kind() == io::ErrorKind::WouldBlock
                || crate::private_record::lock_contended(&error);
            SignInFailureV1::new(
                "provider_sign_in_unavailable",
                running.then(|| "A sign-in for this account is already running.".into()),
            )
        })?;
        check_destination(&account).map_err(|_| {
            let login = Entry::at(&account.join(CODEX_CREDENTIAL_FILE)).ok();
            let message = match login.and_then(|login| login.way_out()) {
                Some(why) => format!("Dure can't replace the Codex login: {why}."),
                None => "The Codex login must be a regular file you own, with no links.".into(),
            };
            SignInFailureV1::new("provider_sign_in_unavailable", Some(message))
        })?;
        let path = account.join(format!("{PREFIX}{id}"));
        create_private_directory(&path).map_err(|_| unavailable())?;
        let folder = open_owned_directory(&path).map_err(|_| {
            // Nothing has run or written here yet.
            let _ = fs::remove_dir(&path);
            unavailable()
        })?;
        let stage = Self {
            account,
            lock,
            path,
            folder,
        };
        if let Some(bytes) = settings.config {
            create_private_file(&stage.path.join("config.toml"))
                .and_then(|mut file| file.write_all(&bytes))
                .map_err(|_| unavailable())?;
        }
        for input in settings.inputs {
            // Two names can be one file on a Mac. Codex itself says so if a
            // file it needs is missing.
            let _ = stage.link_input(&input);
        }
        command
            .env("CODEX_HOME", &stage.path)
            .env("CODEX_SQLITE_HOME", &stage.path);
        #[cfg(unix)]
        // SAFETY: umask is async-signal-safe and changes only the child.
        unsafe {
            command.pre_exec(|| {
                libc::umask(0o077);
                Ok(())
            });
        }
        Ok(Some(stage))
    }

    /// Link only files, resolving aliases first. An input directory could
    /// expose unrelated state or another name for the account's login.
    fn link_input(&self, relative: &Path) -> io::Result<()> {
        if relative.as_os_str().eq_ignore_ascii_case("config.toml")
            || relative
                .as_os_str()
                .eq_ignore_ascii_case(CODEX_CREDENTIAL_FILE)
        {
            return Ok(());
        }
        let Ok(source) = dunce::canonicalize(self.account.join(relative)) else {
            return Ok(());
        };
        if source
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(CODEX_CREDENTIAL_FILE))
            || !source.is_file()
        {
            return Ok(());
        }
        let target = self.path.join(relative);
        if let Some(parent) = target.parent() {
            dure_private_files::create_private_folders(parent)?;
        }
        #[cfg(unix)]
        return symlink(source, target);
        // A link needs a right most people don't have on Windows.
        #[cfg(windows)]
        io::copy(&mut File::open(source)?, &mut create_private_file(&target)?).map(drop)
    }

    /// A refresh already at the account path survives failure. On success
    /// the last writer to that path wins, just as for a direct sign-in.
    /// No fallible step after the rename may report a committed login as failed.
    pub(super) fn publish(&self) -> io::Result<()> {
        if !same_directory(&self.account, &self.lock.folder)
            || !same_directory(&self.path, &self.folder)
            || !Entry::of(&self.lock.folder)?.owner_only()
            || !Entry::of(&self.folder)?.owner_only()
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let source = self.path.join(CODEX_CREDENTIAL_FILE);
        // One an administrator's program wrote gets this account as its owner.
        #[cfg(windows)]
        Entry::kept_at(&source)?;
        // FlushFileBuffers needs write access on Windows.
        #[cfg(windows)]
        let file = dure_private_files::open_without_following(
            &source,
            OpenOptions::new().read(true).write(true),
        )?;
        #[cfg(unix)]
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&source)?;
        let entry = Entry::of(&file)?;
        if !owned_file(&entry) || entry.metadata().len() == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        #[cfg(unix)]
        file.set_permissions(Permissions::from_mode(0o600))?;
        file.sync_all()?;
        check_destination(&self.account)?;
        if !matches!(settings(&self.account)?, CodexSignIn::File(_)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        #[cfg(windows)]
        if !same_directory(&self.account, &self.lock.folder)
            || !same_directory(&self.path, &self.folder)
            || Entry::at(&source)?.id() != entry.id()
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        crate::private_record::replace(&source, &self.account.join(CODEX_CREDENTIAL_FILE))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if same_directory(&self.account, &self.lock.folder) {
            remove_stage(&self.path, &self.folder);
        }
    }
}

fn remove_stage(path: &Path, folder: &File) {
    if same_directory(path, folder) {
        // A crashed provider may have widened the home or made it read-only.
        #[cfg(unix)]
        let _ = folder.set_permissions(Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(path);
    }
}

fn owned_file(entry: &Entry) -> bool {
    entry.metadata().is_file()
        && !entry.is_link()
        && entry.links() == 1
        && entry.is_this_accounts()
        && (cfg!(unix) || entry.owner_only())
}

fn check_destination(account: &Path) -> io::Result<()> {
    match Entry::kept_at(&account.join(CODEX_CREDENTIAL_FILE)) {
        Ok(metadata) if owned_file(&metadata) => Ok(()),
        // A directory holds no file login and rename cannot replace it.
        Ok(entry) if entry.metadata().is_dir() && !entry.is_link() => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(io::ErrorKind::PermissionDenied.into()),
    }
}

fn open_owned_directory(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    let file = hmux_local_platform::private_storage::open_entry(path)?;
    #[cfg(unix)]
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let entry = Entry::of(&file)?;
    if !entry.metadata().is_dir()
        || entry.is_link()
        || !entry.is_this_accounts()
        || (cfg!(windows) && !entry.owner_only())
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

fn same_directory(path: &Path, file: &File) -> bool {
    Entry::at(path).is_ok_and(|current| {
        current.metadata().is_dir()
            && !current.is_link()
            && current.is_this_accounts()
            && (cfg!(unix) || current.owner_only())
            && Entry::of(file).is_ok_and(|opened| current.id() == opened.id())
    })
}

struct AccountLock {
    folder: File,
    #[cfg(windows)]
    _lock: File,
}

/// Lock before creating a stage so a second backend cannot collect it
/// between creation and spawn. The kernel releases the lock on a crash.
fn lock_account(path: &Path) -> io::Result<AccountLock> {
    let folder = open_owned_directory(path)?;
    if !Entry::of(&folder)?.owner_only() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(windows)]
    let lock = crate::private_record::open_private_lock(&path.join(".dure-sign-in.lock"))?;
    let account = AccountLock {
        folder,
        #[cfg(windows)]
        _lock: lock,
    };
    #[cfg(unix)]
    let held = &account.folder;
    #[cfg(windows)]
    let held = &account._lock;
    fs2::FileExt::try_lock_exclusive(held)?;
    #[cfg(windows)]
    if !same_directory(path, &account.folder) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(account)
}

pub(super) fn remove_abandoned(home: &Path) {
    let root = home.join("accounts");
    if assert_owner_directory(&root).is_err() {
        return;
    }
    let Ok(accounts) = fs::read_dir(root) else {
        return;
    };
    for account in accounts.flatten() {
        let name = account.file_name();
        let Some(name) = name.to_str() else { continue };
        if parse_target(1, "codex".into(), Some(name.into())).is_err() {
            continue;
        }
        let Ok(_lock) = lock_account(&account.path()) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(account.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(PREFIX))
                .is_some_and(valid_sign_in_id)
            {
                continue;
            }
            if let Ok(folder) = open_owned_directory(&entry.path()) {
                remove_stage(&entry.path(), &folder);
            }
        }
    }
}
