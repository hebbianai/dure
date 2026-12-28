//! Where one exact conversation's transcript is, across the provider's
//! default state root and Dure's account profiles.
//!
//! A managed agent launched under a Dure account profile has that profile as
//! its provider state root (`CLAUDE_CONFIG_DIR` / `CODEX_HOME`), and the
//! process asking — the desktop, or `hmux mobile-gateway` on a server — is
//! not told which one. The conversation id is the provider's own, so the
//! exact conversation is looked for in the default root and in each of the
//! provider's profiles, and the most recently written copy is read. Which
//! profiles a caller trusts is its own input: the gateway lists them with
//! [`account_profile_directories`], the desktop with the trust boundary its
//! managed launches use.

use crate::{
    ProviderConversationTranscript, TranscriptRoots, find_antigravity_conversation,
    find_claude_conversation, find_pi_conversation, modified_at, newest_codex_rollout, safe_id,
    transcript_from_file, turn_parser,
};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The most entries of the account root one lookup looks through, and the
/// most profiles of one provider it searches, for every caller that lists
/// the profiles.
pub const MAX_ACCOUNT_ROOT_ENTRIES: usize = 256;
pub const MAX_ACCOUNT_PROFILES: usize = 32;

/// The provider's account profile directories inside `account_root`:
/// `<account_root>/<provider>-*`, each a real directory owned as `owned`
/// accepts, and a direct child of the canonical `account_root`.
pub fn account_profile_directories_in(
    account_root: &Path,
    provider: &str,
    owned: impl Fn(&fs::Metadata) -> bool,
) -> Vec<PathBuf> {
    let real_owned_directory = |path: &Path| {
        fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_dir() && owned(&metadata))
            .then(|| fs::canonicalize(path).ok())
            .flatten()
    };
    let Some(account_root) = real_owned_directory(account_root) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&account_root) else {
        return Vec::new();
    };
    let prefix = format!("{provider}-");
    entries
        .flatten()
        .take(MAX_ACCOUNT_ROOT_ENTRIES)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix))
        })
        .filter_map(|entry| real_owned_directory(&entry.path()))
        .filter(|profile| profile.parent() == Some(account_root.as_path()))
        .take(MAX_ACCOUNT_PROFILES)
        .collect()
}

/// The provider's account profile directories a managed launch would accept:
/// `<home>/.dure/accounts/<provider>-*`, each a real directory, as are the
/// account root and the Dure root above it. `owned` says whether a directory
/// belongs to the user asking; the caller supplies it because the effective
/// user id is not something std reports.
pub fn account_profile_directories(
    home: &Path,
    provider: &str,
    owned: impl Fn(&fs::Metadata) -> bool,
) -> Vec<PathBuf> {
    let dure_root = home.join(".dure");
    let dure_real = fs::symlink_metadata(&dure_root)
        .is_ok_and(|metadata| metadata.is_dir() && owned(&metadata))
        .then(|| fs::canonicalize(&dure_root).ok())
        .flatten();
    if dure_real.is_none() {
        return Vec::new();
    }
    account_profile_directories_in(&dure_root.join("accounts"), provider, owned)
}

/// Read one exact conversation from the most recently written copy across the
/// default roots and `profiles`.
pub fn read_newest(
    roots: &TranscriptRoots,
    profiles: &[PathBuf],
    provider: &str,
    conversation_id: &str,
) -> Result<ProviderConversationTranscript, String> {
    let parse = turn_parser(provider)
        .ok_or_else(|| "provider transcript export is unsupported".to_string())?;
    let path = newest_conversation_file(roots, profiles, provider, conversation_id)?;
    transcript_from_file(&path, provider, conversation_id, parse)
}

/// Why a conversation without a file has nothing to read.
pub const CONVERSATION_NOT_FOUND: &str = "provider conversation was not found";

/// The most recently written file of an exact conversation. A directory a
/// profile link resolves to that was already searched is not searched again.
/// Pi has no account profiles: its sessions are where it keeps them.
pub fn newest_conversation_file(
    roots: &TranscriptRoots,
    profiles: &[PathBuf],
    provider: &str,
    conversation_id: &str,
) -> Result<PathBuf, String> {
    let directories: Vec<PathBuf> = match provider {
        "claude" => std::iter::once(roots.claude_projects.clone())
            .chain(profiles.iter().map(|profile| profile.join("projects")))
            .collect(),
        "codex" => {
            let default_archive = roots
                .codex_sessions
                .parent()
                .map(|root| root.join("archived_sessions"));
            std::iter::once(roots.codex_sessions.clone())
                .chain(default_archive)
                .chain(profiles.iter().flat_map(|profile| {
                    [profile.join("sessions"), profile.join("archived_sessions")]
                }))
                .collect()
        }
        "pi" => vec![roots.pi_sessions.clone()],
        "antigravity" => std::iter::once(roots.antigravity_brain.clone())
            .chain(profiles.iter().map(|profile| {
                profile
                    .join(".gemini")
                    .join("antigravity-cli")
                    .join("brain")
            }))
            .collect(),
        _ => return Err("provider transcript export is unsupported".to_string()),
    };
    if !safe_id(conversation_id) {
        return Err("provider conversation id is invalid".to_string());
    }
    let mut searched = HashSet::new();
    let mut newest: Option<(std::time::Duration, PathBuf)> = None;
    for directory in directories {
        let Ok(canonical) = fs::canonicalize(&directory) else {
            continue;
        };
        if !searched.insert(canonical.clone()) {
            continue;
        }
        let found = match provider {
            "claude" => find_claude_conversation(&canonical, conversation_id)
                .map(|(_, path)| (modified_at(&path), path)),
            "pi" => find_pi_conversation(&canonical, conversation_id)
                .map(|path| (modified_at(&path), path)),
            "antigravity" => find_antigravity_conversation(&canonical, conversation_id)
                .map(|path| (modified_at(&path), path)),
            _ => newest_codex_rollout(&canonical, conversation_id, 0, &mut 0),
        };
        if let Some((modified, path)) = found
            && newest
                .as_ref()
                .is_none_or(|(current, _)| modified > *current)
        {
            newest = Some((modified, path));
        }
    }
    newest
        .map(|(_, path)| path)
        .ok_or_else(|| CONVERSATION_NOT_FOUND.to_string())
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
