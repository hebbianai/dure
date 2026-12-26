//! The turn inputs a client marked as the person's own message (#2239), so
//! that the person's new message can lift a goal pause they caused.
//!
//! The mark is written in the transaction that admits its input: a new turn,
//! a steer, or queued input. It counts once a turn took the input and its
//! provider accepted it, at the place the conversation admitted it, so
//! queued input counts where it was queued. An input without a mark is not
//! the person's: every other route, an older client's, and every input from
//! before the table.

use dure_app::{
    AgentClientMessageIdV1, AgentInputOriginV1, AgentInteractionSessionIdV1,
    AgentStartTurnIntentV1, AgentTimelineCursorV1, AgentTurnIdV1, DomainStoreErrorV1,
};
use sqlx::{AssertSqlSafe, SqliteConnection};

use crate::SqliteDomainStore;
use crate::error::map_sqlx;

pub(crate) const CREATE_PERSON_INPUTS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_person_inputs (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    PRIMARY KEY (interaction_session_id, client_message_id)
)
"#;

/// SQL that is true when `turn_id` in `interaction_session_id` carries at
/// least one in-flight or accepted input marked as the person's own message.
/// Both lookups use primary keys (`agent_person_inputs` and
/// `agent_turn_effects`).
pub(crate) const TURN_HAS_PERSON_INPUT_SQL: &str = "SELECT EXISTS(\
    SELECT 1 \
    FROM agent_person_inputs AS person \
    JOIN agent_turn_effects AS taken \
      ON taken.interaction_session_id = person.interaction_session_id \
     AND taken.client_message_id = person.client_message_id \
    WHERE person.interaction_session_id = ?1 \
      AND taken.turn_id = ?2 \
      AND taken.state IN ('prepared', 'accepted'))";

/// Whether `turn_id` in `session` carries an in-flight or accepted person
/// input. Used inside write transactions to isolate person-facing turns from
/// non-person background steers.
pub(crate) async fn turn_has_person_input_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    turn_id: &AgentTurnIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, bool>(TURN_HAS_PERSON_INPUT_SQL)
        .bind(session.as_str())
        .bind(turn_id.as_str())
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_turn_person_input", error))
}

impl SqliteDomainStore {
    /// Whether input `message` of `session` is marked as the person's own.
    pub async fn agent_input_is_the_persons(
        &self,
        session: &AgentInteractionSessionIdV1,
        message: &AgentClientMessageIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM agent_person_inputs \
            WHERE interaction_session_id = ?1 AND client_message_id = ?2)",
        )
        .bind(session.as_str())
        .bind(message.as_str())
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agent_person_input", error))
    }
}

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
/// marked input whose own row, where the conversation admitted it, follows
/// `boundary` in its timeline epoch, and that a turn took with its
/// provider's acceptance. The input's row is the one its journal names:
/// where it was queued, or where its turn effect put it. Later rows of the
/// turn it started (its end, a failure, usage) carry its message ID too, and
/// don't count. Every join is on a primary key.
pub(crate) fn wrote_after(boundary: &'static str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM agent_person_inputs AS person \
        JOIN agent_turn_effects AS taken \
          ON taken.interaction_session_id = person.interaction_session_id \
         AND taken.client_message_id = person.client_message_id \
        LEFT JOIN agent_queued_turns AS queued \
          ON queued.interaction_session_id = person.interaction_session_id \
         AND queued.client_message_id = person.client_message_id \
        JOIN agent_timeline_rows AS admitted \
          ON admitted.interaction_session_id = person.interaction_session_id \
         AND admitted.timeline_epoch = {boundary}.timeline_epoch \
         AND admitted.sequence = COALESCE(queued.queued_sequence, taken.timeline_sequence) \
         AND admitted.client_message_id = person.client_message_id \
        WHERE person.interaction_session_id = {boundary}.interaction_session_id \
          AND taken.state = 'accepted' \
          AND admitted.sequence > {boundary}.sequence)"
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
