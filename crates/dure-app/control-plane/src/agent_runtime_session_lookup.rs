//! Maps a native runtime Session back to the Agents whose current binding
//! names it, so a client that lost its own Agent list can still select the
//! Agent of a live Session. Identity only: the Host stays the liveness
//! authority and callers re-read the Agent's runtime projection before acting.
use super::*;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_unwaited};
use dure_app::{AgentRuntimeBindingAuthorityV1, AgentSpawnJournalStore as _};
use futures_util::{StreamExt as _, stream};

pub(super) const OPERATION: &str = "agent_runtime.native_session.resolve.v1";
pub(super) const LIST_OPERATION: &str = "agent_runtime.native_session.list";
/// As many Sessions as one listing request names; a longer listing asks again.
const MAX_LISTED_SESSIONS: usize = 256;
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
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NativeSessionListBodyV1 {
    schema_version: u16,
    session_ids: Vec<String>,
}

/// The Agents that run in each of these Sessions, with the name of each one's
/// Run and the account it runs on, for a listing that would otherwise ask
/// several times for every row (#4264). A Session is left out when the store
/// cannot say. It waits for no operation on an Agent; the runtime generation
/// tells a caller whether an answer is about the Session it sees.
pub(super) async fn list(
    state: &ServiceState,
    body: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let body: NativeSessionListBodyV1 = serde_json::from_value(body.clone())
        .ok()
        .filter(|body: &NativeSessionListBodyV1| {
            body.schema_version == 1 && body.session_ids.len() <= MAX_LISTED_SESSIONS
        })
        .ok_or("agent_runtime_native_session_resolve_request_invalid")?;
    let sessions: Vec<_> = stream::iter(body.session_ids)
        .map(|session_id| listed_session(state, session_id))
        .buffered(8)
        .filter_map(std::future::ready)
        .collect()
        .await;
    Ok(json!({ "schemaVersion": 1, "sessions": sessions }))
}

async fn listed_session(state: &ServiceState, session_id: String) -> Option<serde_json::Value> {
    if !valid_token(&session_id) {
        return None;
    }
    let mut agents = Vec::new();
    for owner in session_owners(state, &session_id, None, MAX_SESSION_OWNERS).await? {
        let agent_id = owner.binding.agent_id;
        let (observed, _) = read_unwaited(state, &agent_id).await.ok()?;
        let AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } = observed
        else {
            continue;
        };
        let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = *authority else {
            continue;
        };
        if authority.binding.session_id != session_id {
            continue;
        }
        // An Agent the app launched has no Run record; its ID names it.
        let run = state.store.agent_spawn_receipt_by_agent_id(&agent_id).await;
        agents.push(json!({
            "agentId": agent_id,
            "name": run.ok().flatten().map(|run| run.plan.request.agent_name),
            "workspaceId": authority.runtime_workspace_id,
            "executionProfile": selection.execution_profile,
            "credentialReferenceId": authority.binding.credential_reference_id,
            "generation": {
                "runnerPrincipal": authority.runner_principal,
                "runnerInstance": authority.runner_instance,
                "channelEpoch": authority.channel_epoch,
                "hostInstanceId": authority.host_instance_id,
                "terminalEpoch": authority.terminal_epoch,
            },
        }));
    }
    Some(json!({ "sessionId": session_id, "agents": agents }))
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
