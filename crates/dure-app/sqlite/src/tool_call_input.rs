//! A tool call's input is kept once.
//!
//! A call has a row for when it started and one for how it ended, and both are
//! written with its input. Once the second is in the timeline, the first lets
//! go of its copy. Whoever shows a call takes the input from the row that has
//! it.

use dure_app::{
    AgentInteractionBindingV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
    AgentTimelineToolStateV1, DomainStoreErrorV1,
};
use serde_json::Value;
use sqlx::{Row, SqliteConnection};

use crate::error::{corrupt_row, map_sqlx, serialization};

/// How many rows before its end a call's start is looked for. Nearly every
/// call starts within them; one that started earlier keeps both copies.
pub(crate) const ROWS_SEARCHED: i64 = 64;

/// The call's running row, when it is near and in the same turn. A reader
/// folds the rows of a call within its turn, so the row of an earlier turn
/// needs its own copy.
pub(crate) const RUNNING_ROW: &str = r#"
SELECT sequence, body_json FROM (
    SELECT sequence, body_json, body_type, lifecycle_state FROM agent_timeline_rows
    WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence < ?3
    ORDER BY sequence DESC
    LIMIT ?5
)
WHERE body_type = 'tool'
  AND lifecycle_state = 'running'
  AND json_extract(body_json, '$.tool_call_id') = ?4
  AND sequence > COALESCE((
      SELECT sequence FROM agent_timeline_rows INDEXED BY agent_timeline_rows_lifecycle_sequence
      WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence < ?3
        AND body_type = 'lifecycle'
        AND lifecycle_state IN ('turn_started', 'turn_completed', 'turn_failed', 'turn_canceled')
      ORDER BY sequence DESC
      LIMIT 1
  ), 0)
ORDER BY sequence DESC
LIMIT 1
"#;

/// Clears the input of the running row that `ended`, just appended at
/// `sequence`, finishes, if `ended` has exactly the same input.
pub(crate) async fn clear_running_copy_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    ended: &AgentTimelineItemBodyV1,
    sequence: i64,
) -> Result<(), DomainStoreErrorV1> {
    let AgentTimelineItemBodyV1::Tool {
        tool_call_id,
        state,
        input: Some(input),
        ..
    } = ended
    else {
        return Ok(());
    };
    if *state == AgentTimelineToolStateV1::Running {
        return Ok(());
    }
    let Some(row) = sqlx::query(RUNNING_ROW)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(sequence)
        .bind(tool_call_id)
        .bind(ROWS_SEARCHED)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_running_tool_call", error))?
    else {
        return Ok(());
    };
    let corrupt = |error| corrupt_row("agent_timeline_rows", error);
    let source: String = row.try_get("body_json").map_err(corrupt)?;
    let mut running: AgentTimelineItemBodyV1 = serde_json::from_str(&source)
        .map_err(|error| serialization("agent_timeline_rows.body_json", error))?;
    match input_of(&mut running) {
        Some(copy) if copy.as_ref() == Some(input) => *copy = None,
        _ => return Ok(()),
    }
    sqlx::query(
        "UPDATE agent_timeline_rows SET body_json = ?4 \
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence = ?3",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(row.try_get::<i64, _>("sequence").map_err(corrupt)?)
    .bind(
        serde_json::to_string(&running)
            .map_err(|error| serialization("agent_timeline_item", error))?,
    )
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("clear_running_tool_call_input", error))?;
    Ok(())
}

/// Whether `stored` is `replayed`, also when it is a running call's row whose
/// input was cleared since.
pub(crate) fn is_same_item(
    stored: &AgentTimelineItemDraftV1,
    replayed: &AgentTimelineItemDraftV1,
) -> bool {
    if stored == replayed {
        return true;
    }
    let mut cleared = replayed.clone();
    match input_of(&mut cleared.body) {
        Some(input) => *input = None,
        None => return false,
    }
    *stored == cleared
}

/// The input of a running call.
fn input_of(body: &mut AgentTimelineItemBodyV1) -> Option<&mut Option<Value>> {
    match body {
        AgentTimelineItemBodyV1::Tool {
            state: AgentTimelineToolStateV1::Running,
            input,
            ..
        } => Some(input),
        _ => None,
    }
}
