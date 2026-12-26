//! Where inside its checkout a terminal session goes on with a Claude
//! conversation (#2062). None is the checkout's root, which also stays the
//! Agent's recorded workspace. Claude finds a conversation by its ID from
//! either folder, so nothing here refuses a start.
use std::path::{Path, PathBuf};

use dure_app::{
    AgentRuntimeBindingAuthorityV1, AgentRuntimeTransitionIntentV1, AgentSpawnPreviewRequestV1,
    AgentSpawnWorktreePolicyV1,
};
use dure_provider_profile::transcript::{TranscriptRoots, claude_conversation_folder};
use hmux_client::recovery_journal::managed_create_ledger::managed_rehost_recipe;

use crate::{ServiceState, provider_credential_profile::provider_state_directory};

/// Where a new Agent goes on: in the subfolder that Claude's own record says
/// the conversation started in.
pub(crate) async fn for_start(
    state: &ServiceState,
    request: &AgentSpawnPreviewRequestV1,
    project: &Path,
) -> Option<String> {
    let provider = &request.provider_id;
    let conversation = request.provider_conversation_ref.as_option()?.to_owned();
    if provider.as_str() != "claude" {
        return None;
    }
    let root = match &request.worktree {
        AgentSpawnWorktreePolicyV1::ProjectRoot => project.to_path_buf(),
        AgentSpawnWorktreePolicyV1::ExistingCheckout { instance, .. } => {
            PathBuf::from(&instance.canonical_path)
        }
        _ => return None,
    };
    let account = state
        .credential_profiles
        .resolve(provider, &request.execution_profile)
        .await
        .ok()?;
    let home = provider_state_directory(provider, account.as_ref())?;
    let personal = provider_state_directory(provider, None);
    tokio::task::spawn_blocking(move || {
        let projects = conversations(&home, personal.as_deref());
        let started = claude_conversation_folder(&projects, &conversation)?;
        subfolder(&root, &started)?.to_str().map(str::to_owned)
    })
    .await
    .ok()?
}

/// Where an Agent's next session goes on: in the subfolder of `root` that
/// Hmux recorded for the launch of the session that ended. Claude's record
/// doesn't count here, as it doesn't follow an Agent to another project.
pub(crate) async fn for_restart(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
    root: &Path,
) -> Option<PathBuf> {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &intent.source_authority else {
        return None;
    };
    intent.provider_conversation_ref.as_option()?;
    if intent.source.provider_id.as_str() != "claude" {
        return None;
    }
    let discovery = state.hmux_identity.discovery_root.clone();
    let workspace = authority.runtime_workspace_id.clone();
    let session = authority.binding.session_id.clone();
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let ended = managed_rehost_recipe(&discovery, &workspace, &session).ok()??;
        subfolder(&root, ended.provider_cwd())
    })
    .await
    .ok()?
}

/// `folder`, when it is a folder below `root` in the same checkout. One that
/// is reached through a link now isn't the one that was recorded, and a `.git`
/// on the way up, or one that can't be ruled out, makes it another checkout.
fn subfolder(root: &Path, folder: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let same = folder.canonicalize().ok()? == folder && folder.is_dir();
    if !same || folder == root || !folder.starts_with(&root) {
        return None;
    }
    folder
        .ancestors()
        .take_while(|above| *above != root)
        .all(|above| {
            let git = above.join(".git").symlink_metadata();
            git.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        })
        .then(|| folder.to_path_buf())
}

/// Where Claude finds the conversations of the account at `home`. An account
/// shares the `personal` ones through a link that its first launch makes.
fn conversations(home: &Path, personal: Option<&Path>) -> PathBuf {
    let own = TranscriptRoots::in_state_directory(home).claude_projects;
    match personal {
        Some(personal) if own.symlink_metadata().is_err() => {
            TranscriptRoots::in_state_directory(personal).claude_projects
        }
        _ => own,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_that_never_started_has_the_shared_conversations() {
        let root = tempfile::tempdir().unwrap();
        let (account, personal) = (root.path().join("account"), root.path().join("personal"));
        std::fs::create_dir_all(&account).unwrap();
        let shared = personal.join("projects");
        assert_eq!(conversations(&account, Some(&personal)), shared);
        let own = account.join("projects");
        std::fs::create_dir(&own).unwrap();
        assert_eq!(conversations(&account, Some(&personal)), own);
    }
}
