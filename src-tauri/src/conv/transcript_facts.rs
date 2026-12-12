//! What one Claude or Codex transcript says about its conversation. The local
//! and SSH listings read it through one stamp cache, so an unchanged
//! transcript is read and parsed once rather than on every listing.
//!
//! Only what the transcript says is kept. Where the conversation runs (its
//! working directory, repository and whether the directory still exists) and
//! how many subagents it has are read again by every scan, so a removed
//! worktree reads as unavailable while its transcript is unchanged.

use super::{
    claude_branch, claude_metadata, claude_session_settings, claude_turn, codex_branch,
    codex_interaction_kind, codex_is_subagent, codex_session_meta, codex_session_settings,
    codex_subagent_reference, codex_turn, last_claude_message_title, last_codex_message_title,
    recent_turns_from_bounded_windows, record, remote_prefix_with_size, remote_record,
    remote_suffix_with_size, Candidate, CodexSubagentReference, ConversationInteractionKind,
    ConversationTurnPreview, RemoteLocations, RemoteRecord, MAX_REMOTE_PREFIX_BYTES,
    MAX_REMOTE_SUFFIX_BYTES, MAX_SESSION_BYTES,
};
use crate::{
    conv::{claude_session_title::named_title, stamped_cache::StampedCache},
    usage_cache::FileStamp,
};
use dure_provider_profile::transcript::{
    bounded_prefix, bounded_suffix, bounded_windows, TranscriptWindows,
};
use serde_json::Value;
use ssh2::Sftp;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

/// What one transcript says about its conversation.
pub(super) struct TranscriptFacts {
    provider: &'static str,
    fallback_title: &'static str,
    id: String,
    cwd: String,
    title: Option<String>,
    logical_identity: Option<String>,
    interaction_kind: Option<ConversationInteractionKind>,
    branch: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    recent_turns: Vec<ConversationTurnPreview>,
}

/// One transcript file's part in a listing.
#[derive(Clone)]
pub(super) enum TranscriptOutcome {
    /// Not a conversation of its own: a sidechain, a header without an id or
    /// a working directory, or a subagent whose parent cannot be named.
    Skip,
    /// A Codex subagent's rollout, counted toward its parent.
    Subagent(CodexSubagentReference),
    Conversation(Arc<TranscriptFacts>),
}

impl TranscriptOutcome {
    /// A Claude transcript, whose file name is its conversation id.
    pub(super) fn claude(id: &str, windows: &TranscriptWindows) -> Self {
        let prefix = windows.prefix.as_str();
        let suffix = windows.suffix.as_deref();
        let (cwd, logical_identity, auxiliary) = claude_metadata(prefix);
        let Some(cwd) = cwd.filter(|_| !auxiliary) else {
            return Self::Skip;
        };
        let title = named_title(prefix, suffix, id)
            .or_else(|| suffix.and_then(last_claude_message_title))
            .or_else(|| last_claude_message_title(prefix));
        let (model, effort) = claude_session_settings(prefix, suffix);
        Self::Conversation(Arc::new(TranscriptFacts {
            provider: "claude",
            fallback_title: "Claude Code",
            id: id.to_string(),
            cwd,
            title,
            logical_identity,
            interaction_kind: None,
            branch: claude_branch(prefix),
            model,
            effort,
            recent_turns: recent_turns_from_bounded_windows(
                prefix,
                suffix,
                windows.whole,
                claude_turn,
            ),
        }))
    }

    /// A Codex rollout, whose header names its conversation.
    pub(super) fn codex(windows: &TranscriptWindows) -> Self {
        let prefix = windows.prefix.as_str();
        let suffix = windows.suffix.as_deref();
        let Some(metadata) = codex_session_meta(prefix) else {
            return Self::Skip;
        };
        if codex_is_subagent(&metadata) {
            return codex_subagent_reference(&metadata).map_or(Self::Skip, Self::Subagent);
        }
        let header = |pointer| metadata.pointer(pointer).and_then(Value::as_str);
        let (Some(id), Some(cwd)) = (header("/payload/id"), header("/payload/cwd")) else {
            return Self::Skip;
        };
        let title = suffix
            .and_then(last_codex_message_title)
            .or_else(|| last_codex_message_title(prefix));
        let (model, effort) = codex_session_settings(prefix, suffix);
        Self::Conversation(Arc::new(TranscriptFacts {
            provider: "codex",
            fallback_title: "Codex",
            id: id.to_string(),
            cwd: cwd.to_string(),
            title,
            logical_identity: Some(id.to_string()),
            interaction_kind: codex_interaction_kind(&metadata),
            branch: codex_branch(&metadata),
            model,
            effort,
            recent_turns: recent_turns_from_bounded_windows(
                prefix,
                suffix,
                windows.whole,
                codex_turn,
            ),
        }))
    }
}

impl TranscriptFacts {
    /// The conversation's record on this computer, placed where its working
    /// directory is now.
    pub(super) fn local_candidate(&self, mtime: u64) -> Option<Candidate> {
        record(
            self.provider,
            &self.id,
            &self.cwd,
            self.title.clone(),
            self.fallback_title,
            mtime,
            self.logical_identity.clone(),
        )
        .map(|candidate| self.fill(candidate))
    }

    /// The conversation's record on one SSH host, placed where its working
    /// directory is now.
    pub(super) fn remote_candidate(
        &self,
        locations: &mut RemoteLocations<'_>,
        host_id: &str,
        mtime: u64,
    ) -> Option<Candidate> {
        remote_record(
            locations,
            RemoteRecord {
                host_id,
                provider: self.provider,
                id: &self.id,
                cwd: &self.cwd,
                title: self.title.clone(),
                fallback_title: self.fallback_title,
                mtime,
                logical_identity: self.logical_identity.clone(),
            },
        )
        .map(|candidate| self.fill(candidate))
    }

    fn fill(&self, mut candidate: Candidate) -> Candidate {
        let record = &mut candidate.record;
        record.interaction_kind = self.interaction_kind;
        record.branch = self.branch.clone();
        record.model = self.model.clone();
        record.effort = self.effort.clone();
        record.recent_turns = self.recent_turns.clone();
        candidate
    }
}

/// A transcript on this computer (no host) or on one SSH host.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct TranscriptFile {
    host_id: Option<String>,
    path: PathBuf,
}

pub(super) type TranscriptCache = StampedCache<TranscriptFile, TranscriptOutcome>;

/// The cache every listing shares.
pub(super) fn transcript_cache() -> &'static TranscriptCache {
    static CACHE: OnceLock<TranscriptCache> = OnceLock::new();
    CACHE.get_or_init(TranscriptCache::default)
}

/// The Claude transcript at `path` on this computer, read when its stamp
/// moved. `None` when it cannot be read.
pub(super) fn local_claude(
    cache: &TranscriptCache,
    path: &Path,
    id: &str,
) -> Option<TranscriptOutcome> {
    local_claude_reading_suffix(cache, path, id, |path| {
        bounded_suffix(path, MAX_SESSION_BYTES)
    })
}

/// [`local_claude`] with its suffix read passed in, so a test can fail it.
fn local_claude_reading_suffix(
    cache: &TranscriptCache,
    path: &Path,
    id: &str,
    read_suffix: impl FnOnce(&Path) -> Option<String>,
) -> Option<TranscriptOutcome> {
    let stamp = FileStamp::of(path);
    cache.get_or_derive(local_file(path), stamp, || {
        let prefix = bounded_prefix(path, MAX_SESSION_BYTES)?;
        let whole = stamp.is_some_and(|stamp| stamp.size <= MAX_SESSION_BYTES);
        // A transcript past its prefix reads its latest title, turns and
        // settings from the suffix. Kept without one, it would show old ones
        // until it next changes, so a failed suffix read skips it this scan.
        let suffix = read_suffix(path);
        if !whole && suffix.is_none() {
            return None;
        }
        Some(TranscriptOutcome::claude(
            id,
            &TranscriptWindows {
                prefix,
                suffix,
                whole,
            },
        ))
    })
}

/// The Codex rollout at `path` on this computer, plain or compressed, read
/// when its stamp moved. `None` when it cannot be read.
pub(super) fn local_codex(cache: &TranscriptCache, path: &Path) -> Option<TranscriptOutcome> {
    cache.get_or_derive(local_file(path), FileStamp::of(path), || {
        bounded_windows(path, MAX_SESSION_BYTES).map(|windows| TranscriptOutcome::codex(&windows))
    })
}

/// A transcript an SSH host listed with `size` bytes and modified at `mtime`
/// (whole seconds), read over SFTP when either moved. `None` when it cannot
/// be read.
pub(super) fn remote(
    cache: &TranscriptCache,
    sftp: &Sftp,
    host_id: &str,
    path: &Path,
    (size, mtime): (u64, u64),
    outcome: impl FnOnce(&TranscriptWindows) -> TranscriptOutcome,
) -> Option<TranscriptOutcome> {
    let file = TranscriptFile {
        host_id: Some(host_id.to_string()),
        path: path.to_path_buf(),
    };
    let stamp = FileStamp {
        mtime: mtime.saturating_mul(1_000_000_000),
        size,
    };
    cache.get_or_derive(file, Some(stamp), || {
        let prefix = remote_prefix_with_size(sftp, path, size, MAX_REMOTE_PREFIX_BYTES)?;
        let whole = size <= MAX_REMOTE_PREFIX_BYTES;
        // A failed suffix read skips the file this scan rather than keep an
        // outcome without the latest title, turns and settings.
        let suffix = if whole {
            None
        } else {
            remote_suffix_with_size(sftp, path, size, MAX_REMOTE_SUFFIX_BYTES).ok()?
        };
        Some(outcome(&TranscriptWindows {
            prefix,
            suffix,
            whole,
        }))
    })
}

fn local_file(path: &Path) -> TranscriptFile {
    TranscriptFile {
        host_id: None,
        path: path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn claude_record(value: serde_json::Value) -> String {
        value.to_string() + "\n"
    }

    /// A Claude transcript of `fillers` long agent records between a first
    /// and a latest question.
    fn write_transcript(path: &Path, cwd: &Path, fillers: usize) {
        let mut content = claude_record(serde_json::json!({
            "type": "user", "uuid": "origin", "cwd": cwd,
            "message": {"content": "First question"}
        }));
        let filler = claude_record(serde_json::json!({
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": "x".repeat(1000)}]}
        }));
        content.push_str(&filler.repeat(fillers));
        content.push_str(&claude_record(serde_json::json!({
            "type": "user", "message": {"content": "Latest question"}
        })));
        fs::write(path, content).unwrap();
    }

    fn title(outcome: Option<TranscriptOutcome>) -> Option<String> {
        match outcome {
            Some(TranscriptOutcome::Conversation(facts)) => facts.title.clone(),
            _ => None,
        }
    }

    #[test]
    fn a_failed_suffix_read_is_not_kept_and_the_next_scan_reads_the_file_again() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("conversation-long.jsonl");
        // Past the prefix window: its latest question is only in the suffix.
        write_transcript(&path, temporary.path(), 1_200);
        assert!(fs::metadata(&path).unwrap().len() > MAX_SESSION_BYTES);
        let cache = TranscriptCache::default();
        let read = |path: &Path| bounded_suffix(path, MAX_SESSION_BYTES);

        let failed = local_claude_reading_suffix(&cache, &path, "conversation-long", |_| None);
        assert!(
            failed.is_none(),
            "a prefix-only outcome would show the first question"
        );

        let next = local_claude_reading_suffix(&cache, &path, "conversation-long", read);
        assert_eq!(title(next).as_deref(), Some("Latest question"));

        // That full read is kept: an unchanged stamp does not read again.
        let kept = local_claude_reading_suffix(&cache, &path, "conversation-long", |_| {
            panic!("an unchanged transcript is read again")
        });
        assert_eq!(title(kept).as_deref(), Some("Latest question"));
    }

    #[test]
    fn a_transcript_its_prefix_holds_whole_is_kept_without_its_suffix() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("conversation-short.jsonl");
        write_transcript(&path, temporary.path(), 3);
        let cache = TranscriptCache::default();

        let read = local_claude_reading_suffix(&cache, &path, "conversation-short", |_| None);
        assert_eq!(title(read).as_deref(), Some("Latest question"));
        let kept = local_claude_reading_suffix(&cache, &path, "conversation-short", |_| {
            panic!("an unchanged transcript is read again")
        });
        assert_eq!(title(kept).as_deref(), Some("Latest question"));
    }
}
