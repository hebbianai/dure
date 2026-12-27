//! A notice of children's results that waits again keeps the words it had
//! while newer results arrive: one whose steer its provider refused, and one
//! of a turn its provider's process ended without reading (#3633).

use dure_app::{
    AgentClientMessageIdV1, AgentInteractionSessionIdV1, AgentNoticeKindV1, AgentNoticeV1,
    AgentTimelineItemBodyV1, DomainStoreErrorV1,
};
use sqlx::SqliteConnection;

use crate::error::{map_sqlx, serialization};

/// The row of the input a second ID waits again for: one its provider
/// refused, or accepted and never read.
pub(crate) const READ: &str = "SELECT history.body_json FROM agent_turn_effects AS first \
    JOIN agent_interaction_sessions AS session USING (interaction_session_id) \
    LEFT JOIN agent_timeline_rows AS history \
      ON history.interaction_session_id = first.interaction_session_id \
      AND history.timeline_epoch = session.timeline_epoch \
      AND history.sequence = first.timeline_sequence \
      AND history.client_message_id = first.client_message_id \
    WHERE first.interaction_session_id = ?1 AND first.client_message_id = ?2 \
      AND first.state IN ('failed', 'accepted')";

pub(crate) struct Read {
    /// Missing history still permits taking or withdrawing the stored input.
    pub notice: Option<(AgentNoticeV1, String)>,
}

/// Queue-page callers read only the returned page's inputs, at most 64 rows.
pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
) -> Result<Option<Read>, DomainStoreErrorV1> {
    let Some(original) = dure_app::refused_steer_original_id(input.as_str()) else {
        return Ok(None);
    };
    let source: Option<Option<String>> = sqlx::query_scalar(READ)
        .bind(session.as_str())
        .bind(original)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_refused_child_notice", error))?;
    let Some(source) = source else {
        return Ok(None);
    };
    let Some(source) = source else {
        return Ok(Some(Read { notice: None }));
    };
    let body: AgentTimelineItemBodyV1 = serde_json::from_str(&source)
        .map_err(|error| serialization("refused child notice", error))?;
    Ok(match body {
        AgentTimelineItemBodyV1::Notice { notice, markdown }
            if notice.kind == AgentNoticeKindV1::ChildResults =>
        {
            Some(Read {
                notice: Some((notice, markdown)),
            })
        }
        _ => None,
    })
}

/// Update only the still-matching heard part, never a newer pending result.
pub(crate) async fn requeue_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    original: &AgentClientMessageIdV1,
    fallback: &AgentClientMessageIdV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "UPDATE child_result_notices SET record_json = json_set(record_json, \
         '$.heardPart.inputId', ?3, '$.updatedAtMs', ?4) \
         WHERE interaction_session_id = ?1 \
           AND json_extract(record_json, '$.heardPart.inputId') = ?2",
    )
    .bind(session.as_str())
    .bind(original.as_str())
    .bind(fallback.as_str())
    .bind(at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("requeue_child_notice", error))?;
    Ok(())
}
