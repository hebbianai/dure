//! Finding Run records by what they name: an Agent's ID or name, or the parent
//! that started them. Every start is kept, so each lookup reads its own
//! records through an index, however many starts the store holds (#4217).

use dure_app::{AgentSpawnParentV1, DomainStoreErrorV1, OperationIdV1};
use sqlx::SqliteConnection;

use crate::agent_spawn::{AgentSpawnListing, SELECTED_RECEIPTS};
use crate::error::map_sqlx;

/// A field of a Run's plan, as the indexes below hold it. SQLite uses such an
/// index only for the same expression, so both sides are written by this. A
/// record that is not JSON has no field, and refuses no write.
macro_rules! plan_field {
    ($path:literal) => {
        concat!(
            "CASE WHEN json_valid(receipt_json) THEN json_extract(receipt_json, '$.plan.",
            $path,
            "') END"
        )
    };
}

pub(crate) const CREATE_BY_PARENT_SESSION: &str = concat!(
    "CREATE INDEX IF NOT EXISTS agent_spawn_receipts_by_parent_session ON agent_spawn_receipts (",
    plan_field!("request.parent.sessionId"),
    ", ",
    plan_field!("request.parent.workspaceId"),
    ", operation_id)"
);
pub(crate) const CREATE_BY_PARENT_AGENT: &str = concat!(
    "CREATE INDEX IF NOT EXISTS agent_spawn_receipts_by_parent_agent ON agent_spawn_receipts (",
    plan_field!("request.parentAgent.agentId"),
    ", operation_id)"
);
/// The Sessions one Agent ran in.
pub(crate) const CREATE_SESSIONS_BY_AGENT: &str = "CREATE INDEX IF NOT EXISTS \
    agent_runtime_session_history_by_agent \
    ON agent_runtime_session_history (agent_id, session_id, runtime_workspace_id)";

pub(crate) const ALL: &str = "SELECT operation_id FROM agent_spawn_receipts \
    WHERE operation_id > ?1 ORDER BY operation_id LIMIT 65";

pub(crate) const CHILDREN_OF_SESSION: &str = concat!(
    "SELECT operation_id FROM agent_spawn_receipts WHERE ",
    plan_field!("request.parent.sessionId"),
    " = ?2 AND ",
    plan_field!("request.parent.workspaceId"),
    " = ?3 AND NOT EXISTS (SELECT 1 FROM agent_notice_parents WHERE active = 1 AND agent_id = planned_agent_id) AND operation_id > ?1 ORDER BY operation_id LIMIT 65"
);

/// The second half starts from the Sessions this Agent ran in, and takes a Run
/// only where no Agent but this one and the Run's own ran in its parent's.
/// Its index is named: "names no parent Agent" fits most records, and SQLite
/// would read those instead. The `+` takes the columns' text affinity away:
/// with it, SQLite can't compare them through an index of expressions.
macro_rules! children {
    ($agent:literal) => {
        concat!(
            "SELECT operation_id FROM ( \
        SELECT operation_id, planned_agent_id FROM agent_spawn_receipts WHERE ",
            plan_field!("request.parentAgent.agentId"),
            " = ",
            $agent,
            " UNION SELECT operation_id, planned_agent_id FROM agent_runtime_session_history AS mine \
        CROSS JOIN agent_spawn_receipts INDEXED BY agent_spawn_receipts_by_parent_session \
        WHERE mine.agent_id = ",
            $agent,
            " AND ",
            plan_field!("request.parent.sessionId"),
            " = +mine.session_id AND ",
            plan_field!("request.parent.workspaceId"),
            " = +mine.runtime_workspace_id AND ",
            plan_field!("request.parentAgent.agentId"),
            " IS NULL AND planned_agent_id <> ",
            $agent,
            " AND NOT EXISTS ( \
            SELECT 1 FROM agent_runtime_session_history AS other \
            WHERE other.session_id = mine.session_id \
              AND other.runtime_workspace_id = mine.runtime_workspace_id \
              AND other.agent_id NOT IN (",
            $agent,
            ", planned_agent_id)) \
    )"
        )
    };
}

pub(crate) const STARTED_BY_AGENT: &str = concat!(
    children!("?2"),
    " WHERE operation_id > ?1 ORDER BY operation_id LIMIT 65"
);
pub(crate) const CHILDREN_OF_AGENT: &str = concat!(
    children!("?2"),
    " WHERE operation_id > ?1 AND NOT EXISTS (SELECT 1 FROM agent_notice_parents WHERE active = 1 AND agent_id = planned_agent_id)
      UNION SELECT operation_id FROM agent_notice_parents AS moved
      CROSS JOIN agent_spawn_receipts ON planned_agent_id = moved.agent_id
      WHERE moved.active = 1 AND moved.parent_id = ?2 AND operation_id > ?1 ORDER BY operation_id LIMIT 65"
);
pub(crate) const CLAIM_CHILDREN: &str = children!("e.agent_id");

/// One page of a listing, in operation order, with one Run more than a page
/// shows.
pub(crate) async fn page_on(
    connection: &mut SqliteConnection,
    after: Option<&OperationIdV1>,
    listing: AgentSpawnListing<'_>,
) -> Result<Vec<String>, DomainStoreErrorV1> {
    const OPERATION: &str = "list_agent_spawn_receipts";
    // Every operation ID sorts after the empty text.
    let after = after.map_or("", OperationIdV1::as_str);
    let query = match listing {
        AgentSpawnListing::All => sqlx::query_scalar(ALL).bind(after),
        AgentSpawnListing::Selected(selector) => {
            let mut agents = crate::agent_names::agents_called_on(connection, selector).await?;
            agents.push(selector.to_owned());
            sqlx::query_scalar(SELECTED_RECEIPTS)
                .bind(after)
                .bind(selector)
                .bind(serde_json::json!(agents).to_string())
                .bind(selector.to_lowercase())
        }
        AgentSpawnListing::ChildrenOfSession(AgentSpawnParentV1 {
            session_id,
            workspace_id,
        }) => sqlx::query_scalar(CHILDREN_OF_SESSION)
            .bind(after)
            .bind(session_id.as_str())
            .bind(workspace_id.as_str()),
        AgentSpawnListing::StartedByAgent(agent_id) => sqlx::query_scalar(STARTED_BY_AGENT)
            .bind(after)
            .bind(agent_id.as_str()),
        AgentSpawnListing::ChildrenOfAgent(agent_id) => sqlx::query_scalar(CHILDREN_OF_AGENT)
            .bind(after)
            .bind(agent_id.as_str()),
    };
    query
        .fetch_all(connection)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))
}
