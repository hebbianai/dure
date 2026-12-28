//! The name in plain words somebody gave an Agent (#1978), and who. Its
//! display name stays the one it is registered and addressed by: link
//! delivery and the client outbox take it as a token.

use dure_app::{
    AgentIdV1, AgentNameInputV1, AgentNamedByV1, AgentRenameV1, DomainStoreErrorV1, ProjectIdV1,
    ProviderIdV1, agent_name_key, is_agent_bootstrap_project,
};
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::SqliteDomainStore;
use crate::agent_runtime_removal::{PRESENT_AGENT, completed_removal_predicate};
use crate::error::{corrupt_identifier, corrupt_row, map_sqlx};

/// NULL while nobody named the Agent.
pub(crate) const ADD_GIVEN_NAME: &str = "ALTER TABLE agents ADD COLUMN given_name TEXT";
pub(crate) const ADD_NAMED_BY: &str =
    "ALTER TABLE agents ADD COLUMN named_by TEXT CHECK (named_by IN ('person', 'agent'))";
/// Named Agents in `agent_id` order, covering `(agent_id, given_name)` so
/// name lookups and occupied-name reads touch only named rows (#4890).
pub(crate) const CREATE_GIVEN_NAME_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    agents_given_name_idx ON agents (agent_id, given_name) WHERE given_name IS NOT NULL";

pub(crate) const OCCUPIED_AGENT_NAMES_SQL: &str = concat!(
    "WITH names AS (",
    " SELECT agent_id, display_name AS name FROM agents",
    " UNION ALL SELECT agent_id, given_name AS name",
    " FROM agents INDEXED BY agents_given_name_idx",
    " WHERE given_name IS NOT NULL",
    " UNION ALL SELECT planned_agent_id, planned_agent_name",
    " FROM agent_spawn_receipts INDEXED BY agent_spawn_receipts_state_agent_name_idx",
    " WHERE planned_agent_name IS NOT NULL",
    ") ",
    "SELECT DISTINCT name FROM names WHERE NOT EXISTS (",
    " SELECT 1 FROM agent_runtime_closes AS closed",
    " INDEXED BY agent_runtime_closes_completed_removal_idx",
    " WHERE closed.agent_id = names.agent_id AND ",
    completed_removal_predicate!("closed.removal_json"),
    ") AND agent_id NOT IN (",
    " SELECT planned_agent_id",
    " FROM agent_spawn_receipts INDEXED BY agent_spawn_receipts_state_agent_name_idx",
    " WHERE state = 'failed' AND planned_agent_id IS NOT NULL",
    ")"
);

pub(crate) const AGENTS_CALLED_SQL: &str = concat!(
    "SELECT agent_id, given_name FROM agents INDEXED BY agents_given_name_idx ",
    "WHERE given_name IS NOT NULL ",
    "AND NOT EXISTS (SELECT 1 FROM agents AS exact WHERE exact.agent_id = ?1) ",
    "AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closed ",
    "INDEXED BY agent_runtime_closes_completed_removal_idx ",
    "WHERE closed.agent_id = agents.agent_id AND ",
    completed_removal_predicate!("closed.removal_json"),
    ")"
);

/// What an Agent runs on, and for which project.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentOriginV1 {
    pub agent_id: AgentIdV1,
    pub provider_id: ProviderIdV1,
    /// None for one in a folder of its own, or in a project nobody named.
    pub project_name: Option<String>,
}

impl SqliteDomainStore {
    /// Live Agent names and names reserved by admitted Runs. The latter
    /// closes the gap before a launch materializes its Agent record.
    pub async fn occupied_agent_names(
        &self,
    ) -> Result<std::collections::BTreeSet<String>, DomainStoreErrorV1> {
        let rows: Vec<String> = sqlx::query_scalar(OCCUPIED_AGENT_NAMES_SQL)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_names", error))?;
        Ok(rows.into_iter().collect())
    }

    /// Those of `agent_ids` this store knows, each with the name somebody
    /// gave it, if anybody did.
    pub async fn given_agent_names(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<Vec<(AgentIdV1, Option<String>)>, DomainStoreErrorV1> {
        if agent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT agent_id, given_name FROM agents WHERE agent_id IN (",
        );
        {
            let mut ids = query.separated(", ");
            for agent_id in agent_ids {
                ids.push_bind(agent_id.as_str());
            }
        }
        query.push(")");
        let rows = query
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_given_agent_names", error))?;
        rows.iter()
            .map(|row| {
                let column = |error| corrupt_row("agents", error);
                let agent_id =
                    AgentIdV1::new(row.try_get::<String, _>("agent_id").map_err(column)?)
                        .map_err(|error| corrupt_identifier("named agent", error))?;
                Ok((agent_id, row.try_get("given_name").map_err(column)?))
            })
            .collect()
    }

    /// Those of `agent_ids` this store has a record of, each with its
    /// provider and its project's name. A removed Agent keeps its record.
    pub async fn agent_origins(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<Vec<AgentOriginV1>, DomainStoreErrorV1> {
        if agent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT agents.agent_id, agents.provider_id, \
             projects.project_id, projects.display_name \
             FROM agents JOIN workspaces USING (workspace_id) JOIN projects USING (project_id) \
             WHERE agents.agent_id IN (",
        );
        {
            let mut ids = query.separated(", ");
            for agent_id in agent_ids {
                ids.push_bind(agent_id.as_str());
            }
        }
        query.push(")");
        let rows = query
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_origins", error))?;
        rows.iter()
            .map(|row| {
                let text = |column: &str| {
                    row.try_get::<String, _>(column)
                        .map_err(|error| corrupt_row("agents", error))
                };
                let project = ProjectIdV1::new(text("project_id")?)
                    .map_err(|error| corrupt_identifier("project", error))?;
                Ok(AgentOriginV1 {
                    agent_id: AgentIdV1::new(text("agent_id")?)
                        .map_err(|error| corrupt_identifier("agent", error))?,
                    provider_id: ProviderIdV1::new(text("provider_id")?)
                        .map_err(|error| corrupt_identifier("agent provider", error))?,
                    // A folder of the agent's own is no project of anyone's:
                    // its record goes by the agent's ID. A bootstrap project's
                    // name is a runtime workspace ID.
                    project_name: (project.as_str() != text("agent_id")?
                        && !is_agent_bootstrap_project(&project))
                    .then(|| text("display_name"))
                    .transpose()?,
                })
            })
            .collect()
    }

    /// Gives the Agent `name`, as `by` asks, or takes the given one back
    /// (None). An agent's leaves one a person gave, and an `initial` one any
    /// that is held: both are judged in the write's own transaction, so a
    /// rename at the same moment stands. One its Run has yet to register is
    /// registered under the name. An Agent this store does not know, or whose
    /// removal finished, is not found.
    pub async fn rename_agent(
        &self,
        agent_id: &AgentIdV1,
        name: Option<&AgentNameInputV1>,
        by: AgentNamedByV1,
        initial: bool,
    ) -> Result<AgentRenameV1, DomainStoreErrorV1> {
        const OPERATION: &str = "rename_agent";
        let mut transaction = self.begin_immediate_with_retry(OPERATION).await?;
        let present: bool = sqlx::query_scalar(PRESENT_AGENT)
            .bind(agent_id.as_str())
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        if !present {
            let planned = crate::agent_start_names::name_planned_on(
                &mut transaction,
                agent_id,
                name,
                by,
                initial,
            )
            .await?;
            transaction
                .commit()
                .await
                .map_err(|error| map_sqlx(OPERATION, error))?;
            return planned.ok_or_else(|| DomainStoreErrorV1::NotFound {
                entity: "agent",
                id: agent_id.as_str().to_owned(),
            });
        }
        let (held, held_by): (Option<String>, Option<String>) =
            sqlx::query_as("SELECT given_name, named_by FROM agents WHERE agent_id = ?1")
                .bind(agent_id.as_str())
                .fetch_one(&mut *transaction)
                .await
                .map_err(|error| map_sqlx(OPERATION, error))?;
        let held_by = held_by.as_deref();
        if initial && held.is_some() {
            return Ok(AgentRenameV1::Named);
        }
        if by == AgentNamedByV1::Agent && held_by == Some(AgentNamedByV1::Person.as_str()) {
            return Ok(AgentRenameV1::NamedByPerson);
        }
        // A person giving an agent's words again only takes them over.
        let name = name.map(AgentNameInputV1::as_str);
        let by = name.map(|_| by.as_str());
        let changed = held.as_deref() != name;
        if changed || held_by != by {
            // `updated_at_ms` stays the registration's: upsert refuses a
            // registration older than it.
            sqlx::query("UPDATE agents SET given_name = ?2, named_by = ?3 WHERE agent_id = ?1")
                .bind(agent_id.as_str())
                .bind(name)
                .bind(by)
                .execute(&mut *transaction)
                .await
                .map_err(|error| map_sqlx(OPERATION, error))?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        Ok(AgentRenameV1::Renamed { changed })
    }
}

/// The present Agents whose given name is `words`, as people type names. None
/// when `words` is an Agent's own ID: that Agent is the one meant.
pub(crate) async fn agents_called_on(
    connection: &mut sqlx::SqliteConnection,
    words: &str,
) -> Result<Vec<String>, DomainStoreErrorV1> {
    let named: Vec<(String, String)> = sqlx::query_as(AGENTS_CALLED_SQL)
        .bind(words)
        .fetch_all(connection)
        .await
        .map_err(|error| map_sqlx("read_agents_called", error))?;
    let key = agent_name_key(words);
    Ok(named
        .into_iter()
        .filter(|(_, name)| agent_name_key(name) == key)
        .map(|(agent_id, _)| agent_id)
        .collect())
}

#[cfg(test)]
#[path = "agent_name_tests.rs"]
mod tests;
