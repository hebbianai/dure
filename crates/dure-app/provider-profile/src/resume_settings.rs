//! The model and effort a resumed conversation goes on with: those of its
//! latest recorded turn. A change made in the session is saved only to the
//! running account's settings, or nowhere, so no launch command has it.

use std::path::Path;

use dure_app::{AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderIdV1};
use dure_provider_adapter::native_provider_resume_command_with_selection;
use hmux_runtime_contract::ProviderStateEnvironment;

use crate::transcript::{ProviderSessionSettings, TranscriptRoots, read_session_settings_roots};

/// The settings of a recorded turn that a launch can select.
pub fn recorded_selection(
    settings: &ProviderSessionSettings,
) -> (
    Option<AgentSpawnModelSelectionV1>,
    Option<AgentSpawnEffortSelectionV1>,
) {
    (
        settings
            .model
            .as_deref()
            .and_then(|model| AgentSpawnModelSelectionV1::parse(model).ok()),
        settings
            .effort
            .as_deref()
            .and_then(|effort| AgentSpawnEffortSelectionV1::parse(effort).ok()),
    )
}

/// The recorded resume `command` with the settings `conversation` last ran
/// on, read from the history of the account `environment` selects, or of the
/// person's own login under `home`. `None` when `command` has them already,
/// or none are recorded: it is then replayed as it is.
pub fn resume_command_with_session_settings(
    provider_id: &str,
    command: &[String],
    environment: &ProviderStateEnvironment,
    home: &Path,
    conversation: &str,
) -> Option<Vec<String>> {
    let roots =
        TranscriptRoots::resolve(home, |name| environment.values().get(name).map(Into::into));
    let settings = read_session_settings_roots(&roots, provider_id, conversation, None).ok()?;
    let (model, effort) = recorded_selection(&settings);
    native_provider_resume_command_with_selection(
        &ProviderIdV1::new(provider_id).ok()?,
        command,
        model.as_ref(),
        effort.as_ref(),
    )
}
