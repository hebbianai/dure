//! Pull request events the backend observed, and the Runs it watches for them.

use dure_app::{
    AgentIdV1, BranchRunChangesV1, BranchRunV1, DomainStoreErrorV1, OperationIdV1,
    PullRequestEventRecordV1, PullRequestEventV1,
};
use sqlx::Row;

use crate::SqliteDomainStore;
use crate::agent_runtime_removal::{PRESENT_AGENT, completed_removal_predicate};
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

pub(crate) const CREATE_PULL_REQUEST_EVENTS_URL_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    pull_request_events_url_idx ON pull_request_events(json_extract(event_json, '$.pullRequest.url'))";

pub(crate) const CREATE_PULL_REQUEST_EVENTS_AGENT_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    pull_request_events_agent_idx ON pull_request_events(json_extract(event_json, '$.subject.agentId'))";

// Keep both halves of a listing (subject to URLs, URLs to history) independent
// of the number of pushes. The last check is a separate seek per URL.
pub(crate) const CREATE_RUN_HISTORY_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    pull_request_events_run_history_idx ON pull_request_events(run_operation_id) \
    WHERE kind <> 'pr.checks'";
pub(crate) const CREATE_AGENT_HISTORY_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    pull_request_events_agent_history_idx ON pull_request_events(json_extract(event_json, '$.subject.agentId')) \
    WHERE kind <> 'pr.checks'";
pub(crate) const CREATE_URL_KIND_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    pull_request_events_url_kind_idx ON pull_request_events(json_extract(event_json, '$.pullRequest.url'), kind, sequence)";

/// The observer reads only the Runs that changed since it last looked, so it
/// never scans every Run the store has kept.
pub(crate) const CREATE_AGENT_SPAWN_RECEIPTS_UPDATED_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    agent_spawn_receipts_updated_idx ON agent_spawn_receipts(updated_at_ms)";

/// Run lists the observer and the Run listing ask about at once. A busy
/// backend starts several hundred branch Runs in 30 days.
const MAX_RUNS_PER_READ: usize = 2048;

impl SqliteDomainStore {
    /// Return the events actually appended so the observer can distinguish
    /// new check results. Every event is validated before any is written.
    pub async fn record_pull_request_events<'a>(
        &self,
        events: &'a [PullRequestEventV1],
    ) -> Result<Vec<&'a PullRequestEventV1>, DomainStoreErrorV1> {
        let mut rows = Vec::with_capacity(events.len());
        for event in events {
            event.validate()?;
            // Older backends read shared rollups with a strict JSON schema.
            // The scoped ID carries their source without another JSON field.
            let mut rollup;
            let stored =
                if event.checks.is_some() && event.source == dure_app::PullRequestSourceV1::Claim {
                    rollup = event.clone();
                    rollup.source = dure_app::PullRequestSourceV1::Run;
                    &rollup
                } else {
                    event
                };
            let source = serde_json::to_string(stored)
                .map_err(|error| serialization("pull request event", error))?;
            rows.push((event, source));
        }
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("record_pull_request_events", error))?;
        begin_immediate(&mut connection, "record_pull_request_events").await?;
        let result = async {
            let mut recorded = Vec::new();
            for (event, source) in rows {
                // Compare inside the write transaction, even if a different
                // Run recorded the last result or this backend just restarted.
                if let Some(checks) = &event.checks {
                    let previous: Option<String> = sqlx::query_scalar(
                        "SELECT json_extract(event_json, '$.checks') FROM pull_request_events \
                         INDEXED BY pull_request_events_url_kind_idx WHERE kind = 'pr.checks' \
                         AND json_extract(event_json, '$.pullRequest.url') = ?1 \
                         ORDER BY sequence DESC LIMIT 1",
                    )
                    .bind(&event.pull_request.url)
                    .fetch_optional(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx("read_pull_request_checks", error))?;
                    let previous = previous
                        .as_deref()
                        .map(serde_json::from_str::<dure_app::PullRequestChecksV1>)
                        .transpose()
                        .map_err(|error| serialization("pull request checks", error))?;
                    if previous.as_ref() == Some(checks)
                        || (previous.is_none()
                            && checks.state == dure_app::PullRequestCheckStateV1::Running)
                    {
                        continue;
                    }
                }
                // Older backends select lifecycle events by indexed kind. Keep
                // claim evidence out of their cleanup path, even for a URL
                // already known to a Run.
                // Checks are shared by URL and never establish a link. Keep
                // their existing kind so both partial indexes exclude them.
                let kind = match event.source {
                    dure_app::PullRequestSourceV1::Claim if event.checks.is_none() => "claim.pr",
                    _ => event.kind.code(),
                };
                let inserted = sqlx::query(
                    "INSERT INTO pull_request_events \
                     (event_id, run_operation_id, kind, occurred_at_ms, event_json) \
                     VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(event_id) DO NOTHING",
                )
                .bind(&event.event_id)
                .bind(event.subject.run.as_str())
                .bind(kind)
                .bind(event.occurred_at_ms)
                .bind(source)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("write_pull_request_event", error))?
                .rows_affected();
                if inserted != 0 {
                    // The observer reports a close and the reopening after it
                    // together. A question asked since then still stands.
                    let reopened = event.kind == dure_app::PullRequestEventKindV1::Closed
                        && events.iter().any(|later| {
                            later.kind == dure_app::PullRequestEventKindV1::Reopened
                                && later.pull_request.url == event.pull_request.url
                                && later.occurred_at_ms >= event.occurred_at_ms
                        });
                    if !reopened && matches!(event.kind, dure_app::PullRequestEventKindV1::Closed | dure_app::PullRequestEventKindV1::Merged) {
                        sqlx::query("UPDATE pull_request_review_messages SET delivery='cancelled',reason=CASE WHEN state<>'waiting' THEN reason END
                            WHERE state IN ('waiting','notice','blocked') AND (delivery IN ('waiting','retry','uncertain','told') OR reason='reader_ended')
                            AND slot IN (SELECT slot FROM pull_request_questions WHERE json_extract(review_json,'$.url')=?)")
                            .bind(&event.pull_request.url).execute(&mut *connection).await
                            .map_err(|e| map_sqlx("write_pull_request_event", e))?;
                    }
                    recorded.push(event);
                }
            }
            Ok(recorded)
        }
        .await;
        finish_transaction(&mut connection, "record_pull_request_events", result).await
    }

    /// Lifecycle events and the last checks of each URL, in append order.
    /// Other Runs' events keep their original subjects. At most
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
        self.pull_request_history(
            "pull_request_events_run_history_idx",
            "run_operation_id IN (SELECT value FROM json_each(?1))",
            &runs,
        )
        .await
    }

    /// Lifecycle events and the last checks of this Agent's URLs, across Runs.
    pub async fn pull_request_events_of_agent(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<Vec<PullRequestEventRecordV1>, DomainStoreErrorV1> {
        self.pull_request_events_of_agents(&[agent_id.as_str()])
            .await
    }

    /// Resolve all listed agents' URLs together, including those observed
    /// through work claims that have no Run receipt.
    pub async fn pull_request_events_of_agents(
        &self,
        agents: &[&str],
    ) -> Result<Vec<PullRequestEventRecordV1>, DomainStoreErrorV1> {
        if agents.is_empty() {
            return Ok(Vec::new());
        }
        let ids = serde_json::to_string(agents)
            .map_err(|error| serialization("pull request event agents", error))?;
        self.pull_request_history(
            "pull_request_events_agent_history_idx",
            "json_extract(event_json, '$.subject.agentId') IN (SELECT value FROM json_each(?1))",
            &ids,
        )
        .await
    }

    /// Resolve the bounded set of subjects to URLs once, then look up their
    /// histories by URL. A page can omit the Run that observed a later event.
    async fn pull_request_history(
        &self,
        index: &'static str,
        subject: &'static str,
        value: &str,
    ) -> Result<Vec<PullRequestEventRecordV1>, DomainStoreErrorV1> {
        let query = format!(
            "WITH urls(url) AS (
                 SELECT DISTINCT json_extract(event_json, '$.pullRequest.url')
                 FROM pull_request_events INDEXED BY {index}
                 WHERE kind <> 'pr.checks' AND {subject}
             )
             SELECT sequence, event_json FROM pull_request_events INDEXED BY pull_request_events_url_kind_idx
             WHERE kind IN ('pr.opened', 'pr.closed', 'pr.reopened', 'pr.merged', 'claim.pr')
               AND json_extract(event_json, '$.pullRequest.url') IN (SELECT url FROM urls)
             UNION ALL
             SELECT sequence, event_json FROM pull_request_events WHERE sequence IN (
                 SELECT (SELECT sequence FROM pull_request_events INDEXED BY pull_request_events_url_kind_idx
                         WHERE kind = 'pr.checks' AND json_extract(event_json, '$.pullRequest.url') = urls.url
                         ORDER BY sequence DESC LIMIT 1)
                 FROM urls
             )
             ORDER BY sequence"
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(value)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_pull_request_events", error))?;
        rows.iter()
            .map(|row| {
                let mut event: PullRequestEventV1 =
                    serde_json::from_str(&row.get::<String, _>("event_json"))
                        .map_err(|error| serialization("pull request event record", error))?;
                if event.event_id.starts_with("claim:") {
                    event.source = dure_app::PullRequestSourceV1::Claim;
                }
                Ok(PullRequestEventRecordV1 {
                    sequence: row.get("sequence"),
                    event,
                })
            })
            .collect()
    }

    /// A removal changes the runtime close without changing the Run receipt.
    /// Recheck just the agents of branches in the current watch window.
    pub async fn removed_branch_agents(
        &self,
        agents: &[&str],
    ) -> Result<std::collections::BTreeSet<String>, DomainStoreErrorV1> {
        use crate::agent_runtime_close::{EFFECTIVE_CLOSE, REMOVAL_OWNS_CLOSE};
        if agents.is_empty() {
            return Ok(Default::default());
        }
        let agents =
            serde_json::to_string(agents).map_err(|error| serialization("branch agents", error))?;
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT selections.agent_id FROM agent_runtime_selections selections
             WHERE selections.agent_id IN (SELECT value FROM json_each(?1))
               AND EXISTS (SELECT 1 FROM agent_runtime_closes closes
                           WHERE {EFFECTIVE_CLOSE} AND {REMOVAL_OWNS_CLOSE})"
        )))
        .bind(agents)
        .fetch_all(&self.pool)
        .await
        .map(|ids| ids.into_iter().collect())
        .map_err(|error| map_sqlx("read_removed_branch_agents", error))
    }

    /// Succeeded Runs that were given their own branch and recorded its
    /// checkout, started at or after `started_since_ms`, whose receipts
    /// changed at or after `changed_since_ms`: newest change first, at most
    /// [`MAX_RUNS_PER_READ`]. A Run on a detached checkout has no branch a
    /// pull request could come from and is left out.
    ///
    /// The answer says the newest receipt change in the store, so the next
    /// read starts there and reads only what changed since.
    pub async fn branch_runs_changed_since(
        &self,
        changed_since_ms: i64,
        started_since_ms: i64,
    ) -> Result<BranchRunChangesV1, DomainStoreErrorV1> {
        let through_ms: Option<i64> =
            sqlx::query_scalar("SELECT max(updated_at_ms) FROM agent_spawn_receipts")
                .fetch_one(&self.pool)
                .await
                .map_err(|error| map_sqlx("read_branch_run_cursor", error))?;
        if through_ms.is_none_or(|through| through < changed_since_ms) {
            return Ok(BranchRunChangesV1 {
                runs: Vec::new(),
                through_ms,
            });
        }
        let rows = sqlx::query(
            r#"SELECT operation_id, created_at_ms,
                   json_extract(receipt_json, '$.plan.agentId') AS agent_id,
                   json_extract(receipt_json, '$.plan.request.worktree.branch') AS branch,
                   json_extract(receipt_json, '$.checkoutRegistration.instance.canonicalPath') AS checkout_path,
                   json_extract(receipt_json, '$.checkoutRegistration.instance.gitCommonDir') AS git_common_dir
               FROM agent_spawn_receipts INDEXED BY agent_spawn_receipts_updated_idx
               WHERE updated_at_ms >= ?1 AND created_at_ms >= ?2 AND state = 'succeeded'
                 AND json_extract(receipt_json, '$.plan.request.worktree.kind') IN ('dedicated', 'existing_checkout')
                 AND json_extract(receipt_json, '$.plan.request.worktree.branch') <> '(detached)'
                 AND json_extract(receipt_json, '$.checkoutRegistration') IS NOT NULL
               ORDER BY updated_at_ms DESC, operation_id LIMIT ?3"#,
        )
        .bind(changed_since_ms)
        .bind(started_since_ms)
        .bind(MAX_RUNS_PER_READ as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_branch_runs", error))?;
        let runs = rows
            .iter()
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
                    source: dure_app::PullRequestSourceV1::Run,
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
            .collect::<Result<_, DomainStoreErrorV1>>()?;
        Ok(BranchRunChangesV1 { runs, through_ms })
    }
}

pub(crate) const CREATE_REVIEW_STARTS: &str = "CREATE TABLE IF NOT EXISTS pull_request_review_starts (
    agent_id TEXT PRIMARY KEY NOT NULL REFERENCES agents_following_checks(agent_id) ON DELETE CASCADE,
    since_ms INTEGER NOT NULL
)";

// Keep the original switch's one-column INSERT working for older writers.
const START_REVIEWS: &str = "INSERT OR IGNORE INTO pull_request_review_starts
    SELECT agent_id, CAST(unixepoch('subsec') * 1000 AS INTEGER)
    FROM agents_following_checks WHERE agent_id = ?1";

pub(crate) const CREATE_FOLLOWERS: &str = "CREATE TABLE IF NOT EXISTS agents_following_checks (
    agent_id TEXT PRIMARY KEY NOT NULL
)";
pub(crate) const CREATE_DELIVERIES: &str = "CREATE TABLE IF NOT EXISTS pull_request_deliveries (
    url TEXT NOT NULL,
    head_commit TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    state TEXT NOT NULL,
    attempt INTEGER NOT NULL DEFAULT 0,
    input_id TEXT,
    PRIMARY KEY (url, head_commit)
)";
pub(crate) const CREATE_DELIVERY_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    pull_request_deliveries_agent_idx ON pull_request_deliveries(agent_id)";

pub(crate) const CREATE_QUEUED_INDEX: &str = "CREATE INDEX IF NOT EXISTS \
    pull_request_deliveries_queued_idx ON pull_request_deliveries(state) WHERE state IN ('queued','withdrawing')";

// Delivery rows name the recipient, not its Run. Resolve the recipient's
// opening by URL even when another agent's Run once owned the same URL.
const CLAIM_OPENING: &str = "pull_request_events e ON e.sequence = (
    SELECT sequence FROM pull_request_events INDEXED BY pull_request_events_url_kind_idx
    WHERE json_extract(event_json,'$.pullRequest.url') = d.url AND kind='claim.pr'
      AND json_extract(event_json,'$.subject.agentId') = d.agent_id
      AND json_extract(event_json,'$.kind') = 'pr.opened'
    ORDER BY sequence DESC LIMIT 1)";

impl SqliteDomainStore {
    /// Whether `agent` is known to this store and has not finished removal.
    pub async fn agent_present(&self, agent: &AgentIdV1) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(PRESENT_AGENT)
            .bind(agent.as_str())
            .fetch_one(&self.pool)
            .await
            .map_err(delivery_error)
    }

    /// Which of `agents` (among present, non-removed agents) currently follow
    /// their pull requests, and each present agent's dedicated or existing
    /// non-detached branch `(git_common_dir, branch)` when it has one.
    pub async fn follow_check_branches(
        &self,
        agents: &[&str],
    ) -> Result<
        (
            std::collections::BTreeSet<String>,
            std::collections::BTreeMap<String, (String, String)>,
        ),
        DomainStoreErrorV1,
    > {
        if agents.is_empty() {
            return Ok(Default::default());
        }
        let ids = serde_json::to_string(agents).map_err(|e| serialization("follow agents", e))?;
        let following: Vec<String> = sqlx::query_scalar(concat!(
            "SELECT f.agent_id FROM agents_following_checks AS f ",
            "JOIN agents AS a ON a.agent_id = f.agent_id ",
            "WHERE f.agent_id IN (SELECT value FROM json_each(?1)) ",
            "AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closed ",
            "INDEXED BY agent_runtime_closes_completed_removal_idx ",
            "WHERE closed.agent_id = f.agent_id AND ",
            completed_removal_predicate!("closed.removal_json"),
            ")",
        ))
        .bind(&ids)
        .fetch_all(&self.pool)
        .await
        .map_err(delivery_error)?;
        let branches: Vec<(String, String, String)> = sqlx::query_as(concat!(
            "SELECT r.planned_agent_id, ",
            "coalesce(json_extract(r.receipt_json,'$.checkoutRegistration.instance.gitCommonDir'),''), ",
            "json_extract(r.receipt_json, '$.plan.request.worktree.branch') AS branch ",
            "FROM agent_spawn_receipts AS r ",
            "INDEXED BY agent_spawn_receipts_planned_agent_id ",
            "JOIN agents AS a ON a.agent_id = r.planned_agent_id ",
            "WHERE r.planned_agent_id IN (SELECT value FROM json_each(?1)) ",
            "AND json_extract(r.receipt_json, '$.plan.request.worktree.kind') IN ('dedicated','existing_checkout') ",
            "AND branch NOT IN ('','(detached)') ",
            "AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closed ",
            "INDEXED BY agent_runtime_closes_completed_removal_idx ",
            "WHERE closed.agent_id = r.planned_agent_id AND ",
            completed_removal_predicate!("closed.removal_json"),
            ")",
        ))
        .bind(&ids)
        .fetch_all(&self.pool)
        .await
        .map_err(delivery_error)?;
        Ok((
            following.into_iter().collect(),
            branches
                .into_iter()
                .map(|(agent_id, dir, branch)| (agent_id, (dir, branch)))
                .collect(),
        ))
    }

    pub async fn check_branch(
        &self,
        agent: &AgentIdV1,
    ) -> Result<Option<(String, String)>, DomainStoreErrorV1> {
        sqlx::query_as(
            "SELECT coalesce(json_extract(receipt_json,'$.checkoutRegistration.instance.gitCommonDir'),''),
                    json_extract(receipt_json, '$.plan.request.worktree.branch') AS branch
             FROM agent_spawn_receipts WHERE planned_agent_id=?1
             AND json_extract(receipt_json, '$.plan.request.worktree.kind') IN ('dedicated','existing_checkout')
             AND branch NOT IN ('','(detached)')",
        ).bind(agent.as_str()).fetch_optional(&self.pool).await.map_err(delivery_error)
    }

    pub async fn follow_checks(
        &self,
        agent: &AgentIdV1,
        on: bool,
    ) -> Result<(), DomainStoreErrorV1> {
        self.set_agent_switch(
            agent,
            if on {
                &[
                    "INSERT OR IGNORE INTO agents_following_checks VALUES (?1)",
                    START_REVIEWS,
                ]
            } else {
                &["DELETE FROM agents_following_checks WHERE agent_id = ?1"]
            },
            "follow_checks",
        )
        .await
    }

    pub async fn following_agents(
        &self,
    ) -> Result<std::collections::BTreeSet<String>, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT agent_id FROM agents_following_checks")
            .fetch_all(&self.pool)
            .await
            .map(|ids| ids.into_iter().collect())
            .map_err(delivery_error)
    }

    pub async fn follows_checks(&self, agent: &AgentIdV1) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM agents_following_checks WHERE agent_id = ?1)",
        )
        .bind(agent.as_str())
        .fetch_one(&self.pool)
        .await
        .map_err(delivery_error)
    }

    /// Look up the opening for the branch source that supplied the answer.
    pub async fn check_recipient(
        &self,
        url: &str,
        head: &str,
        claim_owner: Option<&dure_app::PullRequestEventSubjectV1>,
    ) -> Result<Option<(AgentIdV1, i64)>, DomainStoreErrorV1> {
        let mut opening = format!("pr.opened:{url}");
        if let Some(owner) = claim_owner {
            opening = owner.claim_event_id(&opening);
        }
        sqlx::query_as::<_, (String, i64)>(
            "SELECT f.agent_id, coalesce(d.attempt,0) FROM agents_following_checks f
             LEFT JOIN pull_request_deliveries d ON d.url=?1 AND d.head_commit=?2
             WHERE f.agent_id = (
               SELECT json_extract(event_json, '$.subject.agentId') FROM pull_request_events
               WHERE event_id = ?3 AND kind = ?4)
             AND coalesce(d.state,'') NOT IN ('told','uncertain','cancelled','withdrawing')",
        )
        .bind(url)
        .bind(head)
        .bind(opening)
        .bind(if claim_owner.is_some() {
            "claim.pr"
        } else {
            "pr.opened"
        })
        .fetch_optional(&self.pool)
        .await
        .map_err(delivery_error)?
        .map(|(id, attempt)| {
            AgentIdV1::new(id)
                .map(|agent| (agent, attempt))
                .map_err(|e| corrupt_identifier("agent_id", e))
        })
        .transpose()
    }

    /// A switch set by an older version starts reviews on first observation.
    pub async fn review_start(&self, agent: &AgentIdV1) -> Result<Option<i64>, DomainStoreErrorV1> {
        let read = || {
            sqlx::query_scalar("SELECT since_ms FROM pull_request_review_starts WHERE agent_id=?1")
                .bind(agent.as_str())
                .fetch_optional(&self.pool)
        };
        if let Some(start) = read().await.map_err(delivery_error)? {
            return Ok(Some(start));
        }
        sqlx::query(START_REVIEWS)
            .bind(agent.as_str())
            .execute(&self.pool)
            .await
            .map_err(delivery_error)?;
        read().await.map_err(delivery_error)
    }

    /// The batch key and attempt identify a message across an inbox write
    /// and its separate delivery receipt.
    pub async fn review_batches(
        &self,
        url: &str,
    ) -> Result<Vec<(String, String, i64)>, DomainStoreErrorV1> {
        sqlx::query_as(
            "SELECT head_commit, state, attempt FROM pull_request_deliveries
            WHERE url=?1 AND head_commit GLOB 'reviews:*' AND state <> 'withdrawn'",
        )
        .bind(url)
        .fetch_all(&self.pool)
        .await
        .map_err(delivery_error)
    }

    pub async fn check_delivery(
        &self,
        url: &str,
        head: &str,
    ) -> Result<Option<String>, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT state FROM pull_request_deliveries WHERE url=?1 AND head_commit=?2",
        )
        .bind(url)
        .bind(head)
        .fetch_optional(&self.pool)
        .await
        .map_err(delivery_error)
    }

    pub async fn record_check_delivery(
        &self,
        agent: &AgentIdV1,
        url: &str,
        head: &str,
        state: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query(
            "INSERT INTO pull_request_deliveries (url, head_commit, agent_id, state)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(url, head_commit) DO UPDATE SET state = excluded.state,
               agent_id = CASE WHEN state='withdrawn' THEN excluded.agent_id ELSE agent_id END,
               attempt = attempt + (excluded.state = 'withdrawn')
             WHERE state <> excluded.state AND state NOT IN ('told','cancelled')
             AND NOT (state='queued' AND excluded.state IN ('retry','unavailable','waiting_agent'))
             AND (state<>'withdrawing' OR excluded.state IN ('told','uncertain','withdrawn'))",
        )
        .bind(url)
        .bind(head)
        .bind(agent.as_str())
        .bind(state)
        .execute(&self.pool)
        .await
        .map(|_| ())
        .map_err(delivery_error)
    }

    /// Remember the input before handing it to Chat. A runtime move can
    /// then identify exactly which deliveries it cancels in the queue.
    pub async fn queue_check_delivery(
        &self,
        url: &str,
        head: &str,
        input: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query("UPDATE pull_request_deliveries SET state='queued', input_id=?3
            WHERE url=?1 AND head_commit=?2 AND state IN ('waiting','waiting_agent','retry','unavailable')")
            .bind(url).bind(head).bind(input).execute(&self.pool).await.map(|_|()).map_err(delivery_error)
    }

    /// Waiting messages survive observer restarts. An old opening alone
    /// cannot tell us whether the recipient still holds this branch.
    pub async fn waiting_claim_deliveries(
        &self,
    ) -> Result<Vec<(AgentIdV1, String, String, String, bool)>, DomainStoreErrorV1> {
        let rows = sqlx::query_as::<_, (String, String, String, String, bool)>(
            sqlx::AssertSqlSafe(format!("SELECT d.agent_id, d.url, d.head_commit, json_extract(e.event_json,'$.pullRequest.headBranch'), d.state='queued'
             FROM pull_request_deliveries d JOIN {CLAIM_OPENING}
             WHERE d.state IN ('waiting','waiting_agent','retry','unavailable','queued')"))
        ).fetch_all(&self.pool).await.map_err(delivery_error)?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, url, head, branch, queued)| {
                Some((AgentIdV1::new(id).ok()?, url, head, branch, queued))
            })
            .collect())
    }

    pub async fn queued_check_deliveries(
        &self,
    ) -> Result<Vec<(AgentIdV1, String, String, i64, bool, Option<i64>)>, DomainStoreErrorV1> {
        let rows = sqlx::query_as::<_, (String, String, String, i64, bool, Option<i64>)>(
            sqlx::AssertSqlSafe(format!("SELECT d.agent_id, url, head_commit, attempt, d.state='withdrawing',
                    CASE WHEN e.sequence IS NULL THEN r.created_at_ms END
             FROM pull_request_deliveries d LEFT JOIN agent_spawn_receipts r ON r.planned_agent_id=d.agent_id
             LEFT JOIN {CLAIM_OPENING}
             WHERE d.state IN ('queued','withdrawing')")),
        ).fetch_all(&self.pool).await.map_err(delivery_error)?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, url, head, attempt, cancel, start)| {
                Some((AgentIdV1::new(id).ok()?, url, head, attempt, cancel, start))
            })
            .collect())
    }

    /// One lookup per message kind for the page. Append order survives a clock change.
    pub async fn pull_request_followers(
        &self,
        agents: &[&str],
        reviews: bool,
    ) -> Result<
        std::collections::BTreeMap<String, Option<(String, String, String)>>,
        DomainStoreErrorV1,
    > {
        let ids = serde_json::to_string(agents).map_err(|e| serialization("check followers", e))?;
        let rows = sqlx::query(
            "SELECT f.agent_id, d.url, d.head_commit, d.state FROM agents_following_checks f
             LEFT JOIN pull_request_deliveries d ON d.rowid = (
                 SELECT max(rowid) FROM pull_request_deliveries WHERE agent_id = f.agent_id
                 AND (head_commit GLOB 'reviews:*') = ?2)
             WHERE f.agent_id IN (SELECT value FROM json_each(?1))",
        )
        .bind(ids)
        .bind(reviews)
        .fetch_all(&self.pool)
        .await
        .map_err(delivery_error)?;
        Ok(rows
            .iter()
            .map(|row| {
                (
                    row.get("agent_id"),
                    row.get::<Option<String>, _>("url")
                        .map(|url| (url, row.get("head_commit"), row.get("state"))),
                )
            })
            .collect())
    }
}

fn delivery_error(error: sqlx::Error) -> DomainStoreErrorV1 {
    map_sqlx("pull_request_deliveries", error)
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

    pub(super) fn event(
        kind: PullRequestEventKindV1,
        number: u64,
        run: &str,
    ) -> PullRequestEventV1 {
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

    #[test]
    fn claim_ids_cannot_be_replayed_for_a_run_or_another_claimant() {
        let mut opened = event(PullRequestEventKindV1::Opened, 12, "first");
        opened.source = dure_app::PullRequestSourceV1::Claim;
        assert!(opened.validate().is_err());
        let mut claimed = opened.with_source(dure_app::PullRequestSourceV1::Claim);
        claimed.validate().unwrap();
        claimed.subject.agent_id = AgentIdV1::new("second").unwrap();
        assert!(claimed.validate().is_err());
    }

    #[tokio::test]
    async fn a_claim_merge_is_in_history_but_invisible_to_legacy_cleanup() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let merge = event(PullRequestEventKindV1::Merged, 12, "spawn-1")
            .with_source(dure_app::PullRequestSourceV1::Claim);
        store.record_pull_request_events(&[merge]).await.unwrap();
        store.close().await;
        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        let history = reopened
            .pull_request_events_of_runs(&[run("spawn-1")])
            .await
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(json!(history[0].event)["source"], "claim");
        // Older readers use these indexed kinds to select lifecycle history by URL.
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pull_request_events
            WHERE kind IN ('pr.opened','pr.closed','pr.reopened','pr.merged')",
        )
        .fetch_one(&reopened.pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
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
                .unwrap()
                .len(),
            1
        );
        store.close().await;

        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        let merged = event(PullRequestEventKindV1::Merged, 12, "spawn-1");
        assert_eq!(
            reopened
                .record_pull_request_events(&[opened.clone(), merged.clone()])
                .await
                .unwrap()
                .len(),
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
             VALUES (?1, ?2, 'token', ?3, 1, ?4, ?5, ?5) \
             ON CONFLICT(operation_id) DO UPDATE SET state = excluded.state, \
             receipt_json = excluded.receipt_json, updated_at_ms = ?6",
        )
        .bind(id)
        .bind(format!("key-{id}"))
        .bind(state)
        .bind(receipt.to_string())
        .bind(created_at_ms)
        .bind(created_at_ms + 1000)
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
        insert_receipt(
            &store,
            "spawn-detached",
            300,
            receipt(
                "agent-e",
                json!({ "kind": "existing_checkout", "branch": "(detached)" }),
                true,
            ),
            "succeeded",
        )
        .await;

        let changes = store.branch_runs_changed_since(100, 100).await.unwrap();
        assert_eq!(
            changes.runs,
            [
                BranchRunV1 {
                    source: dure_app::PullRequestSourceV1::Run,
                    run: run("spawn-b"),
                    agent_id: AgentIdV1::new("agent-b").unwrap(),
                    branch: "agent/b".into(),
                    checkout_path: "/work/app/.worktrees/agent-b".into(),
                    git_common_dir: "/work/app/.git".into(),
                    started_at_ms: 300,
                },
                BranchRunV1 {
                    source: dure_app::PullRequestSourceV1::Run,
                    run: run("spawn-a"),
                    agent_id: AgentIdV1::new("agent-a").unwrap(),
                    branch: "agent/a".into(),
                    checkout_path: "/work/app/.worktrees/agent-a".into(),
                    git_common_dir: "/work/app/.git".into(),
                    started_at_ms: 200,
                },
            ]
        );
        assert_eq!(changes.through_ms, Some(300));
        assert!(
            store
                .branch_runs_changed_since(100, 400)
                .await
                .unwrap()
                .runs
                .is_empty()
        );
    }

    /// A reader that starts where the last read ended gets only the Runs
    /// whose receipts changed since, and nothing at all when none did.
    #[tokio::test]
    async fn a_read_from_the_last_change_returns_only_what_changed_since() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let dedicated = |branch: &str| json!({ "kind": "dedicated", "branch": branch });
        insert_receipt(
            &store,
            "spawn-a",
            200,
            receipt("agent-a", dedicated("agent/a"), true),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-b",
            250,
            receipt("agent-b", dedicated("agent/b"), true),
            "applying",
        )
        .await;
        let first = store.branch_runs_changed_since(0, 0).await.unwrap();
        assert_eq!(first.runs.len(), 1);
        assert_eq!(first.through_ms, Some(250));

        // Nothing changed: no Run comes back.
        let cursor = first.through_ms.unwrap() + 1;
        let idle = store.branch_runs_changed_since(cursor, 0).await.unwrap();
        assert!(idle.runs.is_empty());
        assert_eq!(idle.through_ms, Some(250));

        // The second Run succeeds later: only it comes back.
        insert_receipt(
            &store,
            "spawn-b",
            250,
            receipt("agent-b", dedicated("agent/b"), true),
            "succeeded",
        )
        .await;
        let changed = store.branch_runs_changed_since(cursor, 0).await.unwrap();
        assert_eq!(
            changed
                .runs
                .iter()
                .map(|run| run.run.as_str())
                .collect::<Vec<_>>(),
            ["spawn-b"]
        );
        assert_eq!(changed.through_ms, Some(1250));
    }

    #[tokio::test]
    async fn a_v106_store_gains_check_lookups_without_rewriting_events() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let opened = event(PullRequestEventKindV1::Opened, 12, "spawn-1");
        store
            .record_pull_request_events(std::slice::from_ref(&opened))
            .await
            .unwrap();
        for statement in [
            "DROP INDEX IF EXISTS pull_request_events_run_history_idx",
            "DROP INDEX IF EXISTS pull_request_events_agent_history_idx",
            "DROP INDEX IF EXISTS pull_request_events_url_kind_idx",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        sqlx::query("UPDATE store_metadata SET schema_version = 106")
            .execute(&store.pool)
            .await
            .unwrap();
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert!(migrated.schema_info().schema_version > 106);
        let indexes: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'pull_request_events' \
             AND sql IS NOT NULL ORDER BY name"
        ).fetch_all(&migrated.pool).await.unwrap();
        assert_eq!(
            indexes,
            [
                "pull_request_events_agent_history_idx",
                "pull_request_events_agent_idx",
                "pull_request_events_run_history_idx",
                "pull_request_events_run_idx",
                "pull_request_events_url_idx",
                "pull_request_events_url_kind_idx",
            ]
        );
        let events = migrated
            .pull_request_events_of_runs(&[run("spawn-1")])
            .await
            .unwrap();
        assert_eq!(events[0].event, opened);
        assert_eq!(events[0].sequence, 1);
        // The agent listing uses the remaining subject index.
        assert_eq!(
            migrated
                .pull_request_events_of_agent(&opened.subject.agent_id)
                .await
                .unwrap(),
            events
        );
    }

    #[tokio::test]
    async fn checks_are_compared_to_the_last_row_even_within_a_batch() {
        use dure_app::{PullRequestCheckStateV1::*, PullRequestChecksV1};
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let opened = event(PullRequestEventKindV1::Opened, 12, "spawn-1");
        let check = |at, state| {
            PullRequestEventV1::observed_checks(
                opened.pull_request.clone(),
                opened.subject.clone(),
                PullRequestChecksV1 {
                    state,
                    head_commit: "a".repeat(40),
                },
                at,
            )
        };
        let batch = [
            check(1, Running),
            check(2, Failed),
            check(3, Failed),
            check(4, Running),
            check(5, Failed),
            check(6, Failed),
        ];
        store.record_pull_request_events(&batch).await.unwrap();
        let times: Vec<i64> =
            sqlx::query_scalar("SELECT occurred_at_ms FROM pull_request_events ORDER BY sequence")
                .fetch_all(&store.pool)
                .await
                .unwrap();
        assert_eq!(times, [2, 4, 5]);
    }

    #[tokio::test]
    async fn two_observations_in_one_millisecond_list_the_last_by_sequence() {
        use dure_app::{PullRequestCheckStateV1::*, PullRequestChecksV1};
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let opened = event(PullRequestEventKindV1::Opened, 12, "spawn-1");
        let check = |state| {
            PullRequestEventV1::observed_checks(
                opened.pull_request.clone(),
                opened.subject.clone(),
                PullRequestChecksV1 {
                    state,
                    head_commit: "a".repeat(40),
                },
                30,
            )
        };
        let batch = [opened.clone(), check(Failed), check(Passed)];
        assert_eq!(
            store
                .record_pull_request_events(&batch)
                .await
                .unwrap()
                .len(),
            3
        );
        let rows = store
            .pull_request_events_of_runs(&[run("spawn-1")])
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].event, batch[2]);
        let facts = dure_app::listed_pull_request_facts(&rows, |_| true);
        assert_eq!(facts[0].checks.as_ref().unwrap().state, Passed);
    }

    #[tokio::test]
    async fn listing_reads_one_check_per_url_after_two_hundred_pushes() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        // Both listing paths must run on the connection with the progress handler.
        let store = store.contending_writer(&[]).await;
        let opened = event(PullRequestEventKindV1::Opened, 12, "spawn-1");
        let mut events = vec![opened.clone()];
        for at in 100..300 {
            events.push(PullRequestEventV1::observed_checks(
                opened.pull_request.clone(),
                opened.subject.clone(),
                dure_app::PullRequestChecksV1 {
                    state: dure_app::PullRequestCheckStateV1::Failed,
                    head_commit: format!("{at:040x}"),
                },
                at,
            ));
        }
        assert_eq!(
            store
                .record_pull_request_events(&events)
                .await
                .unwrap()
                .len(),
            201
        );
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        store
            .pool
            .acquire()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        for rows in [
            store
                .pull_request_events_of_runs(&[run("spawn-1")])
                .await
                .unwrap(),
            store
                .pull_request_events_of_agent(&opened.subject.agent_id)
                .await
                .unwrap(),
        ] {
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].event, opened);
            assert_eq!(rows[1].event, events[200]);
        }
        // A full walk of the 200 rows in either query costs more than this
        // even if only a single check survives the filter.
        let steps = steps.load(Ordering::Relaxed);
        assert!(
            (1..500).contains(&steps),
            "both listings took {steps} SQLite VM steps"
        );
    }

    #[tokio::test]
    async fn a_v103_store_keeps_old_events_and_gates_readers_before_new_kinds() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let opened = event(PullRequestEventKindV1::Opened, 12, "spawn-1");
        store
            .record_pull_request_events(std::slice::from_ref(&opened))
            .await
            .unwrap();
        for statement in [
            "DROP INDEX IF EXISTS pull_request_events_url_idx",
            "DROP INDEX IF EXISTS pull_request_events_agent_idx",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        sqlx::query("UPDATE store_metadata SET schema_version = 104")
            .execute(&store.pool)
            .await
            .unwrap();
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert!(migrated.schema_info().schema_version > 104);
        let records = migrated
            .pull_request_events_of_runs(&[run("spawn-1")])
            .await
            .unwrap();
        assert_eq!(records[0].event, opened);
        let indexes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name IN \
             ('pull_request_events_url_idx', 'pull_request_events_agent_idx')",
        )
        .fetch_one(&migrated.pool)
        .await
        .unwrap();
        assert_eq!(indexes, 2);
        let closed = event(PullRequestEventKindV1::Closed, 12, "spawn-2");
        let unrelated = event(PullRequestEventKindV1::Opened, 13, "spawn-2");
        migrated
            .record_pull_request_events(&[closed.clone(), unrelated])
            .await
            .unwrap();
        let history = migrated
            .pull_request_events_of_runs(&[run("spawn-1")])
            .await
            .unwrap();
        assert_eq!(
            history.into_iter().map(|row| row.event).collect::<Vec<_>>(),
            [opened, closed]
        );

        // Simulate an older backend opening an otherwise identical newer store.
        sqlx::query("UPDATE store_metadata SET schema_version = ?1")
            .bind(CURRENT_STORE_SCHEMA_VERSION + 1)
            .execute(&migrated.pool)
            .await
            .unwrap();
        migrated.close().await;
        assert!(matches!(
            SqliteDomainStore::open(&path).await,
            Err(DomainStoreErrorV1::Compatibility {
                code: "schema_from_newer_host",
                ..
            })
        ));
    }

    #[tokio::test]
    async fn schema_sixty_four_gains_the_event_table_and_the_run_change_index() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP INDEX agent_spawn_receipts_updated_idx",
            "DROP TABLE pull_request_events",
            "UPDATE store_metadata SET schema_version = 64",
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
        assert!(
            migrated
                .branch_runs_changed_since(0, 0)
                .await
                .unwrap()
                .runs
                .is_empty()
        );
    }

    #[tokio::test]
    async fn follow_check_branches_lists_present_followers_and_branch_runs() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO projects (project_id, root_path, display_name, created_at_ms, updated_at_ms) \
             VALUES ('project-1', '/work/app', 'App', 100, 100)",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workspaces (workspace_id, project_id, root_path, created_at_ms, updated_at_ms) \
             VALUES ('workspace-1', 'project-1', '/work/app', 100, 100)",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        for id in [
            "agent-branch",
            "agent-root",
            "agent-detached",
            "agent-removed",
        ] {
            sqlx::query(
                "INSERT INTO agents (agent_id, workspace_id, provider_id, display_name, created_at_ms, updated_at_ms) \
                 VALUES (?1, 'workspace-1', 'claude', ?1, 100, 100)",
            )
            .bind(id)
            .execute(&store.pool)
            .await
            .unwrap();
        }
        let dedicated =
            |branch: &str| json!({ "kind": "dedicated", "branch": branch, "base_commit_sha": "a" });
        insert_receipt(
            &store,
            "spawn-branch",
            100,
            receipt("agent-branch", dedicated("agent/fix"), true),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-root",
            100,
            receipt("agent-root", json!({ "kind": "project_root" }), true),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-detached",
            100,
            receipt(
                "agent-detached",
                json!({ "kind": "existing_checkout", "branch": "(detached)" }),
                true,
            ),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-removed",
            100,
            receipt("agent-removed", dedicated("agent/old"), true),
            "succeeded",
        )
        .await;
        insert_receipt(
            &store,
            "spawn-ghost",
            100,
            receipt("agent-ghost", dedicated("agent/ghost"), true),
            "succeeded",
        )
        .await;
        for id in ["agent-branch", "agent-root", "agent-removed"] {
            store
                .follow_checks(&AgentIdV1::new(id).unwrap(), true)
                .await
                .unwrap();
        }
        sqlx::query(
            "INSERT INTO agent_runtime_closes \
             (operation_id, idempotency_key, agent_id, state, journal_revision, record_json, removal_json, created_at_ms, updated_at_ms) \
             VALUES ('close-1', 'close-1', 'agent-removed', 'stopped', 2, '{}', '{\"completedAtMs\":200}', 100, 200)",
        )
        .execute(&store.pool)
        .await
        .unwrap();

        let (following, branches) = store
            .follow_check_branches(&[
                "agent-branch",
                "agent-root",
                "agent-detached",
                "agent-removed",
                "agent-ghost",
                "agent-unknown",
            ])
            .await
            .unwrap();
        assert_eq!(
            following,
            std::collections::BTreeSet::from(["agent-branch".into(), "agent-root".into()])
        );
        assert_eq!(
            branches,
            std::collections::BTreeMap::from([(
                "agent-branch".into(),
                ("/work/app/.git".into(), "agent/fix".into()),
            )])
        );
        assert!(
            store
                .agent_present(&AgentIdV1::new("agent-branch").unwrap())
                .await
                .unwrap()
        );
        assert!(
            !store
                .agent_present(&AgentIdV1::new("agent-removed").unwrap())
                .await
                .unwrap()
        );
        assert!(
            !store
                .agent_present(&AgentIdV1::new("agent-unknown").unwrap())
                .await
                .unwrap()
        );
        let empty = store.follow_check_branches(&[]).await.unwrap();
        assert!(empty.0.is_empty() && empty.1.is_empty());
    }
}
#[cfg(test)]
mod pr_review_tests {
    use super::*;
    use crate::pr_review::Review;

    async fn reissue(store: &SqliteDomainStore, q: &Review, revision: i64) -> Review {
        let before = store.review_version(&q.opening).await.unwrap();
        store
            .save_review(q, before, Some(revision))
            .await
            .unwrap()
            .unwrap()
    }

    async fn save(store: &SqliteDomainStore, q: &Review) -> Review {
        let before = store.review_version(&q.opening).await.unwrap();
        store.save_review(q, before, None).await.unwrap().unwrap()
    }

    #[tokio::test]
    async fn pr_review_reopens_with_one_question_one_exact_answer_and_dies_with_the_opening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let event = tests::event(dure_app::PullRequestEventKindV1::Opened, 12, "spawn-1");
        store
            .record_pull_request_events(std::slice::from_ref(&event))
            .await
            .unwrap();
        let question = Review::ask(
            &event,
            AgentIdV1::new("reader").unwrap(),
            "a".repeat(40),
            "main".into(),
            1,
        );
        let one = save(&store, &question).await;
        let two = save(&store, &question).await;
        assert_eq!(one.id, two.id);
        assert_eq!(store.pending_reviews(100).await.unwrap().len(), 1);
        store
            .review_delivery(one.revision, "told", 0)
            .await
            .unwrap();
        store.close().await;
        let store = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(save(&store, &question).await.id, one.id);
        assert!(store.pending_reviews(100).await.unwrap().is_empty());
        let mut answer = one.clone();
        answer.state = "not-yet".into();
        answer.details.reason = Some("  \"이전\"\n기록 ".into());
        answer.details.answered = Some(2);
        let answer = save(&store, &answer).await;
        store
            .review_delivery(one.revision, "told", 0)
            .await
            .unwrap();
        assert_eq!(store.pending_reviews(100).await.unwrap().len(), 1);
        store
            .review_delivery(answer.revision, "told", 0)
            .await
            .unwrap();
        store.close().await;
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let copy = save(&store, &answer).await;
        assert_eq!(copy.details.reason, answer.details.reason);
        assert!(store.pending_reviews(100).await.unwrap().is_empty());
        sqlx::query("DELETE FROM pull_request_events")
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(store.review(one.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn pr_review_new_head_cancels_only_waiting_and_latest_yes_survives_intermediate_heads() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("db"))
            .await
            .unwrap();
        let opened = tests::event(dure_app::PullRequestEventKindV1::Opened, 12, "spawn-1");
        store
            .record_pull_request_events(std::slice::from_ref(&opened))
            .await
            .unwrap();
        let q = |c: char| {
            Review::ask(
                &opened,
                AgentIdV1::new("finch").unwrap(),
                c.to_string().repeat(40),
                "main".into(),
                1,
            )
        };
        let mut a = save(&store, &q('a')).await;
        a.state = "yes".into();
        a.details.answered = Some(2);
        save(&store, &a).await;
        let b = save(&store, &q('b')).await;
        save(&store, &q('c')).await;
        assert_eq!(
            store.review(b.id).await.unwrap().unwrap().delivery,
            "cancelled"
        );
        assert_eq!(store.pending_reviews(100).await.unwrap().len(), 2);
        assert_eq!(
            store
                .latest_yes(&opened.event_id, &a.reader, "main")
                .await
                .unwrap()
                .unwrap()
                .head,
            a.head
        );
        let reasked = reissue(&store, &q('b'), b.revision).await;
        assert_eq!(
            store.review(reasked.id).await.unwrap().unwrap().delivery,
            "waiting"
        );
    }

    #[tokio::test]
    async fn pr_review_replacement_invalidates_the_old_id_and_cannot_overwrite_a_concurrent_answer()
    {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("db"))
            .await
            .unwrap();
        let opened = tests::event(dure_app::PullRequestEventKindV1::Opened, 12, "spawn-1");
        store
            .record_pull_request_events(std::slice::from_ref(&opened))
            .await
            .unwrap();
        let mut q = Review::ask(
            &opened,
            AgentIdV1::new("finch").unwrap(),
            "a".repeat(40),
            "main".into(),
            1,
        );
        let first = save(&store, &q).await;
        q.reader = AgentIdV1::new("wren").unwrap();
        let mut other = save(&store, &q).await;
        assert_ne!(first.id, other.id);
        assert!(store.review(first.id).await.unwrap().is_none());
        assert_eq!(store.pending_reviews(100).await.unwrap().len(), 1);
        let stale = other.clone();
        other.state = "yes".into();
        other.details.answered = Some(3);
        save(&store, &other).await;
        let mut later = stale.clone();
        later.state = "not-yet".into();
        later.details.reason = Some("no".into());
        later.details.answered = Some(4);
        assert!(
            store
                .save_review(&later, stale.revision, None)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(store.review(other.id).await.unwrap().unwrap().state, "yes");
    }

    #[tokio::test]
    async fn pr_review_closed_cancels_reopened_needs_review_and_only_ninety_day_old_closures_expire()
     {
        use dure_app::PullRequestEventKindV1::*;
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store"))
            .await
            .unwrap();
        let opened = tests::event(Opened, 12, "run");
        let record = async |kind, at| {
            let e = dure_app::PullRequestEventV1::observed(
                kind,
                opened.pull_request.clone(),
                opened.subject.clone(),
                at,
                at,
            );
            store.record_pull_request_events(&[e]).await.unwrap();
        };
        record(Opened, 10).await;
        let q = Review::ask(
            &opened,
            AgentIdV1::new("finch").unwrap(),
            "a".repeat(40),
            "main".into(),
            20,
        );
        let current = save(&store, &q).await;
        record(Closed, 30).await;
        let window = 90 * 86400000_i64;
        store.sweep_reviews(window + 30).await.unwrap();
        assert!(store.pending_reviews(40).await.unwrap().is_empty());
        assert_eq!(
            store.review(current.id).await.unwrap().unwrap().delivery,
            "cancelled"
        );
        record(Reopened, 60).await;
        store.sweep_reviews(window + 61).await.unwrap();
        assert!(store.pending_reviews(window + 61).await.unwrap().is_empty());
        assert_eq!(save(&store, &q).await.delivery, "cancelled");
        let reasked = reissue(&store, &q, current.revision).await;
        assert_ne!(reasked.revision, current.revision);
        assert_eq!(reasked.id, current.id);
        assert_eq!(store.pending_reviews(window + 61).await.unwrap().len(), 1);
        record(Merged, 80).await;
        assert!(store.pending_reviews(window + 80).await.unwrap().is_empty());
        assert_eq!(
            store.review(current.id).await.unwrap().unwrap().delivery,
            "cancelled"
        );
        store.sweep_reviews(window + 81).await.unwrap();
        assert!(store.review(current.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn pr_review_backoff_grows_and_an_old_live_read_cannot_cancel_a_newer_head() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("db"))
            .await
            .unwrap();
        let opened = tests::event(dure_app::PullRequestEventKindV1::Opened, 12, "spawn-1");
        store
            .record_pull_request_events(std::slice::from_ref(&opened))
            .await
            .unwrap();
        let mut q = Review::ask(
            &opened,
            AgentIdV1::new("finch").unwrap(),
            "a".repeat(40),
            "main".into(),
            1,
        );
        let first = save(&store, &q).await;
        q.head = "b".repeat(40);
        assert!(store.save_review(&q, 0, None).await.unwrap().is_none());
        for (now, delay) in [(0, 15000), (15000, 30000), (45000, 60000)] {
            assert!(
                store
                    .review_delivery(first.revision, "retry", now)
                    .await
                    .unwrap()
            );
            assert!(
                store
                    .pending_reviews(now + delay - 1)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(store.pending_reviews(now + delay).await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn pr_review_a_close_reported_with_its_reopening_keeps_the_question() {
        use dure_app::PullRequestEventKindV1::*;
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("db"))
            .await
            .unwrap();
        let opened = tests::event(Opened, 12, "run");
        let at = |kind, at| {
            dure_app::PullRequestEventV1::observed(
                kind,
                opened.pull_request.clone(),
                opened.subject.clone(),
                at,
                at,
            )
        };
        store
            .record_pull_request_events(std::slice::from_ref(&opened))
            .await
            .unwrap();
        let q = Review::ask(
            &opened,
            AgentIdV1::new("finch").unwrap(),
            "a".repeat(40),
            "main".into(),
            40,
        );
        let asked = save(&store, &q).await;
        store
            .record_pull_request_events(&[at(Closed, 20), at(Reopened, 30)])
            .await
            .unwrap();
        assert_eq!(
            store.review(asked.id).await.unwrap().unwrap().delivery,
            "waiting"
        );
        store
            .record_pull_request_events(&[at(Closed, 50)])
            .await
            .unwrap();
        assert_eq!(
            store.review(asked.id).await.unwrap().unwrap().delivery,
            "cancelled"
        );
    }

    #[tokio::test]
    async fn pr_review_waiting_is_a_fixed_pause_even_when_the_reader_stays_busy() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("db"))
            .await
            .unwrap();
        let event = tests::event(dure_app::PullRequestEventKindV1::Opened, 12, "run");
        store
            .record_pull_request_events(std::slice::from_ref(&event))
            .await
            .unwrap();
        let q = save(
            &store,
            &Review::ask(
                &event,
                AgentIdV1::new("finch").unwrap(),
                "a".repeat(40),
                "main".into(),
                1,
            ),
        )
        .await;
        for now in [1, 15001, 30001, 45001] {
            assert!(
                store
                    .review_delivery(q.revision, "waiting", now)
                    .await
                    .unwrap()
            );
            assert!(store.pending_reviews(now + 14999).await.unwrap().is_empty());
            assert_eq!(store.pending_reviews(now + 15000).await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn pr_review_a_late_answer_does_not_block_a_new_base_question_for_the_reader() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("db"))
            .await
            .unwrap();
        let event = tests::event(dure_app::PullRequestEventKindV1::Opened, 12, "run");
        store
            .record_pull_request_events(std::slice::from_ref(&event))
            .await
            .unwrap();
        let mut q = Review::ask(
            &event,
            AgentIdV1::new("finch").unwrap(),
            "a".repeat(40),
            "main".into(),
            1,
        );
        let mut answer = save(&store, &q).await;
        answer.state = "yes".into();
        answer.details.answered = Some(2);
        let sent = save(&store, &answer).await;
        store
            .review_delivery(sent.revision, "retry", 2)
            .await
            .unwrap();
        q.details.base = "stable".into();
        let moved = save(&store, &q).await;
        let due = store.pending_reviews(3).await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, moved.revision);
        assert_eq!(store.pending_reviews(15002).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn pr_review_an_ordinary_save_never_reissues_uncertain_messages() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("db"))
            .await
            .unwrap();
        let event = tests::event(dure_app::PullRequestEventKindV1::Opened, 12, "run");
        store
            .record_pull_request_events(std::slice::from_ref(&event))
            .await
            .unwrap();
        let q = Review::ask(
            &event,
            AgentIdV1::new("finch").unwrap(),
            "a".repeat(40),
            "main".into(),
            1,
        );
        let mut answer = save(&store, &q).await;
        store
            .review_delivery(answer.revision, "uncertain", 0)
            .await
            .unwrap();
        assert_eq!(save(&store, &q).await.revision, answer.revision);
        answer.state = "yes".into();
        answer.details.answered = Some(2);
        let answered = save(&store, &answer).await;
        store
            .review_delivery(answered.revision, "uncertain", 0)
            .await
            .unwrap();
        assert_eq!(save(&store, &answered).await.revision, answered.revision);
        let resent = reissue(&store, &answered, answered.revision).await;
        assert_ne!(resent.revision, answered.revision);
        assert_eq!(resent.id, answered.id);
        assert_eq!(store.pending_reviews(100).await.unwrap().len(), 1);
    }
}
