//! Forgetting one account ID on this backend (#3202), without signing its
//! login out or deleting its folder: `provider_credential_profile.forget`,
//! which the CLI and the app send alike and a backend declares as
//! `provider_credential_profile.forget.v1`. A forgotten account can't be
//! picked for a new Agent, a switch or recovery. An Agent already bound to it
//! keeps it: its folder is found under accounts/ by the generation the
//! Agent's binding names ([`AccountLookup::Bound`]).

use std::path::PathBuf;

use dure_app::{
    AgentExecutionProfileV1, PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
    ProviderCredentialProfileDirectoryNameV1, ProviderCredentialProfileRegistrationV1,
    ProviderCredentialProfileStore, ProviderCredentialProfileV1, ProviderIdV1,
};
use serde::{Deserialize, Serialize};

use super::marker::{
    ProfileDirectoryObservation, observe_profile_directory, read_profile_generation,
};
use super::{
    ObservedRegistration, ProviderCredentialLaunchFailureV1, ProviderCredentialProfileErrorV1,
    ProviderCredentialProfileRegistry, map_store_error,
};

pub(crate) const FORGET_OPERATION: &str = "provider_credential_profile.forget";

/// No account folder carries the generation an Agent on a forgotten account
/// was bound with, or more than one does, so none of them is known to be the
/// Agent's. Its message says which.
pub(crate) const FORGOTTEN: &str = "provider_credential_profile_forgotten";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ForgetProviderCredentialProfileBodyV1 {
    pub schema_version: u16,
    pub provider_id: String,
    /// The account ID itself; a folder name is not one.
    pub reference_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ForgottenProviderCredentialProfileV1 {
    pub provider_id: String,
    pub reference_id: String,
    /// Whether the ID was registered until now: false when it was forgotten
    /// before or never registered, which forgets nothing.
    pub registered: bool,
}

/// How a lookup finds the account an execution profile names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AccountLookup {
    /// Only an account registered now. A new Agent, a switch's target,
    /// recovery's pool and every list take nothing else.
    Registered,
    /// The account an Agent is already bound to, also after the person
    /// forgot it: its folder is the one under accounts/ that carries the
    /// generation the binding names. A registered account is found as
    /// `Registered` finds it.
    Bound,
}

/// The folders of one provider under accounts/ that carry one generation.
enum MarkedFolders {
    One {
        name: ProviderCredentialProfileDirectoryNameV1,
        observation: ProfileDirectoryObservation,
    },
    None,
    Several,
}

/// Why an Agent on a forgotten account finds no one folder of it: `found`,
/// and the way out, `advice`.
fn forgotten_failure(
    provider_id: &ProviderIdV1,
    reference_id: &str,
    found: &str,
    advice: &str,
) -> ProviderCredentialLaunchFailureV1 {
    ProviderCredentialLaunchFailureV1::unavailable(format!(
        "{FORGOTTEN}: {provider} account {reference_id} was forgotten on this backend, and \
         {found} as the one this agent runs on; {advice}",
        provider = provider_id.as_str()
    ))
}

impl<S: ProviderCredentialProfileStore> ProviderCredentialProfileRegistry<S> {
    /// Forgets one account ID's registration, as when a person removes the
    /// account: its login stays signed in and its folder stays, with the
    /// folder's other IDs. Forgetting an ID that is not registered forgets
    /// nothing and says so.
    pub(crate) async fn forget(
        &self,
        body: ForgetProviderCredentialProfileBodyV1,
    ) -> Result<ForgottenProviderCredentialProfileV1, ProviderCredentialProfileErrorV1> {
        if body.schema_version != PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1 {
            return Err(ProviderCredentialProfileErrorV1::RequestInvalid);
        }
        let provider_id = ProviderIdV1::new(body.provider_id)
            .map_err(|_| ProviderCredentialProfileErrorV1::RequestInvalid)?;
        AgentExecutionProfileV1::CredentialReference {
            reference_id: body.reference_id.clone(),
            credential_generation: None,
        }
        .validate()
        .map_err(|_| ProviderCredentialProfileErrorV1::RequestInvalid)?;
        let registered = self
            .store
            .forget_provider_credential_profile_reference(&provider_id, &body.reference_id)
            .await
            .map_err(map_store_error)?;
        Ok(ForgottenProviderCredentialProfileV1 {
            provider_id: provider_id.as_str().to_owned(),
            reference_id: body.reference_id,
            registered,
        })
    }

    /// The folders of `provider_id` in the accounts root registration uses
    /// whose generation marker names `generation`. Only what registration
    /// would take counts: a real folder of the provider's own name that the
    /// backend user owns and keeps closed, and its own marker file. A link is
    /// never followed.
    fn marked_folders(
        &self,
        provider_id: &ProviderIdV1,
        reference_id: &str,
        generation: &str,
    ) -> MarkedFolders {
        const UNREADABLE: ProviderCredentialProfileErrorV1 =
            ProviderCredentialProfileErrorV1::Unavailable;
        let Ok(entries) = std::fs::read_dir(self.home.join("accounts")) else {
            return MarkedFolders::None;
        };
        let mut found = None;
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().into_string().ok().and_then(|name| {
                ProviderCredentialProfileDirectoryNameV1::new(provider_id, name).ok()
            }) else {
                continue;
            };
            let Ok(observation) = observe_profile_directory(&self.home, &name, UNREADABLE) else {
                continue;
            };
            let marked =
                read_profile_generation(&observation, provider_id, reference_id, UNREADABLE)
                    .ok()
                    .flatten();
            if marked.as_deref() != Some(generation) {
                continue;
            }
            if found.is_some() {
                return MarkedFolders::Several;
            }
            found = Some((name, observation));
        }
        match found {
            Some((name, observation)) => MarkedFolders::One { name, observation },
            None => MarkedFolders::None,
        }
    }

    /// A forgotten account an Agent is bound with at `generation`, observed
    /// as a registered one is: its one folder that carries that generation.
    /// Its account ID may be registered again by the time a launch takes it,
    /// which `resolve_with_detail` checks last.
    pub(super) async fn inspect_forgotten(
        &self,
        provider_id: &ProviderIdV1,
        reference_id: &str,
        generation: &str,
    ) -> Result<ObservedRegistration, ProviderCredentialLaunchFailureV1> {
        let folders = self.marked_folders(provider_id, reference_id, generation);
        self.observe_forgotten(provider_id, reference_id, generation, folders)
            .await
    }

    /// `inspect_forgotten` with the folders found marked.
    async fn observe_forgotten(
        &self,
        provider_id: &ProviderIdV1,
        reference_id: &str,
        generation: &str,
        folders: MarkedFolders,
    ) -> Result<ObservedRegistration, ProviderCredentialLaunchFailureV1> {
        let (name, observation) = match folders {
            MarkedFolders::One { name, observation } => (name, observation),
            MarkedFolders::None => {
                // Added again, an unmarked folder becomes a new login of
                // the account, which this Agent's generation doesn't name.
                return Err(forgotten_failure(
                    provider_id,
                    reference_id,
                    "no account folder here is marked",
                    "move the agent to another account, since adding the account again makes \
                     it a new login",
                ));
            }
            MarkedFolders::Several => {
                return Err(forgotten_failure(
                    provider_id,
                    reference_id,
                    "more than one account folder here is marked",
                    "add the account again, or move the agent to another account",
                ));
            }
        };
        // Registered again under another ID, the folder's generation is its
        // registration's: one that differs from its marker proves nothing.
        if self
            .store
            .provider_credential_profile_for_launch_reference(provider_id, name.as_str())
            .await
            .map_err(map_store_error)?
            .is_some_and(|registered| {
                registered.profile_directory_name == name
                    && registered.profile.credential_generation != generation
            })
        {
            return Err(ProviderCredentialProfileErrorV1::StaleGeneration.into());
        }
        Ok(ObservedRegistration {
            registration: ProviderCredentialProfileRegistrationV1 {
                profile: ProviderCredentialProfileV1 {
                    schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                    provider_id: provider_id.clone(),
                    reference_id: reference_id.to_owned(),
                    credential_generation: generation.to_owned(),
                },
                profile_directory_name: name,
                profile_device: observation.device,
                profile_inode: observation.inode,
            },
            directory: observation,
            marker_generation: Some(generation.to_owned()),
            forgotten: true,
        })
    }

    /// The folder of the forgotten account `profile` names, found by the
    /// generation it names. `None` when its account ID is registered, so its
    /// registration decides, when it names no generation, or when no folder
    /// carries it: the account and its folder are gone.
    pub(super) async fn forgotten_folder(
        &self,
        provider_id: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
    ) -> Result<Option<PathBuf>, ProviderCredentialLaunchFailureV1> {
        let AgentExecutionProfileV1::CredentialReference {
            reference_id,
            credential_generation: Some(generation),
        } = profile
        else {
            return Ok(None);
        };
        if self
            .store
            .provider_credential_profile(provider_id, reference_id)
            .await
            .map_err(map_store_error)?
            .is_some()
        {
            return Ok(None);
        }
        let folders = self.marked_folders(provider_id, reference_id, generation);
        if matches!(folders, MarkedFolders::None) {
            return Ok(None);
        }
        self.observe_forgotten(provider_id, reference_id, generation, folders)
            .await
            .map(|found| Some(found.directory.canonical_path))
    }
}

#[cfg(test)]
impl<S: ProviderCredentialProfileStore> ProviderCredentialProfileRegistry<S> {
    /// An account in `folder` of `provider` that an Agent was started on,
    /// then forgotten: what the Agent is bound with, and the folder.
    pub(crate) async fn forgotten_login_for_test(
        &self,
        provider: &str,
        folder: &str,
    ) -> (AgentExecutionProfileV1, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let accounts = self.home.join("accounts");
        for directory in [accounts.clone(), accounts.join(folder)] {
            if !directory.exists() {
                std::fs::create_dir(&directory).unwrap();
            }
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = self
            .register(super::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: provider.into(),
                reference_id: "acc-forgotten".into(),
                profile_directory_name: folder.into(),
            })
            .await
            .unwrap();
        let forgotten = self
            .forget(ForgetProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: provider.into(),
                reference_id: profile.reference_id.clone(),
            })
            .await
            .unwrap();
        assert!(forgotten.registered);
        (
            AgentExecutionProfileV1::CredentialReference {
                reference_id: profile.reference_id,
                credential_generation: Some(profile.credential_generation),
            },
            accounts.join(folder).canonicalize().unwrap(),
        )
    }
}

#[cfg(test)]
#[path = "provider_credential_profile_forget_tests.rs"]
mod tests;
