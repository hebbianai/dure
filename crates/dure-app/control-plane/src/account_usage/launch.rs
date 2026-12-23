//! How the backend finds a provider's program for its account usage readers
//! (`dure_provider_profile::usage_check::launch`): on its own PATH, with the
//! environment its launches get.

use std::path::Path;

use dure_provider_profile::usage_check::launch::{LaunchCommand, LaunchError, Launches};

use crate::provider_executable::{
    provider_environment, provider_executable_missing, resolve_provider_executable,
};

/// The backend's launches, as the usage readers find a program.
pub(crate) struct BackendLaunch;

impl Launches for BackendLaunch {
    async fn launch_command(
        program: &'static str,
        _home: &Path,
    ) -> Result<LaunchCommand, LaunchError> {
        let executable = tokio::task::spawn_blocking(move || resolve_provider_executable(program))
            .await
            .map_err(|_| LaunchError::Failed)?
            .map_err(|error| {
                if provider_executable_missing(&error) {
                    LaunchError::Unavailable
                } else {
                    LaunchError::Failed
                }
            })?;
        Ok(LaunchCommand {
            executable,
            environment: provider_environment(),
        })
    }
}
