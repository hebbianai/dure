use super::*;
use dure_app::{AgentProviderSessionLaunchPlanV1, AgentProviderSessionLaunchRequestV1};
use dure_provider_adapter::cli_channel::agent_command_directory;
use dure_provider_adapter::{
    merge_native_provider_launch_settings, native_provider_launch_feature_settings,
    native_provider_launch_settings, native_provider_moved_account_settings,
    native_provider_project_move, native_provider_session_launch_plan,
};
use dure_provider_profile::claude_settings;

fn conversation(reference: Option<&str>) -> NativeProviderConversationReference<'_> {
    reference.map_or(
        NativeProviderConversationReference::Fresh,
        NativeProviderConversationReference::Exact,
    )
}

fn missing_launch_plan() -> ExtensionFailureCodeV1 {
    ExtensionFailureCodeV1::new("launch_plan_missing").expect("static failure code is valid")
}

/// A project move adapts only the provider's own argv. Integration and launch
/// channel wrappers are applied afterwards; their arguments are not the
/// provider's and must not be reinterpreted as provider flags.
fn native_session_plan(
    request: AgentProviderSessionLaunchRequestV1<'_>,
    project_directory: Option<&Path>,
) -> Result<AgentProviderSessionLaunchPlanV1, ExtensionFailureCodeV1> {
    let mut plan = native_provider_session_launch_plan(
        request.provider_id,
        request.permission_mode,
        request.model,
        request.effort,
        conversation(request.provider_conversation_ref),
        request.conversation_placeholder,
    )?
    .ok_or_else(missing_launch_plan)?;
    if let Some(directory) = project_directory {
        native_provider_project_move(request.provider_id, &mut plan, directory)?;
    }
    Ok(plan)
}

/// The runtime integration a launch carries, with the provider settings the
/// launch itself adds (Claude's `ultracode`, a moved conversation's, or the
/// environment of its launch features). They join the settings document the
/// integration publishes, because Claude reads one `--settings` per launch
/// and a second one would drop the managed hooks.
fn launch_integration(
    source: &dyn ProviderRuntimeIntegrationSource,
    provider_id: &ProviderIdV1,
    settings: serde_json::Map<String, serde_json::Value>,
) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
    let integration = source.integration(provider_id)?;
    if settings.is_empty() {
        return Ok(integration);
    }
    let ProviderRuntimeIntegrationV1::SettingsFile { path } = integration else {
        return Err(
            ExtensionFailureCodeV1::new("provider_launch_settings_unsupported")
                .expect("static failure code is valid"),
        );
    };
    claude_settings::compose_beside(&path, |document| {
        merge_native_provider_launch_settings(document, settings);
    })
    .map(|path| ProviderRuntimeIntegrationV1::SettingsFile { path })
    .map_err(|_| {
        ExtensionFailureCodeV1::new("provider_launch_settings_unavailable")
            .expect("static failure code is valid")
    })
}

/// Apply `integration` to a launch of `provider`. A launcher integration runs
/// the provider itself, so the check `bind_launch_channel` makes afterwards
/// sees only the launcher: the provider is resolved first, and a missing one
/// is refused before admission, as an unwrapped launch is.
fn integrate_launch(
    source: &dyn ProviderRuntimeIntegrationSource,
    provider: &ProviderIdV1,
    integration: &ProviderRuntimeIntegrationV1,
    plan: &mut AgentProviderLaunchPlanV1,
) -> Result<(), ExtensionFailureCodeV1> {
    if source.app_channel().is_some()
        && matches!(
            integration,
            ProviderRuntimeIntegrationV1::CommandWrapper { .. }
        )
    {
        crate::resolve_provider_executable(&plan.executable).map_err(|_| {
            ExtensionFailureCodeV1::new("provider_executable_unavailable")
                .expect("static failure code is valid")
        })?;
    }
    apply_provider_runtime_integration(provider, integration, plan)
}

fn integrate_session_launch(
    source: &dyn ProviderRuntimeIntegrationSource,
    provider: &ProviderIdV1,
    integration: &ProviderRuntimeIntegrationV1,
    plan: &mut AgentProviderSessionLaunchPlanV1,
) -> Result<(), ExtensionFailureCodeV1> {
    let executable = plan.launch.executable.clone();
    integrate_launch(source, provider, integration, &mut plan.launch)?;
    if let Some(resume) = &mut plan.resume_arguments {
        let mut native = AgentProviderLaunchPlanV1 {
            executable,
            arguments: std::mem::take(resume),
        };
        apply_provider_runtime_integration(provider, integration, &mut native)?;
        *resume = native.arguments;
    }
    Ok(())
}

// Routing belongs to the Dure launch command, not the ambient environment of
// a reused Hmux broker. It is retained in the resume recipe as well.
fn bind_launch_channel(
    provider: &ProviderIdV1,
    recorded: bool,
    source: &dyn ProviderRuntimeIntegrationSource,
    hook: Option<&str>,
    plan: &mut AgentProviderLaunchPlanV1,
) -> Result<(), ExtensionFailureCodeV1> {
    let channel = source.app_channel();
    // Resolve the actual provider before adding a shell wrapper; validating
    // only /bin/sh would defer missing-provider errors until after admission.
    if channel.is_some() {
        plan.executable = crate::resolve_provider_executable(&plan.executable)
            .map_err(|_| ExtensionFailureCodeV1::new("provider_executable_unavailable").unwrap())?
            .to_str()
            .ok_or_else(missing_launch_plan)?
            .to_owned();
    }
    if let Some(option) = dure_provider_adapter::terminal_approval_option(provider.as_str())
        && plan
            .arguments
            .first()
            .and_then(|arg| arg.split_once('='))
            .is_some_and(|(key, _)| key == option)
    {
        use dure_provider_adapter::managed_environment as env;
        if recorded || channel.is_none() {
            // The program can be replaced before Hmux replays the command.
            if cfg!(unix) {
                put_before(plan, env::unix_approval_prefix(provider.as_str()));
            }
        } else {
            let answer =
                crate::provider_executable::approval_at(provider, Path::new(&plan.executable));
            #[cfg(unix)]
            if answer != Some(true) {
                plan.arguments.remove(0);
                put_before(
                    plan,
                    env::unix_launch_notice(if answer.is_none() {
                        env::APPROVAL_UNCHECKED
                    } else {
                        env::APPROVAL_LEGACY
                    }),
                );
            }
            #[cfg(windows)]
            plan.arguments.insert(
                0,
                crate::provider_executable::approval_marker(answer).into(),
            );
        }
    }
    let Some(channel) = channel else {
        return Ok(());
    };
    let directory = std::env::current_exe()
        .ok()
        .and_then(|executable| agent_command_directory(&executable));
    #[cfg(unix)]
    {
        debug_assert!(hook.is_none());
        wrap_launch_channel(plan, channel, directory.as_deref());
    }
    #[cfg(windows)]
    wrap_launch_channel(
        plan,
        std::env::current_exe()
            .ok()
            .as_deref()
            .and_then(Path::to_str)
            .ok_or_else(missing_launch_plan)?,
        channel,
        directory.as_deref().and_then(Path::to_str),
        hook,
    );
    Ok(())
}

#[cfg(unix)]
pub(crate) fn wrap_launch_channel(
    plan: &mut AgentProviderLaunchPlanV1,
    channel: &str,
    directory: Option<&Path>,
) {
    let prefix =
        dure_provider_adapter::managed_environment::unix_managed_launch_prefix(channel, directory);
    put_before(plan, prefix);
}

/// `launcher` is this program, which starts the provider with the channel's
/// environment ([`crate::managed_launch`]).
#[cfg(windows)]
fn wrap_launch_channel(
    plan: &mut AgentProviderLaunchPlanV1,
    launcher: &str,
    channel: &str,
    directory: Option<&str>,
    hook: Option<&str>,
) {
    let launch = dure_provider_adapter::managed_environment::WindowsLaunch {
        channel,
        command_directory: directory,
        hook,
        setup: None,
        program: &plan.executable,
        arguments: &plan.arguments,
    };
    let mut command = launch.to_command(launcher);
    plan.executable = command.remove(0);
    plan.arguments = command;
}

#[cfg(unix)]
fn put_before(plan: &mut AgentProviderLaunchPlanV1, mut command: Vec<String>) {
    command.push(std::mem::take(&mut plan.executable));
    command.append(&mut plan.arguments);
    plan.executable = command.remove(0);
    plan.arguments = command;
}

pub(crate) fn bind_session_channel(
    provider: &ProviderIdV1,
    source: &dyn ProviderRuntimeIntegrationSource,
    hook: Option<&str>,
    plan: &mut AgentProviderSessionLaunchPlanV1,
) -> Result<(), ExtensionFailureCodeV1> {
    let executable = plan.launch.executable.clone();
    if let Some(arguments) = &mut plan.resume_arguments {
        let mut resume = AgentProviderLaunchPlanV1 {
            executable,
            arguments: std::mem::take(arguments),
        };
        bind_launch_channel(provider, true, source, hook, &mut resume)?;
        *arguments = resume.arguments;
    }
    bind_launch_channel(provider, false, source, hook, &mut plan.launch)
}

impl BundledAgentProvider {
    fn session_plan(
        &self,
        request: AgentProviderSessionLaunchRequestV1<'_>,
        project_directory: Option<&Path>,
    ) -> Result<AgentProviderSessionLaunchPlanV1, ExtensionFailureCodeV1> {
        let preflight = self.preflight_plan(request.provider_id)?;
        // Resolve the integration once so launch and resume retain one selection.
        let mut settings = native_provider_launch_settings(request.provider_id, request.effort);
        if request.account_moved {
            merge_native_provider_launch_settings(
                &mut settings,
                native_provider_moved_account_settings(request.provider_id),
            );
        }
        merge_native_provider_launch_settings(
            &mut settings,
            native_provider_launch_feature_settings(request.provider_id, request.launch_features),
        );
        let integration =
            launch_integration(self.integrations.as_ref(), request.provider_id, settings)?;
        let mut plan = native_session_plan(request, project_directory)?;
        plan.launch.executable = preflight.executable;
        // The features' one-time questions, from the same features as the
        // settings above, for the Host to wait on while the provider is
        // behind one.
        plan.first_run_prompts = request
            .launch_features
            .iter()
            .filter(|feature| {
                dure_provider_hooks::first_run_prompt::asks_first_run_prompt(
                    request.provider_id.as_str(),
                    feature.as_str(),
                )
            })
            .cloned()
            .collect();
        integrate_session_launch(
            self.integrations.as_ref(),
            request.provider_id,
            &integration,
            &mut plan,
        )?;
        bind_session_channel(
            request.provider_id,
            self.integrations.as_ref(),
            None,
            &mut plan,
        )?;
        Ok(plan)
    }
}

impl AgentProviderImplementation for BundledAgentProvider {
    fn preflight_plan(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<AgentProviderPreflightPlanV1, ExtensionFailureCodeV1> {
        self.plans.get(provider_id).cloned().ok_or_else(|| {
            ExtensionFailureCodeV1::new("preflight_plan_missing")
                .expect("static failure code is valid")
        })
    }

    fn launch_plan(
        &self,
        provider_id: &ProviderIdV1,
        permission_mode: &ProviderPermissionModeV1,
        model: Option<&AgentSpawnModelSelectionV1>,
        effort: Option<&AgentSpawnEffortSelectionV1>,
        provider_conversation_ref: Option<&str>,
    ) -> Result<AgentProviderLaunchPlanV1, ExtensionFailureCodeV1> {
        let preflight = self.preflight_plan(provider_id)?;
        let mut native = native_provider_launch_plan(
            provider_id,
            permission_mode,
            model,
            effort,
            conversation(provider_conversation_ref),
        )?
        .ok_or_else(missing_launch_plan)?;
        native.executable = preflight.executable;
        integrate_launch(
            self.integrations.as_ref(),
            provider_id,
            &launch_integration(
                self.integrations.as_ref(),
                provider_id,
                native_provider_launch_settings(provider_id, effort),
            )?,
            &mut native,
        )?;
        bind_launch_channel(
            provider_id,
            false,
            self.integrations.as_ref(),
            None,
            &mut native,
        )?;
        Ok(native)
    }

    fn session_launch_plan(
        &self,
        request: AgentProviderSessionLaunchRequestV1<'_>,
    ) -> Result<AgentProviderSessionLaunchPlanV1, ExtensionFailureCodeV1> {
        self.session_plan(request, None)
    }

    fn project_move_session_launch_plan(
        &self,
        request: AgentProviderSessionLaunchRequestV1<'_>,
        directory: &Path,
    ) -> Result<AgentProviderSessionLaunchPlanV1, ExtensionFailureCodeV1> {
        self.session_plan(request, Some(directory))
    }

    fn structured_session_plan(
        &self,
        request: AgentProviderStructuredSessionRequestV1<'_>,
    ) -> Result<Option<AgentProviderStructuredSessionPlanV1>, ExtensionFailureCodeV1> {
        if !self.plans.contains_key(request.provider_id) {
            return Err(
                ExtensionFailureCodeV1::new("structured_session_plan_missing")
                    .expect("static failure code is valid"),
            );
        }
        structured_session_plan(
            self.structured_sessions
                .supports_new_sessions(request.provider_id),
            request,
        )
    }

    fn prompt_target(
        &self,
        provider_id: &ProviderIdV1,
        provider_conversation_ref: Option<&str>,
    ) -> AgentProviderPromptTargetV1 {
        NativeProviderLaunch::Managed
            .prompt_target(provider_id, provider_conversation_ref)
            .unwrap_or_default()
    }
}

/// A Windows hook is input for the channel launcher, which wraps both
/// launch and resume. It must never replace the selected executable.
fn separate_hook<'a>(
    provider: &ProviderIdV1,
    integration: Option<&'a ProviderRuntimeIntegrationV1>,
    windows: bool,
) -> (Option<&'a ProviderRuntimeIntegrationV1>, Option<&'a str>) {
    if !windows {
        return (integration, None);
    }
    // Another version may have published something this one has no step for.
    let hook = dure_app::managed_hook_step_v1(provider.as_str())
        .and_then(|step| step.published_path(integration?));
    (None, hook)
}

impl NativeAgentProviders {
    /// The channel integration a native launch carries. A provider that
    /// needs its launcher (`managed_hook_launcher_required_v1`) stops
    /// without it; the others' only report activity, so their launches
    /// proceed without one that is missing or no longer matches its
    /// publication. The plan does not know the launch's account, so an
    /// Antigravity launch needs its launcher here even on the person's own
    /// login, which the app starts without one; a backend publishes its own
    /// integration when no app did (#1804).
    fn native_integration(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<Option<ProviderRuntimeIntegrationV1>, ExtensionFailureCodeV1> {
        let provider = provider_id.as_str();
        if !dure_app::MANAGED_HOOK_PROVIDERS_V1.contains(&provider) {
            return Ok(None);
        }
        let integration = self.integrations.integration(provider_id);
        if dure_app::managed_hook_launcher_required_v1(provider) {
            integration.map(Some)
        } else {
            Ok(integration.ok())
        }
    }

    fn session_plan(
        &self,
        request: AgentProviderSessionLaunchRequestV1<'_>,
        project_directory: Option<&Path>,
    ) -> Result<AgentProviderSessionLaunchPlanV1, ExtensionFailureCodeV1> {
        let provider_id = request.provider_id;
        let mut plan = native_session_plan(request, project_directory)?;
        let selected = self.native_integration(provider_id)?;
        let (integration, hook) = separate_hook(provider_id, selected.as_ref(), cfg!(windows));
        if let Some(integration) = integration {
            integrate_session_launch(
                self.integrations.as_ref(),
                provider_id,
                integration,
                &mut plan,
            )?;
        }
        bind_session_channel(
            request.provider_id,
            self.integrations.as_ref(),
            hook,
            &mut plan,
        )?;
        Ok(plan)
    }
}

impl AgentProviderImplementation for NativeAgentProviders {
    fn preflight_plan(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<AgentProviderPreflightPlanV1, ExtensionFailureCodeV1> {
        native_provider_preflight_plan(provider_id).ok_or_else(|| {
            ExtensionFailureCodeV1::new("preflight_plan_missing")
                .expect("static failure code is valid")
        })
    }

    fn launch_plan(
        &self,
        provider_id: &ProviderIdV1,
        permission_mode: &ProviderPermissionModeV1,
        model: Option<&AgentSpawnModelSelectionV1>,
        effort: Option<&AgentSpawnEffortSelectionV1>,
        provider_conversation_ref: Option<&str>,
    ) -> Result<AgentProviderLaunchPlanV1, ExtensionFailureCodeV1> {
        let mut plan = native_provider_launch_plan(
            provider_id,
            permission_mode,
            model,
            effort,
            conversation(provider_conversation_ref),
        )?
        .ok_or_else(missing_launch_plan)?;
        let selected = self.native_integration(provider_id)?;
        let (integration, hook) = separate_hook(provider_id, selected.as_ref(), cfg!(windows));
        if let Some(integration) = integration {
            integrate_launch(
                self.integrations.as_ref(),
                provider_id,
                integration,
                &mut plan,
            )?;
        }
        bind_launch_channel(
            provider_id,
            false,
            self.integrations.as_ref(),
            hook,
            &mut plan,
        )?;
        Ok(plan)
    }

    fn session_launch_plan(
        &self,
        request: AgentProviderSessionLaunchRequestV1<'_>,
    ) -> Result<AgentProviderSessionLaunchPlanV1, ExtensionFailureCodeV1> {
        self.session_plan(request, None)
    }

    fn project_move_session_launch_plan(
        &self,
        request: AgentProviderSessionLaunchRequestV1<'_>,
        directory: &Path,
    ) -> Result<AgentProviderSessionLaunchPlanV1, ExtensionFailureCodeV1> {
        self.session_plan(request, Some(directory))
    }

    fn structured_session_plan(
        &self,
        request: AgentProviderStructuredSessionRequestV1<'_>,
    ) -> Result<Option<AgentProviderStructuredSessionPlanV1>, ExtensionFailureCodeV1> {
        structured_session_plan(
            self.structured_sessions
                .supports_new_sessions(request.provider_id),
            request,
        )
    }

    fn prompt_target(
        &self,
        provider_id: &ProviderIdV1,
        provider_conversation_ref: Option<&str>,
    ) -> AgentProviderPromptTargetV1 {
        NativeProviderLaunch::Managed
            .prompt_target(provider_id, provider_conversation_ref)
            .unwrap_or_default()
    }
}

fn structured_session_plan(
    available: bool,
    request: AgentProviderStructuredSessionRequestV1<'_>,
) -> Result<Option<AgentProviderStructuredSessionPlanV1>, ExtensionFailureCodeV1> {
    // Plan mode is admitted only where the reviewed adapter declares it, so
    // a structured driver without a plan posture never receives one.
    if (available && !request.has_setup_command && request.provider_id.as_str() == "pi")
        || request.permission_mode == &dure_app::ProviderPermissionModeV1::Plan
    {
        dure_provider_adapter::native_provider_permission_arguments(
            request.provider_id,
            request.permission_mode,
        )?;
    }
    request.execution_profile.validate().map_err(|_| {
        ExtensionFailureCodeV1::new("structured_execution_profile_invalid")
            .expect("static failure code is valid")
    })?;
    Ok(
        (available && !request.has_setup_command).then_some(AgentProviderStructuredSessionPlanV1 {
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_takes_only_a_step_it_knows_and_never_a_wrapper() {
        let folder = std::env::temp_dir();
        let path = |name| folder.join(name).to_str().unwrap().to_owned();
        let qwen = path("managed-qwen-extension.mjs");
        let settings =
            |path: &str| ProviderRuntimeIntegrationV1::SettingsFile { path: path.into() };
        let wrapper = ProviderRuntimeIntegrationV1::CommandWrapper {
            path: path("qwen.sh"),
        };
        for (provider, published, hook) in [
            ("qwen-code", settings(&qwen), Some(qwen.as_str())),
            ("qwen-code", settings(&path("another.mjs")), None),
            ("qwen-code", wrapper, None),
            (
                "gemini",
                settings(&path("managed-gemini-extension.mjs")),
                None,
            ),
        ] {
            let provider = ProviderIdV1::new(provider).unwrap();
            assert_eq!(
                separate_hook(&provider, Some(&published), true),
                (None, hook)
            );
            assert_eq!(separate_hook(&provider, None, true), (None, None));
            let unix = separate_hook(&provider, Some(&published), false);
            assert_eq!(unix, (Some(&published), None));
        }
    }
}
