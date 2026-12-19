//! Whether the person muted each Agent's alerts (#2247), one row per Agent
//! anybody set it for, also when it is now off (`dure_app::AgentMuteV1`). The
//! row of an Agent whose removal finished is deleted with it, and it takes none
//! after that.

use dure_app::{AgentIdV1, AgentMuteV1, AgentMuteWriteV1, DomainStoreErrorV1};
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_runtime_removal::PRESENT_AGENT;
use crate::error::{corrupt_identifier, map_sqlx};

pub(crate) const CREATE_MUTES: &str = r#"
CREATE TABLE IF NOT EXISTS agent_mutes (
    agent_id TEXT PRIMARY KEY NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    muted INTEGER NOT NULL CHECK (muted IN (0, 1))
)
"#;

impl SqliteDomainStore {
    /// Every Agent anybody set this for, by Agent.
    pub async fn agent_mutes(&self) -> Result<Vec<AgentMuteV1>, DomainStoreErrorV1> {
        rows(
            sqlx::query("SELECT agent_id, muted FROM agent_mutes ORDER BY agent_id")
                .fetch_all(&self.pool)
                .await,
        )
    }

    /// Those of `agent_ids` that anybody set this for, by Agent.
    pub async fn agent_mutes_of(
        &self,
        agent_ids: &[AgentIdV1],
    ) -> Result<Vec<AgentMuteV1>, DomainStoreErrorV1> {
        if agent_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT agent_id, muted FROM agent_mutes WHERE agent_id IN (",
        );
        {
            let mut ids = query.separated(", ");
            for agent_id in agent_ids {
                ids.push_bind(agent_id.as_str());
            }
        }
        query.push(") ORDER BY agent_id");
        rows(query.build().fetch_all(&self.pool).await)
    }

    /// Sets `mute`. An `initial` one, which a client kept from
    /// before, sets nothing for an Agent that has a row: somebody has decided
    /// since. But between two of those the mute wins. An Agent this store does
    /// not know, or whose removal finished, is refused as not found.
    pub async fn set_agent_mute(
        &self,
        mute: &AgentMuteV1,
        initial: bool,
    ) -> Result<AgentMuteWriteV1, DomainStoreErrorV1> {
        const OPERATION: &str = "set_agent_mute";
        let mut transaction = self.begin_immediate_with_retry(OPERATION).await?;
        let present: bool = sqlx::query_scalar(PRESENT_AGENT)
            .bind(mute.agent_id.as_str())
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        if !present {
            return Err(DomainStoreErrorV1::NotFound {
                entity: "agent",
                id: mute.agent_id.as_str().to_owned(),
            });
        }
        let held: Option<bool> =
            sqlx::query_scalar("SELECT muted FROM agent_mutes WHERE agent_id = ?1")
                .bind(mute.agent_id.as_str())
                .fetch_optional(&mut *transaction)
                .await
                .map_err(|error| map_sqlx(OPERATION, error))?;
        let muted = match held {
            Some(held) if initial => held,
            _ => mute.muted,
        };
        // An Agent nobody set it for is not muted, and stays without a row
        // until somebody decides: a client's old "not muted" decides nothing.
        let changed = held.unwrap_or(false) != muted;
        if changed || (held.is_none() && !initial) {
            sqlx::query(
                "INSERT INTO agent_mutes (agent_id, muted) VALUES (?1, ?2) \
                ON CONFLICT(agent_id) DO UPDATE SET muted = excluded.muted",
            )
            .bind(mute.agent_id.as_str())
            .bind(muted)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        Ok(AgentMuteWriteV1 {
            mute: AgentMuteV1 {
                agent_id: mute.agent_id.clone(),
                muted,
            },
            changed,
        })
    }
}

fn rows(
    read: Result<Vec<sqlx::sqlite::SqliteRow>, sqlx::Error>,
) -> Result<Vec<AgentMuteV1>, DomainStoreErrorV1> {
    read.map_err(|error| map_sqlx("read_agent_mutes", error))?
        .iter()
        .map(|row| {
            Ok(AgentMuteV1 {
                agent_id: AgentIdV1::new(row.get::<String, _>("agent_id"))
                    .map_err(|error| corrupt_identifier("muted agent", error))?,
                muted: row.get("muted"),
            })
        })
        .collect()
}

/// Deletes the row of the Agent whose runtime close `operation_id` is, in the
/// caller's transaction: its removal just finished.
pub(crate) async fn forget_removed_on(
    connection: &mut SqliteConnection,
    operation_id: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agent_mutes WHERE agent_id = \
        (SELECT agent_id FROM agent_runtime_closes WHERE operation_id = ?1)",
    )
    .bind(operation_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_runtime_removal", error))?;
    Ok(())
}

#[cfg(test)]
#[path = "agent_mute_tests.rs"]
mod tests;
