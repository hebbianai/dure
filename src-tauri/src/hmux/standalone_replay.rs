//! The launch an exact standalone generation replays when it is restarted.
//!
//! App shells are created request-bound: their own create journal is the only
//! replay authority and Hmux never saves a recipe under their name. Sessions
//! created elsewhere keep a verified recipe. Recovery and upgrade both read the
//! launch here, so neither refuses a shell the other could restart.

use super::recovery;
use hmux_client::recovery_journal::standalone_launch;
use hmux_client::{
    LocalSession, LocalSessionCatalog, StandaloneCreateRequest, StandaloneRecipeRequirement,
    StandaloneRecoveryCreateIdentity, StandaloneResurrectionRecipe,
    StandaloneResurrectionReplayPolicy,
};
use sha2::{Digest, Sha256};
use std::fs;

/// The exact launch that created `source` (its create journal, or the
/// recovery, upgrade or conversion that replaced its predecessor), else the
/// verified recipe saved under its name.
pub(super) fn replay_launch(
    catalog: &LocalSessionCatalog,
    source: &LocalSession,
) -> Result<Option<StandaloneCreateRequest>, String> {
    if let Some(create) = standalone_launch::read_for_session(catalog, source, decode_envelope)? {
        return Ok(Some(create));
    }
    let Some(name) = source.descriptor().session_name.as_deref() else {
        return Ok(None);
    };
    verified_resurrection_recipe(catalog.discovery_root(), name)
        .map(|recipe| {
            recipe
                .to_create_request()
                .map_err(|error| error.to_string())
        })
        .transpose()
}

/// Restarting replays a command the user ran, not only their shell.
pub(super) fn replays_explicit_command(create: &StandaloneCreateRequest) -> bool {
    create.resurrection_replay_policy()
        == StandaloneResurrectionReplayPolicy::ConfirmExplicitCommand
}

/// Bind a replayed launch to its replacement's exact identity. The recipe
/// requirement stays the source's: a request-bound launch must not start
/// reading or publishing a general recipe.
pub(super) fn bind_replacement(
    create: StandaloneCreateRequest,
    identity: StandaloneRecoveryCreateIdentity,
) -> Result<StandaloneCreateRequest, String> {
    let requirement = create
        .recovery_identity()
        .map_or(StandaloneRecipeRequirement::Existing, |source| {
            source.recipe_requirement()
        });
    create
        .without_recovery_identity()
        .with_recovery_identity(identity.with_recipe_requirement(requirement))
        .map_err(|error| error.to_string())
}

fn decode_envelope(
    action: &str,
    checkpoint: &recovery::RecoveryOperationCheckpoint,
) -> Result<Option<StandaloneCreateRequest>, String> {
    if let Some(create) = super::conversion::read_standalone_launch(action, checkpoint)? {
        return Ok(Some(create));
    }
    super::plain_shell_recovery::read_standalone_launch(action, checkpoint)
}

pub(super) fn verified_resurrection_recipe(
    discovery_root: &std::path::Path,
    session_name: &str,
) -> Option<StandaloneResurrectionRecipe> {
    const MAX_RECIPE_BYTES: u64 = 256 * 1024;

    let directory = discovery_root.join(".resurrection");
    let metadata = fs::symlink_metadata(&directory).ok()?;
    if !private_resurrection_metadata(&metadata, true) {
        return None;
    }
    let mut digest = Sha256::new();
    digest.update(session_name.as_bytes());
    let digest = format!("{:x}", digest.finalize());
    let path = directory.join(format!("recipe_{}.json", &digest[..32]));
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !private_resurrection_metadata(&metadata, false) || metadata.len() > MAX_RECIPE_BYTES {
        return None;
    }
    let recipe: StandaloneResurrectionRecipe =
        serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (recipe.validate().is_ok() && recipe.session_name() == session_name).then_some(recipe)
}

#[cfg(unix)]
fn private_resurrection_metadata(metadata: &fs::Metadata, directory: bool) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    !metadata.file_type().is_symlink()
        && if directory {
            metadata.is_dir()
        } else {
            metadata.is_file()
        }
        // SAFETY: geteuid takes no arguments and only reads process identity.
        && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.permissions().mode() & 0o077 == 0
}

#[cfg(not(unix))]
fn private_resurrection_metadata(_metadata: &fs::Metadata, _directory: bool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn resurrection_inputs_must_be_private_real_files() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("recipes");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let recipe = directory.join("recipe.json");
        fs::write(&recipe, b"{}").unwrap();
        fs::set_permissions(&recipe, fs::Permissions::from_mode(0o600)).unwrap();

        assert!(private_resurrection_metadata(
            &fs::symlink_metadata(&directory).unwrap(),
            true
        ));
        assert!(private_resurrection_metadata(
            &fs::symlink_metadata(&recipe).unwrap(),
            false
        ));

        fs::set_permissions(&recipe, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!private_resurrection_metadata(
            &fs::symlink_metadata(&recipe).unwrap(),
            false
        ));
    }

    #[cfg(unix)]
    #[test]
    fn exact_safe_shell_recipe_ignores_corrupt_unrelated_recipe_files() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join(".resurrection");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let recipe = StandaloneResurrectionRecipe::new(
            "safe-shell",
            temp.path(),
            vec!["/bin/sh".to_string()],
            24,
            80,
            1,
        )
        .unwrap()
        .with_resurrection_replay_policy(StandaloneResurrectionReplayPolicy::SafeInteractiveShell)
        .unwrap();
        let mut digest = Sha256::new();
        digest.update(recipe.session_name().as_bytes());
        let digest = format!("{:x}", digest.finalize());
        let recipe_path = directory.join(format!("recipe_{}.json", &digest[..32]));
        fs::write(&recipe_path, serde_json::to_vec(&recipe).unwrap()).unwrap();
        fs::set_permissions(&recipe_path, fs::Permissions::from_mode(0o600)).unwrap();
        let corrupt = directory.join("corrupt-unrelated.json");
        fs::write(&corrupt, b"{not-json").unwrap();
        fs::set_permissions(&corrupt, fs::Permissions::from_mode(0o600)).unwrap();

        let verified = verified_resurrection_recipe(temp.path(), "safe-shell").unwrap();

        assert_eq!(verified.command(), ["/bin/sh"]);
        assert!(!verified.requires_operator_confirmation());
    }
}
