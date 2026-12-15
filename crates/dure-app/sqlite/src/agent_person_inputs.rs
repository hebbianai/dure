//! The turn inputs a client marked as the person's own message (#2239), so
//! that the person's new message can lift a goal pause they caused.
//!
//! The mark is written in the transaction that admits its input: a new turn,
//! a steer, or queued input. It counts once a turn took the input and its
//! provider didn't refuse it, at the place the conversation admitted it, so
//! queued input counts where it was queued. An input without a mark is not
//! the person's: every other route, an older client's, and every input from
//! before the table.

use dure_app::{
    AgentInputOriginV1, AgentInteractionSessionIdV1, AgentStartTurnIntentV1, AgentTimelineCursorV1,
    DomainStoreErrorV1,
};
use sqlx::{AssertSqlSafe, SqliteConnection};

use crate::error::map_sqlx;

pub(crate) const CREATE_PERSON_INPUTS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_person_inputs (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    PRIMARY KEY (interaction_session_id, client_message_id)
)
"#;

/// Marks `intent`, which the caller's transaction has just admitted, as the
/// person's own message when its `origin` says so.
pub(crate) async fn record_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    origin: Option<AgentInputOriginV1>,
) -> Result<(), DomainStoreErrorV1> {
    if origin != Some(AgentInputOriginV1::Person) {
        return Ok(());
    }
    sqlx::query(
        "INSERT OR IGNORE INTO agent_person_inputs (interaction_session_id, client_message_id) \
        VALUES (?1, ?2)",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_agent_person_input", error))?;
    Ok(())
}

/// SQL that is true when the person wrote to the agent after the timeline
/// place `boundary` names: an alias with a conversation's
/// `interaction_session_id`, `timeline_epoch` and `sequence`. That is a
/// marked input of the same timeline epoch, admitted after it, that a turn
/// took and its provider didn't refuse. Every join is on a primary key, and
/// only the rows after `boundary` are read.
pub(crate) fn wrote_after(boundary: &'static str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM agent_timeline_rows AS input \
        JOIN agent_person_inputs AS person \
          ON person.interaction_session_id = input.interaction_session_id \
         AND person.client_message_id = input.client_message_id \
        JOIN agent_turn_effects AS taken \
          ON taken.interaction_session_id = input.interaction_session_id \
         AND taken.client_message_id = input.client_message_id \
        LEFT JOIN agent_queued_turns AS queued \
          ON queued.interaction_session_id = input.interaction_session_id \
         AND queued.client_message_id = input.client_message_id \
        WHERE input.interaction_session_id = {boundary}.interaction_session_id \
          AND input.timeline_epoch = {boundary}.timeline_epoch \
          AND input.sequence > {boundary}.sequence \
          AND taken.state <> 'failed' \
          AND (queued.queued_sequence IS NULL OR queued.queued_sequence > {boundary}.sequence))"
    )
}

/// Whether the person wrote to the agent in `session` after `cursor`
/// ([`wrote_after`]).
pub(crate) async fn wrote_since_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    cursor: &AgentTimelineCursorV1,
) -> Result<bool, DomainStoreErrorV1> {
    // Only this file's constant SQL is interpolated.
    sqlx::query_scalar::<_, bool>(AssertSqlSafe(format!(
        "SELECT {} FROM (SELECT ?1 AS interaction_session_id, ?2 AS timeline_epoch, \
        ?3 AS sequence) AS since",
        wrote_after("since")
    )))
    .bind(session.as_str())
    .bind(cursor.epoch.as_str())
    .bind(cursor.sequence)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_person_input", error))
}
