//! Whether the person chose the cloud for a project's tasks (#4429). A read at
//! each start, so what they turned off counts from the next one, a scheduled
//! one too. Nothing on this backend can turn it on.
use super::*;
use crate::managed_structured_runtime::cloud::github_repository;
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
    let mut repository = None;
    if let Some(resolved) = place::lookup(state, &request.place).await? {
        let root = resolved.project.root().to_path_buf();
        let origin = tokio::task::spawn_blocking(move || {
            GitReader::new(&root, Budget::new(Duration::from_secs(5), 4096))
                .read(&["remote", "get-url", "--all", "origin"])
        })
        .await;
        if let Ok(Ok(origin)) = origin {
            repository = github_repository(origin.trim()).map(str::to_owned);
        }
    }
    let clouds = match &repository {
        Some(name) => {
            dure_provider_profile::cloud_use_allowed(state.credential_profiles.dure_home(), name)
        }
        None => Vec::new(),
    };
    Ok(json!({ "schemaVersion": 1, "repository": repository, "clouds": clouds }))
}
