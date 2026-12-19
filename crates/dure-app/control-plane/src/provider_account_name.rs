//! `provider_credential_profile.rename`: names a registered login (#2659),
//! which `provider_recovery.get` then serves as `names` to the app, the CLI
//! and, through the app, the phone. A backend that serves it declares
//! `provider_credential_profile.rename.v1`.

use dure_app::{ProviderAccountNameInputV1, ProviderAccountRenameV1, ProviderIdV1};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{BackendDispatchError, ServiceState};

pub(crate) const RENAME_OPERATION: &str = "provider_credential_profile.rename";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RenameBodyV1 {
    schema_version: u16,
    provider_id: String,
    /// Any ID registered for the login.
    reference_id: String,
    name: String,
}

pub(crate) async fn rename(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: RenameBodyV1 = serde_json::from_value(body.clone()).map_err(|_| {
        BackendDispatchError::terminal("provider_credential_profile_request_invalid")
    })?;
    let provider_id = ProviderIdV1::new(body.provider_id)
        .ok()
        .filter(|_| body.schema_version == 1)
        .ok_or_else(|| {
            BackendDispatchError::terminal("provider_credential_profile_request_invalid")
        })?;
    let name = ProviderAccountNameInputV1::new(&body.name)
        .map_err(|_| BackendDispatchError::terminal("provider_credential_profile_name_invalid"))?;
    match state
        .store
        .rename_provider_account(&provider_id, &body.reference_id, &name)
        .await
        .map_err(|_| BackendDispatchError::from("provider_credential_profile_store_failed"))?
    {
        ProviderAccountRenameV1::Renamed(name) => Ok(json!({ "schemaVersion": 1, "name": name })),
        ProviderAccountRenameV1::Unregistered => Err(BackendDispatchError::terminal(
            "provider_credential_profile_unregistered",
        )),
        ProviderAccountRenameV1::Taken => Err(BackendDispatchError::terminal(
            "provider_credential_profile_name_taken",
        )),
    }
}
