use super::*;
pub(crate) mod push_request;
pub(crate) mod repository;
use dure_app::{
    AgentCloudResultV1, AgentIdV1, AgentSpawnJournalReceiptV1, AgentSpawnJournalStore,
    AgentSpawnWorktreePolicyV1, structured_prompt_identity,
};

pub(crate) const TASK_LIMIT: &str = "Codex Cloud can't take more tasks on this login right now.";

pub(crate) async fn environments(
    provider: &ProviderIdV1,
    directory: &std::path::Path,
) -> Option<Vec<serde_json::Value>> {
    match provider.as_str() {
        "codex" => codex_cloud::catalog::list(directory).await,
        _ => None,
    }
}

/// The branch a cloud agent's changes are pushed to, the same for its whole
/// conversation.
pub(crate) fn result_branch(binding: &AgentInteractionBindingV1) -> String {
    let session = crate::provider_timeline_journal::digest(binding.interaction_session_id.as_str());
    format!("{}/dure-{}", binding.provider_id.as_str(), &session[..20])
}

/// Brings that branch into the project at `directory` if it is at `commit`,
/// and says where the changes are.
pub(crate) async fn bring_result(
    directory: &std::path::Path,
    branch: &str,
    commit: &str,
) -> AgentCloudResultV1 {
    let state = crate::workspace_git::bring_branch(directory, branch, commit).await;
    AgentCloudResultV1 {
        branch: branch.to_owned(),
        commit: commit.to_owned(),
        state,
    }
}

/// The code a cloud refusal is recorded under. Local providers use the bare
/// limit codes for their own words.
pub(crate) fn named(code: &str) -> &str {
    match code {
        "usage_limit" => "cloud_usage_limit",
        "rate_limit" => "cloud_rate_limit",
        code => code,
    }
}

/// Whether `provider` can stop a turn it runs in the cloud.
pub(crate) fn stops(provider: &ProviderIdV1) -> bool {
    match provider.as_str() {
        "claude" => crate::claude_structured_runtime::cloud::STOPS,
        _ => true,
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

fn supports_cloud(capabilities: &[String]) -> bool {
    ["agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1"]
        .iter()
        .all(|required| capabilities.iter().any(|cap| cap == required))
}

pub(crate) fn validate(
    provider: &ProviderIdV1,
    environment_id: Option<&str>,
) -> Result<(), String> {
    validate_for(
        provider.as_str(),
        environment_id,
        crate::control_plane_build_identity::capabilities(),
    )
}

fn validate_for(
    provider: &str,
    environment_id: Option<&str>,
    capabilities: &[String],
) -> Result<(), String> {
    if !supports_cloud(capabilities) {
        return Err("cloud_runtime_unsupported".into());
    }
    let supports = |writer: &str| capabilities.iter().any(|cap| cap == writer);
    match provider {
        "antigravity" if !supports("agent_spawn.cloud_antigravity.v1") => {
            Err("cloud_runtime_unsupported".into())
        }
        "antigravity" if environment_id.is_some_and(agy_cloud::valid_project) => Ok(()),
        "codex" if environment_id.is_none_or(codex_cloud::valid_environment) => Ok(()),
        // Refusal harm (access): an unresolved remote project fell back to a machine default.
        "codex" | "antigravity" => Err("cloud_environment_invalid".into()),
        "claude" if supports("agent_spawn.cloud_claude.v1") && environment_id.is_none() => Ok(()),
        _ => Err("cloud_runtime_unsupported".into()),
    }
}

pub(super) fn executable(provider: &ManagedProviderExecutable) -> Result<PathBuf, Error> {
    provider.current().map_err(|_| {
        let code = match provider.kind {
            ManagedProviderKind::Antigravity => "cloud_remote_cli",
            _ => "cloud_cli_missing",
        };
        error(ErrorKind::RuntimeUnavailable, code).with_detail(diagnostic(code).map(str::to_owned))
    })
}

pub(super) async fn preflight(provider: &ManagedProviderExecutable) -> Result<(), Error> {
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

#[cfg(test)]
#[test]
fn cloud_writes_require_a_reader_and_writer() {
    assert!(!supports_cloud(&["agent_spawn.cloud_reader.v1".into()]));
    assert!(!supports_cloud(&["agent_spawn.cloud.v1".into()]));
    assert!(supports_cloud(
        crate::control_plane_build_identity::capabilities()
    ));
}

#[cfg(test)]
#[test]
fn remote_cloud_requires_a_distinct_unadvertised_writer_and_project() {
    let mut caps = crate::control_plane_build_identity::capabilities().to_vec();
    assert_eq!(
        validate_for("antigravity", Some("project_a"), &caps),
        Err("cloud_runtime_unsupported".into())
    );
    caps.push("agent_spawn.cloud_antigravity.v1".into());
    for id in [
        None,
        Some(""),
        Some("--help"),
        Some("Project Name"),
        Some("https://example.com"),
    ] {
        assert_eq!(
            validate_for("antigravity", id, &caps).unwrap_err(),
            "cloud_environment_invalid"
        );
    }
    assert!(validate_for("antigravity", Some("project_a"), &caps).is_ok());
    assert!(validate_for("codex", Some("project_a"), &caps).is_err());
    caps.retain(|cap| cap != "agent_spawn.cloud_reader.v1");
    assert!(validate_for("antigravity", Some("project_a"), &caps).is_err());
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

// Only IDs the cloud command can follow up on. Antigravity's remote
// writer isn't shipped. OpenCode and Pi have no cloud adapter.
fn resumable(provider: &str, thread: Option<&str>) -> bool {
    match (provider, thread) {
        ("codex", Some(id)) => dure_provider_adapter::exact_uuid_identity(id),
        ("claude", Some(id)) => crate::claude_structured_runtime::cloud::valid_session(id),
        _ => false,
    }
}

#[cfg(test)]
#[test]
fn cloud_resume_requires_a_thread_the_provider_can_continue() {
    let thread = "889433a9-049b-4b5a-af2f-8a8be49e0a34";
    assert!(resumable("codex", Some(thread)));
    assert!(resumable("claude", Some("cse_existing")));
    assert!(!resumable("antigravity", Some(thread)));
    assert!(!resumable("codex", None));
    assert!(!resumable("codex", Some("cse_existing")));
    assert!(!resumable("claude", Some(thread)));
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
        .resolve_bound(provider, &source.execution_profile)
        .await
        .map_err(|error| error.code().to_owned())?;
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

    pub(super) async fn stop_cloud(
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
        self.runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime)
            .map_err(|_| stop_failed())?;
        drop(stopping);
        self.remove_empty_slot(binding, &slot).await;
        Ok(StructuredStop::new(ManagedStopOutcome::Stopped, None))
    }
}

pub(crate) fn github_repository(origin: &str) -> Option<&str> {
    let name = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| origin.strip_prefix(prefix))?
    .trim_end_matches('/');
    let name = name.strip_suffix(".git").unwrap_or(name);
    valid_github_name(name).then_some(name)
}

pub(crate) fn valid_github_name(name: &str) -> bool {
    let Some((owner, repo)) = name.split_once('/') else {
        return false;
    };
    [owner, repo].into_iter().all(|s| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    })
}
