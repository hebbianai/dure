//! An account's folder with its links to the provider's shared state, held
//! while its settings are written.

use super::{
    FaultInjection, OverlayPolicy, OverlayTransaction, ProfileLock, lock_profile, not_secured,
    overlay_topology, platform, require_owned_real_directory, restrict_mode, typed_error,
};
use std::path::{Path, PathBuf};

// Drop the transaction before releasing the lock, including on a failed
// refresh. Rollback must finish before another launch can use the profile.
pub(super) struct LinkedProfile {
    pub(super) transaction: OverlayTransaction,
    _lock: ProfileLock,
    pub(super) account: PathBuf,
    pub(super) canonical: PathBuf,
}

/// Close the account's folder and its sign-in to other accounts, then link
/// the provider's shared state into it.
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
    #[cfg(windows)]
    platform::judge_before_closing(account_directory)?;
    restrict_mode(&account_root, 0o700).map_err(|error| {
        not_secured(
            "credential_overlay_io",
            "account root",
            &account_root,
            &error,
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
        not_secured(
            "credential_overlay_io",
            "profile directory",
            &account_directory,
            &error,
        )
    })?;
    platform::close_sign_in(
        &account_directory.join(policy.credential_file_name),
        policy.credential_label,
    )?;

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
