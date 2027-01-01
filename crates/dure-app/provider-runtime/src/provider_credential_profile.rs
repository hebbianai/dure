use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentRecoverySetAsideV1, DomainStoreErrorV1,
    PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1, ProviderAccountRoomV1,
    ProviderCredentialProfileDirectoryNameV1, ProviderCredentialProfileRegistrationV1,
    ProviderCredentialProfileStore, ProviderCredentialProfileV1, ProviderIdV1,
    ProviderOrganizationV1, ProviderRecoveryLoginV1, ProviderRecoveryPolicyV1,
    ProviderRecoverySignedOutV1, ProviderRecoveryUsageV1,
    provider_credential_environment_policy_v1,
};
use dure_provider_profile::login_evidence::ModelOwner;
use hmux_client::ProviderStateEnvironment;
use serde::Deserialize;

#[path = "provider_account_conversations.rs"]
mod account_conversations;
pub use account_conversations::SharingRefusalV1;
#[path = "provider_credential_profile_forget.rs"]
mod forget;
pub use forget::{AccountLookup, FORGET_OPERATION, ForgetProviderCredentialProfileBodyV1};
#[path = "provider_credential_profile_marker.rs"]
mod marker;

pub const FIRST_SETUP_OPEN: &str = "antigravity_first_setup_open";
pub const MULTIPLE_ACCOUNTS_UNSUPPORTED: &str = "credential_multiple_accounts_unsupported";

use crate::backend_log;
use crate::backend_log::event::{self, AccountProvider, SystemCode};
use crate::listed_sign_ins::{ListedSignIn, ListedSignIns};
use crate::owner_write_access::AccountDirectory;
use crate::project_catalog::only_the_user_writes;
use crate::provider_login_observation::{
    CODEX_CREDENTIAL_FILE, ClaudeAuthStatus, LoginSignedOutV1, ProviderLoginObservationV1,
    RegisteredLoginObservationV1, SignedOutObservation, StoredLoginV1, file_written_at_ms,
    keychain_item_written_at_ms,
};
use crate::provider_sign_in::ProviderSignIns;
use dure_provider_profile::claude_login::{self, StoredCredential, ask_claude_auth_status_detail};
use marker::{
    new_credential_generation, observe_profile_directory, publish_profile_generation,
    read_profile_generation, read_published_profile_generation, renew_profile_generation,
    reobserve_same_profile_directory,
};

/// Coarse-tick file systems can stamp a file's change time up to one scheduler
/// tick (~10 ms) behind the wall clock. A marker stamped within this margin
/// before `host_created_unix_ms` may have been renewed just after the Host
/// started, so it is treated as ambiguous rather than claimed as the Agent's
/// own generation (#2044).
const FILE_TIMESTAMP_CLOCK_TICK_MARGIN_MS: u64 = 10;

fn generation_predates_host(since_unix_ms: i64, host_created_unix_ms: u64) -> bool {
    u64::try_from(since_unix_ms)
        .ok()
        .and_then(|since| since.checked_add(FILE_TIMESTAMP_CLOCK_TICK_MARGIN_MS))
        .is_some_and(|earliest| earliest < host_created_unix_ms)
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisterProviderCredentialProfileBodyV1 {
    pub schema_version: u16,
    pub provider_id: String,
    pub reference_id: String,
    pub profile_directory_name: String,
}

/// Removes one Dure account of a provider whose login stays in the account's
/// folder: the provider signs it out there, the folder goes with its login,
/// and the backend forgets it. `accountId` is the account ID or its folder.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoveProviderCredentialProfileBodyV1 {
    pub schema_version: u16,
    pub provider_id: String,
    pub account_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedProviderCredentialProfileV1 {
    pub provider_id: String,
    pub account_id: String,
    /// Whether the provider signed the account out; `None` when it could not
    /// be asked. The folder and its login are deleted either way.
    pub signed_out: Option<bool>,
}

/// A checked registration before launch can publish a missing legacy marker.
struct ObservedRegistration {
    registration: ProviderCredentialProfileRegistrationV1,
    directory: marker::ProfileDirectoryObservation,
    marker_generation: Option<String>,
    /// Whether the account is a forgotten one an Agent is bound to, found by
    /// its folder's marker ([`AccountLookup::Bound`]) with no registration.
    forgotten: bool,
}

#[derive(Clone)]
pub struct ResolvedProviderCredentialProfileV1 {
    profile: ProviderCredentialProfileV1,
    directory: PathBuf,
    directory_device: u64,
    directory_inode: u64,
}

pub struct PreparedProviderCredentialLaunchV1 {
    resolved: Option<ResolvedProviderCredentialProfileV1>,
    environment: ProviderStateEnvironment,
}

impl PreparedProviderCredentialLaunchV1 {
    pub fn resolved(&self) -> Option<&ResolvedProviderCredentialProfileV1> {
        self.resolved.as_ref()
    }

    pub fn environment(&self) -> ProviderStateEnvironment {
        self.environment.clone()
    }
}

pub trait ProviderCredentialProfileLaunchPreparer: Send + Sync {
    /// Only a confirmed missing program rules out an otherwise unknown login.
    fn program_missing(&self, _provider: &ProviderIdV1) -> bool {
        false
    }

    /// How many process sessions run the provider on the account `folder`.
    fn sessions_on(
        &self,
        _provider_id: &ProviderIdV1,
        _folder: &Path,
    ) -> Result<usize, ProviderCredentialLaunchFailureV1> {
        Ok(0)
    }

    /// Read the provider's recorded trust decision for `workspace` from the
    /// selected profile directory, or the platform home without one. It
    /// observes the decision and never answers the prompt.
    fn workspace_trusted(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: Option<&Path>,
        _workspace: &Path,
    ) -> Result<bool, &'static str> {
        Err("workspace_trust_unavailable")
    }

    /// Whether an answer to trust a folder can be written to the record
    /// `workspace_trusted` reads.
    fn takes_folder_trust(&self, _provider_id: &ProviderIdV1, _directory: Option<&Path>) -> bool {
        false
    }

    /// Carry the trust the provider recorded for `repository` to its linked
    /// `worktree`, in the same record `workspace_trusted` reads.
    fn carry_repository_trust(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: Option<&Path>,
        _repository: &Path,
        _worktree: &Path,
    ) -> Result<bool, &'static str> {
        Err("workspace_trust_unavailable")
    }

    /// Carry the person's trust in `folder` from their other homes to the
    /// record `workspace_trusted` reads.
    fn carry_account_trust(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: Option<&Path>,
        _folder: &Path,
    ) -> Result<bool, &'static str> {
        Err("workspace_trust_unavailable")
    }

    fn check_unattended_claude_workspace(
        &self,
        directory: Option<&Path>,
        workspace: &Path,
    ) -> Result<(), &'static str> {
        match self.workspace_trusted(&ProviderIdV1::new("claude").unwrap(), directory, workspace) {
            Ok(true) => Ok(()),
            Ok(false) => Err("schedule_claude_project_trust_required"),
            Err(_) => Err("schedule_claude_trust_unavailable"),
        }
    }

    /// Check the shared links without preparing the account or starting the provider.
    fn check_links(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: &Path,
    ) -> Result<(), ProviderCredentialLaunchFailureV1> {
        Ok(())
    }

    /// Read-only inspection of own entries in `directory` that block shared
    /// provider links (`credential_overlay_wrong_type` or
    /// `credential_overlay_wrong_target`). Returns `None` when none block or
    /// the folder cannot be inspected (#3530).
    fn blocked_links(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: &Path,
    ) -> Option<dure_provider_profile::BlockedProfileLinks> {
        None
    }

    /// Where the providers' own folders are.
    fn platform_home(&self) -> Option<&Path> {
        None
    }

    /// Prepare one profile directory. A refusal's detail names only the failed
    /// check, never the directory, which stays private to this backend.
    fn prepare(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        ProviderCredentialLaunchFailureV1,
    >;

    /// Create `name` in the accounts root, or keep the one there, as the
    /// desktop app does, and return its path.
    fn create_profile_directory(
        &self,
        _provider_id: &ProviderIdV1,
        _name: &ProviderCredentialProfileDirectoryNameV1,
    ) -> Result<PathBuf, ProviderCredentialLaunchFailureV1> {
        Err(ProviderCredentialProfileErrorV1::Unavailable.into())
    }

    fn prepare_default(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<ProviderStateEnvironment, ProviderCredentialProfileErrorV1> {
        native_provider_state_environment(provider_id, None)
    }

    /// Signs the account in folder `name` out through its provider, for a
    /// provider whose login stays in that folder. `None` when the provider
    /// could not be asked or there is no such folder.
    fn sign_out_profile_directory<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _name: &'a ProviderCredentialProfileDirectoryNameV1,
    ) -> Pin<Box<dyn Future<Output = Option<bool>> + Send + 'a>> {
        Box::pin(async { None })
    }

    /// Deletes the account folder `name` with its login. False when there
    /// was none.
    fn remove_profile_directory(
        &self,
        _provider_id: &ProviderIdV1,
        _name: &ProviderCredentialProfileDirectoryNameV1,
    ) -> Result<bool, ProviderCredentialLaunchFailureV1> {
        Err(ProviderCredentialProfileErrorV1::Unavailable.into())
    }

    /// What this host last recorded about one login (`None` directory is the
    /// provider's default login), from the files the app's account meter and
    /// the provider keep. Unknown facts stay unknown.
    fn observe_login(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: Option<&Path>,
        _reference_ids: &[String],
        _observed_at_ms: i64,
    ) -> ProviderLoginObservationV1 {
        ProviderLoginObservationV1::default()
    }

    /// When the app last wrote the file `observe_login` reads the provider's
    /// usage from, for a provider whose readings all come from one file.
    /// `None` when that cannot be told.
    fn usage_check_stamp(
        &self,
        _provider_id: &ProviderIdV1,
    ) -> Option<crate::provider_login_observation::UsageCheckStampV1> {
        None
    }

    /// The provider's own answer to whether a launch with this environment
    /// finds a usable login. `None` when it gives none.
    fn login_signed_in<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _environment: &'a ProviderStateEnvironment,
        _observed_at_ms: i64,
    ) -> Pin<Box<dyn Future<Output = Option<bool>> + Send + 'a>> {
        Box::pin(async { None })
    }

    /// The provider's own answer with signed-out detail when available (for
    /// example, Claude's `loginExpiresAt`). Defaults to `login_signed_in`.
    fn login_auth_status<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        environment: &'a ProviderStateEnvironment,
        observed_at_ms: i64,
    ) -> Pin<Box<dyn Future<Output = Option<ClaudeAuthStatus>> + Send + 'a>> {
        Box::pin(async move {
            self.login_signed_in(provider_id, environment, observed_at_ms)
                .await
                .map(|signed_in| {
                    if signed_in {
                        ClaudeAuthStatus::SignedIn {
                            login_expires_at_ms: None,
                        }
                    } else {
                        ClaudeAuthStatus::NotSignedIn
                    }
                })
        })
    }

    /// The login the provider has stored where a launch with this
    /// environment looks, asked without reading the secret.
    fn stored_login<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        _environment: &'a ProviderStateEnvironment,
    ) -> Pin<Box<dyn Future<Output = StoredLoginV1> + Send + 'a>> {
        Box::pin(async { StoredLoginV1::default() })
    }
}

/// What account recovery may use from one look at a provider's pool.
#[derive(Debug, Default)]
pub struct RecoveryPoolObservationV1 {
    /// The app's latest reading for each account, for the usage owner.
    pub usage: Vec<ProviderRecoveryUsageV1>,
    /// Per-model readings that only rank accounts, never written to the store.
    pub rooms: Vec<ProviderAccountRoomV1>,
    /// Listed accounts the source is signed in to itself, by any login.
    pub own: Vec<ProviderCredentialProfileV1>,
    /// Subset of `own` that are not themselves signed out or exhausted for the
    /// requested model, eligible when leaving an occupied folder that is not
    /// at a usage limit (#5218).
    pub own_usable: Vec<ProviderCredentialProfileV1>,
    /// Read-only predictions cannot prepare a launch to verify a target.
    /// Keep the listing's sign-out result alongside the room it reported.
    pub listed_signed_out: Vec<ProviderCredentialProfileV1>,
    /// Accounts known to be signed out or to be the source's own login, and
    /// accounts outside the source's organization the policy does not group
    /// with it.
    pub set_aside: AgentRecoverySetAsideV1,
}

pub struct NativeProviderCredentialProfileLaunchPreparer {
    dure_home: PathBuf,
    platform_home: Option<PathBuf>,
}

impl NativeProviderCredentialProfileLaunchPreparer {
    pub fn new(dure_home: PathBuf, platform_home: Option<PathBuf>) -> Self {
        Self {
            dure_home,
            platform_home,
        }
    }
}

impl ProviderCredentialProfileLaunchPreparer for NativeProviderCredentialProfileLaunchPreparer {
    fn program_missing(&self, provider: &ProviderIdV1) -> bool {
        use crate::provider_executable::{
            provider_executable_missing, resolve_provider_executable,
        };
        dure_provider_adapter::native_provider_preflight_plan(provider).is_some_and(|plan| {
            resolve_provider_executable(&plan.executable)
                .is_err_and(|error| provider_executable_missing(&error))
        })
    }

    fn platform_home(&self) -> Option<&Path> {
        self.platform_home.as_deref()
    }

    fn sessions_on(
        &self,
        provider_id: &ProviderIdV1,
        folder: &Path,
    ) -> Result<usize, ProviderCredentialLaunchFailureV1> {
        account_conversations::provider_sessions_on(provider_id, folder)
    }

    fn workspace_trusted(
        &self,
        provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        workspace: &Path,
    ) -> Result<bool, &'static str> {
        let root = directory
            .or(self.platform_home.as_deref())
            .ok_or("workspace_trust_unavailable")?;
        dure_provider_profile::workspace_trusted(provider_id.as_str(), root, workspace)
            .ok_or("workspace_trust_unavailable")?
            .map_err(|_| "workspace_trust_unavailable")
    }

    fn takes_folder_trust(&self, provider_id: &ProviderIdV1, directory: Option<&Path>) -> bool {
        directory
            .or(self.platform_home.as_deref())
            .is_some_and(|root| {
                dure_provider_profile::takes_folder_trust(provider_id.as_str(), root)
            })
    }

    fn carry_repository_trust(
        &self,
        provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        repository: &Path,
        worktree: &Path,
    ) -> Result<bool, &'static str> {
        let home = self
            .platform_home
            .as_deref()
            .ok_or("workspace_trust_unavailable")?;
        dure_provider_profile::carry_repository_trust(
            provider_id.as_str(),
            directory.unwrap_or(home),
            &self.dure_home,
            home,
            repository,
            worktree,
        )
        .map_err(|_| trust_not_carried(provider_id))
    }

    fn carry_account_trust(
        &self,
        provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        folder: &Path,
    ) -> Result<bool, &'static str> {
        let home = self
            .platform_home
            .as_deref()
            .ok_or("workspace_trust_unavailable")?;
        dure_provider_profile::carry_account_trust(
            provider_id.as_str(),
            directory.unwrap_or(home),
            &self.dure_home,
            home,
            folder,
        )
        .map_err(|_| trust_not_carried(provider_id))
    }

    fn check_links(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Result<(), ProviderCredentialLaunchFailureV1> {
        let home = self
            .platform_home()
            .ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
        dure_provider_profile::check_provider_profile_links(provider_id.as_str(), home, directory)
            .map_err(|error| {
                ProviderCredentialLaunchFailureV1::unavailable(public_preparation_check(&error))
            })
    }

    fn blocked_links(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Option<dure_provider_profile::BlockedProfileLinks> {
        let home = self.platform_home()?;
        dure_provider_profile::inspect_provider_profile_blocked_links(
            provider_id.as_str(),
            home,
            directory,
        )
    }

    fn prepare(
        &self,
        provider_id: &ProviderIdV1,
        directory: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        ProviderCredentialLaunchFailureV1,
    > {
        let platform_home = self.platform_home.as_deref().ok_or_else(|| {
            ProviderCredentialLaunchFailureV1::unavailable(
                "HOME is not set for the backend service".into(),
            )
        })?;
        dure_provider_profile::prepare_provider_profile_launch(
            provider_id.as_str(),
            &self.dure_home,
            platform_home,
            directory,
            None,
        )
        .map_err(|error| {
            ProviderCredentialLaunchFailureV1::unavailable(public_preparation_check(&error))
        })
        .inspect(|launch| {
            if let Some(unrefreshed) = launch.unrefreshed() {
                backend_log::record(event::account_settings_not_written(
                    AccountProvider::of(provider_id.as_str()),
                    unrefreshed.step.into(),
                    unrefreshed.code.map(SystemCode),
                ));
            }
        })
    }

    fn create_profile_directory(
        &self,
        provider_id: &ProviderIdV1,
        name: &ProviderCredentialProfileDirectoryNameV1,
    ) -> Result<PathBuf, ProviderCredentialLaunchFailureV1> {
        let platform_home = self.platform_home.as_deref().ok_or_else(|| {
            ProviderCredentialLaunchFailureV1::unavailable(
                "HOME is not set for the backend service".into(),
            )
        })?;
        let suffix = name
            .as_str()
            .strip_prefix(&format!("{}-", provider_id.as_str()))
            .ok_or(ProviderCredentialProfileErrorV1::RequestInvalid)?;
        dure_provider_profile::create_account_profile_directory_at_app_root(
            provider_id.as_str(),
            &self.dure_home,
            platform_home,
            suffix,
        )
        .map_err(|error| {
            ProviderCredentialLaunchFailureV1::unavailable(public_preparation_check(&error))
        })
    }

    fn sign_out_profile_directory<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        name: &'a ProviderCredentialProfileDirectoryNameV1,
    ) -> Pin<Box<dyn Future<Output = Option<bool>> + Send + 'a>> {
        Box::pin(async move {
            let directory = self.dure_home.join("accounts").join(name.as_str());
            let entry = dure_private_files::Entry::at(&directory).ok()?;
            if !entry.metadata().is_dir()
                || entry.is_link()
                || (cfg!(windows) && !entry.owner_only())
            {
                return None;
            }
            crate::provider_account_process::sign_out_account(provider_id, &directory).await
        })
    }

    fn remove_profile_directory(
        &self,
        provider_id: &ProviderIdV1,
        name: &ProviderCredentialProfileDirectoryNameV1,
    ) -> Result<bool, ProviderCredentialLaunchFailureV1> {
        dure_provider_profile::remove_account_profile_directory_at_app_root(
            provider_id.as_str(),
            &self.dure_home,
            name.as_str(),
        )
        .map_err(|error| {
            ProviderCredentialLaunchFailureV1::unavailable(public_preparation_check(&error))
        })
    }

    fn prepare_default(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<ProviderStateEnvironment, ProviderCredentialProfileErrorV1> {
        if let Some(platform_home) = self.platform_home.as_deref() {
            dure_provider_profile::prepare_provider_default_profile_state(
                provider_id.as_str(),
                &self.dure_home,
                platform_home,
            );
        }
        native_provider_state_environment(provider_id, None)
    }

    fn observe_login(
        &self,
        provider_id: &ProviderIdV1,
        directory: Option<&Path>,
        reference_ids: &[String],
        observed_at_ms: i64,
    ) -> ProviderLoginObservationV1 {
        let Some(platform_home) = self.platform_home.as_deref() else {
            return ProviderLoginObservationV1::default();
        };
        crate::provider_login_observation::observe(
            provider_id.as_str(),
            &crate::provider_login_observation::ProviderLoginLocationV1 {
                application_home: &self.dure_home,
                platform_home,
                profile_directory: directory,
                reference_ids,
            },
            observed_at_ms,
        )
    }

    fn usage_check_stamp(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Option<crate::provider_login_observation::UsageCheckStampV1> {
        crate::provider_login_observation::UsageCheckStampV1::of(
            &self.dure_home,
            provider_id.as_str(),
        )
    }

    fn login_signed_in<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        environment: &'a ProviderStateEnvironment,
        observed_at_ms: i64,
    ) -> Pin<Box<dyn Future<Output = Option<bool>> + Send + 'a>> {
        Box::pin(async move {
            self.login_auth_status(provider_id, environment, observed_at_ms)
                .await
                .map(ClaudeAuthStatus::is_signed_in)
        })
    }

    fn login_auth_status<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        environment: &'a ProviderStateEnvironment,
        observed_at_ms: i64,
    ) -> Pin<Box<dyn Future<Output = Option<ClaudeAuthStatus>> + Send + 'a>> {
        Box::pin(async move {
            if provider_id.as_str() == "claude" {
                return claude_auth_status_detail(environment, observed_at_ms).await;
            }
            crate::provider_account_process::account_signed_in(provider_id, environment)
                .await
                .map(|signed_in| {
                    if signed_in {
                        ClaudeAuthStatus::SignedIn {
                            login_expires_at_ms: None,
                        }
                    } else {
                        ClaudeAuthStatus::NotSignedIn
                    }
                })
        })
    }

    fn stored_login<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        environment: &'a ProviderStateEnvironment,
    ) -> Pin<Box<dyn Future<Output = StoredLoginV1> + Send + 'a>> {
        Box::pin(async move {
            match provider_id.as_str() {
                "claude" => self.stored_claude_login(environment).await,
                // Codex can also keep a login in the system's credential
                // store, so a missing file does not say it has none.
                "codex" => StoredLoginV1 {
                    present: None,
                    written_at_ms: environment.values().get(CODEX_HOME).and_then(|root| {
                        file_written_at_ms(&Path::new(root).join(CODEX_CREDENTIAL_FILE))
                    }),
                    covers_every_store: false,
                },
                _ => StoredLoginV1::default(),
            }
        })
    }
}

impl NativeProviderCredentialProfileLaunchPreparer {
    /// The login Claude Code has stored where a launch with this environment
    /// looks: its CLAUDE_CONFIG_DIR, or its default login in `~/.claude` and
    /// the Keychain without one. A credential file answers without asking the
    /// Keychain.
    async fn stored_claude_login(&self, environment: &ProviderStateEnvironment) -> StoredLoginV1 {
        let config_root = environment
            .values()
            .get(CLAUDE_CONFIG_DIR)
            .map(String::as_str);
        let credential_root = match config_root {
            Some(root) => PathBuf::from(root),
            None => match self.platform_home.as_deref() {
                Some(platform_home) => platform_home.join(".claude"),
                None => return StoredLoginV1::default(),
            },
        };
        let path = credential_root.join(claude_login::CLAUDE_CREDENTIAL_FILE);
        let file = claude_login::credential_file(&path);
        // On macOS Claude Code reads the Keychain before the file, so the
        // file's write time says nothing of a Keychain login beside it.
        let covers_every_store = match file {
            StoredCredential::Present => !cfg!(target_os = "macos"),
            StoredCredential::Absent => true,
            StoredCredential::Unknown => false,
        };
        let (keychain, written_at_ms) = match file {
            StoredCredential::Present => (None, file_written_at_ms(&path)),
            _ if cfg!(target_os = "macos") => {
                let (item, written_at_ms) = claude_keychain_item(config_root).await;
                (Some(item), written_at_ms)
            }
            _ => (None, None),
        };
        StoredLoginV1 {
            present: claude_login::stored_login(file, keychain),
            written_at_ms,
            covers_every_store,
        }
    }
}

/// Claude Code's variable for the directory it keeps a login in.
const CLAUDE_CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";
/// Codex's variable for the directory it keeps a login in.
const CODEX_HOME: &str = "CODEX_HOME";

/// The Keychain item Claude Code keeps a login under and when it was last
/// written, asked only for its attributes, never for its secret, so the
/// Keychain shows no access prompt.
async fn claude_keychain_item(config_root: Option<&str>) -> (StoredCredential, Option<i64>) {
    use hebbian_bounded_process::{CommandSpec, OutputLimitAction, run_async};
    let mut command = CommandSpec::new("/usr/bin/security");
    command
        .args([
            "find-generic-password",
            "-s",
            &claude_login::claude_keychain_service(config_root),
        ])
        .on_output_limit(OutputLimitAction::TerminateProcessTree);
    let output = run_async(
        &command,
        std::time::Duration::from_secs(5),
        64 * 1024,
        tokio::time::sleep,
    )
    .await
    .ok();
    (
        claude_login::keychain_item(output.as_ref().and_then(|output| output.status.code())),
        output.and_then(|output| keychain_item_written_at_ms(&output.stdout)),
    )
}

/// Claude Code's own answer to whether a launch with this environment finds
/// a usable login, keeping expiry time when expired. `None` when it gives none.
async fn claude_auth_status_detail(
    environment: &ProviderStateEnvironment,
    observed_at_ms: i64,
) -> Option<ClaudeAuthStatus> {
    let executable = crate::provider_executable::resolve_provider_executable("claude").ok()?;
    let ambient = hebbian_bounded_process::person_launch::environment().collect();
    ask_claude_auth_status_detail(&executable, ambient, environment, observed_at_ms).await
}

/// `claude auth status --json`, run with exactly the environment a launch
/// with this login gets: the backend's own (`ambient`) with the login's
/// selection applied.
#[cfg(test)]
async fn ask_claude_auth_status(
    executable: &Path,
    ambient: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    environment: &ProviderStateEnvironment,
    observed_at_ms: i64,
) -> Option<bool> {
    ask_claude_auth_status_detail(executable, ambient, environment, observed_at_ms)
        .await
        .map(ClaudeAuthStatus::is_signed_in)
}

/// Durable backend registration identity for a provider that the native
/// session adapter has already launched. Unlike
/// `ResolvedProviderCredentialProfileV1`, this does not re-open credential
/// files and cannot authorize a new provider launch.
#[derive(Clone, Eq, PartialEq)]
pub struct RegisteredProviderCredentialProfileV1 {
    profile: ProviderCredentialProfileV1,
    profile_directory_name: ProviderCredentialProfileDirectoryNameV1,
    profile_device: u64,
    profile_inode: u64,
}

impl RegisteredProviderCredentialProfileV1 {
    pub fn profile(&self) -> &ProviderCredentialProfileV1 {
        &self.profile
    }
}

impl ResolvedProviderCredentialProfileV1 {
    pub fn profile(&self) -> &ProviderCredentialProfileV1 {
        &self.profile
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    #[cfg_attr(not(test), cfg(feature = "test-support"))]
    pub fn for_test(
        provider_id: &str,
        reference_id: &str,
        credential_generation: &str,
        directory: PathBuf,
    ) -> Self {
        let id = dure_private_files::Entry::at(&directory)
            .expect("test profile directory")
            .id();
        Self {
            profile: ProviderCredentialProfileV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: ProviderIdV1::new(provider_id).expect("valid test provider"),
                reference_id: reference_id.into(),
                credential_generation: credential_generation.into(),
            },
            directory,
            directory_device: id.volume,
            directory_inode: id.file.try_into().unwrap(),
        }
    }
}

pub fn provider_state_directory(
    provider_id: &ProviderIdV1,
    resolved: Option<&ResolvedProviderCredentialProfileV1>,
) -> Option<PathBuf> {
    dure_provider_profile::provider_state_directory(
        provider_id,
        resolved.map(ResolvedProviderCredentialProfileV1::directory),
    )
}

impl fmt::Debug for ResolvedProviderCredentialProfileV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedProviderCredentialProfileV1")
            .field("profile", &self.profile)
            .field("directory", &"<redacted>")
            .finish()
    }
}

/// Convert a generation-fenced profile handle into the private launch
/// environment understood by the native provider adapter. The environment is
/// never persisted in the spawn journal or returned to clients.
pub fn native_provider_state_environment(
    provider_id: &ProviderIdV1,
    resolved: Option<&ResolvedProviderCredentialProfileV1>,
) -> Result<ProviderStateEnvironment, ProviderCredentialProfileErrorV1> {
    let policy = provider_credential_environment_policy_v1(provider_id.as_str());
    let Some(resolved) = resolved else {
        let Some(policy) = policy else {
            return Ok(ProviderStateEnvironment::default());
        };
        let removals = policy
            .state_roots()
            .iter()
            .map(ToString::to_string)
            .collect();
        return ProviderStateEnvironment::from_mutations(BTreeMap::new(), removals)
            .map_err(|_| ProviderCredentialProfileErrorV1::Unavailable);
    };
    if resolved.profile().provider_id != *provider_id {
        return Err(ProviderCredentialProfileErrorV1::Unavailable);
    }
    account_folder_environment(provider_id, resolved.directory())
}

/// The environment in which the provider uses the account kept in `folder`.
/// It proves nothing about the login there: a launch takes it from a resolved
/// profile.
pub fn account_folder_environment(
    provider_id: &ProviderIdV1,
    folder: &Path,
) -> Result<ProviderStateEnvironment, ProviderCredentialProfileErrorV1> {
    let policy = provider_credential_environment_policy_v1(provider_id.as_str())
        .ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
    let directory = folder
        .to_str()
        .ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
    let values = if provider_id.as_str() == "codex" {
        let home = std::env::var_os(crate::person_home::VARIABLE)
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
        let sqlite_home = home
            .join(".codex")
            .to_str()
            .ok_or(ProviderCredentialProfileErrorV1::Unavailable)?
            .to_owned();
        BTreeMap::from([
            (policy.state_roots()[0].to_string(), directory.into()),
            (policy.state_roots()[1].to_string(), sqlite_home),
        ])
    } else {
        policy
            .state_roots()
            .iter()
            .map(|state_root| ((*state_root).to_string(), directory.to_owned()))
            .collect()
    };
    let removals = policy
        .selected_environment_removals()
        .iter()
        .map(ToString::to_string)
        .collect();
    ProviderStateEnvironment::from_mutations(values, removals)
        .map_err(|_| ProviderCredentialProfileErrorV1::Unavailable)
}

/// One registered account whose folder holds conflicting own entries where
/// Dure links shared provider state, served by `provider_recovery.get` (#3530).
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockedProfileV1 {
    #[serde(flatten)]
    pub(crate) profile: ProviderCredentialProfileV1,
    pub(crate) check: &'static str,
    pub(crate) entries: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) more: Option<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderCredentialProfileErrorV1 {
    RequestInvalid,
    Unavailable,
    Conflict,
    StaleGeneration,
    StoreFailed,
}

/// What one look at a launch's account found.
enum Seen {
    Resolved(Option<ResolvedProviderCredentialProfileV1>),
    /// The account was registered at the first look and gone at the last.
    ForgottenMeanwhile,
}

/// A refused launch preparation and what the backend looked for. The detail
/// names the public account reference and the failed check so the account can
/// be fixed; the profile directory locator stays private to this backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderCredentialLaunchFailureV1 {
    pub error: ProviderCredentialProfileErrorV1,
    pub detail: Option<String>,
}

impl ProviderCredentialLaunchFailureV1 {
    fn unavailable(detail: String) -> Self {
        Self {
            error: ProviderCredentialProfileErrorV1::Unavailable,
            detail: Some(detail),
        }
    }

    /// The failed check's own code, or the failure's when it names none.
    pub fn check_code(&self) -> &str {
        self.detail
            .as_deref()
            .and_then(|check| check.split(':').next())
            .unwrap_or_else(|| self.error.code())
    }

    /// What the failed check says to a person, when it says it.
    pub fn check_message(&self) -> Option<&str> {
        self.detail
            .as_deref()?
            .split_once(": ")
            .map(|(_, message)| message)
    }

    /// The failed check as `code: sentence`, when it is one a person can do
    /// something about: shared links the account folder blocks, a login kept
    /// in that folder, settings files that can't be read or written. A start,
    /// a switch and a move name it alike (#1319, #2733); the account the
    /// detail may name first is left out.
    pub(crate) fn public_check(&self) -> Option<&str> {
        public_check_in(self.detail.as_deref()?)
    }

    /// A refused launch as a spawn error. Show an actionable check when one
    /// exists, otherwise return the credential error code.
    pub fn spawn_preparation_error(&self) -> String {
        self.public_check()
            .unwrap_or_else(|| self.error.code())
            .to_string()
    }

    /// What to do about a folder or sign-in of the account that other accounts
    /// of the computer may change, where that is the reason.
    pub fn changeable_by_others(&self) -> Option<&str> {
        let (code, sentence) = self.public_check()?.split_once(": ")?;
        (code == dure_provider_profile::CHANGEABLE_BY_OTHERS).then_some(sentence)
    }

    fn for_account(mut self, provider_id: &ProviderIdV1, reference_id: &str) -> Self {
        self.detail = self.detail.map(|check| {
            format!(
                "{} account {reference_id} could not be prepared for launch: {check}",
                provider_id.as_str()
            )
        });
        self
    }
}

impl From<ProviderCredentialProfileErrorV1> for ProviderCredentialLaunchFailureV1 {
    fn from(error: ProviderCredentialProfileErrorV1) -> Self {
        Self {
            error,
            detail: None,
        }
    }
}

/// Why an account's folder that is there can't be used, in the words the
/// launch's own folder checks use (`credential_directory_untrusted`).
pub(crate) use crate::runtime_login_failures::{PRIVATE_FOLDER_REFUSAL, public_check_in};

/// Whether something is at the account's folder, a link included, and at the
/// folder of accounts: what a refusal of one that isn't private says.
fn profile_directory_present(
    home: &Path,
    profile_directory_name: &ProviderCredentialProfileDirectoryNameV1,
) -> bool {
    let accounts = home.join("accounts");
    std::fs::symlink_metadata(&accounts).is_ok()
        && std::fs::symlink_metadata(accounts.join(profile_directory_name.as_str())).is_ok()
}

const MAX_PREPARATION_CHECK_BYTES: usize = 240;

/// The provider-profile layer reports `code: message`, with messages naming
/// the checked item ("profile directory must be owned by the current user").
/// Keep that message only while it is one short line without a path, so a
/// future message cannot carry a private locator into a client receipt.
fn public_preparation_check(error: &str) -> String {
    let (code, message) = error.split_once(':').unwrap_or((error, ""));
    let code = code.trim();
    let code = if !code.is_empty()
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    {
        code
    } else {
        "provider_profile_prepare_failed"
    };
    let message = message.trim();
    if message.is_empty()
        || message.len() > MAX_PREPARATION_CHECK_BYTES
        || message
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\' | '~'))
    {
        code.to_string()
    } else {
        format!("{code}: {message}")
    }
}

impl From<ProviderCredentialProfileErrorV1> for crate::BackendDispatchError {
    fn from(error: ProviderCredentialProfileErrorV1) -> Self {
        use crate::BackendFailureDispositionV1;
        let disposition = match error {
            ProviderCredentialProfileErrorV1::RequestInvalid
            | ProviderCredentialProfileErrorV1::Conflict => BackendFailureDispositionV1::Terminal,
            ProviderCredentialProfileErrorV1::StaleGeneration => {
                BackendFailureDispositionV1::StaleGeneration
            }
            ProviderCredentialProfileErrorV1::Unavailable
            | ProviderCredentialProfileErrorV1::StoreFailed => {
                BackendFailureDispositionV1::RetrySame
            }
        };
        Self {
            code: error.code().into(),
            message: error.code().into(),
            details: None,
            disposition,
        }
    }
}

/// A login a switch would launch on and can't prepare, refused before
/// anything changed. The code stays the registry's, which recovery and
/// clients classify; the message is the check a start names, when there is
/// one, so the refusal says what to fix (#2733). A check from the closed
/// list the clients word goes beside the code as `reasonCheck` too, so a
/// client that reads it says what to fix in its own words (#2662).
impl From<ProviderCredentialLaunchFailureV1> for crate::BackendDispatchError {
    fn from(failure: ProviderCredentialLaunchFailureV1) -> Self {
        let mut refused = Self::from(failure.error.code());
        if let Some(check) =
            crate::runtime_login_failures::preparation_check(failure.detail.as_deref())
        {
            refused = refused.with_details(serde_json::json!({ "reasonCheck": check }));
        }
        match failure.public_check() {
            Some(check) => refused.with_message(check),
            None => refused,
        }
    }
}

impl ProviderCredentialProfileErrorV1 {
    pub fn code(self) -> &'static str {
        match self {
            Self::RequestInvalid => "provider_credential_profile_request_invalid",
            Self::Unavailable => "provider_credential_profile_unavailable",
            Self::Conflict => "provider_credential_profile_conflict",
            Self::StaleGeneration => "provider_credential_profile_stale_generation",
            Self::StoreFailed => "provider_credential_profile_store_failed",
        }
    }
}

pub struct ProviderCredentialProfileRegistry<S> {
    home: PathBuf,
    store: Arc<S>,
    launch_preparer: Arc<dyn ProviderCredentialProfileLaunchPreparer>,
    listed_sign_ins: ListedSignIns,
    pub lookup: dure_provider_profile::login_evidence::Memory,
    sign_ins: ProviderSignIns,
}

impl ProviderCredentialProfileRegistry<dure_app_sqlite::SqliteDomainStore> {
    /// Suggestions are for the person. Automatic placement also requires
    /// recovery permission and a proven environment for this project.
    pub async fn cloud_task_advice(
        &self,
        provider: &ProviderIdV1,
        source: &AgentExecutionProfileV1,
    ) -> (Option<String>, String) {
        let mut message = crate::managed_structured_runtime::cloud::TASK_LIMIT.to_owned();
        let Ok(now) = crate::now_ms() else {
            return (None, message);
        };
        let registered = self
            .store
            .provider_credential_profiles(provider)
            .await
            .unwrap_or_default();
        let mut room = BTreeMap::new();
        for profile in &registered {
            if profile.is_login(source) || room.contains_key(&profile.credential_generation) {
                continue;
            }
            let login = profile.execution_profile();
            let reading = self.observe_login(provider, &registered, &login, now).await;
            if crate::provider_login_observation::measured(reading.as_ref(), now)
                && reading.is_some_and(|r| {
                    r.signed_in != Some(false)
                        && !r.pay_by_use
                        && r.has_included_room(crate::provider_login_observation::ROOM_PERCENT)
                })
                && !self
                    .store
                    .codex_cloud_task_limited(&login, now)
                    .await
                    .unwrap_or(true)
            {
                room.insert(
                    profile.credential_generation.clone(),
                    profile.reference_id.clone(),
                );
            }
        }
        let mut names: Vec<_> = room.into_values().collect();
        names.sort();
        if !names.is_empty() {
            message.push_str(&format!(" Logins with room include {}.", names.join(", ")));
        }
        (names.into_iter().next(), message)
    }
}

impl<S> ProviderCredentialProfileRegistry<S>
where
    S: ProviderCredentialProfileStore,
{
    pub fn new(home: PathBuf, store: Arc<S>) -> Self {
        Self::with_launch_preparer(
            home.clone(),
            store,
            Arc::new(NativeProviderCredentialProfileLaunchPreparer::new(
                home.clone(),
                Some(home),
            )),
        )
    }

    pub fn with_platform_home(
        home: PathBuf,
        platform_home: Option<PathBuf>,
        store: Arc<S>,
    ) -> Self {
        Self::with_launch_preparer(
            home.clone(),
            store,
            Arc::new(NativeProviderCredentialProfileLaunchPreparer::new(
                home,
                platform_home,
            )),
        )
    }

    pub fn with_launch_preparer(
        home: PathBuf,
        store: Arc<S>,
        launch_preparer: Arc<dyn ProviderCredentialProfileLaunchPreparer>,
    ) -> Self {
        Self {
            sign_ins: ProviderSignIns::at_startup(&home),
            home,
            store,
            launch_preparer,
            listed_sign_ins: ListedSignIns::default(),
            lookup: Default::default(),
        }
    }

    /// Keep an expiry the account list already knows, without using the
    /// listing itself as evidence for an automatic choice.
    pub fn listed_expiry(
        &self,
        provider: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        seen: &crate::provider_login_observation::ProviderLoginObservationV1,
        sign_in: &crate::listed_sign_ins::ListedSignIn,
        now: i64,
    ) {
        if sign_in.confirmed
            && let Some(expiry) = sign_in.login_expires_at_ms
        {
            let login = self.lookup.bind(
                dure_provider_profile::login_evidence::Identity {
                    provider: provider.clone(),
                    profile: profile.clone(),
                    account: seen.account.clone(),
                    model_owner: seen.group_identity.clone().map(ModelOwner::AccountGroup),
                    paid: seen.pay_by_use,
                    written: sign_in.written_at_ms,
                },
                now,
            );
            login.set_expiry(expiry);
        }
    }

    pub fn runtime_error(
        &self,
        provider: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        error: &crate::structured_provider_runtime::StructuredProviderRuntimeErrorV1,
    ) {
        if matches!(
            error.code.as_str(),
            "codex_app_server_credential_unavailable" | "codex_app_server_credential_stale"
        ) && let Ok(now) = crate::now_ms()
        {
            self.lookup.revoke(provider, profile, now);
        }
    }

    pub fn dure_home(&self) -> &Path {
        &self.home
    }

    /// The provider sign-ins this backend runs in its profile directories.
    pub fn sign_ins(&self) -> &ProviderSignIns {
        &self.sign_ins
    }

    /// The names a new sign-in folder is checked against, ignoring case:
    /// every folder in the accounts root, and each registered login's folder
    /// and account ID.
    pub(crate) async fn names_in_use(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<Vec<String>, ProviderCredentialProfileErrorV1> {
        let mut names: Vec<String> = match std::fs::read_dir(self.home.join("accounts")) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return Err(ProviderCredentialProfileErrorV1::Unavailable),
        };
        let profiles = self
            .store
            .provider_credential_profiles(provider_id)
            .await
            .map_err(map_store_error)?;
        for profile in profiles {
            if let Some(registration) = self
                .store
                .provider_credential_profile(provider_id, &profile.reference_id)
                .await
                .map_err(map_store_error)?
            {
                names.push(registration.profile_directory_name.as_str().to_owned());
            }
            names.push(profile.reference_id);
        }
        Ok(names)
    }

    /// The account ID `name` is registered under, if any.
    pub(crate) async fn registered_account(
        &self,
        provider_id: &ProviderIdV1,
        name: &ProviderCredentialProfileDirectoryNameV1,
    ) -> Result<Option<String>, ProviderCredentialProfileErrorV1> {
        Ok(self
            .store
            .provider_credential_profile_for_launch_reference(provider_id, name.as_str())
            .await
            .map_err(map_store_error)?
            .filter(|registration| registration.profile_directory_name == *name)
            .map(|registration| registration.profile.reference_id))
    }

    /// Whether `name` is the account ID of a login registered in another
    /// folder.
    pub(crate) async fn names_another_folder(
        &self,
        provider_id: &ProviderIdV1,
        name: &ProviderCredentialProfileDirectoryNameV1,
    ) -> Result<bool, ProviderCredentialProfileErrorV1> {
        Ok(self
            .store
            .provider_credential_profile(provider_id, name.as_str())
            .await
            .map_err(map_store_error)?
            .is_some_and(|registration| registration.profile_directory_name != *name))
    }

    /// Creates `name` in the accounts root, or keeps it, and prepares it as a
    /// launch on it would be: the environment returned is that launch's. A
    /// folder that holds a session's own copies is refused here.
    pub(crate) fn prepare_sign_in_directory(
        &self,
        provider_id: &ProviderIdV1,
        name: &ProviderCredentialProfileDirectoryNameV1,
    ) -> Result<ProviderStateEnvironment, ProviderCredentialLaunchFailureV1> {
        // The provider owns its login layout. Its secure_login operation
        // is Unix-only, so refuse before a provider can replace the login.
        #[cfg(windows)]
        if dure_app::provider_account_invocation_v1(provider_id.as_str()).is_some() {
            return Err(ProviderCredentialLaunchFailureV1::unavailable(
                "Dure cannot secure this provider's login on Windows yet.".into(),
            ));
        }
        let directory = self
            .launch_preparer
            .create_profile_directory(provider_id, name)?;
        // The sign-in replaces a login that stays in the account's folder, so
        // one another user could read is closed first instead of refusing
        // the very sign-in that renews it.
        #[cfg(unix)]
        if let Some(invocation) = dure_app::provider_account_invocation_v1(provider_id.as_str()) {
            invocation.secure_login(&directory).map_err(|refusal| {
                ProviderCredentialLaunchFailureV1::unavailable(refusal.code().into())
            })?;
        }
        Ok(self
            .launch_preparer
            .prepare(provider_id, &directory)?
            .into_environment())
    }

    /// Removes one account of a provider whose login stays in the account's
    /// folder (`dure_app::provider_account_invocation_v1`): the provider
    /// signs it out there first, then the folder goes with its login, and
    /// then its registration. Accounts of other providers are refused.
    pub async fn remove(
        &self,
        body: RemoveProviderCredentialProfileBodyV1,
    ) -> Result<RemovedProviderCredentialProfileV1, ProviderCredentialLaunchFailureV1> {
        if body.schema_version != PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1 {
            return Err(ProviderCredentialProfileErrorV1::RequestInvalid.into());
        }
        let provider_id = ProviderIdV1::new(body.provider_id)
            .map_err(|_| ProviderCredentialProfileErrorV1::RequestInvalid)?;
        if dure_app::provider_account_invocation_v1(provider_id.as_str()).is_none() {
            return Err(ProviderCredentialLaunchFailureV1 {
                error: ProviderCredentialProfileErrorV1::RequestInvalid,
                detail: Some("provider_account_remove_unsupported".into()),
            });
        }
        let registered = self
            .store
            .provider_credential_profile_for_launch_reference(&provider_id, &body.account_id)
            .await
            .map_err(map_store_error)?;
        let name = match &registered {
            Some(registration) => registration.profile_directory_name.clone(),
            None => ProviderCredentialProfileDirectoryNameV1::new(&provider_id, &body.account_id)
                .map_err(|_| ProviderCredentialLaunchFailureV1 {
                error: ProviderCredentialProfileErrorV1::RequestInvalid,
                detail: Some("provider_account_not_found".into()),
            })?,
        };
        // A sign-in running there would write its login into the folder after
        // it is gone.
        if self
            .sign_ins
            .running_in(provider_id.as_str(), name.as_str())
            .await
        {
            return Err(ProviderCredentialLaunchFailureV1 {
                error: ProviderCredentialProfileErrorV1::Conflict,
                detail: Some("provider_account_sign_in_running".into()),
            });
        }
        let signed_out = self
            .launch_preparer
            .sign_out_profile_directory(&provider_id, &name)
            .await;
        if let Some(registration) = &registered
            && let Ok(now) = crate::now_ms()
        {
            self.lookup
                .revoke(&provider_id, &registration.profile.execution_profile(), now);
        }
        let removed = self
            .launch_preparer
            .remove_profile_directory(&provider_id, &name)?;
        let forgotten = self
            .store
            .unregister_provider_credential_profile_directory(&provider_id, &name)
            .await
            .map_err(map_store_error)?;
        if !removed && forgotten == 0 {
            return Err(ProviderCredentialLaunchFailureV1 {
                error: ProviderCredentialProfileErrorV1::RequestInvalid,
                detail: Some("provider_account_not_found".into()),
            });
        }
        // Trust answered in that account goes from the others too.
        self.prune_worktree_trust().await;
        Ok(RemovedProviderCredentialProfileV1 {
            provider_id: provider_id.as_str().to_owned(),
            account_id: body.account_id,
            signed_out,
        })
    }

    pub async fn register(
        &self,
        body: RegisterProviderCredentialProfileBodyV1,
    ) -> Result<ProviderCredentialProfileV1, ProviderCredentialProfileErrorV1> {
        if body.schema_version != PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1 {
            return Err(ProviderCredentialProfileErrorV1::RequestInvalid);
        }
        let provider_id = ProviderIdV1::new(body.provider_id)
            .map_err(|_| ProviderCredentialProfileErrorV1::RequestInvalid)?;
        let profile_directory_name = ProviderCredentialProfileDirectoryNameV1::new(
            &provider_id,
            body.profile_directory_name,
        )
        .map_err(|_| ProviderCredentialProfileErrorV1::RequestInvalid)?;
        ProviderCredentialProfileV1 {
            schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
            provider_id: provider_id.clone(),
            reference_id: body.reference_id.clone(),
            credential_generation: "credential-v2-validation".into(),
        }
        .validate()
        .map_err(|_| ProviderCredentialProfileErrorV1::RequestInvalid)?;
        let existing = self
            .store
            .provider_credential_profile(&provider_id, &body.reference_id)
            .await
            .map_err(map_store_error)?;
        if existing.as_ref().is_some_and(|registration| {
            registration.profile_directory_name != profile_directory_name
        }) {
            return Err(ProviderCredentialProfileErrorV1::Conflict);
        }
        let directory_owner = self
            .store
            .provider_credential_profile_for_launch_reference(
                &provider_id,
                profile_directory_name.as_str(),
            )
            .await
            .map_err(map_store_error)?;
        if directory_owner.as_ref().is_some_and(|registration| {
            registration.profile_directory_name != profile_directory_name
        }) {
            return Err(ProviderCredentialProfileErrorV1::Conflict);
        }
        let observation = observe_profile_directory(
            &self.home,
            &profile_directory_name,
            ProviderCredentialProfileErrorV1::Unavailable,
        )?;
        let marker_generation = read_profile_generation(
            &observation,
            &provider_id,
            &body.reference_id,
            ProviderCredentialProfileErrorV1::Conflict,
        )?;
        let credential_generation = match marker_generation.as_ref() {
            Some(generation) => generation.clone(),
            None => match existing
                .as_ref()
                .or(directory_owner.as_ref())
                .filter(|registration| registration.profile_inode == observation.inode)
            {
                Some(registration) => registration.profile.credential_generation.clone(),
                None => new_credential_generation(&provider_id, &body.reference_id)?,
            },
        };
        // An ID given another generation than it had, such as an old folder
        // put back, may now name another login than an Agent started on it:
        // the marker says the generation is the ID's only from now.
        if marker_generation.is_some()
            && existing.as_ref().is_some_and(|registration| {
                registration.profile.credential_generation != credential_generation
            })
        {
            renew_profile_generation(&observation, ProviderCredentialProfileErrorV1::Conflict)?;
        }
        let mut registration = ProviderCredentialProfileRegistrationV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: provider_id.clone(),
                reference_id: body.reference_id.clone(),
                credential_generation,
            },
            profile_directory_name: profile_directory_name.clone(),
            profile_device: observation.device,
            profile_inode: observation.inode,
        };
        registration
            .validate()
            .map_err(|_| ProviderCredentialProfileErrorV1::RequestInvalid)?;
        let stored = match self
            .store
            .register_provider_credential_profile(
                existing
                    .as_ref()
                    .map(|registration| registration.profile.credential_generation.as_str()),
                &registration,
            )
            .await
        {
            Ok(stored) => stored,
            Err(DomainStoreErrorV1::IdentityConflict { .. }) => {
                let concurrent_reference = self
                    .store
                    .provider_credential_profile(&provider_id, &body.reference_id)
                    .await
                    .map_err(map_store_error)?;
                let converged = match concurrent_reference {
                    Some(registration) => Some(registration),
                    None => self
                        .store
                        .provider_credential_profile_for_launch_reference(
                            &provider_id,
                            profile_directory_name.as_str(),
                        )
                        .await
                        .map_err(map_store_error)?,
                }
                .ok_or(ProviderCredentialProfileErrorV1::Conflict)?;
                if converged.profile_directory_name != profile_directory_name
                    || converged.profile_inode != observation.inode
                    || marker_generation.as_ref().is_some_and(|generation| {
                        generation != &converged.profile.credential_generation
                    })
                {
                    return Err(ProviderCredentialProfileErrorV1::Conflict);
                }
                registration.profile.credential_generation =
                    converged.profile.credential_generation.clone();
                self.store
                    .register_provider_credential_profile(
                        (converged.profile.reference_id == body.reference_id)
                            .then_some(converged.profile.credential_generation.as_str()),
                        &registration,
                    )
                    .await
                    .map_err(map_store_error)?
            }
            Err(error) => return Err(map_store_error(error)),
        };
        if let Some(prior) = existing.as_ref().or(directory_owner.as_ref())
            && prior.profile.credential_generation != stored.profile.credential_generation
            && let Ok(now) = crate::now_ms()
        {
            self.lookup
                .revoke(&provider_id, &prior.profile.execution_profile(), now);
        }
        publish_profile_generation(
            &observation,
            &provider_id,
            &body.reference_id,
            &stored.profile.credential_generation,
            ProviderCredentialProfileErrorV1::Conflict,
        )?;
        let final_observation = reobserve_same_profile_directory(
            &self.home,
            &profile_directory_name,
            &observation,
            ProviderCredentialProfileErrorV1::Conflict,
        )?;
        if read_profile_generation(
            &final_observation,
            &provider_id,
            &body.reference_id,
            ProviderCredentialProfileErrorV1::Conflict,
        )?
        .as_deref()
            != Some(stored.profile.credential_generation.as_str())
        {
            return Err(ProviderCredentialProfileErrorV1::Conflict);
        }
        let final_registration = self
            .store
            .provider_credential_profile(&provider_id, &body.reference_id)
            .await
            .map_err(map_store_error)?
            .ok_or(ProviderCredentialProfileErrorV1::Conflict)?;
        if final_registration.profile_directory_name != profile_directory_name
            || final_registration.profile.credential_generation
                != stored.profile.credential_generation
            || final_registration.profile_inode != final_observation.inode
        {
            return Err(ProviderCredentialProfileErrorV1::Conflict);
        }
        Ok(final_registration.profile)
    }

    /// Read the same login agy would open, without preparing or changing it.
    pub async fn first_setup_open(
        &self,
        provider: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
    ) -> bool {
        let agy = dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1;
        if provider.as_str() != agy.provider() {
            return false;
        }
        let Ok(registration) = self
            .inspect_registration(provider, profile, AccountLookup::Bound)
            .await
        else {
            return false;
        };
        self.first_setup_at(
            provider,
            registration
                .as_ref()
                .map(|r| r.directory.canonical_path.as_path()),
        )
        .await
        .unwrap_or(false)
    }

    /// Both Accounts and the launch check read the login on the host that
    /// owns it. A registered login already has a resolved directory.
    pub async fn first_setup_at(
        &self,
        provider: &ProviderIdV1,
        directory: Option<&Path>,
    ) -> Option<bool> {
        let agy = dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1;
        if provider.as_str() != agy.provider() {
            return None;
        }
        let home = match directory {
            Some(directory) => directory,
            // The inherited launcher variable can redirect the default login.
            None if std::env::var_os(agy.state_variable()).is_some_and(|dir| !dir.is_empty()) => {
                return None;
            }
            None => self.launch_preparer.platform_home()?,
        };
        let [folder, login] = agy.login_directories(home);
        tokio::task::spawn_blocking(move || {
            // SAFETY: geteuid only reads the process's effective user ID.
            #[cfg(unix)]
            let owner = Some(unsafe { libc::geteuid() });
            // Windows files carry no user number to compare.
            #[cfg(windows)]
            let owner = None;
            dure_provider_hooks::start::first_setup_status(agy.provider(), [&folder, &login], owner)
        })
        .await
        .ok()
        .flatten()
    }

    /// A Run can check for conflicts before it acquires a workspace. This
    /// does not grant launch authority: preparation resolves the account again.
    pub async fn check_launch_links(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> Result<(), ProviderCredentialLaunchFailureV1> {
        if let Some(profile) = self
            .inspect_registration(provider_id, execution_profile, AccountLookup::Registered)
            .await?
        {
            self.launch_preparer
                .check_links(provider_id, &profile.directory.canonical_path)?;
        }
        Ok(())
    }

    /// Registered accounts whose folder already holds conflicting own entries
    /// where Dure links shared provider state, for `provider_recovery.get` to
    /// disclose before a client suggests interrupting work (#3530). Unreadable
    /// or missing folders stay out of the list so unknown status never blocks.
    pub async fn blocked_profiles(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
    ) -> Vec<BlockedProfileV1> {
        let mut blocked = Vec::new();
        for profile in registered {
            let execution = AgentExecutionProfileV1::CredentialReference {
                reference_id: profile.reference_id.clone(),
                credential_generation: Some(profile.credential_generation.clone()),
            };
            let Ok(Some(observed)) = self
                .inspect_registration(provider_id, &execution, AccountLookup::Registered)
                .await
            else {
                continue;
            };
            if let Some(conflict) = self
                .launch_preparer
                .blocked_links(provider_id, &observed.directory.canonical_path)
            {
                blocked.push(BlockedProfileV1 {
                    profile: profile.clone(),
                    check: conflict.check,
                    entries: conflict.entries,
                    more: (conflict.more > 0).then_some(conflict.more),
                });
            }
        }
        blocked
    }

    /// Resolve a public execution profile into a private, generation-fenced
    /// launch handle. Provider-default execution requires no registry entry.
    pub async fn resolve(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> Result<Option<ResolvedProviderCredentialProfileV1>, ProviderCredentialProfileErrorV1> {
        self.resolve_with_detail(provider_id, execution_profile, AccountLookup::Registered)
            .await
            .map_err(|failure| failure.error)
    }

    /// `resolve` for an Agent already bound to `execution_profile`, which
    /// keeps its account after the person forgot it ([`AccountLookup::Bound`]).
    pub async fn resolve_bound(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> Result<Option<ResolvedProviderCredentialProfileV1>, ProviderCredentialProfileErrorV1> {
        self.resolve_with_detail(provider_id, execution_profile, AccountLookup::Bound)
            .await
            .map_err(|failure| failure.error)
    }

    /// `resolve_bound` for a program started on the account without a launch's
    /// preparation, as a turn in the cloud is.
    pub async fn resolve_bound_to_start(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> Result<Option<ResolvedProviderCredentialProfileV1>, ProviderCredentialLaunchFailureV1>
    {
        let resolved = self
            .resolve_with_detail(provider_id, execution_profile, AccountLookup::Bound)
            .await?;
        self.close_to_others(provider_id, resolved.as_ref())?;
        Ok(resolved)
    }

    /// `inspect_launch_profile` for a program that asks who is signed in there.
    pub async fn inspect_launch_profile_to_start(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> Result<Option<ResolvedProviderCredentialProfileV1>, ProviderCredentialLaunchFailureV1>
    {
        let seen = self
            .inspect_launch_profile(provider_id, execution_profile)
            .await?;
        self.close_to_others(provider_id, seen.as_ref())?;
        Ok(seen)
    }

    fn close_to_others(
        &self,
        provider_id: &ProviderIdV1,
        account: Option<&ResolvedProviderCredentialProfileV1>,
    ) -> Result<(), ProviderCredentialLaunchFailureV1> {
        let Some(account) = account else {
            return Ok(());
        };
        dure_provider_profile::close_account_to_others(
            provider_id.as_str(),
            self.launch_preparer.platform_home(),
            &self.home,
            account.directory(),
        )
        .map_err(ProviderCredentialLaunchFailureV1::unavailable)
    }

    async fn inspect_registration(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        lookup: AccountLookup,
    ) -> Result<Option<ObservedRegistration>, ProviderCredentialLaunchFailureV1> {
        let AgentExecutionProfileV1::CredentialReference {
            reference_id,
            credential_generation: Some(expected_generation),
        } = execution_profile
        else {
            return match execution_profile {
                AgentExecutionProfileV1::ProviderDefault => Ok(None),
                AgentExecutionProfileV1::CredentialReference { .. } => {
                    Err(ProviderCredentialProfileErrorV1::StaleGeneration.into())
                }
            };
        };
        let registration = match self
            .store
            .provider_credential_profile(provider_id, reference_id)
            .await
            .map_err(map_store_error)?
        {
            Some(registration) => registration,
            None if lookup == AccountLookup::Bound => {
                return self
                    .inspect_forgotten(provider_id, reference_id, expected_generation)
                    .await
                    .map(Some);
            }
            None => {
                return Err(ProviderCredentialLaunchFailureV1::unavailable(format!(
                    "{provider} account {reference_id} is not registered on this backend; \
                     dure recovery get {provider} lists the registered account IDs",
                    provider = provider_id.as_str()
                )));
            }
        };
        if registration.profile.credential_generation != *expected_generation {
            return Err(ProviderCredentialProfileErrorV1::StaleGeneration.into());
        }
        let observation = observe_profile_directory(
            &self.home,
            &registration.profile_directory_name,
            ProviderCredentialProfileErrorV1::Unavailable,
        )
        .map_err(|_| {
            // A folder that is there, but a link, someone else's or open to
            // other users, is refused as the launch refuses one, so that the
            // clients name that check and its fix, not a missing folder
            // (#2662).
            if profile_directory_present(&self.home, &registration.profile_directory_name) {
                return ProviderCredentialLaunchFailureV1::unavailable(
                    dure_provider_profile::account_folder_others_may_change(
                        &self.home,
                        registration.profile_directory_name.as_str(),
                    )
                    .unwrap_or_else(|| PRIVATE_FOLDER_REFUSAL.to_owned()),
                )
                .for_account(provider_id, reference_id);
            }
            ProviderCredentialLaunchFailureV1::unavailable(format!(
                "the profile directory registered for {provider} account {reference_id} is \
                 missing from accounts/ in this backend's Dure home, or is not a real directory \
                 owned by the backend user; sign in to that directory again and rerun \
                 dure accounts register {provider}",
                provider = provider_id.as_str()
            ))
        })?;
        let marker_generation = read_profile_generation(
            &observation,
            provider_id,
            reference_id,
            ProviderCredentialProfileErrorV1::StaleGeneration,
        )?;
        let same_generation = match marker_generation.as_deref() {
            Some(generation) => generation == registration.profile.credential_generation,
            None => observation.inode == registration.profile_inode,
        };
        if !same_generation {
            return Err(ProviderCredentialProfileErrorV1::StaleGeneration.into());
        }
        Ok(Some(ObservedRegistration {
            registration,
            directory: observation,
            marker_generation,
            forgotten: false,
        }))
    }

    /// `resolve`, keeping what an unavailable credential lacked.
    pub async fn resolve_with_detail(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        lookup: AccountLookup,
    ) -> Result<Option<ResolvedProviderCredentialProfileV1>, ProviderCredentialLaunchFailureV1>
    {
        match self
            .resolve_seen(provider_id, execution_profile, lookup)
            .await?
        {
            Seen::Resolved(resolved) => Ok(resolved),
            // Forgotten while this looked: an Agent bound to the account
            // finds its folder as a forgotten account's, once.
            Seen::ForgottenMeanwhile if lookup == AccountLookup::Bound => {
                match self
                    .resolve_seen(provider_id, execution_profile, lookup)
                    .await?
                {
                    Seen::Resolved(resolved) => Ok(resolved),
                    Seen::ForgottenMeanwhile => {
                        Err(ProviderCredentialProfileErrorV1::StaleGeneration.into())
                    }
                }
            }
            Seen::ForgottenMeanwhile => {
                Err(ProviderCredentialProfileErrorV1::StaleGeneration.into())
            }
        }
    }

    /// One look of `resolve_with_detail`.
    async fn resolve_seen(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        lookup: AccountLookup,
    ) -> Result<Seen, ProviderCredentialLaunchFailureV1> {
        let Some(ObservedRegistration {
            registration,
            directory: observation,
            marker_generation,
            forgotten,
        }) = self
            .inspect_registration(provider_id, execution_profile, lookup)
            .await?
        else {
            return Ok(Seen::Resolved(None));
        };
        let reference_id = &registration.profile.reference_id;
        if marker_generation.is_none() {
            publish_profile_generation(
                &observation,
                provider_id,
                reference_id,
                &registration.profile.credential_generation,
                ProviderCredentialProfileErrorV1::StaleGeneration,
            )?;
        }
        let final_observation = reobserve_same_profile_directory(
            &self.home,
            &registration.profile_directory_name,
            &observation,
            ProviderCredentialProfileErrorV1::StaleGeneration,
        )?;
        if read_profile_generation(
            &final_observation,
            provider_id,
            reference_id,
            ProviderCredentialProfileErrorV1::StaleGeneration,
        )?
        .as_deref()
            != Some(registration.profile.credential_generation.as_str())
        {
            return Err(ProviderCredentialProfileErrorV1::StaleGeneration.into());
        }
        // A forgotten account stays forgotten, or comes back as it was.
        let unchanged = match self
            .store
            .provider_credential_profile(provider_id, reference_id)
            .await
            .map_err(map_store_error)?
        {
            Some(final_registration) => {
                final_registration.profile_directory_name == registration.profile_directory_name
                    && final_registration.profile.credential_generation
                        == registration.profile.credential_generation
            }
            None if !forgotten => return Ok(Seen::ForgottenMeanwhile),
            None => true,
        };
        if !unchanged {
            return Err(ProviderCredentialProfileErrorV1::StaleGeneration.into());
        }
        Ok(Seen::Resolved(Some(ResolvedProviderCredentialProfileV1 {
            profile: registration.profile,
            directory: final_observation.canonical_path,
            directory_device: final_observation.device,
            directory_inode: final_observation.inode,
        })))
    }

    /// The generation of the login an Agent's process was started on, when its
    /// `stored` profile names the account ID alone: the one registered for the
    /// ID now, if it was in the account's folder clearly before the process's
    /// Host was created, at `host_created_unix_ms`. The provider starts no
    /// earlier than its Host. A generation stamped within one coarse kernel
    /// tick before `host_created_unix_ms`, or later, or when the Host's time
    /// is not known, proves nothing: file stamps can trail the wall clock by
    /// up to one tick, and the ID may have had another login then.
    pub async fn generation_at_start(
        &self,
        provider_id: &ProviderIdV1,
        stored: &AgentExecutionProfileV1,
        host_created_unix_ms: Option<u64>,
    ) -> Option<String> {
        let reference_id = stored.unclaimed_reference_id()?;
        let host_created_unix_ms = host_created_unix_ms?;
        let registered = self
            .registered_reference(provider_id, reference_id)
            .await
            .ok()?;
        let error = ProviderCredentialProfileErrorV1::StaleGeneration;
        let folder =
            observe_profile_directory(&self.home, &registered.profile_directory_name, error)
                .ok()?;
        let published =
            read_published_profile_generation(&folder, provider_id, reference_id, error).ok()??;
        (published.generation == registered.profile.credential_generation
            && generation_predates_host(published.since_unix_ms, host_created_unix_ms))
        .then_some(published.generation)
    }

    /// `stored` with the generation `generation_at_start` proves, as a
    /// selection records the login of a process that just started.
    pub async fn login_at_start(
        &self,
        provider_id: &ProviderIdV1,
        stored: &AgentExecutionProfileV1,
        host_created_unix_ms: Option<u64>,
    ) -> AgentExecutionProfileV1 {
        let generation = self
            .generation_at_start(provider_id, stored, host_created_unix_ms)
            .await;
        stored.claiming(|_| generation)
    }

    /// Reuse managed profile preparation before reading its existing trust.
    pub async fn check_unattended_claude_workspace(
        &self,
        execution_profile: &AgentExecutionProfileV1,
        workspace: &Path,
    ) -> Result<(), String> {
        let claude = ProviderIdV1::new("claude").unwrap();
        self.read_prepared_profile(&claude, execution_profile, |directory| {
            self.launch_preparer
                .check_unattended_claude_workspace(directory, workspace)
        })
        .await
    }

    /// Whether the provider already trusts `workspace` in the profile this
    /// launch uses. `Ok(false)` means it stops at its folder-trust prompt
    /// before it reads any input; an error means the decision could not be
    /// read, or the provider keeps none Dure can read.
    pub async fn workspace_trusted(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        workspace: &Path,
    ) -> Result<bool, String> {
        // A provider without a record has nothing to read; don't prepare its
        // profile only to find that out.
        if !dure_provider_profile::keeps_workspace_trust(provider_id.as_str()) {
            return Err("workspace_trust_unavailable".to_string());
        }
        // An entry that should have gone and couldn't is no trust.
        if !self.settle_made_trust(workspace).await {
            return Ok(false);
        }
        self.read_prepared_profile(provider_id, execution_profile, |directory| {
            self.launch_preparer
                .workspace_trusted(provider_id, directory, workspace)
        })
        .await
    }

    /// Whether the person's answer to trust a folder can be written for this
    /// launch. Without a record yet, the provider asks in its own dialog.
    pub async fn takes_folder_trust(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> bool {
        self.resolve(provider_id, execution_profile)
            .await
            .is_ok_and(|profile| {
                let directory = profile.as_ref().map(|profile| profile.directory());
                self.launch_preparer
                    .takes_folder_trust(provider_id, directory)
            })
    }

    /// The main folder of the repository `worktree` was made in for `project`,
    /// when the person's trust there lets the provider start in `worktree` and,
    /// by `accounts`, nobody else can write to it.
    pub fn repository_to_trust(
        &self,
        provider_id: &ProviderIdV1,
        project: &Path,
        worktree: &Path,
        accounts: &impl AccountDirectory,
    ) -> Option<PathBuf> {
        dure_provider_profile::repository_to_trust(
            provider_id.as_str(),
            self.launch_preparer.platform_home()?,
            project,
            worktree,
        )
        .filter(|repository| only_the_user_writes(repository, accounts))
    }

    /// Records `worktree`, which Dure just made, as trusted in the profile this
    /// launch uses, when the provider asks in each worktree and already trusts
    /// the repository's main folder there. Says whether it wrote.
    pub async fn carry_repository_trust(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        worktree: &Path,
    ) -> Result<bool, String> {
        if !dure_provider_profile::asks_in_each_worktree(provider_id.as_str()) {
            return Ok(false);
        }
        // Git's own link, not the path a caller named as the project: trust in
        // a subfolder or in another worktree is not trust in the repository.
        let Some(repository) = dure_git_checkout::linked_worktree_repository(worktree) else {
            return Ok(false);
        };
        let prepared = self
            .prepare_for_launch(provider_id, execution_profile)
            .await
            .map_err(|error| error.code().to_string())?;
        let directory = prepared
            .resolved()
            .map(|profile| profile.directory().to_path_buf());
        let preparer = Arc::clone(&self.launch_preparer);
        let (provider_id, worktree) = (provider_id.clone(), worktree.to_path_buf());
        // It may wait for another agent's write to the same record.
        tokio::task::spawn_blocking(move || {
            // The person may have trusted the repository on another account.
            let _ = preparer.carry_account_trust(&provider_id, directory.as_deref(), &repository);
            preparer.carry_repository_trust(
                &provider_id,
                directory.as_deref(),
                &repository,
                &worktree,
            )
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(str::to_string)
    }

    /// Records `folder` as trusted in the profile this launch uses when the
    /// person trusted it on another of their accounts, for a provider whose
    /// accounts each keep their own record. Says whether it wrote.
    pub async fn carry_account_trust(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        folder: &Path,
    ) -> Result<bool, String> {
        if !dure_provider_profile::asks_in_each_worktree(provider_id.as_str()) {
            self.settle_made_trust(folder).await;
            return Ok(false);
        }
        let prepared = self
            .prepare_for_launch(provider_id, execution_profile)
            .await
            .map_err(|error| error.code().to_string())?;
        self.carry_account_trust_to(provider_id, &prepared, folder)
            .await
    }

    /// `carry_account_trust` for a launch whose profile is prepared.
    pub async fn carry_account_trust_to(
        &self,
        provider_id: &ProviderIdV1,
        prepared: &PreparedProviderCredentialLaunchV1,
        folder: &Path,
    ) -> Result<bool, String> {
        self.settle_made_trust(folder).await;
        let directory = prepared
            .resolved()
            .map(|profile| profile.directory().to_path_buf());
        let preparer = Arc::clone(&self.launch_preparer);
        let (provider_id, folder) = (provider_id.clone(), folder.to_path_buf());
        // It may wait for another agent's write to the same record.
        tokio::task::spawn_blocking(move || {
            preparer.carry_account_trust(&provider_id, directory.as_deref(), &folder)
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(str::to_string)
    }

    /// Records `folder`, which this start created just now for `agent_id`, as
    /// trusted in the account it launches with. Where it can't, the person is
    /// asked as for any other folder.
    pub async fn trust_made_folder(
        &self,
        agent_id: &AgentIdV1,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        folder: &Path,
    ) {
        let Ok(profile) = self.resolve(provider_id, execution_profile).await else {
            return;
        };
        let account = profile
            .as_ref()
            .and_then(|profile| profile.directory().file_name()?.to_str())
            .map(str::to_string);
        let (agent, provider) = (agent_id.to_string(), provider_id.as_str().to_string());
        let folder = folder.to_path_buf();
        let trusted = self.with_trust_homes(move |dure_home, platform_home| {
            let account = account.as_deref();
            dure_provider_profile::trust_made_folder(
                dure_home,
                platform_home,
                &agent,
                &provider,
                account,
                &folder,
            )
            .map(drop)
        });
        if !trusted.await {
            trust_not_carried(provider_id);
        }
    }

    /// Takes back the trust for the folder Dure made for an agent that was
    /// removed. Whoever removes it asks again on an error; an entry that had to
    /// stay otherwise goes at a later prune.
    pub async fn take_back_made_trust(&self, agent_id: &AgentIdV1) -> Result<(), &'static str> {
        let (dure_home, agent) = (self.home.clone(), agent_id.to_string());
        let ended = tokio::task::spawn_blocking(move || {
            dure_provider_profile::end_made_trust(&dure_home, &agent)
        });
        match ended.await {
            Ok(Ok(true)) => self.prune_worktree_trust().await,
            Ok(Ok(false)) => {}
            _ => return Err("workspace_trust_unavailable"),
        }
        Ok(())
    }

    /// Before a launch in `folder`: trust for a folder Dure made there isn't
    /// trust in one that took its place. Says whether that is settled.
    async fn settle_made_trust(&self, folder: &Path) -> bool {
        let folder = folder.to_path_buf();
        let settled = self.with_trust_homes(move |dure_home, platform_home| {
            dure_provider_profile::settle_made_trust(dure_home, platform_home, &folder)
        });
        let settled = settled.await;
        if !settled {
            backend_log::record(event::worktree_trust_not_removed());
        }
        settled
    }

    /// The account a question about `folder` names for the login `account` of
    /// `execution_profile`, or none where the answer counts for every account.
    /// Where the person's own login trusts the folder already, only a login that
    /// doesn't follow it needs an answer of its own.
    pub async fn folder_trust_account(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        account: &str,
        folder: &str,
    ) -> Option<String> {
        let provider = provider_id.as_str().to_owned();
        let asked = PathBuf::from(folder);
        let shared = self.in_trust_homes(move |_, home| {
            Ok(dure_provider_profile::shared_trust(home, &provider, &asked))
        });
        let reaches = match shared.await {
            Ok(Some(true)) => {
                self.workspace_trusted(provider_id, execution_profile, Path::new(folder))
                    .await
                    == Ok(true)
            }
            Ok(Some(false)) => true,
            Ok(None) | Err(_) => false,
        };
        (!reaches).then(|| account.to_owned())
    }

    /// Runs `change` with Dure's home and the person's, away from the runtime:
    /// it may wait for another agent's write to the same record. Says whether
    /// it worked; without a home there is nothing to change.
    async fn with_trust_homes(
        &self,
        change: impl FnOnce(&Path, &Path) -> Result<(), String> + Send + 'static,
    ) -> bool {
        self.launch_preparer.platform_home().is_none() || self.in_trust_homes(change).await.is_ok()
    }

    /// The same, saying what came of it. Only the person's own answer changes
    /// what they trust (`signed_folder_trust`).
    pub async fn in_trust_homes<T: Send + 'static>(
        &self,
        change: impl FnOnce(&Path, &Path) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let platform_home = self.launch_preparer.platform_home();
        let platform_home = platform_home.ok_or("home directory is unavailable")?;
        let (dure_home, platform_home) = (self.home.clone(), platform_home.to_path_buf());
        tokio::task::spawn_blocking(move || change(&dure_home, &platform_home))
            .await
            .map_err(|error| error.to_string())?
    }

    /// Takes back the trust carried to worktrees that are gone or replaced, and
    /// from where the person has taken it back since. The backend log says when an entry had to stay; the next call tries again.
    pub async fn prune_worktree_trust(&self) {
        if !self
            .with_trust_homes(dure_provider_profile::prune_worktree_trust)
            .await
        {
            backend_log::record(event::worktree_trust_not_removed());
        }
    }

    /// Prepares the profile a launch uses, as the launch itself would, and
    /// reads provider state from its directory.
    async fn read_prepared_profile<T>(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        read: impl FnOnce(Option<&Path>) -> Result<T, &'static str>,
    ) -> Result<T, String> {
        let prepared = self
            .prepare_for_launch(provider_id, execution_profile)
            .await
            .map_err(|error| error.code().to_string())?;
        read(prepared.resolved().map(|profile| profile.directory())).map_err(str::to_string)
    }

    /// Observes provider account + organization identities for `provider_id`
    /// when `policy` names recovery groups: the provider's own login
    /// (`default`) and every registered login (read once per unique profile
    /// folder/generation). Logins whose provider account or organization
    /// cannot be read are omitted so they never count as inside a group by
    /// provider identity.
    pub async fn observe_group_identities(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
        policy: &ProviderRecoveryPolicyV1,
        observed_at_ms: i64,
    ) -> dure_app::ProviderRecoveryAccountIdentitiesV1 {
        if policy.groups.is_empty() {
            return dure_app::ProviderRecoveryAccountIdentitiesV1::default();
        }
        self.observe_all_provider_identities(provider_id, registered, observed_at_ms)
            .await
    }

    pub async fn observe_all_provider_identities(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
        observed_at_ms: i64,
    ) -> dure_app::ProviderRecoveryAccountIdentitiesV1 {
        let mut identities = dure_app::ProviderRecoveryAccountIdentitiesV1::default();
        if !dure_app::provider_reports_account_identity(provider_id) {
            return identities;
        }
        if let Some(account) = self
            .observe_login(
                provider_id,
                registered,
                &AgentExecutionProfileV1::ProviderDefault,
                observed_at_ms,
            )
            .await
            .and_then(|obs| obs.group_identity)
        {
            identities.insert(dure_app::PROVIDER_DEFAULT_ACCOUNT_ID_V1, account);
        }
        let mut by_generation: std::collections::HashMap<&str, Option<String>> =
            std::collections::HashMap::new();
        for profile in registered {
            let account =
                if let Some(cached) = by_generation.get(profile.credential_generation.as_str()) {
                    cached.clone()
                } else {
                    let observed = self
                        .observe_login(
                            provider_id,
                            registered,
                            &profile.execution_profile(),
                            observed_at_ms,
                        )
                        .await
                        .and_then(|obs| obs.group_identity);
                    by_generation.insert(profile.credential_generation.as_str(), observed.clone());
                    observed
                };
            if let Some(account) = account {
                identities.insert_profile(
                    profile.reference_id.clone(),
                    profile.credential_generation.clone(),
                    account,
                );
            }
        }
        identities
    }

    /// One look at a recovery pool for an agent on `model`: the app's latest
    /// reading for each account and the accounts it must not move to, because
    /// the app found them signed out, found that model's own window used up,
    /// or they sign in as the same provider account as the source, and the
    /// accounts outside the source's organization that the policy does not
    /// group with it. A login this host cannot read has no known
    /// organization, and neither has a source that names its account ID
    /// alone: the login registered for it now may be another one.
    pub async fn observe_recovery_pool(
        &self,
        (source_policy, source): (&ProviderRecoveryPolicyV1, &AgentExecutionProfileV1),
        model: Option<&str>,
        matching: Option<crate::provider_login_observation::MoveWindow<'_>>,
        (policy, project_set): (&ProviderRecoveryPolicyV1, &dure_app::EffectiveAccountSetV1),
        observed_at_ms: i64,
        terminal: bool,
    ) -> Result<RecoveryPoolObservationV1, &'static str> {
        let provider_id = &policy.provider_id;
        let registered = self.store.provider_credential_profiles(provider_id).await;
        let read_registered = registered.is_ok();
        let registered = registered.unwrap_or_default();
        // An Agent that goes on with another provider comes from none of the
        // policy's own logins.
        let source_provider = &source_policy.provider_id;
        let same_provider = source_provider == provider_id;
        let source_registered = if same_provider {
            Vec::new()
        } else {
            self.store
                .provider_credential_profiles(source_provider)
                .await
                .map_err(|_| "agent_recovery_store_failed")?
        };
        let mut pool = RecoveryPoolObservationV1::default();
        // Without the registered accounts, aliases of grouped logins or
        // project-set accounts cannot be recognized; fail the look rather than
        // poisoning the attempt or risking a cross-boundary move.
        if !read_registered && (!policy.groups.is_empty() || project_set.needs_check()) {
            return Err("agent_recovery_store_failed");
        }
        // A source that names its account ID alone may run another login than
        // the one registered for it now: nothing known of that one decides.
        let source_login = match source.unclaimed_reference_id() {
            Some(_) => ProviderLoginObservationV1::default(),
            None if !same_provider => self
                .observe_profile_login(source_provider, source, observed_at_ms)
                .await
                .unwrap_or_default(),
            None => self
                .observe_login(provider_id, &registered, source, observed_at_ms)
                .await
                .unwrap_or_default(),
        };
        if matching.is_some() && !source_login.allows_alternative(source) {
            return Ok(pool);
        }
        let mut identities = if project_set.needs_check() {
            self.observe_all_provider_identities(provider_id, &registered, observed_at_ms)
                .await
        } else {
            self.observe_group_identities(provider_id, &registered, policy, observed_at_ms)
                .await
        };
        let mut source_identities = if same_provider {
            dure_app::ProviderRecoveryAccountIdentitiesV1::default()
        } else if project_set.needs_check() {
            self.observe_all_provider_identities(
                source_provider,
                &source_registered,
                observed_at_ms,
            )
            .await
        } else {
            self.observe_group_identities(
                source_provider,
                &source_registered,
                source_policy,
                observed_at_ms,
            )
            .await
        };
        if same_provider {
            if !policy.groups.is_empty() || project_set.needs_check() {
                identities.insert_login(source, source_login.group_identity.as_deref());
            }
        } else if !source_policy.groups.is_empty() || project_set.needs_check() {
            source_identities.insert_login(source, source_login.group_identity.as_deref());
        }
        let mut eligible = Vec::with_capacity(policy.accounts.len());
        for account in &policy.accounts {
            // A forgotten account takes no Agent, though the policy may still
            // list it: only one already on it keeps it.
            if read_registered
                && !registered
                    .iter()
                    .any(|profile| profile.reference_id == account.profile.reference_id)
            {
                pool.set_aside.unusable.push(account.profile.clone());
                continue;
            }
            let target = account.execution_profile();
            if terminal && self.first_setup_open(provider_id, &target).await {
                pool.set_aside.unusable.push(account.profile.clone());
                continue;
            }
            eligible.push((account, target));
        }
        let claude_sign_ins: Vec<Option<ListedSignIn>> = if provider_id.as_str() == "claude" {
            futures_util::future::join_all(eligible.iter().map(|(account, target)| {
                let generation = account.profile.credential_generation.as_str();
                async move {
                    let resolved = self
                        .inspect_launch_profile(provider_id, target)
                        .await
                        .ok()
                        .flatten()?;
                    let environment =
                        native_provider_state_environment(provider_id, Some(&resolved)).ok()?;
                    let stored = self.launch_preparer.stored_login(provider_id, &environment);
                    let ask = |stored| {
                        self.listed_sign_in(provider_id, &environment, stored, observed_at_ms)
                    };
                    Some(
                        self.listed_sign_ins
                            .sign_in(generation, observed_at_ms, |_| true, stored, ask)
                            .await,
                    )
                }
            }))
            .await
        } else {
            vec![None; eligible.len()]
        };
        for ((account, target), sign_in) in eligible.into_iter().zip(claude_sign_ins) {
            if sign_in.is_some_and(|status| status.signed_in == Some(false)) {
                pool.listed_signed_out.push(account.profile.clone());
            }
            let login = self
                .observe_login(provider_id, &registered, &target, observed_at_ms)
                .await;
            if (!policy.groups.is_empty() || project_set.needs_check())
                && let Some(observed_account) =
                    login.as_ref().and_then(|l| l.group_identity.as_ref())
            {
                identities.insert_profile(
                    account.profile.reference_id.clone(),
                    account.profile.credential_generation.clone(),
                    observed_account.clone(),
                );
            }
            let from = ProviderRecoveryLoginV1 {
                login: source,
                organization: source_login.organization.as_ref(),
            };
            let to = ProviderRecoveryLoginV1 {
                login: &target,
                organization: login.as_ref().and_then(|login| login.organization.as_ref()),
            };
            let may_move = dure_app::decide_account_move(dure_app::AccountMoveBoundaryRequestV1 {
                set: project_set,
                source_provider,
                source: dure_app::CrossProviderMoveSideV1 {
                    policy: Some(source_policy),
                    registered: if same_provider {
                        &registered
                    } else {
                        &source_registered
                    },
                    identities: if same_provider {
                        &identities
                    } else {
                        &source_identities
                    },
                    login: from,
                },
                target_provider: provider_id,
                target: dure_app::CrossProviderMoveSideV1 {
                    policy: Some(policy),
                    registered: &registered,
                    identities: &identities,
                    login: to,
                },
            })
            .is_allowed();
            if !may_move {
                pool.set_aside
                    .other_organization
                    .push(account.profile.clone());
            }
            let Some(login) = login else {
                continue;
            };
            if let Some((used_percent, observed_at_ms)) = login.limit_reading() {
                pool.usage.push(ProviderRecoveryUsageV1 {
                    profile: account.profile.clone(),
                    used_percent,
                    observed_at_ms,
                });
            }
            let room = match matching {
                Some((limit, models)) => login.move_window(limit, models),
                None => login.launch_window(model),
            };
            if let Some(window) = room {
                let models = match matching {
                    Some((_, models)) => models.iter().map(Option::as_deref).collect(),
                    None => vec![model],
                };
                pool.rooms.push(ProviderAccountRoomV1 {
                    usage: ProviderRecoveryUsageV1 {
                        profile: account.profile.clone(),
                        used_percent: Some(window.used_percent),
                        observed_at_ms: window.captured_at_ms,
                    },
                    week: login.week(&models, observed_at_ms),
                    login_expires_at_ms: sign_in.and_then(|status| status.login_expires_at_ms),
                });
            }
            let own =
                same_provider && login.account.is_some() && login.account == source_login.account;
            if own {
                pool.own.push(account.profile.clone());
            }
            let login_unusable = login.signed_in == Some(false) || login.exhausted_for_model(model);
            if own && !login_unusable {
                pool.own_usable.push(account.profile.clone());
            }
            if own || login_unusable {
                pool.set_aside.unusable.push(account.profile.clone());
            }
        }
        Ok(pool)
    }

    /// When one login's limit resets, as its provider last reported the
    /// fuller current window to this host. `None` when nothing current is
    /// recorded for it.
    pub async fn observe_limit_reset(
        &self,
        provider_id: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        observed_at_ms: i64,
    ) -> Option<i64> {
        self.observe_profile_login(provider_id, profile, observed_at_ms)
            .await?
            .limit_resets_at_ms()
    }

    /// When the usage window resets that keeps one login from running
    /// `model`, if this host's latest reading found that window used up.
    /// `None` when the reading found room, or says nothing of the login.
    pub async fn observe_launch_limit_reset(
        &self,
        provider_id: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        model: Option<&str>,
        observed_at_ms: i64,
    ) -> Option<i64> {
        self.observe_profile_login(provider_id, profile, observed_at_ms)
            .await?
            .launch_limit(model, observed_at_ms)
            .map(|window| window.resets_at_ms)
    }

    /// The organization one execution profile's login signs in to, as its
    /// provider records it on this host.
    pub async fn observe_organization(
        &self,
        provider_id: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        observed_at_ms: i64,
    ) -> Option<ProviderOrganizationV1> {
        self.observe_profile_login(provider_id, profile, observed_at_ms)
            .await?
            .organization
    }

    /// When the app last wrote the provider's usage readings; see
    /// `ProviderCredentialProfileLaunchPreparer::usage_check_stamp`. Taken
    /// before a reading, it tells whether a newer one may have come since.
    pub fn usage_check_stamp(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Option<crate::provider_login_observation::UsageCheckStampV1> {
        self.launch_preparer.usage_check_stamp(provider_id)
    }

    pub fn program_missing(&self, provider: &ProviderIdV1) -> bool {
        self.launch_preparer.program_missing(provider)
    }

    /// A suggestion must not create a generation marker or repair a
    /// registration. Launch resolution repeats the identity check in full.
    pub async fn inspect_launch_profile(
        &self,
        provider: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
    ) -> Result<Option<ResolvedProviderCredentialProfileV1>, ProviderCredentialProfileErrorV1> {
        let seen = self
            .inspect_registration(provider, profile, AccountLookup::Registered)
            .await
            .map_err(|failure| failure.error)?;
        Ok(seen.map(|entry| ResolvedProviderCredentialProfileV1 {
            profile: entry.registration.profile,
            directory: entry.directory.canonical_path,
            directory_device: entry.directory.device,
            directory_inode: entry.directory.inode,
        }))
    }

    /// Match the usage reader's set of managed login files by name. A
    /// renewal may rewrite the same files. Never read their contents.
    pub async fn suggestion_stamp(
        &self,
        provider: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
    ) -> Result<(StoredLoginV1, Option<ModelOwner>), ProviderCredentialProfileErrorV1> {
        let resolved = self.inspect_launch_profile(provider, profile).await?;
        if let (Some(invocation), Some(login)) = (
            dure_app::provider_account_invocation_v1(provider.as_str()),
            resolved.as_ref(),
        ) {
            let files = invocation
                .login_files(login.directory())
                .map_err(|_| ProviderCredentialProfileErrorV1::StaleGeneration)?;
            let stored = StoredLoginV1 {
                present: Some(invocation.has_login_files(&files)),
                written_at_ms: files
                    .iter()
                    .filter_map(|path| file_written_at_ms(path))
                    .max(),
                covers_every_store: true,
            };
            let owner = (stored.present == Some(true)).then(|| {
                ModelOwner::ManagedFiles(
                    files
                        .iter()
                        .filter_map(|path| path.file_name().map(Into::into))
                        .collect(),
                )
            });
            return Ok((stored, owner));
        }
        let environment = native_provider_state_environment(provider, resolved.as_ref())?;
        Ok((
            self.launch_preparer
                .stored_login(provider, &environment)
                .await,
            None,
        ))
    }

    /// Check the launch environment without preparing or copying any profile.
    pub async fn launch_sign_in(
        &self,
        provider: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        now: i64,
    ) -> Result<Option<ClaudeAuthStatus>, ProviderCredentialProfileErrorV1> {
        let resolved = self.inspect_launch_profile(provider, profile).await?;
        let environment = native_provider_state_environment(provider, resolved.as_ref())?;
        Ok(self
            .launch_preparer
            .login_auth_status(provider, &environment, now)
            .await)
    }

    /// The host's latest record of the login one execution profile runs.
    pub async fn observe_profile_login(
        &self,
        provider_id: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        observed_at_ms: i64,
    ) -> Option<ProviderLoginObservationV1> {
        let registered = self
            .store
            .provider_credential_profiles(provider_id)
            .await
            .unwrap_or_default();
        self.observe_login(provider_id, &registered, profile, observed_at_ms)
            .await
    }

    /// The host's latest record of one login, with every ID registered for
    /// its profile directory. A profile that names its account ID alone is
    /// read by the login registered for it now. `None` when the profile cannot
    /// be resolved.
    async fn observe_login(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
        profile: &AgentExecutionProfileV1,
        observed_at_ms: i64,
    ) -> Option<ProviderLoginObservationV1> {
        let resolved = match profile {
            AgentExecutionProfileV1::ProviderDefault => None,
            profile => {
                let registered_now = profile.claiming(|reference_id| {
                    registered
                        .iter()
                        .find(|account| account.reference_id == reference_id)
                        .map(|account| account.credential_generation.clone())
                });
                Some(
                    self.inspect_registration(
                        provider_id,
                        &registered_now,
                        AccountLookup::Registered,
                    )
                    .await
                    .ok()
                    .flatten()?,
                )
            }
        };
        Some(self.observe_resolved_login(
            provider_id,
            registered,
            resolved.as_ref().map(|seen| {
                (
                    &seen.registration.profile,
                    seen.directory.canonical_path.as_path(),
                )
            }),
            observed_at_ms,
        ))
    }

    fn observe_resolved_login(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
        resolved: Option<(&ProviderCredentialProfileV1, &Path)>,
        observed_at_ms: i64,
    ) -> ProviderLoginObservationV1 {
        let reference_ids = resolved.map_or_else(Vec::new, |(profile, _)| {
            registered
                .iter()
                .filter(|registered| {
                    registered.credential_generation == profile.credential_generation
                })
                .map(|registered| registered.reference_id.clone())
                .collect()
        });
        let login = self.launch_preparer.observe_login(
            provider_id,
            resolved.map(|(_, directory)| directory),
            &reference_ids,
            observed_at_ms,
        );
        if login.signed_in == Some(false) {
            let profile = resolved
                .map_or(AgentExecutionProfileV1::ProviderDefault, |(profile, _)| {
                    profile.execution_profile()
                });
            self.lookup.revoke(provider_id, &profile, observed_at_ms);
        }
        login
    }

    /// What this host last recorded about each registered login, once per
    /// credential generation, for clients to show: its use, and whether a
    /// launch finds it signed in, by the rules recovery decides with. A login
    /// whose profile directory does not resolve here is left out.
    ///
    /// For a list, `listed_with` has the reports that a login is signed out.
    /// An answer already under way will do for it, and so will what the
    /// provider confirmed a moment ago unless such a report still stands. A
    /// caller about to launch passes `None` and gets an answer of its own.
    /// Single owner for observing registered logins alongside standing Agent
    /// sign-out reports: observes each login, drops reports superseded by a
    /// newer sign-in or usage reading, and folds standing reports into each
    /// login's observation so every surface (`provider_recovery.get`, phone
    /// hub new-agent offers) reports the same signed-out state.
    pub async fn observe_registered_logins_with_reports(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
        mut signed_out: Vec<ProviderRecoverySignedOutV1>,
        reuse_listed: bool,
        observed_at_ms: i64,
    ) -> (
        Vec<RegisteredLoginObservationV1>,
        Vec<ProviderRecoverySignedOutV1>,
    ) {
        let mut logins = self
            .observe_registered_logins(
                provider_id,
                registered,
                reuse_listed.then_some(signed_out.as_slice()),
                observed_at_ms,
            )
            .await;
        signed_out.retain(|report| !logins.iter().any(|login| login.supersedes(report)));
        for report in &signed_out {
            self.lookup.revoke(
                provider_id,
                &report.profile.execution_profile(),
                report.signed_out_at_ms,
            );
            for login in &mut logins {
                login.apply_signed_out_report(report);
            }
        }
        (logins, signed_out)
    }

    pub async fn observe_registered_logins(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
        listed_with: Option<&[ProviderRecoverySignedOutV1]>,
        observed_at_ms: i64,
    ) -> Vec<RegisteredLoginObservationV1> {
        let mut logins: Vec<&ProviderCredentialProfileV1> = Vec::new();
        for profile in registered {
            if !logins
                .iter()
                .any(|login| login.credential_generation == profile.credential_generation)
            {
                logins.push(profile);
            }
        }
        futures_util::future::join_all(logins.into_iter().map(|profile| {
            self.observe_registered_login(
                provider_id,
                registered,
                profile,
                listed_with,
                observed_at_ms,
            )
        }))
        .await
        .into_iter()
        .flatten()
        .collect()
    }

    async fn observe_registered_login(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
        profile: &ProviderCredentialProfileV1,
        listed_with: Option<&[ProviderRecoverySignedOutV1]>,
        observed_at_ms: i64,
    ) -> Option<RegisteredLoginObservationV1> {
        let execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: profile.reference_id.clone(),
            credential_generation: Some(profile.credential_generation.clone()),
        };
        let resolved = self
            .resolve(provider_id, &execution_profile)
            .await
            .ok()
            .flatten()?;
        let login = self.observe_resolved_login(
            provider_id,
            registered,
            Some((resolved.profile(), resolved.directory())),
            observed_at_ms,
        );
        let generation = &profile.credential_generation;
        let first_setup_open = self
            .first_setup_at(provider_id, Some(resolved.directory()))
            .await;
        let observation = |sign_in: &ListedSignIn| {
            let renewed_at_ms = sign_in.written_at_ms.max(login.usage.captured_at_ms);
            let check_signed_out = login.signed_out.filter(|detail| {
                renewed_at_ms.is_none_or(|renewed| {
                    let check_at = login
                        .usage
                        .last_check
                        .as_ref()
                        .map(|check| check.checked_at_ms)
                        .max(detail.since_ms);
                    check_at.is_some_and(|at| at >= renewed)
                })
            });
            let signed_out = (sign_in.signed_in == Some(false))
                .then(|| LoginSignedOutV1::merge(sign_in.signed_out, check_signed_out))
                .flatten();
            let login_expires_at_ms = (sign_in.signed_in != Some(false))
                .then_some(sign_in.login_expires_at_ms)
                .flatten();
            let mut usage = login.usage.clone();
            if sign_in.signed_in == Some(true) || check_signed_out.is_none() {
                usage.signed_out = None;
            }
            RegisteredLoginObservationV1 {
                first_setup_open,
                credential_generation: generation.clone(),
                signed_in: sign_in.signed_in,
                signed_out,
                login_expires_at_ms,
                confirmed: sign_in.confirmed,
                renewed_at_ms,
                usage: Some(usage).filter(|usage| !usage.is_unknown()),
                organization: login.organization.clone(),
                provider_identity: login.group_identity.clone(),
            }
        };
        // A check that found the login signed out needs no question.
        if login.signed_in == Some(false) {
            return Some(observation(&ListedSignIn::signed_out(login.signed_out)));
        }
        let Ok(environment) = native_provider_state_environment(provider_id, Some(&resolved))
        else {
            return Some(observation(&ListedSignIn::default()));
        };
        let stored = self.launch_preparer.stored_login(provider_id, &environment);
        let ask = |stored| self.listed_sign_in(provider_id, &environment, stored, observed_at_ms);
        let sign_in = match listed_with {
            Some(reports) => {
                let earlier_counts = |earlier: &ListedSignIn| {
                    let earlier = observation(earlier);
                    reports
                        .iter()
                        .filter(|report| report.profile.credential_generation == *generation)
                        .all(|report| earlier.supersedes(report))
                };
                self.listed_sign_ins
                    .sign_in(generation, observed_at_ms, earlier_counts, stored, ask)
                    .await
            }
            None => ask(stored.await).await,
        };
        if sign_in.signed_in == Some(false) {
            self.lookup
                .revoke(provider_id, &execution_profile, observed_at_ms);
        } else {
            self.listed_expiry(
                provider_id,
                &execution_profile,
                &login,
                &sign_in,
                observed_at_ms,
            );
        }
        Some(observation(&sign_in))
    }

    /// Whether the account listing shows a login launched with this
    /// environment and `stored` credential signed in, and when that credential
    /// was last written; see `provider_login_observation::listed_sign_in`. A
    /// confirmed-missing credential needs no question.
    async fn listed_sign_in(
        &self,
        provider_id: &ProviderIdV1,
        environment: &ProviderStateEnvironment,
        stored: StoredLoginV1,
        observed_at_ms: i64,
    ) -> ListedSignIn {
        if stored.present == Some(false) {
            return ListedSignIn::signed_out(Some(LoginSignedOutV1 {
                since_ms: None,
                last_seen: Some(SignedOutObservation::NoStoredLogin),
            }));
        }
        let status = self
            .launch_preparer
            .login_auth_status(provider_id, environment, observed_at_ms)
            .await;
        let signed_in = crate::provider_login_observation::listed_sign_in(
            stored.present,
            status.map(ClaudeAuthStatus::is_signed_in),
        );
        ListedSignIn {
            signed_in,
            confirmed: matches!(status, Some(ClaudeAuthStatus::SignedIn { .. })),
            written_at_ms: stored.written_at_ms,
            signed_out: (signed_in == Some(false))
                .then(|| status.and_then(ClaudeAuthStatus::signed_out_detail))
                .flatten(),
            login_expires_at_ms: (signed_in != Some(false))
                .then(|| status.and_then(ClaudeAuthStatus::login_expires_at_ms))
                .flatten(),
        }
    }

    /// Whether the provider says this account's login is signed out, asked
    /// with the environment its launch would get. Unknown is not signed out.
    pub async fn login_signed_out(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        observed_at_ms: i64,
    ) -> bool {
        let Ok(prepared) = self
            .prepare_for_launch(provider_id, execution_profile)
            .await
        else {
            return false;
        };
        let signed_out = self
            .launch_preparer
            .login_signed_in(provider_id, &prepared.environment, observed_at_ms)
            .await
            == Some(false);
        if signed_out {
            self.lookup
                .revoke(provider_id, execution_profile, observed_at_ms);
        }
        signed_out
    }

    /// Prepare one generation-fenced profile at the last boundary before exec.
    pub async fn prepare_for_launch(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> Result<PreparedProviderCredentialLaunchV1, ProviderCredentialProfileErrorV1> {
        self.prepare_for_launch_with_detail(provider_id, execution_profile)
            .await
            .map_err(|failure| failure.error)
    }

    /// `prepare_for_launch`, keeping what an unavailable credential lacked so
    /// a refused launch can say which account and check to fix.
    pub async fn prepare_for_launch_with_detail(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> Result<PreparedProviderCredentialLaunchV1, ProviderCredentialLaunchFailureV1> {
        self.prepare_for_launch_found(provider_id, execution_profile, AccountLookup::Registered)
            .await
    }

    /// `prepare_for_launch_with_detail` with the account `lookup` finds: an
    /// Agent's launch on its own binding takes a forgotten account too.
    pub async fn prepare_for_launch_found(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
        lookup: AccountLookup,
    ) -> Result<PreparedProviderCredentialLaunchV1, ProviderCredentialLaunchFailureV1> {
        let resolved = self
            .resolve_with_detail(provider_id, execution_profile, lookup)
            .await?;
        let prepared_launch = match resolved.as_ref() {
            Some(profile) => Some(
                self.launch_preparer
                    .prepare(provider_id, profile.directory())
                    .map_err(|failure| {
                        failure.for_account(provider_id, &profile.profile().reference_id)
                    })?,
            ),
            None => None,
        };
        let prepared = self
            .resolve_with_detail(provider_id, execution_profile, lookup)
            .await?;
        if resolved.as_ref().map(|profile| profile.profile())
            != prepared.as_ref().map(|profile| profile.profile())
            || resolved.as_ref().map(|profile| profile.directory())
                != prepared.as_ref().map(|profile| profile.directory())
            || resolved
                .as_ref()
                .map(|profile| (profile.directory_device, profile.directory_inode))
                != prepared
                    .as_ref()
                    .map(|profile| (profile.directory_device, profile.directory_inode))
        {
            return Err(ProviderCredentialProfileErrorV1::StaleGeneration.into());
        }
        let environment = match (prepared.as_ref(), prepared_launch) {
            (Some(profile), Some(launch))
                if launch.directory() == profile.directory()
                    && launch.directory_id()
                        == (dure_private_files::FileId {
                            volume: profile.directory_device,
                            file: profile.directory_inode.into(),
                        }) =>
            {
                launch.into_environment()
            }
            (None, None) => self.launch_preparer.prepare_default(provider_id)?,
            _ => return Err(ProviderCredentialProfileErrorV1::StaleGeneration.into()),
        };
        Ok(PreparedProviderCredentialLaunchV1 {
            resolved: prepared,
            environment,
        })
    }

    /// Normalize one immutable Hmux launch reference (current public id or
    /// legacy profile-directory name) to its durable backend generation
    /// without authorizing another filesystem launch.
    pub async fn registered_launch_reference(
        &self,
        provider_id: &ProviderIdV1,
        launch_reference: &str,
    ) -> Result<RegisteredProviderCredentialProfileV1, ProviderCredentialProfileErrorV1> {
        let registration = self
            .store
            .provider_credential_profile_for_launch_reference(provider_id, launch_reference)
            .await
            .map_err(map_store_error)?
            .ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
        registration
            .validate()
            .map_err(|_| ProviderCredentialProfileErrorV1::Conflict)?;
        if registration.profile.provider_id != *provider_id
            || (registration.profile.reference_id != launch_reference
                && registration.profile_directory_name.as_str() != launch_reference)
        {
            return Err(ProviderCredentialProfileErrorV1::Conflict);
        }
        Ok(RegisteredProviderCredentialProfileV1 {
            profile: registration.profile,
            profile_directory_name: registration.profile_directory_name,
            profile_device: registration.profile_device,
            profile_inode: registration.profile_inode,
        })
    }

    /// Prove that an immutable Hmux recipe launched the registered logical
    /// credential, without claiming that the legacy process used the
    /// registry's current credential generation.
    pub async fn verified_native_launch_reference(
        &self,
        provider_id: &ProviderIdV1,
        launch_reference: &str,
        observed_environment: &ProviderStateEnvironment,
    ) -> Result<RegisteredProviderCredentialProfileV1, ProviderCredentialProfileErrorV1> {
        let registered = self
            .registered_launch_reference(provider_id, launch_reference)
            .await?;
        let resolved = self
            .resolve(
                provider_id,
                &AgentExecutionProfileV1::CredentialReference {
                    reference_id: registered.profile.reference_id.clone(),
                    credential_generation: Some(registered.profile.credential_generation.clone()),
                },
            )
            .await?
            .ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
        let expected_environment = native_provider_state_environment(provider_id, Some(&resolved))?;
        if &expected_environment != observed_environment {
            return Err(ProviderCredentialProfileErrorV1::Conflict);
        }
        let converged = self
            .registered_launch_reference(provider_id, launch_reference)
            .await?;
        if converged != registered {
            return Err(ProviderCredentialProfileErrorV1::StaleGeneration);
        }
        Ok(converged)
    }

    /// Resolve a `managed_replace_current_v1` launch environment back to the
    /// exact registered credential profile (or proven `ProviderDefault`) that
    /// would produce it. Refuses empty environments for credential-scoped
    /// providers, refuses partial/root-only matches, refuses ambiguity, and
    /// claims a credential generation only when `login_at_start` proves it was
    /// in place before `host_created_unix_ms`.
    pub async fn resolve_observed_native_environment(
        &self,
        provider_id: &ProviderIdV1,
        observed_environment: &ProviderStateEnvironment,
        launch_reference: Option<&str>,
        host_created_unix_ms: Option<u64>,
    ) -> Result<AgentExecutionProfileV1, ProviderCredentialProfileErrorV1> {
        if let Some(reference) = launch_reference {
            let registered = self
                .verified_native_launch_reference(provider_id, reference, observed_environment)
                .await?;
            return Ok(self
                .login_at_start(
                    provider_id,
                    &AgentExecutionProfileV1::CredentialReference {
                        reference_id: registered.profile().reference_id.clone(),
                        credential_generation: None,
                    },
                    host_created_unix_ms,
                )
                .await);
        }
        // For providers with a credential environment policy, `default_environment`
        // explicitly strips every state-root variable, so an empty observed
        // environment never matches `ProviderDefault`. Providers without profile
        // selectors have an empty native default and no selectable accounts.
        let default_environment = native_provider_state_environment(provider_id, None)?;
        if *observed_environment == default_environment {
            return Ok(AgentExecutionProfileV1::ProviderDefault);
        }
        let _policy = provider_credential_environment_policy_v1(provider_id.as_str())
            .ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
        let registrations = self
            .store
            .provider_credential_profiles(provider_id)
            .await
            .map_err(map_store_error)?;
        let mut exact_matches = Vec::new();
        for profile in registrations {
            if profile.validate().is_err() || profile.provider_id != *provider_id {
                continue;
            }
            let execution_profile = AgentExecutionProfileV1::CredentialReference {
                reference_id: profile.reference_id.clone(),
                credential_generation: Some(profile.credential_generation.clone()),
            };
            let resolved = match self.resolve(provider_id, &execution_profile).await {
                Ok(Some(resolved)) => resolved,
                Ok(None) => continue,
                Err(ProviderCredentialProfileErrorV1::StoreFailed) => {
                    return Err(ProviderCredentialProfileErrorV1::StoreFailed);
                }
                Err(_) => continue,
            };
            let Ok(expected) = native_provider_state_environment(provider_id, Some(&resolved))
            else {
                continue;
            };
            if expected == *observed_environment {
                exact_matches.push(profile.reference_id);
            }
        }
        match exact_matches.as_slice() {
            [reference_id] => Ok(self
                .login_at_start(
                    provider_id,
                    &AgentExecutionProfileV1::CredentialReference {
                        reference_id: reference_id.clone(),
                        credential_generation: None,
                    },
                    host_created_unix_ms,
                )
                .await),
            [] => Err(ProviderCredentialProfileErrorV1::Unavailable),
            _ => Err(ProviderCredentialProfileErrorV1::Conflict),
        }
    }

    /// The folder of the account an Agent bound to `execution_profile` runs
    /// on, while it is in place under accounts/: the one registered for it,
    /// whatever its sign-in or generation, or the one of a forgotten account
    /// that carries the generation the binding names. Its provider keeps
    /// that account's conversations there. `None` for the provider's own
    /// login, an account not known here or a folder that is gone. It only
    /// looks: nothing is prepared.
    pub async fn bound_folder(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> Option<PathBuf> {
        let AgentExecutionProfileV1::CredentialReference { reference_id, .. } = execution_profile
        else {
            return None;
        };
        let Ok(registered) = self.registered_reference(provider_id, reference_id).await else {
            return self
                .forgotten_folder(provider_id, execution_profile)
                .await
                .ok()
                .flatten();
        };
        self.folder_of(&registered)
    }

    /// Each account registered for `provider_id`, with its folder as
    /// [`Self::bound_folder`] finds a registered account's: `None` for one
    /// that is gone. It only looks: nothing is prepared.
    pub async fn registered_folders(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<Vec<(String, Option<PathBuf>)>, ProviderCredentialProfileErrorV1> {
        let profiles = self
            .store
            .provider_credential_profiles(provider_id)
            .await
            .map_err(map_store_error)?;
        let mut folders = Vec::with_capacity(profiles.len());
        for profile in profiles {
            let folder = self
                .reference_folder(provider_id, &profile.reference_id)
                .await;
            folders.push((profile.reference_id, folder));
        }
        Ok(folders)
    }

    async fn reference_folder(
        &self,
        provider_id: &ProviderIdV1,
        reference_id: &str,
    ) -> Option<PathBuf> {
        let registered = self
            .registered_reference(provider_id, reference_id)
            .await
            .ok()?;
        self.folder_of(&registered)
    }

    /// The folder `registered` names, while it is in place under accounts/.
    fn folder_of(&self, registered: &RegisteredProviderCredentialProfileV1) -> Option<PathBuf> {
        observe_profile_directory(
            &self.home,
            &registered.profile_directory_name,
            ProviderCredentialProfileErrorV1::Unavailable,
        )
        .ok()
        .map(|folder| folder.canonical_path)
    }

    /// `profile` with the generation its account is registered with now, where
    /// it names none: an adopted session knows only its account, not the
    /// generation its process started on. For what starts next, never as the
    /// running process's own.
    pub async fn with_generation(
        &self,
        provider_id: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
    ) -> Result<AgentExecutionProfileV1, ProviderCredentialProfileErrorV1> {
        let AgentExecutionProfileV1::CredentialReference {
            reference_id,
            credential_generation: None,
        } = profile
        else {
            return Ok(profile.clone());
        };
        let registered = self.registered_reference(provider_id, reference_id).await?;
        Ok(AgentExecutionProfileV1::CredentialReference {
            reference_id: reference_id.clone(),
            credential_generation: Some(registered.profile().credential_generation.clone()),
        })
    }

    /// Read one public execution-profile reference without accepting private
    /// legacy directory aliases from an external request.
    pub async fn registered_reference(
        &self,
        provider_id: &ProviderIdV1,
        reference_id: &str,
    ) -> Result<RegisteredProviderCredentialProfileV1, ProviderCredentialProfileErrorV1> {
        let registration = self
            .store
            .provider_credential_profile(provider_id, reference_id)
            .await
            .map_err(map_store_error)?
            .ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
        registration
            .validate()
            .map_err(|_| ProviderCredentialProfileErrorV1::Conflict)?;
        if registration.profile.provider_id != *provider_id
            || registration.profile.reference_id != reference_id
        {
            return Err(ProviderCredentialProfileErrorV1::Conflict);
        }
        Ok(RegisteredProviderCredentialProfileV1 {
            profile: registration.profile,
            profile_directory_name: registration.profile_directory_name,
            profile_device: registration.profile_device,
            profile_inode: registration.profile_inode,
        })
    }
}

pub fn map_store_error(error: DomainStoreErrorV1) -> ProviderCredentialProfileErrorV1 {
    match error {
        DomainStoreErrorV1::InvalidRecord { .. } => {
            ProviderCredentialProfileErrorV1::RequestInvalid
        }
        DomainStoreErrorV1::IdentityConflict { .. } => ProviderCredentialProfileErrorV1::Conflict,
        _ => ProviderCredentialProfileErrorV1::StoreFailed,
    }
}

fn trust_not_carried(provider_id: &ProviderIdV1) -> &'static str {
    backend_log::record(event::worktree_trust_not_carried(event::LeftOut::named(
        provider_id.as_str(),
    )));
    "workspace_trust_unavailable"
}

#[cfg_attr(not(test), cfg(feature = "test-support"))]
pub mod test_support {
    pub use crate::listed_sign_ins::ListedSignIn;
    pub use crate::provider_account_process::account_environment;
}

#[cfg(test)]
mod tests {
    /// Removal first asks the provider to sign the account out, then deletes
    /// its folder, then forgets it; another provider's account is refused
    /// before anything happens.
    #[tokio::test]
    async fn removing_an_account_signs_it_out_then_deletes_its_folder_then_forgets_it() {
        use std::sync::Mutex;

        use dure_app_sqlite::SqliteDomainStore;

        use super::*;

        #[derive(Default)]
        struct Recorded(Mutex<Vec<String>>);

        impl ProviderCredentialProfileLaunchPreparer for Recorded {
            fn prepare(
                &self,
                _provider_id: &ProviderIdV1,
                _directory: &Path,
            ) -> Result<
                dure_provider_profile::PreparedProviderProfileLaunch,
                ProviderCredentialLaunchFailureV1,
            > {
                Err(ProviderCredentialProfileErrorV1::Unavailable.into())
            }

            fn sign_out_profile_directory<'a>(
                &'a self,
                _provider_id: &'a ProviderIdV1,
                name: &'a ProviderCredentialProfileDirectoryNameV1,
            ) -> Pin<Box<dyn Future<Output = Option<bool>> + Send + 'a>> {
                self.0
                    .lock()
                    .unwrap()
                    .push(format!("sign out {}", name.as_str()));
                Box::pin(async { Some(true) })
            }

            fn remove_profile_directory(
                &self,
                _provider_id: &ProviderIdV1,
                name: &ProviderCredentialProfileDirectoryNameV1,
            ) -> Result<bool, ProviderCredentialLaunchFailureV1> {
                let mut calls = self.0.lock().unwrap();
                let removed = format!("remove {}", name.as_str());
                let existed = !calls.contains(&removed);
                calls.push(removed);
                Ok(existed)
            }
        }

        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(
            SqliteDomainStore::open(&temporary.path().join("state.sqlite3"))
                .await
                .unwrap(),
        );
        let antigravity = ProviderIdV1::new("antigravity").unwrap();
        store
            .register_provider_credential_profile(
                None,
                &dure_app::ProviderCredentialProfileRegistrationV1 {
                    profile: ProviderCredentialProfileV1 {
                        schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                        provider_id: antigravity.clone(),
                        reference_id: "acc-agy".into(),
                        credential_generation: "credential-v1-first".into(),
                    },
                    profile_directory_name: ProviderCredentialProfileDirectoryNameV1::new(
                        &antigravity,
                        "antigravity-work",
                    )
                    .unwrap(),
                    profile_device: 1,
                    profile_inode: 2,
                },
            )
            .await
            .unwrap();
        let preparer = Arc::new(Recorded::default());
        let registry = ProviderCredentialProfileRegistry::with_launch_preparer(
            temporary.path().into(),
            store.clone(),
            preparer.clone(),
        );
        let remove = |provider: &str, account: &str| {
            registry.remove(RemoveProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: provider.into(),
                account_id: account.into(),
            })
        };

        assert_eq!(
            remove("codex", "codex-work")
                .await
                .err()
                .and_then(|failure| failure.detail),
            Some("provider_account_remove_unsupported".into())
        );
        assert!(preparer.0.lock().unwrap().is_empty());

        assert_eq!(
            remove("antigravity", "acc-agy").await.unwrap(),
            RemovedProviderCredentialProfileV1 {
                provider_id: "antigravity".into(),
                account_id: "acc-agy".into(),
                signed_out: Some(true),
            }
        );
        assert_eq!(
            *preparer.0.lock().unwrap(),
            ["sign out antigravity-work", "remove antigravity-work"]
        );
        assert!(
            store
                .provider_credential_profiles(&antigravity)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            remove("antigravity", "antigravity-work")
                .await
                .err()
                .and_then(|failure| failure.detail),
            Some("provider_account_not_found".into())
        );
    }

    #[test]
    fn antigravity_trust_reads_the_folders_agy_recorded_in_the_platform_home() {
        use super::*;
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("project");
        std::fs::create_dir(&workspace).unwrap();
        let workspace = dunce::canonicalize(workspace).unwrap();
        let preparer = NativeProviderCredentialProfileLaunchPreparer::new(
            root.path().join("dure"),
            Some(root.path().into()),
        );
        let antigravity = ProviderIdV1::new("antigravity").unwrap();
        assert_eq!(
            preparer.workspace_trusted(&antigravity, None, &workspace),
            Ok(false)
        );
        let settings = root.path().join(".gemini/antigravity-cli/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(
            &settings,
            serde_json::to_vec(&serde_json::json!({"trustedWorkspaces": [workspace]})).unwrap(),
        )
        .unwrap();
        assert_eq!(
            preparer.workspace_trusted(&antigravity, None, &workspace),
            Ok(true)
        );
        let gemini = ProviderIdV1::new("gemini").unwrap();
        assert_eq!(
            preparer.workspace_trusted(&gemini, None, &workspace),
            Err("workspace_trust_unavailable"),
            "it keeps no trust record Dure reads"
        );
    }

    /// An ACL closes the folder for real: a launch opens the folder's mode
    /// again, and that leaves the ACL in place.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_account_in_a_closed_folder_starts_with_its_files_and_the_log_says_why() {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let account = home.path().join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&account).unwrap();
        std::fs::create_dir(home.path().join(".codex")).unwrap();
        for folder in [".dure", ".dure/accounts", ".codex"] {
            let owner_only = std::fs::Permissions::from_mode(0o700);
            std::fs::set_permissions(home.path().join(folder), owner_only).unwrap();
        }
        let shared = home.path().join(".codex/config.toml");
        std::fs::write(&shared, "model = 'first'\n").unwrap();
        let preparer = NativeProviderCredentialProfileLaunchPreparer::new(
            home.path().join(".dure"),
            Some(home.path().into()),
        );
        let codex = ProviderIdV1::new("codex").unwrap();
        preparer.prepare(&codex, &account).unwrap();
        let _ = backend_log::take_recorded();

        let chmod = |change: &str| {
            let rule = "everyone deny add_file,add_subdirectory,delete_child";
            let done = std::process::Command::new("/bin/chmod")
                .args([change, rule])
                .arg(&account)
                .status();
            assert!(done.unwrap().success());
        };
        // Another model is something to write, and nothing the account must have.
        std::fs::write(&shared, "model = 'second'\n").unwrap();
        chmod("+a");
        let launches = [(); 2].map(|()| preparer.prepare(&codex, &account).is_ok());
        std::fs::write(&shared, "sandbox_mode = 'read-only'\n").unwrap();
        let refused = preparer.prepare(&codex, &account).err();
        chmod("-a");
        assert_eq!(launches, [true, true]);
        let reason = refused.unwrap().detail.unwrap();
        assert!(
            reason.starts_with("credential_overlay_unwritable: write the new file: ")
                && reason.contains("may have changed"),
            "{reason}"
        );
        assert_eq!(
            std::fs::read_to_string(account.join("config.toml")).unwrap(),
            "model = 'first'\n"
        );
        let expected = event::account_settings_not_written(
            Some(AccountProvider::Codex),
            dure_provider_profile::WriteStep::Stage.into(),
            Some(SystemCode(libc::EACCES)),
        );
        let recorded = backend_log::take_recorded();
        assert_eq!(recorded.len(), 1, "said once: {recorded:?}");
        assert!(recorded[0].repeats(&expected), "{recorded:?}");
    }

    #[test]
    fn unattended_claude_trust_uses_the_selected_config_and_never_creates_one() {
        use super::*;
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("project");
        let selected = root.path().join("selected");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&selected).unwrap();
        let workspace = dunce::canonicalize(workspace).unwrap();
        std::fs::write(
            selected.join(".claude.json"),
            serde_json::to_vec(&serde_json::json!({
                "projects": {workspace.to_str().unwrap().replace('\\', "/"): {"hasTrustDialogAccepted": true}}
            }))
            .unwrap(),
        )
        .unwrap();
        let preparer = NativeProviderCredentialProfileLaunchPreparer::new(
            root.path().join("dure"),
            Some(root.path().into()),
        );
        assert_eq!(
            preparer.check_unattended_claude_workspace(None, &workspace),
            Err("schedule_claude_project_trust_required")
        );
        assert!(!root.path().join(".claude.json").exists());
        assert_eq!(
            preparer.check_unattended_claude_workspace(Some(&selected), &workspace),
            Ok(())
        );
        std::fs::write(selected.join(".claude.json"), b"broken").unwrap();
        assert_eq!(
            preparer.check_unattended_claude_workspace(Some(&selected), &workspace),
            Err("schedule_claude_trust_unavailable")
        );
    }
    use super::*;
    use dure_app_sqlite::SqliteDomainStore;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    #[cfg(unix)]
    use std::ffi::CString;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn owner_directory_at(path: &Path) {
        dure_private_files::create_private_directory(path).unwrap();
    }

    /// Registers the account and starts on it as an Agent does, with the folders
    /// as another program may have left them.
    #[cfg(windows)]
    #[tokio::test]
    async fn an_account_only_too_open_to_read_starts_and_one_others_may_change_is_named() {
        let open_to = |path: &Path, rights: Option<&str>| {
            let mut icacls = std::process::Command::new("icacls");
            icacls.arg(path);
            match rights {
                Some(rights) => icacls.args(["/grant", &format!("*S-1-1-0:(OI)(CI){rights}")]),
                None => icacls.args(["/remove:g", "*S-1-1-0"]),
            };
            assert!(icacls.output().unwrap().status.success());
        };
        let root = crate::fixture_files::private_root();
        let platform_home = dunce::canonicalize(root.path()).unwrap();
        let dure_home = platform_home.join(".dure");
        let accounts = dure_home.join("accounts");
        let folder = accounts.join("codex-work");
        for path in [&dure_home, &accounts, &folder] {
            owner_directory_at(path);
        }
        fs::create_dir(platform_home.join(".codex")).unwrap();
        let store = Arc::new(
            SqliteDomainStore::open(dure_home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::with_platform_home(
            dure_home.clone(),
            Some(platform_home.clone()),
            store,
        );
        let codex = ProviderIdV1::new("codex").unwrap();
        open_to(&folder, Some("RX"));
        let profile = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "codex".into(),
                reference_id: "acc-work".into(),
                profile_directory_name: "codex-work".into(),
            })
            .await
            .unwrap();
        let account = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-work".into(),
            credential_generation: Some(profile.credential_generation),
        };
        let start = || registry.prepare_for_launch_with_detail(&codex, &account);
        for path in [&folder, &accounts] {
            open_to(path, Some("RX"));
            start().await.map_err(|failure| failure.detail).unwrap();
            assert!(dure_private_files::Entry::at(path).unwrap().owner_only());
        }
        // Registering closes the folder. A file moved in from a folder that others
        // may change still counts as changed by them.
        let shared = platform_home.join("shared");
        let by_hand = accounts.join("codex-moved");
        for path in [&shared, &by_hand] {
            fs::create_dir(path).unwrap();
        }
        open_to(&shared, Some("M"));
        fs::write(shared.join("config.toml"), "").unwrap();
        fs::rename(shared.join("config.toml"), by_hand.join("config.toml")).unwrap();
        let moved = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "codex".into(),
                reference_id: "acc-moved".into(),
                profile_directory_name: "codex-moved".into(),
            })
            .await
            .unwrap();
        let moved = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-moved".into(),
            credential_generation: Some(moved.credential_generation),
        };
        for _ in 0..2 {
            let Err(failure) = registry
                .prepare_for_launch_with_detail(&codex, &moved)
                .await
            else {
                panic!("started on settings that others may change");
            };
            let refused = failure.spawn_preparation_error();
            assert!(
                refused.contains(" may change config.toml in codex-moved. "),
                "{refused}"
            );
        }
        let sign_in = folder.join("auth.json");
        fs::write(&sign_in, "{}").unwrap();
        for (path, named) in [
            (&folder, "codex-work in accounts"),
            (&accounts, "accounts in .dure"),
            (&dure_home, "Dure's own folder .dure"),
        ] {
            open_to(path, Some("M"));
            let Err(failure) = start().await else {
                panic!("started although others may change {named}");
            };
            let refused = failure.spawn_preparation_error();
            assert!(
                refused.starts_with("credential_changeable_by_others: ")
                    && refused.contains(&format!(" may change {named}. ")),
                "{refused}"
            );
            open_to(path, None);
            start().await.map_err(|failure| failure.detail).unwrap();
        }
        assert_eq!(fs::read_to_string(&sign_in).unwrap(), "{}");
    }

    fn profile_generation_path(profile_path: &Path) -> PathBuf {
        profile_path.join(marker::PROFILE_GENERATION_FILE_NAME.to_str().unwrap())
    }

    /// Returns once a file under `home` changed now is stamped no earlier than
    /// `unix_ms`, so a marker written or renewed next is too. It asks the file
    /// system, whose stamps can lag the wall clock.
    async fn wait_for_file_times_to_reach(home: &Path, unix_ms: u64) {
        let probe = home.join("file-time-probe");
        loop {
            let file = fs::File::create(&probe).unwrap();
            file.set_modified(std::time::SystemTime::now()).unwrap();
            let stamped = dure_private_files::Entry::of(&file)
                .unwrap()
                .changed_unix_ms();
            if u64::try_from(stamped).unwrap() >= unix_ms {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    }

    fn git_in(repository: &Path, arguments: &[&str]) {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=QA", "-c", "user.email=qa@example.test"])
            .args(["-c", "commit.gpgsign=false"])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(arguments)
            .current_dir(repository)
            .status();
        assert!(status.unwrap().success(), "git {arguments:?}");
    }

    /// A repository in `home` with a worktree inside it and one beside it.
    fn repository_with_worktrees(home: &Path) -> [PathBuf; 3] {
        let repository = home.join("project");
        std::fs::create_dir_all(repository.join("packages/app")).unwrap();
        git_in(&repository, &["init", "--quiet"]);
        git_in(
            &repository,
            &["commit", "--quiet", "--allow-empty", "-m", "start"],
        );
        for (branch, path) in [("inner", ".worktrees/inner"), ("beside", "../beside")] {
            git_in(
                &repository,
                &["worktree", "add", "--quiet", "-b", branch, path],
            );
        }
        let inner = repository.join(".worktrees").join("inner");
        [repository, inner, home.join("beside")]
    }

    async fn registry_at_home(home: &Path) -> ProviderCredentialProfileRegistry<SqliteDomainStore> {
        let store = SqliteDomainStore::open(home.join("application-state.sqlite3"));
        ProviderCredentialProfileRegistry::with_platform_home(
            home.join("dure"),
            Some(home.into()),
            Arc::new(store.await.unwrap()),
        )
    }

    /// agy's record for the person's own account names `folder` alone.
    fn agy_trusts(home: &Path, folder: &Path) {
        let settings = home.join(".gemini/antigravity-cli/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        let document = serde_json::json!({ "trustedWorkspaces": [folder] });
        std::fs::write(settings, document.to_string()).unwrap();
    }

    /// agy's own record decides, by the repository Git names: trust in a
    /// folder of the repository, or in another of its worktrees, is not trust
    /// in the repository.
    #[tokio::test]
    async fn a_new_worktree_takes_on_the_trust_agy_has_in_its_repository() {
        let root = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(root.path()).unwrap();
        let [repository, inner, beside] = repository_with_worktrees(&home);
        let registry = registry_at_home(&home).await;
        let settings = home.join(".gemini/antigravity-cli/settings.json");
        let trust = |folder: &Path| agy_trusts(&home, folder);
        let default = AgentExecutionProfileV1::ProviderDefault;
        let antigravity = ProviderIdV1::new("antigravity").unwrap();
        let carry = |worktree| registry.carry_repository_trust(&antigravity, &default, worktree);

        for other in [&home, &repository.join("packages/app"), &beside] {
            trust(other);
            assert_eq!(carry(&inner).await, Ok(false), "{}", other.display());
        }
        trust(&repository);
        let read = |worktree| registry.workspace_trusted(&antigravity, &default, worktree);
        for worktree in [&inner, &beside] {
            assert_eq!(read(worktree).await, Ok(false));
            assert_eq!(carry(worktree).await, Ok(true));
            assert_eq!(read(worktree).await, Ok(true));
        }
        // Removed by something other than Dure.
        git_in(&repository, &["worktree", "remove", "../beside"]);
        registry.prune_worktree_trust().await;
        let listed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(
            listed["trustedWorkspaces"],
            serde_json::json!([repository, inner])
        );
        // Claude and Codex look a worktree's repository up themselves.
        for provider in ["claude", "codex"] {
            let provider = ProviderIdV1::new(provider).unwrap();
            let carried = registry.carry_repository_trust(&provider, &default, &inner);
            assert_eq!(carried.await, Ok(false));
        }
    }

    /// Another account of the person's has its own record.
    #[tokio::test]
    #[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
    async fn a_new_worktree_takes_on_the_repositorys_trust_in_another_account_too() {
        let root = tempfile::tempdir().unwrap();
        let home = dunce::canonicalize(root.path()).unwrap();
        let [repository, inner, _] = repository_with_worktrees(&home);
        let registry = registry_at_home(&home).await;
        agy_trusts(&home, &repository);
        let antigravity = ProviderIdV1::new("antigravity").unwrap();
        let folder = home.join("dure/accounts/antigravity-work");
        owner_directory_at(&home.join("dure"));
        owner_directory_at(&home.join("dure/accounts"));
        owner_directory_at(&folder);
        let work = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "antigravity".into(),
                reference_id: "acc-agy".into(),
                profile_directory_name: "antigravity-work".into(),
            })
            .await
            .unwrap();
        let work = AgentExecutionProfileV1::CredentialReference {
            reference_id: work.reference_id,
            credential_generation: Some(work.credential_generation),
        };
        let settings = folder.join(".gemini/antigravity-cli/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, "{}").unwrap();
        let read = |folder| registry.workspace_trusted(&antigravity, &work, folder);
        assert_eq!(read(&inner).await, Ok(false));
        let carried = registry.carry_repository_trust(&antigravity, &work, &inner);
        assert_eq!(carried.await, Ok(true), "with the repository's trust");
        assert_eq!(read(&inner).await, Ok(true));
        assert_eq!(read(&repository).await, Ok(true));
        let carried = registry.carry_account_trust(&antigravity, &work, &home);
        assert_eq!(carried.await, Ok(false));
    }

    #[tokio::test]
    async fn provider_default_launch_does_not_require_an_ambient_platform_home() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(
            SqliteDomainStore::open(temporary.path().join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::with_platform_home(
            temporary.path().to_path_buf(),
            None,
            store,
        );

        for (provider, removals) in [
            ("codex", ["CODEX_HOME", "CODEX_SQLITE_HOME"]),
            ("claude", ["ANTHROPIC_CONFIG_DIR", "CLAUDE_CONFIG_DIR"]),
        ] {
            let prepared = registry
                .prepare_for_launch(
                    &ProviderIdV1::new(provider).unwrap(),
                    &AgentExecutionProfileV1::ProviderDefault,
                )
                .await
                .unwrap();

            assert!(prepared.resolved().is_none());
            assert_eq!(
                prepared.environment().removals(),
                &removals.into_iter().map(String::from).collect()
            );
        }
    }

    #[tokio::test]
    #[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
    async fn claude_provider_default_launch_converges_shared_state_without_moving_identity() {
        let temporary = tempfile::tempdir().unwrap();
        let platform_home = temporary.path();
        let dure_home = platform_home.join(".dure");
        owner_directory_at(&dure_home);
        owner_directory_at(&dure_home.join("accounts"));
        let profile = dure_home.join("accounts/claude-work");
        owner_directory_at(&profile);
        let store = Arc::new(
            SqliteDomainStore::open(dure_home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        for (path, identity, server) in [
            (
                platform_home.join(".claude.json"),
                "default-account",
                "default-server",
            ),
            (
                profile.join(".claude.json"),
                "profile-account",
                "profile-server",
            ),
        ] {
            fs::write(
                path,
                serde_json::to_vec_pretty(&serde_json::json!({
                    "oauthAccount": { "accountUuid": identity },
                    "mcpServers": { (server): { "command": "/usr/bin/true" } }
                }))
                .unwrap(),
            )
            .unwrap();
        }
        let registry = ProviderCredentialProfileRegistry::with_platform_home(
            dure_home,
            Some(platform_home.to_path_buf()),
            store,
        );

        registry
            .prepare_for_launch(
                &ProviderIdV1::new("claude").unwrap(),
                &AgentExecutionProfileV1::ProviderDefault,
            )
            .await
            .unwrap();

        for (path, identity) in [
            (platform_home.join(".claude.json"), "default-account"),
            (profile.join(".claude.json"), "profile-account"),
        ] {
            let document: serde_json::Value =
                serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(document["oauthAccount"]["accountUuid"], identity);
            assert!(document["mcpServers"]["default-server"].is_object());
            assert!(document["mcpServers"]["profile-server"].is_object());
        }
    }

    #[tokio::test]
    async fn registration_survives_store_reopen_and_resolution_redacts_the_path() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        owner_directory_at(&home.join("accounts/claude-work"));
        let database = home.join("application-state.sqlite3");
        let store = Arc::new(SqliteDomainStore::open(&database).await.unwrap());
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store.clone());
        let profile = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-profile-a".into(),
                profile_directory_name: "claude-work".into(),
            })
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(profile_generation_path(&home.join("accounts/claude-work")))
                .unwrap(),
            format!("{}\n", profile.credential_generation)
        );
        store.close().await;

        let reopened = Arc::new(SqliteDomainStore::open(&database).await.unwrap());
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), reopened);
        let resolved = registry
            .resolve(
                &ProviderIdV1::new("claude").unwrap(),
                &AgentExecutionProfileV1::CredentialReference {
                    reference_id: profile.reference_id.clone(),
                    credential_generation: Some(profile.credential_generation.clone()),
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            resolved.directory(),
            dunce::canonicalize(home.join("accounts/claude-work")).unwrap()
        );
        assert!(!format!("{resolved:?}").contains("claude-work"));
        let environment = native_provider_state_environment(
            &ProviderIdV1::new("claude").unwrap(),
            Some(&resolved),
        )
        .unwrap();
        assert_eq!(
            environment
                .values()
                .get("CLAUDE_CONFIG_DIR")
                .map(String::as_str),
            resolved.directory().to_str()
        );
        assert!(!format!("{environment:?}").contains("claude-work"));
    }

    /// A refused account names the reference and the failed check, so the
    /// person can fix the setup, while the directory locator stays private.
    #[cfg(unix)]
    #[tokio::test]
    async fn unavailable_account_says_what_was_missing_without_its_directory() {
        let temporary = tempfile::tempdir().unwrap();
        let platform_home = dunce::canonicalize(temporary.path()).unwrap();
        let dure_home = platform_home.join(".dure");
        owner_directory_at(&dure_home);
        owner_directory_at(&dure_home.join("accounts"));
        let profile_path = dure_home.join("accounts/claude-work");
        owner_directory_at(&profile_path);
        let store = Arc::new(
            SqliteDomainStore::open(dure_home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::with_platform_home(
            dure_home.clone(),
            Some(platform_home.clone()),
            store,
        );
        let private_locators = ["claude-work", platform_home.to_str().unwrap()];
        let failure = |reference_id: &'static str, generation: String| {
            let registry = &registry;
            async move {
                let Err(failure) = registry
                    .prepare_for_launch_with_detail(
                        &ProviderIdV1::new("claude").unwrap(),
                        &AgentExecutionProfileV1::CredentialReference {
                            reference_id: reference_id.into(),
                            credential_generation: Some(generation),
                        },
                    )
                    .await
                else {
                    panic!("{reference_id} should be refused");
                };
                assert_eq!(failure.error, ProviderCredentialProfileErrorV1::Unavailable);
                let detail = failure.detail.expect("an unavailable account says why");
                for locator in private_locators {
                    assert!(!detail.contains(locator), "{detail}");
                }
                detail
            }
        };

        let unregistered = failure("acc-missing", "credential-v1-missing".into()).await;
        assert!(
            unregistered.contains("claude account acc-missing is not registered on this backend"),
            "{unregistered}"
        );
        assert!(unregistered.contains("dure recovery get claude"));

        let profile = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-profile-a".into(),
                profile_directory_name: "claude-work".into(),
            })
            .await
            .unwrap();
        let credential = profile_path.join(".credentials.json");
        std::os::unix::fs::symlink(platform_home.join("elsewhere.json"), &credential).unwrap();
        let untrusted = failure("acc-profile-a", profile.credential_generation.clone()).await;
        assert_eq!(
            untrusted,
            "claude account acc-profile-a could not be prepared for launch: \
             credential_file_untrusted: Claude credential must be a real file owned by the \
             current user"
        );

        // The provider ran with the folder as its home: the refusal names
        // what to move, and even the longest list passes the public check.
        fs::remove_file(&credential).unwrap();
        fs::create_dir_all(profile_path.join("projects/own")).unwrap();
        let move_out = "where Dure links the shared ones from the provider's home; leave them \
                        intact; use another account or add a new one";
        assert_eq!(
            failure("acc-profile-a", profile.credential_generation.clone()).await,
            format!(
                "claude account acc-profile-a could not be prepared for launch: \
                 credential_overlay_wrong_type: the account folder has its own projects \
                 {move_out}"
            )
        );
        for name in [
            "agents",
            "commands",
            "file-history",
            "hooks",
            "output-styles",
            "plans",
            "plugins",
            "rules",
            "session-env",
            "sessions",
            "shell-snapshots",
            "skills",
            "tasks",
        ] {
            fs::create_dir_all(profile_path.join(name).join("own")).unwrap();
        }
        fs::write(profile_path.join("history.jsonl"), b"own history").unwrap();
        assert_eq!(
            failure("acc-profile-a", profile.credential_generation.clone()).await,
            format!(
                "claude account acc-profile-a could not be prepared for launch: \
                 credential_overlay_wrong_type: the account folder has its own agents, \
                 commands, file-history, hooks, output-styles, plans, plugins, projects and \
                 7 more {move_out}"
            )
        );

        fs::remove_dir_all(&profile_path).unwrap();
        let missing = failure("acc-profile-a", profile.credential_generation.clone()).await;
        assert!(
            missing.contains("profile directory registered for claude account acc-profile-a"),
            "{missing}"
        );
        assert!(
            missing.contains("dure accounts register claude"),
            "{missing}"
        );

        // The folder is back, as a link to a real folder elsewhere, as when
        // someone keeps it in a synced folder. The refusal names the folder
        // check, without where either folder is, and the clients word it
        // (#2662).
        let elsewhere = platform_home.join("synced-folder");
        owner_directory_at(&elsewhere);
        std::os::unix::fs::symlink(&elsewhere, &profile_path).unwrap();
        let linked = failure("acc-profile-a", profile.credential_generation.clone()).await;
        let untrusted_folder = format!(
            "claude account acc-profile-a could not be prepared for launch: {PRIVATE_FOLDER_REFUSAL}"
        );
        assert_eq!(linked, untrusted_folder);
        assert!(!linked.contains("synced-folder"), "{linked}");
        assert_eq!(
            crate::runtime_login_failures::preparation_check(Some(&linked)),
            Some("credential_directory_untrusted"),
            "{linked}"
        );
        // As a switch, a move or a Resume sends it: the registry's code, and
        // the check beside it.
        let Err(refused) = registry
            .prepare_for_launch_with_detail(
                &ProviderIdV1::new("claude").unwrap(),
                &AgentExecutionProfileV1::CredentialReference {
                    reference_id: "acc-profile-a".into(),
                    credential_generation: Some(profile.credential_generation.clone()),
                },
            )
            .await
        else {
            panic!("a linked folder is refused");
        };
        let refused = crate::BackendDispatchError::from(refused);
        assert_eq!(refused.code, "provider_credential_profile_unavailable");
        assert_eq!(
            refused.details,
            Some(serde_json::json!({ "reasonCheck": "credential_directory_untrusted" }))
        );

        // A real folder that other users can open is refused alike.
        fs::remove_file(&profile_path).unwrap();
        fs::create_dir(&profile_path).unwrap();
        fs::set_permissions(&profile_path, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            failure("acc-profile-a", profile.credential_generation.clone()).await,
            untrusted_folder
        );
    }

    #[test]
    fn preparation_checks_keep_only_path_free_messages() {
        assert_eq!(
            public_preparation_check(
                "credential_overlay_io: secure account root: Permission denied (os error 13)"
            ),
            "credential_overlay_io: secure account root: Permission denied (os error 13)"
        );
        for leaky in [
            "credential_directory_untrusted: profile at /home/someone/.dure is shared",
            "credential_directory_untrusted: profile at ~/.dure is shared",
            "credential_directory_untrusted: line one\nline two",
        ] {
            assert_eq!(
                public_preparation_check(leaky),
                "credential_directory_untrusted"
            );
        }
        assert_eq!(
            public_preparation_check("Some Unexpected: text"),
            "provider_profile_prepare_failed: text"
        );
    }

    #[test]
    fn codex_profile_selects_credentials_without_forking_canonical_sqlite_state() {
        let temporary = tempfile::tempdir().unwrap();
        let resolved = ResolvedProviderCredentialProfileV1::for_test(
            "codex",
            "acc-codex",
            "credential-generation",
            temporary.path().to_path_buf(),
        );
        let environment = native_provider_state_environment(
            &ProviderIdV1::new("codex").unwrap(),
            Some(&resolved),
        )
        .unwrap();
        assert_eq!(
            environment.values().get("CODEX_HOME").map(String::as_str),
            temporary.path().to_str(),
        );
        assert_eq!(
            environment
                .values()
                .get("CODEX_SQLITE_HOME")
                .map(PathBuf::from),
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|home| home.join(".codex")),
        );
    }

    #[test]
    fn provider_default_has_explicit_state_root_authority() {
        let codex =
            native_provider_state_environment(&ProviderIdV1::new("codex").unwrap(), None).unwrap();
        assert_eq!(
            serde_json::to_value(codex).unwrap(),
            serde_json::json!({
                "CODEX_HOME": null,
                "CODEX_SQLITE_HOME": null,
            })
        );

        let claude =
            native_provider_state_environment(&ProviderIdV1::new("claude").unwrap(), None).unwrap();
        assert_eq!(
            serde_json::to_value(claude).unwrap(),
            serde_json::json!({
                "ANTHROPIC_CONFIG_DIR": null,
                "CLAUDE_CONFIG_DIR": null,
            })
        );

        let kimi =
            native_provider_state_environment(&ProviderIdV1::new("kimi").unwrap(), None).unwrap();
        assert_eq!(
            serde_json::to_value(kimi).unwrap(),
            serde_json::json!({ "KIMI_CODE_HOME": null })
        );

        let unknown = native_provider_state_environment(
            &ProviderIdV1::new("provider-without-credential-policy").unwrap(),
            None,
        )
        .unwrap();
        assert!(unknown.is_empty());
    }

    #[test]
    fn selected_profiles_remove_ambient_auth_overrides() {
        let codex_directory = tempfile::tempdir().unwrap();
        let codex = native_provider_state_environment(
            &ProviderIdV1::new("codex").unwrap(),
            Some(&ResolvedProviderCredentialProfileV1::for_test(
                "codex",
                "acc-codex",
                "credential-codex",
                codex_directory.path().to_path_buf(),
            )),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(codex).unwrap(),
            serde_json::json!({
                "CODEX_ACCESS_TOKEN": null,
                "CODEX_API_KEY": null,
                "CODEX_HOME": codex_directory.path(),
                "CODEX_SQLITE_HOME": PathBuf::from(std::env::var_os("HOME").unwrap()).join(".codex"),
                "OPENAI_API_KEY": null,
                "OPENAI_FEDERATION_RULE_ID": null,
                "OPENAI_IDENTITY_TOKEN_FILE": null,
            })
        );

        let claude_directory = tempfile::tempdir().unwrap();
        let claude = native_provider_state_environment(
            &ProviderIdV1::new("claude").unwrap(),
            Some(&ResolvedProviderCredentialProfileV1::for_test(
                "claude",
                "acc-claude",
                "credential-claude",
                claude_directory.path().to_path_buf(),
            )),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(claude).unwrap(),
            serde_json::json!({
                "ANTHROPIC_CONFIG_DIR": claude_directory.path(),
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
                "CLAUDE_CONFIG_DIR": claude_directory.path(),
            })
        );

        let kimi_directory = tempfile::tempdir().unwrap();
        let kimi = native_provider_state_environment(
            &ProviderIdV1::new("kimi").unwrap(),
            Some(&ResolvedProviderCredentialProfileV1::for_test(
                "kimi",
                "acc-kimi",
                "credential-kimi",
                kimi_directory.path().to_path_buf(),
            )),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(kimi).unwrap(),
            serde_json::json!({
                "KIMI_CODE_CUSTOM_HEADERS": null,
                "KIMI_CODE_HOME": kimi_directory.path(),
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

    #[tokio::test]
    #[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
    async fn legacy_registration_survives_device_number_drift_without_advancing_generation() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        let profile_path = home.join("accounts/claude-work");
        owner_directory_at(&profile_path);
        let database = home.join("application-state.sqlite3");
        let store = Arc::new(SqliteDomainStore::open(&database).await.unwrap());
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store.clone());
        let profile = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-profile-a".into(),
                profile_directory_name: "claude-work".into(),
            })
            .await
            .unwrap();
        fs::remove_file(profile_generation_path(&profile_path)).unwrap();
        store.close().await;

        let current_device = dure_private_files::Entry::at(&profile_path)
            .unwrap()
            .id()
            .volume;
        let mut connection = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&database)
                .create_if_missing(false),
        )
        .await
        .unwrap();
        sqlx::query(
            "UPDATE provider_credential_profiles SET profile_device = ?1 WHERE provider_id = 'claude' AND reference_id = 'acc-profile-a'",
        )
        .bind(current_device.wrapping_add(1).to_string())
        .execute(&mut connection)
        .await
        .unwrap();
        connection.close().await.unwrap();

        let reopened = Arc::new(SqliteDomainStore::open(&database).await.unwrap());
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), reopened);
        let selected = AgentExecutionProfileV1::CredentialReference {
            reference_id: profile.reference_id.clone(),
            credential_generation: Some(profile.credential_generation.clone()),
        };
        let provider = ProviderIdV1::new("claude").unwrap();
        registry
            .check_launch_links(&provider, &selected)
            .await
            .unwrap();
        assert!(!profile_generation_path(&profile_path).exists());
        assert!(
            registry
                .observe_profile_login(&provider, &selected, 1)
                .await
                .is_some()
        );
        assert!(!profile_generation_path(&profile_path).exists());
        let resolved = registry
            .resolve(&provider, &selected)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            resolved.profile().credential_generation,
            profile.credential_generation
        );
        assert_eq!(
            fs::read_to_string(profile_generation_path(&profile_path)).unwrap(),
            format!("{}\n", profile.credential_generation)
        );
    }

    #[tokio::test]
    async fn generation_marker_survives_persisted_filesystem_identity_drift() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        let profile_path = home.join("accounts/claude-work");
        owner_directory_at(&profile_path);
        let database = home.join("application-state.sqlite3");
        let store = Arc::new(SqliteDomainStore::open(&database).await.unwrap());
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store.clone());
        let profile = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-profile-a".into(),
                profile_directory_name: "claude-work".into(),
            })
            .await
            .unwrap();
        store.close().await;

        let id = dure_private_files::Entry::at(&profile_path).unwrap().id();
        let mut connection = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&database)
                .create_if_missing(false),
        )
        .await
        .unwrap();
        sqlx::query(
            "UPDATE provider_credential_profiles SET profile_device = ?1, profile_inode = ?2 WHERE provider_id = 'claude' AND reference_id = 'acc-profile-a'",
        )
        .bind(id.volume.wrapping_add(1).to_string())
        .bind(id.file.wrapping_add(1).to_string())
        .execute(&mut connection)
        .await
        .unwrap();
        connection.close().await.unwrap();

        let reopened = Arc::new(SqliteDomainStore::open(&database).await.unwrap());
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), reopened);
        let resolved = registry
            .resolve(
                &ProviderIdV1::new("claude").unwrap(),
                &AgentExecutionProfileV1::CredentialReference {
                    reference_id: profile.reference_id.clone(),
                    credential_generation: Some(profile.credential_generation.clone()),
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            resolved.profile().credential_generation,
            profile.credential_generation
        );
    }

    #[tokio::test]
    async fn replacement_is_stale_until_registration_advances_the_generation() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        let profile_path = home.join("accounts/claude-work");
        owner_directory_at(&profile_path);
        let store = Arc::new(
            SqliteDomainStore::open(home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store);
        let first = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-profile-a".into(),
                profile_directory_name: "claude-work".into(),
            })
            .await
            .unwrap();
        fs::rename(
            &profile_path,
            home.join("accounts/claude-retired-generation"),
        )
        .unwrap();
        owner_directory_at(&profile_path);
        let stale = AgentExecutionProfileV1::CredentialReference {
            reference_id: first.reference_id.clone(),
            credential_generation: Some(first.credential_generation.clone()),
        };
        assert_eq!(
            registry
                .resolve(&ProviderIdV1::new("claude").unwrap(), &stale)
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::StaleGeneration
        );
        assert!(!profile_generation_path(&profile_path).exists());
        let replacement = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-profile-a".into(),
                profile_directory_name: "claude-work".into(),
            })
            .await
            .unwrap();
        assert_ne!(
            replacement.credential_generation,
            first.credential_generation
        );
        assert_eq!(
            fs::read_to_string(profile_generation_path(&profile_path)).unwrap(),
            format!("{}\n", replacement.credential_generation)
        );
    }

    /// A stored account ID alone says which account an Agent was started on,
    /// not which login was behind it. The one registered now counts as the
    /// Agent's when it was in the folder before the Agent's Host existed.
    #[tokio::test]
    async fn a_login_is_the_agents_only_when_it_is_older_than_its_host() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        let profile_path = home.join("accounts/claude-work");
        owner_directory_at(&profile_path);
        let store = Arc::new(
            SqliteDomainStore::open(home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store);
        let claude = ProviderIdV1::new("claude").unwrap();
        let register = async || {
            registry
                .register(RegisterProviderCredentialProfileBodyV1 {
                    schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                    provider_id: "claude".into(),
                    reference_id: "acc-profile-a".into(),
                    profile_directory_name: "claude-work".into(),
                })
                .await
                .unwrap()
                .credential_generation
        };
        let login = |reference: &str, generation: Option<&str>| {
            AgentExecutionProfileV1::CredentialReference {
                reference_id: reference.into(),
                credential_generation: generation.map(str::to_owned),
            }
        };
        let id_alone = login("acc-profile-a", None);
        let changed_at_ms = || {
            let entry =
                dure_private_files::Entry::at(&profile_generation_path(&profile_path)).unwrap();
            u64::try_from(entry.changed_unix_ms()).unwrap()
        };

        let first = register().await;
        let first_changed = changed_at_ms();
        let started = first_changed + FILE_TIMESTAMP_CLOCK_TICK_MARGIN_MS + 1;
        let at_start = async |stored: &AgentExecutionProfileV1, host: Option<u64>| {
            registry.login_at_start(&claude, stored, host).await
        };
        assert_eq!(
            at_start(&id_alone, Some(started)).await,
            login("acc-profile-a", Some(&first))
        );
        for (host, why) in [
            (
                Some(first_changed),
                "registered in the Host's own millisecond",
            ),
            (
                Some(first_changed + 1),
                "registered within one clock tick of the Host start",
            ),
            (
                Some(first_changed + FILE_TIMESTAMP_CLOCK_TICK_MARGIN_MS),
                "registered exactly one clock tick before the Host start",
            ),
            (Some(started - 60_000), "registered after the Host started"),
            (None, "a Host that does not say when it started"),
        ] {
            assert_eq!(at_start(&id_alone, host).await, id_alone, "{why}");
        }
        // Nothing to look up, whatever the times say.
        for stored in [
            AgentExecutionProfileV1::ProviderDefault,
            login("acc-profile-a", Some("an-earlier-generation")),
            login("acc-not-registered", None),
        ] {
            assert_eq!(at_start(&stored, Some(started)).await, stored);
        }

        // Another login in the folder: not the one the Agent was started on.
        fs::rename(&profile_path, home.join("accounts/claude-retired")).unwrap();
        owner_directory_at(&profile_path);
        assert_eq!(at_start(&id_alone, Some(started)).await, id_alone);
        wait_for_file_times_to_reach(home, started).await;
        let second = register().await;
        assert_ne!(second, first);
        assert_eq!(
            at_start(&id_alone, Some(started)).await,
            id_alone,
            "the folder was replaced while the Agent ran"
        );
        let restarted = changed_at_ms() + FILE_TIMESTAMP_CLOCK_TICK_MARGIN_MS + 1;
        assert_eq!(
            at_start(&id_alone, Some(restarted)).await,
            login("acc-profile-a", Some(&second)),
            "an Agent started since runs on the new login"
        );

        // The old folder, put back while that Agent runs, keeps its marker's
        // times; registering it again gives the ID the old generation anew.
        fs::rename(&profile_path, home.join("accounts/claude-second")).unwrap();
        fs::rename(home.join("accounts/claude-retired"), &profile_path).unwrap();
        wait_for_file_times_to_reach(home, restarted).await;
        assert_eq!(register().await, first);
        assert_eq!(
            at_start(&id_alone, Some(restarted)).await,
            id_alone,
            "the old login came back after the Agent started"
        );
        // Registering an ID again that keeps its generation changes nothing.
        let again = changed_at_ms() + FILE_TIMESTAMP_CLOCK_TICK_MARGIN_MS + 1;
        assert_eq!(register().await, first);
        assert_eq!(
            at_start(&id_alone, Some(again)).await,
            login("acc-profile-a", Some(&first))
        );
    }

    /// On a coarse-tick file system (up to 10 ms tick), a login renewed right
    /// after a Host starts can receive a ctime rounded down to the start of the
    /// Host's own tick, earlier than `host_created_unix_ms`. That rounded stamp
    /// must be treated as ambiguous rather than claimed as the Agent's own
    /// (#2044).
    #[test]
    fn login_renewed_within_one_coarse_clock_tick_after_host_start_is_not_claimed() {
        let round_down_to_tick = |wall_ms: u64, tick_ms: u64| (wall_ms / tick_ms) * tick_ms;

        for tick_ms in [1_u64, 4, 10] {
            let tick_start = 1_700_000_000_000_u64;
            for offset in 0..tick_ms {
                let host_created_unix_ms = tick_start + offset;
                let renewed_wall_ms = host_created_unix_ms + 1;
                let rounded_ctime_ms = round_down_to_tick(renewed_wall_ms, tick_ms) as i64;
                assert!(
                    !generation_predates_host(rounded_ctime_ms, host_created_unix_ms),
                    "tick={tick_ms} offset={offset} ctime={rounded_ctime_ms} host={host_created_unix_ms} must stay ambiguous"
                );
            }
            // A login stamped before the full clock-tick margin still claims.
            let old_ctime_ms = (tick_start - FILE_TIMESTAMP_CLOCK_TICK_MARGIN_MS - 1) as i64;
            assert!(generation_predates_host(old_ctime_ms, tick_start));
        }
        // Negative or same-timestamp stamps never claim.
        assert!(!generation_predates_host(-1, 100));
        assert!(!generation_predates_host(i64::MAX, i64::MAX as u64));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mismatched_or_symlinked_generation_marker_is_stale() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        let profile_path = home.join("accounts/claude-work");
        owner_directory_at(&profile_path);
        let store = Arc::new(
            SqliteDomainStore::open(home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store.clone());
        let profile = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-profile-a".into(),
                profile_directory_name: "claude-work".into(),
            })
            .await
            .unwrap();
        let execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: profile.reference_id.clone(),
            credential_generation: Some(profile.credential_generation.clone()),
        };
        fs::write(
            profile_generation_path(&profile_path),
            format!("credential-v2-{}\n", "a".repeat(64)),
        )
        .unwrap();
        assert_eq!(
            registry
                .resolve(&ProviderIdV1::new("claude").unwrap(), &execution_profile)
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::StaleGeneration
        );
        let stored = store
            .provider_credential_profile(&ProviderIdV1::new("claude").unwrap(), "acc-profile-a")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.profile.credential_generation,
            profile.credential_generation
        );

        fs::remove_file(profile_generation_path(&profile_path)).unwrap();
        let external = home.join("external-generation");
        fs::write(&external, format!("{}\n", profile.credential_generation)).unwrap();
        std::os::unix::fs::symlink(&external, profile_generation_path(&profile_path)).unwrap();
        assert_eq!(
            registry
                .resolve(&ProviderIdV1::new("claude").unwrap(), &execution_profile)
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::StaleGeneration
        );

        fs::remove_file(profile_generation_path(&profile_path)).unwrap();
        let fifo_path = profile_generation_path(&profile_path);
        let fifo_path = CString::new(fifo_path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) }, 0);
        assert_eq!(
            registry
                .resolve(&ProviderIdV1::new("claude").unwrap(), &execution_profile)
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::StaleGeneration
        );
    }

    /// Answers the provider's sign-in question from the launch's
    /// CLAUDE_CONFIG_DIR and records each question, reports `stored` as every
    /// login's stored credential, and reads usage natively.
    struct AnsweringSignIn {
        native: NativeProviderCredentialProfileLaunchPreparer,
        stored: Option<bool>,
        signed_in: BTreeMap<&'static str, bool>,
        asked: std::sync::Mutex<Vec<String>>,
    }

    impl ProviderCredentialProfileLaunchPreparer for AnsweringSignIn {
        fn prepare(
            &self,
            provider_id: &ProviderIdV1,
            directory: &Path,
        ) -> Result<
            dure_provider_profile::PreparedProviderProfileLaunch,
            ProviderCredentialLaunchFailureV1,
        > {
            self.native.prepare(provider_id, directory)
        }

        fn observe_login(
            &self,
            provider_id: &ProviderIdV1,
            directory: Option<&Path>,
            reference_ids: &[String],
            observed_at_ms: i64,
        ) -> ProviderLoginObservationV1 {
            self.native
                .observe_login(provider_id, directory, reference_ids, observed_at_ms)
        }

        fn login_signed_in<'a>(
            &'a self,
            _: &'a ProviderIdV1,
            environment: &'a ProviderStateEnvironment,
            _: i64,
        ) -> Pin<Box<dyn Future<Output = Option<bool>> + Send + 'a>> {
            let root = environment
                .values()
                .get("CLAUDE_CONFIG_DIR")
                .or_else(|| environment.values().get("CODEX_HOME"))
                .cloned()
                .unwrap_or_default();
            self.asked.lock().unwrap().push(root.clone());
            let name = Path::new(&root).file_name().and_then(|name| name.to_str());
            let answer = name.and_then(|name| self.signed_in.get(name).copied());
            Box::pin(async move { answer })
        }

        fn stored_login<'a>(
            &'a self,
            _: &'a ProviderIdV1,
            _: &'a ProviderStateEnvironment,
        ) -> Pin<Box<dyn Future<Output = StoredLoginV1> + Send + 'a>> {
            Box::pin(async move {
                StoredLoginV1 {
                    present: self.stored,
                    ..StoredLoginV1::default()
                }
            })
        }
    }

    /// Recovery sets a target aside on the provider's own "not logged in"
    /// alone; the listing also weighs the stored credential. Both are pinned
    /// for every pair of the two.
    #[tokio::test]
    #[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
    async fn recovery_and_the_listing_read_sign_in_by_their_own_rules() {
        const NOW_MS: i64 = 2_000_000_000_000;
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join(".claude"));
        owner_directory_at(&home.join("accounts"));
        owner_directory_at(&home.join("accounts/claude-pair"));
        let store = Arc::new(
            SqliteDomainStore::open(home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let provider = ProviderIdV1::new("claude").unwrap();
        let registered = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store.clone())
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "acc-pair".into(),
                profile_directory_name: "claude-pair".into(),
            })
            .await
            .unwrap();
        let execution = AgentExecutionProfileV1::CredentialReference {
            reference_id: registered.reference_id.clone(),
            credential_generation: Some(registered.credential_generation.clone()),
        };
        for (stored, status, listed) in [
            (Some(false), None, Some(false)),
            (Some(false), Some(false), Some(false)),
            (Some(false), Some(true), Some(false)),
            (Some(true), None, Some(true)),
            (Some(true), Some(false), Some(false)),
            (Some(true), Some(true), Some(true)),
            (None, None, None),
            (None, Some(false), None),
            (None, Some(true), Some(true)),
        ] {
            let case = format!("stored {stored:?}, provider {status:?}");
            let preparer = Arc::new(AnsweringSignIn {
                native: NativeProviderCredentialProfileLaunchPreparer::new(
                    home.to_path_buf(),
                    Some(home.to_path_buf()),
                ),
                stored,
                signed_in: status
                    .map(|status| BTreeMap::from([("claude-pair", status)]))
                    .unwrap_or_default(),
                asked: Default::default(),
            });
            let registry = ProviderCredentialProfileRegistry::with_launch_preparer(
                home.to_path_buf(),
                store.clone(),
                preparer.clone(),
            );
            assert_eq!(
                registry
                    .login_signed_out(&provider, &execution, NOW_MS)
                    .await,
                status == Some(false),
                "recovery, {case}"
            );
            let logins = registry
                .observe_registered_logins(
                    &provider,
                    std::slice::from_ref(&registered),
                    Some(&[]),
                    NOW_MS,
                )
                .await;
            assert_eq!(logins.len(), 1, "{case}");
            assert_eq!(logins[0].signed_in, listed, "listing, {case}");
            assert_eq!(
                logins[0].confirmed,
                stored != Some(false) && status == Some(true),
                "launch, {case}"
            );
            // The listing needs no question for a confirmed-missing
            // credential; recovery always asks.
            assert_eq!(
                preparer.asked.lock().unwrap().len(),
                if stored == Some(false) { 1 } else { 2 },
                "{case}"
            );
            // Listed again, only what the provider confirmed stands.
            registry
                .observe_registered_logins(
                    &provider,
                    std::slice::from_ref(&registered),
                    Some(&[]),
                    NOW_MS,
                )
                .await;
            assert_eq!(
                preparer.asked.lock().unwrap().len(),
                match (stored, status) {
                    (Some(false), _) => 1,
                    (_, Some(true)) => 2,
                    _ => 3,
                },
                "listed again, {case}"
            );
            // A caller about to launch gets an answer of its own.
            preparer.asked.lock().unwrap().clear();
            registry
                .observe_registered_logins(
                    &provider,
                    std::slice::from_ref(&registered),
                    None,
                    NOW_MS,
                )
                .await;
            assert_eq!(
                preparer.asked.lock().unwrap().len(),
                usize::from(stored != Some(false)),
                "launching, {case}"
            );
        }
    }

    #[tokio::test]
    #[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
    async fn each_registered_login_is_observed_once_by_the_rules_recovery_uses() {
        const NOW_S: i64 = 2_000_000_000;
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        for directory in ["claude-work", "claude-out", "claude-gone", "codex-out"] {
            owner_directory_at(&home.join("accounts").join(directory));
        }
        let store = Arc::new(
            SqliteDomainStore::open(home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let preparer = Arc::new(AnsweringSignIn {
            native: NativeProviderCredentialProfileLaunchPreparer::new(
                home.to_path_buf(),
                Some(home.to_path_buf()),
            ),
            // Every login has a credential stored, so the provider decides.
            stored: Some(true),
            signed_in: BTreeMap::from([("claude-work", true), ("claude-out", false)]),
            asked: Default::default(),
        });
        let registry = ProviderCredentialProfileRegistry::with_launch_preparer(
            home.to_path_buf(),
            store,
            preparer.clone(),
        );
        let mut registered = Vec::new();
        for (provider, reference, directory) in [
            ("claude", "acc-work-a", "claude-work"),
            ("claude", "acc-out", "claude-out"),
            ("claude", "acc-work-b", "claude-work"),
            ("claude", "acc-gone", "claude-gone"),
            ("codex", "acc-codex-out", "codex-out"),
        ] {
            registered.push(
                registry
                    .register(RegisterProviderCredentialProfileBodyV1 {
                        schema_version: 1,
                        provider_id: provider.into(),
                        reference_id: reference.into(),
                        profile_directory_name: directory.into(),
                    })
                    .await
                    .unwrap(),
            );
        }
        // A login whose directory went away is not observed.
        fs::rename(
            home.join("accounts/claude-gone"),
            home.join("accounts/retired"),
        )
        .unwrap();
        fs::write(
            home.join("claude-usage-snapshots.json"),
            serde_json::to_vec(&serde_json::json!({"schemaVersion": 1, "snapshots": [
                {"credentialId": "acc-work-b", "capturedAt": NOW_S - 60, "attemptedAt": NOW_S - 60,
                    "error": null, "windows": [{"id": "w", "kind": "weekly", "model": null,
                    "usedPercent": 40.0, "resetsAt": NOW_S + 600}]},
            ]}))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            home.join("codex-usage-snapshots.json"),
            serde_json::to_vec(&serde_json::json!({"schemaVersion": 1, "snapshots": [
                {"credentialId": "acc-codex-out", "capturedAt": null, "attemptedAt": NOW_S - 10,
                    "error": "codex_usage_not_signed_in", "rateLimits": []},
            ]}))
            .unwrap(),
        )
        .unwrap();
        let claude = ProviderIdV1::new("claude").unwrap();
        let claude_profiles = registered
            .iter()
            .filter(|profile| profile.provider_id == claude)
            .cloned()
            .collect::<Vec<_>>();
        let logins = registry
            .observe_registered_logins(&claude, &claude_profiles, Some(&[]), NOW_S * 1000)
            .await;
        let generation = |reference: &str| {
            registered
                .iter()
                .find(|profile| profile.reference_id == reference)
                .unwrap()
                .credential_generation
                .clone()
        };
        // Both account IDs of one directory are one login, read by either ID.
        assert_eq!(
            logins
                .iter()
                .map(|login| (login.credential_generation.clone(), login.signed_in))
                .collect::<Vec<_>>(),
            [
                (generation("acc-work-a"), Some(true)),
                (generation("acc-out"), Some(false)),
            ]
        );
        assert_eq!(
            logins[0].usage.as_ref().and_then(|usage| usage.weekly),
            Some(dure_provider_profile::login_usage::UsageWindowV1 {
                used_percent: 40.0,
                resets_at_ms: Some((NOW_S + 600) * 1000),
                captured_at_ms: (NOW_S - 60) * 1000,
            })
        );
        // Nothing recorded about a login's use is no usage.
        assert_eq!(logins[1].usage, None);
        // The provider is asked once per login, with its own launch
        // directory; the logins are observed concurrently.
        let canonical = |directory: &str| {
            dunce::canonicalize(home.join("accounts").join(directory))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        let mut asked = preparer.asked.lock().unwrap().clone();
        asked.sort();
        let mut expected = [canonical("claude-out"), canonical("claude-work")];
        expected.sort();
        assert_eq!(asked, expected);
        // Listed again at once, only the login found signed out is asked
        // about. Recovery asks about either.
        registry
            .observe_registered_logins(&claude, &claude_profiles, Some(&[]), NOW_S * 1000)
            .await;
        assert_eq!(
            preparer.asked.lock().unwrap()[2..],
            [canonical("claude-out")]
        );
        let signed_in = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-work-a".into(),
            credential_generation: Some(generation("acc-work-a")),
        };
        assert!(
            !registry
                .login_signed_out(&claude, &signed_in, NOW_S * 1000)
                .await
        );
        assert_eq!(
            preparer.asked.lock().unwrap()[3..],
            [canonical("claude-work")]
        );
        // A check that found the login signed out needs no question.
        let codex = ProviderIdV1::new("codex").unwrap();
        let codex_logins = registry
            .observe_registered_logins(&codex, &registered[4..], Some(&[]), NOW_S * 1000)
            .await;
        assert_eq!(codex_logins.len(), 1);
        assert_eq!(codex_logins[0].signed_in, Some(false));
        assert_eq!(
            codex_logins[0]
                .usage
                .as_ref()
                .and_then(|usage| usage.last_check.as_ref())
                .and_then(|check| check.error.as_deref()),
            Some("codex_usage_not_signed_in")
        );
        assert_eq!(preparer.asked.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn claude_code_is_asked_with_the_environment_a_launch_on_the_profile_gets() {
        let temporary = tempfile::tempdir().unwrap();
        let claude = temporary.path().join("claude");
        // Logged in only for claude-in, and only once the ambient selectors
        // were removed and both state roots name the profile.
        crate::fixture_executable::write_fixture_executable(
            &claude,
            [
                "#!/bin/sh",
                r#"[ "$*" = "auth status --json" ] || exit 9"#,
                r#"if [ -n "$CLAUDE_CODE_OAUTH_TOKEN" ] || [ "$ANTHROPIC_CONFIG_DIR" != "$CLAUDE_CONFIG_DIR" ]; then"#,
                r#"  echo '{"loggedIn":true}'; exit 0"#,
                "fi",
                r#"case "$CLAUDE_CONFIG_DIR" in *claude-in) echo '{"loggedIn":true}'; exit 0;; esac"#,
                r#"case "$CLAUDE_CONFIG_DIR" in *claude-broken) exit 2;; esac"#,
                r#"echo '{"loggedIn":false,"authMethod":"none"}'"#,
                "exit 1",
                "",
            ]
            .join("\n"),
        );
        let ambient = || {
            [
                ("PATH", "/usr/bin:/bin"),
                ("CLAUDE_CODE_OAUTH_TOKEN", "ambient-token"),
                ("CLAUDE_CONFIG_DIR", "/elsewhere"),
            ]
            .map(|(name, value)| {
                (
                    std::ffi::OsString::from(name),
                    std::ffi::OsString::from(value),
                )
            })
            .to_vec()
        };
        let ask = |directory: &str| {
            let directory = temporary.path().join(directory);
            fs::create_dir_all(&directory).unwrap();
            let environment = native_provider_state_environment(
                &ProviderIdV1::new("claude").unwrap(),
                Some(&ResolvedProviderCredentialProfileV1::for_test(
                    "claude",
                    "acc-claude",
                    "credential-claude",
                    directory,
                )),
            )
            .unwrap();
            let claude = claude.clone();
            async move { ask_claude_auth_status(&claude, ambient(), &environment, 1_000).await }
        };
        assert_eq!(ask("claude-in").await, Some(true));
        // Claude Code exits 1 when it is not logged in.
        assert_eq!(ask("claude-out").await, Some(false));
        // Any other exit is no answer.
        assert_eq!(ask("claude-broken").await, None);
    }

    #[tokio::test]
    async fn the_stored_claude_login_is_where_the_launch_points_claude_code() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        let preparer = NativeProviderCredentialProfileLaunchPreparer::new(
            home.join(".dure"),
            Some(home.into()),
        );
        let launch_on = |root: Option<&Path>| {
            let mut values = BTreeMap::new();
            if let Some(root) = root {
                values.insert(
                    CLAUDE_CONFIG_DIR.to_owned(),
                    root.to_string_lossy().into_owned(),
                );
            }
            ProviderStateEnvironment::from_mutations(values, Default::default()).unwrap()
        };
        let profile = home.join("claude-work");
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join(".credentials.json"), b"{}").unwrap();
        fs::File::options()
            .write(true)
            .open(profile.join(".credentials.json"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000))
            .unwrap();
        assert_eq!(
            preparer
                .stored_claude_login(&launch_on(Some(&profile)))
                .await,
            StoredLoginV1 {
                present: Some(true),
                written_at_ms: Some(1_000_000),
                covers_every_store: !cfg!(target_os = "macos"),
            }
        );
        // Without CLAUDE_CONFIG_DIR, Claude Code uses ~/.claude.
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::write(home.join(".claude/.credentials.json"), b"{}").unwrap();
        assert_eq!(
            preparer.stored_claude_login(&launch_on(None)).await.present,
            Some(true)
        );
        // Outside macOS the credential file is the only store.
        if !cfg!(target_os = "macos") {
            let empty = home.join("claude-empty");
            fs::create_dir_all(&empty).unwrap();
            assert_eq!(
                preparer.stored_claude_login(&launch_on(Some(&empty))).await,
                StoredLoginV1 {
                    present: Some(false),
                    written_at_ms: None,
                    covers_every_store: true,
                }
            );
        }
    }

    /// Each registered account with its folder, as the usage check reads
    /// them: two IDs of one folder each, and `None` for a folder that is gone.
    /// Nothing in the accounts' folders changes.
    #[tokio::test]
    async fn registered_folders_list_every_account_and_only_look() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        for name in ["claude-work", "claude-home"] {
            owner_directory_at(&home.join("accounts").join(name));
        }
        let store = Arc::new(
            SqliteDomainStore::open(&home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store);
        for (reference, folder) in [
            ("acc-work-a", "claude-work"),
            ("acc-work-b", "claude-work"),
            ("acc-home", "claude-home"),
        ] {
            registry
                .register(RegisterProviderCredentialProfileBodyV1 {
                    schema_version: 1,
                    provider_id: "claude".into(),
                    reference_id: reference.into(),
                    profile_directory_name: folder.into(),
                })
                .await
                .unwrap();
        }
        std::fs::remove_dir_all(home.join("accounts/claude-home")).unwrap();
        let contents = || {
            let mut contents = Vec::new();
            let mut folders = vec![home.join("accounts")];
            while let Some(folder) = folders.pop() {
                for entry in std::fs::read_dir(&folder).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        folders.push(path.clone());
                        contents.push((path, None));
                    } else {
                        let bytes = std::fs::read(&path).unwrap();
                        contents.push((path, Some(bytes)));
                    }
                }
            }
            contents.sort();
            contents
        };
        let before = contents();
        let mut folders = registry
            .registered_folders(&ProviderIdV1::new("claude").unwrap())
            .await
            .unwrap();
        folders.sort();
        let work = dunce::canonicalize(home.join("accounts/claude-work")).unwrap();
        assert_eq!(
            folders,
            [
                ("acc-home".to_owned(), None),
                ("acc-work-a".to_owned(), Some(work.clone())),
                ("acc-work-b".to_owned(), Some(work)),
            ]
        );
        assert_eq!(contents(), before);
    }

    #[tokio::test]
    async fn client_account_ids_share_one_profile_and_retain_generation_fences() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        let directory = home.join("accounts/codex-shared");
        owner_directory_at(&directory);
        let database = home.join("application-state.sqlite3");
        let store = Arc::new(SqliteDomainStore::open(&database).await.unwrap());
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store.clone());
        let request = |reference: &str| RegisterProviderCredentialProfileBodyV1 {
            schema_version: 1,
            provider_id: "codex".into(),
            reference_id: reference.into(),
            profile_directory_name: "codex-shared".into(),
        };
        let first = registry
            .register(request("acc-first-client"))
            .await
            .unwrap();
        let second = registry
            .register(request("acc-second-client"))
            .await
            .unwrap();
        assert_eq!(first.reference_id, "acc-first-client");
        assert_eq!(second.reference_id, "acc-second-client");
        assert_eq!(first.credential_generation, second.credential_generation);
        let provider = ProviderIdV1::new("codex").unwrap();
        let execution =
            |profile: &ProviderCredentialProfileV1| AgentExecutionProfileV1::CredentialReference {
                reference_id: profile.reference_id.clone(),
                credential_generation: Some(profile.credential_generation.clone()),
            };
        store.close().await;
        let reopened = Arc::new(SqliteDomainStore::open(&database).await.unwrap());
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), reopened);
        for profile in [&first, &second] {
            let resolved = registry
                .resolve(&provider, &execution(profile))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(resolved.profile(), profile);
            assert_eq!(
                resolved.directory(),
                dunce::canonicalize(&directory).unwrap()
            );
        }
        assert_eq!(
            registry
                .registered_launch_reference(&provider, "codex-shared")
                .await
                .unwrap()
                .profile,
            first
        );
        fs::rename(&directory, home.join("accounts/retired")).unwrap();
        owner_directory_at(&directory);
        for profile in [&first, &second] {
            assert_eq!(
                registry
                    .resolve(&provider, &execution(profile))
                    .await
                    .unwrap_err(),
                ProviderCredentialProfileErrorV1::StaleGeneration
            );
        }
        let refreshed = registry
            .register(request("acc-second-client"))
            .await
            .unwrap();
        assert_ne!(refreshed.credential_generation, first.credential_generation);
        let canonical = registry
            .register(request("acc-first-client"))
            .await
            .unwrap();
        assert_eq!(
            canonical.credential_generation,
            refreshed.credential_generation
        );
        for profile in [&first, &second] {
            assert_eq!(
                registry
                    .resolve(&provider, &execution(profile))
                    .await
                    .unwrap_err(),
                ProviderCredentialProfileErrorV1::StaleGeneration
            );
        }
    }

    #[tokio::test]
    async fn directory_named_account_id_is_stable_and_shares_a_folder_a_client_registered() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        owner_directory_at(&home.join("accounts/codex-work"));
        owner_directory_at(&home.join("accounts/codex-app"));
        let store = Arc::new(
            SqliteDomainStore::open(home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store);
        let request = |directory: &str, reference: &str| RegisterProviderCredentialProfileBodyV1 {
            schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
            provider_id: "codex".into(),
            reference_id: reference.into(),
            profile_directory_name: directory.into(),
        };

        let first = registry
            .register(request("codex-work", "codex-work"))
            .await
            .unwrap();
        assert_eq!(first.reference_id, "codex-work");
        assert_eq!(
            registry
                .register(request("codex-work", "codex-work"))
                .await
                .unwrap(),
            first
        );

        // The desktop app can still adopt a directory the CLI registered.
        let adopted = registry
            .register(request("codex-work", "acc-work-client"))
            .await
            .unwrap();
        assert_eq!(adopted.credential_generation, first.credential_generation);

        // The folder-named ID of a folder a client registered first becomes
        // the folder's own ID, as after a forget: the store keeps no record of
        // which ID held the folder before. The client's ID stays an alias of
        // the same folder and generation.
        let client = registry
            .register(request("codex-app", "acc-app-client"))
            .await
            .unwrap();
        let folder_named = registry
            .register(request("codex-app", "codex-app"))
            .await
            .unwrap();
        assert_eq!(folder_named.reference_id, "codex-app");
        assert_eq!(
            folder_named.credential_generation,
            client.credential_generation
        );
        assert_eq!(
            registry
                .register(request("codex-app", "acc-app-client"))
                .await
                .unwrap(),
            client
        );
        // A folder-named ID never takes over another folder.
        assert_eq!(
            registry
                .register(request("codex-work", "codex-app"))
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::Conflict
        );
    }

    #[tokio::test]
    async fn concurrent_registration_converges_on_one_generation() {
        concurrent_registration("acc-profile-a").await;
    }

    #[tokio::test]
    async fn concurrent_client_account_ids_converge_on_one_generation() {
        concurrent_registration("acc-another-client").await;
    }

    async fn concurrent_registration(second_reference: &str) {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        owner_directory_at(&home.join("accounts/claude-work"));
        let store = Arc::new(
            SqliteDomainStore::open(home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store);
        let body = RegisterProviderCredentialProfileBodyV1 {
            schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
            provider_id: "claude".into(),
            reference_id: "acc-profile-a".into(),
            profile_directory_name: "claude-work".into(),
        };
        let second_body = RegisterProviderCredentialProfileBodyV1 {
            reference_id: second_reference.into(),
            ..body.clone()
        };
        let (first, second) = tokio::join!(registry.register(body), registry.register(second_body));
        let first = first.unwrap();
        let second = second.unwrap();
        assert_eq!(second.reference_id, second_reference);
        assert_eq!(first.credential_generation, second.credential_generation);
        assert_eq!(
            fs::read_to_string(profile_generation_path(&home.join("accounts/claude-work")))
                .unwrap(),
            format!("{}\n", first.credential_generation)
        );
    }

    #[tokio::test]
    async fn resolve_observed_native_environment_refuses_empty_env_and_non_exact_matches() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path();
        owner_directory_at(&home.join("accounts"));
        owner_directory_at(&home.join("accounts/claude-a"));
        owner_directory_at(&home.join("accounts/claude-b"));
        let store = Arc::new(
            SqliteDomainStore::open(home.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        let registry = ProviderCredentialProfileRegistry::new(home.to_path_buf(), store);
        let claude = ProviderIdV1::new("claude").unwrap();
        let profile_a = registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-a".into(),
                profile_directory_name: "claude-a".into(),
            })
            .await
            .unwrap();
        registry
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "claude".into(),
                reference_id: "acc-b".into(),
                profile_directory_name: "claude-b".into(),
            })
            .await
            .unwrap();
        let exec_a = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-a".into(),
            credential_generation: Some(profile_a.credential_generation.clone()),
        };
        let resolved_a = registry.resolve(&claude, &exec_a).await.unwrap().unwrap();
        let exact_a_env = native_provider_state_environment(&claude, Some(&resolved_a)).unwrap();
        let default_env = native_provider_state_environment(&claude, None).unwrap();

        let after_registration_ms = Some(
            u64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis(),
            )
            .unwrap()
                + 60_000,
        );
        let unclaimed_a = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-a".into(),
            credential_generation: None,
        };

        // An empty observed environment must never map to ProviderDefault for a
        // credential-scoped provider.
        assert_eq!(
            registry
                .resolve_observed_native_environment(
                    &claude,
                    &ProviderStateEnvironment::default(),
                    None,
                    after_registration_ms,
                )
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::Unavailable
        );

        // Only the proven default launch environment (stripping all state roots)
        // resolves to ProviderDefault.
        assert_eq!(
            registry
                .resolve_observed_native_environment(
                    &claude,
                    &default_env,
                    None,
                    after_registration_ms,
                )
                .await
                .unwrap(),
            AgentExecutionProfileV1::ProviderDefault
        );

        // An exact environment match resolves to the registered profile with its
        // generation only when the Host started after the generation was published.
        assert_eq!(
            registry
                .resolve_observed_native_environment(
                    &claude,
                    &exact_a_env,
                    None,
                    after_registration_ms,
                )
                .await
                .unwrap(),
            exec_a
        );
        // Unknown or older Host creation timestamps must leave the generation
        // unclaimed so rotated logins are never mistaken for the current one.
        assert_eq!(
            registry
                .resolve_observed_native_environment(&claude, &exact_a_env, None, None)
                .await
                .unwrap(),
            unclaimed_a
        );
        assert_eq!(
            registry
                .resolve_observed_native_environment(&claude, &exact_a_env, None, Some(1))
                .await
                .unwrap(),
            unclaimed_a
        );

        // Root-only matches (missing selected-environment removals or missing one
        // of the provider's state roots) are refused.
        let root_only_no_removals = ProviderStateEnvironment::from_mutations(
            exact_a_env.values().clone(),
            std::collections::BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(
            registry
                .resolve_observed_native_environment(
                    &claude,
                    &root_only_no_removals,
                    None,
                    after_registration_ms,
                )
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::Unavailable
        );
        let partial_root = ProviderStateEnvironment::from_mutations(
            BTreeMap::from([(
                "CLAUDE_CONFIG_DIR".into(),
                exact_a_env
                    .values()
                    .get("CLAUDE_CONFIG_DIR")
                    .unwrap()
                    .clone(),
            )]),
            exact_a_env.removals().clone(),
        )
        .unwrap();
        assert_eq!(
            registry
                .resolve_observed_native_environment(
                    &claude,
                    &partial_root,
                    None,
                    after_registration_ms,
                )
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::Unavailable
        );

        // Explicit launch_reference must agree exactly with the observed environment
        // and likewise respects Host creation time for generation provenance.
        assert_eq!(
            registry
                .resolve_observed_native_environment(
                    &claude,
                    &exact_a_env,
                    Some("acc-a"),
                    after_registration_ms,
                )
                .await
                .unwrap(),
            exec_a
        );
        assert_eq!(
            registry
                .resolve_observed_native_environment(&claude, &exact_a_env, Some("acc-a"), Some(1))
                .await
                .unwrap(),
            unclaimed_a
        );
        assert_eq!(
            registry
                .resolve_observed_native_environment(
                    &claude,
                    &exact_a_env,
                    Some("acc-b"),
                    after_registration_ms,
                )
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::Conflict
        );
        assert_eq!(
            registry
                .resolve_observed_native_environment(
                    &claude,
                    &default_env,
                    Some("acc-a"),
                    after_registration_ms,
                )
                .await
                .unwrap_err(),
            ProviderCredentialProfileErrorV1::Conflict
        );

        // Providers with no credential profile policy only accept their empty default.
        let opencode = ProviderIdV1::new("opencode").unwrap();
        assert_eq!(
            registry
                .resolve_observed_native_environment(
                    &opencode,
                    &ProviderStateEnvironment::default(),
                    None,
                    after_registration_ms,
                )
                .await
                .unwrap(),
            AgentExecutionProfileV1::ProviderDefault
        );
    }

    #[test]
    fn antigravity_state_directory_points_to_gemini_under_profile_or_home() {
        let profile_dir = tempfile::tempdir().unwrap();
        let antigravity = ProviderIdV1::new("antigravity").unwrap();
        let resolved = ResolvedProviderCredentialProfileV1::for_test(
            "antigravity",
            "acc-agy",
            "gen-1",
            profile_dir.path().to_path_buf(),
        );
        assert_eq!(
            provider_state_directory(&antigravity, Some(&resolved)),
            Some(profile_dir.path().join(".gemini"))
        );
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            assert_eq!(
                provider_state_directory(&antigravity, None),
                Some(home.join(".gemini"))
            );
        }
    }
}
