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

/// Drops the person mark of `client_message_id` when its waiting fallback copy
/// is taken back after the provider's event stream confirms the original.
pub(crate) async fn drop_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    client_message_id: &dure_app::AgentClientMessageIdV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM agent_person_inputs WHERE interaction_session_id = ?1 \
         AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(client_message_id.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("drop_agent_person_input", error))?;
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

/// An input's acceptance, without message bodies or tool output.
pub struct DeliveredInput {
    pub sequence: i64,
    pub id: String,
    pub at_ms: i64,
    pub person: bool,
    pub notice: Option<dure_app::AgentNoticeV1>,
    pub header: Option<String>,
}

type InboxNotice = (i64, i64, String);
impl crate::SqliteDomainStore {
    pub async fn last_notice(&self, key: &str) -> Result<Option<InboxNotice>, DomainStoreErrorV1> {
        sqlx::query_as("SELECT CAST(substr(interaction_id,length(?1)+1) AS INTEGER),
            json_extract(record_json,'$.common.createdAtMs') AS opened, json_extract(record_json,'$.common.descriptionMarkdown')
            FROM workflow_interactions WHERE interaction_id>=?1 AND interaction_id<?2 ORDER BY opened DESC LIMIT 1")
            .bind(key).bind(format!("{key}{}", char::MAX)).fetch_optional(&self.pool).await.map_err(|e| map_sqlx("read_last_notice", e))
    }

    /// The last accepted notice and the last attempt, if different. A
    /// later refusal cannot erase an acceptance. Restrict the primary key
    /// to this session and prefix before ranking the matching effects.
    pub async fn latest_inputs_with_prefix(
        &self,
        session: &AgentInteractionSessionIdV1,
        prefix: &str,
    ) -> Result<Vec<String>, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "WITH matches AS (
                SELECT client_message_id, state, updated_at_ms FROM agent_turn_effects
                WHERE interaction_session_id=?1 AND client_message_id>=?2 AND client_message_id<?3
             )
             SELECT client_message_id FROM (
                SELECT * FROM matches WHERE state='accepted'
                ORDER BY updated_at_ms DESC,client_message_id DESC LIMIT 1)
             UNION ALL SELECT client_message_id FROM (
                SELECT * FROM matches ORDER BY updated_at_ms DESC,client_message_id DESC LIMIT 1) WHERE state != 'accepted'",
        )
        .bind(session.as_str())
        .bind(prefix)
        .bind(format!("{prefix}{}", char::MAX))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| map_sqlx("read_latest_inputs_with_prefix", e))
    }

    /// Start at the current epoch's tail and page backwards by primary key.
    /// A turn's other rows share its client ID, so join only the input row.
    /// Stop the forward cursor before an in-flight effect. The next pass
    /// replaces that suffix, including any concurrently accepted steers.
    pub async fn delivered_inputs(
        &self,
        binding: &dure_app::AgentInteractionBindingV1,
        after: i64,
        since: i64,
    ) -> Result<(i64, Vec<DeliveredInput>), DomainStoreErrorV1> {
        type InputRow = (
            i64,
            i64,
            Option<String>,
            Option<i64>,
            Option<String>,
            bool,
            Option<String>,
            Option<String>,
        );
        let mut before = i64::MAX;
        let mut cursor = after;
        let mut deliveries = Vec::new();
        loop {
            let page = sqlx::query_as::<_, InputRow>(
                r#"SELECT t.sequence, t.created_at_ms, e.state, e.updated_at_ms, e.client_message_id,
                       p.client_message_id IS NOT NULL,
                       CASE WHEN e.state = 'accepted' THEN json_extract(t.body_json,'$.notice') END,
                       CASE WHEN e.state = 'accepted' AND e.client_message_id GLOB 'dure-send-*'
                            THEN substr(json_extract(t.body_json,'$.markdown'),1,
                                min(320,instr(json_extract(t.body_json,'$.markdown'),']'))) END
                FROM agent_timeline_rows t
                LEFT JOIN agent_turn_effects e ON t.item_id GLOB 'user-message-*'
                    AND e.interaction_session_id=t.interaction_session_id AND e.client_message_id=t.client_message_id
                LEFT JOIN agent_person_inputs p ON p.interaction_session_id=e.interaction_session_id
                    AND p.client_message_id=e.client_message_id
                WHERE t.interaction_session_id=?1 AND t.timeline_epoch=?2 AND t.sequence>?3 AND t.sequence<?4
                ORDER BY t.sequence DESC LIMIT 32"#)
                .bind(binding.interaction_session_id.as_str()).bind(binding.timeline_epoch.as_str())
                .bind(after).bind(before).fetch_all(&self.pool).await
                .map_err(|e| map_sqlx("read_delivered_inputs",e))?;
            if before == i64::MAX
                && let Some(first) = page.first()
            {
                cursor = first.0;
            }
            let more = page.len() == 32
                && page
                    .iter()
                    .any(|r| r.1.max(r.3.unwrap_or_default()) >= since);
            for (sequence, _, state, at, id, person, notice, header) in page {
                before = sequence;
                if state.as_deref() == Some("prepared") {
                    cursor = sequence - 1;
                }
                if let (Some("accepted"), Some(at_ms), Some(id)) = (state.as_deref(), at, id)
                    && at_ms >= since
                {
                    deliveries.push(DeliveredInput {
                        sequence,
                        at_ms,
                        id,
                        person,
                        header,
                        notice: notice.and_then(|v| serde_json::from_str(&v).ok()),
                    });
                }
            }
            if !more {
                break;
            }
        }
        Ok((cursor, deliveries))
    }
}

pub(crate) const CREATE_CLOUD_INPUTS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_cloud_inputs (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    base_commit TEXT,
    checked_digest BLOB,
    omitted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (interaction_session_id, client_message_id)
)
"#;

impl SqliteDomainStore {
    /// Pin the repository comparison to the first launch, even after HEAD moves.
    pub async fn remember_cloud_base(
        &self,
        session: &str,
        id: &str,
        commit: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query("INSERT OR IGNORE INTO agent_cloud_inputs (interaction_session_id,client_message_id,base_commit) VALUES (?1,?2,?3)")
        .bind(session)
        .bind(id)
        .bind(commit)
        .execute(&self.pool)
        .await
        .map_err(|e| map_sqlx("remember_cloud_base", e))?;
        Ok(())
    }

    pub async fn cloud_base(&self, session: &str) -> Result<Option<String>, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT base_commit FROM agent_cloud_inputs WHERE interaction_session_id=?1 AND base_commit IS NOT NULL LIMIT 1")
        .bind(session)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| map_sqlx("read_cloud_base", e))
    }

    pub async fn cloud_omissions(
        &self,
        session: &str,
    ) -> Result<Vec<(String, i64)>, DomainStoreErrorV1> {
        sqlx::query_as("SELECT client_message_id,omitted FROM agent_cloud_inputs WHERE interaction_session_id=?1 AND omitted>0")
        .bind(session)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| map_sqlx("read_cloud_omissions", e))
    }

    pub async fn cloud_input_mark(
        &self,
        session: &str,
        id: &str,
    ) -> Result<Option<Vec<u8>>, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT checked_digest FROM agent_cloud_inputs WHERE interaction_session_id=?1 AND client_message_id=?2 AND checked_digest IS NOT NULL")
        .bind(session)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| map_sqlx("read_cloud_input", e))
    }

    pub async fn mark_cloud_input(
        &self,
        session: &str,
        id: &str,
        digest: Option<&[u8]>,
        omitted: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query("INSERT INTO agent_cloud_inputs (interaction_session_id,client_message_id,checked_digest,omitted)
        VALUES (?1,?2,?3,?4) ON CONFLICT(interaction_session_id,client_message_id) DO UPDATE SET
        checked_digest=coalesce(excluded.checked_digest,checked_digest), omitted=max(omitted,excluded.omitted)")
        .bind(session)
        .bind(id)
        .bind(digest)
        .bind(omitted)
        .execute(&self.pool)
        .await
        .map_err(|e| map_sqlx("mark_cloud_input", e))?;
        Ok(())
    }

    pub async fn cloud_batch(
        &self,
        session: &str,
        id: &str,
    ) -> Result<Vec<(String, String)>, DomainStoreErrorV1> {
        sqlx::query_as("WITH batch AS (SELECT provider_receipt_json AS receipt FROM agent_turn_effects
          WHERE interaction_session_id=?1 AND client_message_id=?2 AND json_type(provider_receipt_json,'$.batchMembers')='array')
          SELECT ?2,json_extract(receipt,'$.batchPrimaryInput') FROM batch
          UNION ALL SELECT e.client_message_id,json_extract(e.intent_json,'$.input') FROM batch b,
          json_each(b.receipt,'$.batchMembers') m JOIN agent_turn_effects e
          ON e.interaction_session_id=?1 AND e.client_message_id=m.value")
        .bind(session)
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| map_sqlx("read_cloud_batch", e))
    }

    /// Only an accepted, unchanged input or the cloud agent's own answer is evidence.
    pub async fn cloud_already_saw(
        &self,
        binding: &dure_app::AgentInteractionBindingV1,
        value: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_timeline_rows t
        LEFT JOIN agent_turn_effects e ON e.interaction_session_id=t.interaction_session_id AND e.client_message_id=t.client_message_id
        LEFT JOIN agent_cloud_inputs c ON c.interaction_session_id=e.interaction_session_id AND c.client_message_id=e.client_message_id
        WHERE t.interaction_session_id=?1 AND t.timeline_epoch=?2
        AND t.created_at_ms >= (SELECT recorded_at_ms FROM agent_spawn_events WHERE agent_id=?3 AND sequence=1)
        AND ((t.item_id GLOB 'user-message-*' AND e.state='accepted' AND coalesce(c.omitted,0)=0)
          OR json_extract(t.body_json,'$.role')='assistant')
        AND instr(json_extract(t.body_json,'$.markdown'),?4)>0)")
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(binding.agent_id.as_str())
        .bind(value)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| map_sqlx("cloud_already_saw", e))
    }
}

pub(crate) async fn carry_cloud_check(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    original: &str,
) -> Result<(), DomainStoreErrorV1> {
    use sha2::{Digest as _, Sha256};
    let digest = Sha256::digest(intent.input.as_bytes()).to_vec();
    sqlx::query("INSERT OR IGNORE INTO agent_cloud_inputs (interaction_session_id,client_message_id,checked_digest)
        SELECT ?1,?2,?3 WHERE EXISTS (SELECT 1 FROM agent_cloud_inputs
        WHERE interaction_session_id=?1 AND client_message_id=?4 AND checked_digest=?3 AND omitted=0)
        OR EXISTS (SELECT 1 FROM agent_person_inputs WHERE interaction_session_id=?1 AND client_message_id=?4)")
        .bind(intent.interaction_session_id.as_str()).bind(intent.client_message_id.as_str())
        .bind(digest).bind(original).execute(connection).await.map_err(|e| map_sqlx("carry_cloud_check", e))?;
    Ok(())
}
