//! The account folders a switch has to share to keep a conversation (#2046),
//! asked of the owner of those folders, `dure_provider_profile`.

use std::path::{Path, PathBuf};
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
        let Some(home) = self.launch_preparer.platform_home() else {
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
        let Some(home) = self.launch_preparer.platform_home() else {
            return Ok(folders);
        };
        if !conversation_sharing::keeps_conversations_in_accounts(provider_id.as_str()) {
            return Ok(folders);
        }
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
        let Some(home) = self.launch_preparer.platform_home() else {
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
            if self.launch_preparer.sessions_on(provider_id, &folder)? > sessions {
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
        let provider = provider_id.as_str();
        let Some(home) = self.launch_preparer.platform_home() else {
            return Ok(());
        };
        if !conversation_sharing::keeps_conversations_in_accounts(provider) {
            return Ok(());
        }
        let source = self
            .account_folder(provider_id, profiles[0])
            .await?
            .unwrap_or_else(|| home.to_path_buf());
        let unshared = self.unshared(provider_id, profiles).await?;
        let deadline = Instant::now() + RELEASE_TIMEOUT;
        loop {
            let held = conversation_sharing::conversation_is_open(provider, &source, conversation)
                || conversation_sharing::conversation_is_open(provider, home, conversation);
            let mut running = 0;
            for folder in &unshared {
                running += self.launch_preparer.sessions_on(provider_id, folder)?;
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
