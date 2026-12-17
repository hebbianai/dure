//! Which Agents of this backend have an exact provider conversation as their
//! current one, so continuing it can keep the Agent that has it (#2385).
//! Answered from the store alone: no Host is asked, and nothing of the
//! conversation is returned. It is for the CLI and this computer's app; a
//! phone or a linked client can't call it.
use std::path::Path;

use dure_app::{AgentIdV1, AgentRuntimeCloseStateV1, ProviderIdV1};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::{BackendDispatchError, ServiceState, valid_token};

/// Also the capability a backend that answers it declares.
pub(super) const OPERATION: &str = "agent_runtime.conversation.resolve.v1";
/// One Agent has a conversation, unless others were started on it before
/// continuing one kept its Agent. More than this are reported as incomplete.
const MAX_AGENTS: usize = 8;
/// How many Agents without a recorded conversation one answer looks at.
const MAX_UNRECORDED: u32 = 512;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BodyV1 {
    schema_version: u16,
    provider_id: ProviderIdV1,
    provider_conversation_ref: String,
    /// Where the conversation would go on. The answer then also names the
    /// Agents that worked there and may have it.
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

/// Each Agent that has the conversation now and wasn't removed, with whether
/// its session was stopped. A session that exited by itself is not known here:
/// only its Host says so, and the caller asks it before acting.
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
    let mut agents = Vec::new();
    for agent_id in state
        .store
        .agents_recorded_on_conversation(&body.provider_id, &body.provider_conversation_ref)
        .await
        .map_err(failed)?
    {
        match last_conversation(state, &agent_id).await? {
            // It has a record of the conversation, though this backend can't
            // restart it: the caller says so instead of starting another
            // Agent unasked.
            Last::Unknown => agents.push(json!({ "agentId": agent_id, "ended": false })),
            // An Agent that moved between its terminal and Chat keeps a record
            // of both; only the one it runs on now counts.
            Last::Known {
                conversation,
                ended,
            } if conversation.as_deref() == Some(body.provider_conversation_ref.as_str()) => {
                agents.push(json!({ "agentId": agent_id, "ended": ended }));
            }
            Last::Known { .. } | Last::Removed => {}
        }
    }
    let complete = agents.len() <= MAX_AGENTS;
    agents.truncate(MAX_AGENTS);
    let mut answer = json!({ "schemaVersion": 1, "agents": agents, "complete": complete });
    if let Some(folder) = &body.folder {
        answer["unrecorded"] = unrecorded(state, &body.provider_id, folder).await?;
    }
    Ok(answer)
}

/// What the store knows an Agent ran last.
enum Last {
    Removed,
    /// This backend has no runtime of it.
    Unknown,
    Known {
        conversation: Option<String>,
        ended: bool,
    },
}

async fn last_conversation(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Last, BackendDispatchError> {
    Ok(
        match read_from(&state.store, agent_id).await.map_err(failed)? {
            AgentRuntimeObservedV1::Stable { authority, .. } => Last::Known {
                conversation: authority.provider_conversation_ref().map(str::to_owned),
                ended: false,
            },
            AgentRuntimeObservedV1::Closed { owner, .. } if !owner.admits_successor() => {
                Last::Removed
            }
            AgentRuntimeObservedV1::Closed { close, .. } => Last::Known {
                conversation: close
                    .intent
                    .source_authority
                    .provider_conversation_ref()
                    .map(str::to_owned),
                ended: close.state == AgentRuntimeCloseStateV1::Stopped,
            },
            AgentRuntimeObservedV1::Transitioning { transition, .. } => Last::Known {
                conversation: transition
                    .intent
                    .provider_conversation_ref
                    .as_option()
                    .map(str::to_owned),
                ended: false,
            },
            AgentRuntimeObservedV1::Unmanaged => Last::Unknown,
        },
    )
}

/// The terminal Agents whose conversation was never recorded: those that
/// worked in `folder`, by ID, and how many (up to the query's limit) worked
/// elsewhere. Claude keeps a conversation per folder, so the first are the
/// ones that may have it.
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
    let rows = state
        .store
        .agents_without_recorded_conversation(provider_id, &folder, MAX_UNRECORDED)
        .await
        .map_err(failed)?;
    let (mut here, mut elsewhere) = (Vec::new(), 0);
    for (agent_id, root) in rows {
        if same_folder(&root, &folder) {
            here.push(agent_id);
        } else {
            elsewhere += 1;
        }
    }
    let complete = here.len() <= MAX_AGENTS;
    let mut agents = Vec::new();
    for agent_id in here.into_iter().take(MAX_AGENTS) {
        if let Last::Known {
            conversation: None,
            ended,
        } = last_conversation(state, &agent_id).await?
        {
            agents.push(json!({ "agentId": agent_id, "ended": ended }));
        }
    }
    Ok(json!({ "agents": agents, "complete": complete, "elsewhere": elsewhere }))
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
