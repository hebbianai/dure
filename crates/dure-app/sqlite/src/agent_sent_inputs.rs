//! The queued inputs a client sent to the agent, such as another agent's
//! `dure send` (#4189): one row per input while it waits. A turn that carries
//! the person's message takes these and leaves the backend's own deliveries
//! for the next turn. The transaction that queues the input writes its row,
//! and the one that takes or withdraws it deletes the row. One that joins a
//! running turn keeps its row until that steer's outcome is recorded, which
//! reads who sent it (#4301); where its runtime is replaced before that, the
//! row stays with the input, which no longer waits, and nothing reads it.
//! The person's own input has its mark in `agent_person_inputs` instead.
//! Input queued before the table, and a message given again after its turn
//! was cut, has none and waits like the backend's own.

use dure_app::{AgentStartTurnIntentV1, DomainStoreErrorV1};
use sqlx::SqliteConnection;

use crate::error::map_sqlx;

pub(crate) const CREATE_SENT_INPUTS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_sent_inputs (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    PRIMARY KEY (interaction_session_id, client_message_id)
)
"#;

/// Marks `intent`, which the caller's transaction has just queued, or has
/// just claimed for a running turn.
pub(crate) async fn record_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "INSERT OR IGNORE INTO agent_sent_inputs (interaction_session_id, client_message_id) \
         VALUES (?1, ?2)",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_agent_sent_input", error))?;
    Ok(())
}

/// Drops the mark of `intent`, which no longer waits.
pub(crate) async fn drop_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agent_sent_inputs WHERE interaction_session_id = ?1 \
         AND client_message_id = ?2",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("drop_agent_sent_input", error))?;
    Ok(())
}
