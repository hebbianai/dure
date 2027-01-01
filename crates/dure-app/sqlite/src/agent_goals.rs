use dure_app::{
    AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL, AGENT_GOAL_START_UNCONFIRMED_DETAIL,
    AgentGoalPutRequestV1, AgentGoalRecordV1, AgentGoalStatusV1, AgentGoalStore,
    AgentGoalTurnRequestV1, AgentGoalWriter, AgentIdV1, AgentInteractionBindingV1,
    AgentInteractionProfileV1, AgentRuntimeSelectionV1, AgentTimelineItemIdV1, AgentTimelineRowV1,
    AgentTurnEffectReceiptV1, DomainStoreErrorV1, DomainStoreFuture,
};
use sqlx::{AssertSqlSafe, Row, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_person_inputs;
use crate::agent_timeline::{
    automatic_turn_ready_on, binding_for_agent_on, ended_behind_another_on,
    record_goal_turn_intent_on, timeline_cursor_on, timeline_row_from_row, went_on_after_on,
};
use crate::error::{corrupt_row, map_sqlx, serialization};

pub(crate) const CREATE_GOALS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_goals (
    agent_id TEXT PRIMARY KEY REFERENCES agents(agent_id) ON DELETE CASCADE,
    record_json TEXT NOT NULL,
    status TEXT GENERATED ALWAYS AS (json_extract(record_json, '$.status')) VIRTUAL
)
"#;
pub(crate) const ACTIVE_GOALS: &str =
    "CREATE INDEX IF NOT EXISTS agent_goals_active ON agent_goals(status, agent_id)";
pub(crate) const CREATE_MUTATIONS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_goal_mutations (
    agent_id TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
    idempotency_key TEXT NOT NULL,
    request_json TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (agent_id, idempotency_key)
)
"#;

/// Who paused each goal, at the goal revision the pause is. A row describes
/// the goal only while its revision is the goal's, so a goal changed without
/// its row (by any writer that skips it) is read as no one's pause. It goes
/// with the goal.
pub(crate) const CREATE_PAUSERS: &str = r#"
CREATE TABLE IF NOT EXISTS agent_goal_pausers (
    agent_id TEXT PRIMARY KEY REFERENCES agent_goals(agent_id) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision > 0),
    paused_by TEXT NOT NULL CHECK (paused_by IN ('person', 'agent'))
)
"#;

fn encode<T: serde::Serialize>(value: &T) -> Result<String, DomainStoreErrorV1> {
    serde_json::to_string(value).map_err(|error| serialization("agent goal", error))
}

fn decode(source: &str) -> Result<AgentGoalRecordV1, DomainStoreErrorV1> {
    serde_json::from_str(source).map_err(|error| serialization("agent goal record", error))
}

fn conflict(agent_id: &AgentIdV1, reason: &str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::IdentityConflict {
        entity: "agent_goal",
        id: agent_id.to_string(),
        reason: reason.into(),
    }
}

pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentGoalRecordV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>("SELECT record_json FROM agent_goals WHERE agent_id = ?1")
        .bind(agent_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_goal", error))?
        .map(|source| decode(&source))
        .transpose()
}

async fn save_on(
    connection: &mut SqliteConnection,
    record: &AgentGoalRecordV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "INSERT INTO agent_goals (agent_id, record_json) VALUES (?1, ?2) \
        ON CONFLICT(agent_id) DO UPDATE SET record_json = excluded.record_json",
    )
    .bind(record.agent_id.as_str())
    .bind(encode(record)?)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("write_agent_goal", error))?;
    Ok(())
}

/// Only a handover continues the same work on an empty timeline. Move the
/// active goal's boundary with it in the transaction that opens that epoch.
pub(crate) async fn continue_handover_on(
    connection: &mut SqliteConnection,
    source: &AgentInteractionBindingV1,
    target: &AgentInteractionBindingV1,
) -> Result<(), DomainStoreErrorV1> {
    if let Some(mut goal) = read_on(connection, &source.agent_id).await?
        && goal.status == AgentGoalStatusV1::Active
        && goal.activation_cursor.epoch == source.timeline_epoch
    {
        goal.activation_cursor = timeline_cursor_on(connection, target).await?;
        save_on(connection, &goal).await?;
    }
    Ok(())
}

async fn put_on(
    connection: &mut SqliteConnection,
    request: &AgentGoalPutRequestV1,
    writer: AgentGoalWriter,
    observed_at_ms: i64,
) -> Result<AgentGoalRecordV1, DomainStoreErrorV1> {
    let source = encode(request)?;
    if let Some(row) = sqlx::query(
        "SELECT request_json, record_json FROM agent_goal_mutations \
        WHERE agent_id = ?1 AND idempotency_key = ?2",
    )
    .bind(request.agent_id.as_str())
    .bind(&request.idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_goal_mutation", error))?
    {
        let previous: String = row
            .try_get("request_json")
            .map_err(|error| corrupt_row("agent_goal_mutations", error))?;
        if previous != source {
            return Err(DomainStoreErrorV1::IdempotencyConflict {
                reason: "goal request key has different input".into(),
            });
        }
        return decode(
            &row.try_get::<String, _>("record_json")
                .map_err(|error| corrupt_row("agent_goal_mutations", error))?,
        );
    }
    let current = read_on(connection, &request.agent_id).await?;
    // Goals continue only in Chat (`structured_protocol`). In a terminal
    // (`native_cli`), starting a first goal or setting one active is refused,
    // while an existing goal can still be marked complete or paused.
    if runs_in_terminal_on(connection, &request.agent_id).await?
        && (current.is_none() || request.status == AgentGoalStatusV1::Active)
    {
        return Err(DomainStoreErrorV1::Unavailable {
            entity: "agent_goal_interaction_profile",
            id: request.agent_id.to_string(),
            reason: "native_cli".into(),
        });
    }
    if current.as_ref().map_or(0, |goal| goal.revision) != request.expected_revision {
        return Err(conflict(&request.agent_id, "goal revision changed"));
    }
    let binding = binding_for_agent_on(connection, &request.agent_id)
        .await?
        .ok_or_else(|| DomainStoreErrorV1::NotFound {
            entity: "agent_interaction",
            id: request.agent_id.to_string(),
        })?;
    let mut record = AgentGoalRecordV1 {
        schema_version: request.schema_version,
        agent_id: request.agent_id.clone(),
        revision: next_revision(request.expected_revision)?,
        objective: request.objective.clone(),
        status: request.status,
        detail: request.detail.clone(),
        activation_cursor: timeline_cursor_on(connection, &binding).await?,
        created_at_ms: current
            .as_ref()
            .map_or(observed_at_ms, |goal| goal.created_at_ms),
        updated_at_ms: current.as_ref().map_or(observed_at_ms, |goal| {
            observed_at_ms.max(goal.updated_at_ms)
        }),
    };
    // Only a person lifts a pause a person caused. Whatever an agent's change
    // asks, the goal stays paused with the person's detail, and what paused it
    // stays in view, until a person changes the goal or writes to the agent
    // again; only the objective the agent sets is kept.
    let person_pause = match (writer, &current) {
        (AgentGoalWriter::Agent, Some(current)) => {
            person_pause_on(connection, &binding, current).await?
        }
        _ => None,
    };
    if let (Some(detail), Some(current)) = (&person_pause, &current) {
        record.status = AgentGoalStatusV1::Paused;
        record.detail = detail.clone();
        record.activation_cursor = current.activation_cursor.clone();
    }
    save_on(connection, &record).await?;
    let paused_by =
        (record.status == AgentGoalStatusV1::Paused).then_some(if person_pause.is_some() {
            AgentGoalWriter::Person
        } else {
            writer
        });
    record_pauser_on(connection, &record, paused_by).await?;
    sqlx::query("INSERT INTO agent_goal_mutations (agent_id, idempotency_key, request_json, record_json) VALUES (?1, ?2, ?3, ?4)")
        .bind(request.agent_id.as_str()).bind(&request.idempotency_key).bind(source).bind(encode(&record)?)
        .execute(&mut *connection).await.map_err(|error| map_sqlx("record_agent_goal_mutation", error))?;
    Ok(record)
}

fn next_revision(revision: u64) -> Result<u64, DomainStoreErrorV1> {
    revision
        .checked_add(1)
        .filter(|next| *next <= i64::MAX as u64)
        .ok_or_else(|| DomainStoreErrorV1::InvalidRecord {
            field: "revision",
            reason: "goal revision exhausted".into(),
        })
}

async fn settle_on(
    connection: &mut SqliteConnection,
    mut goal: AgentGoalRecordV1,
    status: AgentGoalStatusV1,
    detail: &str,
    observed_at_ms: i64,
) -> Result<AgentGoalRecordV1, DomainStoreErrorV1> {
    goal.revision = next_revision(goal.revision)?;
    goal.status = status;
    goal.detail = Some(detail.into());
    goal.updated_at_ms = observed_at_ms.max(goal.updated_at_ms);
    save_on(connection, &goal).await?;
    Ok(goal)
}

/// `goal`'s revision as SQLite stores it; `next_revision` keeps it in range.
fn stored_revision(goal: &AgentGoalRecordV1) -> Result<i64, DomainStoreErrorV1> {
    i64::try_from(goal.revision).map_err(|_| conflict(&goal.agent_id, "goal revision exhausted"))
}

fn writer_name(writer: AgentGoalWriter) -> &'static str {
    match writer {
        AgentGoalWriter::Person => "person",
        AgentGoalWriter::Agent => "agent",
    }
}

/// Who paused `goal`, if it is paused at the revision its pauser row names.
async fn paused_by_on(
    connection: &mut SqliteConnection,
    goal: &AgentGoalRecordV1,
) -> Result<Option<AgentGoalWriter>, DomainStoreErrorV1> {
    if goal.status != AgentGoalStatusV1::Paused {
        return Ok(None);
    }
    let paused_by = sqlx::query_scalar::<_, String>(
        "SELECT paused_by FROM agent_goal_pausers WHERE agent_id = ?1 AND revision = ?2",
    )
    .bind(goal.agent_id.as_str())
    .bind(stored_revision(goal)?)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_goal_pauser", error))?;
    Ok(match paused_by.as_deref() {
        Some("person") => Some(AgentGoalWriter::Person),
        Some("agent") => Some(AgentGoalWriter::Agent),
        _ => None,
    })
}

/// Records who paused `goal` at its revision, or that no one holds it.
async fn record_pauser_on(
    connection: &mut SqliteConnection,
    goal: &AgentGoalRecordV1,
    paused_by: Option<AgentGoalWriter>,
) -> Result<(), DomainStoreErrorV1> {
    let query = match paused_by {
        Some(writer) => sqlx::query(
            "INSERT INTO agent_goal_pausers (agent_id, revision, paused_by) VALUES (?1, ?2, ?3) \
            ON CONFLICT(agent_id) DO UPDATE SET revision = excluded.revision, paused_by = excluded.paused_by",
        )
        .bind(goal.agent_id.as_str())
        .bind(stored_revision(goal)?)
        .bind(writer_name(writer)),
        None => sqlx::query("DELETE FROM agent_goal_pausers WHERE agent_id = ?1")
            .bind(goal.agent_id.as_str()),
    };
    query
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("write_agent_goal_pauser", error))?;
    Ok(())
}

/// The detail of a pause a person caused, which an agent's change of `goal`
/// keeps: the person's own Pause, or a request they declined that governs
/// the goal. Either holds until the person writes to the agent after it.
async fn person_pause_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    goal: &AgentGoalRecordV1,
) -> Result<Option<Option<String>>, DomainStoreErrorV1> {
    // The person's Pause is where the goal's activation cursor stands: an
    // agent's change the pause holds keeps it there.
    if paused_by_on(connection, goal).await? == Some(AgentGoalWriter::Person)
        && !agent_person_inputs::wrote_since_on(
            connection,
            &binding.interaction_session_id,
            &goal.activation_cursor,
        )
        .await?
    {
        return Ok(Some(goal.detail.clone()));
    }
    Ok(governing_decline_on(connection, binding, goal)
        .await?
        .map(Some))
}

/// Whether the timeline row `failure` is a request a person declined: the
/// answer Dure delivered, one row for every provider.
const DECLINE: &str = "(json_extract(failure.body_json, '$.type') = 'pending_answer' \
    AND json_extract(failure.body_json, '$.answer.decision') = 'deny')";

/// Whether the timeline row `failure` is a request a person declined and
/// hasn't written to the agent since: their own new message moves past it.
fn standing_decline() -> String {
    format!(
        "({DECLINE} AND NOT {})",
        agent_person_inputs::wrote_after("failure")
    )
}

/// The stop a declined request's row `failure` names: `<kind>_declined`.
const DECLINE_STOP: &str =
    "json_extract(failure.body_json, '$.request.request.kind') || '_declined'";

/// The stop of the request a person declined that governs `goal`: the newest
/// since the goal was set that stands, unless the goal is complete. A
/// complete goal is done, so a decline after it is not about it; an active,
/// paused or failed one is unfinished. Only a person moves past it: by
/// changing the goal, or by writing to the agent again.
async fn governing_decline_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    goal: &AgentGoalRecordV1,
) -> Result<Option<String>, DomainStoreErrorV1> {
    if goal.status == AgentGoalStatusV1::Complete
        || goal.activation_cursor.epoch != binding.timeline_epoch
    {
        return Ok(None);
    }
    // Only this file's constant SQL is interpolated.
    sqlx::query_scalar::<_, String>(AssertSqlSafe(format!(
        "SELECT {DECLINE_STOP} FROM agent_timeline_rows AS failure \
        WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence > ?3 \
        AND {} ORDER BY sequence DESC LIMIT 1",
        standing_decline()
    )))
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(goal.activation_cursor.sequence)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_goal_governing_decline", error))
}

/// The most of a tool's name a goal's detail keeps: past any provider's own
/// limit, so it clips only a malformed name.
const STOP_TOOL_NAME_CHARS: usize = 128;

/// How the stopping row read as `stop` stops a goal: a failed turn or session
/// fails it; a cancellation or a request a person declined pauses it. The
/// detail is `stop`, the kind of stop, and for a tool also the tool as its row
/// names it, so a reader can tell what stopped the goal before resuming it.
/// It never carries a tool's input.
fn stopped_by(stop: &str, tool: Option<&str>) -> (AgentGoalStatusV1, String) {
    let status = match stop {
        "turn_failed" | "session_failed" | "session_exited" => AgentGoalStatusV1::Failed,
        _ => AgentGoalStatusV1::Paused,
    };
    let detail = match tool {
        Some(name) => {
            let mut chars = name.chars();
            let kept: String = chars.by_ref().take(STOP_TOOL_NAME_CHARS).collect();
            let clipped = if chars.next().is_some() { "…" } else { "" };
            format!("{stop}: {kept}{clipped}")
        }
        None => stop.to_owned(),
    };
    (status, detail)
}

/// The active goal of `agent_id` at `revision`, if it has one.
async fn active_at_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    revision: u64,
) -> Result<Option<AgentGoalRecordV1>, DomainStoreErrorV1> {
    Ok(read_on(connection, agent_id)
        .await?
        .filter(|goal| goal.status == AgentGoalStatusV1::Active && goal.revision == revision))
}

/// Goes on with the goal of `binding`'s agent when `closing`, the row that
/// closed a start nobody answered, is all that failed it: the provider has
/// that start's message, so its turn did not fail there (#4817). A goal that
/// anything else stopped, or that someone set since, stays as it is.
pub(crate) async fn go_on_after_confirmed_start_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    closing: &AgentTimelineItemIdV1,
    observed_at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let Some(mut goal) = read_on(connection, &binding.agent_id)
        .await?
        .filter(|goal| {
            goal.status == AgentGoalStatusV1::Failed
                && goal.activation_cursor.epoch == binding.timeline_epoch
                && matches!(
                    goal.detail.as_deref(),
                    Some("turn_failed" | AGENT_GOAL_START_UNCONFIRMED_DETAIL)
                )
        })
    else {
        return Ok(());
    };
    let since_set = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 \
           AND item_id = ?3 AND sequence > ?4)",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(closing.as_str())
    .bind(goal.activation_cursor.sequence)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_goal_lost_start", error))?;
    if !since_set || stopping_row_on(connection, binding, &goal).await?.is_some() {
        return Ok(());
    }
    goal.revision = next_revision(goal.revision)?;
    goal.status = AgentGoalStatusV1::Active;
    goal.detail = None;
    goal.updated_at_ms = observed_at_ms.max(goal.updated_at_ms);
    save_on(connection, &goal).await
}

/// The newest stopping row since `goal` was set, as the kind of stop it
/// names and, for a tool, the tool's name. What closed a start its provider
/// has after all stops nothing, nor does the end of a turn told after another
/// one began (#4817).
async fn stopping_row_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    goal: &AgentGoalRecordV1,
) -> Result<Option<(String, Option<String>)>, DomainStoreErrorV1> {
    let mut before = i64::MAX;
    while let Some((row, stop, tool)) =
        stopping_row_before_on(connection, binding, goal, before).await?
    {
        if !went_on_after_on(connection, binding, &row).await?
            && !ended_behind_another_on(connection, binding, &row).await?
        {
            return Ok(Some((stop, tool)));
        }
        before = row.cursor.sequence;
    }
    Ok(None)
}

async fn stopping_row_before_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    goal: &AgentGoalRecordV1,
    before: i64,
) -> Result<Option<(AgentTimelineRowV1, String, Option<String>)>, DomainStoreErrorV1> {
    // A stopping row is a failed or canceled turn or session, a canceled
    // tool, or a request a person declined. A later ready/success event
    // cannot hide it until an explicit goal resume
    // or an accepted recovery of that exact failed input; this also covers a
    // missed broadcast. A failed tool is not one: the agent saw the result in
    // its turn and assesses it. A person's "no" is the answer Dure delivered,
    // one row for every provider; providers report a denied call as an
    // ordinary failed tool, or tie the prompt to no tool at all. It stops the
    // goal only while it stands: the person's own message after it moves
    // past it, as it does for the guard in `put_on`.
    // Only this file's constant SQL is interpolated.
    let row = sqlx::query(AssertSqlSafe(format!("SELECT timeline_epoch, sequence, item_id, turn_id, \
        client_message_id, provider_message_id, body_json, created_at_ms, \
        CASE json_extract(body_json, '$.type') \
        WHEN 'tool' THEN 'tool_' || json_extract(body_json, '$.state') \
        WHEN 'pending_answer' THEN {DECLINE_STOP} \
        ELSE json_extract(body_json, '$.state') END AS stop, \
        CASE json_extract(body_json, '$.type') WHEN 'tool' THEN json_extract(body_json, '$.name') END AS tool \
        FROM agent_timeline_rows AS failure \
        WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence > ?3 AND sequence < ?4 \
        AND ((json_extract(body_json, '$.type') = 'lifecycle' \
        AND json_extract(body_json, '$.state') IN ('turn_failed', 'turn_canceled', 'session_failed', 'session_exited')) \
        OR (json_extract(body_json, '$.type') = 'tool' AND json_extract(body_json, '$.state') = 'canceled') \
        OR {standing_decline}) \
        AND NOT EXISTS (SELECT 1 FROM agent_recoveries AS recovery \
            JOIN agent_turn_effects AS effect \
              ON effect.interaction_session_id = failure.interaction_session_id \
             AND effect.client_message_id = json_extract(recovery.record_json, '$.continuation.intent.clientMessageId') \
            WHERE json_extract(recovery.record_json, '$.source.interactionSessionId') = failure.interaction_session_id \
              AND json_extract(recovery.record_json, '$.failure.itemId') = failure.item_id \
              AND effect.state = 'accepted') \
        ORDER BY sequence DESC LIMIT 1", standing_decline = standing_decline())))
        .bind(binding.interaction_session_id.as_str()).bind(binding.timeline_epoch.as_str())
        .bind(goal.activation_cursor.sequence).bind(before).fetch_optional(&mut *connection).await
        .map_err(|error| map_sqlx("read_goal_terminal_boundary", error))?;
    row.map(|row| {
        let corrupt = |error| corrupt_row("agent_timeline_rows", error);
        let stop = row.try_get("stop").map_err(corrupt)?;
        let tool = row.try_get("tool").map_err(corrupt)?;
        Ok((timeline_row_from_row(row)?, stop, tool))
    })
    .transpose()
}

/// Settles `goal` when its conversation stopped it, and returns it settled:
/// a new timeline pauses it, and the newest stopping row since it was set
/// fails or pauses it ([`stopped_by`]). `None` when nothing stops it. The
/// preparation of the goal's next turn applies it, and so does a goal whose
/// conversation has no provider to start that turn, before it asks for one
/// (#3306).
async fn settle_if_stopped_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    goal: &AgentGoalRecordV1,
    observed_at_ms: i64,
) -> Result<Option<AgentGoalRecordV1>, DomainStoreErrorV1> {
    let (status, detail) = if goal.activation_cursor.epoch != binding.timeline_epoch {
        (AgentGoalStatusV1::Paused, "conversation_changed".to_owned())
    } else {
        match stopping_row_on(connection, binding, goal).await? {
            Some((stop, tool)) => stopped_by(&stop, tool.as_deref()),
            None => return Ok(None),
        }
    };
    settle_on(connection, goal.clone(), status, &detail, observed_at_ms)
        .await
        .map(Some)
}

async fn runs_in_terminal_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    Ok(
        crate::agent_runtime_transition::selection_on(connection, agent_id)
            .await?
            .is_some_and(|selection| {
                selection.interaction_profile == AgentInteractionProfileV1::NativeCli
            }),
    )
}

async fn pause_in_terminal_on(
    connection: &mut SqliteConnection,
    goal: AgentGoalRecordV1,
    observed_at_ms: i64,
) -> Result<AgentGoalRecordV1, DomainStoreErrorV1> {
    let paused = settle_on(
        connection,
        goal,
        AgentGoalStatusV1::Paused,
        AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL,
        observed_at_ms,
    )
    .await?;
    // Nobody's pause: after switching back to Chat, both a person's Resume and
    // the agent's own update can lift it.
    record_pauser_on(connection, &paused, None).await?;
    Ok(paused)
}

/// Pauses an active goal when its agent commits a runtime selection in a
/// native CLI terminal, where automatic goal continuation does not run. Leaves
/// paused, complete, or failed goals untouched.
pub(crate) async fn settle_for_selection_on(
    connection: &mut SqliteConnection,
    selection: &AgentRuntimeSelectionV1,
    observed_at_ms: i64,
) -> Result<Option<AgentGoalRecordV1>, DomainStoreErrorV1> {
    if selection.interaction_profile != AgentInteractionProfileV1::NativeCli {
        return Ok(None);
    }
    let Some(goal) = read_on(connection, &selection.agent_id).await? else {
        return Ok(None);
    };
    if goal.status != AgentGoalStatusV1::Active {
        return Ok(None);
    }
    pause_in_terminal_on(connection, goal, observed_at_ms)
        .await
        .map(Some)
}

async fn prepare_on(
    checks: &crate::agent_history_index::Checks,
    connection: &mut SqliteConnection,
    request: &AgentGoalTurnRequestV1,
) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    let Some(goal) = active_at_on(connection, &request.agent_id, request.goal_revision).await?
    else {
        return Ok(None);
    };
    if runs_in_terminal_on(connection, &request.agent_id).await? {
        pause_in_terminal_on(connection, goal, request.intent.requested_at_ms).await?;
        return Ok(None);
    }
    let binding = binding_for_agent_on(connection, &request.agent_id)
        .await?
        .ok_or_else(|| DomainStoreErrorV1::NotFound {
            entity: "agent_interaction",
            id: request.agent_id.to_string(),
        })?;
    if binding.interaction_session_id != request.intent.interaction_session_id {
        return Err(conflict(
            &request.agent_id,
            "goal continuation belongs to another conversation",
        ));
    }
    // A failed turn may still be recovered after history verification.
    if checks.contains(&binding)
        || timeline_cursor_on(connection, &binding).await? != request.expected_cursor
    {
        return Ok(None);
    }
    if settle_if_stopped_on(connection, &binding, &goal, request.intent.requested_at_ms)
        .await?
        .is_some()
    {
        return Ok(None);
    }
    if !automatic_turn_ready_on(connection, &binding).await? {
        return Ok(None);
    }
    record_goal_turn_intent_on(connection, &request.intent, &goal.objective, goal.revision)
        .await
        .map(Some)
}

async fn settle_stopped_on(
    checks: &crate::agent_history_index::Checks,
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    expected_revision: u64,
    observed_at_ms: i64,
) -> Result<Option<AgentGoalRecordV1>, DomainStoreErrorV1> {
    let Some(goal) = active_at_on(connection, agent_id, expected_revision).await? else {
        return Ok(None);
    };
    if runs_in_terminal_on(connection, agent_id).await? {
        return pause_in_terminal_on(connection, goal, observed_at_ms)
            .await
            .map(Some);
    }
    let Some(binding) = binding_for_agent_on(connection, agent_id).await? else {
        return Ok(None);
    };
    if checks.contains(&binding) {
        return Ok(None);
    }
    settle_if_stopped_on(connection, &binding, &goal, observed_at_ms).await
}

impl AgentGoalStore for SqliteDomainStore {
    fn agent_goal<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentGoalRecordV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_agent_goal", error))?;
            read_on(&mut connection, agent_id).await
        })
    }

    fn put_agent_goal<'a>(
        &'a self,
        request: &'a AgentGoalPutRequestV1,
        writer: AgentGoalWriter,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, AgentGoalRecordV1> {
        Box::pin(async move {
            request.validate()?;
            if observed_at_ms < 0 {
                return Err(DomainStoreErrorV1::InvalidRecord {
                    field: "observedAtMs",
                    reason: "must be nonnegative".into(),
                });
            }
            let mut connection = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("put_agent_goal", error))?;
            let result = put_on(&mut connection, request, writer, observed_at_ms).await?;
            connection
                .commit()
                .await
                .map_err(|error| map_sqlx("put_agent_goal", error))?;
            Ok(result)
        })
    }

    fn active_agent_goals(&self) -> DomainStoreFuture<'_, Vec<AgentGoalRecordV1>> {
        Box::pin(async move {
            sqlx::query_scalar::<_, String>(
                "SELECT record_json FROM agent_goals WHERE status = 'active' ORDER BY agent_id",
            )
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_active_agent_goals", error))?
            .iter()
            .map(|source| decode(source))
            .collect()
        })
    }

    fn prepare_agent_goal_turn<'a>(
        &'a self,
        request: &'a AgentGoalTurnRequestV1,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>> {
        Box::pin(async move {
            request.intent.validate()?;
            request.expected_cursor.validate()?;
            let mut connection = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("prepare_agent_goal_turn", error))?;
            let result = prepare_on(&self.history_checks, &mut connection, request).await?;
            connection
                .commit()
                .await
                .map_err(|error| map_sqlx("prepare_agent_goal_turn", error))?;
            Ok(result)
        })
    }

    fn settle_stopped_agent_goal<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        expected_revision: u64,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentGoalRecordV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("settle_stopped_agent_goal", error))?;
            let result = settle_stopped_on(
                &self.history_checks,
                &mut connection,
                agent_id,
                expected_revision,
                observed_at_ms,
            )
            .await?;
            connection
                .commit()
                .await
                .map_err(|error| map_sqlx("settle_stopped_agent_goal", error))?;
            Ok(result)
        })
    }

    fn fail_agent_goal<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        expected_revision: u64,
        detail: &'a str,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentGoalRecordV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("fail_agent_goal", error))?;
            let result = async {
                let Some(goal) = active_at_on(&mut connection, agent_id, expected_revision).await?
                else {
                    return Ok(None);
                };
                settle_on(
                    &mut connection,
                    goal,
                    AgentGoalStatusV1::Failed,
                    detail,
                    observed_at_ms,
                )
                .await
                .map(Some)
            }
            .await?;
            connection
                .commit()
                .await
                .map_err(|error| map_sqlx("fail_agent_goal", error))?;
            Ok(result)
        })
    }
}
