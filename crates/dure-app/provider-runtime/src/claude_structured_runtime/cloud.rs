//! Claude's hosted sessions have a send receipt but no CLI event stream.
//! Keep the binding in the normal timeline and observe results on GitHub.
use super::{ClaudeStructuredOpenRequestV1, ClaudeStructuredRuntimeManager, open};
use crate::agent_conversation::{
    AgentProviderCommandErrorV1 as CommandError, AgentProviderCommandFuture, AgentProviderCommands,
};
use crate::managed_structured_runtime::cloud as destination;
use crate::provider_credential_profile::{
    ProviderCredentialProfileRegistry, native_provider_state_environment,
};
use crate::provider_timeline_journal::{ProviderTimelineJournal, digest, now_ms};
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1 as Kind, StructuredProviderRuntimeErrorV1 as Error,
    StructuredStop, claude_error,
};
use dure_app::*;
use dure_app_sqlite::SqliteDomainStore;
use dure_source_control::forge::Forge;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::Mutex;

mod cli;
mod github;
mod monitor;

pub(crate) use cli::valid_session;
use monitor::{Monitor, Watch};
type Journal = ProviderTimelineJournal<SqliteDomainStore>;

/// Whether the project can go to Claude's cloud as it is.
pub async fn checkout(cwd: &std::path::Path) -> Result<(), CommandError> {
    github::verify(cwd, &Forge::on_path(), "main")
        .await
        .map(|_| ())
}

/// Claude sends nothing from a folder it doesn't trust. For a start that nobody
/// can be asked about in Dure; any other waits for the person's answer.
pub async fn trusted(
    cwd: &std::path::Path,
    profile: Option<&std::path::Path>,
) -> Result<(), CommandError> {
    let directory = cwd.to_path_buf();
    let home = profile
        .map(std::path::Path::to_path_buf)
        .or_else(|| std::env::var_os(crate::person_home::VARIABLE).map(PathBuf::from))
        .filter(|path| path.is_absolute())
        .ok_or_else(|| failure("cloud_claude_trust"))?;
    // Use the selected login's recorded decision without preparing its profile
    // or writing trust. Claude still makes the final check on launch.
    if !matches!(
        tokio::task::spawn_blocking(move || dure_provider_profile::workspace_trusted(
            "claude", &home, &directory
        ))
        .await,
        Ok(Some(Ok(true)))
    ) {
        return Err(failure("cloud_claude_trust"));
    }
    Ok(())
}

pub fn diagnostic(code: &str) -> Option<&'static str> {
    Some(match code {
        "cloud_claude_missing" => "Install Claude Code on the backend to use Claude’s cloud.",
        "cloud_claude_old" => "Update Claude Code to a version with cloud sessions and follow-ups.",
        "cloud_claude_checkout" => {
            "Use a clean checkout of main matching GitHub, with no unpublished commits on other branches or tags."
        }
        "cloud_claude_github" => {
            "Check that GitHub CLI can read this repository and its pull requests."
        }
        "cloud_claude_trust" => {
            "Claude doesn't trust this folder, and Dure couldn't ask you about it. Start a Claude agent in this folder, not in the cloud, and answer whether to trust it. Then start the cloud agent again."
        }
        "cloud_claude_login" => "Sign in to Claude Code with a login that can use cloud sessions.",
        "cloud_claude_terminal" => "Could not start Claude Code in a terminal on this backend.",
        "cloud_claude_session" => {
            "This cloud session could not be resumed. Check Claude before sending again."
        }
        "cloud_claude_stop" => "Open Claude to stop this cloud session.",
        _ => return None,
    })
}

fn failure(code: &str) -> CommandError {
    CommandError::new(
        code,
        diagnostic(code).unwrap_or("Claude’s cloud is unavailable."),
    )
}

fn unconfirmed() -> CommandError {
    // Claude queues each send separately even when its receipt is lost.
    CommandError::new(
        AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
        "Claude did not confirm delivery. Check Claude before sending again.",
    )
}

fn unavailable() -> Error {
    Error::new(Kind::RuntimeUnavailable, "cloud_runtime_unsupported")
}
fn conflict() -> Error {
    claude_error(super::ClaudeStructuredRuntimeErrorV1::RuntimeConflict)
}
fn program() -> Result<PathBuf, Error> {
    crate::resolve_provider_executable("claude")
        .map_err(|_| Error::new(Kind::RuntimeUnavailable, "cloud_claude_missing"))
}

pub(crate) async fn preflight() -> Result<(), Error> {
    cli::check(&program()?).await.map_err(|error| {
        Error::new(Kind::RuntimeUnavailable, error.code).with_detail(Some(error.detail))
    })
}

impl ClaudeStructuredRuntimeManager<SqliteDomainStore> {
    pub(crate) async fn cloud_run(
        &self,
        agent: &AgentIdV1,
    ) -> Result<Option<AgentSpawnJournalReceiptV1>, Error> {
        destination::run(&self.store, agent).await
    }

    pub(crate) async fn require_local(&self, agent: &AgentIdV1) -> Result<(), Error> {
        destination::require_local(&self.store, agent).await
    }

    pub(crate) async fn open_cloud(
        &self,
        request: ClaudeStructuredOpenRequestV1,
        run: AgentSpawnJournalReceiptV1,
    ) -> Result<AgentInteractionBindingV1, Error> {
        if request.execution_profile != run.plan.request.execution_profile
            || request.agent_id != run.plan.agent_id
            || self
                .store
                .session_binding(&request.agent_id)
                .await
                .map_err(|_| unavailable())?
                .is_some()
        {
            return Err(conflict());
        }
        let binding = match self
            .conversation_service
            .binding_for_agent(&request.agent_id)
            .await
            .map_err(|_| unavailable())?
        {
            Some(binding)
                if binding.continues_provider_conversation(
                    request.provider_conversation_ref.as_deref(),
                ) =>
            {
                binding
            }
            None if request.provider_conversation_ref.is_none() => {
                let agent = self
                    .store
                    .agent(&request.agent_id)
                    .await
                    .map_err(|_| unavailable())?
                    .ok_or_else(conflict)?;
                self.ready_for_cloud(&agent, &request.execution_profile)
                    .await?;
                let proposed =
                    open::initial_binding(&agent, &request, &self.configuration.backend_generation)
                        .map_err(claude_error)?;
                self.conversation_service
                    .create(&proposed)
                    .await
                    .map_err(|_| conflict())?
            }
            _ => return Err(conflict()),
        };
        self.attach_cloud(binding, run).await
    }

    /// Whether Claude would send the project now. It can have changed since the
    /// start was planned, above all while the start waited for the person's
    /// answer about its folder. Once the conversation is recorded, its first
    /// message can't be sent again.
    pub(super) async fn ready_for_cloud(
        &self,
        agent: &AgentRecordV1,
        profile: &AgentExecutionProfileV1,
    ) -> Result<(), Error> {
        self.registered_login(&agent.provider_id, profile).await?;
        let workspace = self
            .store
            .workspace(&agent.workspace_id)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(conflict)?;
        let cwd = std::path::Path::new(&workspace.root_path);
        let trusted = self
            .credential_profiles
            .workspace_trusted(&agent.provider_id, profile, cwd)
            .await;
        let ready = if trusted == Ok(true) {
            checkout(cwd).await
        } else {
            Err(failure("cloud_claude_trust"))
        };
        ready.map_err(|error| {
            Error::new(Kind::RuntimeUnavailable, error.code).with_detail(Some(error.detail))
        })
    }

    async fn registered_login(
        &self,
        provider: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
    ) -> Result<(), Error> {
        self.credential_profiles
            .check_launch_links(provider, profile)
            .await
            .map_err(|failure| {
                claude_error(super::map_credential_error(failure.error)).with_detail(failure.detail)
            })
    }

    pub(crate) async fn attach_cloud(
        &self,
        binding: AgentInteractionBindingV1,
        run: AgentSpawnJournalReceiptV1,
    ) -> Result<AgentInteractionBindingV1, Error> {
        let plan = run.plan;
        let AgentSpawnWorktreePolicyV1::Cloud { environment_id } = plan.request.worktree else {
            return Err(conflict());
        };
        destination::validate(&binding.provider_id, environment_id.as_deref())
            .map_err(|_| unavailable())?;
        if binding.provider_id.as_str() != "claude"
            || binding.provider_id != plan.request.provider_id
            || binding.agent_id != plan.agent_id
            || binding.execution_profile != plan.request.execution_profile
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
            self.registered_login(&binding.provider_id, &binding.execution_profile)
                .await?;
        }
        let slot = self
            .slots
            .lock()
            .await
            .entry(binding.interaction_session_id.clone())
            .or_default()
            .clone();
        let opening = slot.lock().await;
        let context = self
            .runtime_context(&binding.interaction_session_id)
            .await
            .map_err(claude_error)?
            .ok_or_else(conflict)?;
        if opening.is_some() || !binding.same_runtime_authority(&context.binding) {
            return Err(conflict());
        }
        let binding = context.binding;
        if self.host.runtime_registry.for_stop(&binding).is_ok() {
            return Ok(binding);
        }
        let (_, first_message) =
            structured_prompt_identity(&plan.operation_id).ok_or_else(conflict)?;
        let journal = Journal::new(self.conversation_service.clone(), &binding)
            .await
            .map_err(|_| unavailable())?;
        if journal.sequence().await == 0 {
            journal.start_session().await.map_err(|_| unavailable())?;
        }
        let mut monitor = Monitor::new(journal, context.cwd, Forge::on_path(), &binding);
        monitor.restore(&binding).await.map_err(|_| unavailable())?;
        let commands = ClaudeCloud {
            profiles: self.credential_profiles.clone(),
            first_message,
            program: program()?,
            monitor: Mutex::new(monitor),
        };
        self.host
            .runtime_registry
            .register_attached(&self.conversation_service, &binding, Arc::new(commands))
            .await
            .map_err(|error| match error {
                crate::agent_conversation_api::AgentConversationApiErrorV1::Conflict => conflict(),
                _ => unavailable(),
            })?;
        Ok(binding)
    }

    pub(crate) async fn stop_cloud(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<StructuredStop, Error> {
        let journal = Journal::new(self.conversation_service.clone(), binding)
            .await
            .map_err(|_| unavailable())?;
        if journal
            .existing_rows()
            .await
            .map_err(|_| unavailable())?
            .active_turn
            .is_some()
        {
            return Err(Error::new(Kind::StopFailed, "cloud_claude_stop")
                .with_detail(Some(failure("cloud_claude_stop").detail))
                .retaining_source());
        }
        let retired = self
            .host
            .runtime_registry
            .retire(&binding.interaction_session_id, &binding.runtime)
            .map_err(|_| conflict())?;
        Ok(StructuredStop::cloud(retired))
    }
}

/// Dure sees nothing of a hosted session but its push, and takes that for the
/// end of the turn.
const PUSH_ONCE: &str =
    "When you push, do it once, after the work for every message you have by then is done.";

/// Claude's hosted sessions take no Stop.
pub(crate) const STOPS: bool = false;

struct ClaudeCloud {
    profiles: Arc<ProviderCredentialProfileRegistry<SqliteDomainStore>>,
    program: PathBuf,
    first_message: AgentClientMessageIdV1,
    monitor: Mutex<Monitor>,
}

impl ClaudeCloud {
    async fn command(&self, binding: &AgentInteractionBindingV1) -> Result<Command, CommandError> {
        // A turn is the Agent's own, so a forgotten account keeps serving it.
        let login = self
            .profiles
            .resolve_bound_to_start(&binding.provider_id, &binding.execution_profile)
            .await
            .and_then(|profile| {
                native_provider_state_environment(&binding.provider_id, profile.as_ref())
                    .map_err(Into::into)
            })
            .map_err(|failure| {
                CommandError::new(
                    failure.error.code(),
                    failure
                        .changeable_by_others()
                        .unwrap_or("This agent needs its original Claude login."),
                )
            })?;
        let mut command = Command::new(&self.program);
        command.envs(hebbian_bounded_process::person_launch::path_override());
        command.envs(login.values());
        for key in std::env::vars_os()
            .map(|(key, _)| key)
            .filter(|key| key.to_string_lossy().starts_with("GIT_"))
        {
            command.env_remove(key);
        }
        for key in login.removals() {
            command.env_remove(key);
        }
        for key in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "CCR_FORCE_BUNDLE",
        ] {
            command.env_remove(key);
        }
        command.env("DISABLE_AUTOUPDATER", "1").args([
            "--setting-sources",
            "project",
            "--strict-mcp-config",
        ]);
        Ok(command)
    }

    async fn deliver(
        &self,
        binding: &AgentInteractionBindingV1,
        intent: &AgentStartTurnIntentV1,
        starting: bool,
    ) -> Result<Value, CommandError> {
        let mut monitor = self.monitor.lock().await;
        let _sending = monitor.gate.clone().lock_owned().await;
        let mut command = self.command(binding).await?;
        command.current_dir(&monitor.cwd);
        cli::check(&self.program)
            .await
            .map_err(CommandError::never_sent)?;
        let mut added = None;
        let (id, watch, delivery) = match binding.provider_conversation_ref.as_deref() {
            None if self.first_message == intent.client_message_id => {
                let repository = github::verify(&monitor.cwd, &monitor.forge, &monitor.branch)
                    .await
                    .map_err(CommandError::never_sent)?;
                let watch = Watch::start(repository.clone());
                let repository = destination::repository::named(
                    &monitor.cwd,
                    &monitor.forge,
                    repository,
                    destination::repository::Purpose::Launch,
                )
                .await;
                // The person's lasting yes was given for Codex Cloud alone.
                let asked = destination::push_request::push_request(
                    &monitor.branch,
                    &repository,
                    false,
                    &binding.provider_id,
                );
                let prompt = format!("{} {PUSH_ONCE}\n\n{}", asked.text, intent.input);
                let id = match cli::launch(command, &prompt).await {
                    Err(error) if error.code == AGENT_INPUT_UNCONFIRMED_ERROR_CODE => {
                        // Claude may have it all the same, with what Dure added.
                        let _ = monitor.asked(intent, asked.added).await;
                        return Err(error);
                    }
                    id => id?,
                };
                added = Some(asked.added);
                (id, watch, "sent")
            }
            Some(id) if cli::valid_session(id) => {
                let watch = monitor.before_followup().await?;
                if starting {
                    monitor.watching(intent, &watch).await?;
                }
                cli::send(command, id, &intent.input).await?;
                (id.to_owned(), watch, "queued")
            }
            _ => return Err(failure("cloud_claude_session")),
        };
        monitor
            .sent(intent, &id, watch, delivery, added)
            .await
            .map_err(|_| unconfirmed())?;
        Ok(
            json!({"delivery":delivery,"url":format!("https://claude.ai/code/{id}"),"stop":"Open Claude to stop this cloud session."}),
        )
    }
}

impl AgentProviderCommands for ClaudeCloud {
    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(self.deliver(binding, intent, true))
    }
    fn steers(&self) -> bool {
        true
    }
    fn queues_steers(&self) -> bool {
        true
    }
    fn steer_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(self.deliver(binding, intent, false))
    }
    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a AgentPendingAnswerIntentV1,
        _: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async {
            Err(CommandError::new(
                "cloud_claude_approval",
                "Open Claude to answer this request.",
            ))
        })
    }
    fn stops(&self) -> bool {
        STOPS
    }
    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Err(failure("cloud_claude_stop")) })
    }
}

#[cfg(test)]
mod tests;
