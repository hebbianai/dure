use super::*;
use crate::managed_launch_left::LaunchLeft;
use crate::provider_credential_profile::native_provider_state_environment;
use cloud::require_local;

impl ManagedStructuredRuntimeManager<SqliteDomainStore> {
    async fn preview_login(
        &self,
        provider_id: &ProviderIdV1,
        execution_profile: &AgentExecutionProfileV1,
    ) -> Result<PreparedProviderCredential, Error> {
        let env =
            preview_environment(&self.credential_profiles, provider_id, execution_profile).await?;
        prepared_provider_credential_from_environment(
            self.configuration.provider.kind,
            execution_profile,
            env,
        )
    }
}

/// What the provider is asked with who is signed in. It starts on the account,
/// so that is closed to others first, but no shared files are prepared there.
pub(super) async fn preview_environment(
    profiles: &ProviderCredentialProfileRegistry<SqliteDomainStore>,
    provider_id: &ProviderIdV1,
    execution_profile: &AgentExecutionProfileV1,
) -> Result<ProviderStateEnvironment, Error> {
    let login = profiles
        .inspect_launch_profile_to_start(provider_id, execution_profile)
        .await
        .map_err(|failure| match failure.changeable_by_others() {
            Some(sentence) => {
                let mut refused = error(
                    ErrorKind::CredentialUnavailable,
                    dure_provider_profile::CHANGEABLE_BY_OTHERS,
                );
                refused.detail = Some(sentence.to_owned());
                refused
            }
            None => map_credential_error(failure.error),
        })?;
    native_provider_state_environment(provider_id, login.as_ref()).map_err(map_credential_error)
}

impl StructuredProviderRuntime for ManagedStructuredRuntimeManager<SqliteDomainStore> {
    fn confirm_login<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        execution_profile: &'a AgentExecutionProfileV1,
        within: std::time::Duration,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        Box::pin(async move {
            let kind = self.configuration.provider.kind;
            if kind != ManagedProviderKind::Codex {
                return Ok(false);
            }
            let target = self.preview_login(provider_id, execution_profile).await?;
            self.probe_login(target, within).await
        })
    }

    fn login_catalog<'a>(
        &'a self,
        provider: &'a ProviderIdV1,
        profile: &'a AgentExecutionProfileV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<Vec<serde_json::Value>>> {
        Box::pin(async move {
            if self.configuration.provider.kind != ManagedProviderKind::Codex {
                return Ok(None);
            }
            let target = self.preview_login(provider, profile).await?;
            let Ok(executable) = self.configuration.provider.current() else {
                return Ok(None);
            };
            let mut models = Vec::new();
            let confirmed = crate::codex_structured_connection::probe_target(
                &executable,
                &target.environment,
                target.expected_home.as_deref(),
                crate::codex_structured_connection::SWITCH_LOGIN_PROBE,
                Some(&mut models),
            )
            .await?;
            Ok(confirmed.then_some(models))
        })
    }

    fn cloud_preflight(&self) -> StructuredProviderRuntimeFuture<'_, ()> {
        Box::pin(cloud::preflight(&self.configuration.provider))
    }

    fn begin_ending(&self) {
        self.begin_ending();
    }

    fn detach_for_shutdown(
        &self,
        deadline: tokio::time::Instant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(self.detach_for_shutdown(deadline))
    }

    fn new_session_availability(&self) -> Result<(), Error> {
        self.configuration.new_session_availability()
    }

    /// Codex alone here (#2857): a new Codex conversation goes on with the
    /// Agent's work. Claude Code has a runtime of its own.
    fn starts_moved_conversations(&self) -> bool {
        self.configuration.provider.kind == ManagedProviderKind::Codex
    }

    fn workspace_move_availability(&self) -> Result<(), Error> {
        if self.configuration.provider.kind != ManagedProviderKind::Codex {
            // The move's own answer, as every Chat runtime without moves
            // gives it, so a person reads why (#2662).
            return Err(error(
                ErrorKind::RequestInvalid,
                "agent_project_move_structured_unsupported",
            )
            .without_target());
        }
        self.new_session_availability()
    }

    fn open_workspace_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        workspace: dure_app::WorkspaceRecordV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        environment: ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, StructuredProviderWorkspaceOpenReceiptV1> {
        Box::pin(async move {
            require_local(&self.store, &request.agent_id).await?;
            self.workspace_move_availability()?;
            if transition
                .intent
                .workspace_move
                .as_ref()
                .map(|movement| &movement.target_workspace)
                != Some(&workspace)
            {
                return Err(conflict().without_target());
            }
            let binding = self
                .open_replacement_runtime_at(request, transition, environment, Some(&workspace))
                .await
                .map_err(|error| error.at_workspace(&workspace))?;
            Ok(StructuredProviderWorkspaceOpenReceiptV1 { binding, workspace })
        })
    }

    fn quiesce_workspace_target<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async move {
            let Some(AgentRuntimeReplacementAuthorityV1(
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            )) = &transition.replacement_authority
            else {
                return Err(conflict());
            };
            let workspace = transition
                .replacement_workspace
                .as_ref()
                .ok_or_else(conflict)?;
            let current = self
                .conversation_service
                .binding(&binding.interaction_session_id)
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(conflict)?;
            if current != *binding {
                return Err(conflict());
            }
            self.retire_failed_binding_at(binding, Some(workspace))
                .await
        })
    }

    fn open(
        &self,
        request: StructuredProviderOpenRequestV1,
    ) -> StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1> {
        Box::pin(async move {
            if let Some(run) = cloud::run(&self.store, &request.agent_id).await? {
                let (binding, _) = self.ensure_binding(&request).await?;
                return self.open_cloud(binding, run).await;
            }
            self.open_runtime(request).await
        })
    }

    fn attach_existing<'a>(
        &'a self,
        selection: &'a dure_app::AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move {
            if let Some(run) = cloud::run(&self.store, &selection.agent_id).await? {
                if selection.agent_id != binding.agent_id
                    || selection.execution_profile != binding.execution_profile
                {
                    return Err(conflict());
                }
                return self.open_cloud(binding.clone(), run).await;
            }
            self.attach_existing_runtime(selection, binding).await
        })
    }

    fn open_replacement<'a>(
        &'a self,
        request: StructuredProviderOpenRequestV1,
        transition: &'a AgentRuntimeTransitionRecordV1,
        provider_state_environment: ProviderStateEnvironment,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move {
            require_local(&self.store, &request.agent_id).await?;
            self.open_replacement_runtime(request, transition, provider_state_environment)
                .await
        })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(self.stop_replacement(transition))
    }

    fn retire_replacement_source<'a>(
        &'a self,
        transition: &'a AgentRuntimeTransitionRecordV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentRuntimeReplacementAuthorityV1> {
        Box::pin(self.retire_replacement_runtime(transition))
    }

    fn stop_current<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> crate::structured_provider_runtime::StructuredStopFuture<'a> {
        Box::pin(async move {
            if cloud::run(&self.store, &binding.agent_id).await?.is_some() {
                return self.stop_cloud(binding).await;
            }
            self.stop_binding(binding, false).await
        })
    }

    fn stop_unrecorded<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, ()> {
        Box::pin(async move {
            if cloud::run(&self.store, &binding.agent_id).await?.is_some() {
                return self.stop_cloud(binding).await.map(drop);
            }
            let agent = self
                .store
                .agent(&binding.agent_id)
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(invalid)?;
            let files = runtime_files(&self.configuration, binding)?;
            match managed_connection_driver::managed_connection_driver_left(
                &self.configuration,
                agent.workspace_id.as_str(),
                &files,
            )
            .await
            {
                LaunchLeft::Nothing => Ok(()),
                LaunchLeft::Session => self.stop_binding(binding, false).await.map(drop),
                LaunchLeft::Unknown => Err(stop_failed()),
            }
        })
    }

    fn source_activity<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<AgentActivityEvidence>> {
        Box::pin(async move {
            Ok(ManagedStructuredRuntimeManager::source_activity(self, binding).await)
        })
    }

    fn source_driver<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, SourceDriver> {
        Box::pin(async move {
            if cloud::run(&self.store, &binding.agent_id).await?.is_some() {
                return Ok(SourceDriver::Unknown);
            }
            let (workspace_id, _) = self.runtime_place(binding, true, None).await?;
            let files = runtime_files(&self.configuration, binding)?;
            Ok(reconcile_existing_managed_connection_driver(
                &self.configuration,
                &workspace_id,
                &files,
            )
            .await
            .source_driver())
        })
    }

    fn takes_turn_settings<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        Box::pin(async move {
            Ok(ManagedStructuredRuntimeManager::takes_turn_settings(self, binding).await)
        })
    }

    fn take_turn_settings<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        settings: &'a ProviderTurnSettings,
    ) -> StructuredProviderRuntimeFuture<'a, bool> {
        Box::pin(async move {
            Ok(ManagedStructuredRuntimeManager::take_turn_settings(self, binding, settings).await)
        })
    }

    fn live_generation<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<Generation>> {
        Box::pin(async move {
            Ok(ManagedStructuredRuntimeManager::live_generation(self, binding).await)
        })
    }

    fn hosted_binding<'a>(
        &'a self,
        session: &'a WorkflowSessionGenerationV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<AgentInteractionBindingV1>> {
        Box::pin(
            async move { Ok(ManagedStructuredRuntimeManager::hosted_binding(self, session).await) },
        )
    }

    fn recorded_relay_session(&self, binding: &AgentInteractionBindingV1) -> Option<String> {
        ManagedStructuredRuntimeManager::recorded_relay_session(self, binding)
    }
}
