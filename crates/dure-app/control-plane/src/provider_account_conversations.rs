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
    /// How many files will be in that folder only, when any will.
    #[serde(skip_serializing_if = "Option::is_none")]
    stays_behind: Option<usize>,
}

/// A switch refused before anything stopped, with what a client shows of it
/// in its own words.
pub(crate) struct SharingRefusalV1 {
    pub(crate) failure: ProviderCredentialLaunchFailureV1,
    pub(crate) details: Option<serde_json::Value>,
}

impl From<ProviderCredentialLaunchFailureV1> for SharingRefusalV1 {
    fn from(failure: ProviderCredentialLaunchFailureV1) -> Self {
        Self {
            failure,
            details: None,
        }
    }
}

impl From<conversation_sharing::Refusal> for SharingRefusalV1 {
    fn from(refusal: conversation_sharing::Refusal) -> Self {
        let details = refusal.fact.map(|fact| match fact {
            conversation_sharing::RefusalFact::Room { needed, free } => {
                serde_json::json!({ "neededBytes": needed, "freeBytes": free })
            }
            conversation_sharing::RefusalFact::Conversation(id) => {
                serde_json::json!({ "conversationId": id })
            }
        });
        Self {
            failure: failed(refusal.check),
            details,
        }
    }
}

fn failed(error: String) -> ProviderCredentialLaunchFailureV1 {
    ProviderCredentialLaunchFailureV1::unavailable(public_preparation_check(&error))
}

/// `path` as a person reads it: under `~` where it is in the home folder.
fn shown(path: &Path, home: &Path) -> String {
    let home = dunce::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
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
    async fn profile_folder(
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
                .profile_folder(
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
            if let Ok(Some(own)) =
                conversation_sharing::own_conversations(provider_id.as_str(), home, &folder)
            {
                found.push(OwnConversationsV1 {
                    profile: profile.clone(),
                    kept_folder: shown(&own.kept, home),
                    stays_behind: (own.stays_behind > 0).then_some(own.stays_behind),
                });
            }
        }
        found
    }

    /// Whether a switch between `profiles` has to change either account's
    /// folder to keep `conversation`. Refuses one whose files neither the
    /// source nor the person's folder has: the provider would start anew.
    pub(crate) async fn switch_shares_conversations(
        &self,
        provider_id: &ProviderIdV1,
        profiles: [&AgentExecutionProfileV1; 2],
        conversation: &str,
    ) -> Result<bool, ProviderCredentialLaunchFailureV1> {
        let provider = provider_id.as_str();
        let Some(home) = self.sharing_home(provider_id) else {
            return Ok(false);
        };
        let source = self.source_folder(provider_id, profiles[0]).await?;
        if ![source.as_deref(), Some(home)]
            .into_iter()
            .flatten()
            .any(|root| conversation_sharing::has_conversation(provider, root, conversation))
        {
            return Err(failed(
                "account_conversation_missing: this conversation's files are not where its agent \
                 runs, so another account can't go on with it"
                    .into(),
            ));
        }
        Ok(!self.unshared(provider_id, profiles).await?.is_empty())
    }

    /// The folder of the account a switch leaves: the source's own, also
    /// after the person forgot that account. One that was removed since has
    /// none, and the agent's conversation is then the person's.
    async fn source_folder(
        &self,
        provider_id: &ProviderIdV1,
        source: &AgentExecutionProfileV1,
    ) -> Result<Option<PathBuf>, ProviderCredentialLaunchFailureV1> {
        match self.profile_folder(provider_id, source).await {
            Err(failure) if failure.error == ProviderCredentialProfileErrorV1::Unavailable => {
                self.forgotten_folder(provider_id, source).await
            }
            folder => folder,
        }
    }

    pub(crate) async fn unshared(
        &self,
        provider_id: &ProviderIdV1,
        profiles: [&AgentExecutionProfileV1; 2],
    ) -> Result<Vec<PathBuf>, ProviderCredentialLaunchFailureV1> {
        let mut folders = Vec::new();
        let Some(home) = self.sharing_home(provider_id) else {
            return Ok(folders);
        };
        let source = self.source_folder(provider_id, profiles[0]).await?;
        let target = self.profile_folder(provider_id, profiles[1]).await?;
        // One login under two IDs: the conversation stays where it is.
        if source == target {
            return Ok(folders);
        }
        for folder in [source, target] {
            if let Some(folder) = folder
                && self.keeps_own(provider_id, home, &folder)?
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
    ) -> Result<(), SharingRefusalV1> {
        let Some(home) = self.sharing_home(provider_id) else {
            return Ok(());
        };
        let source = self.source_folder(provider_id, source).await?;
        let target = self.profile_folder(provider_id, target).await?;
        let moving = source_runs.then_some(moving);
        let accounts: Vec<&Path> = [&source, &target]
            .into_iter()
            .filter_map(|folder| folder.as_deref())
            .collect();
        conversation_sharing::check_shareable(provider_id.as_str(), home, &accounts, moving)?;
        for (folder, sessions) in [(&source, usize::from(source_runs)), (&target, 0)] {
            let Some(folder) = folder else { continue };
            if self.keeps_own(provider_id, home, folder)?
                && self.sessions_on(provider_id, folder).await? > sessions
            {
                return Err(failed(conversation_sharing::in_use()).into());
            }
        }
        Ok(())
    }

    fn keeps_own(
        &self,
        provider_id: &ProviderIdV1,
        home: &Path,
        folder: &Path,
    ) -> Result<bool, ProviderCredentialLaunchFailureV1> {
        conversation_sharing::own_conversations(provider_id.as_str(), home, folder)
            .map(|own| own.is_some())
            .map_err(failed)
    }

    /// Once the source has stopped: waits until nothing has the conversation
    /// open, then shares the accounts that still have their own, and makes the
    /// source's projects known to the target. Nothing started on either
    /// account in between, or it is refused.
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
        let source_account = self.source_folder(provider_id, profiles[0]).await?;
        let source = source_account.as_deref().unwrap_or(home);
        let deadline = Instant::now() + patience;
        let unshared = loop {
            // Read again each time: another switch may share one of them, and
            // what runs there then holds nothing back.
            let unshared = self.unshared(provider_id, profiles).await?;
            let held = conversation_sharing::conversation_is_open(provider, source, conversation)
                || conversation_sharing::conversation_is_open(provider, home, conversation);
            let mut running = 0;
            for folder in &unshared {
                running += self.sessions_on(provider_id, folder).await?;
            }
            if !held && running == 0 {
                break unshared;
            }
            if Instant::now() >= deadline {
                return Err(failed(if held {
                    "account_conversation_still_open: the conversation is still open".into()
                } else {
                    conversation_sharing::in_use()
                }));
            }
            sleep(RELEASE_INTERVAL).await;
        };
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
        // The target was readied for its launch before the source stopped, so
        // it learns here what the source began: through the person's folder.
        let target_account = self.profile_folder(provider_id, profiles[1]).await?;
        let (provider, home) = (provider.to_owned(), home.to_path_buf());
        tokio::task::spawn_blocking(move || {
            for folder in [source_account, target_account].iter().flatten() {
                conversation_sharing::introduce_projects(&provider, &home, folder);
            }
        })
        .await
        .map_err(|_| ProviderCredentialProfileErrorV1::Unavailable)?;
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
    use std::fs;
    #[cfg(unix)]
    use std::fs::File;
    #[cfg(unix)]
    use std::io::{BufRead as _, BufReader};
    #[cfg(unix)]
    use std::os::fd::AsRawFd;
    #[cfg(unix)]
    use std::process::{Child, Command, Stdio};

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
        dure_private_files::create_private_folders(&folder).unwrap();
        let state = folder.join(".gemini/antigravity-cli");
        for part in ["conversations", "presence"] {
            fs::create_dir_all(state.join(part)).unwrap();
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

        #[cfg(unix)]
        fn hold(&self) -> File {
            let lock = self.state().join(format!("presence/{CONVERSATION}.lock"));
            let file = File::open(lock).unwrap();
            // SAFETY: The open file owns the descriptor for the entire call.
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

    /// A provider that runs on the account `folder`, until it is killed. It has
    /// said that it runs: macOS's `sh` first replaces itself with another shell,
    /// and meanwhile the kernel gives no arguments of it to find it by.
    #[cfg(unix)]
    fn provider_running_on(folder: &Path) -> Child {
        let mut provider = Command::new("sh")
            .args(["-c", "echo running; read -r _", "agy", "--gemini_dir"])
            .arg(folder.join(".gemini"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        BufReader::new(provider.stdout.take().unwrap())
            .read_line(&mut said)
            .unwrap();
        assert_eq!(said, "running\n");
        provider
    }

    /// The stopped agent's provider may be slow to let go. The switch waits,
    /// and starts nothing while the conversation stays open.
    #[cfg(unix)]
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
    #[cfg(unix)]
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
    #[cfg(unix)]
    #[tokio::test]
    async fn a_provider_process_on_the_account_holds_the_change_back() {
        let fixture = fixture().await;
        let folder = fixture
            .accounts
            .profile_folder(&fixture.agy, &fixture.work)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(provider_sessions_on(&fixture.agy, &folder).unwrap(), 0);
        let mut provider = provider_running_on(&folder);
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
            refused.err().unwrap().failure.check_code(),
            "account_conversations_in_use"
        );
    }

    /// The app registers an account's folder under its own ID, and a sign-in
    /// under the folder's name.
    #[tokio::test]
    #[cfg_attr(
        windows,
        ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
    )]
    async fn one_login_under_two_ids_is_no_move_to_another_account() {
        let fixture = fixture().await;
        let profile = fixture
            .accounts
            .register(super::super::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "antigravity".into(),
                reference_id: "acc-work0001".into(),
                profile_directory_name: "antigravity-work".into(),
            })
            .await
            .unwrap();
        let same = AgentExecutionProfileV1::CredentialReference {
            reference_id: profile.reference_id,
            credential_generation: Some(profile.credential_generation),
        };
        let shares = async |from, to| {
            fixture
                .accounts
                .switch_shares_conversations(&fixture.agy, [from, to], CONVERSATION)
                .await
                .unwrap()
        };
        assert!(!shares(&fixture.work, &same).await);
        assert!(shares(&fixture.work, &AgentExecutionProfileV1::ProviderDefault).await);
    }

    /// What a refusal is about travels as data, for a client to say in its
    /// own words.
    #[tokio::test]
    #[cfg_attr(
        windows,
        ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
    )]
    async fn a_refusal_names_the_conversation_beside_its_sentence() {
        let fixture = fixture().await;
        let shared = fixture.root.path().join(".gemini/antigravity-cli");
        for part in ["conversations", "presence"] {
            fs::create_dir_all(shared.join(part)).unwrap();
        }
        fs::write(
            shared.join(format!("conversations/{CONVERSATION}.db")),
            "another",
        )
        .unwrap();
        let refused = fixture
            .accounts
            .check_switch_shares(
                &fixture.agy,
                [&AgentExecutionProfileV1::ProviderDefault, &fixture.work],
                "66666666-7777-4888-9999-000000000000",
                false,
            )
            .await
            .err()
            .unwrap();
        assert_eq!(
            refused.failure.check_code(),
            "account_conversations_conflict"
        );
        assert_eq!(
            refused.details,
            Some(serde_json::json!({ "conversationId": CONVERSATION }))
        );
    }

    #[test]
    fn a_refusal_names_the_room_beside_its_sentence_and_no_other_fact() {
        let no_room = SharingRefusalV1::from(conversation_sharing::Refusal {
            check: "account_conversations_no_space: make room".into(),
            fact: Some(conversation_sharing::RefusalFact::Room {
                needed: 3_400_000_000,
                free: 1_200_000_000,
            }),
        });
        assert_eq!(
            no_room.details,
            Some(
                serde_json::json!({ "neededBytes": 3_400_000_000_u64, "freeBytes": 1_200_000_000 })
            )
        );
        let other = conversation_sharing::Refusal::from(conversation_sharing::in_use());
        assert_eq!(SharingRefusalV1::from(other).details, None);
    }

    #[tokio::test]
    #[cfg_attr(
        windows,
        ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
    )]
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
        fs::write(fixture.state().join("conversations/notes.txt"), "mine").unwrap();
        let shared = fixture
            .root
            .path()
            .join(".gemini/antigravity-cli/conversations");
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("notes.txt"), "other").unwrap();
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
                "staysBehind": 1,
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

    /// A project the source began while it ran is known to the target when its
    /// provider starts, with nothing of what is allowed there.
    #[tokio::test]
    #[cfg_attr(
        windows,
        ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
    )]
    async fn a_switch_tells_the_target_the_projects_of_its_source() {
        let fixture = fixture().await;
        let root = fixture.root.path();
        let folder = root.join("accounts/antigravity-other");
        dure_private_files::create_private_directory(&folder).unwrap();
        let other = fixture
            .accounts
            .register(super::super::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "antigravity".into(),
                reference_id: "other".into(),
                profile_directory_name: "antigravity-other".into(),
            })
            .await
            .unwrap();
        let other = AgentExecutionProfileV1::CredentialReference {
            reference_id: other.reference_id,
            credential_generation: Some(other.credential_generation),
        };
        let record =
            |folder: &Path, id: &str| folder.join(format!(".gemini/config/projects/{id}.json"));
        let own = root.join("accounts/antigravity-work");
        fs::create_dir_all(record(&own, "any").parent().unwrap()).unwrap();
        // The second switch finds both accounts sharing already.
        for id in ["first", "second"] {
            let allowed = serde_json::json!({
                "id": id, "name": "Garden", "permissionGrants": { "v2Migrated": true }
            });
            fs::write(record(&own, id), allowed.to_string()).unwrap();
            fixture
                .accounts
                .share_for_switch(&fixture.agy, [&fixture.work, &other], CONVERSATION)
                .await
                .unwrap();
            let known: serde_json::Value =
                serde_json::from_slice(&fs::read(record(&folder, id)).unwrap()).unwrap();
            assert_eq!(
                known,
                serde_json::json!({ "id": id, "name": "Garden", "projectResources": {} })
            );
        }
    }

    /// The account a conversation ran on may be gone. The switch then needs
    /// only the person's folder, and is refused when the conversation is not
    /// there either.
    #[tokio::test]
    #[cfg_attr(
        windows,
        ignore = "Dure keeps only one account per provider on Windows yet (#1954)"
    )]
    async fn a_removed_account_holds_its_agents_back_only_with_their_conversation() {
        let fixture = fixture().await;
        let default = AgentExecutionProfileV1::ProviderDefault;
        let removed = AgentExecutionProfileV1::CredentialReference {
            reference_id: "removed".into(),
            credential_generation: Some("credential-v1-removed".into()),
        };
        let needs = |source| {
            fixture.accounts.switch_shares_conversations(
                &fixture.agy,
                [source, &default],
                CONVERSATION,
            )
        };
        assert_eq!(
            needs(&removed).await.unwrap_err().check_code(),
            "account_conversation_missing"
        );
        assert!(needs(&fixture.work).await.unwrap());
        fixture.share(RELEASE_TIMEOUT).await.unwrap();
        assert!(!needs(&removed).await.unwrap());
        assert!(!needs(&fixture.work).await.unwrap());
    }

    /// Another switch shared the account and started there while this one
    /// waited: that process holds nothing back any more.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_switch_that_waited_sees_an_account_shared_meanwhile() {
        let fixture = fixture().await;
        let folder = dunce::canonicalize(fixture.state().join("../..")).unwrap();
        let mut provider = provider_running_on(&folder);
        let meanwhile = async {
            sleep(RELEASE_INTERVAL * 3).await;
            conversation_sharing::share_conversations("antigravity", fixture.root.path(), &folder)
                .unwrap();
        };
        let (shared, ()) = tokio::join!(fixture.share(RELEASE_TIMEOUT * 4), meanwhile);
        provider.kill().unwrap();
        provider.wait().unwrap();
        shared.unwrap();
    }
}
