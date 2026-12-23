use std::collections::BTreeMap;

use dure_app::{DomainStoreErrorV1, OperationIdV1, ScheduleRunSummaryV1};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::SqliteDomainStore;
use crate::error::{corrupt_row, map_sqlx, storage};

impl SqliteDomainStore {
    /// Titles for one page of Runs. A later edit to a schedule must not
    /// describe an older occurrence. Neither prompts nor results are read.
    pub async fn schedule_run_names(
        &self,
        operations: &[OperationIdV1],
    ) -> Result<BTreeMap<String, String>, DomainStoreErrorV1> {
        if operations.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT o.operation_id, s.name FROM schedule_occurrences o
             JOIN schedules s ON s.schedule_id = o.schedule_id AND s.revision = o.schedule_revision
             WHERE s.deleted_at_ms IS NULL AND o.operation_id IN (",
        );
        let mut ids = query.separated(", ");
        for operation in operations {
            ids.push_bind(operation.as_str());
        }
        query.push(")");
        let names = query
            .build_query_as::<(String, String)>()
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_schedule_run_names", error))?;
        Ok(names.into_iter().collect())
    }
}

/// Read the retained canonical Dispatch result; no live session or workspace is required.
pub(crate) async fn inspect(
    pool: &SqlitePool,
    key: &str,
) -> Result<Option<(ScheduleRunSummaryV1, Option<String>)>, DomainStoreErrorV1> {
    let row = sqlx::query(r#"SELECT task.run_id, dispatch.task_id, dispatch.dispatch_id,
        dispatch.generation, authority.workspace_id, authority.blocked_by,
        dispatch.state, dispatch.completion_result
        FROM schedule_occurrences AS occurrence
        JOIN workflow_dispatches AS dispatch ON dispatch.dispatch_id = occurrence.dispatch_id
        JOIN workflow_tasks AS task ON task.task_id = dispatch.task_id
        JOIN workflow_interaction_authorities AS authority ON authority.dispatch_id = dispatch.dispatch_id
        WHERE occurrence.idempotency_key = ?1"#)
        .bind(key).fetch_optional(pool).await.map_err(|e| map_sqlx("inspect_schedule_run", e))?;
    let Some(row) = row else { return Ok(None) };
    let read_error = |error| corrupt_row("schedule run", error);
    let state: String = row.try_get("state").map_err(read_error)?;
    let completed = match state.as_str() {
        "completed" => true,
        "starting" => false,
        _ => return Err(storage("corrupt_schedule_run", "unknown Dispatch state")),
    };
    let generation: i64 = row.try_get("generation").map_err(read_error)?;
    let summary = ScheduleRunSummaryV1 {
        run_id: row.try_get("run_id").map_err(read_error)?,
        task_id: row.try_get("task_id").map_err(read_error)?,
        dispatch_id: row.try_get("dispatch_id").map_err(read_error)?,
        generation: u64::try_from(generation)
            .map_err(|_| storage("corrupt_schedule_run", "invalid generation"))?,
        workspace_id: row.try_get("workspace_id").map_err(read_error)?,
        completed,
        blocked_by: row.try_get("blocked_by").map_err(read_error)?,
    };
    Ok(Some((
        summary,
        row.try_get("completion_result").map_err(read_error)?,
    )))
}
