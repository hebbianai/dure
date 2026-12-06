//! One exact provider transcript, wherever the agent's account keeps it.
//!
//! A managed agent launched under a Dure account profile has that profile as
//! its provider state root (`CLAUDE_CONFIG_DIR` / `CODEX_HOME`), and the
//! process reading it — the desktop, or the phone hub wherever it is hosted —
//! does not hold the map from a session's credential reference to a profile
//! directory: the account registry belongs to the renderer and the control
//! plane, and Hmux records only the reference. So the exact conversation,
//! whose id the provider issued, is looked for in the default state roots and
//! in each of the provider's profiles under Dure's account root, and the most
//! recently written match is read. Profiles pass the trust boundary managed
//! launches use (`resolve_account_profile_directory`), and a shared overlay
//! link that resolves to a directory already searched is not searched again.
//!
//! The roots are the caller's to give ([`TranscriptLocations`]). A host that
//! resolves them the way the providers themselves do, from this process's
//! environment, uses [`TranscriptLocations::from_environment`], the one place
//! here that reads it. [`follow`] watches a transcript while it is written.

pub mod follow;

use dure_provider_profile::background_work::{BackgroundWorkList, read_claude_background_work};
use dure_provider_profile::transcript::{
    ActivityPage, ProviderConversationActivity, ProviderConversationTranscript, ProviderStateRoots,
    activity_page_from_file, newest_conversation_file, transcript_from_file, turn_parser,
};
use std::fs;
use std::path::{Path, PathBuf};

/// The most entries of Dure's account root one read looks through, and the
/// most profiles of one provider it searches.
const MAX_ACCOUNT_ROOT_ENTRIES: usize = 256;
const MAX_ACCOUNT_PROFILES: usize = 32;

/// Where one user's agents keep their transcripts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranscriptLocations {
    /// The providers' own default roots.
    pub roots: ProviderStateRoots,
    /// The home whose Dure account profiles are searched as well. None
    /// searches the default roots alone.
    pub home: Option<PathBuf>,
}

impl TranscriptLocations {
    /// Where this process's user keeps the transcripts, with each provider's
    /// root resolved as the provider resolves it: `CLAUDE_CONFIG_DIR` or
    /// `~/.claude`, `CODEX_HOME` or `~/.codex`, and
    /// `PI_CODING_AGENT_SESSION_DIR`, or `PI_CODING_AGENT_DIR` (or
    /// `~/.pi/agent`) with `sessions`. An empty variable is no variable, as for
    /// the providers. Without `HOME`, no account profile is searched.
    #[must_use]
    pub fn from_environment() -> Self {
        let variable = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let home = variable("HOME").map(PathBuf::from);
        let base = home.clone().unwrap_or_default();
        let pi_sessions = variable("PI_CODING_AGENT_SESSION_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                variable("PI_CODING_AGENT_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| base.join(".pi/agent"))
                    .join("sessions")
            });
        Self {
            roots: ProviderStateRoots {
                pi_sessions: Some(pi_sessions),
                ..ProviderStateRoots::resolve(
                    &base,
                    variable("CLAUDE_CONFIG_DIR"),
                    variable("CODEX_HOME"),
                )
            },
            home,
        }
    }

    /// The provider's account profile directories that managed launches
    /// would accept: `<home>/.dure/accounts/<provider>-*`, owned real
    /// directories.
    #[must_use]
    pub fn account_profiles(&self, provider: &str) -> Vec<PathBuf> {
        self.home
            .as_deref()
            .map(|home| account_profile_directories(home, provider))
            .unwrap_or_default()
    }

    /// The file a conversation is read from now: its most recently written
    /// copy.
    pub fn file(&self, provider: &str, conversation_id: &str) -> Result<PathBuf, String> {
        newest_conversation_file(
            &self.roots,
            &self.account_profiles(provider),
            provider,
            conversation_id,
        )
    }

    /// The conversation's messages.
    pub fn transcript(
        &self,
        provider: &str,
        conversation_id: &str,
    ) -> Result<ProviderConversationTranscript, String> {
        let parse = turn_parser(provider)
            .ok_or_else(|| "provider transcript export is unsupported".to_string())?;
        let path = self.file(provider, conversation_id)?;
        transcript_from_file(&path, provider, conversation_id, parse)
    }

    /// One page of the conversation's messages with the tool calls between
    /// them. What was appended since a newer cursor is read from the file a
    /// follow of the conversation already found ([`follow::followed_path`]),
    /// rather than looked for again.
    pub fn activity(
        &self,
        provider: &str,
        conversation_id: &str,
        page: ActivityPage,
    ) -> Result<ProviderConversationActivity, String> {
        let followed = matches!(page, ActivityPage::After(_))
            .then(|| {
                follow::followed_path(follow::FollowedConversation {
                    provider: provider.into(),
                    conversation_id: conversation_id.into(),
                })
            })
            .flatten();
        let path = match followed {
            Some(path) => path,
            None => self.file(provider, conversation_id)?,
        };
        activity_page_from_file(&path, provider, conversation_id, page)
    }

    /// The running background work recorded for one exact conversation, read
    /// from wherever its transcript is. Only Claude Code records it; a
    /// conversation that cannot be found has none.
    #[must_use]
    pub fn background_work(
        &self,
        provider: &str,
        conversation_id: &str,
        since_unix_ms: Option<u64>,
    ) -> BackgroundWorkList {
        if provider != "claude" {
            return BackgroundWorkList::default();
        }
        self.file(provider, conversation_id)
            .map(|path| read_claude_background_work(&path, since_unix_ms))
            .unwrap_or_default()
    }
}

/// The provider's account profile directories under `home` that managed
/// launches would accept.
fn account_profile_directories(home: &Path, provider: &str) -> Vec<PathBuf> {
    let Some(home_text) = home.to_str() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(home.join(".dure").join("accounts")) else {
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
        .filter_map(|entry| {
            let path = entry.path();
            dure_provider_profile::resolve_account_profile_directory(
                provider,
                home_text,
                "provider-transcript",
                path.to_str()?,
            )
            .ok()
        })
        .take(MAX_ACCOUNT_PROFILES)
        .collect()
}

#[cfg(test)]
mod tests;
