//! How the desktop finds a provider's program for its account usage
//! readers (`dure_provider_profile::usage_check::launch`): on the login
//! shell's PATH, with the shell's environment, as the app's launches find it.

use std::path::Path;

use dure_provider_profile::usage_check::launch::{LaunchCommand, LaunchError, Launches};
use hmux_client::TerminalEnvironment;

use crate::provider_preflight::{resolve_login_command_environment, LoginCommandEnvironmentError};

/// The desktop's launches, as the usage readers find a program.
pub(crate) struct DesktopLaunch;

impl Launches for DesktopLaunch {
    async fn launch_command(
        program: &'static str,
        home: &Path,
    ) -> Result<LaunchCommand, LaunchError> {
        let shell_home = home.to_path_buf();
        let resolved = tauri::async_runtime::spawn_blocking(move || {
            resolve_login_command_environment(program, &shell_home, TerminalEnvironment::default())
        })
        .await
        .map_err(|_| LaunchError::Failed)?
        .map_err(|error| match error {
            LoginCommandEnvironmentError::Unavailable(_) => LaunchError::Unavailable,
            LoginCommandEnvironmentError::Failed(_) => LaunchError::Failed,
        })?;
        Ok(LaunchCommand {
            executable: resolved.executable,
            environment: resolved.environment,
        })
    }
}
