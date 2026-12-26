//! The folder a new terminal session on an existing conversation starts in.
//! Claude resumes a conversation only in the folder it started in, which can
//! be a subfolder of the project's root or of one of its worktrees (#2062).
//! The Agent's recorded workspace stays that root. Its conversation's own
//! record, read again at each start, says where inside it the session runs.
use std::path::{Path, PathBuf};

use dure_app::{
    AgentExecutionProfileV1, AgentProviderConversationPlanV1, AgentSpawnWorktreePolicyV1,
    ProviderIdV1,
};
use dure_provider_profile::transcript::{
    ClaudeFolderRefusal, TranscriptRoots, claude_conversation_folder,
};

use crate::{ServiceState, provider_credential_profile, workspace_git};

/// Starts every refusal here; its sentence follows after `: `.
pub(crate) const REFUSED: &str = "agent_spawn_conversation_folder_unavailable";

/// The sentence of a refusal from [`for_start`].
pub(crate) fn refusal(error: &str) -> Option<&str> {
    error.strip_prefix(REFUSED)?.strip_prefix(": ")
}

/// Where a new terminal Agent goes on with its conversation: in `project`, or
/// in the worktree `worktree` names. None starts it at the root of its
/// checkout, as every start that names no conversation of Claude's does.
pub(crate) async fn for_start(
    state: &ServiceState,
    provider: &ProviderIdV1,
    profile: &AgentExecutionProfileV1,
    conversation: &AgentProviderConversationPlanV1,
    project: &Path,
    worktree: &AgentSpawnWorktreePolicyV1,
) -> Result<Option<PathBuf>, String> {
    let root = match worktree {
        AgentSpawnWorktreePolicyV1::ProjectRoot => project,
        AgentSpawnWorktreePolicyV1::ExistingCheckout { instance, .. } => {
            Path::new(&instance.canonical_path)
        }
        _ => return Ok(None),
    };
    let Some(conversation) = conversation
        .as_option()
        .filter(|_| provider.as_str() == "claude")
    else {
        return Ok(None);
    };
    let resolved = state
        .credential_profiles
        .resolve(provider, profile)
        .await
        .map_err(|error| error.code().to_string())?;
    let home = provider_credential_profile::provider_state_directory(provider, resolved.as_ref());
    inside(home, provider, conversation, root)
        .await
        .map(|folder| Some(folder).filter(|folder| folder != root))
        .map_err(|sentence| format!("{REFUSED}: {sentence}"))
}

/// Where an Agent that has its conversation already starts its next session:
/// the same folder, or `root` when the record names none in it.
pub(crate) async fn for_restart(
    home: Option<PathBuf>,
    provider: &ProviderIdV1,
    conversation: Option<&str>,
    root: PathBuf,
) -> PathBuf {
    match conversation.filter(|_| provider.as_str() == "claude") {
        Some(conversation) => inside(home, provider, conversation, &root)
            .await
            .unwrap_or(root),
        None => root,
    }
}

async fn inside(
    home: Option<PathBuf>,
    provider: &ProviderIdV1,
    conversation: &str,
    root: &Path,
) -> Result<PathBuf, String> {
    let (id, base) = (conversation.to_owned(), root.to_path_buf());
    let claude = provider.clone();
    let folder = tokio::task::spawn_blocking(move || {
        let personal = provider_credential_profile::provider_state_directory(&claude, None);
        let projects = conversations(&home?, personal.as_deref());
        Some(claude_conversation_folder(&projects, &id, &base))
    })
    .await
    .ok()
    .flatten()
    .unwrap_or(Err(ClaudeFolderRefusal::NotRecorded))
    .map_err(|refused| sentence(&refused, root))?;
    if folder == root {
        return Ok(folder);
    }
    // A worktree inside the project is a checkout of its own.
    match workspace_git::linked_worktree_of(root, &folder).await {
        Ok(None) => Ok(folder),
        Ok(Some(worktree)) => Err(format!(
            "This conversation started in another worktree of this project, so nothing was started; \
             add --worktree {} to resume it there.",
            shown(&worktree, 300)
        )),
        Err(code) => Err(format!(
            "Git could not list the worktrees of {} ({code}), so nothing was started; check that \
             git worktree list works there, then try again.",
            shown(root, 150)
        )),
    }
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

fn sentence(refused: &ClaudeFolderRefusal, root: &Path) -> String {
    match refused {
        ClaudeFolderRefusal::NotRecorded => {
            "Claude has no record of this conversation on this account, so nothing was started; \
             check the conversation ID, or choose the account that has it with --account."
                .into()
        }
        ClaudeFolderRefusal::Unknown => {
            "Claude's record of this conversation doesn't say which folder it started in, so \
             nothing was started; run claude --resume in that folder instead."
                .into()
        }
        ClaudeFolderRefusal::Missing(folder) => format!(
            "This conversation started in {}, which is no longer a folder, so nothing was started; \
             restore that folder, then try again.",
            shown(folder, 150)
        ),
        ClaudeFolderRefusal::Outside(folder) => format!(
            "This conversation started in {}, which is outside {}, so nothing was started; choose \
             the project or worktree that has that folder with --project or --worktree.",
            shown(folder, 150),
            shown(root, 150)
        ),
        ClaudeFolderRefusal::Moved(folder) => format!(
            "This conversation started in {}, which is now a link to another folder, so nothing was \
             started; put the original folder back, then try again.",
            shown(folder, 150)
        ),
    }
}

/// A folder as a refusal names it. Clients take a message of at most 512
/// characters without control characters, so a longer path keeps its end.
fn shown(path: &Path, most: usize) -> String {
    let path = path.to_string_lossy().replace(char::is_control, "\u{fffd}");
    match path.chars().count().checked_sub(most) {
        None | Some(0) => path,
        Some(over) => format!("…{}", path.chars().skip(over).collect::<String>()),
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
        assert_eq!(conversations(&account, None), own);
        std::fs::create_dir(&own).unwrap();
        assert_eq!(conversations(&account, Some(&personal)), own);
    }

    #[test]
    fn a_refusal_stays_within_what_clients_show() {
        let long = Path::new("/work").join("é\n".repeat(400)).join("app");
        for refused in [
            ClaudeFolderRefusal::NotRecorded,
            ClaudeFolderRefusal::Unknown,
            ClaudeFolderRefusal::Missing(long.clone()),
            ClaudeFolderRefusal::Outside(long.clone()),
            ClaudeFolderRefusal::Moved(long.clone()),
        ] {
            let said = sentence(&refused, &long);
            assert!(said.chars().count() <= 512, "{said}");
            assert!(!said.contains(char::is_control), "{said}");
        }
        assert!(shown(&long, 20).ends_with("/app"));
        assert_eq!(shown(Path::new("/work/app"), 9), "/work/app");
    }
}
