//! What each Agent is called (#1978): its record's display name, and who gave
//! it (`agents.named_by`, `dure_app::AgentNameV1`). A name somebody gave is
//! kept when the Agent's Run or a client registers it again
//! (`records::upsert_agent`).

use dure_app::{
    AgentIdV1, AgentNameInputV1, AgentNameV1, AgentNamedByV1, AgentRenameV1, DomainStoreErrorV1,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::SqliteDomainStore;
use crate::agent_runtime_removal::PRESENT_AGENT;
use crate::error::{corrupt_identifier, corrupt_row, map_sqlx, storage};

/// Who gave the Agent its display name; NULL while nobody renamed it.
pub(crate) const ADD_NAMED_BY: &str =
    "ALTER TABLE agents ADD COLUMN named_by TEXT CHECK (named_by IN ('person', 'agent'))";

impl SqliteDomainStore {
    /// The names of those of `agent_ids` this store knows, by Agent. A removed
    /// Agent keeps its name.
    pub async fn agent_names_of(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<Vec<AgentNameV1>, DomainStoreErrorV1> {
        if agent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT agent_id, display_name, named_by FROM agents WHERE agent_id IN (",
        );
        {
            let mut ids = query.separated(", ");
            for agent_id in agent_ids {
                ids.push_bind(agent_id.as_str());
            }
        }
        query.push(") ORDER BY agent_id");
        query
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_agent_names", error))?
            .iter()
            .map(name_from_row)
            .collect()
    }

    /// The Agents somebody gave the name `name`, at most `limit`, by Agent. A
    /// handle nobody gave is found by the Run that started its Agent instead.
    pub async fn agents_given_name(
        &self,
        name: &AgentNameInputV1,
        limit: usize,
    ) -> Result<Vec<AgentNameV1>, DomainStoreErrorV1> {
        sqlx::query(
            "SELECT agent_id, display_name, named_by FROM agents \
            WHERE display_name = ?1 AND named_by IS NOT NULL ORDER BY agent_id LIMIT ?2",
        )
        .bind(name.as_str())
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agents_given_name", error))?
        .iter()
        .map(name_from_row)
        .collect()
    }

    /// Gives the Agent `name`, as `by` asks. A name a person gave is kept
    /// when an agent asks. An `initial` rename, a person's name a client kept
    /// from before, is kept out only by a name a person gave here. An Agent
    /// this store does not know, or whose removal finished, is refused as not
    /// found.
    pub async fn rename_agent(
        &self,
        agent_id: &AgentIdV1,
        name: &AgentNameInputV1,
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
            return Err(DomainStoreErrorV1::NotFound {
                entity: "agent",
                id: agent_id.as_str().to_owned(),
            });
        }
        let held = name_from_row(
            &sqlx::query("SELECT agent_id, display_name, named_by FROM agents WHERE agent_id = ?1")
                .bind(agent_id.as_str())
                .fetch_one(&mut *transaction)
                .await
                .map_err(|error| map_sqlx(OPERATION, error))?,
        )?;
        if held.named_by == Some(AgentNamedByV1::Person) {
            if by == AgentNamedByV1::Agent {
                return Ok(AgentRenameV1::NamedByPerson(held));
            }
            if initial {
                return Ok(AgentRenameV1::Renamed {
                    name: held,
                    changed: false,
                });
            }
        }
        let renamed = AgentNameV1 {
            agent_id: agent_id.clone(),
            name: name.as_str().to_owned(),
            named_by: Some(by),
        };
        let changed = renamed != held;
        if changed {
            sqlx::query("UPDATE agents SET display_name = ?2, named_by = ?3 WHERE agent_id = ?1")
                .bind(agent_id.as_str())
                .bind(&renamed.name)
                .bind(by.as_str())
                .execute(&mut *transaction)
                .await
                .map_err(|error| map_sqlx(OPERATION, error))?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        Ok(AgentRenameV1::Renamed {
            name: renamed,
            changed,
        })
    }
}

fn name_from_row(row: &SqliteRow) -> Result<AgentNameV1, DomainStoreErrorV1> {
    let column = |error| corrupt_row("agents", error);
    let named_by: Option<String> = row.try_get("named_by").map_err(column)?;
    Ok(AgentNameV1 {
        agent_id: AgentIdV1::new(row.try_get::<String, _>("agent_id").map_err(column)?)
            .map_err(|error| corrupt_identifier("named agent", error))?,
        name: row.try_get("display_name").map_err(column)?,
        named_by: named_by
            .map(|value| {
                AgentNamedByV1::parse(&value).ok_or_else(|| {
                    storage(
                        "corrupt_row",
                        format!("stored agents.named_by is invalid: {value:?}"),
                    )
                })
            })
            .transpose()?,
    })
}

#[cfg(test)]
#[path = "agent_name_tests.rs"]
mod tests;
