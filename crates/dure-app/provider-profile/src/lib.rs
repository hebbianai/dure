// The backend's error output is discarded: see `left_undone`.
#![cfg_attr(not(test), deny(clippy::print_stderr))]

//! Native credential-only provider profiles.
//!
//! Reviewed state is projected from the canonical provider home while auth
//! remains private to each profile. See the credential-only switching design.

#[cfg(all(test, windows))]
mod moved_file_tests;
#[cfg(all(test, windows))]
mod windows_tests;
#[cfg(all(test, unix))]
use tempfile::TempDir as TrustRoot;
#[cfg(all(test, windows))]
use windows_tests::TrustRoot;

pub mod amp_login;
mod antigravity_trust;
pub mod claude_account_settings;
mod claude_file_lock;
pub mod claude_live_session;
pub mod claude_login;
pub mod claude_memory;
mod claude_permission_mode;
pub mod claude_settings;
mod claude_shapes;
mod claude_shared_state;
mod cloud_push;
mod cloud_use;
mod codex_sandbox;
mod codex_session_index;
mod codex_trust;
#[cfg(unix)]
#[path = "platform/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "platform/windows.rs"]
mod platform;

#[cfg(unix)]
mod conversation_files;
#[cfg(unix)]
mod conversation_projects;
#[cfg(unix)]
pub mod conversation_sharing;
#[cfg(windows)]
#[path = "conversation_sharing/windows.rs"]
pub mod conversation_sharing;
pub mod conversation_storage;
// The control plane's tests write their fixtures the same way.
#[cfg(all(test, unix))]
#[path = "../../control-plane/src/fixture_executable.rs"]
mod fixture_executable;
pub mod left_undone;
pub mod login_evidence;
pub mod login_usage;
pub mod project_accounts;
pub mod project_redaction;
pub mod regenerated_copy;
mod repository_grants;
pub mod resume_settings;
pub mod shared_project;
pub mod sign_in;
mod trust_file;
mod trust_grants;
mod trust_ledger;
mod trust_made;
#[cfg(test)]
mod trust_project_tests;
pub mod usage_check;
pub mod usage_scan;

pub use cloud_push::{
    CloudPushGrant, allow_cloud_push, cloud_push_allowed, cloud_push_grants, take_back_cloud_push,
};
pub use cloud_use::{
    CloudUseGrant, allow_cloud_use, cloud_use_allowed, cloud_use_answers, cloud_use_grants,
    decline_cloud_use, take_back_cloud_use,
};
pub use codex_sandbox::{codex_base_url, codex_sandboxed_by_settings};
pub use project_accounts::{
    MANUAL_MOVE_PERMIT_TTL_MS, ManualMovePermitTargetV1, ProjectAccountsManualMovePermitV1,
    ProjectAccountsStorageErrorV1, ProjectAccountsUnreadableFileV1, clear_project_accounts,
    has_any_project_accounts, list_project_accounts, project_accounts_dir, project_accounts_path,
    read_project_accounts, verify_manual_move_permit, write_manual_move_permit,
    write_project_accounts,
};
pub use project_redaction::{
    ProjectRedactionStorageErrorV1, clear_project_redaction, project_redaction_dir,
    project_redaction_path, read_project_redaction, write_project_redaction,
};
pub use trust_grants::{
    AnsweredPhone, FolderTrustGrant, ProjectTrust, TrustAnsweredOn, folder_trust_grants,
    grant_folder_trust, grant_project_trust, project_trust, shared_trust, take_back_folder_trust,
};
pub use trust_made::{end_made_trust, settle_made_trust, trust_made_folder};

/// Where a provider records the folders a person trusted at its prompt,
/// relative to its profile folder or home, and how to read that record.
struct WorkspaceTrustRecord {
    provider: &'static str,
    path: &'static str,
    /// The same in an account's folder, where that differs.
    account_path: &'static str,
    file: fn(&Path) -> trust_file::TrustFile<'_>,
    read: fn(&Path, &Path) -> Result<bool, String>,
    /// Adds a folder the person chose, given its canonical path.
    trust: fn(&Path, &str) -> Result<bool, String>,
    /// Whether exactly this folder is recorded, and how to take that out.
    lists: fn(&Path, &str) -> Result<bool, String>,
    untrust: fn(&Path, &str) -> Result<bool, String>,
    /// How to carry a trusted repository's trust to one of its linked
    /// worktrees, for a provider that asks again in each.
    carry: Option<CarryRepositoryTrust>,
}

/// Takes the record, the records in each of the person's homes, Dure's home, the
/// repository's main folder and the worktree.
type CarryRepositoryTrust = fn(&Path, &[PathBuf], &Path, &Path, &Path) -> Result<bool, String>;

/// Claude's project trust, read with the same bounded, owned-file reader as
/// managed profile preparation, and Antigravity's `trustedWorkspaces`.
const WORKSPACE_TRUST_RECORDS: &[WorkspaceTrustRecord] = &[
    WorkspaceTrustRecord {
        provider: "claude",
        path: ".claude.json",
        account_path: ".claude.json",
        file: claude_shared_state::settings_file,
        read: claude_shared_state::workspace_trusted,
        trust: claude_shared_state::trust_folder,
        lists: claude_shared_state::lists_folder,
        untrust: claude_shared_state::untrust_folder,
        // Claude Code 2.1.354 looks up a worktree's repository itself.
        carry: None,
    },
    WorkspaceTrustRecord {
        provider: "antigravity",
        path: ".gemini/antigravity-cli/settings.json",
        account_path: ".gemini/antigravity-cli/settings.json",
        file: antigravity_trust::settings_file,
        read: antigravity_trust::workspace_trusted,
        trust: antigravity_trust::trust_folder,
        lists: antigravity_trust::lists,
        untrust: antigravity_trust::untrust_folder,
        carry: Some(antigravity_trust::carry_repository_trust),
    },
    WorkspaceTrustRecord {
        provider: "codex",
        path: ".codex/config.toml",
        account_path: "config.toml",
        file: codex_trust::settings_file,
        read: codex_trust::workspace_trusted,
        trust: codex_trust::trust_folder,
        lists: codex_trust::lists,
        untrust: codex_trust::untrust_folder,
        // Codex 0.179.0 looks up a worktree's repository itself.
        carry: None,
    },
];

impl WorkspaceTrustRecord {
    /// This provider's records in the person's own home and in its accounts.
    fn files(&self, platform_home: &Path, accounts: &[PathBuf]) -> Vec<PathBuf> {
        let prefix = format!("{}-", self.provider);
        let own = accounts.iter().filter(|directory| {
            directory
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        });
        std::iter::once(platform_home)
            .chain(own.map(PathBuf::as_path))
            .map(|home| self.at(home))
            .collect()
    }

    /// This provider's record in `root`: an account's folder, named after the
    /// provider in the accounts folder, or else a home.
    fn at(&self, root: &Path) -> PathBuf {
        let name = root.file_name().and_then(|name| name.to_str());
        let is_account = name
            .and_then(|name| name.strip_prefix(self.provider))
            .is_some_and(|rest| rest.starts_with('-'))
            && root.parent().and_then(Path::file_name) == Some("accounts".as_ref());
        let path = if is_account {
            self.account_path
        } else {
            self.path
        };
        // Part by part, so that Windows has one kind of slash in it: a path
        // with both isn't taken for the real one (`trust_file::is_canonical`).
        dunce::simplified(root)
            .components()
            .chain(Path::new(path).components())
            .collect()
    }
}

fn account_folders(account_root: &Path) -> Result<Vec<PathBuf>, String> {
    let folders: Vec<PathBuf> = match std::fs::read_dir(account_root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries
            .and_then(|entries| entries.map(|entry| Ok(entry?.path())).collect())
            .map_err(|error| format!("accounts: {error}"))?,
    };
    // A leftover lock directory is not another login.
    #[cfg(windows)]
    let folders = folders
        .into_iter()
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .split_once('-')
                    .is_some_and(|(provider, _)| keeps_workspace_trust(provider))
            })
        })
        .collect();
    Ok(folders)
}

/// Whether `provider` keeps a folder-trust record Dure reads.
pub fn keeps_workspace_trust(provider: &str) -> bool {
    WORKSPACE_TRUST_RECORDS
        .iter()
        .any(|record| record.provider == provider)
}

/// `provider`'s recorded trust for `workspace` in its profile folder or home
/// `root`, or `None` when it keeps no record Dure reads. This never accepts a
/// trust prompt.
pub fn workspace_trusted(
    provider: &str,
    root: &Path,
    workspace: &Path,
) -> Option<Result<bool, String>> {
    WORKSPACE_TRUST_RECORDS
        .iter()
        .find(|record| record.provider == provider)
        .map(|record| (record.read)(&record.at(root), workspace))
}

/// Whether an answer to trust a folder can be written for `provider` in `root`.
/// A home where the provider has no record yet gets none, and one that links
/// its settings from elsewhere keeps them as they are.
pub fn takes_folder_trust(provider: &str, root: &Path) -> bool {
    WORKSPACE_TRUST_RECORDS
        .iter()
        .filter(|record| record.provider == provider)
        .any(|record| (record.file)(&record.at(root)).takes_edits())
}

/// Records `folder` as trusted by each provider above, in the person's own
/// home and in every account's. `folder` is a canonical path the person chose.
/// A home where the provider has no record yet gets none.
///
/// A record that can't be written is left as it is and named in the error; the
/// others are still written.
pub fn trust_project(dure_home: &Path, platform_home: &Path, folder: &Path) -> Result<(), String> {
    let platform_home = dunce::canonicalize(platform_home)
        .map_err(|error| format!("{}: {error}", platform_home.display()))?;
    let folder = dunce::simplified(folder)
        .to_str()
        .ok_or("the folder's path is not valid Unicode")?;
    let accounts = shared_accounts(dure_home)?;
    trust_project_in_homes(dure_home, &platform_home, folder, &accounts)
}

fn trust_project_in_homes(
    dure_home: &Path,
    platform_home: &Path,
    folder: &str,
    accounts: &[PathBuf],
) -> Result<(), String> {
    let account_root = dure_home.join("accounts");
    let mut refused = Vec::new();
    // Theirs from here on, also where Dure had copied it.
    if let Err(error) = antigravity_trust::release(dure_home, folder) {
        refused.push(error);
    }
    // One wait for all of Claude's files: a person can have many accounts.
    let deadline = Instant::now() + claude_shared_state::TRUST_WAIT;
    // Codex's accounts follow the person's home, which the app writes itself.
    let records = WORKSPACE_TRUST_RECORDS
        .iter()
        .filter(|record| record.provider != "codex");
    for record in records {
        // Everyone who writes Claude's records takes this lock.
        let _claude = if record.provider == "claude" && !accounts.is_empty() {
            match claude_shared_state::lock(&account_root) {
                Ok(lock) => Some(lock),
                Err(error) => {
                    refused.push(error);
                    continue;
                }
            }
        } else {
            None
        };
        for file in record.files(platform_home, accounts) {
            let written = if record.provider == "claude" {
                claude_shared_state::trust_folder_until(&file, folder, deadline)
            } else {
                (record.trust)(&file, folder)
            };
            if let Err(error) = written {
                refused.push(format!("{}: {error}", file.display()));
            }
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused.join("; "))
    }
}

/// Whether `provider` asks about each worktree of a repository it trusts.
pub fn asks_in_each_worktree(provider: &str) -> bool {
    WORKSPACE_TRUST_RECORDS
        .iter()
        .any(|record| record.provider == provider && record.carry.is_some())
}

/// The main folder of the repository `worktree` was made in for `project`,
/// when trust there lets `provider` start in `worktree`. None where the folder
/// is not sure to be the repository's checkout.
///
/// None also for the home folder and those above it, whose trust would cover
/// almost everything, as when a person adds a project. Who can write to the
/// folder is the caller's to check.
pub fn repository_to_trust(
    provider: &str,
    platform_home: &Path,
    project: &Path,
    worktree: &Path,
) -> Option<PathBuf> {
    let record = WORKSPACE_TRUST_RECORDS
        .iter()
        .find(|record| record.provider == provider)?;
    let resolve = |path: &Path| dunce::canonicalize(path).ok();
    let worktree = resolve(worktree)?;
    let repository = dure_git_checkout::main_checkout_of_worktree(&worktree, project)?;
    let covers = record.carry.is_none()
        || antigravity_trust::may_take_on_trust(&repository, &worktree).is_ok();
    (covers && !resolve(platform_home)?.starts_with(&repository)).then_some(repository)
}

/// Records `worktree` as trusted in `provider`'s own record in `root` when the
/// provider already trusts `repository` there, the main folder of the
/// repository that `worktree` is linked to. Says whether it wrote; an error
/// says why the record was left as it is. The trust is always the person's
/// own answer: a repository the record does not name gives none. Dure's home
/// keeps which entries are Dure's, for `prune_worktree_trust`.
pub fn carry_repository_trust(
    provider: &str,
    root: &Path,
    dure_home: &Path,
    platform_home: &Path,
    repository: &Path,
    worktree: &Path,
) -> Result<bool, String> {
    let Some((record, carry)) = WORKSPACE_TRUST_RECORDS
        .iter()
        .find(|record| record.provider == provider)
        .and_then(|record| Some((record, record.carry?)))
    else {
        return Ok(false);
    };
    if dunce::simplified(root) != dunce::simplified(platform_home) {
        require_multiple_accounts(provider)?;
    }
    let homes = record.files(platform_home, &shared_accounts(dure_home)?);
    carry(&record.at(root), &homes, dure_home, repository, worktree)
        .map_err(|error| format!("{}: {error}", record.path))
}

/// Records `folder` as trusted in `provider`'s record in `root` when the person
/// trusted it in another of their homes: their own or another account's. Says
/// whether it wrote. The copy goes when they take that trust back
/// (`prune_worktree_trust`), and one they take out themselves stays out. Only for a provider whose accounts each keep a list of
/// their own: Claude's records converge before a launch, and Codex's accounts
/// take theirs from the person's home.
pub fn carry_account_trust(
    provider: &str,
    root: &Path,
    dure_home: &Path,
    platform_home: &Path,
    folder: &Path,
) -> Result<bool, String> {
    let Some(record) = WORKSPACE_TRUST_RECORDS
        .iter()
        .find(|record| record.provider == provider && record.carry.is_some())
    else {
        return Ok(false);
    };
    if dunce::simplified(root) != dunce::simplified(platform_home) {
        require_multiple_accounts(provider)?;
    }
    let homes = record.files(platform_home, &shared_accounts(dure_home)?);
    antigravity_trust::carry_account_trust(&record.at(root), &homes, dure_home, folder)
        .map_err(|error| format!("{}: {error}", record.path))
}

/// The accounts that share trust with the person's own login: those of a
/// provider that can have several accounts here.
fn shared_accounts(dure_home: &Path) -> Result<Vec<PathBuf>, String> {
    let mut accounts = account_folders(&dure_home.join("accounts"))?;
    accounts.retain(|account| can_have_several_accounts(provider_of(account)));
    Ok(accounts)
}

/// The provider whose account the folder `account` is, by its name.
fn provider_of(account: &Path) -> &str {
    account
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.split_once('-'))
        .map_or("", |(provider, _)| provider)
}

/// Takes back the trust Dure carried to worktrees that are gone or replaced, the
/// trust it carried from where the person has taken it back since, and the trust
/// for folders it made whose agent or folder is gone. Never an
/// entry the person made. An entry that can't be taken back is named in the
/// error and tried again the next time.
pub fn prune_worktree_trust(dure_home: &Path, platform_home: &Path) -> Result<(), String> {
    let accounts = shared_accounts(dure_home)?;
    let homes: Vec<PathBuf> = WORKSPACE_TRUST_RECORDS
        .iter()
        .filter(|record| record.carry.is_some())
        .flat_map(|record| record.files(platform_home, &accounts))
        .collect();
    // First, so that copies of what it takes back go with it.
    let made = trust_made::prune_made_trust(dure_home, platform_home);
    antigravity_trust::prune_worktree_trust(dure_home, &homes)?;
    trust_grants::folder_trust_grants(dure_home, platform_home)?;
    made
}

mod codex_approvals;
#[cfg(test)]
mod codex_config_tests;
mod kept_settings;
#[cfg(test)]
mod kept_settings_tests;
mod linked_profile;
mod overlay_topology;
mod own_settings;
#[cfg(test)]
mod own_settings_tests;
#[cfg(test)]
mod refresh_tests;
mod unrefreshed;
pub use dure_provider_transcript as transcript;

/// The provider's own state directory for a resolved launch: the selected
/// account's profile, or the provider default under `HOME`. Antigravity keeps
/// its CLI state under `.gemini` in both cases.
pub fn provider_state_directory(
    provider_id: &dure_app::ProviderIdV1,
    resolved: Option<&Path>,
) -> Option<PathBuf> {
    let home = || std::env::var_os(transcript::person_home::VARIABLE).map(PathBuf::from);
    let account = resolved.map(Path::to_path_buf);
    if provider_id.as_str() == "antigravity" {
        return account.or_else(home).map(|root| root.join(".gemini"));
    }
    account.or_else(|| home().map(|root| root.join(format!(".{}", provider_id.as_str()))))
}

pub mod background_work;

mod app_home {
    pub const DIR_NAME: &str = ".dure";
    #[cfg(not(windows))]
    pub const LEGACY_DIR_NAME: &str = ".hebbian";
}

use codex_approvals::{Rewritten, made_in_the_account};
use dure_app::provider_credential_environment_policy_v1;
use dure_private_files::{
    Entry, FileId, create_private_directory, create_private_file, open_without_following,
    replace_file, unlink_folder,
};
use fs2::FileExt;
use hmux_runtime_contract::ProviderStateEnvironment;
use kept_settings::{SettingsFile, SettingsKeeper};
use left_undone::{LeftUndone, report};
pub use overlay_topology::{check_provider_profile_links, inspect_provider_profile_blocked_links};

/// Own entries in an account folder that block Dure's shared provider links
/// (`credential_overlay_wrong_type` or `credential_overlay_wrong_target`),
/// reported read-only so clients can disclose the conflict before suggesting
/// a stop (#3530).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlockedProfileLinks {
    pub check: &'static str,
    pub entries: Vec<String>,
    pub more: usize,
}
use platform::{FileGeneration, restrict_mode};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const CODEX_SHARED_DIRECTORIES: &[&str] = &[
    "attachments",
    "memories",
    "plugins",
    "rules",
    "sessions",
    "shell_snapshots",
    "skills",
    "vendor_imports",
];
const CODEX_SHARED_TOOLING_DIRECTORIES: &[&str] = &["packages/standalone"];
const CODEX_APPEND_FILES: &[&str] = &["history.jsonl", "session_index.jsonl"];
const CODEX_SPAWN_SYNC_FILES: &[&str] = &[
    ".codex-global-state.json",
    ".personality_migration",
    ".sandbox_migration",
    "config.toml",
    "hooks.json",
    "installation_id",
    "models_cache.json",
    "version.json",
];
const CLAUDE_SHARED_DIRECTORIES: &[&str] = &[
    "agents",
    "commands",
    "file-history",
    "hooks",
    "output-styles",
    "plans",
    "plugins",
    "projects",
    "rules",
    "session-env",
    "sessions",
    "shell-snapshots",
    "skills",
    "tasks",
];
const CLAUDE_APPEND_FILES: &[&str] = &["history.jsonl"];
const CLAUDE_SPAWN_SYNC_FILES: &[&str] = &["CLAUDE.md", "settings.json", "settings.local.json"];

pub struct OverlayPolicy {
    pub canonical_directory_name: &'static str,
    pub credential_file_name: &'static str,
    pub credential_label: &'static str,
    pub shared_directories: &'static [&'static str],
    pub shared_tooling_directories: &'static [&'static str],
    pub append_files: &'static [&'static str],
    pub spawn_sync_files: &'static [&'static str],
    /// The spawn-synced files a person's changes are saved in, and not the
    /// provider's caches and markers.
    settings_files: &'static [SettingsFile],
    /// The shared directory the provider fills with a copy of its own when
    /// it starts, which is set aside to make its link (#3866).
    regenerated_copy: Option<regenerated_copy::RegeneratedCopy>,
    /// Codex rewrites this append file by rename when deleting a named conversation.
    codex_session_index: Option<&'static str>,
}

impl OverlayPolicy {
    /// The names of the files a person's changes are saved in.
    pub fn settings_file_names(&self) -> Vec<&'static str> {
        self.settings_files.iter().map(|file| file.name).collect()
    }
}

pub struct PreparedProviderProfileLaunch {
    directory: PathBuf,
    directory_id: FileId,
    environment: ProviderStateEnvironment,
    unrefreshed: Option<Unrefreshed>,
}

impl PreparedProviderProfileLaunch {
    /// Set when the account starts with the settings files it had, the first
    /// time since they were last written.
    pub fn unrefreshed(&self) -> Option<Unrefreshed> {
        self.unrefreshed
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn directory_id(&self) -> FileId {
        self.directory_id
    }

    pub fn into_environment(self) -> ProviderStateEnvironment {
        self.environment
    }
}

const CODEX_OVERLAY_POLICY: OverlayPolicy = OverlayPolicy {
    canonical_directory_name: ".codex",
    credential_file_name: "auth.json",
    credential_label: "Codex",
    shared_directories: CODEX_SHARED_DIRECTORIES,
    shared_tooling_directories: CODEX_SHARED_TOOLING_DIRECTORIES,
    append_files: CODEX_APPEND_FILES,
    spawn_sync_files: CODEX_SPAWN_SYNC_FILES,
    settings_files: kept_settings::CODEX_FILES,
    regenerated_copy: Some(regenerated_copy::CODEX_SYSTEM_SKILLS),
    codex_session_index: Some("session_index.jsonl"),
};
const CLAUDE_OVERLAY_POLICY: OverlayPolicy = OverlayPolicy {
    canonical_directory_name: ".claude",
    credential_file_name: claude_login::CLAUDE_CREDENTIAL_FILE,
    credential_label: "Claude",
    shared_directories: CLAUDE_SHARED_DIRECTORIES,
    shared_tooling_directories: &[],
    append_files: CLAUDE_APPEND_FILES,
    spawn_sync_files: CLAUDE_SPAWN_SYNC_FILES,
    settings_files: kept_settings::CLAUDE_FILES,
    regenerated_copy: None,
    codex_session_index: None,
};
static OVERLAY_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);
const MAX_TRANSFER_CREDENTIAL_BYTES: u64 = 4 * 1024 * 1024;

pub fn reviewed_overlay_policy(provider: &str) -> Result<&'static OverlayPolicy, String> {
    match provider {
        "codex" => Ok(&CODEX_OVERLAY_POLICY),
        "claude" => Ok(&CLAUDE_OVERLAY_POLICY),
        _ => Err(typed_error(
            "remote_credential_overlay_unsupported",
            format!("{provider} has no reviewed remote overlay policy"),
        )),
    }
}

/// Read the single reviewed credential artifact for an outbound transfer.
///
/// The renderer never chooses a filename and never receives these bytes. The
/// local overlay is prepared first so its ordinary trust checks and permission
/// hardening run at the same boundary as a process launch.
pub fn read_profile_credential(
    provider: &str,
    home: &str,
    account_dir: &str,
) -> Result<(String, Vec<u8>), String> {
    read_profile_credential_with_codex_notify(provider, home, account_dir, None)
}

pub fn read_profile_credential_with_codex_notify(
    provider: &str,
    home: &str,
    account_dir: &str,
    codex_notify_command: Option<&str>,
) -> Result<(String, Vec<u8>), String> {
    require_multiple_accounts(provider)?;
    platform::may_send_sign_in()?;
    ensure_overlay_with_codex_notify(provider, home, account_dir, codex_notify_command)?;
    let policy = reviewed_overlay_policy(provider)?;
    let account_directory = resolve_account_directory(
        provider,
        home,
        Some("remote-credential-transfer"),
        Some(account_dir),
    )?
    .ok_or_else(|| typed_error("credential_reference_required", "profile is required"))?;
    let credential_path = account_directory.join(policy.credential_file_name);
    let credential = open_without_following(&credential_path, OpenOptions::new().read(true))
        .map_err(|error| {
            typed_error(
                "credential_transfer_unavailable",
                format!("open {} credential: {error}", policy.credential_label),
            )
        })?;
    let entry = Entry::of(&credential).map_err(|error| {
        typed_error(
            "credential_file_untrusted",
            format!("inspect {} credential: {error}", policy.credential_label),
        )
    })?;
    let metadata = entry.metadata();
    if !metadata.is_file() || !entry.owner_only() || entry.links() != 1 {
        return Err(typed_error(
            "credential_file_untrusted",
            format!(
                "{} credential must be an owner-only, single-link regular file",
                policy.credential_label
            ),
        ));
    }
    if metadata.len() > MAX_TRANSFER_CREDENTIAL_BYTES {
        return Err(typed_error(
            "credential_transfer_too_large",
            format!(
                "{} credential exceeds the {} byte transfer limit",
                policy.credential_label, MAX_TRANSFER_CREDENTIAL_BYTES
            ),
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    credential
        .take(MAX_TRANSFER_CREDENTIAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            typed_error(
                "credential_transfer_unavailable",
                format!("read {} credential: {error}", policy.credential_label),
            )
        })?;
    if bytes.len() as u64 > MAX_TRANSFER_CREDENTIAL_BYTES {
        return Err(typed_error(
            "credential_transfer_too_large",
            format!(
                "{} credential exceeds the {} byte transfer limit",
                policy.credential_label, MAX_TRANSFER_CREDENTIAL_BYTES
            ),
        ));
    }
    Ok((policy.credential_file_name.to_string(), bytes))
}

/// Whether `provider` can have further accounts on this system, before a
/// folder is looked at.
pub fn can_have_several_accounts(provider: &str) -> bool {
    require_multiple_accounts(provider).is_ok()
}

// Only registered profiles need linked folders. The provider's default
// login and read-only inspection of an existing profile need neither.
fn require_multiple_accounts(provider: &str) -> Result<(), String> {
    platform::multiple_accounts_of(provider)
}

/// The refusal of a folder or file that other accounts may change: a person
/// has to take their access away. Clients show its sentence, which has no path.
pub const CHANGEABLE_BY_OTHERS: &str = "credential_changeable_by_others";

/// The refusal that names which of the folders the account `name` lies in other
/// accounts of the computer may change, if one is. Only on Windows does Dure
/// leave such a folder as it is: elsewhere it takes their access away.
pub fn account_folder_others_may_change(dure_home: &Path, name: &str) -> Option<String> {
    #[cfg(windows)]
    {
        let accounts = dure_home.join("accounts");
        platform::own_dure_root(dure_home)
            .and_then(|_| platform::close_directory(&accounts, "account root"))
            .and_then(|()| platform::close_directory(&accounts.join(name), "profile directory"))
            .err()
            .filter(|refusal| refusal.starts_with(CHANGEABLE_BY_OTHERS))
    }
    #[cfg(unix)]
    {
        let _ = (dure_home, name);
        None
    }
}

/// For a program that is started on `account` without a launch's preparation: a
/// list of models, a usage or login check, a turn in the cloud. On Windows its
/// folder and sign-in are closed first, or refused where other accounts may
/// change them or the provider's own folder in `home`, which its links lead to.
pub fn close_account_to_others(
    provider: &str,
    home: Option<&Path>,
    dure_home: &Path,
    account: &Path,
) -> Result<(), String> {
    #[cfg(windows)]
    if let Ok(policy) = reviewed_overlay_policy(provider) {
        platform::own_dure_root(dure_home)?;
        platform::close_account(&dure_home.join("accounts"), account, policy)?;
        let own = home.map(|home| home.join(policy.canonical_directory_name));
        if let Some(own) = own.filter(|own| std::fs::symlink_metadata(own).is_ok()) {
            platform::own_provider_directory(&own)?;
        }
    }
    #[cfg(unix)]
    let _ = (provider, home, dure_home, account);
    Ok(())
}

/// Why `path` couldn't be closed to other accounts.
fn not_secured(code: &str, label: &str, path: &Path, error: &std::io::Error) -> String {
    if !platform::changed_by_others(error) {
        return typed_error(code, format!("secure {label}: {error}"));
    }
    changeable_by_others(&name_in_folder(path))
}

/// What a person is told about `path` instead of the whole path.
fn name_in_folder(path: &Path) -> String {
    let name = |path: Option<&Path>| {
        let name = path.and_then(Path::file_name).unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    format!("{} in {}", name(Some(path)), name(path.parent()))
}

/// What a person reads about `what`, which isn't a path.
fn changeable_by_others(what: &str) -> String {
    typed_error(
        CHANGEABLE_BY_OTHERS,
        format!(
            "Other accounts on this computer may change {what}. Take their access away under its \
             Properties, Security. Check the settings there for anything you didn't add, then try \
             again."
        ),
    )
}

fn typed_error(code: &str, message: impl AsRef<str>) -> String {
    format!("{code}: {}", message.as_ref())
}

/// A step of writing an account's file that the disk or the folder can refuse:
/// no room, no permission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteStep {
    /// Writing the new file beside the old one.
    Stage,
    /// Giving the old file a second name until the launch is sure.
    Backup,
    /// Keeping the old file for the person.
    Keep,
    /// Putting the new file in the old one's place.
    Publish,
    /// Making the folder's change last.
    Sync,
}

/// Why a managed file was not written.
#[derive(Debug)]
enum WriteFailure {
    /// The disk or the folder refused a step. What was there is still there.
    Disk {
        step: WriteStep,
        error: std::io::Error,
    },
    /// Anything else, as a typed error.
    Refused(String),
}

impl WriteFailure {
    fn at(step: WriteStep) -> impl Fn(std::io::Error) -> Self {
        move |error| Self::Disk { step, error }
    }
}

impl From<String> for WriteFailure {
    fn from(error: String) -> Self {
        Self::Refused(error)
    }
}

impl From<WriteFailure> for String {
    fn from(failure: WriteFailure) -> Self {
        match failure {
            WriteFailure::Refused(error) => error,
            WriteFailure::Disk { step, error } => {
                let step = match step {
                    WriteStep::Stage => "write the new file",
                    WriteStep::Backup => "back up the old file",
                    WriteStep::Keep => "keep the old file",
                    WriteStep::Publish => "replace the old file",
                    WriteStep::Sync => "sync the folder",
                };
                typed_error("credential_overlay_unwritable", format!("{step}: {error}"))
            }
        }
    }
}

/// An account that starts with the settings files it had, because they could
/// not be written again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unrefreshed {
    pub step: WriteStep,
    /// The operating system's error number, when it gave one.
    pub code: Option<i32>,
}

fn require_owned_real_directory(path: &Path, label: &str) -> Result<PathBuf, String> {
    let entry = Entry::at(path).map_err(|error| {
        typed_error(
            "credential_directory_untrusted",
            format!("{label}: {error}"),
        )
    })?;
    if !entry.metadata().is_dir() || entry.is_link() {
        return Err(typed_error(
            "credential_directory_untrusted",
            format!("{label} must be a real directory"),
        ));
    }
    if !entry.is_this_accounts() {
        // A drive without access lists names no real owner.
        let refused = entry.way_out().map_or_else(
            || format!("{label} must be owned by the current user"),
            |way_out| format!("{label}: {way_out}"),
        );
        return Err(typed_error("credential_directory_untrusted", refused));
    }
    dunce::canonicalize(path).map_err(|error| {
        typed_error(
            "credential_directory_untrusted",
            format!("{label}: {error}"),
        )
    })
}

fn create_or_require_owned_directory(
    path: &Path,
    label: &str,
    mode: u32,
) -> Result<PathBuf, String> {
    owned_directory_with_status(path, label, mode).map(|(path, _)| path)
}

fn owned_directory_with_status(
    path: &Path,
    label: &str,
    mode: u32,
) -> Result<(PathBuf, bool), String> {
    let mut created = false;
    match std::fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match create_private_directory(path) {
                Ok(()) => created = true,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(typed_error(
                        "credential_directory_create_failed",
                        format!("{label}: {error}"),
                    ));
                }
            }
        }
        Err(error) => {
            return Err(typed_error(
                "credential_directory_untrusted",
                format!("{label}: {error}"),
            ));
        }
    }
    let canonical = require_owned_real_directory(path, label)?;
    restrict_mode(&canonical, mode).map_err(|error| {
        not_secured(
            "credential_directory_create_failed",
            label,
            &canonical,
            &error,
        )
    })?;
    Ok((canonical, created))
}

#[cfg(unix)]
fn validate_legacy_app_root_alias(home: &Path) -> Result<Option<PathBuf>, String> {
    let alias = home.join(crate::app_home::LEGACY_DIR_NAME);
    let metadata = match std::fs::symlink_metadata(&alias) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(typed_error(
                "credential_directory_untrusted",
                format!("legacy app root: {error}"),
            ));
        }
    };
    if !metadata.file_type().is_symlink() {
        return Err(typed_error(
            "credential_directory_untrusted",
            "legacy app root must be migrated to .dure",
        ));
    }
    if metadata.uid() != unsafe { libc::geteuid() } {
        return Err(typed_error(
            "credential_directory_untrusted",
            "legacy app root alias must be owned by the current user",
        ));
    }
    let target = std::fs::read_link(&alias).map_err(|error| {
        typed_error(
            "credential_directory_untrusted",
            format!("inspect legacy app root alias: {error}"),
        )
    })?;
    let direct_relative = target == Path::new(crate::app_home::DIR_NAME);
    let direct_absolute = target == home.join(crate::app_home::DIR_NAME)
        || (target.is_absolute()
            && std::fs::canonicalize(&target)
                .ok()
                .zip(std::fs::canonicalize(home.join(crate::app_home::DIR_NAME)).ok())
                .is_some_and(|(target, root)| target == root));
    if !direct_relative && !direct_absolute {
        return Err(typed_error(
            "credential_directory_untrusted",
            "legacy app root alias must point directly to the home .dure directory",
        ));
    }
    Ok(Some(alias))
}

fn credential_app_root(home: &Path, create: bool) -> Result<PathBuf, String> {
    // Validate the legacy entry before creating anything. An unrelated symlink
    // must not turn a rejected request into a partial migration.
    #[cfg(unix)]
    let legacy_alias = validate_legacy_app_root_alias(home)?;
    let root_path = home.join(crate::app_home::DIR_NAME);
    let root = if create {
        platform::own_dure_root(&root_path)?
    } else {
        let root = require_owned_real_directory(&root_path, "Dure root")?;
        #[cfg(windows)]
        platform::own_dure_root(&root)?;
        root
    };
    #[cfg(unix)]
    if let Some(alias) = legacy_alias {
        let alias_target = std::fs::canonicalize(&alias).map_err(|error| {
            typed_error(
                "credential_directory_untrusted",
                format!("resolve legacy app root alias: {error}"),
            )
        })?;
        if alias_target != root {
            return Err(typed_error(
                "credential_directory_untrusted",
                "legacy app root alias must resolve to the Dure root",
            ));
        }
    }
    Ok(root)
}

pub fn create_account_profile_directory(
    provider: &str,
    home: &str,
    name: &str,
) -> Result<PathBuf, String> {
    require_multiple_accounts(provider)?;
    let platform_home = Path::new(home);
    let app_root = credential_app_root(platform_home, true)?;
    create_account_profile_directory_at_app_root(provider, &app_root, platform_home, name)
}

pub fn create_account_profile_directory_at_app_root(
    provider: &str,
    app_root: &Path,
    platform_home: &Path,
    name: &str,
) -> Result<PathBuf, String> {
    create_account_profile_directory_with_status(provider, app_root, platform_home, name)
        .map(|(path, _)| path)
}

/// The desktop can skip a replacement warning only if this call created the
/// folder. A removed account may have left its login in the same directory.
pub fn create_account_profile_directory_with_status(
    provider: &str,
    app_root: &Path,
    platform_home: &Path,
    name: &str,
) -> Result<(PathBuf, bool), String> {
    require_multiple_accounts(provider)?;
    if !matches!(provider, "codex" | "claude" | "kimi" | "antigravity") {
        return Err(typed_error(
            "credential_alias_unsupported",
            "provider has no reviewed per-process credential root",
        ));
    }
    let safe: String = name
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '-'
            }
        })
        .collect();
    if safe.is_empty() {
        return Err("The name is empty".to_string());
    }
    let dure = platform::own_dure_root(app_root)?;
    let account_root =
        create_or_require_owned_directory(&dure.join("accounts"), "account root", 0o700)?;
    let (account_directory, created) = owned_directory_with_status(
        &account_root.join(format!("{provider}-{safe}")),
        "profile directory",
        0o700,
    )?;
    match provider {
        "codex" => {
            platform::own_provider_directory(&platform_home.join(".codex"))?;
            prepare_codex_overlay(platform_home, &account_directory, None, None)?;
        }
        "claude" => {
            platform::own_provider_directory(&platform_home.join(".claude"))?;
            prepare_claude_overlay(platform_home, &account_directory, None)?;
        }
        _ => {
            #[cfg(unix)]
            conversation_sharing::share_new_account(provider, platform_home, &account_directory);
        }
    }
    Ok((account_directory, created))
}

/// Deletes the account folder `name` of `provider` from the accounts root
/// under `app_root`, login included, as removing the account does. Only an
/// owned folder that is directly in that root and carries the provider's
/// prefix is deleted; a link there is refused. False when there was none.
pub fn remove_account_profile_directory_at_app_root(
    provider: &str,
    app_root: &Path,
    name: &str,
) -> Result<bool, String> {
    require_multiple_accounts(provider)?;
    if !name.starts_with(&format!("{provider}-")) || name.contains('/') || name.contains("..") {
        return Err(typed_error(
            "credential_directory_untrusted",
            "the account folder is not one of this provider's",
        ));
    }
    let directory = app_root.join("accounts").join(name);
    match std::fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(typed_error(
                "credential_directory_untrusted",
                format!("inspect profile directory: {error}"),
            ));
        }
        Ok(_) => {}
    }
    let account_root = require_owned_real_directory(&app_root.join("accounts"), "account root")?;
    let directory = require_owned_real_directory(&directory, "profile directory")?;
    if directory.parent() != Some(account_root.as_path()) {
        return Err(typed_error(
            "credential_directory_untrusted",
            "profile is outside the provider account root",
        ));
    }
    std::fs::remove_dir_all(&directory).map_err(|error| {
        typed_error(
            "credential_directory_remove_failed",
            format!("remove profile directory: {}", error.kind()),
        )
    })?;
    Ok(true)
}

fn resolve_account_directory(
    provider: &str,
    home: &str,
    credential_id: Option<&str>,
    credential_directory: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let (_credential_id, credential_directory) = match (credential_id, credential_directory) {
        (None, None) => return Ok(None),
        (Some(_), None) => {
            return Err(typed_error(
                "credential_directory_required",
                "credential reference requires its profile directory",
            ));
        }
        (None, Some(_)) => {
            return Err(typed_error(
                "credential_reference_required",
                "credential directory requires a non-secret reference",
            ));
        }
        (Some(credential_id), Some(credential_directory)) => (credential_id, credential_directory),
    };
    if _credential_id.is_empty() {
        return Err("credential id must not be empty".to_string());
    }

    let app_root = credential_app_root(Path::new(home), false)?;
    resolve_account_profile_directory_at_app_root(provider, &app_root, credential_directory)
        .map(Some)
}

/// Apply the same ownership and parent checks when the desktop supplies
/// its resolved application root, including a DURE_HOME override.
pub fn resolve_account_profile_directory_at_app_root(
    provider: &str,
    app_root: &Path,
    credential_directory: &str,
) -> Result<PathBuf, String> {
    let account_root_path = app_root.join("accounts");
    let account_root = require_owned_real_directory(&account_root_path, "account root")?;
    let account_directory =
        require_owned_real_directory(Path::new(credential_directory), "profile directory")?;
    let expected_prefix = format!("{provider}-");
    let trusted = account_directory.parent() == Some(account_root.as_path())
        && account_directory
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(&expected_prefix));
    if !trusted {
        return Err(typed_error(
            "credential_directory_untrusted",
            "profile is outside the provider account root",
        ));
    }
    Ok(account_directory)
}

/// Open agy interactively on the same private login as its sign-in.
/// A standalone shell inherits the person's environment, so remove any
/// credentials that would take precedence over the selected account.
#[cfg(unix)]
#[must_use]
pub fn antigravity_setup_command(app_root: &Path, directory: &str) -> Option<String> {
    let agy = dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1;
    let account =
        resolve_account_profile_directory_at_app_root(agy.provider(), app_root, directory).ok()?;
    agy.require_private_login(&account).ok()?;
    if !agy.holds_login(&account).ok()? {
        return None;
    }
    let policy = provider_credential_environment_policy_v1(agy.provider())?;
    let mut words = vec!["env".to_string()];
    for name in policy.selected_environment_removals() {
        words.extend(["-u".to_string(), (*name).to_string()]);
    }
    words.extend(
        agy.environment()
            .iter()
            .map(|(key, value)| format!("{key}={value}")),
    );
    words.push("agy".to_string());
    for argument in agy.arguments(&account) {
        words.push(argument.into_string().ok()?);
    }
    Some(dure_app::shell_words::join(words))
}

/// Read-only consumers that operate on one registered credential profile use
/// the same trust boundary as managed launches. Keeping this wrapper here
/// prevents usage probes from accepting an arbitrary renderer-supplied path.
pub fn resolve_account_profile_directory(
    provider: &str,
    home: &str,
    credential_id: &str,
    credential_directory: &str,
) -> Result<PathBuf, String> {
    resolve_account_directory(
        provider,
        home,
        Some(credential_id),
        Some(credential_directory),
    )?
    .ok_or_else(|| typed_error("credential_reference_required", "profile is required"))
}

/// The thin credential homes share only Codex's canonical SQLite state. Usage
/// probes must validate that root just like managed launches do before export.
pub fn resolve_codex_canonical_state_directory(home: &str) -> Result<PathBuf, String> {
    require_owned_real_directory(
        &PathBuf::from(home).join(".codex"),
        "canonical provider state",
    )
}

/// Resolve a non-secret account reference into the private, per-process state
/// roots carried to a new managed Host. The renderer supplies the profile path
/// from its account registry; this boundary verifies that it is a real
/// directory owned by Dure's account root before accepting it, and on Windows
/// that no other account may change it.
pub fn managed_provider_state_environment(
    provider: &str,
    home: &str,
    credential_id: Option<&str>,
    credential_directory: Option<&str>,
) -> Result<ProviderStateEnvironment, String> {
    let Some(account_directory) =
        resolve_account_directory(provider, home, credential_id, credential_directory)?
    else {
        return provider_default_state_environment(provider);
    };
    require_multiple_accounts(provider)?;
    close_account_to_others(
        provider,
        Some(Path::new(home)),
        &Path::new(home).join(crate::app_home::DIR_NAME),
        &account_directory,
    )?;
    provider_state_environment(provider, home, account_directory)
}

pub fn provider_default_state_environment(
    provider: &str,
) -> Result<ProviderStateEnvironment, String> {
    let Some(policy) = provider_credential_environment_policy_v1(provider) else {
        return Ok(ProviderStateEnvironment::default());
    };
    let removals = policy
        .state_roots()
        .iter()
        .map(ToString::to_string)
        .collect();
    ProviderStateEnvironment::from_mutations(BTreeMap::new(), removals)
        .map_err(|error| error.to_string())
}

fn provider_state_environment(
    provider: &str,
    home: &str,
    account_directory: PathBuf,
) -> Result<ProviderStateEnvironment, String> {
    let policy = provider_credential_environment_policy_v1(provider).ok_or_else(|| {
        format!("credential_alias_unsupported: {provider} has no reviewed per-process state root")
    })?;
    let account_directory = dunce::simplified(&account_directory)
        .to_string_lossy()
        .into_owned();
    let mut values = BTreeMap::new();
    if provider == "codex" {
        values.insert(policy.state_roots()[0].to_string(), account_directory);
        let canonical = require_owned_real_directory(
            &PathBuf::from(home).join(".codex"),
            "canonical provider state",
        )?;
        values.insert(
            policy.state_roots()[1].to_string(),
            canonical.to_string_lossy().into_owned(),
        );
    } else {
        values.extend(
            policy
                .state_roots()
                .iter()
                .map(|state_root| ((*state_root).to_string(), account_directory.clone())),
        );
    }
    let removals = policy
        .selected_environment_removals()
        .iter()
        .map(ToString::to_string)
        .collect();
    ProviderStateEnvironment::from_mutations(values, removals).map_err(|error| error.to_string())
}

struct ProfileLock {
    file: File,
}

impl Drop for ProfileLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

fn lock_profile(account_root: &Path, profile_name: &str) -> Result<ProfileLock, String> {
    let file = open_profile_lock(account_root, profile_name)?;
    file.lock_exclusive().map_err(profile_lock_failed)?;
    Ok(ProfileLock { file })
}

/// [`lock_profile`] for a caller that has until `deadline`.
fn lock_profile_until(
    account_root: &Path,
    profile_name: &str,
    deadline: Instant,
) -> Result<ProfileLock, String> {
    let file = open_profile_lock(account_root, profile_name)?;
    trust_file::lock_until(&file, deadline).map_err(profile_lock_failed)?;
    Ok(ProfileLock { file })
}

fn profile_lock_failed(error: std::io::Error) -> String {
    typed_error(
        "credential_overlay_lock_failed",
        format!("lock profile: {error}"),
    )
}

fn open_profile_lock(account_root: &Path, profile_name: &str) -> Result<File, String> {
    let lock_directory = account_root.join(".overlay-locks");
    match Entry::at(&lock_directory) {
        Ok(entry) => {
            if !entry.metadata().is_dir() || entry.is_link() || !entry.is_this_accounts() {
                return Err(typed_error(
                    "credential_overlay_lock_untrusted",
                    "lock root must be a real directory",
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match create_private_directory(&lock_directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(typed_error(
                        "credential_overlay_io",
                        format!("create lock root: {error}"),
                    ));
                }
            }
            let entry = Entry::at(&lock_directory).map_err(|error| {
                typed_error(
                    "credential_overlay_io",
                    format!("reinspect lock root: {error}"),
                )
            })?;
            if !entry.metadata().is_dir() || entry.is_link() || !entry.is_this_accounts() {
                return Err(typed_error(
                    "credential_overlay_lock_untrusted",
                    "lock root must be a real directory",
                ));
            }
        }
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect lock root: {error}"),
            ));
        }
    }
    restrict_mode(&lock_directory, 0o700).map_err(|error| {
        not_secured(
            "credential_overlay_io",
            "lock root",
            &lock_directory,
            &error,
        )
    })?;
    let lock_path = lock_directory.join(format!("{profile_name}.lock"));
    if let Ok(metadata) = std::fs::symlink_metadata(&lock_path) {
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(typed_error(
                "credential_overlay_lock_untrusted",
                "profile lock must be a real file",
            ));
        }
    }
    let file = platform::open_lock(&lock_path).map_err(|error| {
        typed_error(
            "credential_overlay_io",
            format!("open profile lock: {error}"),
        )
    })?;
    let lock_metadata = Entry::of(&file).map_err(|error| {
        typed_error(
            "credential_overlay_io",
            format!("inspect opened profile lock: {error}"),
        )
    })?;
    if !lock_metadata.metadata().is_file() || !lock_metadata.is_this_accounts() {
        return Err(typed_error(
            "credential_overlay_lock_untrusted",
            "profile lock must be a regular file owned by the current user",
        ));
    }
    #[cfg(unix)]
    if lock_metadata.metadata().permissions().mode() & 0o7777 != 0o600 {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|error| {
                typed_error(
                    "credential_overlay_io",
                    format!("secure profile lock: {error}"),
                )
            })?;
    }
    Ok(file)
}

#[derive(Debug)]
struct Replacement {
    published: PublishedPath,
    backup: PathBuf,
}

#[derive(Debug)]
struct PublishedPath {
    path: PathBuf,
    generation: FileGeneration,
    content_sensitive: bool,
}

impl PublishedPath {
    fn from_entry(path: PathBuf, entry: &Entry) -> Self {
        Self {
            path,
            generation: FileGeneration::of(entry),
            content_sensitive: !entry.metadata().is_dir(),
        }
    }

    fn observe(path: PathBuf) -> Result<Self, String> {
        let entry = Entry::at(&path).map_err(|error| {
            typed_error(
                "credential_overlay_io",
                format!("observe published overlay entry: {error}"),
            )
        })?;
        Ok(Self::from_entry(path, &entry))
    }

    fn is_current(&self) -> bool {
        Entry::at(&self.path).is_ok_and(|entry| {
            let current = FileGeneration::of(&entry);
            current.identity() == self.generation.identity()
                && (!self.content_sensitive || current.payload() == self.generation.payload())
        })
    }
}

#[derive(Default)]
struct OverlayTransaction {
    created: Vec<PublishedPath>,
    created_directories: Vec<PublishedPath>,
    removed_directories: Vec<overlay_topology::RemovedDirectory>,
    set_aside: Vec<regenerated_copy::SetAsideDirectory>,
    session_index: Option<codex_session_index::Repair>,
    replacements: Vec<Replacement>,
    committed: bool,
}

impl OverlayTransaction {
    fn record_created(&mut self, published: PublishedPath) {
        self.created.push(published);
    }

    fn record_created_directory(&mut self, published: PublishedPath) {
        self.created_directories.push(published);
    }

    fn record_replacement(&mut self, published: PublishedPath, backup: PathBuf) {
        self.replacements.push(Replacement { published, backup });
    }

    fn commit(mut self) -> Result<(), String> {
        // The overlay is already published. Backup cleanup must never make
        // Drop interpret it as uncommitted and remove a live destination.
        self.committed = true;
        for set_aside in &self.set_aside {
            set_aside.report();
        }
        if self.session_index.is_some() {
            regenerated_copy::report(regenerated_copy::SetAside::CodexSessionIndex);
        }
        let mut cleanup_error = None;
        for replacement in &self.replacements {
            if let Err(error) = std::fs::remove_file(&replacement.backup) {
                cleanup_error.get_or_insert_with(|| {
                    typed_error(
                        "credential_overlay_io",
                        format!("remove transaction backup: {error}"),
                    )
                });
            } else {
                let _ = sync_parent_directory(&replacement.published.path);
            }
        }
        cleanup_error.map_or(Ok(()), Err)
    }
}

impl Drop for OverlayTransaction {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Some(repair) = &self.session_index {
            repair.restore();
        }
        for replacement in self.replacements.iter().rev() {
            if replacement.published.is_current() {
                // Renamed over the new file, so the account is never without one.
                let _ = replace_file(&replacement.backup, &replacement.published.path);
            } else {
                let _ = std::fs::remove_file(&replacement.backup);
            }
            let _ = sync_parent_directory(&replacement.published.path);
        }
        for created in self.created.iter().rev() {
            if created.is_current() {
                let _ = remove_published(&created.path);
                let _ = sync_parent_directory(&created.path);
            }
        }
        for set_aside in self.set_aside.iter().rev() {
            set_aside.restore();
        }
        for removed in self.removed_directories.iter().rev() {
            let _ = removed.restore();
        }
        for created in self.created_directories.iter().rev() {
            if created.is_current() {
                let _ = std::fs::remove_dir(&created.path);
                let _ = sync_parent_directory(&created.path);
            }
        }
    }
}

/// Removes a file or link this launch made, never what a link leads to.
fn remove_published(path: &Path) -> std::io::Result<()> {
    if Entry::at(path)?.is_link() {
        return unlink_folder(path);
    }
    std::fs::remove_file(path)
}

/// The step a test has the disk refuse, as a full one does.
#[derive(Clone, Copy, Default)]
struct DiskFault(Option<WriteStep>);

impl DiskFault {
    fn check(self, step: WriteStep) -> std::io::Result<()> {
        if self.0 == Some(step) {
            return Err(std::io::Error::from_raw_os_error(libc::ENOSPC));
        }
        Ok(())
    }
}

#[derive(Default)]
struct FaultInjection {
    fail_after: Option<usize>,
    mutations: usize,
    disk: DiskFault,
}

impl FaultInjection {
    fn after(fail_after: Option<usize>) -> Self {
        Self {
            fail_after,
            ..Self::default()
        }
    }

    fn after_mutation(&mut self) -> Result<(), String> {
        self.mutations += 1;
        if self.fail_after == Some(self.mutations) {
            return Err(typed_error(
                "credential_overlay_fault_injected",
                "test mutation boundary",
            ));
        }
        Ok(())
    }
}

fn unique_sidecar_path(destination: &Path, kind: &str) -> Result<PathBuf, String> {
    let parent = destination.parent().ok_or_else(|| {
        typed_error(
            "credential_overlay_io",
            "overlay entry has no parent directory",
        )
    })?;
    let sequence = OVERLAY_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    Ok(parent.join(format!(
        ".hebbian-overlay-{kind}-{}-{timestamp}-{sequence}",
        std::process::id(),
    )))
}

fn sync_parent_directory(path: &Path) -> Result<(), WriteFailure> {
    let parent = path.parent().ok_or_else(|| {
        typed_error(
            "credential_overlay_io",
            "overlay entry has no parent directory",
        )
    })?;
    dure_private_files::sync_folder(parent).map_err(WriteFailure::at(WriteStep::Sync))
}

fn canonical_entry_exists(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(typed_error(
            "credential_overlay_io",
            format!("inspect canonical entry: {error}"),
        )),
    }
}

fn require_canonical_entry(path: &Path, expected_directory: bool) -> Result<Entry, String> {
    inspect_canonical_entry(path, expected_directory)?.ok_or_else(|| {
        typed_error(
            "credential_overlay_source_untrusted",
            "canonical entry is missing",
        )
    })
}

fn inspect_canonical_entry(path: &Path, expected_directory: bool) -> Result<Option<Entry>, String> {
    let entry = match Entry::at(path) {
        Ok(entry) => entry,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect canonical entry: {error}"),
            ));
        }
    };
    let metadata = entry.metadata();
    let valid = if expected_directory {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if !valid || entry.is_link() || !entry.is_this_accounts() {
        return Err(typed_error(
            "credential_overlay_source_untrusted",
            "canonical entry has an unexpected type or owner",
        ));
    }
    Ok(Some(entry))
}

fn ensure_overlay_parent_directories(
    account_directory: &Path,
    relative_path: &Path,
    transaction: &mut OverlayTransaction,
    fault: &mut FaultInjection,
) -> Result<(), String> {
    let Some(parent) = relative_path.parent() else {
        return Ok(());
    };
    let mut destination = account_directory.to_path_buf();
    for component in parent.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(typed_error(
                "credential_overlay_policy_invalid",
                "shared tooling path must be relative",
            ));
        };
        destination.push(name);
        let existed = canonical_entry_exists(&destination)?;
        create_or_require_owned_directory(&destination, "shared tooling parent", 0o700)?;
        if !existed {
            transaction.record_created_directory(PublishedPath::observe(destination.clone())?);
            sync_parent_directory(&destination)?;
            fault.after_mutation()?;
        }
    }
    Ok(())
}

fn atomic_sync_regular_file(
    source: &Path,
    destination: &Path,
    transaction: &mut OverlayTransaction,
    fault: &mut FaultInjection,
    keep: impl FnOnce(&Path, &Path) -> Result<(), WriteFailure>,
) -> Result<bool, WriteFailure> {
    require_canonical_entry(source, false)?;
    let mut source_file = File::open(source).map_err(|error| {
        typed_error(
            "credential_overlay_io",
            format!("open canonical spawn state: {error}"),
        )
    })?;
    if unchanged_spawn_file(source, &mut source_file, destination).map_err(|error| {
        typed_error(
            "credential_overlay_io",
            format!("compare spawn state: {error}"),
        )
    })? {
        return Ok(false);
    }
    source_file.rewind().map_err(|error| {
        typed_error(
            "credential_overlay_io",
            format!("rewind canonical spawn state: {error}"),
        )
    })?;
    atomic_replace_keeping(
        destination,
        Old::IsDropped,
        transaction,
        fault,
        |destination_file| {
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let count = source_file.read(&mut buffer).map_err(|error| {
                    typed_error(
                        "credential_overlay_io",
                        format!("read canonical spawn state: {error}"),
                    )
                })?;
                if count == 0 {
                    break;
                }
                destination_file
                    .write_all(&buffer[..count])
                    .map_err(WriteFailure::at(WriteStep::Stage))?;
            }
            Ok(())
        },
        || Ok(()),
        keep,
    )
}

/// Avoid publishing and syncing an identical private copy. Compare current bytes
/// with bounded memory; metadata alone cannot establish content equality.
fn unchanged_spawn_file(
    source_path: &Path,
    source: &mut File,
    destination_path: &Path,
) -> std::io::Result<bool> {
    let source_generation = FileGeneration::of(&Entry::of(source)?);
    let Ok(entry) = Entry::at(destination_path) else {
        return Ok(false);
    };
    let destination_generation = FileGeneration::of(&entry);
    if !entry.metadata().is_file()
        || entry.is_link()
        || !entry.is_this_accounts()
        || entry.links() != 1
        || !destination_generation.private_copy()
        || entry.metadata().len() != source_generation.length
    {
        return Ok(false);
    }
    let Ok(mut destination) =
        open_without_following(destination_path, OpenOptions::new().read(true))
    else {
        return Ok(false);
    };
    if FileGeneration::of(&Entry::of(&destination)?) != destination_generation {
        return Ok(false);
    }
    let mut source_bytes = [0_u8; 64 * 1024];
    let mut destination_bytes = [0_u8; 64 * 1024];
    loop {
        let count = source.read(&mut source_bytes)?;
        if count == 0 {
            break;
        }
        if destination
            .read_exact(&mut destination_bytes[..count])
            .is_err()
            || source_bytes[..count] != destination_bytes[..count]
        {
            return Ok(false);
        }
    }
    // A concurrent replacement or write invalidates the comparison. The existing
    // atomic publication path remains responsible for all changed/unsafe copies.
    Ok([
        (source_path, source_generation),
        (destination_path, destination_generation),
    ]
    .into_iter()
    .all(|(path, generation)| {
        Entry::at(path).is_ok_and(|entry| FileGeneration::of(&entry) == generation)
    }))
}

/// What a new file has of the one it replaces.
#[derive(Clone, Copy)]
enum Old {
    /// Something of it, or what was decided by reading it.
    GoesOn,
    /// Nothing, so it doesn't matter who wrote it.
    IsDropped,
}

impl Old {
    /// The new file is private on Windows: what others wrote in the old one
    /// would pass for the person's own in it.
    fn may_be_replaced(self, path: &Path) -> Result<(), String> {
        match (self, Entry::at(path)) {
            (Self::GoesOn, Ok(entry)) => platform::counts_as_own(&entry, || name_in_folder(path)),
            (Self::GoesOn, Err(error)) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(typed_error("credential_overlay_io", error.to_string()))
            }
            _ => Ok(()),
        }
    }
}

fn atomic_replace_regular_file(
    destination: &Path,
    old: Old,
    transaction: &mut OverlayTransaction,
    fault: &mut FaultInjection,
    write_staged: impl FnOnce(&mut File) -> Result<(), String>,
    pre_publish: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    atomic_replace_keeping(
        destination,
        old,
        transaction,
        fault,
        |file| Ok(write_staged(file)?),
        pre_publish,
        |_, _| Ok(()),
    )
    .map_err(Into::into)
}

/// [`atomic_replace_regular_file`], which shows `keep` the file it is about to
/// replace and the one that takes its place, each under a name of its own.
/// Nothing is replaced when `keep` fails, or when `old` may not be.
/// `scripts/account-file-writers.test.mjs` lists what writes without this.
fn atomic_replace_keeping(
    destination: &Path,
    old: Old,
    transaction: &mut OverlayTransaction,
    fault: &mut FaultInjection,
    write_staged: impl FnOnce(&mut File) -> Result<(), WriteFailure>,
    pre_publish: impl FnOnce() -> Result<(), String>,
    keep: impl FnOnce(&Path, &Path) -> Result<(), WriteFailure>,
) -> Result<bool, WriteFailure> {
    let destination_exists = match std::fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(typed_error(
                    "credential_overlay_wrong_type",
                    "managed replacement destination must be a regular file",
                )
                .into());
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect managed replacement destination: {error}"),
            )
            .into());
        }
    };
    let temporary = unique_sidecar_path(destination, "new")?;
    let mut destination_file =
        create_private_file(&temporary).map_err(WriteFailure::at(WriteStep::Stage))?;
    let copy_result = (|| -> Result<(), WriteFailure> {
        write_staged(&mut destination_file)?;
        fault
            .disk
            .check(WriteStep::Stage)
            .and_then(|()| destination_file.sync_all())
            .map_err(WriteFailure::at(WriteStep::Stage))
    })();
    if let Err(error) = copy_result {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    let published = match platform::staged_entry(destination_file, &temporary) {
        Ok(entry) => PublishedPath {
            path: destination.to_path_buf(),
            generation: FileGeneration::of(&entry),
            content_sensitive: true,
        },
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect staged managed replacement: {error}"),
            )
            .into());
        }
    };
    if let Err(error) = pre_publish().and_then(|()| old.may_be_replaced(destination)) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error.into());
    }

    if destination_exists {
        let backup = unique_sidecar_path(destination, "old")?;
        if let Err(error) = fault
            .disk
            .check(WriteStep::Backup)
            .and_then(|()| std::fs::hard_link(destination, &backup))
        {
            let _ = std::fs::remove_file(&temporary);
            return Err(WriteFailure::at(WriteStep::Backup)(error));
        }
        if let Err(error) = keep(&backup, &temporary) {
            let _ = std::fs::remove_file(&temporary);
            let _ = std::fs::remove_file(&backup);
            return Err(error);
        }
        if let Err(error) = fault
            .disk
            .check(WriteStep::Publish)
            .and_then(|()| replace_file(&temporary, destination))
        {
            let _ = std::fs::remove_file(&temporary);
            let _ = std::fs::remove_file(&backup);
            return Err(WriteFailure::at(WriteStep::Publish)(error));
        }
        transaction.record_replacement(published, backup);
    } else {
        if let Err(error) = replace_file(&temporary, destination) {
            let _ = std::fs::remove_file(&temporary);
            return Err(WriteFailure::at(WriteStep::Publish)(error));
        }
        transaction.record_created(published);
    }
    // Windows flushes the staged file above. Directory fsync after the
    // rename is a Unix operation.
    #[cfg(unix)]
    sync_parent_directory(destination)?;
    fault.after_mutation()?;
    Ok(true)
}

/// Prepares an account's folder for a launch. Returns what kept its settings
/// files as they were, when something did
/// ([`PreparedProviderProfileLaunch::unrefreshed`]).
fn prepare_reviewed_overlay(
    home: &Path,
    account_directory: &Path,
    policy: &OverlayPolicy,
    mut fault: FaultInjection,
    codex_notify_script: Option<&str>,
) -> Result<Option<Unrefreshed>, String> {
    let linked = linked_profile::prepare_links(home, account_directory, policy, &mut fault)?;
    let unrefreshed = refresh_settings(
        home,
        &linked.canonical,
        &linked.account,
        policy,
        codex_notify_script,
        &mut fault,
    )?;
    linked.transaction.commit()?;
    Ok(unrefreshed)
}

fn refresh_settings(
    home: &Path,
    canonical: &Path,
    account_directory: &Path,
    policy: &OverlayPolicy,
    codex_notify_script: Option<&str>,
    fault: &mut FaultInjection,
) -> Result<Option<Unrefreshed>, String> {
    let unrefreshed = match refresh_spawn_files(
        home,
        canonical,
        account_directory,
        policy,
        codex_notify_script,
        fault,
    ) {
        Ok(()) => {
            unrefreshed::clear(account_directory);
            None
        }
        // The account's own files are as good: the refresh says so.
        Err(WriteFailure::Disk { step, error }) => {
            let code = error.raw_os_error();
            unrefreshed::first(account_directory).then_some(Unrefreshed { step, code })
        }
        Err(error) => return Err(error.into()),
    };
    Ok(unrefreshed)
}

/// Whether the account can start on the files it has. Each must be a real file
/// of this user, as a refresh requires. And it must have every settings file
/// the home has, or it would start without the person's own rules.
fn starts_as_it_is(canonical: &Path, account_directory: &Path, policy: &OverlayPolicy) -> bool {
    let exists = |path: &Path| std::fs::symlink_metadata(path).is_ok();
    policy.spawn_sync_files.iter().all(|name| {
        let own = account_directory.join(name);
        if exists(&own) {
            return require_canonical_entry(&own, false).is_ok();
        }
        let is_settings = policy.settings_files.iter().any(|file| file.name == *name);
        !is_settings || !exists(&canonical.join(name))
    })
}

/// Writes the account's spawn-synced files again from the provider's home and
/// keeps each one a person would lose a setting with. All of it or nothing: a
/// failure puts back every file as it was. [`WriteFailure::Disk`] means that
/// the account can start with them all the same: it allows nothing beyond what
/// this would have given it.
fn refresh_spawn_files(
    home: &Path,
    canonical: &Path,
    account_directory: &Path,
    policy: &OverlayPolicy,
    codex_notify_script: Option<&str>,
    fault: &mut FaultInjection,
) -> Result<(), WriteFailure> {
    let mut transaction = OverlayTransaction::default();
    // What `hooks.json` has before this launch, and after.
    let codex_hooks = RefCell::new(None);
    let mut keeper = SettingsKeeper::open(
        policy.settings_files,
        account_directory,
        canonical,
        fault.disk,
    );
    let has_every_limit = keeper.has_every_limit();
    let written = (|| -> Result<(), WriteFailure> {
        for name in policy.spawn_sync_files {
            // Codex config is composed once below, before publishing, so canonical
            // settings cannot erase decisions persisted by the selected account.
            if policy.canonical_directory_name == ".codex" && *name == "config.toml" {
                continue;
            }
            let source = canonical.join(name);
            if !canonical_entry_exists(&source)? {
                continue;
            }
            let own = account_directory.join(name);
            let is_merged = policy.settings_files.iter().any(|file| file.name == *name);
            if is_merged && read_settings_file(&own).is_err() {
                // It is replaced below, as if the account had none.
                let home = read_settings_file(&source)?;
                keeper.merge(
                    name,
                    home.as_ref().map_or(&[], |(content, _)| content),
                    None,
                )?;
            } else if is_merged {
                let paths = [source, own];
                sync_merged_settings(
                    name,
                    paths,
                    &mut transaction,
                    &mut keeper,
                    fault,
                    |source, current| {
                        if *name == "hooks.json" {
                            codex_hooks.replace(Some([current.to_vec(), source.to_vec()]));
                        }
                        None
                    },
                )?;
                continue;
            }
            let destination = account_directory.join(name);
            let keep = |replaced: &Path, next: &Path| keeper.before_replacing(name, replaced, next);
            atomic_sync_regular_file(&source, &destination, &mut transaction, fault, keep)?;
        }
        if policy.canonical_directory_name == ".codex" {
            sync_codex_overlay_config(
                home,
                account_directory,
                codex_notify_script,
                codex_hooks.take(),
                &mut transaction,
                &mut keeper,
                fault,
            )?;
        }
        Ok(())
    })();
    if written.is_ok() {
        // Every file is in place by now. A backup that can't be removed is a
        // leftover, not a reason to refuse the launch.
        let _ = transaction.commit();
        keeper.finish();
    } else {
        drop(transaction);
        keeper.undo();
    }
    written.map_err(|failure| {
        if matches!(failure, WriteFailure::Refused(_))
            || (has_every_limit && starts_as_it_is(canonical, account_directory, policy))
        {
            return failure;
        }
        WriteFailure::Refused(format!(
            "{}. The provider's own settings may have changed since this account last started, \
             and it can't start without them.",
            String::from(failure)
        ))
    })
}

fn prepare_codex_overlay(
    home: &Path,
    account_directory: &Path,
    fail_after: Option<usize>,
    notify_script: Option<&str>,
) -> Result<Option<Unrefreshed>, String> {
    prepare_reviewed_overlay(
        home,
        account_directory,
        &CODEX_OVERLAY_POLICY,
        FaultInjection::after(fail_after),
        notify_script,
    )
}

/// Match Codex's canonicalized source keys, including config about to be
/// published. Missing sources with no retained overlay have nothing to rekey.
fn codex_trust_rekey_pairs(home: &Path, account_directory: &Path) -> Vec<(String, String)> {
    let overlay_root = dunce::canonicalize(account_directory)
        .unwrap_or_else(|_| dunce::simplified(account_directory).to_path_buf());
    ["hooks.json", "config.toml"]
        .iter()
        .filter_map(|name| {
            let canonical = dunce::simplified(home).join(".codex").join(name);
            let overlay = overlay_root.join(name);
            if !canonical.is_file() && !overlay.is_file() {
                return None;
            }
            // Match absolute canonical paths, including macOS /var aliases.
            let canonical = dunce::canonicalize(&canonical).unwrap_or(canonical);
            Some((
                format!("{}:", canonical.to_string_lossy()),
                format!("{}:", overlay.to_string_lossy()),
            ))
        })
        .collect()
}

/// Compose once under the existing profile lock and rollback transaction, after
/// `hooks.json`, when that had `hooks` before and has them now.
fn sync_codex_overlay_config(
    home: &Path,
    account_directory: &Path,
    notify_script: Option<&str>,
    hooks: Option<[Vec<u8>; 2]>,
    transaction: &mut OverlayTransaction,
    keeper: &mut SettingsKeeper,
    fault: &mut FaultInjection,
) -> Result<bool, WriteFailure> {
    let name = "config.toml";
    let paths = [home.join(".codex").join(name), account_directory.join(name)];
    let rekey_pairs = codex_trust_rekey_pairs(home, account_directory);
    sync_merged_settings(
        name,
        paths,
        transaction,
        keeper,
        fault,
        |source, current| {
            let local = std::str::from_utf8(current)
                .ok()
                .and_then(|content| toml::from_str::<toml::Table>(content).ok());
            let local_state = local
                .as_ref()
                .and_then(|document| document.get("hooks"))
                .and_then(|hooks| hooks.get("state"))
                .and_then(toml::Value::as_table);
            let source = std::str::from_utf8(source).ok()?;
            let hooks = hooks.as_ref();
            let hooks = hooks.map(|[before, after]| [before.as_slice(), after.as_slice()]);
            let rewritten: Vec<_> = rekey_pairs
                .iter()
                .map(|prefixes| {
                    if Path::new(&prefixes.1).ends_with("hooks.json:") {
                        Rewritten::new::<serde_json::Value>(prefixes, hooks)
                    } else {
                        let both = Some([current, source.as_bytes()]);
                        Rewritten::new::<toml::Value>(prefixes, both)
                    }
                })
                .collect();
            let local_state = local_state.map(|state| made_in_the_account(state, &rewritten));
            composed_codex_overlay_config(source, notify_script, &rekey_pairs, local_state.as_ref())
                .map(String::into_bytes)
        },
    )
}

/// How often a file is merged again that changed meanwhile.
const MERGES: usize = 3;

/// Writes a settings file of the account from the provider's home, the first of
/// the two paths, and from what was changed in the account, the second. `compose`
/// is shown that and the account's present file, and returns what Dure adds.
fn sync_merged_settings(
    name: &str,
    paths: [PathBuf; 2],
    transaction: &mut OverlayTransaction,
    keeper: &mut SettingsKeeper,
    fault: &mut FaultInjection,
    compose: impl Fn(&[u8], &[u8]) -> Option<Vec<u8>>,
) -> Result<bool, WriteFailure> {
    let mut merge = || merge_settings(name, &paths, transaction, keeper, fault, &compose);
    let mut merged = merge();
    for _ in 1..MERGES {
        match &merged {
            Err(WriteFailure::Refused(error)) if error.starts_with(CHANGED_MEANWHILE) => {
                merged = merge();
            }
            _ => break,
        }
    }
    merged
}

const CHANGED_MEANWHILE: &str = "credential_overlay_source_changed";

fn merge_settings(
    name: &str,
    [canonical_path, path]: &[PathBuf; 2],
    transaction: &mut OverlayTransaction,
    keeper: &mut SettingsKeeper,
    fault: &mut FaultInjection,
    compose: &impl Fn(&[u8], &[u8]) -> Option<Vec<u8>>,
) -> Result<bool, WriteFailure> {
    let canonical = read_settings_file(canonical_path)?;
    let previous = read_settings_file(path)?;
    let current = previous
        .as_ref()
        .map_or(&[][..], |(content, _)| content.as_slice());
    let source = match &canonical {
        Some((content, _)) => {
            let account = previous.as_ref().map(|(content, _)| content.as_slice());
            keeper.merge(name, content, account)?
        }
        None => current.to_vec(),
    };
    let next = compose(&source, current).unwrap_or(source);
    let unchanged = keeper.is_same(name, &next, current);
    let outdated_record = keeper.outdated_record(name);
    let validate_sources = || {
        for (path, snapshot) in [(canonical_path, &canonical), (path, &previous)] {
            let observed = match Entry::at(path) {
                Ok(entry) => Some(FileGeneration::of(&entry)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(typed_error("credential_overlay_io", error.to_string())),
            };
            if observed != snapshot.as_ref().map(|(_, generation)| *generation) {
                return Err(typed_error(
                    CHANGED_MEANWHILE,
                    format!("{name} changed during preparation"),
                ));
            }
        }
        if let Some(record) = &outdated_record {
            let _ = std::fs::remove_file(record);
        }
        Ok(())
    };
    if unchanged
        && (previous.is_some() || canonical.is_none())
        && previous
            .as_ref()
            .is_none_or(|(_, generation)| generation.private_copy() && generation.link_count == 1)
    {
        validate_sources()?;
        return Ok(false);
    }
    atomic_replace_keeping(
        path,
        Old::GoesOn,
        transaction,
        fault,
        |file| {
            file.write_all(if unchanged { current } else { &next })
                .map_err(WriteFailure::at(WriteStep::Stage))
        },
        validate_sources,
        |replaced, next| keeper.before_replacing(name, replaced, next),
    )
}

/// Read only an owned regular file; pin its generation across composition so a
/// provider's concurrent approval write is not silently replaced by stale data.
fn read_settings_file(path: &Path) -> Result<Option<(Vec<u8>, FileGeneration)>, String> {
    if !canonical_entry_exists(path)? {
        return Ok(None);
    }
    require_canonical_entry(path, false)?;
    let mut file = open_without_following(path, OpenOptions::new().read(true))
        .map_err(|error| typed_error("credential_overlay_io", error.to_string()))?;
    let entry = Entry::of(&file)
        .map_err(|error| typed_error("credential_overlay_io", error.to_string()))?;
    if !entry.metadata().is_file() || !entry.is_this_accounts() {
        return Err(typed_error(
            "credential_overlay_source_untrusted",
            "settings must be an owned regular file",
        ));
    }
    let mut content = Vec::new();
    file.read_to_end(&mut content)
        .map_err(|error| typed_error("credential_overlay_io", error.to_string()))?;
    Ok(Some((content, FileGeneration::of(&entry))))
}

/// Whether an entry of Codex's `notify` is the program Dure puts there.
fn is_managed_notify(entry: &str) -> bool {
    Path::new(entry)
        .file_name()
        .is_some_and(|name| name == dure_app::CODEX_NOTIFY_SCRIPT_FILE_V1)
}

/// 순수 합성 — None은 "쓰지 않는다"(비파괴 우선): 파싱 불가하거나 의미 있는
/// 변경이 없으면 파일을 그대로 둔다(바이트 재포맷도 하지 않는다).
///
/// 두 가지 변환을 한 번의 기록으로 합친다:
/// - notify 주입: 사용자 notify는 체인 인자로 보존, 문자열 배열이 아니면
///   notify만 포기(재키잉은 계속).
/// - 훅 trust 재키잉: canonical 원천(~/.codex/hooks.json·config.toml)으로
///   기록된 [hooks.state] 신뢰를 오버레이 사본 경로 키로 복제한다. 해시는
///   훅 내용을 가리키므로 값 복사는 신뢰 확장이 아니다 — 내용이 다르면
///   codex가 리뷰로 fail-closed한다. 이 불일치가 매 spawn "hooks need
///   review" 모달을 만들었다(2026-08-02 E2E 실측, bead h9oz).
fn merged_codex_overlay_config(
    current: &str,
    notify_script: Option<&str>,
    rekey_pairs: &[(String, String)],
) -> Option<String> {
    composed_codex_overlay_config(current, notify_script, rekey_pairs, None)
}

fn composed_codex_overlay_config(
    current: &str,
    notify_script: Option<&str>,
    rekey_pairs: &[(String, String)],
    local_state: Option<&toml::Table>,
) -> Option<String> {
    let mut document: toml::Table = toml::from_str(current).ok()?;
    let mut changed = false;
    // Keep only already persisted hook decisions, including explicit disables.
    // Never derive a hash: Codex still reviews new/changed hook definitions.
    if let Some(local_state) = local_state.filter(|state| !state.is_empty()) {
        let hooks = document
            .entry("hooks")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()?;
        let state = hooks
            .entry("state")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()?;
        for (key, value) in local_state {
            if state.get(key) != Some(value) {
                state.insert(key.clone(), value.clone());
                changed = true;
            }
        }
    }
    if let Some(script) = notify_script {
        let chain: Option<Vec<String>> = match document.get("notify") {
            None => Some(Vec::new()),
            Some(toml::Value::Array(items)) => items
                .iter()
                .map(|item| item.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
                .map(|chain| {
                    chain
                        .into_iter()
                        .filter(|item| !is_managed_notify(item))
                        .collect()
                }),
            Some(_) => None,
        };
        if let Some(chain) = chain {
            let mut notify = Vec::with_capacity(chain.len() + 1);
            notify.push(toml::Value::String(script.to_string()));
            notify.extend(chain.into_iter().map(toml::Value::String));
            let notify = toml::Value::Array(notify);
            if document.get("notify") != Some(&notify) {
                document.insert("notify".to_string(), notify);
                changed = true;
            }
        }
    }
    if let Some(state) = document
        .get_mut("hooks")
        .and_then(|hooks| hooks.as_table_mut())
        .and_then(|hooks| hooks.get_mut("state"))
        .and_then(|state| state.as_table_mut())
    {
        let mut additions: Vec<(String, toml::Value)> = Vec::new();
        for (key, value) in state.iter() {
            for (canonical_prefix, overlay_prefix) in rekey_pairs {
                if let Some(rest) = key.strip_prefix(canonical_prefix.as_str()) {
                    let overlay_key = format!("{overlay_prefix}{rest}");
                    if !state.contains_key(&overlay_key) {
                        additions.push((overlay_key, value.clone()));
                    }
                }
            }
        }
        for (key, value) in additions {
            state.insert(key, value);
            changed = true;
        }
    }
    if !changed {
        return None;
    }
    toml::to_string(&document).ok()
}

/// 설정 화면용 오버레이 배선 프로브 — 읽기 전용(mutate-to-probe 금지).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexOverlayWiring {
    /// overlay config.toml의 notify에 managed 스크립트가 서 있는가
    pub notify_merged: bool,
    /// canonical 훅 신뢰가 오버레이 경로 키로 전부 복제돼 있는가
    pub trust_rekeyed: bool,
}

pub fn codex_overlay_wiring(home: &Path, account_directory: &Path) -> CodexOverlayWiring {
    let current =
        std::fs::read_to_string(account_directory.join("config.toml")).unwrap_or_default();
    let Ok(document) = toml::from_str::<toml::Table>(&current) else {
        // 파싱 불가 = 배선 상태 미상 — 화면에는 미배선으로 fail-closed 표시.
        return CodexOverlayWiring {
            notify_merged: false,
            trust_rekeyed: false,
        };
    };
    let notify_merged = document
        .get("notify")
        .and_then(toml::Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .any(|item| item.as_str().is_some_and(is_managed_notify))
        });
    let pairs = codex_trust_rekey_pairs(home, account_directory);
    // 재키잉이 추가할 항목이 없으면 현행이다(파싱은 위에서 이미 성공했으므로
    // None은 "변경 불요"만 뜻한다). notify는 이 판정에 관여시키지 않는다.
    let trust_rekeyed = merged_codex_overlay_config(&current, None, &pairs).is_none();
    CodexOverlayWiring {
        notify_merged,
        trust_rekeyed,
    }
}

fn prepare_claude_overlay(
    home: &Path,
    account_directory: &Path,
    fail_after: Option<usize>,
) -> Result<Option<Unrefreshed>, String> {
    let prepared = prepare_reviewed_overlay(
        home,
        account_directory,
        &CLAUDE_OVERLAY_POLICY,
        FaultInjection::after(fail_after),
        None,
    )?;
    converge_optional_claude_state(home, account_directory.parent(), Some(account_directory));
    Ok(prepared)
}

fn converge_default_claude_state(home: &Path, dure_home: &Path) {
    let account_root = dure_home.join("accounts");
    match std::fs::symlink_metadata(&account_root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        _ => {}
    }
    // Whoever may change this folder can put another in the accounts' place. A
    // start on an account asks the same.
    #[cfg(windows)]
    if let Err(error) = platform::own_dure_root(dure_home) {
        report(LeftUndone::ClaudeSettings, &error);
        return;
    }
    converge_optional_claude_state(home, Some(&account_root), None);
}

fn converge_optional_claude_state(
    home: &Path,
    account_root: Option<&Path>,
    current_profile: Option<&Path>,
) {
    let Some(account_root) = account_root else {
        report(LeftUndone::ClaudeSettings, "credential_directory_untrusted");
        return;
    };
    if let Err(error) = claude_shared_state::converge(home, account_root, current_profile, None) {
        report(LeftUndone::ClaudeSettings, &error);
    }
}

/// Converge optional provider-default shared state while retaining the
/// provider's native home layout and credential/environment authority.
pub fn prepare_provider_default_profile_state(
    provider: &str,
    dure_home: &Path,
    platform_home: &Path,
) {
    if provider == "claude" {
        converge_default_claude_state(platform_home, dure_home);
    }
}

/// Validate the non-secret profile reference, harden its credential boundary,
/// synchronize reviewed shared state immediately before spawn, and only then
/// produce the private Host environment.
pub fn prepare_managed_provider_profile(
    provider: &str,
    home: &str,
    credential_id: Option<&str>,
    credential_directory: Option<&str>,
) -> Result<ProviderStateEnvironment, String> {
    prepare_managed_provider_profile_with_codex_notify(
        provider,
        home,
        credential_id,
        credential_directory,
        None,
    )
}

pub fn prepare_managed_provider_profile_with_codex_notify(
    provider: &str,
    home: &str,
    credential_id: Option<&str>,
    credential_directory: Option<&str>,
    codex_notify_command: Option<&str>,
) -> Result<ProviderStateEnvironment, String> {
    if credential_id.is_some() && credential_directory.is_some() {
        require_multiple_accounts(provider)?;
    }
    let Some(account_directory) =
        resolve_account_directory(provider, home, credential_id, credential_directory)?
    else {
        prepare_provider_default_profile_state(
            provider,
            &Path::new(home).join(app_home::DIR_NAME),
            Path::new(home),
        );
        return provider_default_state_environment(provider);
    };
    // The app has no log of its own yet, so here nobody hears of it.
    let _ = prepare_provider_profile_directory(
        provider,
        Path::new(home),
        &account_directory,
        codex_notify_command,
    )?;
    provider_state_environment(provider, home, account_directory)
}

/// Converge one authorized profile and return the exact environment for exec.
pub fn prepare_provider_profile_launch(
    provider: &str,
    dure_home: &Path,
    platform_home: &Path,
    account_directory: &Path,
    codex_notify_command: Option<&str>,
) -> Result<PreparedProviderProfileLaunch, String> {
    require_multiple_accounts(provider)?;
    let dure_home = require_owned_real_directory(dure_home, "Dure root")?;
    // Whoever may change it could put another folder of accounts there.
    #[cfg(windows)]
    platform::own_dure_root(&dure_home)?;
    let account_root = require_owned_real_directory(&dure_home.join("accounts"), "account root")?;
    let before = require_owned_real_directory(account_directory, "profile directory")?;
    let expected_prefix = format!("{provider}-");
    if before.parent() != Some(account_root.as_path())
        || !before
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(&expected_prefix))
    {
        return Err(typed_error(
            "credential_directory_untrusted",
            "profile is outside the provider account root",
        ));
    }
    let identity = |path: &Path| {
        Entry::at(path).map(|entry| entry.id()).map_err(|error| {
            typed_error(
                "credential_directory_untrusted",
                format!("inspect profile directory: {error}"),
            )
        })
    };
    let before_id = identity(&before)?;
    let unrefreshed =
        prepare_provider_profile_directory(provider, platform_home, &before, codex_notify_command)?;
    let after = require_owned_real_directory(account_directory, "profile directory")?;
    let directory_id = identity(&after)?;
    if before != after || before_id != directory_id {
        return Err(typed_error(
            "credential_directory_untrusted",
            "profile changed while it was prepared",
        ));
    }
    let home = platform_home
        .to_str()
        .ok_or_else(|| typed_error("credential_directory_untrusted", "home is not UTF-8"))?;
    let environment = provider_state_environment(provider, home, after.clone())?;
    Ok(PreparedProviderProfileLaunch {
        directory: after,
        directory_id,
        environment,
        unrefreshed,
    })
}

/// Converge one already-authorized provider profile immediately before exec.
/// Returns what kept its settings files as they were, when something did.
fn prepare_provider_profile_directory(
    provider: &str,
    home: &Path,
    account_directory: &Path,
    codex_notify_command: Option<&str>,
) -> Result<Option<Unrefreshed>, String> {
    require_multiple_accounts(provider)?;
    // A provider that keeps the account's login in its folder starts only
    // while no other user can read that login.
    if let Some(invocation) = dure_app::provider_account_invocation_v1(provider) {
        platform::require_private_login(invocation, account_directory)
            .map_err(|refusal| typed_error(refusal.code(), refusal.message()))?;
    }
    #[cfg(unix)]
    conversation_sharing::prepare_launch(provider, home, account_directory);
    match provider {
        "codex" => prepare_codex_overlay(home, account_directory, None, codex_notify_command),
        "claude" => prepare_claude_overlay(home, account_directory, None),
        _ => Ok(None),
    }
}

fn ensure_overlay_with_codex_notify(
    provider: &str,
    home: &str,
    account_dir: &str,
    codex_notify_command: Option<&str>,
) -> Result<(), String> {
    let account_directory = resolve_account_directory(
        provider,
        home,
        Some("legacy-pty-profile"),
        Some(account_dir),
    )?
    .ok_or_else(|| typed_error("credential_reference_required", "profile is required"))?;
    match provider {
        "codex" | "claude" => prepare_provider_profile_directory(
            provider,
            Path::new(home),
            &account_directory,
            codex_notify_command,
        )
        .map(drop),
        _ => Err(format!("unsupported overlay provider: {provider}")),
    }
}

#[cfg(test)]
fn prepare_codex_overlay_for_test(
    home: &Path,
    account_directory: &Path,
    fail_after: Option<usize>,
) -> Result<Option<Unrefreshed>, String> {
    prepare_codex_overlay(home, account_directory, fail_after, None)
}

#[cfg(test)]
fn sync_codex_overlay_config_for_test(
    home: &Path,
    account: &Path,
    notify: Option<&str>,
) -> Result<(), String> {
    let mut transaction = OverlayTransaction::default();
    sync_codex_overlay_config(
        home,
        account,
        notify,
        None,
        &mut transaction,
        &mut SettingsKeeper::open(
            kept_settings::CODEX_FILES,
            account,
            &home.join(".codex"),
            DiskFault::default(),
        ),
        &mut FaultInjection::default(),
    )?;
    transaction.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_defaults_remove_inherited_credential_selectors() {
        let codex = managed_provider_state_environment("codex", "/unused", None, None).unwrap();
        assert_eq!(
            serde_json::to_value(codex).unwrap(),
            serde_json::json!({
                "CODEX_HOME": null,
                "CODEX_SQLITE_HOME": null,
            })
        );

        let claude = managed_provider_state_environment("claude", "/unused", None, None).unwrap();
        assert_eq!(
            serde_json::to_value(claude).unwrap(),
            serde_json::json!({
                "ANTHROPIC_CONFIG_DIR": null,
                "CLAUDE_CONFIG_DIR": null,
            })
        );
    }

    #[test]
    fn kimi_provider_default_removes_its_inherited_credential_selector() {
        let kimi = managed_provider_state_environment("kimi", "/unused", None, None).unwrap();
        assert_eq!(
            serde_json::to_value(kimi).unwrap(),
            serde_json::json!({ "KIMI_CODE_HOME": null })
        );
    }

    #[test]
    fn selected_provider_profiles_remove_ambient_auth_overrides() {
        let root = tempfile::tempdir().unwrap();
        let canonical_codex = root.path().join(".codex");
        let codex_profile = root.path().join("codex-profile");
        let claude_profile = root.path().join("claude-profile");
        let kimi_profile = root.path().join("kimi-profile");
        for directory in [
            &canonical_codex,
            &codex_profile,
            &claude_profile,
            &kimi_profile,
        ] {
            std::fs::create_dir(directory).unwrap();
        }
        let canonical_codex = dunce::canonicalize(canonical_codex).unwrap();
        let home = root.path().to_str().unwrap();

        let codex = provider_state_environment("codex", home, codex_profile.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(codex).unwrap(),
            serde_json::json!({
                "CODEX_ACCESS_TOKEN": null,
                "CODEX_API_KEY": null,
                "CODEX_HOME": codex_profile,
                "CODEX_SQLITE_HOME": canonical_codex,
                "OPENAI_API_KEY": null,
                "OPENAI_FEDERATION_RULE_ID": null,
                "OPENAI_IDENTITY_TOKEN_FILE": null,
            })
        );

        let claude = provider_state_environment("claude", home, claude_profile.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(claude).unwrap(),
            serde_json::json!({
                "ANTHROPIC_CONFIG_DIR": claude_profile,
                "ANTHROPIC_API_KEY": null,
                "ANTHROPIC_AUTH_TOKEN": null,
                "ANTHROPIC_FEDERATION_RULE_ID": null,
                "ANTHROPIC_ORGANIZATION_ID": null,
                "ANTHROPIC_PROFILE": null,
                "CLAUDE_CODE_OAUTH_TOKEN": null,
                "CLAUDE_CODE_USE_ANTHROPIC_AWS": null,
                "CLAUDE_CODE_USE_BEDROCK": null,
                "CLAUDE_CODE_USE_FOUNDRY": null,
                "CLAUDE_CODE_USE_MANTLE": null,
                "CLAUDE_CODE_USE_VERTEX": null,
                "CLAUDE_CONFIG_DIR": claude_profile,
            })
        );

        let kimi = provider_state_environment("kimi", home, kimi_profile.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(kimi).unwrap(),
            serde_json::json!({
                "KIMI_CODE_CUSTOM_HEADERS": null,
                "KIMI_CODE_HOME": kimi_profile,
                "KIMI_MODEL_API_KEY": null,
                "KIMI_MODEL_BASE_URL": null,
                "KIMI_MODEL_NAME": null,
                "KIMI_MODEL_PROVIDER_TYPE": null,
                "KIMI_WEB_FETCH_API_KEY": null,
                "KIMI_WEB_FETCH_BASE_URL": null,
                "KIMI_WEB_SEARCH_API_KEY": null,
                "KIMI_WEB_SEARCH_BASE_URL": null,
            })
        );
    }

    #[test]
    fn codex_overlay_allowlists_never_include_credentials_or_sqlite_files() {
        assert!(!CODEX_SHARED_DIRECTORIES.contains(&"auth.json"));
        assert!(!CODEX_SHARED_TOOLING_DIRECTORIES.contains(&"auth.json"));
        assert!(!CODEX_APPEND_FILES.contains(&"auth.json"));
        assert!(!CODEX_SPAWN_SYNC_FILES.contains(&"auth.json"));
        assert!(
            CODEX_SHARED_DIRECTORIES
                .iter()
                .all(|name| !name.ends_with(".sqlite"))
        );
        assert!(CODEX_APPEND_FILES.contains(&"history.jsonl"));
        assert!(CODEX_SHARED_TOOLING_DIRECTORIES.contains(&"packages/standalone"));
        assert!(CODEX_SPAWN_SYNC_FILES.contains(&"config.toml"));
    }

    #[test]
    fn codex_notify_merge_prepends_managed_script_and_chains_user_notify() {
        let merged = merged_codex_overlay_config(
            "model = \"gpt-5.6\"\nnotify = [\"/usr/local/bin/my-notify\", \"--flag\"]\n\n[projects.\"/a\"]\ntrust_level = \"trusted\"\n",
            Some("/ctl/managed-codex-notify.sh"),
            &[],
        )
        .unwrap();
        let document: toml::Table = toml::from_str(&merged).unwrap();
        let notify: Vec<&str> = document["notify"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap())
            .collect();
        assert_eq!(
            notify,
            [
                "/ctl/managed-codex-notify.sh",
                "/usr/local/bin/my-notify",
                "--flag"
            ]
        );
        // 사용자 설정의 나머지는 의미 보존된다.
        assert_eq!(document["model"].as_str(), Some("gpt-5.6"));
        assert_eq!(
            document["projects"]["/a"]["trust_level"].as_str(),
            Some("trusted")
        );
    }

    #[test]
    fn codex_notify_merge_is_idempotent_across_channels_and_respawns() {
        // canonical config가 없어 이전 합성본이 남은 경우: 기존 managed 항목
        // (다른 채널 포함)은 걷어내고 현재 채널 것 하나만 앞에 선다.
        let merged = merged_codex_overlay_config(
            "notify = [\"/old-channel/managed-codex-notify.sh\", \"/user/notify\"]\n",
            Some("/new-channel/managed-codex-notify.sh"),
            &[],
        )
        .unwrap();
        let document: toml::Table = toml::from_str(&merged).unwrap();
        let notify: Vec<&str> = document["notify"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap())
            .collect();
        assert_eq!(
            notify,
            ["/new-channel/managed-codex-notify.sh", "/user/notify"]
        );
    }

    #[test]
    fn codex_trust_rekey_clones_canonical_hook_trust_to_overlay_paths() {
        let pairs = vec![(
            "/home/.codex/hooks.json:".to_string(),
            "/home/.dure/accounts/codex-a/hooks.json:".to_string(),
        )];
        let current = concat!(
            "model = \"gpt-5.6\"\n\n",
            "[hooks.state.\"/home/.codex/hooks.json:stop:0:0\"]\n",
            "trusted_hash = \"sha256:aaaa\"\n\n",
            "[hooks.state.\"/home/.codex/hooks.json.bak:stop:0:0\"]\n",
            "trusted_hash = \"sha256:bbbb\"\n\n",
            "[hooks.state.\"/proj/.codex/hooks.json:session_start:0:0\"]\n",
            "trusted_hash = \"sha256:cccc\"\n",
        );
        let merged = merged_codex_overlay_config(current, None, &pairs).unwrap();
        let document: toml::Table = toml::from_str(&merged).unwrap();
        let state = document["hooks"]["state"].as_table().unwrap();
        // canonical 항목은 유지, 오버레이 키가 같은 해시로 복제된다.
        assert_eq!(
            state["/home/.dure/accounts/codex-a/hooks.json:stop:0:0"]["trusted_hash"].as_str(),
            Some("sha256:aaaa")
        );
        assert!(state.contains_key("/home/.codex/hooks.json:stop:0:0"));
        // 접두는 구분자(:) 포함 정확 매칭 — .bak 등 유사 경로는 건드리지 않는다.
        assert!(
            !state
                .keys()
                .any(|key| key.contains("codex-a/hooks.json.bak"))
        );
        // 무관한 프로젝트 경로 신뢰는 그대로.
        assert_eq!(state.len(), 4);
        // 멱등: 같은 입력을 다시 합성하면 변경 없음(None).
        assert!(merged_codex_overlay_config(&merged, None, &pairs).is_none());
    }

    #[test]
    fn codex_trust_rekey_without_changes_leaves_bytes_untouched() {
        // 재키잉 대상도 notify도 없으면 재포맷조차 하지 않는다 — spawn-sync
        // 바이트 동일성(concurrent prepare 테스트의 전제)을 보존한다.
        assert!(merged_codex_overlay_config("shared=true", None, &[]).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn codex_trust_rekey_applies_through_overlay_preparation() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(canonical.join("sessions")).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(canonical.join("hooks.json"), b"{\"hooks\":{}}").unwrap();
        let canonical_hooks = std::fs::canonicalize(canonical.join("hooks.json")).unwrap();
        std::fs::write(
            canonical.join("config.toml"),
            format!(
                "[hooks.state.\"{}:stop:0:0\"]\ntrusted_hash = \"sha256:dddd\"\n",
                canonical_hooks.display()
            ),
        )
        .unwrap();
        prepare_codex_overlay_for_test(&home, &account, None).unwrap();
        let overlay_hooks = std::fs::canonicalize(&account).unwrap().join("hooks.json");
        let merged: toml::Table =
            toml::from_str(&std::fs::read_to_string(account.join("config.toml")).unwrap()).unwrap();
        let state = merged["hooks"]["state"].as_table().unwrap();
        assert_eq!(
            state[&format!("{}:stop:0:0", overlay_hooks.display())]["trusted_hash"].as_str(),
            Some("sha256:dddd")
        );
    }

    #[cfg(unix)]
    #[test]
    fn memory_idle_entry_survives_account_switch_and_repeated_preparation() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        std::fs::create_dir_all(&canonical).unwrap();
        let source = r#"
[mcp_servers.memory]
command = "/immutable/bin/dure-control-plane"
args = ["mcp-memory-relay", "--node", "/pinned/node", "--worker", "/pinned/memory.js", "--memory-file", "/existing/graph.jsonl"]
tool_timeout_sec = 60
disabled_tools = ["delete_entities"]
[mcp_servers.memory.env]
MEMORY_FILE_PATH = "/existing/graph.jsonl"
[mcp_servers.keep]
command = "/unchanged/server"
"#;
        std::fs::write(canonical.join("config.toml"), source).unwrap();
        let expected: toml::Table = toml::from_str(source).unwrap();
        for name in ["first", "second", "first"] {
            let account = home.join(format!(".dure/accounts/codex-{name}"));
            std::fs::create_dir_all(&account).unwrap();
            prepare_codex_overlay_for_test(&home, &account, None).unwrap();
            let actual: toml::Table =
                toml::from_str(&std::fs::read_to_string(account.join("config.toml")).unwrap())
                    .unwrap();
            assert_eq!(actual["mcp_servers"], expected["mcp_servers"]);
        }
        assert_eq!(
            std::fs::read_to_string(canonical.join("config.toml")).unwrap(),
            source
        );
    }

    #[test]
    fn concurrent_codex_notify_syncs_never_share_a_staging_file() {
        // Several panes can switch into the same account at once (a deferred
        // credential switch batch after a reload). A staging path shared by
        // those writers lets one rename a file another is still truncating,
        // publishing a truncated config.toml into the live account directory.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("config.toml"), "model = \"gpt-5.6\"\n").unwrap();
        let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let observed = std::sync::Arc::clone(&observed);
                scope.spawn(move || {
                    let staging = unique_sidecar_path(&dir.join("config.toml"), "notify").unwrap();
                    observed.lock().unwrap().push(staging);
                });
            }
        });
        let staging_paths = observed.lock().unwrap().clone();
        let unique: std::collections::BTreeSet<&PathBuf> = staging_paths.iter().collect();
        assert_eq!(unique.len(), staging_paths.len());
        for staging in &staging_paths {
            assert_eq!(staging.parent(), Some(dir));
            assert_ne!(
                staging.file_name(),
                Some(std::ffi::OsStr::new("config.toml"))
            );
        }
    }

    #[test]
    fn codex_notify_overlay_sync_leaves_no_staging_file_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("config.toml"), "model = \"gpt-5.6\"\n").unwrap();
        sync_codex_overlay_config_for_test(tmp.path(), dir, Some("/ctl/managed-codex-notify.sh"))
            .unwrap();
        let leftovers: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "config.toml")
            .collect();
        assert!(
            leftovers.is_empty(),
            "leftover staging files: {leftovers:?}"
        );
    }

    #[test]
    fn codex_notify_overlay_write_is_owner_only_and_idempotent() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("config.toml"), "model = \"gpt-5.6\"\n").unwrap();
        sync_codex_overlay_config_for_test(tmp.path(), dir, Some("/ctl/managed-codex-notify.sh"))
            .unwrap();
        let path = dir.join("config.toml");
        dure_private_files::assert_owner_regular_file(&path).unwrap();
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let merged = std::fs::read_to_string(&path).unwrap();
        assert!(merged.contains("managed-codex-notify.sh"));
        // 같은 스크립트로 재실행하면 파일이 그대로다(불필요한 재작성 없음).
        sync_codex_overlay_config_for_test(tmp.path(), dir, Some("/ctl/managed-codex-notify.sh"))
            .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), merged);
    }

    #[test]
    fn codex_notify_merge_declines_rather_than_destroys_unknown_shapes() {
        // 파싱 불가 → 주입 포기(사용자 파일 그대로).
        assert!(merged_codex_overlay_config("model = [broken", Some("/ctl/s.sh"), &[]).is_none());
        // notify가 문자열 배열이 아니면 추측 편집하지 않는다.
        assert!(
            merged_codex_overlay_config("notify = \"prog\"\n", Some("/ctl/s.sh"), &[]).is_none()
        );
        assert!(merged_codex_overlay_config("notify = [1, 2]\n", Some("/ctl/s.sh"), &[]).is_none());
        // 빈 문서에는 notify만 선다.
        let merged =
            merged_codex_overlay_config("", Some("/ctl/managed-codex-notify.sh"), &[]).unwrap();
        let document: toml::Table = toml::from_str(&merged).unwrap();
        assert_eq!(
            document["notify"].as_array().unwrap()[0].as_str(),
            Some("/ctl/managed-codex-notify.sh")
        );
    }

    #[test]
    fn claude_overlay_allowlists_keep_credentials_and_identity_metadata_private() {
        assert!(!CLAUDE_SHARED_DIRECTORIES.contains(&".credentials.json"));
        assert!(!CLAUDE_APPEND_FILES.contains(&".credentials.json"));
        assert!(!CLAUDE_SPAWN_SYNC_FILES.contains(&".credentials.json"));
        assert!(!CLAUDE_SHARED_DIRECTORIES.contains(&".claude.json"));
        assert!(!CLAUDE_APPEND_FILES.contains(&".claude.json"));
        assert!(!CLAUDE_SPAWN_SYNC_FILES.contains(&".claude.json"));
        assert!(CLAUDE_SHARED_DIRECTORIES.contains(&"projects"));
        assert!(CLAUDE_SHARED_DIRECTORIES.contains(&"plugins"));
        assert!(CLAUDE_SHARED_DIRECTORIES.contains(&"skills"));
        assert!(CLAUDE_APPEND_FILES.contains(&"history.jsonl"));
        assert!(CLAUDE_SPAWN_SYNC_FILES.contains(&"settings.json"));
    }

    #[cfg(unix)]
    #[test]
    fn account_profile_creation_accepts_the_exact_dure_compatibility_alias() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(home.join(".dure")).unwrap();
        std::os::unix::fs::symlink(".dure", home.join(".hebbian")).unwrap();

        for provider in ["codex", "claude", "kimi", "antigravity"] {
            let profile =
                create_account_profile_directory(provider, home.to_str().unwrap(), "work").unwrap();
            assert_eq!(
                profile,
                std::fs::canonicalize(home.join(format!(".dure/accounts/{provider}-work")))
                    .unwrap()
            );
        }

        let absolute_home = tmp.path().join("absolute-home");
        std::fs::create_dir(&absolute_home).unwrap();
        std::fs::create_dir(absolute_home.join(".dure")).unwrap();
        std::os::unix::fs::symlink(absolute_home.join(".dure"), absolute_home.join(".hebbian"))
            .unwrap();
        assert!(
            create_account_profile_directory("codex", absolute_home.to_str().unwrap(), "migrated",)
                .is_ok()
        );
    }

    #[cfg(unix)]
    #[test]
    fn first_setup_uses_only_the_selected_private_account_and_no_task() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("someone's home");
        std::fs::create_dir(&home).unwrap();
        let profile =
            create_account_profile_directory("antigravity", home.to_str().unwrap(), "work")
                .unwrap();
        let root = home.join(".dure");
        let setup = |dir: &Path| antigravity_setup_command(&root, dir.to_str().unwrap());
        assert!(setup(&home).is_none());
        assert!(setup(&profile).is_none(), "signed out");
        let agy = dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1;
        let [_, login] = agy.login_directories(&profile);
        for suffix in ["", "-session"] {
            std::fs::write(
                login.join(format!("antigravity-oauth-token-unified{suffix}")),
                "",
            )
            .unwrap();
        }
        agy.secure_login(&profile).unwrap();
        let words = dure_app::shell_words::split(&setup(&profile).unwrap()).unwrap();
        assert_eq!(words[0], "env");
        assert!(
            words
                .windows(2)
                .any(|pair| pair == ["-u", "GEMINI_API_KEY"])
        );
        assert_eq!(
            &words[words.len() - 4..],
            [
                "AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1",
                "agy",
                "--gemini_dir",
                profile.join(".gemini").to_str().unwrap()
            ]
        );
        std::fs::set_permissions(
            login.join("antigravity-oauth-token-unified"),
            std::os::unix::fs::PermissionsExt::from_mode(0o644),
        )
        .unwrap();
        assert!(setup(&profile).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn an_antigravity_account_launches_on_its_folder_only_while_its_login_is_private() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let profile =
            create_account_profile_directory("antigravity", home.to_str().unwrap(), "work")
                .unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&profile), 0o700);
        // Of the person's own agy state, only the conversation folders this
        // account links are made where they were missing.
        let shared = home.canonicalize().unwrap().join(".gemini/antigravity-cli");
        let mut made: Vec<_> = std::fs::read_dir(&shared)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        made.sort();
        assert_eq!(made, ["annotations", "brain", "conversations", "presence"]);
        for name in made {
            assert_eq!(
                std::fs::read_link(profile.join(".gemini/antigravity-cli").join(&name)).unwrap(),
                shared.join(&name)
            );
        }
        let launch = || {
            prepare_provider_profile_launch(
                "antigravity",
                &home.join(".dure"),
                &home,
                &profile,
                None,
            )
        };
        assert_eq!(
            serde_json::to_value(launch().unwrap().into_environment()).unwrap(),
            serde_json::json!({
                "AGY_ADC_AUTH": null,
                "DURE_ANTIGRAVITY_CONFIG_DIR": profile,
                "GEMINI_API_KEY": null,
                "GOOGLE_API_KEY": null,
                "GOOGLE_APPLICATION_CREDENTIALS": null,
                "GOOGLE_GENAI_USE_VERTEXAI": null,
            })
        );
        let login = profile.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&login).unwrap();
        let token = login.join("antigravity-oauth-token-unified");
        std::fs::write(&token, b"token").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(launch().is_ok());
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
        let refused = launch().err().unwrap();
        assert!(
            refused.starts_with("provider_account_login_exposed: "),
            "{refused}"
        );
        assert!(!refused.contains("token") && !refused.contains(".gemini"));
        assert_eq!(mode(&token), 0o644);
    }

    #[cfg(unix)]
    #[test]
    fn removing_an_account_deletes_only_its_own_folder_with_its_login() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let dure = home.join(".dure");
        let profile =
            create_account_profile_directory("antigravity", home.to_str().unwrap(), "work")
                .unwrap();
        let other = create_account_profile_directory("antigravity", home.to_str().unwrap(), "home")
            .unwrap();
        let login = profile.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&login).unwrap();
        std::fs::write(login.join("antigravity-oauth-token-unified"), b"token").unwrap();
        // The folder's own links are removed, never followed.
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), b"keep").unwrap();
        std::os::unix::fs::symlink(&outside, profile.join("linked")).unwrap();

        for refused in ["codex-work", "antigravity-../x", "antigravity-a/b"] {
            assert!(
                remove_account_profile_directory_at_app_root("antigravity", &dure, refused)
                    .is_err(),
                "{refused}"
            );
        }
        assert_eq!(
            remove_account_profile_directory_at_app_root("antigravity", &dure, "antigravity-work"),
            Ok(true)
        );
        assert!(!profile.exists());
        assert!(other.is_dir());
        assert_eq!(std::fs::read(outside.join("keep")).unwrap(), b"keep");
        assert_eq!(
            remove_account_profile_directory_at_app_root("antigravity", &dure, "antigravity-work"),
            Ok(false)
        );
        // A link in the account root is refused, and what it names is kept.
        std::os::unix::fs::symlink(&outside, dure.join("accounts/antigravity-linked")).unwrap();
        assert!(
            remove_account_profile_directory_at_app_root(
                "antigravity",
                &dure,
                "antigravity-linked"
            )
            .is_err()
        );
        assert!(outside.join("keep").exists());
    }

    #[test]
    fn only_a_new_account_directory_is_a_first_sign_in() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join(".dure");
        let prepare = || {
            create_account_profile_directory_with_status("codex", &root, home.path(), "work")
                .unwrap()
        };
        let (path, created) = prepare();
        assert!(created);
        let (kept, created) = prepare();
        assert_eq!(kept, path);
        assert!(!created);
    }

    #[cfg(unix)]
    #[test]
    fn account_profile_creation_is_private_idempotent_and_rejects_a_symlink_root() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let profile =
            create_account_profile_directory("codex", home.to_str().unwrap(), "work").unwrap();
        let repeated =
            create_account_profile_directory("codex", home.to_str().unwrap(), "work").unwrap();
        assert_eq!(profile, repeated);
        assert_eq!(
            std::fs::metadata(home.join(".dure/accounts"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&profile).unwrap().permissions().mode() & 0o777,
            0o700
        );

        let other_home = tmp.path().join("other-home");
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&other_home).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, other_home.join(".dure")).unwrap();
        let error = create_account_profile_directory("codex", other_home.to_str().unwrap(), "work")
            .unwrap_err();
        assert!(error.starts_with("credential_directory_untrusted:"));
        assert!(!error.contains("Hebbian root"));
        assert!(!outside.join("accounts").exists());

        let legacy_home = tmp.path().join("legacy-home");
        let legacy_outside = tmp.path().join("legacy-outside");
        std::fs::create_dir(&legacy_home).unwrap();
        std::fs::create_dir(&legacy_outside).unwrap();
        std::os::unix::fs::symlink(&legacy_outside, legacy_home.join(".hebbian")).unwrap();
        let error =
            create_account_profile_directory("codex", legacy_home.to_str().unwrap(), "work")
                .unwrap_err();
        assert!(error.starts_with("credential_directory_untrusted:"));
        assert!(!legacy_home.join(".dure").exists());
        assert!(!legacy_outside.join("accounts").exists());

        let unmigrated_home = tmp.path().join("unmigrated-home");
        std::fs::create_dir(&unmigrated_home).unwrap();
        std::fs::create_dir(unmigrated_home.join(".hebbian")).unwrap();
        let error =
            create_account_profile_directory("codex", unmigrated_home.to_str().unwrap(), "work")
                .unwrap_err();
        assert!(error.starts_with("credential_directory_untrusted:"));
        assert!(error.contains("must be migrated to .dure"));
        assert!(!unmigrated_home.join(".dure").exists());
    }

    #[test]
    fn managed_codex_profile_resolves_to_private_auth_and_shared_sqlite_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-crispy");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();

        let environment = managed_provider_state_environment(
            "codex",
            home.to_str().unwrap(),
            Some("acc-crispy"),
            Some(account.to_str().unwrap()),
        );
        let environment = environment.unwrap();

        assert_eq!(
            environment.values().get("CODEX_HOME").map(String::as_str),
            dunce::canonicalize(&account).unwrap().to_str()
        );
        assert_eq!(
            environment
                .values()
                .get("CODEX_SQLITE_HOME")
                .map(String::as_str),
            dunce::canonicalize(&canonical).unwrap().to_str()
        );
    }

    #[cfg(unix)]
    #[test]
    fn prepare_claude_profile_shares_reviewed_state_but_not_auth_or_identity_metadata() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".claude");
        let account = home.join(".dure/accounts/claude-work");
        std::fs::create_dir_all(canonical.join("projects")).unwrap();
        std::fs::create_dir_all(canonical.join("plugins")).unwrap();
        std::fs::create_dir_all(canonical.join("skills")).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(canonical.join("history.jsonl"), b"shared-history\n").unwrap();
        std::fs::write(canonical.join("settings.json"), b"{\"theme\":\"shared\"}").unwrap();
        std::fs::write(
            home.join(".claude.json"),
            b"{\"oauthAccount\":\"canonical\"}",
        )
        .unwrap();
        std::fs::write(account.join(".credentials.json"), b"{\"account\":\"work\"}").unwrap();
        std::fs::write(account.join(".claude.json"), b"{\"oauthAccount\":\"work\"}").unwrap();
        std::fs::set_permissions(
            account.join(".credentials.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();

        let environment = prepare_managed_provider_profile(
            "claude",
            home.to_str().unwrap(),
            Some("acc-work"),
            Some(account.to_str().unwrap()),
        )
        .unwrap();

        assert_eq!(
            environment
                .values()
                .get("CLAUDE_CONFIG_DIR")
                .map(String::as_str),
            std::fs::canonicalize(&account).unwrap().to_str()
        );
        let canonical_resolved = std::fs::canonicalize(&canonical).unwrap();
        for name in ["projects", "plugins", "skills"] {
            assert_eq!(
                std::fs::read_link(account.join(name)).unwrap(),
                canonical_resolved.join(name)
            );
        }
        let canonical_history = std::fs::metadata(canonical.join("history.jsonl")).unwrap();
        let account_history = std::fs::metadata(account.join("history.jsonl")).unwrap();
        assert_eq!(
            (canonical_history.dev(), canonical_history.ino()),
            (account_history.dev(), account_history.ino())
        );
        assert_eq!(
            std::fs::read(account.join("settings.json")).unwrap(),
            b"{\"theme\":\"shared\"}"
        );
        assert_eq!(
            std::fs::read(account.join(".credentials.json")).unwrap(),
            b"{\"account\":\"work\"}"
        );
        assert_eq!(
            std::fs::metadata(account.join(".credentials.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read(account.join(".claude.json")).unwrap(),
            b"{\"oauthAccount\":\"work\"}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn current_legacy_claude_profile_is_upgraded_without_replacing_private_state() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".claude");
        let account = home.join(".dure/accounts/claude-legacy");
        std::fs::create_dir_all(canonical.join("projects")).unwrap();
        std::fs::create_dir_all(canonical.join("plugins")).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::os::unix::fs::symlink(
            std::fs::canonicalize(canonical.join("projects")).unwrap(),
            account.join("projects"),
        )
        .unwrap();
        std::fs::write(account.join(".claude.json"), b"{\"profile\":\"legacy\"}").unwrap();

        let prepared =
            create_account_profile_directory("claude", home.to_str().unwrap(), "legacy").unwrap();

        assert_eq!(prepared, std::fs::canonicalize(&account).unwrap());
        assert_eq!(
            std::fs::read_link(account.join("projects")).unwrap(),
            std::fs::canonicalize(canonical.join("projects")).unwrap()
        );
        assert_eq!(
            std::fs::read_link(account.join("plugins")).unwrap(),
            std::fs::canonicalize(canonical.join("plugins")).unwrap()
        );
        assert_eq!(
            std::fs::read(account.join(".claude.json")).unwrap(),
            b"{\"profile\":\"legacy\"}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn claude_file_credentials_are_profile_local_owner_only() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".claude");
        let account = home.join(".dure/accounts/claude-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(canonical.join(".credentials.json"), b"canonical-secret").unwrap();
        std::fs::hard_link(
            canonical.join(".credentials.json"),
            account.join(".credentials.json"),
        )
        .unwrap();

        let error = prepare_managed_provider_profile(
            "claude",
            home.to_str().unwrap(),
            Some("acc-work"),
            Some(account.to_str().unwrap()),
        )
        .unwrap_err();
        assert!(error.starts_with("credential_file_untrusted:"));
        assert_eq!(
            std::fs::read(canonical.join(".credentials.json")).unwrap(),
            b"canonical-secret"
        );

        std::fs::remove_file(account.join(".credentials.json")).unwrap();
        std::fs::write(account.join(".credentials.json"), b"profile-secret").unwrap();
        prepare_managed_provider_profile(
            "claude",
            home.to_str().unwrap(),
            Some("acc-work"),
            Some(account.to_str().unwrap()),
        )
        .unwrap();
        let metadata = std::fs::metadata(account.join(".credentials.json")).unwrap();
        assert_eq!(metadata.nlink(), 1);
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn outbound_credential_read_is_backend_allowlisted_owner_only_and_bounded() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(account.join("auth.json"), b"reviewed-credential").unwrap();
        std::fs::set_permissions(
            account.join("auth.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();

        let (name, bytes) =
            read_profile_credential("codex", home.to_str().unwrap(), account.to_str().unwrap())
                .unwrap();
        assert_eq!(name, "auth.json");
        assert_eq!(bytes, b"reviewed-credential");
        assert_eq!(
            std::fs::metadata(account.join("auth.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        std::fs::write(
            account.join("auth.json"),
            vec![0_u8; MAX_TRANSFER_CREDENTIAL_BYTES as usize + 1],
        )
        .unwrap();
        let error =
            read_profile_credential("codex", home.to_str().unwrap(), account.to_str().unwrap())
                .unwrap_err();
        assert!(error.starts_with("credential_transfer_too_large:"));
    }

    #[test]
    fn managed_provider_profile_rejects_partial_or_unowned_references() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let account = home.join(".dure/accounts/codex-work");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&account).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        assert!(
            managed_provider_state_environment(
                "codex",
                home.to_str().unwrap(),
                Some("acc-work"),
                None,
            )
            .unwrap_err()
            .starts_with("credential_directory_required:")
        );
        assert!(
            managed_provider_state_environment(
                "codex",
                home.to_str().unwrap(),
                None,
                Some(account.to_str().unwrap()),
            )
            .unwrap_err()
            .starts_with("credential_reference_required:")
        );
        assert!(
            managed_provider_state_environment(
                "codex",
                home.to_str().unwrap(),
                Some("acc-outside"),
                Some(outside.to_str().unwrap()),
            )
            .unwrap_err()
            .starts_with("credential_directory_untrusted:")
        );
    }

    #[cfg(unix)]
    #[test]
    fn prepare_codex_profile_builds_only_reviewed_shared_state_and_hardens_credentials() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(canonical.join("sessions")).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(canonical.join("auth.json"), b"{\"account\":\"canonical\"}").unwrap();
        std::fs::write(canonical.join("config.toml"), b"model='shared'").unwrap();
        std::fs::write(canonical.join("history.jsonl"), b"shared-history\n").unwrap();
        std::fs::write(canonical.join("state_5.sqlite"), b"canonical-db").unwrap();
        std::fs::write(canonical.join("future-provider-state.json"), b"unknown").unwrap();
        std::fs::create_dir(canonical.join("future-provider-state")).unwrap();
        std::fs::write(account.join("auth.json"), b"{\"account\":\"work\"}").unwrap();
        std::fs::set_permissions(
            account.join("auth.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();

        let environment = prepare_managed_provider_profile(
            "codex",
            home.to_str().unwrap(),
            Some("acc-work"),
            Some(account.to_str().unwrap()),
        )
        .unwrap();

        let canonical_resolved = std::fs::canonicalize(&canonical).unwrap();
        let canonical_string = canonical_resolved.to_string_lossy().into_owned();
        assert_eq!(
            environment.values().get("CODEX_SQLITE_HOME"),
            Some(&canonical_string)
        );
        assert!(
            account
                .join("sessions")
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_link(account.join("sessions")).unwrap(),
            canonical_resolved.join("sessions")
        );
        assert_eq!(
            std::fs::read(account.join("config.toml")).unwrap(),
            b"model='shared'"
        );
        let canonical_history = std::fs::metadata(canonical.join("history.jsonl")).unwrap();
        let account_history = std::fs::metadata(account.join("history.jsonl")).unwrap();
        assert_eq!(
            (canonical_history.dev(), canonical_history.ino()),
            (account_history.dev(), account_history.ino())
        );
        assert!(!account.join("state_5.sqlite").exists());
        assert!(!account.join("future-provider-state.json").exists());
        assert!(!account.join("future-provider-state").exists());
        assert_eq!(
            std::fs::metadata(&account).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(account.join("auth.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read(account.join("auth.json")).unwrap(),
            b"{\"account\":\"work\"}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn prepare_codex_profile_refuses_and_preserves_a_wrong_existing_target() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        let wrong = home.join("wrong-sessions");
        std::fs::create_dir_all(canonical.join("sessions")).unwrap();
        std::fs::create_dir_all(&wrong).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::os::unix::fs::symlink(&wrong, account.join("sessions")).unwrap();

        let error = prepare_managed_provider_profile(
            "codex",
            home.to_str().unwrap(),
            Some("acc-work"),
            Some(account.to_str().unwrap()),
        )
        .unwrap_err();

        assert!(error.starts_with("credential_overlay_wrong_target:"));
        assert_eq!(std::fs::read_link(account.join("sessions")).unwrap(), wrong);
    }

    #[cfg(unix)]
    #[test]
    fn prepare_codex_profile_rolls_back_only_new_entries_after_injected_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(canonical.join("sessions")).unwrap();
        std::fs::create_dir_all(canonical.join("skills")).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(account.join("auth.json"), b"keep-me").unwrap();

        let error = prepare_codex_overlay_for_test(&home, &account, Some(1)).unwrap_err();

        assert!(error.starts_with("credential_overlay_fault_injected:"));
        assert_eq!(
            std::fs::read(account.join("auth.json")).unwrap(),
            b"keep-me"
        );
        assert!(!account.join("sessions").exists());
        assert!(!account.join("skills").exists());
    }

    #[cfg(unix)]
    #[test]
    fn prepare_codex_profile_restores_replaced_config_after_injected_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(canonical.join("config.toml"), b"shared=true").unwrap();
        std::fs::write(account.join("config.toml"), b"prior=true").unwrap();

        let error = prepare_codex_overlay_for_test(&home, &account, Some(1)).unwrap_err();

        assert!(error.starts_with("credential_overlay_fault_injected:"));
        assert_eq!(
            std::fs::read(account.join("config.toml")).unwrap(),
            b"prior=true"
        );
        assert!(std::fs::read_dir(&account).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".hebbian-overlay-")
        }));
    }

    #[cfg(unix)]
    #[test]
    fn prepare_codex_profile_refuses_wrong_entry_type_and_profile_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account_root = home.join(".dure/accounts");
        let account = account_root.join("codex-work");
        std::fs::create_dir_all(canonical.join("sessions")).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::create_dir_all(account.join("sessions/own")).unwrap();

        let wrong_type = prepare_managed_provider_profile(
            "codex",
            home.to_str().unwrap(),
            Some("acc-work"),
            Some(account.to_str().unwrap()),
        )
        .unwrap_err();
        assert!(wrong_type.starts_with("credential_overlay_wrong_type:"));
        assert!(account.join("sessions").is_dir());

        let linked_profile = account_root.join("codex-linked");
        std::os::unix::fs::symlink(&account, &linked_profile).unwrap();
        let profile_error = prepare_managed_provider_profile(
            "codex",
            home.to_str().unwrap(),
            Some("acc-linked"),
            Some(linked_profile.to_str().unwrap()),
        )
        .unwrap_err();
        assert!(profile_error.starts_with("credential_directory_untrusted:"));
        assert!(
            linked_profile
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[cfg(unix)]
    #[test]
    fn prepare_codex_profile_rejects_a_hard_linked_credential() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(canonical.join("auth.json"), b"canonical-secret").unwrap();
        std::fs::hard_link(canonical.join("auth.json"), account.join("auth.json")).unwrap();

        let error = prepare_managed_provider_profile(
            "codex",
            home.to_str().unwrap(),
            Some("acc-work"),
            Some(account.to_str().unwrap()),
        )
        .unwrap_err();

        assert!(error.starts_with("credential_file_untrusted:"));
        assert_eq!(
            std::fs::read(canonical.join("auth.json")).unwrap(),
            b"canonical-secret"
        );
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_codex_profile_prepare_is_serialized_and_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(canonical.join("sessions")).unwrap();
        std::fs::create_dir_all(account.join("sessions")).unwrap();
        std::fs::write(canonical.join("config.toml"), b"shared=true").unwrap();

        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    start.wait();
                    prepare_codex_overlay_for_test(&home, &account, None).unwrap();
                });
            }
        });
        assert_eq!(
            std::fs::read_link(account.join("sessions")).unwrap(),
            std::fs::canonicalize(&canonical).unwrap().join("sessions")
        );
        assert_eq!(
            std::fs::read(account.join("config.toml")).unwrap(),
            b"shared=true"
        );
    }
}
