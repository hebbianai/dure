//! The registry's record that an Agent's Hmux Host generation is gone.
//!
//! The Host pass records an absence when the discovery root has no Host
//! record for the Agent's session, or records that exact generation as
//! exited. Neither comes back: Resume and rehost publish a new generation,
//! which the absence does not name. While an absence names the Agent's current
//! generation and is younger than [`AGENT_HOST_ABSENCE_HOLDS_MS`], the
//! listings that only want live runtimes leave the Agent out. After that the
//! pass lists it and reads its Host once more: a Host still gone renews the
//! absence, and an older absence hides nothing. Nothing else reads it: the
//! Agent stays open, and a person sees and resumes it as before.

use dure_app::{AgentCheckpointBindingAuthorityV1, DomainStoreErrorV1};
use sqlx::{AssertSqlSafe, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_runtime_close::EFFECTIVE_CLOSE;
use crate::checkpoint_bindings::AUTHORITY_TABLES;
use crate::error::map_sqlx;
use crate::schema::{begin_immediate, finish_transaction};

/// How long an absence keeps its Agent out of the live listings before the
/// Host pass reads its Host again.
pub const AGENT_HOST_ABSENCE_HOLDS_MS: i64 = 24 * 60 * 60 * 1000;

pub(crate) const CREATE_ABSENCES: &str = r#"
CREATE TABLE IF NOT EXISTS agent_runtime_host_absences (
    agent_id TEXT PRIMARY KEY REFERENCES agents(agent_id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    binding_generation INTEGER NOT NULL CHECK (binding_generation > 0),
    runtime_workspace_id TEXT NOT NULL,
    runner_principal TEXT NOT NULL,
    runner_instance TEXT NOT NULL,
    channel_epoch TEXT NOT NULL,
    host_instance_id TEXT NOT NULL,
    terminal_epoch TEXT NOT NULL,
    verdict TEXT NOT NULL CHECK (verdict IN ('not_found', 'exited')),
    observed_at_ms INTEGER NOT NULL CHECK (observed_at_ms >= 0)
)
"#;

/// What the discovery root shows of a Host generation that is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentHostVerdictV1 {
    /// No Host record for the session at all.
    NotFound,
    /// The session's record is this generation, and it exited.
    Exited,
}

impl AgentHostVerdictV1 {
    fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Exited => "exited",
        }
    }
}

/// The Host generation `absences` names is the one `authority` names, as a
/// SQL condition over the columns both share.
const SAME_GENERATION: &str = "absences.session_id = authority.session_id \
    AND absences.binding_generation = authority.binding_generation \
    AND absences.runtime_workspace_id = authority.runtime_workspace_id \
    AND absences.runner_principal = authority.runner_principal \
    AND absences.runner_instance = authority.runner_instance \
    AND absences.channel_epoch = authority.channel_epoch \
    AND absences.host_instance_id = authority.host_instance_id \
    AND absences.terminal_epoch = authority.terminal_epoch";

/// A SQL condition on `selections`, for the listings that only want live
/// runtimes: the Agent's runtime may still run. No close is in effect for its
/// selection, and it is not archived: no absence younger than
/// [`AGENT_HOST_ABSENCE_HOLDS_MS`] names its current Host generation. `since`
/// is the parameter that binds the oldest time such an absence may have been
/// read ([`fresh_since`]).
pub(crate) fn live(since: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes WHERE {EFFECTIVE_CLOSE}) \
         AND NOT {}",
        archived(since)
    )
}

fn archived(since: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM {AUTHORITY_TABLES} \
         JOIN agent_runtime_host_absences AS absences ON absences.agent_id = sb.agent_id \
         WHERE sb.agent_id = selections.agent_id AND {SAME_GENERATION} \
         AND absences.observed_at_ms >= {since})"
    )
}

/// The oldest time an absence still archives its Agent at `now_ms`.
pub(crate) fn fresh_since(now_ms: i64) -> i64 {
    now_ms.saturating_sub(AGENT_HOST_ABSENCE_HOLDS_MS)
}

impl SqliteDomainStore {
    /// Records that each exact Host generation is gone, read at
    /// `observed_at_ms`, in one transaction. Each archives its Agent only
    /// while the store's authority still names that generation; one that
    /// moved on since it was read is left alone. Recording a generation again
    /// renews its absence.
    pub async fn record_agent_host_absences(
        &self,
        absences: &[(&AgentCheckpointBindingAuthorityV1, AgentHostVerdictV1)],
        observed_at_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        if absences.is_empty() {
            return Ok(());
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("record_agent_host_absences", error))?;
        begin_immediate(&mut connection, "record_agent_host_absences").await?;
        let result = async {
            for (authority, verdict) in absences {
                record_on(&mut connection, authority, *verdict, observed_at_ms).await?;
            }
            Ok(())
        }
        .await;
        finish_transaction(&mut connection, "record_agent_host_absences", result).await
    }
}

async fn record_on(
    connection: &mut SqliteConnection,
    authority: &AgentCheckpointBindingAuthorityV1,
    verdict: AgentHostVerdictV1,
    observed_at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO agent_runtime_host_absences (agent_id, session_id, binding_generation, \
         runtime_workspace_id, runner_principal, runner_instance, channel_epoch, \
         host_instance_id, terminal_epoch, verdict, observed_at_ms) \
         SELECT sb.agent_id, authority.session_id, authority.binding_generation, \
         authority.runtime_workspace_id, authority.runner_principal, authority.runner_instance, \
         authority.channel_epoch, authority.host_instance_id, authority.terminal_epoch, ?10, ?11 \
         FROM {AUTHORITY_TABLES} \
         WHERE sb.agent_id = ?1 AND authority.session_id = ?2 \
         AND authority.binding_generation = ?3 AND authority.runtime_workspace_id = ?4 \
         AND authority.runner_principal = ?5 AND authority.runner_instance = ?6 \
         AND authority.channel_epoch = ?7 AND authority.host_instance_id = ?8 \
         AND authority.terminal_epoch = ?9 \
         ON CONFLICT (agent_id) DO UPDATE SET session_id = excluded.session_id, \
         binding_generation = excluded.binding_generation, \
         runtime_workspace_id = excluded.runtime_workspace_id, \
         runner_principal = excluded.runner_principal, \
         runner_instance = excluded.runner_instance, channel_epoch = excluded.channel_epoch, \
         host_instance_id = excluded.host_instance_id, terminal_epoch = excluded.terminal_epoch, \
         verdict = excluded.verdict, observed_at_ms = excluded.observed_at_ms"
    )))
    .bind(authority.binding.agent_id.as_str())
    .bind(&authority.binding.session_id)
    .bind(authority.binding.binding_generation)
    .bind(&authority.runtime_workspace_id)
    .bind(&authority.runner_principal)
    .bind(&authority.runner_instance)
    .bind(&authority.channel_epoch)
    .bind(&authority.host_instance_id)
    .bind(&authority.terminal_epoch)
    .bind(verdict.as_str())
    .bind(observed_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_agent_host_absences", error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore};
    use tempfile::TempDir;

    use crate::SqliteDomainStore;

    #[tokio::test]
    async fn schema_seventy_three_gains_host_absences() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE agent_runtime_host_absences",
            "UPDATE store_metadata SET schema_version = 73",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;
        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let absences: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_runtime_host_absences")
            .fetch_one(&migrated.pool)
            .await
            .unwrap();
        assert_eq!(absences, 0);
    }
}
