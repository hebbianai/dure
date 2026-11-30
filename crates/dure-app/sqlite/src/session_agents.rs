//! The Agents this store recorded on an exact runtime Session, at any time.
//!
//! An Agent outlives its Sessions: a rehost, an account or interface switch
//! and a restart each replace the Session and keep the Agent. The store keeps
//! those replacements in four journals, and each names the Agent beside the
//! Session it ran in: the current binding, the Agent's latest native rehost
//! (source and target), every runtime transition's source and committed
//! target, and each Run's planned launch Session. Reading all four names the
//! Agent a replaced Session belonged to for as long as one of them still
//! mentions it. Nothing is inferred from Session or workspace names.
use dure_app::{AgentIdV1, AgentSpawnParentV1, DomainStoreErrorV1};
use sqlx::SqlitePool;

use crate::error::{corrupt_identifier, map_sqlx, serialization};

/// Every (Session, workspace, Agent) a journal records for one of the
/// requested Sessions. A Session is matched with its runtime workspace, the
/// way Hmux identifies it. A structured transition end names no Session, so
/// its JSON path reads NULL and never matches.
const RECORDED_SESSION_AGENTS: &str = r#"
    WITH wanted(session_id, workspace_id) AS (
        SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]')
        FROM json_each(?1)
    ),
    recorded(session_id, workspace_id, agent_id) AS (
        SELECT session_id, runtime_workspace_id, agent_id
        FROM agent_checkpoint_binding_authorities
        UNION
        SELECT source_session_id, source_workspace_id, agent_id
        FROM agent_runtime_native_rehost_receipts
        UNION
        SELECT session_id, workspace_id, agent_id
        FROM agent_runtime_native_rehost_receipts
        UNION
        SELECT json_extract(record_json, '$.intent.sourceAuthority.authority.binding.sessionId'),
               json_extract(record_json, '$.intent.sourceAuthority.authority.runtimeWorkspaceId'),
               agent_id
        FROM agent_runtime_transitions
        UNION
        SELECT json_extract(record_json, '$.targetAuthority.authority.binding.sessionId'),
               json_extract(record_json, '$.targetAuthority.authority.runtimeWorkspaceId'),
               agent_id
        FROM agent_runtime_transitions
        WHERE state = 'committed'
        UNION
        SELECT json_extract(receipt_json, '$.plan.launch.sessionId'),
               json_extract(receipt_json, '$.plan.workspaceId'),
               json_extract(receipt_json, '$.plan.agentId')
        FROM agent_spawn_receipts
    )
    SELECT DISTINCT recorded.session_id, recorded.workspace_id, recorded.agent_id
    FROM recorded
    JOIN wanted
      ON recorded.session_id = wanted.session_id
     AND recorded.workspace_id = wanted.workspace_id
    ORDER BY recorded.session_id, recorded.workspace_id, recorded.agent_id
"#;

/// Each Agent a journal records on one of these exact Sessions, as
/// `(Session, Agent)` pairs. A Session no journal mentions has no pair; one
/// several Agents ran in has a pair for each, and the caller decides what
/// that means.
pub(crate) async fn recorded_agents(
    pool: &SqlitePool,
    sessions: &[AgentSpawnParentV1],
) -> Result<Vec<(AgentSpawnParentV1, AgentIdV1)>, DomainStoreErrorV1> {
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let wanted = serde_json::to_string(
        &sessions
            .iter()
            .map(|session| [&session.session_id, &session.workspace_id])
            .collect::<Vec<_>>(),
    )
    .map_err(|error| serialization("recorded Session list", error))?;
    let rows: Vec<(String, String, String)> = sqlx::query_as(RECORDED_SESSION_AGENTS)
        .bind(wanted)
        .fetch_all(pool)
        .await
        .map_err(|error| map_sqlx("read_recorded_session_agents", error))?;
    rows.into_iter()
        .map(|(session_id, workspace_id, agent_id)| {
            let agent_id = AgentIdV1::new(agent_id)
                .map_err(|error| corrupt_identifier("recorded Session agent_id", error))?;
            Ok((
                AgentSpawnParentV1 {
                    session_id,
                    workspace_id,
                },
                agent_id,
            ))
        })
        .collect()
}
