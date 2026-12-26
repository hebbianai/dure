//! Which Agents of this backend have an exact provider conversation as their
//! current one, so continuing it can keep the Agent that has it (#2385).
//! Answered from the store alone: no Host is asked, and nothing of the
//! conversation is returned. It is for the CLI and this computer's app; a
//! phone or a linked client can't call it.
use std::path::Path;

use dure_app::{
    AgentIdV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseStateV1, AgentSpawnParentV1,
    ProviderIdV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::{BackendDispatchError, ServiceState, valid_token};

/// Also the capability a backend that answers it declares.
pub(super) const OPERATION: &str = "agent_runtime.conversation.resolve.v1";
/// One Agent has a conversation, unless others were started on it before
/// continuing one kept its Agent. More than this are reported as incomplete.
const MAX_AGENTS: usize = 8;
/// How many Agents without a recorded conversation one answer names.
const MAX_UNRECORDED: u32 = 512;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BodyV1 {
    schema_version: u16,
    provider_id: ProviderIdV1,
    provider_conversation_ref: String,
    /// Where the conversation would go on. The answer then also names the
    /// Agents whose conversation the store doesn't know.
    #[serde(default)]
    folder: Option<FolderV1>,
}

/// A registered project's root, or a worktree of it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FolderV1 {
    project_id: String,
    #[serde(default)]
    worktree_path: Option<String>,
}

fn failed<E>(_error: E) -> BackendDispatchError {
    BackendDispatchError::from("agent_runtime_conversation_resolve_failed")
}

pub(super) async fn resolve(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let invalid =
        || BackendDispatchError::terminal("agent_runtime_conversation_resolve_request_invalid");
    let body: BodyV1 = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if body.schema_version != 1 || !valid_token(&body.provider_conversation_ref) {
        return Err(invalid());
    }
    let mut agents: Vec<Value> =
        agents_on(state, &body.provider_id, &body.provider_conversation_ref)
            .await?
            .into_iter()
            .map(|holder| {
                json!({ "agentId": holder.agent_id, "session": holder.session, "ended": holder.ended })
            })
            .collect();
    let complete = agents.len() <= MAX_AGENTS;
    agents.truncate(MAX_AGENTS);
    let mut answer = json!({ "schemaVersion": 1, "agents": agents, "complete": complete });
    if let Some(folder) = &body.folder {
        answer["unrecorded"] = unrecorded(state, &body.provider_id, folder).await?;
    }
    Ok(answer)
}

/// An Agent that has a conversation as its current one.
pub(super) struct ConversationHolder {
    pub(super) agent_id: AgentIdV1,
    /// The terminal Session it is bound to.
    session: Option<AgentSpawnParentV1>,
    /// Whether that Session was stopped.
    ended: bool,
}

/// Each Agent that has the conversation now and wasn't removed. A session
/// that exited by itself, or that went on in another conversation since, is
/// not known here: only Hmux says so, and the caller asks it before acting.
pub(super) async fn agents_on(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    provider_conversation_ref: &str,
) -> Result<Vec<ConversationHolder>, BackendDispatchError> {
    let mut agents = Vec::new();
    for agent_id in state
        .store
        .agents_recorded_on_conversation(provider_id, provider_conversation_ref)
        .await
        .map_err(failed)?
    {
        let (conversation, session, ended) =
            match read_from(&state.store, &agent_id).await.map_err(failed)? {
                // An Agent that moved between its terminal and Chat keeps a
                // record of both; only the one it runs on now counts.
                AgentRuntimeObservedV1::Stable { authority, .. } => (
                    authority.provider_conversation_ref().map(str::to_owned),
                    terminal_session(&authority),
                    false,
                ),
                AgentRuntimeObservedV1::Closed { owner, .. } if !owner.admits_successor() => {
                    continue;
                }
                AgentRuntimeObservedV1::Closed { close, .. } => (
                    close
                        .intent
                        .source_authority
                        .provider_conversation_ref()
                        .map(str::to_owned),
                    None,
                    close.state == AgentRuntimeCloseStateV1::Stopped,
                ),
                AgentRuntimeObservedV1::Transitioning { transition, .. } => (
                    transition
                        .intent
                        .provider_conversation_ref
                        .as_option()
                        .map(str::to_owned),
                    None,
                    false,
                ),
                // It has a record of the conversation, though this backend
                // can't restart it: the caller says so instead of starting
                // another Agent unasked.
                AgentRuntimeObservedV1::Unmanaged => {
                    (Some(provider_conversation_ref.to_owned()), None, false)
                }
            };
        if conversation.as_deref() == Some(provider_conversation_ref) {
            agents.push(ConversationHolder {
                agent_id,
                session,
                ended,
            });
        }
    }
    Ok(agents)
}

fn terminal_session(authority: &AgentRuntimeBindingAuthorityV1) -> Option<AgentSpawnParentV1> {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = authority else {
        return None;
    };
    Some(AgentSpawnParentV1 {
        session_id: authority.binding.session_id.clone(),
        workspace_id: authority.runtime_workspace_id.clone(),
    })
}

/// The terminal Agents whose conversation was never recorded, with the Session
/// each is bound to and whether it worked in `folder`.
async fn unrecorded(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    folder: &FolderV1,
) -> Result<Value, BackendDispatchError> {
    let folder = match &folder.worktree_path {
        Some(path) => path.clone(),
        None => crate::projects_catalog(state)
            .await
            .map_err(failed)?
            .project(&folder.project_id)
            .and_then(|project| project.root().to_str().map(str::to_owned))
            .ok_or_else(|| BackendDispatchError::terminal("backend_project_not_found"))?,
    };
    let rows: Vec<(AgentIdV1, AgentSpawnParentV1, String)> = state
        .store
        .agents_without_recorded_conversation(provider_id, &folder, MAX_UNRECORDED)
        .await
        .map_err(failed)?;
    let complete = rows.len() < MAX_UNRECORDED as usize;
    let agents: Vec<Value> = rows
        .iter()
        .map(|(agent_id, session, root)| {
            json!({
                "agentId": agent_id,
                "session": session,
                "inFolder": same_folder(root, &folder),
            })
        })
        .collect();
    Ok(json!({ "agents": agents, "complete": complete }))
}

/// Whether two recorded folders are one, also through a symbolic link such as
/// macOS's `/tmp`.
fn same_folder(left: &str, right: &str) -> bool {
    let (left, right) = (Path::new(left), Path::new(right));
    left == right
        || (left.file_name() == right.file_name()
            && left
                .canonicalize()
                .is_ok_and(|left| right.canonicalize().is_ok_and(|right| left == right)))
}
