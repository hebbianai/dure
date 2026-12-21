use super::*;
use dure_app::{
    AgentIdV1, AgentSpawnJournalReceiptV1, AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1,
    structured_prompt_identity,
};

pub(crate) fn diagnostic(code: &str) -> Option<&'static str> {
    match code {
        "cloud_runtime_unsupported" => Some("Update Dure to run agents in the cloud."),
        "cloud_environment_invalid" => Some("Paste the complete published environment ID."),
        _ => codex_cloud::diagnostic(code)
            .or_else(|| crate::claude_structured_runtime::cloud::diagnostic(code)),
    }
}

fn supports_cloud(capabilities: &[String]) -> bool {
    ["agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1"]
        .iter()
        .all(|required| capabilities.iter().any(|cap| cap == required))
}

pub(crate) fn validate(
    provider: &ProviderIdV1,
    environment_id: Option<&str>,
) -> Result<(), String> {
    if !supports_cloud(crate::control_plane_build_identity::capabilities()) {
        return Err("cloud_runtime_unsupported".into());
    }
    match provider.as_str() {
        "codex" if environment_id.is_none_or(codex_cloud::valid_environment) => Ok(()),
        "codex" => Err("cloud_environment_invalid".into()),
        "claude"
            if environment_id.is_none()
                && crate::control_plane_build_identity::capabilities()
                    .iter()
                    .any(|cap| cap == "agent_spawn.cloud_claude.v1") =>
        {
            Ok(())
        }
        _ => Err("cloud_runtime_unsupported".into()),
    }
}

pub(super) async fn preflight(provider: &ManagedProviderExecutable) -> Result<(), Error> {
    let program = provider
        .current()
        .map_err(|_| error(ErrorKind::RuntimeUnavailable, "cloud_cli_missing"))?;
    match provider.kind {
        ManagedProviderKind::Codex => codex_cloud::check(&program).await.map_err(|failure| {
            Error::new(ErrorKind::RuntimeUnavailable, failure.code)
                .with_detail(Some(failure.detail))
        }),
        _ => Err(unsupported()),
    }
}

#[cfg(test)]
#[test]
fn cloud_writes_require_a_reader_and_writer() {
    assert!(!supports_cloud(&["agent_spawn.cloud_reader.v1".into()]));
    assert!(!supports_cloud(&["agent_spawn.cloud.v1".into()]));
    assert!(supports_cloud(
        crate::control_plane_build_identity::capabilities()
    ));
}

pub(crate) async fn run(
    store: &SqliteDomainStore,
    agent: &AgentIdV1,
) -> Result<Option<AgentSpawnJournalReceiptV1>, Error> {
    Ok(store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .map_err(|_| unavailable())?
        .filter(|run| {
            matches!(
                run.plan.request.worktree,
                AgentSpawnWorktreePolicyV1::Cloud { .. }
            )
        }))
}

// Moving a cloud Run to a local provider or another login cannot continue
// its conversation. Never give a cloud thread ID to a local server.
pub(crate) async fn require_local(
    store: &SqliteDomainStore,
    agent: &AgentIdV1,
) -> Result<(), Error> {
    if run(store, agent).await?.is_some() {
        return Err(unsupported());
    }
    Ok(())
}

fn unsupported() -> Error {
    error(ErrorKind::RuntimeUnavailable, "cloud_runtime_unsupported")
}

impl ManagedStructuredRuntimeManager<SqliteDomainStore> {
    pub(super) async fn open_cloud(
        &self,
        binding: AgentInteractionBindingV1,
        run: AgentSpawnJournalReceiptV1,
    ) -> Result<AgentInteractionBindingV1, Error> {
        let plan = run.plan;
        let AgentSpawnWorktreePolicyV1::Cloud { environment_id } = plan.request.worktree else {
            return Err(invalid());
        };
        validate(&binding.provider_id, environment_id.as_deref()).map_err(|_| unsupported())?;
        if binding.provider_id != plan.request.provider_id
            || binding.execution_profile != plan.request.execution_profile
            || self.configuration.provider.kind.id() != binding.provider_id.as_str()
        {
            return Err(conflict());
        }
        let slot = self.slot(&binding).await;
        let _opening = slot.lock().await;
        if self.runtime_registry.for_stop(&binding).is_ok() {
            return Ok(binding);
        }
        let provider = &self.configuration.provider;
        let program = provider.current().map_err(|_| {
            error(ErrorKind::RuntimeUnavailable, "cloud_cli_missing")
                .with_detail(diagnostic("cloud_cli_missing").map(str::to_owned))
        })?;
        let (_, cwd) = self.runtime_place(&binding, false, None).await?;
        let (_, first_message) =
            structured_prompt_identity(&plan.operation_id).ok_or_else(invalid)?;
        let commands = match provider.kind {
            ManagedProviderKind::Codex => codex_cloud::CodexCloud::new(
                program,
                cwd,
                self.credential_profiles.clone(),
                environment_id,
                first_message,
                self.conversation_service.clone(),
            ),
            _ => return Err(unsupported()),
        };
        let journal = crate::provider_timeline_journal::ProviderTimelineJournal::new(
            self.conversation_service.clone(),
            &binding,
        )
        .await
        .map_err(|_| unavailable())?;
        if journal.sequence().await == 0 {
            journal.start_session().await.map_err(|_| unavailable())?;
        }
        self.runtime_registry
            .register(binding.clone(), Arc::new(commands))
            .map_err(|_| conflict())?;
        Ok(binding)
    }

    pub(super) async fn stop_cloud(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<StructuredStop, Error> {
        let slot = self.slot(binding).await;
        let stopping = slot.lock().await;
        if let Ok(commands) = self.runtime_registry.for_stop(binding) {
            commands.stop_client().await.map_err(|_| stop_failed())?;
        }
        self.runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime)
            .map_err(|_| stop_failed())?;
        drop(stopping);
        self.remove_empty_slot(binding, &slot).await;
        Ok(StructuredStop::new(ManagedStopOutcome::Stopped, None))
    }
}
