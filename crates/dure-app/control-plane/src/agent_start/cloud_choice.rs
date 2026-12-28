//! Whether the person chose the cloud for a project's tasks (#4429). Read at
//! each start that names no place, so what they turned off counts from the
//! next one. Nothing on this backend can turn it on.
use super::*;
use crate::managed_structured_runtime::cloud::github_repository;
use dure_app::ProviderIdV1;
use dure_source_control::{Budget, GitReader};
use std::time::Duration;

pub(crate) const CLOUD_CHOICE: &str = "agent_spawn.cloud_choice";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    place: Place,
}

/// The project's repository on GitHub, null when it has none, and the
/// providers whose clouds its tasks may use without being sent there by name.
pub(crate) async fn cloud_choice(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let request: Request = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if request.schema_version != 1 {
        return Err(invalid());
    }
    let repository = repository(state, &request.place).await?;
    let clouds = repository
        .as_deref()
        .map_or_else(Vec::new, |name| clouds(state, name));
    Ok(json!({ "schemaVersion": 1, "repository": repository, "clouds": clouds }))
}

/// The project's repository, where the person chose this provider's cloud.
pub(super) async fn chosen_for(
    state: &ServiceState,
    place: &Place,
    provider: &ProviderIdV1,
) -> Result<Option<String>, BackendDispatchError> {
    let chosen = |name: &String| {
        clouds(state, name)
            .iter()
            .any(|cloud| cloud == provider.as_str())
    };
    Ok(repository(state, place).await?.filter(chosen))
}

pub(super) fn clouds(state: &ServiceState, repository: &str) -> Vec<String> {
    dure_provider_profile::cloud_use_allowed(state.credential_profiles.dure_home(), repository)
}

pub(super) async fn repository(
    state: &ServiceState,
    place: &Place,
) -> Result<Option<String>, BackendDispatchError> {
    let Some(resolved) = place::lookup(state, place).await? else {
        return Ok(None);
    };
    let root = resolved.project.root().to_path_buf();
    let origin = tokio::task::spawn_blocking(move || {
        GitReader::new(&root, Budget::new(Duration::from_secs(5), 4096))
            .read(&["remote", "get-url", "--all", "origin"])
    })
    .await;
    Ok(origin
        .ok()
        .and_then(Result::ok)
        .and_then(|origin| github_repository(origin.trim()).map(str::to_owned)))
}
