use super::rejected_failure;
use dure_app::{WorkflowSessionLaunchFailureV1, WorkflowSessionLaunchRequestV1};
use dure_provider_adapter::ManagedInput;
use dure_provider_adapter::managed_environment::WindowsLaunch;
use hmux_client::{
    MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION, ManagedCreateRequest, ManagedRehostRecipe,
    PresentationCheckpointPredecessor, ProviderConversationIdentitySeed, ProviderStateEnvironment,
};

pub(super) fn managed_launch_command(
    request: &WorkflowSessionLaunchRequestV1,
    private: Option<ManagedInput>,
) -> Result<Vec<String>, WorkflowSessionLaunchFailureV1> {
    let mut arguments = request.provider_arguments.clone();
    let prefix = private
        .map(|input| input.prepare(&mut arguments))
        .transpose()
        .map_err(|error| rejected_failure(error.as_str()))?
        .unwrap_or_default();
    let mut provider_command = Vec::with_capacity(1 + arguments.len() + prefix.len());
    provider_command.extend(prefix.iter().copied().map(str::to_owned));
    provider_command.push(request.provider_executable.clone());
    provider_command.extend(arguments);
    if let Some(prompt) = request
        .initial_prompt
        .as_ref()
        .filter(|_| private.is_none())
    {
        provider_command = dure_provider_adapter::native_provider_command_with_initial_prompt(
            &request.provider_id,
            request.provider_conversation_ref.as_deref(),
            provider_command,
            prompt,
        )
        .map_err(|error| rejected_failure(error.as_str()))?;
    }
    let Some(prelaunch_command) = request.prelaunch_command.as_ref() else {
        return Ok(provider_command);
    };
    // Dure's launcher on Windows runs the setup itself, in the same console.
    if let Some((launcher, arguments)) = provider_command.split_first()
        && let Some(launch) = WindowsLaunch::from_command(launcher, arguments)
    {
        return Ok(WindowsLaunch {
            setup: Some(prelaunch_command.as_str()),
            ..launch
        }
        .to_command(launcher));
    }
    if cfg!(windows) {
        return Err(rejected_failure("hmux_managed_create_request_invalid"));
    }
    let mut command = vec![
        "/bin/sh".into(),
        "-c".into(),
        if private.is_none() {
            r#"set -e; /bin/sh -c "$1"; shift; "$@"; status=$?; exit "$status""#
        } else {
            r#"set -e; /bin/sh -c "$1" 3<&-; shift; exec "$@""#
        }
        .into(),
        "dure-agent-setup".into(),
        prelaunch_command.as_str().into(),
    ];
    command.extend(provider_command);
    Ok(command)
}

/// The exact Hmux create a launch sends. A switch builds it before its source
/// stops too, to hand the conversation to it.
pub(crate) fn managed_create_request(
    request: &WorkflowSessionLaunchRequestV1,
    provider_state_environment: ProviderStateEnvironment,
    presentation_predecessor: Option<PresentationCheckpointPredecessor>,
) -> Result<ManagedCreateRequest, WorkflowSessionLaunchFailureV1> {
    prepare(
        request,
        provider_state_environment,
        presentation_predecessor,
        None,
    )
}

pub(super) fn prepare(
    request: &WorkflowSessionLaunchRequestV1,
    provider_state_environment: ProviderStateEnvironment,
    presentation_predecessor: Option<PresentationCheckpointPredecessor>,
    runtime: Option<&crate::hmux_build_info::BuildInfo>,
) -> Result<ManagedCreateRequest, WorkflowSessionLaunchFailureV1> {
    let mut request = request.clone();
    if request.provider_id.as_str() == "claude" {
        let home = std::env::var_os(crate::person_home::VARIABLE).map(std::path::PathBuf::from);
        let prepare = |arguments: &[String]| {
            dure_provider_profile::claude_account_settings::prepare_arguments(
                home.as_deref(),
                &provider_state_environment,
                std::path::Path::new(&request.working_directory),
                arguments,
            )
            .map_err(|_| rejected_failure("claude_settings_unavailable"))
        };
        request.provider_arguments = prepare(&request.provider_arguments)?;
        if let Some(resume) = request.provider_resume.as_mut() {
            resume.arguments = prepare(&resume.arguments)?;
        }
    }
    let request = &request;
    let private = match request.initial_prompt.as_ref().and_then(|prompt| {
        Some((
            ManagedInput::for_provider(request.provider_id.as_str())?,
            prompt,
        ))
    }) {
        Some((input, prompt)) => input
            .negotiate(|capability| runtime.is_some_and(|info| info.lists(capability)))
            .map_err(|_| super::failure("workflow_runtime_probe_failed"))?
            .map(|route| (route, prompt)),
        None => None,
    };
    let managed = ManagedCreateRequest::new(
        &request.launch_idempotency_key,
        &request.session_id,
        &request.workspace_id,
        request.provider_id.as_str(),
        crate::provider_permission::to_hmux(request.permission_mode.clone()),
        &request.working_directory,
        managed_launch_command(request, private.map(|(route, _)| route))?,
        24,
        80,
    )
    .map_err(|_| rejected_failure("hmux_managed_create_request_invalid"))?
    .with_required_managed_stop_request_version(MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION)
    .and_then(|managed| {
        managed.with_first_run_prompts(
            request
                .first_run_prompts
                .iter()
                .map(|feature| feature.as_str().to_owned())
                .collect(),
        )
    })
    .map_err(|_| rejected_failure("hmux_managed_create_request_invalid"))?
    .with_unattended(request.unattended);
    let managed = if let Some(provider_conversation_ref) = &request.provider_conversation_ref {
        managed
            .with_conversation_identity(
                ProviderConversationIdentitySeed::new(
                    request.provider_id.as_str(),
                    provider_conversation_ref,
                )
                .map_err(|_| rejected_failure("hmux_managed_create_request_invalid"))?,
            )
            .map_err(|_| rejected_failure("hmux_managed_create_request_invalid"))?
    } else {
        managed
    };
    let managed = if let Some(resume) = &request.provider_resume {
        let command = std::iter::once(request.provider_executable.clone())
            .chain(resume.arguments.iter().cloned())
            .collect();
        let recipe = ManagedRehostRecipe::new(command, resume.launch_reference.clone())
            .map_err(|_| rejected_failure("hmux_managed_create_request_invalid"))?;
        managed
            .with_managed_rehost_recipe(recipe)
            .map_err(|_| rejected_failure("hmux_managed_create_request_invalid"))?
    } else {
        managed
    };
    let managed = if let Some(predecessor) = presentation_predecessor {
        managed
            .with_presentation_predecessor(predecessor)
            .map_err(|_| rejected_failure("hmux_managed_create_request_invalid"))?
    } else {
        managed
    };
    let managed = if provider_state_environment.is_empty() {
        managed
    } else {
        managed
            .with_provider_state_environment(provider_state_environment)
            .map_err(|_| rejected_failure("hmux_managed_create_request_invalid"))?
    };
    if let Some((_, input)) = private {
        return managed
            .with_private_input(input.clone())
            .map_err(|_| rejected_failure("hmux_managed_create_request_invalid"));
    }
    Ok(managed)
}
