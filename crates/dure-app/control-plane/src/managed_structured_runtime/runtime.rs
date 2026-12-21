use super::*;
use dure_app::{AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1};

// A backend that can read cloud Runs must never reattach one locally.
async fn require_local(
    store: &SqliteDomainStore,
    agent: &dure_app::AgentIdV1,
) -> Result<(), Error> {
    if store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .map_err(|_| unavailable())?
        .is_some_and(|run| {
            matches!(
                run.plan.request.worktree,
                AgentSpawnWorktreePolicyV1::Cloud { .. }
            )
        })
    {
        return Err(error(
            ErrorKind::RuntimeUnavailable,
            "cloud_runtime_unsupported",
        ));
    }
    Ok(())
}

impl StructuredProviderRuntime for ManagedStructuredRuntimeManager<SqliteDomainStore> {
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

    /// Codex first (#2857): a new Codex conversation goes on with the
    /// Agent's work.
    fn starts_moved_conversations(&self) -> bool {
        self.configuration.provider.kind == ManagedProviderKind::Codex
    }

    fn workspace_move_availability(&self) -> Result<(), Error> {
        if self.configuration.provider.kind != ManagedProviderKind::Codex {
            return Err(invalid().without_target());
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
            require_local(&self.store, &request.agent_id).await?;
            self.open_runtime(request).await
        })
    }

    fn attach_existing<'a>(
        &'a self,
        selection: &'a dure_app::AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1> {
        Box::pin(async move {
            require_local(&self.store, &selection.agent_id).await?;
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
        Box::pin(self.stop_binding(binding, false))
    }

    fn source_activity<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> StructuredProviderRuntimeFuture<'a, Option<AgentActivityEvidence>> {
        Box::pin(async move {
            Ok(ManagedStructuredRuntimeManager::source_activity(self, binding).await)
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
