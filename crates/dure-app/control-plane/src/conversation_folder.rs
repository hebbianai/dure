//! Where inside its checkout a terminal session goes on with a Claude
//! conversation (#2062). None is the checkout's root, which also stays the
//! Agent's recorded workspace. Claude finds a conversation by its ID from
//! either folder. Only a fork requires a source record at preview.

use std::path::{Path, PathBuf};

use dure_app::{
    AgentInteractionProfileV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeTransitionIntentV1,
    AgentRuntimeTransitionRecordV1, AgentSpawnPreviewIntentV1, AgentSpawnWorktreePolicyV1,
};
use dure_git_checkout::same_checkout_subfolder;
use dure_provider_profile::transcript::{TranscriptRoots, claude_conversation_folder};
use hmux_client::recovery_journal::managed_create_ledger::managed_rehost_recipe;

use crate::{ServiceState, provider_credential_profile::provider_state_directory};

/// Claude can fork by exact UUID across projects. A transcript with no cwd,
/// an unreadable directory or an incomplete scan cannot prove absence.
fn missing_record(projects: &Path, source: &str) -> bool {
    let entries = match std::fs::read_dir(projects) {
        Ok(entries) => entries,
        Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
    };
    let name = format!("{source}.jsonl");
    for (index, entry) in entries.enumerate() {
        if index >= dure_provider_profile::transcript::MAX_TRANSCRIPT_DISCOVERY_ENTRIES {
            return false;
        }
        let Ok(entry) = entry else { return false };
        if entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        if !matches!(entry.path().join(&name).try_exists(), Ok(false)) {
            return false;
        }
    }
    true
}

pub(crate) async fn fork_source_missing(
    provider: &dure_app::ProviderIdV1,
    account: Option<&crate::provider_credential_profile::ResolvedProviderCredentialProfileV1>,
    source: &str,
) -> bool {
    let Some(home) = provider_state_directory(provider, account) else {
        return false;
    };
    let personal = provider_state_directory(provider, None);
    let source = source.to_owned();
    tokio::task::spawn_blocking(move || {
        let projects = TranscriptRoots::in_state_directory(&home).claude_projects;
        if !missing_record(&projects, &source) {
            return false;
        }
        let Some(personal) = personal else {
            return false;
        };
        let shared = TranscriptRoots::in_state_directory(&personal).claude_projects;
        shared == projects || missing_record(&shared, &source)
    })
    .await
    .unwrap_or(false)
}

/// Where a new Agent goes on: in the subfolder that Claude's own record says
/// the conversation started in, resolved once at preview and persisted beside
/// the plan so every retry launches in the exact same directory.
pub(crate) async fn for_start(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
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
        same_checkout_subfolder(&root, &started)?
            .to_str()
            .map(str::to_owned)
    })
    .await
    .ok()?
}

/// Whether `intent` continues a Claude terminal conversation in the same
/// project without moving to another provider or Chat.
fn keeps_claude_terminal(intent: &AgentRuntimeTransitionIntentV1) -> bool {
    intent.target_interaction_profile == AgentInteractionProfileV1::NativeCli
        && intent.target_provider_id.is_none()
        && intent.workspace_move.is_none()
        && intent.source.provider_id.as_str() == "claude"
        && intent.provider_conversation_ref.as_option().is_some()
}

/// Where an Agent's next session goes on: in the subfolder of `root` that
/// Hmux recorded for the launch of the session that ended. Resolved once at
/// transition admission so every retry sends the exact same create request.
/// Claude's record doesn't count here, as it doesn't follow an Agent to
/// another project.
pub(crate) async fn for_restart(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
    root: &Path,
) -> Option<String> {
    if !keeps_claude_terminal(intent) {
        return None;
    }
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &intent.source_authority else {
        return None;
    };
    let discovery = state.hmux_identity.discovery_root.clone();
    let workspace = authority.runtime_workspace_id.clone();
    let session = authority.binding.session_id.clone();
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let ended = managed_rehost_recipe(&discovery, &workspace, &session).ok()??;
        same_checkout_subfolder(&root, ended.provider_cwd())?
            .to_str()
            .map(str::to_owned)
    })
    .await
    .ok()?
}

/// Where a repair or superseding transition starts: the ended session's
/// subfolder when still valid, falling back to `current`'s recorded subfolder
/// (if Hmux no longer holds the ended session's ledger) only while it still
/// exists inside `root`.
pub(crate) async fn for_successor(
    state: &ServiceState,
    current: &AgentRuntimeTransitionRecordV1,
    successor: &AgentRuntimeTransitionIntentV1,
    root: &Path,
) -> Option<String> {
    if !keeps_claude_terminal(successor) {
        return None;
    }
    if let Some(folder) = for_restart(state, successor, root).await {
        return Some(folder);
    }
    let recorded = state
        .store
        .agent_runtime_transition_start_folder(&current.intent.operation_id)
        .await
        .ok()??;
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        same_checkout_subfolder(&root, Path::new(&recorded))?
            .to_str()
            .map(str::to_owned)
    })
    .await
    .ok()?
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
