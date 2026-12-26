//! The prepared settings a sign-in needs, and publication of a multi-file login.
//! No operation here reads the contents of a login.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::Path;

use dure_app::ProviderAccountInvocationV1;

use super::conversation_files::{exchange, rename_noreplace, stamps};
use super::{create_or_require_owned_directory, lock_profile, read_settings_file};

/// Codex keys a keyring entry by its home. Even "auto" can choose that
/// store, where a new home would sign in to an unrelated entry.
pub fn codex_file_settings(account: &Path) -> io::Result<Option<Vec<u8>>> {
    let Some((bytes, _)) =
        read_settings_file(&account.join("config.toml")).map_err(|_| io::ErrorKind::InvalidData)?
    else {
        return Ok(None);
    };
    let settings: toml::Table = toml::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    if settings
        .get("cli_auth_credentials_store")
        .is_some_and(|mode| mode.as_str() != Some("file"))
    {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(Some(bytes))
}

/// Exchange the folder in one operation. A disk without atomic exchange
/// cannot replace a pair safely. Never fall back to two live renames.
pub fn publish_login_pair(
    invocation: &ProviderAccountInvocationV1,
    staged: &Path,
    account: &Path,
) -> io::Result<()> {
    let refused = io::ErrorKind::PermissionDenied;
    invocation.secure_login(staged).map_err(|_| refused)?;
    if !invocation.holds_login(staged)? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Take only login files from the CLI, never the settings or empty
    // conversation folders it might have created alongside them.
    let ready = staged.join("ready");
    fs::DirBuilder::new().mode(0o700).create(&ready)?;
    for file in invocation.login_files(staged)? {
        if fs::symlink_metadata(&file)?.len() == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        fs::rename(&file, ready.join(file.file_name().ok_or(refused)?))?;
    }

    let root = account.parent().ok_or(refused)?;
    let name = account
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(refused)?;
    let _lock = lock_profile(root, name).map_err(|_| refused)?;
    invocation
        .require_private_login(account)
        .map_err(|_| refused)?;
    create_or_require_owned_directory(&invocation.provider_folder(account), "provider", 0o700)
        .map_err(|_| refused)?;
    let live = invocation.login_directory(account);
    match fs::symlink_metadata(&live) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return rename_noreplace(&ready, &live);
        }
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.is_dir() => return Err(refused.into()),
        Ok(_) => {}
    }
    let before = stamps(&live)?;
    let old = invocation.login_files(account)?;
    link_other_entries(&live, &ready, &old)?;
    if stamps(&live)? != before {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    exchange(&ready, &live)
}

/// Preserve open files by inode, and conversation links as links. Never
/// traverse a shared folder or copy an old login into the replacement.
fn link_other_entries(from: &Path, to: &Path, skip: &[std::path::PathBuf]) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        if skip.contains(&entry.path()) {
            continue;
        }
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            symlink(fs::read_link(entry.path())?, target)?;
        } else if kind.is_dir() {
            fs::DirBuilder::new().mode(0o700).create(&target)?;
            link_other_entries(&entry.path(), &target, &[])?;
        } else {
            fs::hard_link(entry.path(), target)?;
        }
    }
    Ok(())
}
