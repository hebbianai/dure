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

fn clouds(state: &ServiceState, repository: &str) -> Vec<String> {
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
    let within = Budget::new(Duration::from_secs(5), 4096);
    let origin = tokio::task::spawn_blocking(move || origin(&root, within));
    Ok(origin.await.ok().flatten())
}

fn origin(root: &Path, within: Budget) -> Option<String> {
    let origin = GitReader::new(root, within).read(&["remote", "get-url", "--all", "origin"]);
    github_repository(origin.ok()?.trim()).map(str::to_owned)
}

/// The IDs of the `projects` whose person chose this provider's cloud, for the
/// phone to name it before a task is sent.
pub(crate) async fn chosen_projects(
    state: &ServiceState,
    provider: &ProviderIdV1,
    projects: Vec<(String, std::path::PathBuf)>,
) -> Vec<String> {
    let home = state.credential_profiles.dure_home().to_path_buf();
    let provider = provider.clone();
    let chosen = move || {
        let covers = |clouds: &[String]| clouds.iter().any(|cloud| cloud == provider.as_str());
        let grants = dure_provider_profile::cloud_use_grants(&home).unwrap_or_default();
        // Nearly always nobody chose it, and no project is read.
        if !grants.iter().any(|grant| covers(&grant.clouds)) {
            return Vec::new();
        }
        let until = std::time::Instant::now() + Duration::from_secs(2);
        let chose = |root: &Path| {
            let left = until.saturating_duration_since(std::time::Instant::now());
            !left.is_zero()
                && origin(root, Budget::new(left, 4096)).is_some_and(|name| {
                    covers(&dure_provider_profile::cloud_use_allowed(&home, &name))
                })
        };
        (projects.into_iter())
            .filter(|(_, root)| chose(root))
            .map(|(id, _)| id)
            .collect()
    };
    tokio::task::spawn_blocking(chosen)
        .await
        .unwrap_or_default()
}
