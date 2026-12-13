//! Maps a native runtime Session back to the Agents whose current binding
//! names it, so a client that lost its own Agent list can still select the
//! Agent of a live Session. Identity only: the Host stays the liveness
//! authority and callers re-read the Agent's runtime projection before acting.
//!
//! The answer also names the Agent whose live Chat runtime runs in that
//! Session (`chatRuntime`). No Agent binds such a Session, and its terminal
//! does not feed the conversation, so a client sends that Agent's input to
//! its conversation instead. A backend that predates the field leaves it out.
use super::*;
use crate::structured_provider_runtime::ChatRuntimeSession;

pub(super) const OPERATION: &str = "agent_runtime.native_session.resolve.v1";
const HMUX_RUNTIME_KIND: &str = "runtime.hmux";
/// A Session has one owner per exact generation; more rows are legacy
/// duplicates, reported as incomplete instead of being paged.
const MAX_SESSION_OWNERS: u32 = 8;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct NativeSessionResolveBodyV1 {
    schema_version: u16,
    session_id: String,
    #[serde(default)]
    workspace_id: Option<String>,
}

pub(super) async fn resolve(
    state: &ServiceState,
    body: NativeSessionResolveBodyV1,
) -> Result<serde_json::Value, String> {
    if body.schema_version != 1
        || !valid_token(&body.session_id)
        || body
            .workspace_id
            .as_deref()
            .is_some_and(|workspace_id| !valid_token(workspace_id))
    {
        return Err("agent_runtime_native_session_resolve_request_invalid".into());
    }
    let mut owners = session_owners(
        state,
        &body.session_id,
        body.workspace_id.as_deref(),
        MAX_SESSION_OWNERS + 1,
    )
    .await
    .ok_or_else(|| "agent_runtime_native_session_resolve_failed".to_string())?;
    let complete = owners.len() <= MAX_SESSION_OWNERS as usize;
    owners.truncate(MAX_SESSION_OWNERS as usize);
    let chat_runtime = state
        .structured_runtimes
        .session_host(ChatRuntimeSession::Named {
            session_id: &body.session_id,
            workspace_id: body.workspace_id.as_deref(),
        })
        .await;
    Ok(json!({
        "schemaVersion": 1,
        "sessionId": body.session_id,
        "workspaceId": body.workspace_id,
        "agents": owners
            .iter()
            .map(|authority| json!({
                "agentId": authority.binding.agent_id,
                "workspaceId": authority.runtime_workspace_id,
                "bindingGeneration": authority.binding.binding_generation,
            }))
            .collect::<Vec<_>>(),
        "complete": complete,
        "chatRuntime": chat_runtime,
    }))
}

/// The one Agent whose current binding names this exact Hmux Session. None
/// when no Agent or several do, or the store cannot say.
pub(crate) async fn session_agent(
    state: &ServiceState,
    session_id: &str,
    workspace_id: &str,
) -> Option<AgentIdV1> {
    let owners = session_owners(state, session_id, Some(workspace_id), 2).await?;
    let [owner] = <[_; 1]>::try_from(owners).ok()?;
    Some(owner.binding.agent_id)
}

/// The binding authorities of the Agents whose current binding names this
/// Hmux Session, at most `limit`; `None` when the store cannot say.
pub(crate) async fn session_owners(
    state: &ServiceState,
    session_id: &str,
    workspace_id: Option<&str>,
    limit: u32,
) -> Option<Vec<AgentCheckpointBindingAuthorityV1>> {
    let runtime_kind = RuntimeKindIdV1::new(HMUX_RUNTIME_KIND).ok()?;
    state
        .store
        .session_binding_authorities(&runtime_kind, session_id, workspace_id, limit)
        .await
        .ok()
}
