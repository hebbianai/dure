//! Durable, versioned per-Run scope cards (`agent_scope.v1`).
//!
//! Reads (`agent_scope.get`, `agent_scope.history`) are open to the owner, the
//! agent itself (including when `agentId` is omitted), and peer agents. Writes
//! (`agent_scope.put`) are owner-only and require optimistic concurrency and an
//! idempotency key.

use dure_app::{
    AGENT_SCOPE_DEFAULT_HISTORY_LIMIT, AGENT_SCOPE_MAX_HISTORY_LIMIT,
    AGENT_SCOPE_SCHEMA_VERSION_V1, AgentIdV1, AgentScopePutRequestV1, AgentScopeQuoteInputV1,
    AgentScopeStore, AgentScopeWriterV1, DomainStoreErrorV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_runtime_session_lookup::session_owners;
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::{BackendDispatchError, ServiceState, agent_process, now_ms};

pub(crate) const GET_OPERATION: &str = "agent_scope.get";
pub(crate) const HISTORY_OPERATION: &str = "agent_scope.history";
pub(crate) const PUT_OPERATION: &str = "agent_scope.put";

// Refusal harm (access): letting an agent rewrite its own or a peer's scope card would grant itself authority or remove owner limits.
const OWNER_ONLY_CODE: &str = "agent_scope_owner_only";
const OWNER_ONLY_MESSAGE: &str = "Only the owner can edit a Run's scope card. Agents may read their own and peer scope cards, but cannot modify them.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetBodyV1 {
    schema_version: u16,
    #[serde(default)]
    agent_id: Option<AgentIdV1>,
    #[serde(default)]
    revision: Option<u64>,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HistoryBodyV1 {
    schema_version: u16,
    #[serde(default)]
    agent_id: Option<AgentIdV1>,
    #[serde(default)]
    before_revision: Option<u64>,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    expected_revision: u64,
    idempotency_key: String,
    objective: String,
    #[serde(default)]
    may_decide: Vec<String>,
    #[serde(default)]
    must_not_do: Vec<String>,
    #[serde(default)]
    owner_quotes: Vec<AgentScopeQuoteInputV1>,
    #[serde(default)]
    change_note: Option<String>,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
    #[serde(default)]
    by: Option<AgentScopeWriterV1>,
}

fn invalid_request() -> BackendDispatchError {
    BackendDispatchError::terminal("backend_request_invalid")
}

fn owner_only() -> BackendDispatchError {
    BackendDispatchError::terminal(OWNER_ONLY_CODE).with_message(OWNER_ONLY_MESSAGE)
}

async fn resolve_read_agent_id(
    state: &ServiceState,
    explicit: Option<AgentIdV1>,
    caller: Option<CallerAgentClaimV1>,
    peer: Option<&agent_process::Peer>,
) -> Result<AgentIdV1, BackendDispatchError> {
    if let Some(agent_id) = explicit {
        return Ok(agent_id);
    }
    if let Some(claim) = caller {
        if !claim.is_valid() {
            return Err(invalid_request());
        }
        if let Some(agent_id) = claim.agent(state).await {
            return Ok(agent_id);
        }
    }
    if let Some(peer) = peer
        && let Some(agent_id) = agent_process::calling_agent(state, peer).await
    {
        return Ok(agent_id);
    }
    Err(invalid_request().with_message("Specify agentId, or run from inside an agent session."))
}

async fn caller_is_agent(
    state: &ServiceState,
    writer: AgentScopeWriterV1,
    by: Option<AgentScopeWriterV1>,
    caller: Option<&CallerAgentClaimV1>,
    peer: Option<&agent_process::Peer>,
) -> bool {
    if writer == AgentScopeWriterV1::Agent || by == Some(AgentScopeWriterV1::Agent) {
        return true;
    }
    if let Some(claim) = caller {
        if claim.agent_id.is_some() {
            return true;
        }
        if let Some(session) = &claim.session {
            // Fail closed if the session has any current or historical agent
            // binding or if the store cannot confirm it is a plain shell.
            match session_owners(state, &session.session_id, Some(&session.workspace_id), 1).await {
                Some(owners) if owners.is_empty() => {}
                _ => return true,
            }
            match state
                .store
                .recorded_session_agents(std::slice::from_ref(session))
                .await
            {
                Ok(recorded) if recorded.is_empty() => {}
                _ => return true,
            }
        }
    }
    match peer {
        Some(peer) => !matches!(
            agent_process::is_live_agent_session_descendant(state, &peer.0).await,
            Ok(false)
        ),
        // On Unix, single-request local socket connections supply a verified
        // peer process; refuse persistent/unverified connections so an agent
        // cannot bypass the OS ancestry check. Windows named pipes do not yet
        // report peer identity and rely on the route/claim checks above.
        None => cfg!(unix),
    }
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
    writer: AgentScopeWriterV1,
    peer: Option<&agent_process::Peer>,
) -> Result<Value, BackendDispatchError> {
    match operation {
        GET_OPERATION => {
            let request: GetBodyV1 =
                serde_json::from_value(body.clone()).map_err(|_| invalid_request())?;
            if request.schema_version != AGENT_SCOPE_SCHEMA_VERSION_V1 {
                return Err(invalid_request());
            }
            if request.revision == Some(0) {
                return Err(invalid_request());
            }
            let agent_id =
                resolve_read_agent_id(state, request.agent_id, request.caller, peer).await?;
            let scope = state
                .store
                .agent_scope(&agent_id, request.revision)
                .await
                .map_err(|_| BackendDispatchError::from("agent_scope_store_failed"))?;
            Ok(json!({
                "schemaVersion": AGENT_SCOPE_SCHEMA_VERSION_V1,
                "agentId": agent_id,
                "scope": scope,
            }))
        }
        HISTORY_OPERATION => {
            let request: HistoryBodyV1 =
                serde_json::from_value(body.clone()).map_err(|_| invalid_request())?;
            if request.schema_version != AGENT_SCOPE_SCHEMA_VERSION_V1 {
                return Err(invalid_request());
            }
            let limit = request.limit.unwrap_or(AGENT_SCOPE_DEFAULT_HISTORY_LIMIT);
            if limit == 0 || limit > AGENT_SCOPE_MAX_HISTORY_LIMIT {
                return Err(invalid_request());
            }
            if request.before_revision == Some(0) {
                return Err(invalid_request());
            }
            let agent_id =
                resolve_read_agent_id(state, request.agent_id, request.caller, peer).await?;
            let page = state
                .store
                .agent_scope_history(&agent_id, request.before_revision, limit)
                .await
                .map_err(|error| match error {
                    DomainStoreErrorV1::InvalidRecord { field, reason } => {
                        invalid_request().with_message(&format!("{field}: {reason}"))
                    }
                    _ => BackendDispatchError::from("agent_scope_store_failed"),
                })?;
            serde_json::to_value(page)
                .map_err(|_| BackendDispatchError::from("agent_scope_store_failed"))
        }
        PUT_OPERATION => {
            if writer == AgentScopeWriterV1::Agent {
                return Err(owner_only());
            }
            let request: PutBodyV1 =
                serde_json::from_value(body.clone()).map_err(|_| invalid_request())?;
            if request
                .caller
                .as_ref()
                .is_some_and(|caller| !caller.is_valid())
            {
                return Err(invalid_request());
            }
            if caller_is_agent(state, writer, request.by, request.caller.as_ref(), peer).await {
                return Err(owner_only());
            }
            let put = AgentScopePutRequestV1 {
                schema_version: request.schema_version,
                agent_id: request.agent_id,
                expected_revision: request.expected_revision,
                idempotency_key: request.idempotency_key,
                objective: request.objective,
                may_decide: request.may_decide,
                must_not_do: request.must_not_do,
                owner_quotes: request.owner_quotes,
                change_note: request.change_note,
            };
            let observed_at_ms =
                now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
            let scope = state
                .store
                .put_agent_scope(&put, observed_at_ms)
                .await
                .map_err(|error| match error {
                    DomainStoreErrorV1::IdentityConflict { .. } => {
                        BackendDispatchError::terminal("request_conflict").with_message(
                            "The scope card changed before this edit was saved. Read the latest revision and try again.",
                        )
                    }
                    DomainStoreErrorV1::IdempotencyConflict { .. } => {
                        BackendDispatchError::terminal("idempotency_conflict").with_message(
                            "That idempotency key was already used with a different scope card.",
                        )
                    }
                    DomainStoreErrorV1::InvalidRecord { field, reason } => {
                        invalid_request().with_message(&format!("{field}: {reason}"))
                    }
                    _ => BackendDispatchError::from("agent_scope_store_failed"),
                })?;
            Ok(json!({
                "schemaVersion": AGENT_SCOPE_SCHEMA_VERSION_V1,
                "scope": scope,
            }))
        }
        _ => Err(invalid_request()),
    }
}
