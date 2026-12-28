use dure_app::{AgentIdV1, AgentRestOutcomeV1, DomainStoreErrorV1};
use sqlx::{AssertSqlSafe, Row};

use crate::SqliteDomainStore;
use crate::agent_runtime_close::EFFECTIVE_CLOSE;
use crate::error::{corrupt_identifier, corrupt_row, map_sqlx, storage};

/// The first condition is `agent_runtime_transitions_active_idx`'s own, so
/// SQLite walks that index, in Agent order, and not the whole journal.
const DEFERRED_AGENTS: &str = "SELECT agent_id FROM agent_runtime_transitions \
     WHERE state NOT IN ('committed', 'source_retained', 'superseded') \
     AND state = 'source_stopped' ORDER BY agent_id";

impl SqliteDomainStore {
    /// Bounded journal read in admission order, not a fleet census or a new
    /// cleanup ledger. Read before filtering so old history cannot make a
    /// monitoring request scan an unbounded table. No schema/index migration.
    /// A record this version can't read costs only its own row, and the page
    /// is then partial.
    pub async fn recent_agent_runtime_transitions(
        &self,
    ) -> Result<(Vec<dure_app::AgentRuntimeTransitionRecordV1>, bool), DomainStoreErrorV1> {
        let mut rows = sqlx::query(
            "SELECT operation_id, idempotency_key, agent_id, state, journal_revision, \
             record_json, created_at_ms, updated_at_ms FROM agent_runtime_transitions \
             ORDER BY rowid DESC LIMIT 65",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_recent_runtime_transitions", error))?;
        let older = rows.len() > 64;
        rows.truncate(64);
        let read = rows.len();
        let records: Vec<_> = rows
            .into_iter()
            .filter_map(|row| super::transition_from_row(row).ok())
            .collect();
        let partial = older || records.len() < read;
        Ok((records, partial))
    }

    /// The Agent of each of the latest 64 runtime changes, the newest first,
    /// with when it was admitted and last moved, and whether older ones were
    /// left out. It reads no record, so none can be missing for its form.
    pub async fn recent_agent_runtime_transition_times(
        &self,
    ) -> Result<(Vec<(AgentIdV1, i64, i64)>, bool), DomainStoreErrorV1> {
        let mut rows = sqlx::query_as::<_, (String, i64, i64)>(
            "SELECT agent_id, created_at_ms, updated_at_ms FROM agent_runtime_transitions \
             ORDER BY rowid DESC LIMIT 65",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_recent_runtime_transition_times", error))?;
        let partial = rows.len() > 64;
        rows.truncate(64);
        let times = rows
            .into_iter()
            .map(|(id, admitted, moved)| {
                AgentIdV1::new(id)
                    .map(|id| (id, admitted, moved))
                    .map_err(|error| corrupt_identifier("runtime transition agent", error))
            })
            .collect::<Result<_, _>>()?;
        Ok((times, partial))
    }

    /// What came of each rest that began, or that a wake ended, since
    /// `since_ms`, among the latest 4096 runtime changes, with when it began.
    /// A record this version can't read is left out.
    pub async fn agent_rest_outcomes(
        &self,
        since_ms: i64,
    ) -> Result<Vec<(AgentRestOutcomeV1, i64)>, DomainStoreErrorV1> {
        let rows = sqlx::query(
            "SELECT operation_id, idempotency_key, agent_id, state, journal_revision, \
             record_json, created_at_ms, updated_at_ms FROM ( \
             SELECT * FROM agent_runtime_transitions ORDER BY rowid DESC LIMIT 4096) \
             WHERE updated_at_ms >= ?1 AND state NOT IN ('admitted', 'source_retained')",
        )
        .bind(since_ms)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agent_rest_outcomes", error))?;
        Ok(rows
            .into_iter()
            .filter_map(|row| super::transition_from_row(row).ok())
            .filter_map(|record| Some((record.rest_outcome()?, record.created_at_ms)))
            .collect())
    }

    /// The Agents whose runtime stopped for a change that nothing has carried
    /// on, in Agent order. Whether one rests is its projection's to say.
    pub async fn deferred_agent_runtime_agents(
        &self,
    ) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        let rows = sqlx::query_scalar::<_, String>(DEFERRED_AGENTS)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_deferred_runtime_agents", error))?;
        rows.into_iter()
            .map(|id| {
                AgentIdV1::new(id)
                    .map_err(|error| storage("corrupt_deferred_runtime_agent", error.to_string()))
            })
            .collect()
    }

    /// Candidate enumeration only: the Agents, in a terminal or as a Chat, that
    /// are neither stopped nor resting. Neither selection nor absence from a
    /// page proves runtime liveness, inactivity, or permission to stop a session.
    pub async fn agent_runtime_idle_candidates(
        &self,
        after: Option<&AgentIdV1>,
    ) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT agent_id FROM agent_runtime_selections AS selections \
             WHERE agent_id > COALESCE(?1, '') \
             AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes \
             WHERE {EFFECTIVE_CLOSE}) \
             AND NOT EXISTS (SELECT 1 FROM ({DEFERRED_AGENTS}) WHERE agent_id=selections.agent_id) ORDER BY agent_id LIMIT 64"
        )))
        .bind(after.map(AgentIdV1::as_str))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_runtime_idle_candidates", error))?;
        rows.into_iter()
            .map(|row| {
                let id: String = row
                    .try_get("agent_id")
                    .map_err(|error| corrupt_row("runtime_idle_candidates", error))?;
                AgentIdV1::new(id)
                    .map_err(|error| storage("corrupt_runtime_idle_candidate", error.to_string()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn deferred_agents_are_read_from_the_index_of_active_changes() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let rows = sqlx::query(AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {DEFERRED_AGENTS}"
        )))
        .fetch_all(&store.pool)
        .await
        .unwrap();
        let plan: Vec<String> = rows.iter().map(|row| row.get("detail")).collect();
        let plan = plan.join("\n");
        assert!(
            plan.contains("USING INDEX agent_runtime_transitions_active_idx"),
            "{plan}"
        );
        // The index is in Agent order already, so nothing is sorted.
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    }
}
