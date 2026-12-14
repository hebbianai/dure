//! This backend's running agents that no screen placed, named for the hub's
//! seats (`dure_phone_hub::seats`, #1246).
//!
//! A terminal agent is found by the Hmux session its current binding names
//! (`agent_runtime_session_lookup`), a chat agent by its id. Each is
//! described from this backend's records: the name its Run was given, its
//! project, and who manages it (`agent_manager`).

use super::chats::BackendChats;
use crate::ServiceState;
use crate::agent_manager::{self, RowManager};
use crate::agent_runtime_session_lookup::session_agent;
use crate::project_catalog::repository_folder;
use dure_app::{AgentIdV1, DomainStore as _, WorkspaceIdV1, is_agent_bootstrap_project};
use dure_phone_hub::host::UnplacedAgents;
use dure_phone_hub::layout::ChatAgent;
use dure_phone_hub::seats::{self, SessionKey, UnplacedAgent};
use std::path::Path;
use std::time::Duration;

impl UnplacedAgents for BackendChats {
    fn find(
        &self,
        sessions: &[SessionKey],
        chats: &[ChatAgent],
        within: Duration,
    ) -> Vec<UnplacedAgent> {
        let Ok(backend) = self.backend() else {
            return Vec::new();
        };
        self.wait(within, unplaced(&backend, sessions, chats))
            .unwrap_or_default()
    }
}

/// The agents among `sessions` and `chats`, oldest first, as the desktop
/// lists the agents it has not opened in the order they were added.
async fn unplaced(
    backend: &ServiceState,
    sessions: &[SessionKey],
    chats: &[ChatAgent],
) -> Vec<UnplacedAgent> {
    let mut agents = Vec::new();
    for session in sessions {
        if let Some(agent_id) =
            session_agent(backend, &session.session_id, &session.workspace_id).await
        {
            agents.push((session.session_id.clone(), agent_id));
        }
    }
    agents.extend(chats.iter().filter_map(|agent| {
        Some((
            agent.agent_id.clone(),
            AgentIdV1::new(&agent.agent_id).ok()?,
        ))
    }));
    let mut described = Vec::new();
    for (key, agent_id) in agents {
        if let Some(agent) = describe(backend, key, &agent_id).await {
            described.push(agent);
        }
    }
    described.sort_by(|(left, left_agent), (right, right_agent)| {
        left.cmp(right)
            .then_with(|| left_agent.agent_id.cmp(&right_agent.agent_id))
    });
    described.into_iter().map(|(_, agent)| agent).collect()
}

/// `agent_id` as its row names it, with when it was added, or nothing when
/// its record cannot be read.
async fn describe(
    backend: &ServiceState,
    key: String,
    agent_id: &AgentIdV1,
) -> Option<(i64, UnplacedAgent)> {
    let agent = backend.store.agent(agent_id).await.ok()??;
    let project = project_name(backend, &agent.workspace_id).await;
    // A manager that cannot be read now leaves the row at the top level; the
    // next list asks again.
    let manager = agent_manager::row_manager_of(&backend.store, agent_id)
        .await
        .ok()
        .flatten()
        .map(|manager| match manager {
            RowManager::Agent(manager) => seats::RowManager::Agent(manager.to_string()),
            RowManager::Session(session) => seats::RowManager::Session(session),
        });
    Some((
        agent.created_at_ms,
        UnplacedAgent {
            key,
            agent_id: agent_id.to_string(),
            title: agent.display_name,
            project,
            provider: agent.provider_id.as_str().to_string(),
            manager,
        },
    ))
}

/// The name of the project a workspace belongs to. A bootstrap project's
/// name is a runtime workspace id nobody chose, and its folder is that of the
/// first agent made there, often a worktree. So such a workspace, like one
/// whose project cannot be read, is named by the folder of the repository it
/// is checked out from, or by its own when it is none.
pub(super) async fn project_name(backend: &ServiceState, workspace_id: &WorkspaceIdV1) -> String {
    let Ok(Some(workspace)) = backend.store.workspace(workspace_id).await else {
        return String::new();
    };
    match backend.store.project(&workspace.project_id).await {
        Ok(Some(project)) if !is_agent_bootstrap_project(&project.project_id) => {
            project.display_name
        }
        _ => {
            let folder = Path::new(&workspace.root_path);
            repository_folder(folder)
                .as_deref()
                .unwrap_or(folder)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        }
    }
}
