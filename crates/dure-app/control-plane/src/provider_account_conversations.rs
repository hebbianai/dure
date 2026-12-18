//! The account folders a switch has to share to keep a conversation (#2046),
//! asked of the owner of those folders, `dure_provider_profile`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dure_app::{AgentExecutionProfileV1, ProviderCredentialProfileV1, ProviderIdV1};
use dure_provider_profile::conversation_sharing;
use serde::Serialize;
use tokio::time::{Instant, sleep};

use super::{
    ProviderCredentialLaunchFailureV1, ProviderCredentialProfileErrorV1,
    ProviderCredentialProfileRegistry, ProviderCredentialProfileStore, observe_profile_directory,
    public_preparation_check,
};

/// How long a switch waits for the source's provider to let go of its
/// conversation once the source's session has ended.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
const RELEASE_INTERVAL: Duration = Duration::from_millis(100);

/// An account whose folder has conversations of its own, and where those stay
/// once it shares the person's.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwnConversationsV1 {
    #[serde(flatten)]
    profile: ProviderCredentialProfileV1,
    kept_folder: String,
}

fn failed(error: String) -> ProviderCredentialLaunchFailureV1 {
    ProviderCredentialLaunchFailureV1::unavailable(public_preparation_check(&error))
}

/// `path` as a person reads it: under `~` where it is in the home folder.
fn shown(path: &Path, home: &Path) -> String {
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    path.strip_prefix(&home).map_or_else(
        |_| path.display().to_string(),
        |inside| format!("~/{}", inside.display()),
    )
}

impl<S: ProviderCredentialProfileStore> ProviderCredentialProfileRegistry<S> {
    /// The home folder whose conversations the accounts of `provider_id`
    /// share; none for a provider that finds them without its account folder.
    fn sharing_home(&self, provider_id: &ProviderIdV1) -> Option<&Path> {
        self.launch_preparer
            .platform_home()
            .filter(|_| conversation_sharing::keeps_conversations_in_accounts(provider_id.as_str()))
    }

    /// `sessions_on`, off the async workers: it reads every process.
    async fn sessions_on(
        &self,
        provider_id: &ProviderIdV1,
        folder: &Path,
    ) -> Result<usize, ProviderCredentialLaunchFailureV1> {
        let preparer = Arc::clone(&self.launch_preparer);
        let (provider_id, folder) = (provider_id.clone(), folder.to_path_buf());
        tokio::task::spawn_blocking(move || preparer.sessions_on(&provider_id, &folder))
            .await
            .map_err(|_| ProviderCredentialProfileErrorV1::Unavailable)?
    }

    /// The account folder `profile` names; none for the provider's own login.
    async fn account_folder(
        &self,
        provider_id: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
    ) -> Result<Option<PathBuf>, ProviderCredentialLaunchFailureV1> {
        let Some(reference_id) = profile.reference_id() else {
            return Ok(None);
        };
        let registered = self.registered_reference(provider_id, reference_id).await?;
        let folder = observe_profile_directory(
            &self.home,
            &registered.profile_directory_name,
            ProviderCredentialProfileErrorV1::Unavailable,
        )?;
        Ok(Some(folder.canonical_path))
    }

    /// The registered accounts whose folders have conversations of their own,
    /// for a client to say what a switch will change. An account whose folder
    /// can't be read is left out: a switch to it is refused with the reason.
    pub(crate) async fn own_conversations(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
    ) -> Vec<OwnConversationsV1> {
        let Some(home) = self.sharing_home(provider_id) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for profile in registered {
            let Ok(Some(folder)) = self
                .account_folder(
                    provider_id,
                    &AgentExecutionProfileV1::CredentialReference {
                        reference_id: profile.reference_id.clone(),
                        credential_generation: Some(profile.credential_generation.clone()),
                    },
                )
                .await
            else {
                continue;
            };
            if let Ok(Some(kept)) =
                conversation_sharing::own_conversations_kept_in(provider_id.as_str(), home, &folder)
            {
                found.push(OwnConversationsV1 {
                    profile: profile.clone(),
                    kept_folder: shown(&kept, home),
                });
            }
        }
        found
    }

    /// Whether a switch from `source` to `target` has to change either
    /// account's folder to keep a conversation.
    pub(crate) async fn switch_shares_conversations(
        &self,
        provider_id: &ProviderIdV1,
        profiles: [&AgentExecutionProfileV1; 2],
    ) -> Result<bool, ProviderCredentialLaunchFailureV1> {
        Ok(!self.unshared(provider_id, profiles).await?.is_empty())
    }

    async fn unshared(
        &self,
        provider_id: &ProviderIdV1,
        profiles: [&AgentExecutionProfileV1; 2],
    ) -> Result<Vec<PathBuf>, ProviderCredentialLaunchFailureV1> {
        let mut folders = Vec::new();
        let Some(home) = self.sharing_home(provider_id) else {
            return Ok(folders);
        };
        for profile in profiles {
            if let Some(folder) = self.account_folder(provider_id, profile).await?
                && conversation_sharing::own_conversations_kept_in(
                    provider_id.as_str(),
                    home,
                    &folder,
                )
                .map_err(failed)?
                .is_some()
            {
                folders.push(folder);
            }
        }
        Ok(folders)
    }

    /// Refuses, before anything stops, a switch whose accounts can't share
    /// their conversations: another agent runs on one of them, or its folder
    /// can't change. `source_runs` is whether the source still has `moving`
    /// open on its own account.
    pub(crate) async fn check_switch_shares(
        &self,
        provider_id: &ProviderIdV1,
        [source, target]: [&AgentExecutionProfileV1; 2],
        moving: &str,
        source_runs: bool,
    ) -> Result<(), ProviderCredentialLaunchFailureV1> {
        let Some(home) = self.sharing_home(provider_id) else {
            return Ok(());
        };
        let source = self.account_folder(provider_id, source).await?;
        let target = self.account_folder(provider_id, target).await?;
        for (folder, sessions) in [(source, usize::from(source_runs)), (target, 0)] {
            let Some(folder) = folder else { continue };
            let provider = provider_id.as_str();
            if conversation_sharing::own_conversations_kept_in(provider, home, &folder)
                .map_err(failed)?
                .is_none()
            {
                continue;
            }
            conversation_sharing::check_shareable(
                provider,
                home,
                &folder,
                source_runs.then_some(moving),
            )
            .map_err(failed)?;
            if self.sessions_on(provider_id, &folder).await? > sessions {
                return Err(failed(conversation_sharing::in_use()));
            }
        }
        Ok(())
    }

    /// Once the source has stopped: waits until nothing has the conversation
    /// open, then shares the accounts that still have their own. Nothing
    /// started on either account in between, or it is refused.
    pub(crate) async fn share_for_switch(
        &self,
        provider_id: &ProviderIdV1,
        profiles: [&AgentExecutionProfileV1; 2],
        conversation: &str,
    ) -> Result<(), ProviderCredentialLaunchFailureV1> {
        self.share_released_within(provider_id, profiles, conversation, RELEASE_TIMEOUT)
            .await
    }

    async fn share_released_within(
        &self,
        provider_id: &ProviderIdV1,
        profiles: [&AgentExecutionProfileV1; 2],
        conversation: &str,
        patience: Duration,
    ) -> Result<(), ProviderCredentialLaunchFailureV1> {
        let provider = provider_id.as_str();
        let Some(home) = self.sharing_home(provider_id) else {
            return Ok(());
        };
        let source = self
            .account_folder(provider_id, profiles[0])
            .await?
            .unwrap_or_else(|| home.to_path_buf());
        let unshared = self.unshared(provider_id, profiles).await?;
        let deadline = Instant::now() + patience;
        loop {
            let held = conversation_sharing::conversation_is_open(provider, &source, conversation)
                || conversation_sharing::conversation_is_open(provider, home, conversation);
            let mut running = 0;
            for folder in &unshared {
                running += self.sessions_on(provider_id, folder).await?;
            }
            if !held && running == 0 {
                break;
            }
            if Instant::now() >= deadline {
                return Err(failed(if held {
                    "account_conversation_still_open: the conversation is still open".into()
                } else {
                    conversation_sharing::in_use()
                }));
            }
            sleep(RELEASE_INTERVAL).await;
        }
        for folder in unshared {
            let (provider, home) = (provider.to_owned(), home.to_path_buf());
            // Copying a long history takes a while.
            tokio::task::spawn_blocking(move || {
                conversation_sharing::share_conversations(&provider, &home, &folder)
            })
            .await
            .map_err(|_| ProviderCredentialProfileErrorV1::Unavailable)?
            .map_err(failed)?;
        }
        Ok(())
    }
}

/// How many process sessions run a provider on the account `folder`, by the
/// folder each names in its arguments, as every launch on an account does.
/// A table that can't be read says nothing, so it refuses.
pub(super) fn provider_sessions_on(
    provider_id: &ProviderIdV1,
    folder: &Path,
) -> Result<usize, ProviderCredentialLaunchFailureV1> {
    let Some(invocation) = dure_app::provider_account_invocation_v1(provider_id.as_str()) else {
        return Ok(0);
    };
    let state = invocation.provider_folder(folder);
    let unreadable = |_| {
        failed("account_conversations_processes_unknown: the running agents can't be read".into())
    };
    let snapshot = hebbian_process_sampler::SharedProcessSampler::host_default()
        .and_then(|sampler| sampler.fresh_process_snapshot())
        .map_err(unreadable)?;
    let sessions: std::collections::BTreeSet<u32> = snapshot
        .processes
        .iter()
        .filter(|process| {
            hebbian_process_sampler::process_argv(process.pid)
                .is_some_and(|arguments| arguments.iter().any(|one| Path::new(one) == state))
        })
        .map(|process| process.session_id)
        .collect();
    Ok(sessions.len())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;

    use dure_app_sqlite::SqliteDomainStore;

    use super::super::NativeProviderCredentialProfileLaunchPreparer;
    use super::*;

    const CONVERSATION: &str = "11111111-2222-4333-8444-555555555555";

    struct Fixture {
        root: tempfile::TempDir,
        accounts: ProviderCredentialProfileRegistry<SqliteDomainStore>,
        agy: ProviderIdV1,
        work: AgentExecutionProfileV1,
    }

    /// An account `work` from before accounts shared conversations, with one
    /// made-up conversation.
    async fn fixture() -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().to_path_buf();
        let store = Arc::new(
            SqliteDomainStore::open(&home.join("state.sqlite3"))
                .await
                .unwrap(),
        );
        let folder = home.join("accounts/antigravity-work");
        let state = folder.join(".gemini/antigravity-cli");
        for part in ["conversations", "presence"] {
            fs::create_dir_all(state.join(part)).unwrap();
        }
        for private in [&home.join("accounts"), &folder] {
            fs::set_permissions(private, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(state.join(format!("conversations/{CONVERSATION}.db")), "x").unwrap();
        fs::write(state.join(format!("presence/{CONVERSATION}.lock")), "").unwrap();
        let accounts = ProviderCredentialProfileRegistry::with_launch_preparer(
            home.clone(),
            store,
            Arc::new(NativeProviderCredentialProfileLaunchPreparer::new(
                home.clone(),
                Some(home),
            )),
        );
        let profile = accounts
            .register(super::super::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "antigravity".into(),
                reference_id: "work".into(),
                profile_directory_name: "antigravity-work".into(),
            })
            .await
            .unwrap();
        Fixture {
            root,
            accounts,
            agy: ProviderIdV1::new("antigravity").unwrap(),
            work: AgentExecutionProfileV1::CredentialReference {
                reference_id: profile.reference_id,
                credential_generation: Some(profile.credential_generation),
            },
        }
    }

    impl Fixture {
        fn state(&self) -> PathBuf {
            self.root
                .path()
                .join("accounts/antigravity-work/.gemini/antigravity-cli")
        }

        fn hold(&self) -> File {
            let lock = self.state().join(format!("presence/{CONVERSATION}.lock"));
            let file = File::open(lock).unwrap();
            assert_eq!(unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) }, 0);
            file
        }

        async fn share(&self, patience: Duration) -> Result<(), ProviderCredentialLaunchFailureV1> {
            self.accounts
                .share_released_within(
                    &self.agy,
                    [&self.work, &AgentExecutionProfileV1::ProviderDefault],
                    CONVERSATION,
                    patience,
                )
                .await
        }
    }

    /// The stopped agent's provider may be slow to let go. The switch waits,
    /// and starts nothing while the conversation stays open.
    #[tokio::test]
    async fn a_conversation_that_stays_open_is_never_shared() {
        let fixture = fixture().await;
        let held = fixture.hold();
        let refused = fixture.share(RELEASE_INTERVAL * 2).await.unwrap_err();
        assert_eq!(refused.check_code(), "account_conversation_still_open");
        assert!(!fixture.state().join("before-sharing").exists());

        let release = async {
            sleep(RELEASE_INTERVAL * 3).await;
            drop(held);
        };
        let (shared, ()) = tokio::join!(fixture.share(RELEASE_TIMEOUT * 4), release);
        shared.unwrap();
        assert!(
            fixture
                .state()
                .join("before-sharing/conversations")
                .is_dir()
        );
    }

    /// Once the accounts share already, only the conversation's own lock
    /// still holds a switch back.
    #[tokio::test]
    async fn a_shared_conversation_waits_for_its_lock_too() {
        let fixture = fixture().await;
        fixture.share(RELEASE_TIMEOUT).await.unwrap();
        fixture.share(RELEASE_TIMEOUT).await.unwrap();
        let shared = fixture
            .root
            .path()
            .join(".gemini/antigravity-cli/presence")
            .join(format!("{CONVERSATION}.lock"));
        fs::write(&shared, "").unwrap();
        let _held = fixture.hold();
        let refused = fixture.share(RELEASE_INTERVAL * 2).await.unwrap_err();
        assert_eq!(refused.check_code(), "account_conversation_still_open");
    }

    /// Any process that names the account's folder runs on it, whether or not
    /// it has a conversation open yet.
    #[tokio::test]
    async fn a_provider_process_on_the_account_holds_the_change_back() {
        let fixture = fixture().await;
        let folder = fixture
            .accounts
            .account_folder(&fixture.agy, &fixture.work)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(provider_sessions_on(&fixture.agy, &folder).unwrap(), 0);
        let mut provider = std::process::Command::new("sh")
            .args(["-c", "sleep 60; :", "agy", "--gemini_dir"])
            .arg(folder.join(".gemini"))
            .spawn()
            .unwrap();
        let running = provider_sessions_on(&fixture.agy, &folder);
        let refused = fixture
            .accounts
            .check_switch_shares(
                &fixture.agy,
                [&AgentExecutionProfileV1::ProviderDefault, &fixture.work],
                CONVERSATION,
                true,
            )
            .await;
        provider.kill().unwrap();
        provider.wait().unwrap();
        assert_eq!(running.unwrap(), 1);
        assert_eq!(
            refused.unwrap_err().check_code(),
            "account_conversations_in_use"
        );
    }

    #[tokio::test]
    async fn only_accounts_that_keep_their_own_conversations_are_named() {
        let fixture = fixture().await;
        let AgentExecutionProfileV1::CredentialReference {
            reference_id,
            credential_generation: Some(credential_generation),
        } = fixture.work.clone()
        else {
            unreachable!();
        };
        let registered = [ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: fixture.agy.clone(),
            reference_id,
            credential_generation,
        }];
        let own = fixture
            .accounts
            .own_conversations(&fixture.agy, &registered)
            .await;
        assert_eq!(
            serde_json::to_value(&own).unwrap(),
            serde_json::json!([{
                "schemaVersion": 1,
                "providerId": "antigravity",
                "referenceId": "work",
                "credentialGeneration": registered[0].credential_generation,
                "keptFolder":
                    "~/accounts/antigravity-work/.gemini/antigravity-cli/before-sharing",
            }])
        );
        fixture.share(RELEASE_TIMEOUT).await.unwrap();
        assert!(
            fixture
                .accounts
                .own_conversations(&fixture.agy, &registered)
                .await
                .is_empty()
        );
    }
}
