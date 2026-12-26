//! A provider that clears a login on entry never runs on the live login.
//! The stage is inside the prepared account, outside the accounts listing.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use dure_app::ProviderAccountInvocationV1;
use dure_private_files::{
    assert_owner_directory, create_private_directory, create_private_file, owner_only,
};
use dure_provider_profile::sign_in::{codex_file_settings, publish_login_pair};
use tokio::process::Command;

use super::{SignInFailureV1, SignInLaunch, parse_target, valid_sign_in_id};
use crate::provider_login_observation::CODEX_CREDENTIAL_FILE;

const PREFIX: &str = ".dure-sign-in-";

pub(super) struct Stage {
    account: PathBuf,
    lock: File,
    path: PathBuf,
    folder: File,
    invocation: Option<&'static ProviderAccountInvocationV1>,
}

impl Stage {
    pub(super) fn prepare(
        launch: &SignInLaunch,
        id: &str,
        command: &mut Command,
    ) -> Result<Option<Self>, SignInFailureV1> {
        let unavailable = || SignInFailureV1::new("provider_sign_in_unavailable", None);
        let (account, invocation) = match &launch.account {
            Some(account) => (account.directory.clone(), Some(account.invocation)),
            None if launch.program.provider == "codex" => {
                let home = launch
                    .environment
                    .values()
                    .get("CODEX_HOME")
                    .ok_or_else(unavailable)?;
                (PathBuf::from(home), None)
            }
            // Claude keeps its identity beside the login and on macOS
            // addresses the Keychain by this exact account path.
            None if launch.program.provider == "claude" => return Ok(None),
            None => return Err(unavailable()),
        };
        let lock = lock_account(&account).map_err(|_| unavailable())?;
        let path = account.join(format!("{PREFIX}{id}"));
        create_private_directory(&path).map_err(|_| unavailable())?;
        let folder = open_private(&path).map_err(|_| {
            // Nothing has run or written here yet.
            let _ = fs::remove_dir(&path);
            unavailable()
        })?;
        let stage = Self {
            account,
            lock,
            path,
            folder,
            invocation,
        };
        if let Some(invocation) = invocation {
            command
                .args(invocation.arguments(&stage.path))
                .env(invocation.state_variable(), &stage.path)
                .envs(invocation.environment().iter().copied());
        } else {
            check_destination(&stage.account).map_err(|_| {
                SignInFailureV1::new(
                    "provider_sign_in_unavailable",
                    Some("The Codex login must be a regular file you own, with no links.".into()),
                )
            })?;
            let settings = codex_file_settings(&stage.account).map_err(|_| {
                SignInFailureV1::new(
                    "provider_sign_in_unavailable",
                    Some(super::CODEX_FILE_STORAGE_REQUIRED.into()),
                )
            })?;
            if let Some(bytes) = settings {
                create_private_file(&stage.path.join("config.toml"))
                    .and_then(|mut file| file.write_all(&bytes))
                    .map_err(|_| unavailable())?;
            }
            command
                .env("CODEX_HOME", &stage.path)
                .env("CODEX_SQLITE_HOME", &stage.path);
        }
        // SAFETY: umask is async-signal-safe and changes only the child.
        unsafe {
            command.pre_exec(|| {
                libc::umask(0o077);
                Ok(())
            });
        }
        Ok(Some(stage))
    }

    fn still_ours(&self) -> bool {
        same_directory(&self.account, &self.lock) && same_directory(&self.path, &self.folder)
    }

    /// Only after a successful exit. No fallible step after the rename
    /// may turn a committed login into a reported failure.
    pub(super) fn publish(&self) -> io::Result<()> {
        if !self.still_ours() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if let Some(invocation) = self.invocation {
            return publish_login_pair(invocation, &self.path, &self.account);
        }
        let source = self.path.join(CODEX_CREDENTIAL_FILE);
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&source)?;
        let metadata = file.metadata()?;
        if !owned_file(&metadata) || metadata.len() == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file.set_permissions(Permissions::from_mode(0o600))?;
        file.sync_all()?;
        codex_file_settings(&self.account)?;
        check_destination(&self.account)?;
        fs::rename(source, self.account.join(CODEX_CREDENTIAL_FILE))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if self.still_ours() {
            // The provider may have left its home read-only.
            let _ = self.folder.set_permissions(Permissions::from_mode(0o700));
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn owned_file(metadata: &fs::Metadata) -> bool {
    metadata.is_file() && metadata.nlink() == 1 && metadata.uid() == unsafe { libc::geteuid() }
}

fn check_destination(account: &Path) -> io::Result<()> {
    match fs::symlink_metadata(account.join(CODEX_CREDENTIAL_FILE)) {
        Ok(metadata) if owned_file(&metadata) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(io::ErrorKind::PermissionDenied.into()),
    }
}

fn open_private(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    if !owner_only(&file.metadata()?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

fn same_directory(path: &Path, file: &File) -> bool {
    fs::symlink_metadata(path).is_ok_and(|current| {
        current.is_dir()
            && owner_only(&current)
            && file
                .metadata()
                .is_ok_and(|opened| current.dev() == opened.dev() && current.ino() == opened.ino())
    })
}

/// Lock before creating a stage so a second backend cannot collect it
/// between creation and spawn. The kernel releases the lock on a crash.
fn lock_account(path: &Path) -> io::Result<File> {
    let file = open_private(path)?;
    // SAFETY: the descriptor remains open for the duration of the lock.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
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
        let Some((provider @ ("codex" | "antigravity"), _)) = name.split_once('-') else {
            continue;
        };
        if parse_target(1, provider.into(), Some(name.into())).is_err() {
            continue;
        }
        let Ok(_lock) = lock_account(&account.path()) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(account.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(PREFIX))
                .is_some_and(valid_sign_in_id)
                && assert_owner_directory(&entry.path()).is_ok()
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}
