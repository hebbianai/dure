use hmux_client::{
    ManagedRehostRecipe, PermissionMode, MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
};
use std::path::Path;

pub(crate) fn local_create_time_recipe(
    provider_id: &str,
    permission_mode: PermissionMode,
    launch_reference: Option<String>,
    shell: &Path,
    context: &crate::managed_hooks::ManagedExecContext<'_>,
) -> Result<Option<ManagedRehostRecipe>, String> {
    let Some(command) = crate::managed_provider_launch::exact_command(
        provider_id,
        permission_mode,
        MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
    ) else {
        return Ok(None);
    };
    let command_template = crate::managed_hooks::prepare_managed_exec(
        provider_id,
        &command,
        context,
    )?
    .into_command_template(shell);
    ManagedRehostRecipe::new(command_template, launch_reference)
    .map(Some)
    .map_err(|error| error.to_string())
}

/// `recipe` on the model and effort `conversation_id` last ran on, which the
/// app's own launch command never names (#4180).
#[cfg(unix)]
pub(crate) fn with_session_settings(
    recipe: ManagedRehostRecipe,
    provider_id: &str,
    provider_state_environment: &hmux_client::ProviderStateEnvironment,
    conversation_id: &str,
) -> Result<ManagedRehostRecipe, String> {
    let selected = dirs::home_dir().and_then(|home| {
        dure_provider_profile::resume_settings::resume_command_with_session_settings(
            provider_id,
            recipe.command_template(),
            provider_state_environment,
            &home,
            conversation_id,
            // The app's launch command names no model, so every turn counts.
            None,
        )
    });
    match selected {
        Some(command) => {
            ManagedRehostRecipe::new(command, recipe.launch_reference().map(str::to_string))
                .map_err(|error| error.to_string())
        }
        None => Ok(recipe),
    }
}
