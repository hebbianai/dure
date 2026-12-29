//! Metadata-only measurement and persisted snapshot cache of provider
//! conversation storage (#4898).
//!
//! Only directory entries, file sizes (allocated blocks on Unix, length on
//! Windows) and modification times are read — never conversation contents.
//! Walks run at background CPU/IO priority (`dure_git_checkout::in_background`)
//! under `storage_api::InspectionWalk`, stop promptly when canceled or past
//! their time limit, and never follow symbolic links inside provider roots.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, Metadata, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dure_private_files::open_without_following;
use dure_provider_transcript::person_home::VARIABLE as PERSON_HOME_VARIABLE;
use dure_provider_transcript::{
    TranscriptRoots, account_profile_directories_in, gemini_config_dir, transcript_plain_name,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::conversation_sharing::conversation_is_open;

/// Conversations of ended agents older than this are counted as old (#4898).
pub const OLD_CONVERSATION_CUTOFF_DAYS: u64 = 14;
const OLD_CONVERSATION_CUTOFF_SECS: u64 = OLD_CONVERSATION_CUTOFF_DAYS * 24 * 60 * 60;
const CLAUDE_DEFAULT_CLEANUP_DAYS: u64 = 30;
const GEMINI_DEFAULT_MAX_AGE: &str = "30d";
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
const MAX_PROJECT_MARKER_BYTES: u64 = 4096;
const STOP_CHECK_INTERVAL: usize = 256;
const MAX_SUBDIR_DEPTH: usize = 16;
const MAX_REMOVAL_ERRORS: usize = 5;

/// Providers whose old conversations can be attributed and protected from
/// filesystem metadata and Dure's durable records alone.
///
/// Gemini CLI's chat filenames do not carry its full `sessionId` (which lives
/// inside the JSON file), so Gemini is measured for total size only and never
/// counted as removable old or deleted (#4898).
pub fn is_removable_conversation_provider(provider: &str) -> bool {
    matches!(provider, "claude" | "codex" | "antigravity" | "pi")
}

/// Computes the 14-day Unix-seconds cutoff anchored at `now_ms`.
pub fn old_conversation_cutoff_secs(now_ms: i64) -> u64 {
    let now_secs = u64::try_from(now_ms.max(0)).unwrap_or(0) / 1000;
    now_secs.saturating_sub(OLD_CONVERSATION_CUTOFF_SECS)
}

/// Whether an agent stop timestamp (`ended_at_ms`) falls inside the 14-day
/// keep window anchored at `cutoff_secs`.
pub fn ended_within_cutoff(ended_at_ms: i64, cutoff_secs: u64) -> bool {
    let ended_secs = u64::try_from(ended_at_ms.max(0)).unwrap_or(0) / 1000;
    ended_secs >= cutoff_secs
}

/// Live protection state checked right before deleting each conversation bundle.
#[derive(Clone, Debug, Default)]
pub struct RemovalProtection {
    /// Specific `(provider, conversation_id)` pairs protected by durable SQLite
    /// state, live Hmux sessions, or Claude Code live session records.
    pub conversations: BTreeSet<(String, String)>,
    /// Providers with a healthy live Hmux session that has not yet reported a
    /// conversation ID: genuinely in use, so no conversation of these providers
    /// may be removed.
    pub active_providers: BTreeSet<String>,
    /// Providers with an uninspected live Hmux session or unreadable session
    /// registry: Dure could not verify them, so they fail closed without
    /// claiming the files are in use.
    pub uninspected_providers: BTreeSet<String>,
    /// An uninspected live Hmux shell/unknown session did not answer: protect
    /// every provider and report that terminals could not be checked.
    pub protect_all: bool,
}

impl RemovalProtection {
    pub fn is_unverified(&self, provider: &str) -> bool {
        self.protect_all || self.uninspected_providers.contains(provider)
    }

    pub fn is_in_use(&self, provider: &str, id: &str) -> bool {
        self.active_providers.contains(provider)
            || self
                .conversations
                .contains(&(provider.to_owned(), id.to_owned()))
    }

    pub fn is_protected(&self, provider: &str, id: &str) -> bool {
        self.is_unverified(provider) || self.is_in_use(provider, id)
    }

    pub fn merge(&mut self, other: Self) {
        self.conversations.extend(other.conversations);
        self.active_providers.extend(other.active_providers);
        self.uninspected_providers
            .extend(other.uninspected_providers);
        self.protect_all |= other.protect_all;
    }
}

/// One filesystem entry belonging to a removable conversation bundle.
#[derive(Clone, Debug)]
pub enum BundleArtifact {
    File {
        path: PathBuf,
        allowed_root: PathBuf,
    },
    Dir {
        path: PathBuf,
        allowed_root: PathBuf,
    },
}

/// One old, unprotected conversation bundle attributed to a registered project.
#[derive(Clone, Debug)]
pub struct RemovableConversationBundle {
    pub provider: &'static str,
    pub conversation_id: String,
    /// Antigravity state roots for live `conversation_is_open` re-check.
    pub antigravity_state_roots: Vec<PathBuf>,
    pub artifacts: Vec<BundleArtifact>,
}

/// Result of discovering removable old conversation bundles for one project.
#[derive(Clone, Debug, Default)]
pub struct CollectedProjectConversations {
    pub bundles: Vec<RemovableConversationBundle>,
    pub stopped_early: bool,
}

/// Result of removing one registered project's old conversations.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationRemovalSummaryV1 {
    pub removed_conversations: u64,
    pub removed_files: u64,
    pub freed_bytes: u64,
    pub kept_conversations: u64,
    #[serde(default)]
    pub remaining_conversations: u64,
    #[serde(default)]
    pub unverified_terminals: bool,
    pub failed_conversations: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

impl ConversationRemovalSummaryV1 {
    pub fn push_error(&mut self, error: String) {
        if self.errors.len() < MAX_REMOVAL_ERRORS && !error.is_empty() {
            self.errors.push(error);
        }
    }

    pub fn merge(&mut self, other: Self) {
        self.removed_conversations = self
            .removed_conversations
            .saturating_add(other.removed_conversations);
        self.removed_files = self.removed_files.saturating_add(other.removed_files);
        self.freed_bytes = self.freed_bytes.saturating_add(other.freed_bytes);
        self.kept_conversations = self
            .kept_conversations
            .saturating_add(other.kept_conversations);
        self.unverified_terminals |= other.unverified_terminals;
        self.failed_conversations = self
            .failed_conversations
            .saturating_add(other.failed_conversations);
        for error in other.errors {
            self.push_error(error);
        }
    }
}

/// Cross-batch state for one conversation removal run (tracks hard-linked
/// inodes on Unix so freed bytes are not double-counted across batches).
#[derive(Default)]
pub struct RemovalSession {
    #[cfg(unix)]
    seen_inodes: HashSet<(u64, u64)>,
}

impl RemovalSession {
    fn count_regular_file(&mut self, metadata: &Metadata) -> u64 {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() > 1 && !self.seen_inodes.insert((metadata.dev(), metadata.ino())) {
                return 0;
            }
            let allocated = metadata.blocks().saturating_mul(512);
            if allocated > 0 {
                allocated
            } else {
                metadata.len()
            }
        }
        #[cfg(not(unix))]
        {
            metadata.len()
        }
    }
}

/// One registered project root for conversation attribution.
#[derive(Clone, Debug)]
pub struct ConversationProjectRoot {
    pub project_id: String,
    pub display_name: String,
    pub root: PathBuf,
}

/// Borrowed durable project/conversation attribution and protection sets.
#[derive(Clone, Copy, Debug)]
pub struct ConversationInventory<'a> {
    pub project_roots: &'a BTreeMap<String, Vec<String>>,
    pub conversation_projects: &'a BTreeMap<(String, String), String>,
    pub conversation_ended_at_ms: &'a BTreeMap<(String, String), i64>,
    pub protected_conversations: &'a BTreeSet<(String, String)>,
}

/// Where each provider keeps conversation files and retention settings on this
/// host. Constructed from a disposable `HOME`/`DURE_HOME` in tests so no test
/// reads a real user's provider folders.
#[derive(Clone, Debug)]
pub struct ConversationRoots {
    pub claude_config: PathBuf,
    /// Default Claude config dir plus all Claude account profile dirs, each of
    /// which may hold a `sessions/` registry of live Claude Code processes.
    pub claude_configs: Vec<PathBuf>,
    pub claude_projects: Vec<PathBuf>,
    pub codex_sessions: Vec<PathBuf>,
    pub antigravity_states: Vec<PathBuf>,
    pub gemini_home: PathBuf,
    pub pi_sessions: PathBuf,
}

impl ConversationRoots {
    pub fn for_host(person_home: &Path, dure_home: &Path) -> Self {
        let use_env = std::env::var_os(PERSON_HOME_VARIABLE)
            .map(PathBuf::from)
            .as_deref()
            == Some(person_home);
        Self::resolve(person_home, dure_home, |name| {
            use_env.then(|| std::env::var_os(name)).flatten()
        })
    }

    pub fn resolve(
        person_home: &Path,
        dure_home: &Path,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> Self {
        let transcripts = TranscriptRoots::resolve(person_home, &var);
        let claude_config = transcripts
            .claude_projects
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| person_home.join(".claude"));
        let codex_archive = transcripts
            .codex_sessions
            .parent()
            .map(|root| root.join("archived_sessions"));
        let gemini_home = gemini_config_dir(person_home, &var);
        let antigravity_default = transcripts
            .antigravity_brain
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| person_home.join(".gemini").join("antigravity-cli"));

        let account_roots = unique_dirs([
            dure_home.join("accounts"),
            person_home.join(".dure").join("accounts"),
        ]);
        let claude_accounts = account_profiles(&account_roots, "claude");
        let codex_accounts = account_profiles(&account_roots, "codex");
        let antigravity_accounts = account_profiles(&account_roots, "antigravity");

        let claude_configs = unique_dirs_iter(
            std::iter::once(claude_config.clone()).chain(claude_accounts.iter().cloned()),
        );
        let claude_projects = canonical_unique_dirs(
            std::iter::once(transcripts.claude_projects)
                .chain(claude_accounts.into_iter().map(|dir| dir.join("projects"))),
        );
        let codex_sessions = canonical_unique_dirs(
            std::iter::once(transcripts.codex_sessions)
                .chain(codex_archive)
                .chain(
                    codex_accounts
                        .into_iter()
                        .flat_map(|dir| [dir.join("sessions"), dir.join("archived_sessions")]),
                ),
        );
        let antigravity_states = canonical_unique_dirs(
            std::iter::once(antigravity_default).chain(
                antigravity_accounts
                    .into_iter()
                    .map(|dir| dir.join(".gemini").join("antigravity-cli")),
            ),
        );

        Self {
            claude_config,
            claude_configs,
            claude_projects,
            codex_sessions,
            antigravity_states,
            gemini_home,
            pi_sessions: transcripts.pi_sessions,
        }
    }
}

fn unique_dirs<const N: usize>(candidates: [PathBuf; N]) -> Vec<PathBuf> {
    unique_dirs_iter(candidates)
}

fn unique_dirs_iter(candidates: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for path in candidates {
        let key = dunce::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            out.push(path);
        }
    }
    out
}

fn canonical_unique_dirs(candidates: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for path in candidates {
        let Ok(canonical) = dunce::canonicalize(&path) else {
            continue;
        };
        if canonical.is_dir() && seen.insert(canonical.clone()) {
            out.push(canonical);
        }
    }
    out
}

fn owned_by_current_user(metadata: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: `geteuid` has no preconditions and never fails.
        metadata.uid() == unsafe { libc::geteuid() }
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

fn account_profiles(account_roots: &[PathBuf], provider: &str) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut profiles = Vec::new();
    for root in account_roots {
        for profile in account_profile_directories_in(root, provider, owned_by_current_user) {
            if seen.insert(profile.clone()) {
                profiles.push(profile);
            }
        }
    }
    profiles
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRetentionSettingsV1 {
    pub claude: ClaudeRetentionSettingsV1,
    pub gemini: GeminiRetentionSettingsV1,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeRetentionSettingsV1 {
    pub present: bool,
    pub cleanup_period_days: u64,
    pub is_default: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_path: Option<String>,
}

impl Default for ClaudeRetentionSettingsV1 {
    fn default() -> Self {
        Self {
            present: false,
            cleanup_period_days: CLAUDE_DEFAULT_CLEANUP_DAYS,
            is_default: true,
            settings_path: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiRetentionSettingsV1 {
    pub present: bool,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_age: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_path: Option<String>,
}

impl Default for GeminiRetentionSettingsV1 {
    fn default() -> Self {
        Self {
            present: false,
            enabled: true,
            max_age: Some(GEMINI_DEFAULT_MAX_AGE.to_owned()),
            settings_path: None,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationProviderBytesV1 {
    pub provider: String,
    pub total_bytes: u64,
    pub file_count: u64,
    pub old_bytes: u64,
    pub old_conversation_count: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub helper_bytes: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationProjectBytesV1 {
    pub project_id: String,
    pub display_name: String,
    pub total_bytes: u64,
    pub file_count: u64,
    pub old_bytes: u64,
    pub old_conversation_count: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub helper_bytes: u64,
    pub providers: Vec<ConversationProviderBytesV1>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationOtherBytesV1 {
    pub total_bytes: u64,
    pub file_count: u64,
    pub old_bytes: u64,
    pub old_conversation_count: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub helper_bytes: u64,
    pub providers: Vec<ConversationProviderBytesV1>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationStorageSnapshotV1 {
    pub schema_version: u16,
    pub measured_at_ms: i64,
    pub stopped_early: bool,
    pub elapsed_ms: u64,
    pub total_bytes: u64,
    pub file_count: u64,
    pub old_bytes: u64,
    pub old_conversation_count: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub helper_bytes: u64,
    pub projects: Vec<ConversationProjectBytesV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<ConversationOtherBytesV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers_without_cleanup: Vec<String>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Returns the canonical path of `path` only if `path` itself is a real
/// directory (not a symlink). Used inside provider roots so shared-account
/// symlinks are neither followed nor double-counted.
fn real_directory(path: &Path) -> Option<PathBuf> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return None;
    }
    dunce::canonicalize(path).ok()
}

fn read_bounded_bytes(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut file = open_without_following(path, OpenOptions::new().read(true)).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    (&mut file)
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn read_json_object(path: &Path) -> Option<serde_json::Map<String, Value>> {
    let bytes = read_bounded_bytes(path, MAX_SETTINGS_BYTES)?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()?
        .as_object()
        .cloned()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeLiveSessionRecord {
    pid: u32,
    session_id: String,
    #[serde(default)]
    proc_start: Option<String>,
}

/// Inspects Claude Code's `sessions/<pid>.json` live-session registries across
/// every configured Claude profile so conversations open in external Claude
/// Code processes, other Dure channels, or terminals without hooks stay
/// protected (#4898).
pub fn live_claude_session_protection(roots: &ConversationRoots) -> RemovalProtection {
    live_claude_session_protection_with(roots, hebbian_process_sampler::process_start_time)
}

fn is_shared_default_sessions_link(
    roots: &ConversationRoots,
    config_dir: &Path,
    sessions_dir: &Path,
    link_meta: &Metadata,
    default_sessions: &Path,
    canonical_default_sessions: Option<&Path>,
    canonical_claude_config: Option<&Path>,
) -> bool {
    if config_dir == roots.claude_config || !owned_by_current_user(link_meta) {
        return false;
    }
    if let Ok(resolved) = dunce::canonicalize(sessions_dir) {
        return canonical_default_sessions == Some(resolved.as_path());
    }
    // Before `~/.claude/sessions` is created, Dure's account overlay symlink
    // can point directly to the absent canonical default sessions path.
    if canonical_default_sessions.is_some() {
        return false;
    }
    let default_absent = matches!(
        fs::symlink_metadata(default_sessions),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound
    );
    if !default_absent {
        return false;
    }
    let Ok(target) = fs::read_link(sessions_dir) else {
        return false;
    };
    let resolved_target = if target.is_absolute() {
        target
    } else {
        config_dir.join(target)
    };
    resolved_target == default_sessions
        || canonical_claude_config.is_some_and(|canon| resolved_target == canon.join("sessions"))
}

fn live_claude_session_protection_with(
    roots: &ConversationRoots,
    process_start: impl Fn(u32) -> Option<u64>,
) -> RemovalProtection {
    use crate::claude_live_session::{
        MAX_LIVE_SESSION_BYTES, decode_live_session, proc_start_label,
    };

    let mut protection = RemovalProtection::default();
    let mut visited = HashSet::new();
    let default_sessions = roots.claude_config.join("sessions");
    let canonical_claude_config = dunce::canonicalize(&roots.claude_config).ok();
    let canonical_default_sessions = fs::symlink_metadata(&default_sessions)
        .ok()
        .filter(|meta| {
            !meta.file_type().is_symlink() && meta.is_dir() && owned_by_current_user(meta)
        })
        .and_then(|_| dunce::canonicalize(&default_sessions).ok());

    for config_dir in &roots.claude_configs {
        let sessions_dir = config_dir.join("sessions");
        let meta = match fs::symlink_metadata(&sessions_dir) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                protection.uninspected_providers.insert("claude".to_owned());
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            // Dure's own managed Claude account profiles share `sessions` via a
            // symlink to the person's canonical `<claude_config>/sessions`
            // directory (`CLAUDE_SHARED_DIRECTORIES`). Accept only that owned
            // overlay link (already inspected via `roots.claude_config`); fail
            // closed on any unexpected or unowned symlink.
            if is_shared_default_sessions_link(
                roots,
                config_dir,
                &sessions_dir,
                &meta,
                &default_sessions,
                canonical_default_sessions.as_deref(),
                canonical_claude_config.as_deref(),
            ) {
                continue;
            }
            protection.uninspected_providers.insert("claude".to_owned());
            continue;
        }
        if !meta.is_dir() || !owned_by_current_user(&meta) {
            protection.uninspected_providers.insert("claude".to_owned());
            continue;
        }
        let Ok(canonical_dir) = dunce::canonicalize(&sessions_dir) else {
            protection.uninspected_providers.insert("claude".to_owned());
            continue;
        };
        if !visited.insert(canonical_dir.clone()) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&canonical_dir) else {
            protection.uninspected_providers.insert("claude".to_owned());
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                protection.uninspected_providers.insert("claude".to_owned());
                continue;
            };
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if stem.starts_with('.') {
                continue;
            }
            let file_pid = stem.parse::<u32>().ok();
            let file_pid_is_live = || file_pid.is_some_and(|pid| process_start(pid).is_some());
            let Ok(kind) = entry.file_type() else {
                if file_pid_is_live() {
                    protection.uninspected_providers.insert("claude".to_owned());
                }
                continue;
            };
            if kind.is_symlink() || !kind.is_file() {
                if file_pid_is_live() {
                    protection.uninspected_providers.insert("claude".to_owned());
                }
                continue;
            }
            let Some(bytes) = read_bounded_bytes(&path, MAX_LIVE_SESSION_BYTES) else {
                if file_pid_is_live() {
                    protection.uninspected_providers.insert("claude".to_owned());
                }
                continue;
            };
            let Some(record) = decode_live_session::<ClaudeLiveSessionRecord>(&bytes) else {
                if file_pid_is_live() {
                    protection.uninspected_providers.insert("claude".to_owned());
                }
                continue;
            };
            let session_id = record.session_id.trim();
            if session_id.is_empty() || file_pid.is_some_and(|pid| record.pid != pid) {
                if file_pid_is_live() {
                    protection.uninspected_providers.insert("claude".to_owned());
                }
                continue;
            }
            let Some(actual_start) = process_start(record.pid) else {
                continue;
            };
            let matches_generation = match record
                .proc_start
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(recorded_start) => {
                    proc_start_label(actual_start).as_deref() == Some(recorded_start)
                }
                // Fail safe if a live PID's session file omitted `procStart`.
                None => true,
            };
            if matches_generation {
                protection
                    .conversations
                    .insert(("claude".to_owned(), session_id.to_owned()));
            }
        }
    }
    protection
}

/// Reads only the small provider retention settings files; never walks
/// conversation directories.
pub fn read_retention(roots: &ConversationRoots) -> ProviderRetentionSettingsV1 {
    ProviderRetentionSettingsV1 {
        claude: read_claude_retention(roots),
        gemini: read_gemini_retention(roots),
    }
}

fn read_claude_retention(roots: &ConversationRoots) -> ClaudeRetentionSettingsV1 {
    let settings = roots.claude_config.join("settings.json");
    let local = roots.claude_config.join("settings.local.json");
    let has_settings = settings.is_file();
    let has_local = local.is_file();
    let present = has_settings || has_local || !roots.claude_projects.is_empty();

    let parse_days = |path: &Path| {
        read_json_object(path)?
            .get("cleanupPeriodDays")
            .and_then(Value::as_u64)
    };
    let local_days = parse_days(&local);
    let settings_days = parse_days(&settings);
    let (cleanup_period_days, is_default, chosen_path) = match (local_days, settings_days) {
        (Some(days), _) => (days, false, Some(local.clone())),
        (None, Some(days)) => (days, false, Some(settings.clone())),
        (None, None) => (
            CLAUDE_DEFAULT_CLEANUP_DAYS,
            true,
            if has_settings {
                Some(settings)
            } else if roots.claude_config.is_dir() {
                Some(roots.claude_config.clone())
            } else {
                None
            },
        ),
    };

    ClaudeRetentionSettingsV1 {
        present,
        cleanup_period_days,
        is_default,
        settings_path: chosen_path.map(|path| path.to_string_lossy().into_owned()),
    }
}

fn read_gemini_retention(roots: &ConversationRoots) -> GeminiRetentionSettingsV1 {
    let settings = roots.gemini_home.join("settings.json");
    let parsed = read_json_object(&settings);
    let retention = parsed
        .as_ref()
        .and_then(|root| root.get("general"))
        .and_then(Value::as_object)
        .and_then(|general| general.get("sessionRetention"))
        .and_then(Value::as_object);
    let enabled = retention
        .and_then(|value| value.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let max_age = retention
        .and_then(|value| value.get("maxAge"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| enabled.then(|| GEMINI_DEFAULT_MAX_AGE.to_owned()));
    let present = retention.is_some()
        || roots.gemini_home.join("projects.json").is_file()
        || roots.gemini_home.join("tmp").is_dir();

    GeminiRetentionSettingsV1 {
        present,
        enabled,
        max_age,
        settings_path: settings
            .is_file()
            .then(|| settings.to_string_lossy().into_owned()),
    }
}

/// Measured file sizes and dates for one conversation bundle.
#[derive(Default)]
struct BundleStats {
    total_bytes: u64,
    file_count: u64,
    helper_bytes: u64,
    newest_mtime_secs: Option<u64>,
    has_unknown_mtime: bool,
}

impl BundleStats {
    fn add_file(&mut self, bytes: u64, mtime_secs: Option<u64>, is_helper: bool) {
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.file_count = self.file_count.saturating_add(1);
        if is_helper {
            self.helper_bytes = self.helper_bytes.saturating_add(bytes);
        }
        match mtime_secs {
            Some(secs) => {
                self.newest_mtime_secs = Some(
                    self.newest_mtime_secs
                        .map_or(secs, |current| current.max(secs)),
                );
            }
            None => {
                self.has_unknown_mtime = true;
            }
        }
    }

    /// True only when at least one file was seen, every file had a readable
    /// post-epoch modification time, and the newest file is strictly older
    /// than `cutoff_secs`.
    fn is_older_than(&self, cutoff_secs: u64) -> bool {
        self.file_count > 0
            && !self.has_unknown_mtime
            && is_older_than_cutoff(self.newest_mtime_secs, cutoff_secs)
    }
}

#[derive(Default)]
struct BucketAccum {
    by_provider: BTreeMap<String, ConversationProviderBytesV1>,
}

impl BucketAccum {
    fn record(&mut self, provider: &str, stats: &BundleStats, is_old: bool) {
        if stats.total_bytes == 0 && stats.file_count == 0 {
            return;
        }
        let entry = self
            .by_provider
            .entry(provider.to_owned())
            .or_insert_with(|| ConversationProviderBytesV1 {
                provider: provider.to_owned(),
                ..Default::default()
            });
        entry.total_bytes = entry.total_bytes.saturating_add(stats.total_bytes);
        entry.file_count = entry.file_count.saturating_add(stats.file_count);
        entry.helper_bytes = entry.helper_bytes.saturating_add(stats.helper_bytes);
        if is_old {
            entry.old_bytes = entry.old_bytes.saturating_add(stats.total_bytes);
            entry.old_conversation_count = entry.old_conversation_count.saturating_add(1);
        }
    }

    fn totals(&self) -> (u64, u64, u64, u64, u64, Vec<ConversationProviderBytesV1>) {
        let mut providers: Vec<ConversationProviderBytesV1> = self
            .by_provider
            .values()
            .filter(|entry| entry.total_bytes > 0 || entry.file_count > 0)
            .cloned()
            .collect();
        providers.sort_by(|left, right| {
            right
                .total_bytes
                .cmp(&left.total_bytes)
                .then_with(|| left.provider.cmp(&right.provider))
        });
        let mut total = 0u64;
        let mut files = 0u64;
        let mut old = 0u64;
        let mut old_count = 0u64;
        let mut helpers = 0u64;
        for entry in &providers {
            total = total.saturating_add(entry.total_bytes);
            files = files.saturating_add(entry.file_count);
            old = old.saturating_add(entry.old_bytes);
            old_count = old_count.saturating_add(entry.old_conversation_count);
            helpers = helpers.saturating_add(entry.helper_bytes);
        }
        (total, files, old, old_count, helpers, providers)
    }
}

struct WalkGuard<'a, F: Fn() -> bool> {
    stopped: &'a F,
    seen_entries: usize,
    halted: bool,
    #[cfg(unix)]
    seen_inodes: HashSet<(u64, u64)>,
}

impl<'a, F: Fn() -> bool> WalkGuard<'a, F> {
    fn new(stopped: &'a F) -> Self {
        Self {
            stopped,
            seen_entries: 0,
            halted: false,
            #[cfg(unix)]
            seen_inodes: HashSet::new(),
        }
    }

    fn check_now(&mut self) -> bool {
        if self.halted || (self.stopped)() {
            self.halted = true;
            return true;
        }
        false
    }

    fn tick(&mut self) -> bool {
        if self.halted {
            return true;
        }
        self.seen_entries += 1;
        if self.seen_entries % STOP_CHECK_INTERVAL == 0 && (self.stopped)() {
            self.halted = true;
            return true;
        }
        false
    }

    /// Returns allocated disk bytes for a regular file, counting any hard-linked
    /// file once across the walk.
    fn count_regular_file(&mut self, metadata: &Metadata) -> u64 {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() > 1 && !self.seen_inodes.insert((metadata.dev(), metadata.ino())) {
                return 0;
            }
            let allocated = metadata.blocks().saturating_mul(512);
            if allocated > 0 {
                allocated
            } else {
                metadata.len()
            }
        }
        #[cfg(not(unix))]
        {
            metadata.len()
        }
    }
}

/// Returns a file's modification time in seconds since UNIX_EPOCH, or `None`
/// if unreadable, pre-1970, or literally epoch 0 (1970-01-01T00:00:00Z).
/// An unreadable timestamp must never be treated as old: it means "keep".
fn mtime_secs_from_result(modified: std::io::Result<SystemTime>) -> Option<u64> {
    modified
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs())
        .filter(|secs| *secs > 0)
}

fn mtime_secs(metadata: &Metadata) -> Option<u64> {
    mtime_secs_from_result(metadata.modified())
}

fn is_older_than_cutoff(mtime: Option<u64>, cutoff_secs: u64) -> bool {
    mtime.is_some_and(|secs| secs < cutoff_secs)
}

/// Project attribution lookup built from registered project folders and Dure's
/// durable SQLite workspace/checkout history.
///
/// Used only for exact unencoded paths (Gemini's `projects.json` and
/// `.project_root`). Claude and Pi folder names are lossy (`my.app` and
/// `my-app`, or Korean names of equal length, collide), so Claude and Pi
/// conversations are attributed solely by Dure's durable conversation records
/// (`inventory.conversation_projects`); anything unclear counts as Other folders.
struct ProjectIndex {
    names: HashMap<String, String>,
    /// Each registered project's own root (canonical + raw when distinct).
    /// Always takes precedence over any project's historical extra roots.
    own_roots: Vec<(PathBuf, String)>,
    /// Historical workspace/checkout roots from SQLite (`inventory.project_roots`).
    extra_roots: Vec<(PathBuf, String)>,
}

impl ProjectIndex {
    fn build(projects: &[ConversationProjectRoot], inventory: &ConversationInventory<'_>) -> Self {
        let mut names = HashMap::new();
        let mut own_roots = Vec::new();
        let mut extra_roots = Vec::new();
        let mut seen_own = HashSet::new();
        let mut seen_extra = HashSet::new();

        let push_variants = |out: &mut Vec<(PathBuf, String)>,
                             seen: &mut HashSet<(PathBuf, String)>,
                             project_id: &str,
                             root: &Path| {
            let mut variants = vec![root.to_path_buf()];
            if let Ok(canonical) = dunce::canonicalize(root)
                && canonical != root
            {
                variants.push(canonical);
            }
            for path in variants {
                if seen.insert((path.clone(), project_id.to_owned())) {
                    out.push((path, project_id.to_owned()));
                }
            }
        };

        for project in projects {
            names.insert(project.project_id.clone(), project.display_name.clone());
            push_variants(
                &mut own_roots,
                &mut seen_own,
                &project.project_id,
                &project.root,
            );
        }
        // Only allow Dure-created worktree paths in `extra_roots`, and never
        // allow a path that is a strict ancestor of any registered project's
        // own root (Point 9).
        for project in projects {
            if let Some(extras) = inventory.project_roots.get(&project.project_id) {
                for extra in extras {
                    let extra_path = Path::new(extra);
                    let extra_canonical = dunce::canonicalize(extra_path).ok();
                    let is_ancestor_of_any_project = own_roots.iter().any(|(own, _)| {
                        (own != extra_path && own.starts_with(extra_path))
                            || extra_canonical
                                .as_deref()
                                .is_some_and(|canon| own != canon && own.starts_with(canon))
                    });
                    if is_ancestor_of_any_project {
                        continue;
                    }
                    push_variants(
                        &mut extra_roots,
                        &mut seen_extra,
                        &project.project_id,
                        extra_path,
                    );
                }
            }
        }

        let sort_roots = |roots: &mut Vec<(PathBuf, String)>| {
            roots.sort_by(|left, right| {
                right
                    .0
                    .components()
                    .count()
                    .cmp(&left.0.components().count())
                    .then_with(|| right.0.as_os_str().len().cmp(&left.0.as_os_str().len()))
                    .then_with(|| left.0.cmp(&right.0))
                    .then_with(|| left.1.cmp(&right.1))
            });
        };
        sort_roots(&mut own_roots);
        sort_roots(&mut extra_roots);

        Self {
            names,
            own_roots,
            extra_roots,
        }
    }

    fn unique_deepest_match<'a>(roots: &'a [(PathBuf, String)], candidate: &Path) -> TierMatch<'a> {
        let mut best_depth: Option<usize> = None;
        let mut winner: Option<&'a str> = None;
        let mut ambiguous = false;

        for (root, id) in roots {
            if candidate != root && !candidate.starts_with(root) {
                continue;
            }
            let depth = root.components().count();
            match best_depth {
                None => {
                    best_depth = Some(depth);
                    winner = Some(id.as_str());
                }
                Some(current) if depth > current => {
                    best_depth = Some(depth);
                    winner = Some(id.as_str());
                    ambiguous = false;
                }
                Some(current) if depth == current => {
                    if winner != Some(id.as_str()) {
                        ambiguous = true;
                    }
                }
                Some(_) => {}
            }
        }

        if ambiguous {
            TierMatch::Ambiguous
        } else if let Some(id) = winner {
            TierMatch::Unique(id)
        } else {
            TierMatch::None
        }
    }

    fn match_tier<'a>(
        roots: &'a [(PathBuf, String)],
        cwd: &Path,
        canonical: Option<&Path>,
    ) -> TierMatch<'a> {
        // Check canonical path first when resolvable (so `/var` and `/private/var`
        // match consistently). Never fall back to the raw symlink path when the
        // canonical path already tied between two distinct projects.
        if let Some(canonical) = canonical {
            match Self::unique_deepest_match(roots, canonical) {
                TierMatch::None => {}
                other => return other,
            }
        }
        Self::unique_deepest_match(roots, cwd)
    }

    /// Attributes an exact unencoded `cwd` path to a registered project.
    ///
    /// A project's own root always beats another project's historical extra
    /// root, and a nested project's deeper root beats its enclosing project's
    /// root regardless of catalog listing order. Exact ties between distinct
    /// projects are ambiguous and return `None` (`Other folders`).
    fn project_for_cwd(&self, cwd: &Path) -> Option<&str> {
        let canonical = dunce::canonicalize(cwd).ok();
        match Self::match_tier(&self.own_roots, cwd, canonical.as_deref()) {
            TierMatch::Unique(id) => Some(id),
            TierMatch::Ambiguous => None,
            TierMatch::None => match Self::match_tier(&self.extra_roots, cwd, canonical.as_deref())
            {
                TierMatch::Unique(id) => Some(id),
                TierMatch::None | TierMatch::Ambiguous => None,
            },
        }
    }
}

enum TierMatch<'a> {
    None,
    Unique(&'a str),
    Ambiguous,
}

enum BundleSink<'a> {
    Measure {
        index: &'a ProjectIndex,
        projects: &'a mut HashMap<String, BucketAccum>,
        other: &'a mut BucketAccum,
    },
    CollectRemovable {
        target_project_id: &'a str,
        allowed_providers: &'a BTreeSet<String>,
        out: &'a mut Vec<RemovableConversationBundle>,
    },
}

impl BundleSink<'_> {
    fn wants_artifacts(&self) -> bool {
        matches!(self, Self::CollectRemovable { .. })
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        project_id: Option<&str>,
        provider: &'static str,
        conversation_id: String,
        stats: &BundleStats,
        is_old: bool,
        antigravity_state_roots: Vec<PathBuf>,
        artifacts: Vec<BundleArtifact>,
    ) {
        match self {
            Self::Measure {
                index,
                projects,
                other,
            } => match project_id.filter(|id| index.names.contains_key(*id)) {
                Some(project_id) => {
                    projects
                        .entry(project_id.to_owned())
                        .or_default()
                        .record(provider, stats, is_old);
                }
                None => other.record(provider, stats, is_old),
            },
            Self::CollectRemovable {
                target_project_id,
                allowed_providers,
                out,
            } => {
                if is_old
                    && stats.file_count > 0
                    && project_id == Some(*target_project_id)
                    && is_removable_conversation_provider(provider)
                    && allowed_providers.contains(provider)
                    && !artifacts.is_empty()
                {
                    out.push(RemovableConversationBundle {
                        provider,
                        conversation_id,
                        antigravity_state_roots,
                        artifacts,
                    });
                }
            }
        }
    }
}

fn conversation_is_old(
    inventory: &ConversationInventory<'_>,
    live_claude: &RemovalProtection,
    provider: &str,
    id: &str,
    stats: &BundleStats,
    cutoff_secs: u64,
) -> bool {
    let key = (provider.to_owned(), id.to_owned());
    if inventory.protected_conversations.contains(&key)
        || live_claude.is_protected(provider, id)
        || !stats.is_older_than(cutoff_secs)
    {
        return false;
    }
    if let Some(&ended_at_ms) = inventory.conversation_ended_at_ms.get(&key)
        && ended_within_cutoff(ended_at_ms, cutoff_secs)
    {
        return false;
    }
    true
}

fn scan_all_providers<F: Fn() -> bool>(
    roots: &ConversationRoots,
    index: &ProjectIndex,
    inventory: &ConversationInventory<'_>,
    live_claude: &RemovalProtection,
    cutoff_secs: u64,
    guard: &mut WalkGuard<'_, F>,
    sink: &mut BundleSink<'_>,
) {
    scan_claude(roots, inventory, live_claude, cutoff_secs, guard, sink);
    scan_codex(roots, inventory, live_claude, cutoff_secs, guard, sink);
    scan_antigravity(roots, inventory, live_claude, cutoff_secs, guard, sink);
    scan_gemini(roots, index, guard, sink);
    scan_pi(roots, inventory, live_claude, cutoff_secs, guard, sink);
}

/// Measures all provider conversation directories using sizes and dates only.
/// Never reads file contents.
pub fn measure_conversations(
    roots: &ConversationRoots,
    retention: &ProviderRetentionSettingsV1,
    projects: &[ConversationProjectRoot],
    inventory: &ConversationInventory<'_>,
    measured_at_ms: i64,
    stopped: impl Fn() -> bool + Sync,
) -> ConversationStorageSnapshotV1 {
    let started = Instant::now();
    let cutoff_secs = old_conversation_cutoff_secs(measured_at_ms);
    let index = ProjectIndex::build(projects, inventory);
    let live_claude = live_claude_session_protection(roots);

    let mut project_buckets: HashMap<String, BucketAccum> = HashMap::new();
    let mut other_bucket = BucketAccum::default();
    let mut guard = WalkGuard::new(&stopped);

    {
        let mut sink = BundleSink::Measure {
            index: &index,
            projects: &mut project_buckets,
            other: &mut other_bucket,
        };
        scan_all_providers(
            roots,
            &index,
            inventory,
            &live_claude,
            cutoff_secs,
            &mut guard,
            &mut sink,
        );
    }

    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let stopped_early = guard.halted;

    let mut total_bytes = 0u64;
    let mut file_count = 0u64;
    let mut old_bytes = 0u64;
    let mut old_conversation_count = 0u64;
    let mut helper_bytes = 0u64;
    let mut seen_providers = HashSet::<String>::new();

    let mut project_rows = Vec::new();
    for (project_id, bucket) in project_buckets {
        let (p_total, p_files, p_old, p_old_count, p_helpers, providers) = bucket.totals();
        if p_total == 0 && p_files == 0 {
            continue;
        }
        for provider in &providers {
            seen_providers.insert(provider.provider.clone());
        }
        total_bytes = total_bytes.saturating_add(p_total);
        file_count = file_count.saturating_add(p_files);
        old_bytes = old_bytes.saturating_add(p_old);
        old_conversation_count = old_conversation_count.saturating_add(p_old_count);
        helper_bytes = helper_bytes.saturating_add(p_helpers);
        let display_name = index
            .names
            .get(&project_id)
            .cloned()
            .unwrap_or_else(|| project_id.clone());
        project_rows.push(ConversationProjectBytesV1 {
            project_id,
            display_name,
            total_bytes: p_total,
            file_count: p_files,
            old_bytes: p_old,
            old_conversation_count: p_old_count,
            helper_bytes: p_helpers,
            providers,
        });
    }
    project_rows.sort_by(|left, right| {
        right
            .total_bytes
            .cmp(&left.total_bytes)
            .then_with(|| left.display_name.cmp(&right.display_name))
            .then_with(|| left.project_id.cmp(&right.project_id))
    });

    let (o_total, o_files, o_old, o_old_count, o_helpers, o_providers) = other_bucket.totals();
    let other = if o_total > 0 || o_files > 0 {
        for provider in &o_providers {
            seen_providers.insert(provider.provider.clone());
        }
        total_bytes = total_bytes.saturating_add(o_total);
        file_count = file_count.saturating_add(o_files);
        old_bytes = old_bytes.saturating_add(o_old);
        old_conversation_count = old_conversation_count.saturating_add(o_old_count);
        helper_bytes = helper_bytes.saturating_add(o_helpers);
        Some(ConversationOtherBytesV1 {
            total_bytes: o_total,
            file_count: o_files,
            old_bytes: o_old,
            old_conversation_count: o_old_count,
            helper_bytes: o_helpers,
            providers: o_providers,
        })
    } else {
        None
    };

    let mut providers_without_cleanup = Vec::new();
    for provider in ["codex", "antigravity", "pi"] {
        if seen_providers.contains(provider) {
            providers_without_cleanup.push(provider.to_owned());
        }
    }
    if seen_providers.contains("gemini") && !retention.gemini.enabled {
        providers_without_cleanup.push("gemini".to_owned());
    }

    ConversationStorageSnapshotV1 {
        schema_version: 1,
        measured_at_ms,
        stopped_early,
        elapsed_ms,
        total_bytes,
        file_count,
        old_bytes,
        old_conversation_count,
        helper_bytes,
        projects: project_rows,
        other,
        providers_without_cleanup,
    }
}

/// Filters a measured snapshot down to one project (for `--project`), leaving
/// `other` absent and recomputing top-level totals from that project alone.
pub fn filter_snapshot_for_project(
    mut snapshot: ConversationStorageSnapshotV1,
    project_id: &str,
) -> ConversationStorageSnapshotV1 {
    snapshot
        .projects
        .retain(|project| project.project_id == project_id);
    snapshot.other = None;
    let project = snapshot.projects.first();
    snapshot.total_bytes = project.map_or(0, |p| p.total_bytes);
    snapshot.file_count = project.map_or(0, |p| p.file_count);
    snapshot.old_bytes = project.map_or(0, |p| p.old_bytes);
    snapshot.old_conversation_count = project.map_or(0, |p| p.old_conversation_count);
    snapshot.helper_bytes = project.map_or(0, |p| p.helper_bytes);
    let present: HashSet<&str> = project
        .map(|p| {
            p.providers
                .iter()
                .map(|row| row.provider.as_str())
                .collect()
        })
        .unwrap_or_default();
    snapshot
        .providers_without_cleanup
        .retain(|provider| present.contains(provider.as_str()));
    snapshot
}

/// Collects removable old conversation bundles attributed to `project_id` and
/// restricted to `allowed_providers` and the 14-day cutoff anchored at
/// `bound_now_ms`, reusing the same single-owner provider discovery and
/// protection rules as [`measure_conversations`].
pub fn collect_project_old_conversations(
    roots: &ConversationRoots,
    projects: &[ConversationProjectRoot],
    inventory: &ConversationInventory<'_>,
    project_id: &str,
    allowed_providers: &BTreeSet<String>,
    bound_now_ms: i64,
    stopped: impl Fn() -> bool + Sync,
) -> CollectedProjectConversations {
    let cutoff_secs = old_conversation_cutoff_secs(bound_now_ms);
    let index = ProjectIndex::build(projects, inventory);
    let live_claude = live_claude_session_protection(roots);
    // Exclude conversations proven live outside Dure (so candidate counts match
    // measurement), but let `uninspected_providers` flow into the removal phase
    // where fail-closed inspection reports `unverifiedTerminals: true` instead
    // of silently dropping candidates (#4898).
    let live_claude_in_use = RemovalProtection {
        conversations: live_claude.conversations,
        active_providers: live_claude.active_providers,
        uninspected_providers: BTreeSet::new(),
        protect_all: false,
    };
    let mut guard = WalkGuard::new(&stopped);
    let mut out = Vec::new();
    let mut sink = BundleSink::CollectRemovable {
        target_project_id: project_id,
        allowed_providers,
        out: &mut out,
    };
    scan_all_providers(
        roots,
        &index,
        inventory,
        &live_claude_in_use,
        cutoff_secs,
        &mut guard,
        &mut sink,
    );
    // Never return partially scanned bundles for deletion if the walk stopped
    // early (sibling directories or newer files in a bundle might be unread).
    if guard.halted {
        return CollectedProjectConversations {
            bundles: Vec::new(),
            stopped_early: true,
        };
    }
    CollectedProjectConversations {
        bundles: out,
        stopped_early: false,
    }
}

enum VerifyBundle {
    Empty,
    Keep,
    Failed(String),
    Ready {
        files: Vec<PathBuf>,
        dirs: Vec<PathBuf>,
    },
}

fn valid_top_level_bundle_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| !name.is_empty() && !name.starts_with('.') && name != "memory")
}

fn path_within_real_root(path: &Path, allowed_root: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(allowed_root) else {
        return false;
    };
    let mut parts = Vec::new();
    for component in relative.components() {
        let std::path::Component::Normal(part) = component else {
            return false;
        };
        parts.push(part);
    }
    if parts.is_empty() {
        return false;
    }
    let mut current = allowed_root.to_path_buf();
    for part in parts {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) if !meta.file_type().is_symlink() => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
            _ => return false,
        }
    }
    true
}

fn verify_dir_for_removal(
    root: &Path,
    cutoff_secs: u64,
    files: &mut Vec<PathBuf>,
    dirs: &mut Vec<PathBuf>,
) -> Result<bool, std::io::Error> {
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited_dirs = Vec::new();
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_SUBDIR_DEPTH {
            return Ok(false);
        }
        let meta = match fs::symlink_metadata(&dir) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Ok(false);
        }
        visited_dirs.push(dir.clone());
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let entry_meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err),
            };
            if entry_meta.file_type().is_symlink() {
                return Ok(false);
            }
            if entry_meta.is_dir() {
                stack.push((path, depth + 1));
            } else if entry_meta.is_file() {
                if !is_older_than_cutoff(mtime_secs(&entry_meta), cutoff_secs) {
                    return Ok(false);
                }
                files.push(path);
            } else {
                return Ok(false);
            }
        }
    }
    // Remove deepest subdirectories first so plain `fs::remove_dir` removes
    // only empty directories without ever calling `remove_dir_all`.
    visited_dirs.reverse();
    dirs.extend(visited_dirs);
    Ok(true)
}

fn verify_bundle_for_removal(
    provider: &str,
    artifacts: &[BundleArtifact],
    cutoff_secs: u64,
) -> VerifyBundle {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for artifact in artifacts {
        match artifact {
            BundleArtifact::File { path, allowed_root } => {
                if !valid_top_level_bundle_name(path) || !path_within_real_root(path, allowed_root)
                {
                    return VerifyBundle::Keep;
                }
                let meta = match fs::symlink_metadata(path) {
                    Ok(meta) => meta,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(err) => return VerifyBundle::Failed(format!("{provider}: {err}")),
                };
                if meta.file_type().is_symlink()
                    || !meta.is_file()
                    || !is_older_than_cutoff(mtime_secs(&meta), cutoff_secs)
                {
                    return VerifyBundle::Keep;
                }
                files.push(path.clone());
            }
            BundleArtifact::Dir { path, allowed_root } => {
                if !valid_top_level_bundle_name(path) || !path_within_real_root(path, allowed_root)
                {
                    return VerifyBundle::Keep;
                }
                match verify_dir_for_removal(path, cutoff_secs, &mut files, &mut dirs) {
                    Ok(true) => {}
                    Ok(false) => return VerifyBundle::Keep,
                    Err(err) => return VerifyBundle::Failed(format!("{provider}: {err}")),
                }
            }
        }
    }
    if files.is_empty() {
        return VerifyBundle::Empty;
    }
    VerifyBundle::Ready { files, dirs }
}

/// Removes up to `max_bundles` (or until `max_elapsed` passes after at least
/// one bundle) from `candidates` using `protection`, returning the partial
/// summary and the number of candidates consumed so callers can re-read live
/// SQLite and Hmux protection between batches during long removals (#4898).
#[allow(clippy::too_many_arguments)]
pub fn remove_conversation_batch(
    candidates: &[RemovableConversationBundle],
    protection: &RemovalProtection,
    allowed_providers: &BTreeSet<String>,
    cutoff_secs: u64,
    max_bundles: usize,
    max_elapsed: Duration,
    session: &mut RemovalSession,
    stopped: impl Fn() -> bool + Sync,
) -> (ConversationRemovalSummaryV1, usize) {
    let started = Instant::now();
    let max_bundles = max_bundles.max(1);
    let mut summary = ConversationRemovalSummaryV1::default();
    let mut processed = 0usize;

    for bundle in candidates {
        if stopped() {
            break;
        }
        if processed > 0 && (processed >= max_bundles || started.elapsed() >= max_elapsed) {
            break;
        }
        processed += 1;

        if !is_removable_conversation_provider(bundle.provider)
            || !allowed_providers.contains(bundle.provider)
        {
            summary.kept_conversations = summary.kept_conversations.saturating_add(1);
            continue;
        }
        if protection.is_in_use(bundle.provider, &bundle.conversation_id) {
            summary.kept_conversations = summary.kept_conversations.saturating_add(1);
            continue;
        }
        if protection.is_unverified(bundle.provider) {
            // Do not increment `kept_conversations` (which says "in use or
            // changed recently"): report truthfully that terminals could not be
            // verified (#4898).
            summary.unverified_terminals = true;
            continue;
        }
        if bundle.provider == "antigravity"
            && bundle
                .antigravity_state_roots
                .iter()
                .any(|root| conversation_is_open("antigravity", root, &bundle.conversation_id))
        {
            summary.kept_conversations = summary.kept_conversations.saturating_add(1);
            continue;
        }

        let (files, dirs) =
            match verify_bundle_for_removal(bundle.provider, &bundle.artifacts, cutoff_secs) {
                VerifyBundle::Empty => continue,
                VerifyBundle::Keep => {
                    summary.kept_conversations = summary.kept_conversations.saturating_add(1);
                    continue;
                }
                VerifyBundle::Failed(message) => {
                    summary.failed_conversations = summary.failed_conversations.saturating_add(1);
                    if summary.errors.len() < MAX_REMOVAL_ERRORS {
                        summary.errors.push(message);
                    }
                    continue;
                }
                VerifyBundle::Ready { files, dirs } => (files, dirs),
            };

        let mut bundle_removed_files = 0u64;
        let mut bundle_freed_bytes = 0u64;
        let mut bundle_kept = false;
        let mut bundle_error: Option<String> = None;

        for file in &files {
            let meta = match fs::symlink_metadata(file) {
                Ok(meta) => meta,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => {
                    bundle_error = Some(format!("{}: {err}", bundle.provider));
                    continue;
                }
            };
            if meta.file_type().is_symlink()
                || !meta.is_file()
                || !is_older_than_cutoff(mtime_secs(&meta), cutoff_secs)
            {
                bundle_kept = true;
                continue;
            }
            let bytes = session.count_regular_file(&meta);
            match fs::remove_file(file) {
                Ok(()) => {
                    bundle_removed_files = bundle_removed_files.saturating_add(1);
                    bundle_freed_bytes = bundle_freed_bytes.saturating_add(bytes);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    bundle_error = Some(format!("{}: {err}", bundle.provider));
                }
            }
        }

        if !bundle_kept && bundle_error.is_none() {
            for dir in &dirs {
                let meta = match fs::symlink_metadata(dir) {
                    Ok(meta) => meta,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(err) => {
                        bundle_error = Some(format!("{}: {err}", bundle.provider));
                        break;
                    }
                };
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    bundle_kept = true;
                    break;
                }
                match fs::remove_dir(dir) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) if err.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                        bundle_kept = true;
                        break;
                    }
                    Err(err) => {
                        bundle_error = Some(format!("{}: {err}", bundle.provider));
                        break;
                    }
                }
            }
        }

        summary.removed_files = summary.removed_files.saturating_add(bundle_removed_files);
        summary.freed_bytes = summary.freed_bytes.saturating_add(bundle_freed_bytes);
        if let Some(message) = bundle_error {
            summary.failed_conversations = summary.failed_conversations.saturating_add(1);
            if summary.errors.len() < MAX_REMOVAL_ERRORS {
                summary.errors.push(message);
            }
        } else if bundle_kept {
            summary.kept_conversations = summary.kept_conversations.saturating_add(1);
        } else if bundle_removed_files > 0 {
            summary.removed_conversations = summary.removed_conversations.saturating_add(1);
        }
    }

    (summary, processed)
}

/// Removes verified old conversation bundles, calling `refresh_protection`
/// before each batch (at most `recheck_every` bundles or `recheck_interval`
/// apart) so an agent resumed mid-removal is protected before its files are
/// unlinked. Stops fail-closed if `refresh_protection` returns an error.
#[allow(clippy::too_many_arguments)]
pub fn remove_conversation_bundles(
    candidates: &[RemovableConversationBundle],
    allowed_providers: &BTreeSet<String>,
    bound_now_ms: i64,
    recheck_every: usize,
    recheck_interval: Duration,
    mut refresh_protection: impl FnMut() -> Result<RemovalProtection, String>,
    stopped: impl Fn() -> bool + Sync,
) -> Result<ConversationRemovalSummaryV1, String> {
    let cutoff_secs = old_conversation_cutoff_secs(bound_now_ms);
    let mut session = RemovalSession::default();
    let mut summary = ConversationRemovalSummaryV1::default();
    let mut index = 0usize;

    while index < candidates.len() && !stopped() {
        let protection = refresh_protection()?;
        let (batch_summary, processed) = remove_conversation_batch(
            &candidates[index..],
            &protection,
            allowed_providers,
            cutoff_secs,
            recheck_every,
            recheck_interval,
            &mut session,
            &stopped,
        );
        summary.merge(batch_summary);
        if processed == 0 {
            break;
        }
        index = index.saturating_add(processed);
    }

    Ok(summary)
}

fn walk_bundle_dir<F: Fn() -> bool>(
    root: &Path,
    in_subagents: bool,
    stats: &mut BundleStats,
    guard: &mut WalkGuard<'_, F>,
) {
    let mut stack = vec![(root.to_path_buf(), in_subagents, 0usize)];
    while let Some((dir, under_subagents, depth)) = stack.pop() {
        if guard.check_now() {
            return;
        }
        if depth > MAX_SUBDIR_DEPTH {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if guard.tick() {
                return;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                let is_subagents =
                    under_subagents || entry.file_name().to_str() == Some("subagents");
                stack.push((entry.path(), is_subagents, depth + 1));
            } else if kind.is_file()
                && let Ok(metadata) = entry.metadata()
            {
                let bytes = guard.count_regular_file(&metadata);
                stats.add_file(bytes, mtime_secs(&metadata), under_subagents);
            }
        }
    }
}

#[derive(Default)]
struct ClaudeBundleEntry {
    stats: BundleStats,
    has_jsonl: bool,
    artifacts: Vec<BundleArtifact>,
}

fn scan_claude<F: Fn() -> bool>(
    roots: &ConversationRoots,
    inventory: &ConversationInventory<'_>,
    live_claude: &RemovalProtection,
    cutoff_secs: u64,
    guard: &mut WalkGuard<'_, F>,
    sink: &mut BundleSink<'_>,
) {
    let wants_artifacts = sink.wants_artifacts();
    for projects_root in &roots.claude_projects {
        if guard.check_now() {
            return;
        }
        let Ok(project_dirs) = fs::read_dir(projects_root) else {
            continue;
        };
        for project_entry in project_dirs.flatten() {
            if guard.check_now() {
                return;
            }
            let Ok(kind) = project_entry.file_type() else {
                continue;
            };
            if kind.is_symlink() || !kind.is_dir() {
                continue;
            }
            let Some(folder_key) = project_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if folder_key.starts_with('.') {
                continue;
            }
            let mut bundles: HashMap<String, ClaudeBundleEntry> = HashMap::new();
            let mut candidate_dirs: Vec<(String, PathBuf)> = Vec::new();
            let Ok(entries) = fs::read_dir(project_entry.path()) else {
                continue;
            };
            for entry in entries.flatten() {
                if guard.tick() {
                    break;
                }
                let Ok(entry_kind) = entry.file_type() else {
                    continue;
                };
                if entry_kind.is_symlink() {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                if entry_kind.is_file() {
                    let Some(id) = name.strip_suffix(".jsonl") else {
                        continue;
                    };
                    if id.is_empty() {
                        continue;
                    }
                    let Ok(metadata) = entry.metadata() else {
                        continue;
                    };
                    let bytes = guard.count_regular_file(&metadata);
                    let is_helper = id.starts_with("agent-");
                    let bundle = bundles.entry(id.to_owned()).or_default();
                    bundle.has_jsonl = true;
                    bundle
                        .stats
                        .add_file(bytes, mtime_secs(&metadata), is_helper);
                    if wants_artifacts {
                        bundle.artifacts.push(BundleArtifact::File {
                            path: entry.path(),
                            allowed_root: projects_root.clone(),
                        });
                    }
                } else if entry_kind.is_dir() && name != "memory" {
                    candidate_dirs.push((name, entry.path()));
                }
            }
            for (name, dir_path) in candidate_dirs {
                if guard.check_now() {
                    break;
                }
                let is_conversation_dir = bundles.get(&name).is_some_and(|bundle| bundle.has_jsonl)
                    || is_uuid_like(&name);
                if !is_conversation_dir {
                    continue;
                }
                let bundle = bundles.entry(name).or_default();
                walk_bundle_dir(&dir_path, false, &mut bundle.stats, guard);
                if wants_artifacts {
                    bundle.artifacts.push(BundleArtifact::Dir {
                        path: dir_path,
                        allowed_root: projects_root.clone(),
                    });
                }
            }
            for (id, bundle) in bundles {
                if bundle.stats.file_count == 0 {
                    continue;
                }
                // Claude's encoded folder name is lossy (`my.app` and `my-app`
                // and equal-length Unicode names collide). Attribute only by
                // Dure's durable conversation record; anything unclear counts
                // as Other folders and is never offered for removal.
                let project_id = inventory
                    .conversation_projects
                    .get(&("claude".to_owned(), id.clone()))
                    .map(String::as_str);
                let is_old = conversation_is_old(
                    inventory,
                    live_claude,
                    "claude",
                    &id,
                    &bundle.stats,
                    cutoff_secs,
                );
                sink.record(
                    project_id,
                    "claude",
                    id,
                    &bundle.stats,
                    is_old,
                    Vec::new(),
                    bundle.artifacts,
                );
            }
        }
    }
}

fn is_uuid_like(candidate: &str) -> bool {
    let bytes = candidate.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit())
}

fn codex_conversation_id(file_name: &str, known_ids: &BTreeSet<&str>) -> String {
    let stem = file_name.strip_suffix(".jsonl").unwrap_or(file_name);
    if stem.len() >= 36 && stem.is_char_boundary(stem.len() - 36) {
        let tail = &stem[stem.len() - 36..];
        let boundary = stem.len() == 36 || stem.as_bytes()[stem.len() - 37] == b'-';
        if boundary && is_uuid_like(tail) {
            return tail.to_owned();
        }
    }
    for known in known_ids {
        if stem == *known
            || (stem.len() > known.len()
                && stem.ends_with(known)
                && stem.as_bytes()[stem.len() - known.len() - 1] == b'-')
        {
            return (*known).to_owned();
        }
    }
    stem.to_owned()
}

#[derive(Default)]
struct CollectedBundle {
    stats: BundleStats,
    artifacts: Vec<BundleArtifact>,
}

fn scan_codex<F: Fn() -> bool>(
    roots: &ConversationRoots,
    inventory: &ConversationInventory<'_>,
    live_claude: &RemovalProtection,
    cutoff_secs: u64,
    guard: &mut WalkGuard<'_, F>,
    sink: &mut BundleSink<'_>,
) {
    let wants_artifacts = sink.wants_artifacts();
    let known_ids: BTreeSet<&str> = inventory
        .conversation_projects
        .keys()
        .chain(inventory.protected_conversations.iter())
        .filter(|(provider, _)| provider == "codex")
        .map(|(_, id)| id.as_str())
        .collect();

    let mut bundles: HashMap<String, CollectedBundle> = HashMap::new();
    for root in &roots.codex_sessions {
        let mut stack = vec![(root.clone(), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            if guard.check_now() {
                break;
            }
            if depth > 4 {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if guard.tick() {
                    break;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_symlink() {
                    continue;
                }
                if kind.is_dir() {
                    stack.push((entry.path(), depth + 1));
                } else if kind.is_file()
                    && let Some(raw_name) = entry.file_name().to_str()
                    && let Some(name) = transcript_plain_name(raw_name)
                    && let Ok(metadata) = entry.metadata()
                {
                    let id = codex_conversation_id(name, &known_ids);
                    let bytes = guard.count_regular_file(&metadata);
                    let bundle = bundles.entry(id).or_default();
                    bundle.stats.add_file(bytes, mtime_secs(&metadata), false);
                    if wants_artifacts {
                        bundle.artifacts.push(BundleArtifact::File {
                            path: entry.path(),
                            allowed_root: root.clone(),
                        });
                    }
                }
            }
        }
    }

    for (id, bundle) in bundles {
        if bundle.stats.file_count == 0 {
            continue;
        }
        let project_id = inventory
            .conversation_projects
            .get(&("codex".to_owned(), id.clone()))
            .map(String::as_str);
        let is_old = conversation_is_old(
            inventory,
            live_claude,
            "codex",
            &id,
            &bundle.stats,
            cutoff_secs,
        );
        sink.record(
            project_id,
            "codex",
            id,
            &bundle.stats,
            is_old,
            Vec::new(),
            bundle.artifacts,
        );
    }
}

fn scan_antigravity<F: Fn() -> bool>(
    roots: &ConversationRoots,
    inventory: &ConversationInventory<'_>,
    live_claude: &RemovalProtection,
    cutoff_secs: u64,
    guard: &mut WalkGuard<'_, F>,
    sink: &mut BundleSink<'_>,
) {
    let wants_artifacts = sink.wants_artifacts();
    let all_state_roots: Vec<PathBuf> = roots
        .antigravity_states
        .iter()
        .filter_map(|dir| dir.parent().and_then(Path::parent).map(Path::to_path_buf))
        .collect();
    let mut visited_folders: HashSet<PathBuf> = HashSet::new();
    for state_dir in &roots.antigravity_states {
        if guard.check_now() {
            return;
        }
        let mut bundles: HashMap<String, CollectedBundle> = HashMap::new();

        // brain/<conversation-id>/... (skip symlinks so shared Antigravity
        // accounts pointing back to the person's default folders are neither
        // followed nor double-counted).
        if let Some(brain_dir) = real_directory(&state_dir.join("brain"))
            && visited_folders.insert(brain_dir.clone())
            && let Ok(entries) = fs::read_dir(&brain_dir)
        {
            for entry in entries.flatten() {
                if guard.tick() {
                    break;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_symlink() || !kind.is_dir() {
                    continue;
                }
                let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if id.starts_with('.') {
                    continue;
                }
                let bundle = bundles.entry(id).or_default();
                walk_bundle_dir(&entry.path(), false, &mut bundle.stats, guard);
                if wants_artifacts {
                    bundle.artifacts.push(BundleArtifact::Dir {
                        path: entry.path(),
                        allowed_root: brain_dir.clone(),
                    });
                }
            }
        }

        // conversations/<conversation-id>.* and annotations/<conversation-id>.*
        for folder in ["conversations", "annotations"] {
            if guard.check_now() {
                break;
            }
            let Some(folder_dir) = real_directory(&state_dir.join(folder)) else {
                continue;
            };
            if !visited_folders.insert(folder_dir.clone()) {
                continue;
            }
            let Ok(entries) = fs::read_dir(&folder_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if guard.tick() {
                    break;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_symlink() || !kind.is_file() {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let id = name.split('.').next().unwrap_or(&name);
                if id.is_empty() {
                    continue;
                }
                if let Ok(metadata) = entry.metadata() {
                    let bytes = guard.count_regular_file(&metadata);
                    let bundle = bundles.entry(id.to_owned()).or_default();
                    bundle.stats.add_file(bytes, mtime_secs(&metadata), false);
                    if wants_artifacts {
                        bundle.artifacts.push(BundleArtifact::File {
                            path: entry.path(),
                            allowed_root: folder_dir.clone(),
                        });
                    }
                }
            }
        }

        for (id, bundle) in bundles {
            if bundle.stats.file_count == 0 {
                continue;
            }
            let open_lock = all_state_roots
                .iter()
                .any(|root| conversation_is_open("antigravity", root, &id));
            let project_id = inventory
                .conversation_projects
                .get(&("antigravity".to_owned(), id.clone()))
                .map(String::as_str);
            let is_old = !open_lock
                && conversation_is_old(
                    inventory,
                    live_claude,
                    "antigravity",
                    &id,
                    &bundle.stats,
                    cutoff_secs,
                );
            sink.record(
                project_id,
                "antigravity",
                id,
                &bundle.stats,
                is_old,
                if wants_artifacts {
                    all_state_roots.clone()
                } else {
                    Vec::new()
                },
                bundle.artifacts,
            );
        }
    }
}

fn scan_gemini<F: Fn() -> bool>(
    roots: &ConversationRoots,
    index: &ProjectIndex,
    guard: &mut WalkGuard<'_, F>,
    sink: &mut BundleSink<'_>,
) {
    // Gemini CLI names chat files `session-<timestamp>-<prefix>.json`, while
    // Dure protects the full `sessionId` stored inside the JSON content.
    // Because conversation storage never reads file contents, Gemini cannot be
    // matched against protected agent IDs and is measured for size only (never
    // marked old or collected for removal).
    if sink.wants_artifacts() || guard.check_now() {
        return;
    }
    let Some(tmp_root) = real_directory(&roots.gemini_home.join("tmp")) else {
        return;
    };
    let mut slug_cwds: HashMap<String, PathBuf> = HashMap::new();
    if let Some(root_obj) = read_json_object(&roots.gemini_home.join("projects.json"))
        && let Some(projects) = root_obj.get("projects").and_then(Value::as_object)
    {
        for (cwd, slug) in projects {
            if let Some(slug) = slug.as_str().filter(|s| !s.is_empty()) {
                slug_cwds.insert(slug.to_owned(), PathBuf::from(cwd));
            }
        }
    }

    let Ok(slugs) = fs::read_dir(&tmp_root) else {
        return;
    };
    for slug_entry in slugs.flatten() {
        if guard.check_now() {
            return;
        }
        let Ok(kind) = slug_entry.file_type() else {
            continue;
        };
        if kind.is_symlink() || !kind.is_dir() {
            continue;
        }
        let Some(slug) = slug_entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let cwd = slug_cwds.get(&slug).cloned().or_else(|| {
            let bytes = read_bounded_bytes(
                &slug_entry.path().join(".project_root"),
                MAX_PROJECT_MARKER_BYTES,
            )?;
            let text = String::from_utf8(bytes).ok()?;
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        });
        let path_project = cwd.as_deref().and_then(|path| index.project_for_cwd(path));
        let Some(chats_dir) = real_directory(&slug_entry.path().join("chats")) else {
            continue;
        };
        let Ok(chats) = fs::read_dir(&chats_dir) else {
            continue;
        };
        for chat in chats.flatten() {
            if guard.tick() {
                return;
            }
            let Ok(chat_kind) = chat.file_type() else {
                continue;
            };
            if chat_kind.is_symlink() || !chat_kind.is_file() {
                continue;
            }
            let path = chat.path();
            if !matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("json" | "jsonl")
            ) {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
                continue;
            };
            let Ok(metadata) = chat.metadata() else {
                continue;
            };
            let mut stats = BundleStats::default();
            stats.add_file(
                guard.count_regular_file(&metadata),
                mtime_secs(&metadata),
                false,
            );
            sink.record(
                path_project,
                "gemini",
                id,
                &stats,
                false,
                Vec::new(),
                Vec::new(),
            );
        }
    }
}

fn scan_pi<F: Fn() -> bool>(
    roots: &ConversationRoots,
    inventory: &ConversationInventory<'_>,
    live_claude: &RemovalProtection,
    cutoff_secs: u64,
    guard: &mut WalkGuard<'_, F>,
    sink: &mut BundleSink<'_>,
) {
    let wants_artifacts = sink.wants_artifacts();
    if guard.check_now() {
        return;
    }
    let Some(pi_root) = real_directory(&roots.pi_sessions) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = vec![pi_root.clone()];
    if let Ok(entries) = fs::read_dir(&pi_root) {
        for entry in entries.flatten() {
            if guard.tick() {
                return;
            }
            if entry
                .file_type()
                .is_ok_and(|kind| !kind.is_symlink() && kind.is_dir())
            {
                dirs.push(entry.path());
            }
        }
    }

    for dir in dirs {
        if guard.check_now() {
            return;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if guard.tick() {
                return;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() || !kind.is_file() {
                continue;
            }
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|stem| stem.rsplit_once('_').map_or(stem, |(_, id)| id).to_owned())
            else {
                continue;
            };
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let mut stats = BundleStats::default();
            stats.add_file(
                guard.count_regular_file(&metadata),
                mtime_secs(&metadata),
                false,
            );
            // Pi's encoded folder name collapses `/`, `\`, and `:` to `-` and
            // is lossy (`my-app` and `my/app` collide). Attribute only by
            // Dure's durable conversation record; anything unclear counts as
            // Other folders and is never offered for removal.
            let project_id = inventory
                .conversation_projects
                .get(&("pi".to_owned(), id.clone()))
                .map(String::as_str);
            let is_old =
                conversation_is_old(inventory, live_claude, "pi", &id, &stats, cutoff_secs);
            let artifacts = if wants_artifacts {
                vec![BundleArtifact::File {
                    path,
                    allowed_root: pi_root.clone(),
                }]
            } else {
                Vec::new()
            };
            sink.record(project_id, "pi", id, &stats, is_old, Vec::new(), artifacts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_transcript::{claude_project_key, pi_project_directory_name};
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime};

    fn all_removable_providers() -> BTreeSet<String> {
        ["claude", "codex", "antigravity", "pi"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    #[derive(Default)]
    struct TestInventory {
        project_roots: BTreeMap<String, Vec<String>>,
        conversation_projects: BTreeMap<(String, String), String>,
        conversation_ended_at_ms: BTreeMap<(String, String), i64>,
        protected_conversations: BTreeSet<(String, String)>,
    }

    impl TestInventory {
        fn as_view(&self) -> ConversationInventory<'_> {
            ConversationInventory {
                project_roots: &self.project_roots,
                conversation_projects: &self.conversation_projects,
                conversation_ended_at_ms: &self.conversation_ended_at_ms,
                protected_conversations: &self.protected_conversations,
            }
        }
    }

    fn write_dated_file(path: &Path, size: usize, age_days: u64, now_secs: u64) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let data = vec![b'x'; size];
        fs::write(path, &data).unwrap();
        let target = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(age_days * 86_400));
        let file = OpenOptions::new().write(true).open(path).unwrap();
        file.set_times(FileTimes::new().set_modified(target))
            .unwrap();
    }

    fn project_root(id: &str, name: &str, root: PathBuf) -> ConversationProjectRoot {
        ConversationProjectRoot {
            project_id: id.into(),
            display_name: name.into(),
            root,
        }
    }

    #[test]
    fn reads_claude_and_gemini_retention_under_disposable_home() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        fs::create_dir_all(home.join(".claude/projects")).unwrap();
        let roots = ConversationRoots::resolve(&home, &dure, |_| None);

        // Default Claude (30d) when settings.json is absent.
        let ret = read_retention(&roots);
        assert!(ret.claude.present);
        assert_eq!(ret.claude.cleanup_period_days, 30);
        assert!(ret.claude.is_default);
        assert!(!ret.gemini.present);

        // settings.json overrides default, settings.local.json overrides settings.json.
        fs::write(
            home.join(".claude/settings.json"),
            r#"{"cleanupPeriodDays": 14}"#,
        )
        .unwrap();
        let ret = read_retention(&roots);
        assert_eq!(ret.claude.cleanup_period_days, 14);
        assert!(!ret.claude.is_default);
        assert!(ret.claude.settings_path.unwrap().ends_with("settings.json"));

        fs::write(
            home.join(".claude/settings.local.json"),
            r#"{"cleanupPeriodDays": 0}"#,
        )
        .unwrap();
        let ret = read_retention(&roots);
        assert_eq!(ret.claude.cleanup_period_days, 0);
        assert!(!ret.claude.is_default);
        assert!(
            ret.claude
                .settings_path
                .unwrap()
                .ends_with("settings.local.json")
        );

        // Gemini retention settings.
        fs::create_dir_all(home.join(".gemini/tmp")).unwrap();
        fs::write(
            home.join(".gemini/settings.json"),
            r#"{"general":{"sessionRetention":{"enabled":true,"maxAge":"7d"}}}"#,
        )
        .unwrap();
        let ret = read_retention(&roots);
        assert!(ret.gemini.present);
        assert!(ret.gemini.enabled);
        assert_eq!(ret.gemini.max_age.as_deref(), Some("7d"));
    }

    #[test]
    fn measures_projects_helpers_other_folders_and_respects_protection_and_cutoff() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo_a = dir.path().join("work/dure");
        let repo_b = dir.path().join("work/tools");
        fs::create_dir_all(&repo_a).unwrap();
        fs::create_dir_all(&repo_b).unwrap();

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;

        // Claude: old main + helper subagent under deleted worktree, recent, protected old, memory (ignored), other folder.
        let key_a = claude_project_key(repo_a.to_str().unwrap());
        let wt_key = format!("{key_a}--worktrees-old-task");
        write_dated_file(
            &home.join(format!(".claude/projects/{key_a}/conv-old.jsonl")),
            16_384,
            20,
            now_secs,
        );
        write_dated_file(
            &home.join(format!(".claude/projects/{wt_key}/conv-old-wt.jsonl")),
            8_192,
            25,
            now_secs,
        );
        write_dated_file(
            &home.join(format!(
                ".claude/projects/{wt_key}/conv-old-wt/subagents/agent-h1.jsonl"
            )),
            32_768,
            25,
            now_secs,
        );
        write_dated_file(
            &home.join(format!(".claude/projects/{key_a}/conv-protected.jsonl")),
            8_192,
            30,
            now_secs,
        );
        write_dated_file(
            &home.join(format!(".claude/projects/{key_a}/conv-recent.jsonl")),
            8_192,
            3,
            now_secs,
        );
        // Project memory must NOT be counted as conversation storage.
        write_dated_file(
            &home.join(format!(".claude/projects/{key_a}/memory/MEMORY.md")),
            65_536,
            40,
            now_secs,
        );
        // Unregistered folder goes to `other`.
        write_dated_file(
            &home.join(".claude/projects/-unregistered-proj/ext.jsonl"),
            12_288,
            21,
            now_secs,
        );

        // Codex: one tracked old conversation for `dure` with both plain and
        // `.jsonl.zst` copies on disk (both count toward disk space, grouped as
        // one conversation bundle), plus one external in `other`.
        let codex_uuid = "019a0b1c-2d3e-7f40-8123-456789abcdef";
        write_dated_file(
            &home.join(format!(
                ".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{codex_uuid}.jsonl"
            )),
            16_384,
            20,
            now_secs,
        );
        write_dated_file(
            &home.join(format!(
                ".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{codex_uuid}.jsonl.zst"
            )),
            8_192,
            20,
            now_secs,
        );
        write_dated_file(
            &home.join(".codex/archived_sessions/rollout-external.jsonl"),
            8_192,
            20,
            now_secs,
        );

        // Antigravity: one old conversation for `tools`.
        write_dated_file(
            &home.join(
                ".gemini/antigravity-cli/brain/agy-1/.system_generated/logs/transcript.jsonl",
            ),
            16_384,
            20,
            now_secs,
        );
        write_dated_file(
            &home.join(".gemini/antigravity-cli/conversations/agy-1.pb"),
            8_192,
            20,
            now_secs,
        );

        // Pi: one old conversation for `tools`.
        let pi_dir = pi_project_directory_name(&repo_b);
        write_dated_file(
            &home.join(format!(".pi/agent/sessions/{pi_dir}/2026-12-01_pi-1.jsonl")),
            8_192,
            20,
            now_secs,
        );

        let mut inventory = TestInventory::default();
        for (provider, id, project) in [
            ("claude", "conv-old", "dure"),
            ("claude", "conv-old-wt", "dure"),
            ("claude", "conv-protected", "dure"),
            ("claude", "conv-recent", "dure"),
            ("codex", codex_uuid, "dure"),
            ("antigravity", "agy-1", "tools"),
            ("pi", "pi-1", "tools"),
        ] {
            inventory
                .conversation_projects
                .insert((provider.into(), id.into()), project.into());
        }
        inventory
            .protected_conversations
            .insert(("claude".into(), "conv-protected".into()));

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let projects = vec![
            project_root("dure", "dure", repo_a),
            project_root("tools", "tools", repo_b),
        ];
        let view = inventory.as_view();
        let snapshot =
            measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);

        assert!(!snapshot.stopped_early);
        assert_eq!(snapshot.projects.len(), 2);
        // Largest first: dure has Claude + Codex, tools has Antigravity + Pi.
        assert_eq!(snapshot.projects[0].project_id, "dure");
        assert_eq!(snapshot.projects[1].project_id, "tools");

        let dure_row = &snapshot.projects[0];
        assert_eq!(dure_row.providers.len(), 2);
        assert_eq!(dure_row.providers[0].provider, "claude");
        assert_eq!(dure_row.providers[1].provider, "codex");
        // 5 files in dure Claude (conv-old, conv-old-wt, agent-h1, conv-protected, conv-recent)
        // + 2 Codex files (plain `.jsonl` and compressed `.jsonl.zst` of the same conversation).
        // memory/MEMORY.md excluded!
        assert_eq!(dure_row.file_count, 7);
        assert_eq!(dure_row.providers[1].file_count, 2);
        assert_eq!(dure_row.providers[1].old_conversation_count, 1);
        // Old conversations in dure: conv-old, conv-old-wt (with helper), and codex_uuid = 3.
        // conv-protected (30d old but protected) and conv-recent (3d old) are NOT old.
        assert_eq!(dure_row.old_conversation_count, 3);
        assert!(dure_row.helper_bytes >= 32_768);
        assert!(dure_row.old_bytes < dure_row.total_bytes);

        let tools_row = &snapshot.projects[1];
        assert_eq!(tools_row.providers.len(), 2);
        assert_eq!(tools_row.old_conversation_count, 2);

        let other = snapshot.other.as_ref().expect("unregistered folders exist");
        assert_eq!(other.file_count, 2);
        assert_eq!(other.old_conversation_count, 2);

        assert_eq!(
            snapshot.providers_without_cleanup,
            vec!["codex", "antigravity", "pi"]
        );

        // Project filter keeps only `tools` and clears `other`.
        let filtered = filter_snapshot_for_project(snapshot.clone(), "tools");
        assert_eq!(filtered.projects.len(), 1);
        assert_eq!(filtered.projects[0].project_id, "tools");
        assert!(filtered.other.is_none());
        assert_eq!(filtered.total_bytes, tools_row.total_bytes);
        assert_eq!(
            filtered.providers_without_cleanup,
            vec!["antigravity", "pi"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_inside_provider_roots_are_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let secret = dir.path().join("outside-secret.jsonl");
        let now_secs = 1_800_000_000u64;
        write_dated_file(&secret, 65_536, 20, now_secs);
        let proj_dir = home.join(".claude/projects/-proj");
        fs::create_dir_all(&proj_dir).unwrap();
        std::os::unix::fs::symlink(&secret, proj_dir.join("linked.jsonl")).unwrap();

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let empty = TestInventory::default();
        let view = empty.as_view();
        let snapshot = measure_conversations(
            &roots,
            &retention,
            &[],
            &view,
            i64::try_from(now_secs).unwrap() * 1000,
            || false,
        );
        assert_eq!(snapshot.total_bytes, 0);
        assert_eq!(snapshot.file_count, 0);
    }

    #[cfg(unix)]
    #[test]
    fn shared_antigravity_account_symlinks_are_not_double_counted_and_gemini_cli_home_uses_dot_gemini()
     {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let custom_gemini_root = dir.path().join("custom-gemini-root");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();
        let now_secs = 1_800_000_000u64;

        // Default Antigravity conversation + a shared account whose folders
        // symlink to the default `~/.gemini/antigravity-cli/*` directories.
        let default_agy = home.join(".gemini/antigravity-cli");
        write_dated_file(
            &default_agy.join("brain/agy-shared/.system_generated/logs/transcript.jsonl"),
            16_384,
            20,
            now_secs,
        );
        write_dated_file(
            &default_agy.join("conversations/agy-shared.pb"),
            8_192,
            20,
            now_secs,
        );
        write_dated_file(
            &default_agy.join("annotations/agy-shared.pbtxt"),
            4_096,
            20,
            now_secs,
        );
        let shared_acct_agy = dure.join("accounts/antigravity-work/.gemini/antigravity-cli");
        fs::create_dir_all(&shared_acct_agy).unwrap();
        for folder in ["brain", "conversations", "annotations"] {
            std::os::unix::fs::symlink(default_agy.join(folder), shared_acct_agy.join(folder))
                .unwrap();
        }

        // GEMINI_CLI_HOME points to the parent home root, so Gemini files live
        // under `$GEMINI_CLI_HOME/.gemini/`.
        let gemini_dot = custom_gemini_root.join(".gemini");
        fs::create_dir_all(gemini_dot.join("tmp/slug-app/chats")).unwrap();
        fs::write(
            gemini_dot.join("settings.json"),
            r#"{"general":{"sessionRetention":{"enabled":true,"maxAge":"7d"}}}"#,
        )
        .unwrap();
        fs::write(
            gemini_dot.join("tmp/slug-app/.project_root"),
            repo.to_str().unwrap(),
        )
        .unwrap();
        write_dated_file(
            &gemini_dot.join("tmp/slug-app/chats/session-1.json"),
            8_192,
            20,
            now_secs,
        );
        // Symlinked chats folder inside Gemini tmp must be skipped.
        let outside_chats = dir.path().join("outside-chats");
        write_dated_file(&outside_chats.join("secret.json"), 65_536, 20, now_secs);
        fs::create_dir_all(gemini_dot.join("tmp/slug-link")).unwrap();
        std::os::unix::fs::symlink(&outside_chats, gemini_dot.join("tmp/slug-link/chats")).unwrap();

        let roots = ConversationRoots::resolve(&home, &dure, |name| {
            (name == "GEMINI_CLI_HOME").then(|| custom_gemini_root.as_os_str().to_owned())
        });
        let retention = read_retention(&roots);
        assert!(retention.gemini.present);
        assert_eq!(retention.gemini.max_age.as_deref(), Some("7d"));

        let mut inventory = TestInventory::default();
        inventory
            .conversation_projects
            .insert(("antigravity".into(), "agy-shared".into()), "app".into());

        let view = inventory.as_view();
        let snapshot = measure_conversations(
            &roots,
            &retention,
            &[project_root("app", "app", repo)],
            &view,
            i64::try_from(now_secs).unwrap() * 1000,
            || false,
        );
        assert_eq!(snapshot.projects.len(), 1);
        assert!(snapshot.other.is_none());
        let app = &snapshot.projects[0];
        let agy = app
            .providers
            .iter()
            .find(|p| p.provider == "antigravity")
            .expect("antigravity measured");
        assert_eq!(
            agy.file_count, 3,
            "shared account symlinks must not double-count Antigravity files"
        );
        assert_eq!(agy.old_conversation_count, 1);
        let gemini = app
            .providers
            .iter()
            .find(|p| p.provider == "gemini")
            .expect("gemini measured under GEMINI_CLI_HOME/.gemini");
        assert_eq!(
            gemini.file_count, 1,
            "symlinked chats directory must not be followed"
        );
    }

    #[test]
    fn deep_branch_does_not_abort_sibling_directories() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let now_secs = 1_800_000_000u64;

        // Build one Codex branch deeper than depth 4 alongside valid sibling branches.
        write_dated_file(
            &home.join(".codex/sessions/a/b/c/d/e/f/too-deep.jsonl"),
            4_096,
            20,
            now_secs,
        );
        write_dated_file(
            &home.join(".codex/sessions/2025/01/01/rollout-a.jsonl"),
            8_192,
            20,
            now_secs,
        );
        write_dated_file(
            &home.join(".codex/sessions/2026/12/01/rollout-b.jsonl"),
            8_192,
            20,
            now_secs,
        );

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let empty = TestInventory::default();
        let view = empty.as_view();
        let snapshot = measure_conversations(
            &roots,
            &retention,
            &[],
            &view,
            i64::try_from(now_secs).unwrap() * 1000,
            || false,
        );
        assert_eq!(snapshot.file_count, 2);
    }

    #[test]
    fn removes_only_old_unprotected_bundles_of_selected_project_across_all_providers() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo_a = dir.path().join("work/dure");
        let repo_b = dir.path().join("work/tools");
        fs::create_dir_all(&repo_a).unwrap();
        fs::create_dir_all(&repo_b).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;

        // Claude for `dure`: old main + old worktree bundle with helper subdir,
        // recent bundle, protected old bundle, `memory/`, and unrelated non-UUID dir.
        let key_a = claude_project_key(repo_a.to_str().unwrap());
        let wt_key = format!("{key_a}--worktrees-old");
        let claude_old = home.join(format!(".claude/projects/{key_a}/conv-old.jsonl"));
        let claude_wt_file = home.join(format!(".claude/projects/{wt_key}/conv-wt.jsonl"));
        let claude_wt_helper = home.join(format!(
            ".claude/projects/{wt_key}/conv-wt/subagents/agent-1.jsonl"
        ));
        let claude_recent = home.join(format!(".claude/projects/{key_a}/conv-recent.jsonl"));
        let claude_protected = home.join(format!(".claude/projects/{key_a}/conv-protected.jsonl"));
        let claude_memory = home.join(format!(".claude/projects/{key_a}/memory/MEMORY.md"));
        let claude_custom_dir_file = home.join(format!(".claude/projects/{key_a}/notes/keep.txt"));
        let claude_other_folder = home.join(".claude/projects/-unregistered/ext.jsonl");

        write_dated_file(&claude_old, 16_384, 20, now_secs);
        write_dated_file(&claude_wt_file, 8_192, 25, now_secs);
        write_dated_file(&claude_wt_helper, 16_384, 25, now_secs);
        write_dated_file(&claude_recent, 8_192, 3, now_secs);
        write_dated_file(&claude_protected, 8_192, 30, now_secs);
        write_dated_file(&claude_memory, 4_096, 40, now_secs);
        write_dated_file(&claude_custom_dir_file, 4_096, 40, now_secs);
        write_dated_file(&claude_other_folder, 8_192, 30, now_secs);

        // Codex for `dure`: old rollout `.jsonl` + `.jsonl.zst`, plus external in `other`.
        let codex_uuid = "019a0b1c-2d3e-7f40-8123-456789abcdef";
        let codex_plain = home.join(format!(
            ".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{codex_uuid}.jsonl"
        ));
        let codex_zst = home.join(format!(
            ".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{codex_uuid}.jsonl.zst"
        ));
        let codex_other = home.join(".codex/archived_sessions/rollout-external.jsonl");
        write_dated_file(&codex_plain, 8_192, 20, now_secs);
        write_dated_file(&codex_zst, 4_096, 20, now_secs);
        write_dated_file(&codex_other, 8_192, 20, now_secs);

        // Antigravity for `dure` (removed) and `tools` (untouched).
        let agy_dure_log = home
            .join(".gemini/antigravity-cli/brain/agy-dure/.system_generated/logs/transcript.jsonl");
        let agy_dure_pb = home.join(".gemini/antigravity-cli/conversations/agy-dure.pb");
        let agy_dure_ann = home.join(".gemini/antigravity-cli/annotations/agy-dure.pbtxt");
        let agy_tools_pb = home.join(".gemini/antigravity-cli/conversations/agy-tools.pb");
        write_dated_file(&agy_dure_log, 16_384, 20, now_secs);
        write_dated_file(&agy_dure_pb, 8_192, 20, now_secs);
        write_dated_file(&agy_dure_ann, 4_096, 20, now_secs);
        write_dated_file(&agy_tools_pb, 8_192, 20, now_secs);

        // Gemini for `dure`: measured for total size only, never marked old or
        // removed because its filename does not carry its full `sessionId`.
        let gemini_slug = home.join(".gemini/tmp/slug-dure");
        fs::create_dir_all(gemini_slug.join("chats")).unwrap();
        let gemini_marker = gemini_slug.join(".project_root");
        fs::write(&gemini_marker, repo_a.to_str().unwrap()).unwrap();
        let gemini_old = gemini_slug.join("chats/session-2026-12-01T10-00-deadbeef.json");
        write_dated_file(&gemini_old, 8_192, 20, now_secs);

        // Pi for `dure` (removed) and `tools` (untouched).
        let pi_a = home.join(format!(
            ".pi/agent/sessions/{}/2026-12-01_pi-a.jsonl",
            pi_project_directory_name(&repo_a)
        ));
        let pi_b = home.join(format!(
            ".pi/agent/sessions/{}/2026-12-01_pi-b.jsonl",
            pi_project_directory_name(&repo_b)
        ));
        write_dated_file(&pi_a, 8_192, 20, now_secs);
        write_dated_file(&pi_b, 8_192, 20, now_secs);

        let mut inventory = TestInventory::default();
        for (provider, id, project) in [
            ("claude", "conv-old", "dure"),
            ("claude", "conv-wt", "dure"),
            ("claude", "conv-recent", "dure"),
            ("claude", "conv-protected", "dure"),
            ("codex", codex_uuid, "dure"),
            ("antigravity", "agy-dure", "dure"),
            ("antigravity", "agy-tools", "tools"),
            ("pi", "pi-a", "dure"),
            ("pi", "pi-b", "tools"),
        ] {
            inventory
                .conversation_projects
                .insert((provider.into(), id.into()), project.into());
        }
        inventory
            .protected_conversations
            .insert(("claude".into(), "conv-protected".into()));

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let projects = vec![
            project_root("dure", "dure", repo_a),
            project_root("tools", "tools", repo_b),
        ];
        let view = inventory.as_view();
        let allowed = all_removable_providers();
        let candidates = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "dure",
            &allowed,
            now_ms,
            || false,
        )
        .bundles;
        assert_eq!(candidates.len(), 5);

        let protection = RemovalProtection {
            conversations: inventory.protected_conversations.clone(),
            ..Default::default()
        };
        let summary = remove_conversation_bundles(
            &candidates,
            &allowed,
            now_ms,
            16,
            Duration::from_secs(10),
            || Ok(protection.clone()),
            || false,
        )
        .unwrap();
        assert_eq!(summary.removed_conversations, 5);
        assert_eq!(summary.removed_files, 9);
        assert!(
            summary.freed_bytes
                >= 16_384 + 8_192 + 16_384 + 8_192 + 4_096 + 16_384 + 8_192 + 4_096 + 8_192
        );
        assert_eq!(summary.kept_conversations, 0);
        assert_eq!(summary.failed_conversations, 0);
        assert!(summary.errors.is_empty());

        // Selected project's old bundles are gone (including subdirectories).
        assert!(!claude_old.exists());
        assert!(!claude_wt_file.exists());
        assert!(!claude_wt_helper.exists());
        assert!(
            !home
                .join(format!(".claude/projects/{wt_key}/conv-wt"))
                .exists()
        );
        assert!(!codex_plain.exists());
        assert!(!codex_zst.exists());
        assert!(!agy_dure_log.exists());
        assert!(!home.join(".gemini/antigravity-cli/brain/agy-dure").exists());
        assert!(!agy_dure_pb.exists());
        assert!(!agy_dure_ann.exists());
        assert!(!pi_a.exists());

        // Gemini, recent, protected, memory, unrelated dir, marker, other project, and Other folders survive!
        assert!(gemini_old.exists());
        assert!(claude_recent.exists());
        assert!(claude_protected.exists());
        assert!(claude_memory.exists());
        assert!(claude_custom_dir_file.exists());
        assert!(claude_other_folder.exists());
        assert!(codex_other.exists());
        assert!(agy_tools_pb.exists());
        assert!(gemini_marker.exists());
        assert!(pi_b.exists());
    }

    #[test]
    fn live_rechecks_keep_bundles_modified_protected_locked_or_uninspected_after_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;
        let key = claude_project_key(repo.to_str().unwrap());

        let newly_protected = home.join(format!(".claude/projects/{key}/conv-now-live.jsonl"));
        let newly_touched = home.join(format!(".claude/projects/{key}/conv-touched.jsonl"));
        let uninspected_codex = home.join(
            ".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-019a0b1c-2d3e-7f40-8123-456789abcdef.jsonl",
        );
        let agy_locked_pb = home.join(".gemini/antigravity-cli/conversations/agy-locked.pb");
        let agy_locked_brain = home.join(
            ".gemini/antigravity-cli/brain/agy-locked/.system_generated/logs/transcript.jsonl",
        );

        write_dated_file(&newly_protected, 8_192, 20, now_secs);
        write_dated_file(&newly_touched, 8_192, 20, now_secs);
        write_dated_file(&uninspected_codex, 8_192, 20, now_secs);
        write_dated_file(&agy_locked_pb, 8_192, 20, now_secs);
        write_dated_file(&agy_locked_brain, 8_192, 20, now_secs);

        let mut inventory = TestInventory::default();
        for (provider, id) in [
            ("claude", "conv-now-live"),
            ("claude", "conv-touched"),
            ("codex", "019a0b1c-2d3e-7f40-8123-456789abcdef"),
            ("antigravity", "agy-locked"),
        ] {
            inventory
                .conversation_projects
                .insert((provider.into(), id.into()), "app".into());
        }

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let projects = vec![project_root("app", "app", repo)];
        let view = inventory.as_view();
        let allowed = all_removable_providers();
        let candidates = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "app",
            &allowed,
            now_ms,
            || false,
        )
        .bundles;
        assert_eq!(candidates.len(), 4);

        // Simulate races happening AFTER discovery and BEFORE deletion:
        // 1) `conv-touched.jsonl` gets updated to today.
        write_dated_file(&newly_touched, 8_192, 1, now_secs);
        // 2) `agy-locked` acquires an open Antigravity conversation lock.
        let lock_dir = home.join(".gemini/antigravity-cli/presence");
        fs::create_dir_all(&lock_dir).unwrap();
        let lock_file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_dir.join("agy-locked.lock"))
            .unwrap();
        fs2::FileExt::try_lock_exclusive(&lock_file).unwrap();
        // 3) `conv-now-live` becomes protected in fresh SQLite/Hmux, and `codex` has an uninspected live Hmux session.
        let mut protection = RemovalProtection::default();
        protection
            .conversations
            .insert(("claude".into(), "conv-now-live".into()));
        protection.uninspected_providers.insert("codex".into());

        let summary = remove_conversation_bundles(
            &candidates,
            &allowed,
            now_ms,
            16,
            Duration::from_secs(10),
            || Ok(protection.clone()),
            || false,
        )
        .unwrap();
        assert_eq!(summary.removed_conversations, 0);
        assert_eq!(summary.removed_files, 0);
        assert_eq!(summary.freed_bytes, 0);
        // 3 bundles kept for in-use/changed/locked; 1 skipped for unverified terminal.
        assert_eq!(summary.kept_conversations, 3);
        assert!(summary.unverified_terminals);
        assert_eq!(summary.failed_conversations, 0);

        assert!(newly_protected.exists());
        assert!(newly_touched.exists());
        assert!(uninspected_codex.exists());
        assert!(agy_locked_pb.exists());
        assert!(agy_locked_brain.exists());
        drop(lock_file);
    }

    #[cfg(unix)]
    #[test]
    fn removal_refuses_symlinks_planted_inside_a_bundle_before_delete() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;
        let key = claude_project_key(repo.to_str().unwrap());

        let conv_file = home.join(format!(".claude/projects/{key}/conv-race.jsonl"));
        let conv_sub = home.join(format!(
            ".claude/projects/{key}/conv-race/subagents/a.jsonl"
        ));
        let outside_secret = dir.path().join("outside-keep.txt");
        write_dated_file(&conv_file, 8_192, 20, now_secs);
        write_dated_file(&conv_sub, 8_192, 20, now_secs);
        write_dated_file(&outside_secret, 4_096, 30, now_secs);

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let projects = vec![project_root("app", "app", repo)];
        let mut inventory = TestInventory::default();
        inventory
            .conversation_projects
            .insert(("claude".into(), "conv-race".into()), "app".into());
        let view = inventory.as_view();
        let allowed = all_removable_providers();
        let candidates = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "app",
            &allowed,
            now_ms,
            || false,
        )
        .bundles;
        assert_eq!(candidates.len(), 1);

        // Plant a symlink inside the bundle directory after discovery.
        std::os::unix::fs::symlink(
            &outside_secret,
            home.join(format!(".claude/projects/{key}/conv-race/subagents/escape")),
        )
        .unwrap();

        let summary = remove_conversation_bundles(
            &candidates,
            &allowed,
            now_ms,
            16,
            Duration::from_secs(10),
            || Ok(RemovalProtection::default()),
            || false,
        )
        .unwrap();
        assert_eq!(summary.removed_conversations, 0);
        assert_eq!(summary.kept_conversations, 1);
        assert!(outside_secret.exists());
        assert!(conv_file.exists());
        assert!(conv_sub.exists());
    }

    #[test]
    fn codex_multibyte_filenames_do_not_panic_and_stopped_discovery_returns_empty() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;

        // Multi-byte UTF-8 filename where `stem.len() - 36` lands inside a
        // 3-byte Hangul character must not panic.
        let multibyte =
            home.join(".codex/sessions/2026/12/01/한글대화기록파일이름테스트1234567890.jsonl");
        write_dated_file(&multibyte, 4_096, 20, now_secs);

        let key = claude_project_key(repo.to_str().unwrap());
        write_dated_file(
            &home.join(format!(".claude/projects/{key}/old.jsonl")),
            8_192,
            20,
            now_secs,
        );

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let projects = vec![project_root("app", "app", repo)];
        let mut inventory = TestInventory::default();
        inventory
            .conversation_projects
            .insert(("claude".into(), "old".into()), "app".into());
        let view = inventory.as_view();

        let snapshot =
            measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);
        assert_eq!(snapshot.file_count, 2);

        // If `stopped()` triggers during discovery, zero bundles are emitted for removal.
        let allowed = all_removable_providers();
        let halted = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "app",
            &allowed,
            now_ms,
            || true,
        );
        assert!(halted.stopped_early);
        assert!(halted.bundles.is_empty());
    }

    #[test]
    fn gemini_real_session_filename_is_never_counted_old_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;

        // Real Gemini CLI session file: filename carries timestamp + short hash,
        // while Dure protects the full `sessionId` stored inside the JSON body.
        let gemini_slug = home.join(".gemini/tmp/slug-app");
        fs::create_dir_all(gemini_slug.join("chats")).unwrap();
        fs::write(gemini_slug.join(".project_root"), repo.to_str().unwrap()).unwrap();
        let chat = gemini_slug.join("chats/session-2026-12-01T10-00-1a2b3c4d.json");
        fs::write(
            &chat,
            r#"{"sessionId":"1a2b3c4d-5678-90ab-cdef-1234567890ab","messages":[]}"#,
        )
        .unwrap();
        let old_time = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
        OpenOptions::new()
            .write(true)
            .open(&chat)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old_time))
            .unwrap();

        let mut inventory = TestInventory::default();
        inventory.protected_conversations.insert((
            "gemini".into(),
            "1a2b3c4d-5678-90ab-cdef-1234567890ab".into(),
        ));

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let projects = vec![project_root("app", "app", repo)];
        let view = inventory.as_view();

        let snapshot =
            measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);
        assert_eq!(snapshot.projects.len(), 1);
        assert_eq!(snapshot.projects[0].file_count, 1);
        assert!(snapshot.projects[0].total_bytes > 0);
        assert_eq!(snapshot.projects[0].old_bytes, 0);
        assert_eq!(snapshot.projects[0].old_conversation_count, 0);

        let mut allowed = all_removable_providers();
        allowed.insert("gemini".into());
        let candidates = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "app",
            &allowed,
            now_ms,
            || false,
        )
        .bundles;
        assert!(candidates.is_empty());
        assert!(chat.exists());
    }

    #[test]
    fn lossy_claude_and_pi_folder_names_never_attribute_or_remove_another_folders_conversations() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let dot_repo = dir.path().join("work/my.app");
        let dash_repo = dir.path().join("work/my-app");
        let korean_repo = dir.path().join("work/프로젝트");
        let other_korean_repo = dir.path().join("work/비밀폴더");
        fs::create_dir_all(&dot_repo).unwrap();
        fs::create_dir_all(&dash_repo).unwrap();
        fs::create_dir_all(&korean_repo).unwrap();
        fs::create_dir_all(&other_korean_repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;

        // Verify the underlying encodings truly collide.
        let shared_claude_key = claude_project_key(dot_repo.to_str().unwrap());
        assert_eq!(
            shared_claude_key,
            claude_project_key(dash_repo.to_str().unwrap())
        );
        let shared_korean_key = claude_project_key(korean_repo.to_str().unwrap());
        assert_eq!(
            shared_korean_key,
            claude_project_key(other_korean_repo.to_str().unwrap())
        );

        let dash_claude = home.join(format!(
            ".claude/projects/{shared_claude_key}/conv-dash.jsonl"
        ));
        let external_claude = home.join(format!(
            ".claude/projects/{shared_claude_key}/conv-external.jsonl"
        ));
        let other_korean_claude = home.join(format!(
            ".claude/projects/{shared_korean_key}/conv-secret-korean.jsonl"
        ));
        let shared_pi_dir = pi_project_directory_name(&dash_repo);
        let dash_pi = home.join(format!(
            ".pi/agent/sessions/{shared_pi_dir}/2026-12-01_pi-dash.jsonl"
        ));
        let external_pi = home.join(format!(
            ".pi/agent/sessions/{shared_pi_dir}/2026-12-01_pi-external.jsonl"
        ));

        write_dated_file(&dash_claude, 8_192, 20, now_secs);
        write_dated_file(&external_claude, 8_192, 20, now_secs);
        write_dated_file(&other_korean_claude, 8_192, 20, now_secs);
        write_dated_file(&dash_pi, 8_192, 20, now_secs);
        write_dated_file(&external_pi, 8_192, 20, now_secs);

        // Dure only recorded `conv-dash` and `pi-dash` under `my-dash`.
        let mut inventory = TestInventory::default();
        inventory
            .conversation_projects
            .insert(("claude".into(), "conv-dash".into()), "my-dash".into());
        inventory
            .conversation_projects
            .insert(("pi".into(), "pi-dash".into()), "my-dash".into());

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        // List `my-dot` and `korean-a` BEFORE `my-dash`.
        let projects = vec![
            project_root("my-dot", "my.app", dot_repo),
            project_root("korean-a", "프로젝트", korean_repo),
            project_root("my-dash", "my-app", dash_repo),
        ];
        let view = inventory.as_view();
        let snapshot =
            measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);

        // Only `my-dash` gets its recorded conversations; `my-dot` and `korean-a`
        // get none, and every unrecorded conversation goes to Other folders.
        assert_eq!(snapshot.projects.len(), 1);
        assert_eq!(snapshot.projects[0].project_id, "my-dash");
        assert_eq!(snapshot.projects[0].file_count, 2);
        assert_eq!(snapshot.projects[0].old_conversation_count, 2);
        let other = snapshot
            .other
            .as_ref()
            .expect("unrecorded conversations count as Other folders");
        assert_eq!(other.file_count, 3);

        let allowed = all_removable_providers();
        // Removing `my-dot` or `korean-a` touches nothing.
        assert!(
            collect_project_old_conversations(
                &roots,
                &projects,
                &view,
                "my-dot",
                &allowed,
                now_ms,
                || false,
            )
            .bundles
            .is_empty()
        );
        assert!(
            collect_project_old_conversations(
                &roots,
                &projects,
                &view,
                "korean-a",
                &allowed,
                now_ms,
                || false,
            )
            .bundles
            .is_empty()
        );

        // Removing `my-dash` removes ONLY its recorded conversations, keeping
        // unrecorded files in the same lossy folders untouched.
        let candidates = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "my-dash",
            &allowed,
            now_ms,
            || false,
        )
        .bundles;
        assert_eq!(candidates.len(), 2);
        let summary = remove_conversation_bundles(
            &candidates,
            &allowed,
            now_ms,
            16,
            Duration::from_secs(10),
            || Ok(RemovalProtection::default()),
            || false,
        )
        .unwrap();
        assert_eq!(summary.removed_conversations, 2);
        assert!(!dash_claude.exists());
        assert!(!dash_pi.exists());
        assert!(external_claude.exists());
        assert!(other_korean_claude.exists());
        assert!(external_pi.exists());
    }

    #[test]
    fn nested_project_own_root_beats_outer_project_regardless_of_order() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let outer_root = dir.path().join("repo");
        let inner_root = outer_root.join("packages/web");
        fs::create_dir_all(&inner_root).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;

        // Gemini chat whose `.project_root` is the nested project's own root.
        let gemini_slug = home.join(".gemini/tmp/slug-inner");
        fs::create_dir_all(gemini_slug.join("chats")).unwrap();
        fs::write(
            gemini_slug.join(".project_root"),
            inner_root.to_str().unwrap(),
        )
        .unwrap();
        write_dated_file(
            &gemini_slug.join("chats/session-2026-12-01T10-00-aaaa1111.json"),
            8_192,
            20,
            now_secs,
        );

        // Outer project is listed FIRST and even has `inner_root` in its
        // historical `inventory.project_roots`. Inner project's own root must win!
        let mut inventory = TestInventory::default();
        inventory.project_roots.insert(
            "outer".into(),
            vec![inner_root.to_string_lossy().into_owned()],
        );

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let projects = vec![
            project_root("outer", "Outer", outer_root.clone()),
            project_root("inner", "Inner", inner_root.clone()),
        ];
        let view = inventory.as_view();
        let snapshot =
            measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);
        assert_eq!(snapshot.projects.len(), 1);
        assert_eq!(snapshot.projects[0].project_id, "inner");
        assert!(snapshot.other.is_none());

        // Two distinct projects registered at the exact same root are ambiguous
        // and count under Other folders instead of going to whichever came first.
        let duplicate_projects = vec![
            project_root("first", "First", inner_root.clone()),
            project_root("second", "Second", inner_root),
        ];
        let ambiguous = measure_conversations(
            &roots,
            &retention,
            &duplicate_projects,
            &view,
            now_ms,
            || false,
        );
        assert!(ambiguous.projects.is_empty());
        assert_eq!(ambiguous.other.as_ref().unwrap().file_count, 1);
    }

    #[test]
    fn removal_refreshes_protection_mid_batch_and_keeps_newly_resumed_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;
        let key = claude_project_key(repo.to_str().unwrap());

        let first = home.join(format!(".claude/projects/{key}/conv-1.jsonl"));
        let second = home.join(format!(".claude/projects/{key}/conv-2.jsonl"));
        let third = home.join(format!(".claude/projects/{key}/conv-3.jsonl"));
        write_dated_file(&first, 8_192, 20, now_secs);
        write_dated_file(&second, 8_192, 20, now_secs);
        write_dated_file(&third, 8_192, 20, now_secs);

        let mut inventory = TestInventory::default();
        for id in ["conv-1", "conv-2", "conv-3"] {
            inventory
                .conversation_projects
                .insert(("claude".into(), id.into()), "app".into());
        }

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let projects = vec![project_root("app", "app", repo)];
        let view = inventory.as_view();
        let allowed = all_removable_providers();
        let mut candidates = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "app",
            &allowed,
            now_ms,
            || false,
        )
        .bundles;
        candidates.sort_by(|left, right| left.conversation_id.cmp(&right.conversation_id));
        assert_eq!(candidates.len(), 3);

        // Simulate `conv-2` being resumed right after `conv-1` is removed, and
        // protection becoming unreadable before `conv-3` (must fail closed).
        let mut reads = 0usize;
        let result = remove_conversation_bundles(
            &candidates,
            &allowed,
            now_ms,
            1,
            Duration::from_secs(60),
            || {
                reads += 1;
                match reads {
                    1 => Ok(RemovalProtection::default()),
                    2 => {
                        let mut p = RemovalProtection::default();
                        p.conversations.insert(("claude".into(), "conv-2".into()));
                        Ok(p)
                    }
                    _ => Err("hmux catalog unreadable".into()),
                }
            },
            || false,
        );
        assert!(
            result.is_err(),
            "unreadable protection mid-batch must stop fail-closed"
        );
        assert_eq!(reads, 3);
        assert!(!first.exists(), "conv-1 was removed before conv-2 resumed");
        assert!(
            second.exists(),
            "conv-2 was kept after mid-batch protection refresh"
        );
        assert!(third.exists(), "conv-3 was untouched after refresh error");
    }

    #[test]
    fn unreadable_or_epoch_mtime_is_never_counted_old_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;
        let cutoff = old_conversation_cutoff_secs(now_ms);

        // Unreadable mtime (`Err`) and epoch 0 (`UNIX_EPOCH`) must mean "keep".
        assert_eq!(
            mtime_secs_from_result(Err(std::io::Error::other("unsupported"))),
            None
        );
        assert_eq!(mtime_secs_from_result(Ok(UNIX_EPOCH)), None);
        assert!(!is_older_than_cutoff(None, cutoff));
        let mut stats = BundleStats::default();
        stats.add_file(4_096, Some(cutoff - 10), false);
        stats.add_file(4_096, None, false);
        assert!(
            !stats.is_older_than(cutoff),
            "a single file with unknown mtime must keep the whole bundle"
        );

        // Real file on disk whose mtime is epoch 0 (1970-01-01T00:00:00Z).
        let key = claude_project_key(repo.to_str().unwrap());
        let epoch_file = home.join(format!(".claude/projects/{key}/conv-epoch.jsonl"));
        fs::create_dir_all(epoch_file.parent().unwrap()).unwrap();
        fs::write(&epoch_file, vec![b'x'; 8_192]).unwrap();
        OpenOptions::new()
            .write(true)
            .open(&epoch_file)
            .unwrap()
            .set_times(FileTimes::new().set_modified(UNIX_EPOCH))
            .unwrap();

        let mut inventory = TestInventory::default();
        inventory
            .conversation_projects
            .insert(("claude".into(), "conv-epoch".into()), "app".into());

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let projects = vec![project_root("app", "app", repo)];
        let view = inventory.as_view();
        let snapshot =
            measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);
        assert_eq!(snapshot.projects.len(), 1);
        assert_eq!(snapshot.projects[0].file_count, 1);
        assert_eq!(snapshot.projects[0].old_bytes, 0);
        assert_eq!(snapshot.projects[0].old_conversation_count, 0);

        let allowed = all_removable_providers();
        assert!(
            collect_project_old_conversations(
                &roots,
                &projects,
                &view,
                "app",
                &allowed,
                now_ms,
                || false,
            )
            .bundles
            .is_empty()
        );

        // Even if passed directly into removal verification, it must be kept.
        let forced = vec![RemovableConversationBundle {
            provider: "claude",
            conversation_id: "conv-epoch".into(),
            antigravity_state_roots: Vec::new(),
            artifacts: vec![BundleArtifact::File {
                path: epoch_file.clone(),
                allowed_root: roots.claude_projects[0].clone(),
            }],
        }];
        let summary = remove_conversation_bundles(
            &forced,
            &allowed,
            now_ms,
            16,
            Duration::from_secs(10),
            || Ok(RemovalProtection::default()),
            || false,
        )
        .unwrap();
        assert_eq!(summary.removed_conversations, 0);
        assert_eq!(summary.kept_conversations, 1);
        assert!(epoch_file.exists());
    }

    #[test]
    fn stop_time_anchors_14_day_cutoff_after_older_file_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;
        let key = claude_project_key(repo.to_str().unwrap());

        // Both files were last modified 21 days ago, but `conv-stopped-yesterday`
        // was only stopped 1 day ago (`dure stop --keep`) while `conv-stopped-20d`
        // was stopped 20 days ago.
        let recent_stop_file = home.join(format!(
            ".claude/projects/{key}/conv-stopped-yesterday.jsonl"
        ));
        let old_stop_file = home.join(format!(".claude/projects/{key}/conv-stopped-20d.jsonl"));
        write_dated_file(&recent_stop_file, 8_192, 21, now_secs);
        write_dated_file(&old_stop_file, 8_192, 21, now_secs);

        let mut inventory = TestInventory::default();
        inventory.conversation_projects.insert(
            ("claude".into(), "conv-stopped-yesterday".into()),
            "app".into(),
        );
        inventory
            .conversation_projects
            .insert(("claude".into(), "conv-stopped-20d".into()), "app".into());
        inventory.conversation_ended_at_ms.insert(
            ("claude".into(), "conv-stopped-yesterday".into()),
            now_ms - 86_400 * 1000,
        );
        inventory.conversation_ended_at_ms.insert(
            ("claude".into(), "conv-stopped-20d".into()),
            now_ms - 20 * 86_400 * 1000,
        );

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let projects = vec![project_root("app", "app", repo)];
        let view = inventory.as_view();

        let snapshot =
            measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);
        assert_eq!(snapshot.projects[0].file_count, 2);
        assert_eq!(snapshot.projects[0].old_conversation_count, 1);

        let allowed = all_removable_providers();
        let candidates = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "app",
            &allowed,
            now_ms,
            || false,
        )
        .bundles;
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].conversation_id, "conv-stopped-20d");
    }

    #[test]
    fn live_claude_session_files_protect_running_sessions_and_ignore_recycled_or_dead_pids() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let sessions = home.join(".claude/sessions");
        fs::create_dir_all(&sessions).unwrap();

        // Windows counts in steps of 100 nanoseconds from the year 1601 on.
        let live_start: u64 = if cfg!(windows) {
            133_944_736_000_000_000
        } else {
            1_750_000_000_000_000
        };
        let live_label = crate::claude_live_session::proc_start_label(live_start).unwrap();
        let other_label =
            crate::claude_live_session::proc_start_label(live_start + 5_000_000_000).unwrap();

        // 1. Live PID with matching `procStart` -> protected.
        fs::write(
            sessions.join("1001.json"),
            format!(r#"{{"pid":1001,"sessionId":"conv-live","procStart":"{live_label}"}}"#),
        )
        .unwrap();
        // 2. Live PID with Claude 2.1.220 trailing `}` -> still protected.
        fs::write(
            sessions.join("1002.json"),
            format!(
                r#"{{"pid":1002,"sessionId":"conv-trailing-brace","procStart":"{live_label}"}}}}"#
            ),
        )
        .unwrap();
        // 3. Recycled PID (`procStart` differs) -> NOT protected.
        fs::write(
            sessions.join("1003.json"),
            format!(r#"{{"pid":1003,"sessionId":"conv-recycled","procStart":"{other_label}"}}"#),
        )
        .unwrap();
        // 4. Dead PID -> NOT protected.
        fs::write(
            sessions.join("9999.json"),
            format!(r#"{{"pid":9999,"sessionId":"conv-dead","procStart":"{live_label}"}}"#),
        )
        .unwrap();
        // 5. Non-JSON `.key` file -> ignored.
        fs::write(sessions.join("1001.abc.key"), b"key-material").unwrap();

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let protection = live_claude_session_protection_with(&roots, |pid| match pid {
            1001..=1003 => Some(live_start),
            _ => None,
        });
        assert!(protection.is_in_use("claude", "conv-live"));
        assert!(protection.is_in_use("claude", "conv-trailing-brace"));
        assert!(!protection.is_protected("claude", "conv-recycled"));
        assert!(!protection.is_protected("claude", "conv-dead"));
        assert!(!protection.is_unverified("claude"));

        // Malformed file of a currently running PID fails closed on Claude.
        fs::write(sessions.join("1004.json"), b"{truncated").unwrap();
        let failed_closed = live_claude_session_protection_with(&roots, |pid| match pid {
            1001..=1004 => Some(live_start),
            _ => None,
        });
        assert!(failed_closed.is_unverified("claude"));
        assert!(!failed_closed.is_unverified("codex"));
    }

    #[test]
    fn parent_folder_in_extra_roots_is_never_attributed_to_child_project() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let parent_dir = dir.path().join("work");
        let project_dir = parent_dir.join("dure");
        let worktree_dir = dir.path().join("dure-wt-1");
        fs::create_dir_all(&project_dir).unwrap();
        fs::create_dir_all(&worktree_dir).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;

        // Gemini chat in parent folder `/work` (above `/work/dure`).
        let slug_parent = home.join(".gemini/tmp/slug-parent");
        fs::create_dir_all(slug_parent.join("chats")).unwrap();
        fs::write(
            slug_parent.join(".project_root"),
            parent_dir.to_str().unwrap(),
        )
        .unwrap();
        write_dated_file(
            &slug_parent.join("chats/session-parent.json"),
            8_192,
            20,
            now_secs,
        );

        // Gemini chat in Dure-created worktree `/dure-wt-1`.
        let slug_wt = home.join(".gemini/tmp/slug-wt");
        fs::create_dir_all(slug_wt.join("chats")).unwrap();
        fs::write(
            slug_wt.join(".project_root"),
            worktree_dir.to_str().unwrap(),
        )
        .unwrap();
        write_dated_file(&slug_wt.join("chats/session-wt.json"), 8_192, 20, now_secs);

        let mut inventory = TestInventory::default();
        // Even if a parent path is handed to `ProjectIndex`, it must be rejected.
        inventory.project_roots.insert(
            "dure".into(),
            vec![
                parent_dir.to_string_lossy().into_owned(),
                worktree_dir.to_string_lossy().into_owned(),
            ],
        );

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let projects = vec![project_root("dure", "dure", project_dir)];
        let view = inventory.as_view();
        let snapshot =
            measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);

        assert_eq!(snapshot.projects.len(), 1);
        assert_eq!(snapshot.projects[0].project_id, "dure");
        assert_eq!(
            snapshot.projects[0].file_count, 1,
            "only the worktree belongs to dure; the parent folder must not"
        );
        assert_eq!(
            snapshot
                .other
                .as_ref()
                .expect("parent goes to other")
                .file_count,
            1
        );
    }

    #[test]
    fn unverified_terminal_sets_unverified_terminals_without_claiming_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;
        let key = claude_project_key(repo.to_str().unwrap());
        let old_file = home.join(format!(".claude/projects/{key}/conv-1.jsonl"));
        write_dated_file(&old_file, 8_192, 20, now_secs);

        let mut inventory = TestInventory::default();
        inventory
            .conversation_projects
            .insert(("claude".into(), "conv-1".into()), "app".into());

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let projects = vec![project_root("app", "app", repo)];
        let view = inventory.as_view();
        let allowed = all_removable_providers();
        let candidates = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "app",
            &allowed,
            now_ms,
            || false,
        )
        .bundles;
        assert_eq!(candidates.len(), 1);

        let protection = RemovalProtection {
            protect_all: true,
            ..Default::default()
        };
        let summary = remove_conversation_bundles(
            &candidates,
            &allowed,
            now_ms,
            16,
            Duration::from_secs(10),
            || Ok(protection.clone()),
            || false,
        )
        .unwrap();
        assert_eq!(summary.removed_conversations, 0);
        assert_eq!(summary.kept_conversations, 0);
        assert!(summary.unverified_terminals);
        assert!(old_file.exists());
    }

    #[test]
    #[ignore = "real-size ~50,000 files benchmark; run explicitly on the build VM"]
    fn real_size_50k_files_measure_and_remove_benchmark() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        fs::create_dir_all(&repo).unwrap();

        let now_secs = 1_800_000_000u64;
        let now_ms = i64::try_from(now_secs).unwrap() * 1000;
        let old_time = UNIX_EPOCH + Duration::from_secs(now_secs.saturating_sub(20 * 86_400));
        let key = claude_project_key(repo.to_str().unwrap());
        let project_dir = home.join(format!(".claude/projects/{key}"));
        fs::create_dir_all(&project_dir).unwrap();

        // 5,000 conversations × 10 files each (1 main .jsonl + 9 subagent files) = 50,000 files.
        let mut inventory = TestInventory::default();
        let setup_start = Instant::now();
        for c in 0..5_000u32 {
            let conv_id = format!("00000000-0000-4000-8000-{c:012}");
            let main_path = project_dir.join(format!("{conv_id}.jsonl"));
            let file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&main_path)
                .unwrap();
            file.set_times(FileTimes::new().set_modified(old_time))
                .unwrap();
            let sub_dir = project_dir.join(&conv_id).join("subagents");
            fs::create_dir_all(&sub_dir).unwrap();
            for s in 0..9u32 {
                let sub_path = sub_dir.join(format!("agent-{s}.jsonl"));
                let sf = OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(&sub_path)
                    .unwrap();
                sf.set_times(FileTimes::new().set_modified(old_time))
                    .unwrap();
            }
            inventory
                .conversation_projects
                .insert(("claude".into(), conv_id), "app".into());
        }
        let setup_ms = setup_start.elapsed().as_millis();

        let roots = ConversationRoots::resolve(&home, &dure, |_| None);
        let retention = read_retention(&roots);
        let projects = vec![project_root("app", "app", repo)];
        let view = inventory.as_view();

        let measure_start = Instant::now();
        let snapshot =
            measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);
        let measure_ms = measure_start.elapsed().as_millis();
        assert!(!snapshot.stopped_early);
        assert_eq!(snapshot.file_count, 50_000);
        assert_eq!(snapshot.old_conversation_count, 5_000);

        let allowed = all_removable_providers();
        let discover_start = Instant::now();
        let candidates = collect_project_old_conversations(
            &roots,
            &projects,
            &view,
            "app",
            &allowed,
            now_ms,
            || false,
        )
        .bundles;
        let discover_ms = discover_start.elapsed().as_millis();
        assert_eq!(candidates.len(), 5_000);

        let remove_start = Instant::now();
        let summary = remove_conversation_bundles(
            &candidates,
            &allowed,
            now_ms,
            32,
            Duration::from_secs(1),
            || Ok(live_claude_session_protection(&roots)),
            || false,
        )
        .unwrap();
        let remove_ms = remove_start.elapsed().as_millis();
        assert_eq!(summary.removed_conversations, 5_000);
        assert_eq!(summary.removed_files, 50_000);
        assert_eq!(summary.failed_conversations, 0);

        let remeasure_start = Instant::now();
        let after = measure_conversations(&roots, &retention, &projects, &view, now_ms, || false);
        let remeasure_ms = remeasure_start.elapsed().as_millis();
        assert_eq!(after.file_count, 0);

        eprintln!(
            "real_size_50k: setup={setup_ms}ms measure={measure_ms}ms discover={discover_ms}ms remove={remove_ms}ms remeasure={remeasure_ms}ms"
        );
    }

    #[cfg(unix)]
    #[test]
    fn managed_claude_account_sessions_overlay_symlink_does_not_block_claude_while_foreign_links_fail_closed()
     {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dure = dir.path().join("dure");
        let repo = dir.path().join("work/app");
        let default_sessions = home.join(".claude/sessions");
        let account_dir = dure.join("accounts/claude-work");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(home.join(".claude/projects")).unwrap();
        fs::create_dir_all(&account_dir).unwrap();
        // Overlay symlink created before `~/.claude/sessions` exists.
        symlink(&default_sessions, account_dir.join("sessions")).unwrap();

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let now_ms = i64::try_from(now_secs).unwrap() * 1_000;
        let key = claude_project_key(repo.to_str().unwrap());
        let old_file = home.join(format!(".claude/projects/{key}/old-conv.jsonl"));
        write_dated_file(&old_file, 8_192, 20, now_secs);

        let mut inventory = TestInventory::default();
        inventory
            .conversation_projects
            .insert(("claude".into(), "old-conv".into()), "app".into());
        let roots = ConversationRoots::resolve(&home, &dure, |_| None);

        // Dangling overlay link to absent `~/.claude/sessions` must not block measurement.
        let protection_absent = live_claude_session_protection_with(&roots, |_| None);
        assert!(!protection_absent.is_unverified("claude"));
        let snapshot_absent = measure_conversations(
            &roots,
            &read_retention(&roots),
            &[project_root("app", "app", repo.clone())],
            &inventory.as_view(),
            now_ms,
            || false,
        );
        assert_eq!(snapshot_absent.old_conversation_count, 1);

        // Once `~/.claude/sessions` exists with a live session, the managed
        // account's overlay symlink still succeeds and protects the live session.
        fs::create_dir_all(&default_sessions).unwrap();
        let live_start: u64 = 1_785_332_411_000_000;
        let live_label = crate::claude_live_session::proc_start_label(live_start).unwrap();
        fs::write(
            default_sessions.join("4242.json"),
            format!(r#"{{"pid":4242,"sessionId":"live-conv","procStart":"{live_label}"}}"#),
        )
        .unwrap();
        let protection_present = live_claude_session_protection_with(&roots, |pid| match pid {
            4242 => Some(live_start),
            _ => None,
        });
        assert!(!protection_present.is_unverified("claude"));
        assert!(protection_present.is_in_use("claude", "live-conv"));

        // A live PID entry with empty sessionId or mismatched pid fails closed.
        fs::write(
            default_sessions.join("5555.json"),
            r#"{"pid":5555,"sessionId":"   "}"#,
        )
        .unwrap();
        let empty_id = live_claude_session_protection_with(&roots, |pid| match pid {
            5555 => Some(live_start),
            _ => None,
        });
        assert!(empty_id.is_unverified("claude"));
        fs::remove_file(default_sessions.join("5555.json")).unwrap();

        fs::write(
            default_sessions.join("6666.json"),
            r#"{"pid":9999,"sessionId":"other"}"#,
        )
        .unwrap();
        let mismatched_pid = live_claude_session_protection_with(&roots, |pid| match pid {
            6666 => Some(live_start),
            _ => None,
        });
        assert!(mismatched_pid.is_unverified("claude"));
        fs::remove_file(default_sessions.join("6666.json")).unwrap();

        // An account `sessions` symlink pointing outside `<claude_config>/sessions` MUST fail closed.
        let foreign = dir.path().join("foreign-sessions");
        fs::create_dir_all(&foreign).unwrap();
        fs::remove_file(account_dir.join("sessions")).unwrap();
        symlink(&foreign, account_dir.join("sessions")).unwrap();
        let foreign_link = live_claude_session_protection_with(&roots, |_| None);
        assert!(foreign_link.is_unverified("claude"));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_and_canonical_project_root_tie_stays_ambiguous_in_other_folders() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real-app");
        let link = dir.path().join("link-app");
        fs::create_dir_all(&real).unwrap();
        symlink(&real, &link).unwrap();

        let projects = vec![
            project_root("via-link", "Via Link", link.clone()),
            project_root("via-real", "Via Real", real.clone()),
        ];
        let inventory = TestInventory::default();
        let index = ProjectIndex::build(&projects, &inventory.as_view());
        assert_eq!(index.project_for_cwd(&link), None);
        assert_eq!(index.project_for_cwd(&real), None);
    }
}
