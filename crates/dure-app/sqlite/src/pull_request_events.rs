//! Pull request events the backend observed, and the Runs it watches for them.

use dure_app::{
    AgentIdV1, BranchRunV1, DomainStoreErrorV1, OperationIdV1, PullRequestEventRecordV1,
    PullRequestEventV1,
};
use sqlx::Row;

use crate::SqliteDomainStore;
use crate::error::{corrupt_identifier, map_sqlx, serialization};
use crate::schema::{begin_immediate, finish_transaction};

/// One row per fact. `sequence` is the append order a later reader resumes
/// from; `event_id` keeps a fact from being recorded twice.
pub(crate) const CREATE_PULL_REQUEST_EVENTS: &str = r#"
CREATE TABLE IF NOT EXISTS pull_request_events (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    run_operation_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    occurred_at_ms INTEGER NOT NULL CHECK (occurred_at_ms >= 0),
    event_json TEXT NOT NULL CHECK (json_valid(event_json))
)
"#;

pub(crate) const CREATE_PULL_REQUEST_EVENTS_RUN_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    pull_request_events_run_idx ON pull_request_events(run_operation_id, sequence)";

/// The observer reads only recent Runs, so a pass never scans every Run the
/// store has kept.
pub(crate) const CREATE_AGENT_SPAWN_RECEIPTS_CREATED_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    agent_spawn_receipts_created_idx ON agent_spawn_receipts(created_at_ms)";

/// Run lists the observer and the Run listing ask about at once. A busy
/// backend starts several hundred branch Runs in 30 days.
const MAX_RUNS_PER_READ: usize = 2048;

impl SqliteDomainStore {
    /// Record each event that is not recorded yet, in order, and return how
    /// many were new. Every event is validated before any is written.
    pub async fn record_pull_request_events(
        &self,
        events: &[PullRequestEventV1],
    ) -> Result<usize, DomainStoreErrorV1> {
        let mut rows = Vec::with_capacity(events.len());
        for event in events {
            event.validate()?;
            let source = serde_json::to_string(event)
                .map_err(|error| serialization("pull request event", error))?;
            rows.push((event, source));
        }
        if rows.is_empty() {
            return Ok(0);
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("record_pull_request_events", error))?;
        begin_immediate(&mut connection, "record_pull_request_events").await?;
        let result = async {
            let mut recorded = 0;
            for (event, source) in &rows {
                recorded += sqlx::query(
                    "INSERT INTO pull_request_events \
                     (event_id, run_operation_id, kind, occurred_at_ms, event_json) \
                     VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(event_id) DO NOTHING",
                )
                .bind(&event.event_id)
                .bind(event.subject.run.as_str())
                .bind(event.kind.code())
                .bind(event.occurred_at_ms)
                .bind(source)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("write_pull_request_event", error))?
                .rows_affected() as usize;
            }
            Ok(recorded)
        }
        .await;
        finish_transaction(&mut connection, "record_pull_request_events", result).await
    }

    /// The events recorded for these Runs, in append order. At most
    /// [`MAX_RUNS_PER_READ`] Runs are asked about; the rest are ignored.
    pub async fn pull_request_events_of_runs(
        &self,
        runs: &[OperationIdV1],
    ) -> Result<Vec<PullRequestEventRecordV1>, DomainStoreErrorV1> {
        if runs.is_empty() {
            return Ok(Vec::new());
        }
        let runs: Vec<&str> = runs
            .iter()
            .take(MAX_RUNS_PER_READ)
            .map(OperationIdV1::as_str)
            .collect();
        let runs = serde_json::to_string(&runs)
            .map_err(|error| serialization("pull request event runs", error))?;
        let rows = sqlx::query(
            "SELECT sequence, event_json FROM pull_request_events \
             WHERE run_operation_id IN (SELECT value FROM json_each(?1)) ORDER BY sequence",
        )
        .bind(runs)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_pull_request_events", error))?;
        rows.iter()
            .map(|row| {
                let event = serde_json::from_str(&row.get::<String, _>("event_json"))
                    .map_err(|error| serialization("pull request event record", error))?;
                Ok(PullRequestEventRecordV1 {
                    sequence: row.get("sequence"),
                    event,
                })
            })
            .collect()
    }

    /// Succeeded Runs started at or after `since_ms` that were given their own
    /// branch and recorded its checkout, newest first, at most
    /// [`MAX_RUNS_PER_READ`].
    pub async fn branch_runs_since(
        &self,
        since_ms: i64,
    ) -> Result<Vec<BranchRunV1>, DomainStoreErrorV1> {
        let rows = sqlx::query(
            r#"SELECT operation_id, created_at_ms,
                   json_extract(receipt_json, '$.plan.agentId') AS agent_id,
                   json_extract(receipt_json, '$.plan.request.worktree.branch') AS branch,
                   json_extract(receipt_json, '$.checkoutRegistration.instance.canonicalPath') AS checkout_path,
                   json_extract(receipt_json, '$.checkoutRegistration.instance.gitCommonDir') AS git_common_dir
               FROM agent_spawn_receipts INDEXED BY agent_spawn_receipts_created_idx
               WHERE created_at_ms >= ?1 AND state = 'succeeded'
                 AND json_extract(receipt_json, '$.plan.request.worktree.kind') IN ('dedicated', 'existing_checkout')
                 AND json_extract(receipt_json, '$.checkoutRegistration') IS NOT NULL
               ORDER BY created_at_ms DESC, operation_id LIMIT ?2"#,
        )
        .bind(since_ms)
        .bind(MAX_RUNS_PER_READ as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_branch_runs", error))?;
        rows.iter()
            .filter_map(|row| {
                let text = |column: &str| row.get::<Option<String>, _>(column);
                let (Some(agent_id), Some(branch), Some(checkout_path), Some(git_common_dir)) = (
                    text("agent_id"),
                    text("branch"),
                    text("checkout_path"),
                    text("git_common_dir"),
                ) else {
                    return None;
                };
                Some((row, agent_id, branch, checkout_path, git_common_dir))
            })
            .map(|(row, agent_id, branch, checkout_path, git_common_dir)| {
                Ok(BranchRunV1 {
                    run: OperationIdV1::new(row.get::<String, _>("operation_id")).map_err(
                        |error| corrupt_identifier("agent_spawn_receipts.operation_id", error),
                    )?,
                    agent_id: AgentIdV1::new(agent_id).map_err(|error| {
                        corrupt_identifier("agent_spawn_receipts.plan.agentId", error)
                    })?,
                    branch,
                    checkout_path,
                    git_common_dir,
                    started_at_ms: row.get("created_at_ms"),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        CURRENT_STORE_SCHEMA_VERSION, DomainStore, PullRequestEventKindV1,
        PullRequestEventSubjectV1, PullRequestRefV1,
    };
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;

    fn event(kind: PullRequestEventKindV1, number: u64, run: &str) -> PullRequestEventV1 {
        PullRequestEventV1::observed(
            kind,
            PullRequestRefV1 {
                repository: "example/app".into(),
                number,
                url: format!("https://github.com/example/app/pull/{number}"),
                head_branch: "agent/fix".into(),
            },
            PullRequestEventSubjectV1 {
                agent_id: AgentIdV1::new("agent-1").unwrap(),
                run: OperationIdV1::new(run).unwrap(),
            },
            10,
            20,
        )
    }

    fn run(id: &str) -> OperationIdV1 {
        OperationIdV1::new(id).unwrap()
    }

    #[tokio::test]
    async fn a_fact_is_recorded_once_even_after_the_store_reopens() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let opened = event(PullRequestEventKindV1::Opened, 12, "spawn-1");
        assert_eq!(
            store
                .record_pull_request_events(&[opened.clone(), opened.clone()])
                .await
                .unwrap(),
            1
        );
        store.close().await;

        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        let merged = event(PullRequestEventKindV1::Merged, 12, "spawn-1");
        assert_eq!(
            reopened
                .record_pull_request_events(&[opened.clone(), merged.clone()])
                .await
                .unwrap(),
            1
        );
        reopened
            .record_pull_request_events(&[event(PullRequestEventKindV1::Opened, 30, "spawn-2")])
            .await
            .unwrap();

        let recorded = reopened
            .pull_request_events_of_runs(&[run("spawn-1"), run("spawn-9")])
            .await
            .unwrap();
        assert_eq!(
            recorded
                .iter()
                .map(|record| &record.event)
                .collect::<Vec<_>>(),
            [&opened, &merged]
        );
        assert!(recorded[0].sequence < recorded[1].sequence);
    }

    #[tokio::test]
    async fn an_invalid_event_records_nothing() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let mut invalid = event(PullRequestEventKindV1::Merged, 13, "spawn-1");
        invalid.event_id = "made-up".into();
        assert!(
            store
                .record_pull_request_events(&[
                    event(PullRequestEventKindV1::Opened, 13, "spawn-1"),
                    invalid,
                ])
                .await
                .is_err()
        );
        assert!(
            store
                .pull_request_events_of_runs(&[run("spawn-1")])
                .await
                .unwrap()
                .is_empty()
        );
    }

    async fn insert_receipt(
        store: &SqliteDomainStore,
        id: &str,
        created_at_ms: i64,
        receipt: serde_json::Value,
        state: &str,
    ) {
        sqlx::query(
            "INSERT INTO agent_spawn_receipts (operation_id, idempotency_key, plan_token, state, \
             last_sequence, receipt_json, created_at_ms, updated_at_ms) \
             VALUES (?1, ?2, 'token', ?3, 1, ?4, ?5, ?5)",
        )
        .bind(id)
        .bind(format!("key-{id}"))
        .bind(state)
        .bind(receipt.to_string())
        .bind(created_at_ms)
        .execute(&store.pool)
        .await
        .unwrap();
    }

    fn receipt(agent: &str, worktree: serde_json::Value, checkout: bool) -> serde_json::Value {
        let mut receipt =
            json!({ "plan": { "agentId": agent, "request": { "worktree": worktree } } });
        if checkout {
            receipt["checkoutRegistration"] = json!({
                "repositoryPath": "/work/app",
                "instance": {
                    "canonicalPath": format!("/work/app/.worktrees/{agent}"),
                    "gitCommonDir": "/work/app/.git"
                }
            });
        }
        receipt
    }

    #[tokio::test]
    async fn branch_runs_are_recent_succeeded_runs_with_their_own_checked_out_branch() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let dedicated = json!({ "kind": "dedicated", "branch": "agent/a", "base_commit_sha": "a" });
        insert_receipt(
            &store,
            "spawn-old",
            50,
            receipt("agent-old", dedicated.clone(), true),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-a",
            200,
            receipt("agent-a", dedicated, true),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-b",
            300,
            receipt(
                "agent-b",
                json!({ "kind": "existing_checkout", "branch": "agent/b" }),
                true,
            ),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-root",
            300,
            receipt("agent-root", json!({ "kind": "project_root" }), true),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-unclaimed",
            300,
            receipt(
                "agent-c",
                json!({ "kind": "dedicated", "branch": "agent/c" }),
                false,
            ),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-failed",
            300,
            receipt(
                "agent-d",
                json!({ "kind": "dedicated", "branch": "agent/d" }),
                true,
            ),
            "retry_required",
        )
        .await;

        let runs = store.branch_runs_since(100).await.unwrap();
        assert_eq!(
            runs,
            [
                BranchRunV1 {
                    run: run("spawn-b"),
                    agent_id: AgentIdV1::new("agent-b").unwrap(),
                    branch: "agent/b".into(),
                    checkout_path: "/work/app/.worktrees/agent-b".into(),
                    git_common_dir: "/work/app/.git".into(),
                    started_at_ms: 300,
                },
                BranchRunV1 {
                    run: run("spawn-a"),
                    agent_id: AgentIdV1::new("agent-a").unwrap(),
                    branch: "agent/a".into(),
                    checkout_path: "/work/app/.worktrees/agent-a".into(),
                    git_common_dir: "/work/app/.git".into(),
                    started_at_ms: 200,
                },
            ]
        );
        assert!(store.branch_runs_since(400).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn schema_sixty_two_gains_the_event_table_and_the_run_time_index() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP INDEX agent_spawn_receipts_created_idx",
            "DROP TABLE pull_request_events",
            "UPDATE store_metadata SET schema_version = 62",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        migrated
            .record_pull_request_events(&[event(PullRequestEventKindV1::Opened, 12, "spawn-1")])
            .await
            .unwrap();
        assert!(migrated.branch_runs_since(0).await.unwrap().is_empty());
    }
}
