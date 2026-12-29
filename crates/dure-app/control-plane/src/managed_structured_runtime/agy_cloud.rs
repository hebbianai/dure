//! Remote terminal adapter. A writer capability, absent from shipped builds,
//! protects the unproven screen contract independently of the cloud reader.
use super::{ManagedStructuredRuntimeConfiguration, ManagedStructuredRuntimeManager, unavailable};
use crate::agent_conversation::{
    AgentProviderCommandErrorV1 as CommandError, AgentProviderCommandFuture, AgentProviderCommands,
};
use crate::provider_credential_profile::{
    ProviderCredentialProfileRegistry, native_provider_state_environment,
};
use crate::provider_timeline_journal::{ProviderTimelineJournal, digest, now_ms, protocol_error};
use crate::provider_turn_boundary::TurnBoundary;
use dure_app::*;
use dure_app_sqlite::SqliteDomainStore;
use dure_source_control::{Budget, GitReader};
use hmux_client::ProviderStateEnvironment;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    process::Command,
    sync::Mutex,
    time::{sleep, timeout},
};

mod screen;
mod terminal;
#[cfg(test)]
mod tests;
mod turn;
use screen::lost;
use terminal::{Input, Launcher, Terminal};
use turn::{Running, Turn};

type Journal = ProviderTimelineJournal<SqliteDomainStore>;

pub(super) fn valid_project(id: &str) -> bool {
    id.len() <= 256
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'~'))
}

pub(super) async fn check(program: &Path) -> Result<(), CommandError> {
    let ok = timeout(
        Duration::from_secs(5),
        Command::new(program)
            .envs(hebbian_bounded_process::person_launch::path_override())
            .arg("--help")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .is_some_and(|out| {
        let help = String::from_utf8_lossy(&out.stdout);
        out.status.success()
            && ["--remote-agent", "--project", "--conversation", "agentview"]
                .iter()
                .all(|flag| help.contains(flag))
    });
    if ok {
        Ok(())
    } else {
        Err(CommandError::new(
            "cloud_remote_cli",
            super::cloud::diagnostic("cloud_remote_cli").unwrap(),
        ))
    }
}

fn unconfirmed() -> CommandError {
    CommandError::new(
        "agent_conversation_turn_unconfirmed",
        "Remote delivery is unconfirmed. Check the conversation before sending again.",
    )
}

fn uncertain_delivery(rows: &[AgentTimelineRowV1]) -> bool {
    rows.iter()
        .filter_map(|row| {
            let AgentTimelineItemBodyV1::ProviderEvidence {
                namespace,
                kind,
                value,
            } = &row.item.body
            else {
                return None;
            };
            if namespace != "antigravity" || kind != "cloud_delivery" {
                return None;
            }
            Some((row.cursor.sequence, value["delivery"].as_str()))
        })
        .max_by_key(|(sequence, _)| *sequence)
        .is_some_and(|(_, delivery)| delivery == Some("unconfirmed"))
}

struct ClientPlace {
    workspace: WorkspaceIdV1,
    root: PathBuf,
}

pub(super) struct Remote {
    launcher: Launcher,
    program: PathBuf,
    profiles: Arc<ProviderCredentialProfileRegistry<SqliteDomainStore>>,
    store: Arc<SqliteDomainStore>,
    project_id: ProjectIdV1,
    project: String,
    first: AgentClientMessageIdV1,
    journal: Arc<Journal>,
    active: Arc<Mutex<Option<Running>>>,
}

impl Remote {
    pub(super) async fn new(
        manager: &ManagedStructuredRuntimeManager<SqliteDomainStore>,
        journal: Arc<Journal>,
        project_id: ProjectIdV1,
        project: String,
        first: AgentClientMessageIdV1,
    ) -> Result<Self, super::Error> {
        // Reopening Work must never relaunch a task or claim the remote
        // process stopped just because this backend has no attached PTY.
        if let Some(turn) = journal
            .existing_rows()
            .await
            .map_err(|_| unavailable())?
            .active_turn
        {
            Turn {
                journal: journal.clone(),
                turn,
            }
            .evidence("unconfirmed", None)
            .await
            .map_err(|_| unavailable())?;
        }
        Ok(Self {
            launcher: Launcher::Hmux(Box::new(manager.configuration.clone())),
            program: super::cloud::executable(&manager.configuration.provider)?,
            profiles: manager.credential_profiles.clone(),
            store: manager.store.clone(),
            project_id,
            project,
            first,
            journal,
            active: Arc::default(),
        })
    }

    async fn login(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<ProviderStateEnvironment, CommandError> {
        if matches!(self.launcher, Launcher::Hmux(_))
            && !matches!(
                &binding.execution_profile,
                AgentExecutionProfileV1::CredentialReference {
                    credential_generation: Some(_),
                    ..
                }
            )
        {
            return Err(protocol_error("Choose the original remote login."));
        }
        // A turn is the Agent's own, so a forgotten account keeps serving it.
        self.profiles
            .resolve_bound(&binding.provider_id, &binding.execution_profile)
            .await
            .and_then(|profile| {
                native_provider_state_environment(&binding.provider_id, profile.as_ref())
            })
            .map_err(|e| CommandError::new(e.code(), "This remote agent needs its original login."))
    }

    async fn launch(
        &self,
        place: &ClientPlace,
        binding: &AgentInteractionBindingV1,
        turn: &Turn,
        viewer: Option<&str>,
    ) -> Result<Terminal, CommandError> {
        let mut command = vec![self.program.to_str().ok_or_else(lost)?.into()];
        if let Some(id) = viewer {
            command.extend(["agentview".into(), "--remote-agent".into(), id.into()]);
        } else {
            command.extend([
                "--remote-agent".into(),
                format!("--project={}", self.project),
            ]);
            if let Some(id) = &binding.provider_conversation_ref {
                command.push(format!("--conversation={id}"));
            }
        }
        let key = digest(&format!(
            "{}-{}-{}",
            binding.interaction_session_id,
            turn.turn.turn_id,
            viewer.is_some()
        ));
        self.launcher
            .launch(
                &place.root,
                place.workspace.as_str(),
                &key,
                command,
                self.login(binding).await?,
            )
            .await
    }

    async fn prepare(
        &self,
        binding: &AgentInteractionBindingV1,
        turn: &Turn,
    ) -> Result<Running, CommandError> {
        check(&self.program).await?;
        // Folder trust is exact. Keep the workspace identity for Hmux, but
        // both local terminals use the registered project on every turn.
        let workspace = super::agent_workspace(self.store.as_ref(), binding)
            .await
            .map_err(|_| lost())?;
        workspace.validate().map_err(|_| lost())?;
        if workspace.project_id != self.project_id {
            return Err(lost());
        }
        let record = self
            .store
            .project(&self.project_id)
            .await
            .map_err(|_| lost())?
            .ok_or_else(lost)?;
        let home = self.profiles.dure_home().to_owned();
        let (place, repo) = tokio::task::spawn_blocking(move || {
            let project = crate::project_catalog::ProjectAuthority::for_folder(
                record.project_id.to_string(),
                record.display_name,
                record.root_path,
                &home,
            )
            .map_err(|_| lost())?;
            let origin = GitReader::new(project.root(), Budget::new(Duration::from_secs(5), 32768))
                .read(&["remote", "get-url", "--all", "origin"])
                .map_err(|_| lost())?;
            let repo = super::cloud::github_repository(origin.trim()).ok_or_else(lost)?;
            let place = ClientPlace {
                workspace: workspace.workspace_id,
                root: project.root().into(),
            };
            Ok::<_, CommandError>((place, repo.to_owned()))
        })
        .await
        .map_err(|_| lost())??;
        let mut client = self.launch(&place, binding, turn, None).await?;
        let resume = binding.provider_conversation_ref.as_deref();
        let (frame, id) = stable_prompt(&mut client, &self.project, resume).await?;
        self.login(binding).await?;
        client
            .send(frame.clone(), Input::Submit("/projects".into()))
            .await?;
        let resources = client.changed(&frame).await?;
        let name = screen::resources(&resources, &self.project, &repo)?;
        client.send(resources.clone(), Input::Escape).await?;
        let prompt = client.changed(&resources).await?;
        screen::ready(&prompt, &self.project, Some(&id))?.ok_or_else(lost)?;
        let view = self.launch(&place, binding, turn, Some(&id)).await?;
        Ok(Running::new(
            client,
            view,
            self.project.clone(),
            name,
            id,
            turn.clone(),
        ))
    }

    async fn start(
        &self,
        binding: &AgentInteractionBindingV1,
        intent: &AgentStartTurnIntentV1,
    ) -> Result<Value, CommandError> {
        let mut slot = self.active.lock().await;
        let input = intent.input.trim_end_matches('\n');
        if slot.is_some()
            || !valid_project(&self.project)
            || input.trim().is_empty()
            || input.chars().any(|c| c.is_control() && c != '\n')
            || input
                .lines()
                .any(|line| line.trim_start().starts_with(['!', '/']))
            || match &binding.provider_conversation_ref {
                Some(id) => !dure_provider_adapter::exact_uuid_identity(id),
                None => intent.client_message_id != self.first,
            }
        {
            return Err(lost());
        }
        let snapshot = self.journal.existing_rows().await?;
        if uncertain_delivery(&snapshot.rows) {
            return Err(unconfirmed());
        }
        let turn = Turn {
            journal: self.journal.clone(),
            turn: snapshot
                .active_turn
                .filter(|t| {
                    t.turn_id == intent.turn_id && t.client_message_id == intent.client_message_id
                })
                .ok_or_else(lost)?,
        };
        turn.evidence("starting", None).await?;
        let ready = async {
            let mut running = self.prepare(binding, &turn).await?;
            let frame = running.verify_ready().await?;
            self.login(binding).await?;
            Ok::<_, CommandError>((running, frame))
        };
        let (mut running, frame) = match timeout(Duration::from_secs(30), ready)
            .await
            .unwrap_or_else(|_| Err(lost()))
        {
            Ok(pair) => pair,
            Err(error) => {
                turn.record_error(&error, "blocked").await;
                return Err(error);
            }
        };
        if binding.provider_conversation_ref.is_none() {
            self.journal
                .commit(vec![
                    AgentTimelineMutationV1::EstablishProviderConversation {
                        provider_conversation_ref: running.id.clone(),
                        established_at_ms: now_ms()?,
                    },
                ])
                .await?;
        }
        // From the write onward an error may mean the remote already has
        // the task. No retry, guessed result, or second conversation.
        if running
            .client
            .send(frame, Input::Submit(input.into()))
            .await
            .is_err()
        {
            turn.evidence("unconfirmed", None)
                .await
                .map_err(|_| unconfirmed())?;
            return Err(unconfirmed());
        }
        let receipt = turn.evidence("sent", Some(&running.name)).await;
        *slot = Some(running);
        Running::follow(Arc::downgrade(&self.active));
        receipt.map_err(|_| unconfirmed())?;
        Ok(json!({"delivery":"sent"}))
    }

    async fn interrupt(
        &self,
        request: Option<&AgentInterruptTurnRequestV1>,
    ) -> Result<Value, CommandError> {
        let mut slot = self.active.lock().await;
        if let Some(running) = slot.as_mut() {
            if request.is_some_and(|r| !running.matches(r)) {
                return Err(lost());
            }
            running.interrupt().await?;
            if request.is_some() {
                return Ok(json!({"interruptRequested":true}));
            }
        } else if request.is_none() {
            let snapshot = self.journal.existing_rows().await?;
            if snapshot.active_turn.is_none() && !uncertain_delivery(&snapshot.rows) {
                return Ok(Value::Null);
            }
        }
        Err(protocol_error(
            "Remote stop is unconfirmed. Check the remote conversation.",
        ))
    }
}

async fn stable_prompt(
    client: &mut Terminal,
    project: &str,
    resume: Option<&str>,
) -> Result<(String, String), CommandError> {
    let mut previous = None;
    loop {
        let frame = client.read().await?;
        let id = screen::ready(&frame, project, resume)?;
        if let Some(id) = id.as_ref()
            && previous.as_ref() == Some(id)
        {
            return Ok((frame, id.clone()));
        }
        previous = id;
        sleep(Duration::from_millis(350)).await;
    }
}

impl AgentProviderCommands for Remote {
    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(self.start(binding, intent))
    }

    fn stop_client(&self) -> AgentProviderCommandFuture<'_> {
        Box::pin(self.interrupt(None))
    }

    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a AgentPendingAnswerIntentV1,
        _: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Err(screen::owner()) })
    }

    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(self.interrupt(Some(request)))
    }
}
