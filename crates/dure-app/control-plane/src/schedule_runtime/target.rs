//! What a schedule does when it is due, as a client names and reads it: a
//! template for the agent it starts, or a prompt for an agent that exists
//! (#3508). A client from before the second accepts only a schedule with a
//! template, so the capability a request names decides which schedules it
//! reads and saves.
use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentSpawnEffortSelectionV1,
    AgentSpawnInteractionPreferenceV1, AgentSpawnModelSelectionV1, AgentSpawnPermissionModeV1,
    DomainStore, ProjectIdV1, ProviderIdV1, ScheduleAgentPromptV1, ScheduleTargetV1,
};

use super::*;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_unwaited};
use crate::{valid_project_id, valid_project_path};

/// A schedule that sends its prompt to an agent that exists.
pub(crate) const AGENT_TARGET_CAPABILITY: &str = "schedule.agent_target_v1";

/// What a client that can't read a schedule's target is told about it.
const TARGET_UNREADABLE: &str = "schedule_agent_target_unsupported";

/// This backend has no such agent, or never ran it: it has nowhere to take a
/// prompt.
pub(super) const AGENT_NOT_FOUND: &str = "schedule_agent_not_found";

/// The agent was ended or removed. A schedule never starts it again (#3249).
pub(super) const AGENT_ENDED: &str = "schedule_agent_ended";

/// The schedules a request's client reads and saves. One that names
/// [`AGENT_TARGET_CAPABILITY`] knows every target. Any other accepts only a
/// schedule with a template: it lists the schedules it can read, and is
/// refused by name on one it can't.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ScheduleForm {
    agent_targets: bool,
    pub(super) progress: bool,
    removal_pause: bool,
    pub(super) cleanup: bool,
    pub(super) account_keeps: bool,
}

impl ScheduleForm {
    pub(crate) fn of(required_capabilities: &[String]) -> Self {
        Self {
            account_keeps: required_capabilities
                .iter()
                .any(|name| name == dure_app::ACCOUNT_KEEPS_CAPABILITY_V1),
            cleanup: required_capabilities
                .iter()
                .any(|name| name == "schedule.cleanup_v1"),
            removal_pause: required_capabilities
                .iter()
                .any(|name| name == "schedule.removal_pause_v1"),
            progress: required_capabilities
                .iter()
                .any(|name| name == "schedule.progress_v1"),
            agent_targets: required_capabilities
                .iter()
                .any(|capability| capability == AGENT_TARGET_CAPABILITY),
        }
    }

    pub(super) fn reads(self, target: &ScheduleTargetV1) -> bool {
        self.agent_targets || target.run_template().is_some()
    }

    // Older CLIs accept exactly the keys they know on both records.
    pub(super) fn schedule(self, mut record: ScheduleRecordV1) -> ScheduleRecordV1 {
        if !self.progress {
            record.auto_pause = None;
        }
        if !self.removal_pause {
            record.paused_by_removal = false;
        }
        record
    }

    pub(super) async fn occurrences(
        self,
        state: &ServiceState,
        records: &[ScheduleOccurrenceRecordV2],
        include_runtime: bool,
    ) -> Value {
        observation::occurrences(state, records, include_runtime, self).await
    }

    /// Whether this client reads the occurrence: one of a schedule it reads.
    pub(super) fn reads_occurrence(self, occurrence: &ScheduleOccurrenceRecordV2) -> bool {
        self.agent_targets || occurrence.agent_id.is_none()
    }

    /// Refuses an occurrence this client can't read.
    pub(super) fn occurrence(
        self,
        occurrence: &ScheduleOccurrenceRecordV2,
    ) -> Result<(), BackendDispatchError> {
        if self.reads_occurrence(occurrence) {
            Ok(())
        } else {
            Err(TARGET_UNREADABLE.into())
        }
    }

    /// The schedule, for a client that reads its target.
    pub(super) fn read(
        self,
        schedule: ScheduleRecordV1,
    ) -> Result<ScheduleRecordV1, BackendDispatchError> {
        if self.reads(&schedule.target) {
            Ok(self.schedule(schedule))
        } else {
            Err(TARGET_UNREADABLE.into())
        }
    }
}

/// Refuses, before anything changes, a request about one schedule whose
/// answer would carry a target its client can't read. An ID that names no
/// schedule is the request's own to refuse.
pub(super) async fn readable(
    state: &ServiceState,
    form: ScheduleForm,
    schedule_id: &ScheduleIdV1,
) -> Result<(), BackendDispatchError> {
    let schedule = state.store.schedule(schedule_id).await;
    match schedule.map_err(schedule_store_error)? {
        Some(schedule) => form.read(schedule).map(drop),
        None => Ok(()),
    }
}

/// A schedule's target as a client names it: [`ScheduleTargetV1`], with a
/// new agent's project as an ID or a path.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum IncomingTarget {
    RunTemplate(IncomingRunTemplate),
    AgentPrompt(ScheduleAgentPromptV1),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct IncomingRunTemplate {
    #[serde(default)]
    project_id: Option<ProjectIdV1>,
    #[serde(default)]
    project_path: Option<String>,
    provider_id: ProviderIdV1,
    prompt: String,
    #[serde(default)]
    model: Option<AgentSpawnModelSelectionV1>,
    #[serde(default)]
    effort: Option<AgentSpawnEffortSelectionV1>,
    #[serde(default)]
    permission_mode: Option<AgentSpawnPermissionModeV1>,
    #[serde(default = "crate::default_agent_execution_profile")]
    execution_profile: AgentExecutionProfileV1,
    #[serde(default)]
    worktree: ScheduleWorkspacePolicyV1,
    #[serde(default)]
    interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
}

impl IncomingTarget {
    /// The target the schedule keeps, or why it can't have this one.
    pub(super) async fn resolve(
        self,
        state: &ServiceState,
        form: ScheduleForm,
        enabled: bool,
    ) -> Result<ScheduleTargetV1, BackendDispatchError> {
        match self {
            Self::RunTemplate(template) => run_template(state, template)
                .await
                .map(ScheduleTargetV1::RunTemplate),
            // Only a client that reads such a schedule saves one.
            Self::AgentPrompt(_) if !form.agent_targets => Err("schedule_request_invalid".into()),
            Self::AgentPrompt(agent) => {
                // A schedule that is off sends nothing: one whose agent has
                // ended is still saved, such as under another name.
                if enabled {
                    takes_prompts(state, &agent.agent_id).await?;
                }
                Ok(ScheduleTargetV1::AgentPrompt(agent))
            }
        }
    }
}

/// The template a schedule keeps for the agents it starts: the client's, with
/// its project as this backend registered it.
async fn run_template(
    state: &ServiceState,
    template: IncomingRunTemplate,
) -> Result<ScheduleRunTemplateV1, BackendDispatchError> {
    if template.project_id.is_some() == template.project_path.is_some()
        || template
            .project_id
            .as_ref()
            .is_some_and(|project_id| !valid_project_id(project_id.as_str()))
        || template
            .project_path
            .as_deref()
            .is_some_and(|path| !valid_project_path(path))
    {
        return Err("schedule_request_invalid".into());
    }
    let catalog = projects_catalog(state)
        .await
        .map_err(BackendDispatchError::from)?;
    let project = template
        .project_path
        .as_deref()
        .map_or_else(
            || {
                template
                    .project_id
                    .as_ref()
                    .and_then(|project_id| catalog.project(project_id.as_str()))
            },
            |path| catalog.project_for_path(path),
        )
        .ok_or_else(|| BackendDispatchError::from("schedule_project_not_found"))?;
    Ok(ScheduleRunTemplateV1 {
        project_id: ProjectIdV1::new(project.projection().id.clone())
            .map_err(|_| BackendDispatchError::from("schedule_request_invalid"))?,
        provider_id: template.provider_id,
        prompt: template.prompt,
        model: template.model,
        effort: template.effort,
        permission_mode: template.permission_mode,
        execution_profile: template.execution_profile,
        worktree: template.worktree,
        interaction_preference: template.interaction_preference,
    })
}

/// Refuses an agent a schedule could never send to ([`AGENT_NOT_FOUND`],
/// [`AGENT_ENDED`]): when the schedule is saved, and each time it is due.
/// Only a stop that happened ended the agent: one that was asked for can
/// still be refused, and the agent runs on.
pub(super) async fn takes_prompts(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<(), BackendDispatchError> {
    let known = state.store.agent(agent_id).await;
    if known.map_err(schedule_store_error)?.is_none() {
        return Err(AGENT_NOT_FOUND.into());
    }
    match read_unwaited(state, agent_id).await? {
        (ended, _) if ended.is_stopped() => Err(AGENT_ENDED.into()),
        // Not one that is still being started.
        (AgentRuntimeObservedV1::Unmanaged, false) => Err(AGENT_NOT_FOUND.into()),
        _ => Ok(()),
    }
}
