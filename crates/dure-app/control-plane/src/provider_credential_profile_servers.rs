//! The two calls for copying an MCP server between two accounts on this
//! computer (#2557). They are for the app here and nobody else: no phone, no
//! linked backend and no relay sends them, and the CLI asks for names alone
//! (`scripts/copied-server-senders.test.mjs`). Nothing of a server's values is
//! in an answer, an error or the log (`dure_provider_profile::ServerAccounts`).

use super::*;
use dure_provider_profile::{AccountServer, ChosenServer, CopiedServer, ServerAccounts};
use std::sync::OnceLock;

pub(crate) const LIST_OPERATION: &str = "provider_credential_profile.servers.list";
pub(crate) const COPY_OPERATION: &str = "provider_credential_profile.servers.copy";

/// As many as a person can look through.
const MAX_COPIED: usize = 64;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ListServersBodyV1 {
    schema_version: u16,
    provider_id: ProviderIdV1,
    from_credential_id: String,
    /// Leaves out the servers this account has under the same name.
    #[serde(default)]
    to_credential_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CopyServersBodyV1 {
    schema_version: u16,
    provider_id: ProviderIdV1,
    from_credential_id: String,
    to_credential_id: String,
    servers: Vec<ChosenServer>,
}

impl<S> ProviderCredentialProfileRegistry<S>
where
    S: ProviderCredentialProfileStore,
{
    /// The servers of an account's own. None for a provider whose accounts
    /// have none.
    pub(crate) async fn account_servers(
        &self,
        body: ListServersBodyV1,
    ) -> Result<Vec<AccountServer>, ProviderCredentialLaunchFailureV1> {
        require(body.schema_version == 1)?;
        let provider = &body.provider_id;
        let from = self
            .account_folder(provider, &body.from_credential_id)
            .await?;
        let to = match &body.to_credential_id {
            Some(to) => Some(self.account_folder(provider, to).await?),
            None => None,
        };
        let Some(servers) = self.server_accounts(provider)? else {
            return Ok(Vec::new());
        };
        servers.list(&from, to.as_deref()).map_err(not_read)
    }

    pub(crate) async fn copy_account_servers(
        &self,
        body: CopyServersBodyV1,
    ) -> Result<Vec<CopiedServer>, ProviderCredentialLaunchFailureV1> {
        let is_some = !body.servers.is_empty() && body.servers.len() <= MAX_COPIED;
        let is_another = body.from_credential_id != body.to_credential_id;
        require(body.schema_version == 1 && is_some && is_another)?;
        let provider = &body.provider_id;
        let from = self
            .account_folder(provider, &body.from_credential_id)
            .await?;
        let to = self
            .account_folder(provider, &body.to_credential_id)
            .await?;
        let servers = self.server_accounts(provider)?;
        let servers = servers.ok_or(ProviderCredentialProfileErrorV1::RequestInvalid)?;
        servers.copy(&from, &to, &body.servers).map_err(not_read)
    }

    /// The folder of a registered account, checked as for a launch.
    async fn account_folder(
        &self,
        provider_id: &ProviderIdV1,
        reference_id: &str,
    ) -> Result<PathBuf, ProviderCredentialLaunchFailureV1> {
        let registered = self.registered_reference(provider_id, reference_id).await?;
        let generation = registered.profile.credential_generation;
        let profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: reference_id.into(),
            credential_generation: Some(generation),
        };
        let resolved = self
            .resolve_with_detail(provider_id, &profile, super::AccountLookup::Registered)
            .await?;
        let resolved = resolved.ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
        Ok(resolved.directory)
    }

    fn server_accounts<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
    ) -> Result<Option<ServerAccounts<'a>>, ProviderCredentialLaunchFailureV1> {
        let platform_home = self.launch_preparer.platform_home();
        let platform_home = platform_home.ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
        let key = revision_key().ok_or(ProviderCredentialProfileErrorV1::Unavailable)?;
        Ok(ServerAccounts::of(provider_id.as_str(), platform_home, key))
    }
}

fn require(is_valid: bool) -> Result<(), ProviderCredentialProfileErrorV1> {
    let refused = ProviderCredentialProfileErrorV1::RequestInvalid;
    if is_valid { Ok(()) } else { Err(refused) }
}

fn not_read(error: String) -> ProviderCredentialLaunchFailureV1 {
    ProviderCredentialLaunchFailureV1::unavailable(public_preparation_check(&error))
}

/// This process's own. After a restart a server counts as changed, and the app
/// asks for the list again.
fn revision_key() -> Option<&'static [u8; 32]> {
    static KEY: OnceLock<Option<[u8; 32]>> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        let mut key = [0; 32];
        getrandom::fill(&mut key).ok().map(|()| key)
    });
    key.as_ref()
}
