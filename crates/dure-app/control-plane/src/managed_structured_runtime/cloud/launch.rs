//! Starting, stopping and resuming cloud turns with the backend's runtime manager.
use super::super::*;
use super::{resumable, unsupported, validate};
use dure_app::{
    AgentSpawnJournalReceiptV1, AgentSpawnWorktreePolicyV1, structured_prompt_identity,
};

pub(crate) async fn environments(
    provider: &ProviderIdV1,
    directory: &std::path::Path,
) -> Option<Vec<serde_json::Value>> {
    match provider.as_str() {
        "codex" => codex_cloud::catalog::list(directory).await,
        _ => None,
    }
}

pub(crate) fn diagnostic(code: &str) -> Option<&'static str> {
    match code {
        "cloud_runtime_unsupported" => Some("Update Dure to run agents in the cloud."),
        "cloud_environment_invalid" => Some("Paste the complete published environment ID."),
        "cloud_remote_login" => Some("Choose the login that owns the remote project."),
        "cloud_remote_cli" => Some("Install a CLI with remote project and conversation support."),
        _ => codex_cloud::diagnostic(code)
            .or_else(|| crate::claude_structured_runtime::cloud::diagnostic(code)),
    }
}

pub(in crate::managed_structured_runtime) fn executable(
    provider: &ManagedProviderExecutable,
) -> Result<PathBuf, Error> {
    provider.current().map_err(|_| {
        let code = match provider.kind {
            ManagedProviderKind::Antigravity => "cloud_remote_cli",
            _ => "cloud_cli_missing",
        };
        error(ErrorKind::RuntimeUnavailable, code).with_detail(diagnostic(code).map(str::to_owned))
    })
}

pub(in crate::managed_structured_runtime) async fn preflight(
    provider: &ManagedProviderExecutable,
) -> Result<(), Error> {
    let program = executable(provider)?;
    match provider.kind {
        ManagedProviderKind::Antigravity => agy_cloud::check(&program).await.map_err(|failure| {
            Error::new(ErrorKind::RuntimeUnavailable, failure.code)
                .with_detail(Some(failure.detail))
        }),
        ManagedProviderKind::Codex => codex_cloud::check(&program).await.map_err(|failure| {
            Error::new(ErrorKind::RuntimeUnavailable, failure.code)
                .with_detail(Some(failure.detail))
        }),
        _ => Err(unsupported()),
    }
}

/// What a Codex Cloud client was given, without what Dure adds to the first
/// message about pushing its changes.
#[cfg(test)]
pub(crate) fn without_push_request(input: &str) -> String {
    let (message, rest) = ["\n\nWhenever you change files", "\n\nOnly publish what"]
        .iter()
        .find_map(|request| input.split_once(request))
        .expect("the first message says what to publish");
    let (_, later) = rest.split_once("at `COMMIT`").expect("its last line");
    let later = later
        .split_once("Changes not pushed.")
        .map_or(later, |(_, later)| later);
    assert!(!later.contains("at `COMMIT`"), "said twice");
    format!("{message}{later}")
}

pub(crate) async fn preflight_resume(
    state: &crate::ServiceState,
    source: &dure_app::AgentRuntimeSelectionV1,
    thread: Option<&str>,
) -> Result<(), crate::BackendDispatchError> {
    let provider = &source.provider_id;
    if !resumable(provider.as_str(), thread) {
        return Err(
            crate::BackendDispatchError::terminal("cloud_not_resumable").with_message(
                "This cloud agent can't be restarted. You can still read its conversation.",
            ),
        );
    }
    state
        .credential_profiles
        .resolve_bound_to_start(provider, &source.execution_profile)
        .await
        .map_err(|failure| {
            let refusal = crate::BackendDispatchError::from(failure.error.code().to_owned());
            match failure.changeable_by_others() {
                Some(sentence) => refusal.with_message(sentence),
                None => refusal,
            }
        })?;
    crate::agent_runtime_transition_apply::runtime_workspace(state, source)
        .await
        .map_err(String::from)?;
    state
        .structured_runtimes
        .resolve(provider)
        .ok_or("agent_runtime_structured_profile_unavailable")?
        .cloud_preflight()
        .await
        .map_err(crate::structured_provider_runtime_error)
}

/// A kept stop permanently blocks commands on the old stream. Rotate only
/// that fence, then attach as on backend restart. The operation's fence is
/// stable across a retry between publishing the binding and attaching it.
pub(crate) async fn resume(
    state: &crate::ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<AgentInteractionBindingV1, Error> {
    let intent = &transition.intent;
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = &intent.source_authority
    else {
        return Err(unsupported());
    };
    if !transition.permits_target_effects()
        || !intent.keeps_source_login()
        || intent.workspace_move.is_some()
        || intent.target_interaction_profile != intent.source.interaction_profile
        || !resumable(
            binding.provider_id.as_str(),
            binding.provider_conversation_ref.as_deref(),
        )
    {
        return Err(unsupported());
    }
    let service = state.agent_conversations.service();
    // The provider may still be working. Close the disconnected local
    // turn before replacement, so Chat never retries it as unread input.
    if binding.provider_id.as_str() == "codex"
        && let Some((turn, input)) = state
            .store
            .interrupted_turn(binding)
            .await
            .map_err(|_| unavailable())?
    {
        let journal = crate::provider_timeline_journal::ProviderTimelineJournal::new(
            service.clone(),
            binding,
        )
        .await
        .map_err(|_| unavailable())?;
        codex_cloud::close_interrupted(
            &journal,
            binding,
            &turn,
            input,
            "Dure stopped while the turn was running.",
            // Somebody stopped that turn: nobody waits for its answer.
            false,
        )
        .await
        .map_err(|_| unavailable())?;
    }
    let next = rotate_binding(service, binding, transition_runtime(transition)).await?;
    state
        .structured_runtimes
        .resolve(&next.provider_id)
        .ok_or_else(unsupported)?
        .attach_existing(&intent.source, &next)
        .await
}

impl ManagedStructuredRuntimeManager<SqliteDomainStore> {
    pub(in crate::managed_structured_runtime) async fn open_cloud(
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
        // Each cloud turn keeps the account of an Agent whose start committed,
        // even once the person forgot it (#3202); a start that never committed
        // takes only a registered account, as a new Agent does.
        if self
            .store
            .agent_runtime_selection(&binding.agent_id)
            .await
            .map_err(|_| unavailable())?
            .is_none()
        {
            self.credential_profiles
                .check_launch_links(&binding.provider_id, &binding.execution_profile)
                .await
                .map_err(|failure| {
                    map_credential_error(failure.error).with_detail(failure.detail)
                })?;
        }
        let slot = self.slot(&binding).await;
        let _opening = slot.lock().await;
        if self.runtime_registry.for_stop(&binding).is_ok() {
            return Ok(binding);
        }
        let provider = &self.configuration.provider;
        let journal = crate::provider_timeline_journal::ProviderTimelineJournal::new(
            self.conversation_service.clone(),
            &binding,
        )
        .await
        .map_err(|_| unavailable())?;
        let started = journal.sequence().await != 0;
        let place = match provider.kind {
            ManagedProviderKind::Codex => Some(self.runtime_place(&binding, false, None).await),
            _ => None,
        };
        if started && provider.kind == ManagedProviderKind::Codex {
            // The slot and registry check above exclude a live client here.
            // A replacement backend cannot inherit the old exec process. Say
            // so before a missing folder can refuse the launch below, or the
            // turn would read as working until someone resumes the agent.
            if let Some((turn, input)) = self
                .store
                .interrupted_turn(&binding)
                .await
                .map_err(|_| unavailable())?
            {
                codex_cloud::close_interrupted(
                    &journal,
                    &binding,
                    &turn,
                    input,
                    dure_app::CodexCloudContactLostV1::RESTARTED,
                    // Without a client that can run nobody can ask.
                    executable(provider).is_ok() && place.as_ref().is_some_and(Result::is_ok),
                )
                .await
                .map_err(|_| unavailable())?;
            }
        }
        let codex_cwd = place.transpose()?.map(|place| place.1);
        let (_, first_message) =
            structured_prompt_identity(&plan.operation_id).ok_or_else(invalid)?;
        if !started {
            journal.start_session().await.map_err(|_| unavailable())?;
        }
        let commands: Arc<dyn crate::agent_conversation::AgentProviderCommands> =
            match provider.kind {
                ManagedProviderKind::Antigravity => Arc::new(
                    agy_cloud::Remote::new(
                        self,
                        Arc::new(journal),
                        plan.authority.project_id,
                        environment_id.ok_or_else(invalid)?,
                        first_message,
                    )
                    .await?,
                ),
                ManagedProviderKind::Codex => Arc::new(codex_cloud::CodexCloud::new(
                    executable(provider)?,
                    codex_cwd.ok_or_else(invalid)?,
                    self.credential_profiles.clone(),
                    environment_id,
                    first_message,
                    self.conversation_service.clone(),
                )),
                _ => return Err(unsupported()),
            };
        self.runtime_registry
            .register_attached(&self.conversation_service, &binding, commands)
            .await
            .map_err(|_| conflict())?;
        Ok(binding)
    }

    pub(in crate::managed_structured_runtime) async fn stop_cloud(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<StructuredStop, Error> {
        let slot = self.slot(binding).await;
        let stopping = slot.lock().await;
        if let Ok(commands) = self.runtime_registry.for_stop(binding) {
            commands.stop_client().await.map_err(|failure| {
                if binding.provider_id.as_str() == "antigravity" {
                    stop_failed()
                        .with_detail(Some(failure.detail))
                        .retaining_source()
                } else {
                    stop_failed()
                }
            })?;
        } else if binding.provider_id.as_str() == "antigravity" {
            return Err(stop_failed()
                .with_detail(Some("Remote stop is unconfirmed.".into()))
                .retaining_source());
        }
        let retired = self
            .runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime)
            .map_err(|_| stop_failed())?;
        drop(stopping);
        self.remove_empty_slot(binding, &slot).await;
        Ok(StructuredStop::cloud(retired))
    }
}
