//! The model and effort a resumed conversation goes on with: those of its
//! latest recorded turn. A change made in the session is saved only to the
//! running account's settings, or nowhere, so no launch command has it.

use std::path::Path;

use dure_app::{AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderIdV1};
use dure_provider_adapter::{
    native_provider_resume_command_selection, native_provider_resume_command_with_selection,
};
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

/// The model and effort a conversation goes on with in a new command, for a
/// caller that has another host's answer and not its history. `recorded` is
/// the command of the session that ran it last, `since_launch` its latest turn
/// since that session started, and `latest` its latest turn of all. The rule
/// is [`resume_command_with_session_settings`]'s.
pub fn resumed_selection(
    provider_id: &ProviderIdV1,
    recorded: &[String],
    since_launch: &ProviderSessionSettings,
    latest: &ProviderSessionSettings,
) -> (
    Option<AgentSpawnModelSelectionV1>,
    Option<AgentSpawnEffortSelectionV1>,
) {
    let (named_model, named_effort) =
        native_provider_resume_command_selection(provider_id, recorded);
    let (model, effort) = recorded_selection(if named_model.is_some() {
        since_launch
    } else {
        latest
    });
    (model.or(named_model), effort.or(named_effort))
}

/// The recorded resume `command` with the settings `conversation` last ran
/// on, read from the history of the account `environment` selects, or of the
/// person's own login under `home`. `None` when `command` has them already,
/// or none are recorded: it is then replayed as it is.
///
/// `launched_at_ms` is when the session was created, where known. A command
/// that names a model runs it from then on, so only turns written since
/// count: the model Dure relaunched the conversation on, such as the
/// person's pick, stays until a turn says otherwise (#2662). A command that
/// names none reads every recorded turn.
pub fn resume_command_with_session_settings(
    provider_id: &str,
    command: &[String],
    environment: &ProviderStateEnvironment,
    home: &Path,
    conversation: &str,
    launched_at_ms: Option<u64>,
) -> Option<Vec<String>> {
    let provider = ProviderIdV1::new(provider_id).ok()?;
    let roots =
        TranscriptRoots::resolve(home, |name| environment.values().get(name).map(Into::into));
    let names_model = native_provider_resume_command_selection(&provider, command)
        .0
        .is_some();
    let written_since_ms = launched_at_ms.filter(|_| names_model);
    let settings =
        read_session_settings_roots(&roots, provider_id, conversation, written_since_ms).ok()?;
    let (model, effort) = recorded_selection(&settings);
    native_provider_resume_command_with_selection(
        &provider,
        command,
        model.as_ref(),
        effort.as_ref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_runtime_contract::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER as CONVERSATION;

    #[test]
    fn a_named_model_stays_until_a_turn_since_the_launch_says_otherwise() {
        let settings = |model: Option<&str>, effort: Option<&str>| ProviderSessionSettings {
            model: model.map(String::from),
            effort: effort.map(String::from),
        };
        let selected = |options: &[&str], since: &ProviderSessionSettings| {
            let command = [&["claude"], options, &["--resume", CONVERSATION]].concat();
            let (model, effort) = resumed_selection(
                &ProviderIdV1::new("claude").unwrap(),
                &command.into_iter().map(String::from).collect::<Vec<_>>(),
                since,
                &settings(Some("claude-fable-5-2"), Some("low")),
            );
            (
                model.map(|model| model.as_str().to_owned()),
                effort.map(|effort| effort.as_str().to_owned()),
            )
        };
        let chosen = |model: &str, effort: &str| (Some(model.into()), Some(effort.into()));
        let none = ProviderSessionSettings::default();
        let picked = ["--model", "claude-opus-5-6", "--effort", "high"];
        assert_eq!(selected(&picked, &none), chosen("claude-opus-5-6", "high"));
        assert_eq!(
            selected(&picked, &settings(Some("sonnet"), None)),
            chosen("sonnet", "high")
        );
        assert_eq!(selected(&[], &none), chosen("claude-fable-5-2", "low"));
    }
}
