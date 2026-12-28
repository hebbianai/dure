use dure_app::{
    DomainStoreErrorV1, MAX_WORK_CLAIMS_LISTED_V1, WORK_CLAIM_SCHEMA_VERSION_V1,
    WorkClaimAgentV1, WorkClaimPutReceiptV1, WorkClaimPutRequestV1, WorkClaimRecordV1,
    work_claim_overlaps,
};
use sqlx::SqliteConnection;

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};
use crate::schema::{begin_immediate, finish_transaction};

pub(crate) const CREATE_CLAIMS: &str = r#"
CREATE TABLE IF NOT EXISTS work_claims (
    repository TEXT NOT NULL,
    holder TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (repository, holder)
)
"#;

fn encode(record: &WorkClaimRecordV1) -> Result<String, DomainStoreErrorV1> {
    serde_json::to_string(record).map_err(|error| serialization("work claim", error))
}

fn decode(source: &str) -> Result<WorkClaimRecordV1, DomainStoreErrorV1> {
    serde_json::from_str(source).map_err(|error| serialization("work claim record", error))
}

async fn repository_claims_on(
    connection: &mut SqliteConnection,
    repository: &str,
) -> Result<Vec<WorkClaimRecordV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM work_claims WHERE repository = ?1 ORDER BY holder",
    )
    .bind(repository)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_work_claims", error))?
    .iter()
    .map(|source| decode(source))
    .collect()
}

// A process check, including a failed one, takes precedence over any
// session IDs supplied by the client. Old rows use the exact pair as before.
const CLAIM_AGENT: &str = "CASE WHEN json_type(c.record_json,'$.agentId') IS NULL THEN
    (SELECT min(history.agent_id)
    FROM agent_runtime_session_history history
    WHERE history.session_id = json_extract(c.record_json,'$.claim.sessionId')
      AND history.runtime_workspace_id = json_extract(c.record_json,'$.claim.workspaceId')
    HAVING count(*) = 1)
    ELSE json_extract(c.record_json,'$.agentId') END";

/// A release has only a holder. If that session has not written a row yet,
/// it must identify one agent across all workspaces. An existing row with
/// missing IDs, like a named claim, never falls back to its holder's name.
async fn other_agent_claims_on(
    connection: &mut SqliteConnection,
    repository: &str,
    holder: &str,
    record: Option<&WorkClaimRecordV1>,
    dry_run: bool,
) -> Result<Vec<WorkClaimRecordV1>, DomainStoreErrorV1> {
    let (agent, session, workspace) = match record.map(|row| (&row.agent_id, &row.claim)) {
        Some((WorkClaimAgentV1::Verified(id), _)) => (Some(id.as_str()), None, None),
        Some((WorkClaimAgentV1::Unattributed, _)) => return Ok(Vec::new()),
        Some((WorkClaimAgentV1::Session, claim)) => {
            let (Some(session), Some(workspace)) =
                (claim.session_id.as_deref(), claim.workspace_id.as_deref())
            else {
                return Ok(Vec::new());
            };
            (None, Some(session), Some(workspace))
        }
        None => (None, Some(holder), None),
    };
    let matching = format!(
        "FROM work_claims AS c WHERE c.repository=?1 AND c.holder<>?2
        AND {CLAIM_AGENT} = coalesce(?5, (SELECT min(agent_id) FROM agent_runtime_session_history
            WHERE session_id=?3 AND (?4 IS NULL OR runtime_workspace_id=?4)
            HAVING count(DISTINCT agent_id)=1))"
    );
    let query = if dry_run {
        format!("SELECT record_json {matching}")
    } else {
        format!("DELETE {matching} RETURNING record_json")
    };
    sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(query))
        .bind(repository)
        .bind(holder)
        .bind(session)
        .bind(workspace)
        .bind(agent)
        .fetch_all(&mut *connection)
        .await
        .map_err(|e| map_sqlx("work_claims_of_agent", e))?
        .iter()
        .map(|source| decode(source))
        .collect()
}

fn branch_claim_query() -> String {
    use crate::agent_runtime_close::{EFFECTIVE_CLOSE, REMOVAL_OWNS_CLOSE};
    format!(
        r#"
            SELECT c.repository, json_extract(c.record_json,'$.claim.branch') AS branch,
                   json_extract(c.record_json,'$.updatedAtMs') AS updated,
                   json_extract(c.record_json,'$.claimedAtMs') AS first,
                   a.agent_id, w.root_path, r.operation_id
            FROM work_claims c
            CROSS JOIN agents a ON a.agent_id = {CLAIM_AGENT}
            JOIN workspaces w ON w.workspace_id = a.workspace_id
            LEFT JOIN agent_spawn_receipts r ON r.planned_agent_id = a.agent_id AND r.state = 'succeeded'
            LEFT JOIN agent_runtime_selections selections ON selections.agent_id = a.agent_id
            WHERE json_extract(c.record_json,'$.updatedAtMs') >= ?1
              AND (?2 IS NULL OR a.agent_id = ?2)
              AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes closes
                  WHERE {EFFECTIVE_CLOSE} AND {REMOVAL_OWNS_CLOSE})
            ORDER BY updated DESC, a.agent_id, c.repository, c.holder"#
    )
}

impl SqliteDomainStore {
    /// A session remains attributable after a restart only if exactly one
    /// registered agent has used it. Return the newest row per agent and
    /// repository, with its original claim time. The caller checks the folder.
    pub async fn branch_claim_candidates(
        &self,
        since_ms: i64,
        agent: Option<&dure_app::AgentIdV1>,
    ) -> Result<Vec<(dure_app::BranchRunV1, i64)>, DomainStoreErrorV1> {
        use dure_app::{AgentIdV1, BranchRunV1, OperationIdV1, PullRequestSourceV1};
        use sha2::{Digest, Sha256};
        use sqlx::Row;

        let query = branch_claim_query();
        let rows = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(since_ms)
            .bind(agent.map(AgentIdV1::as_str))
            .fetch_all(&self.pool)
            .await
            .map_err(|e| map_sqlx("read_branch_claims", e))?;
        let mut seen = std::collections::BTreeSet::new();
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let agent_id = AgentIdV1::new(row.get::<String, _>("agent_id")).ok()?;
                let repository: String = row.get("repository");
                if !seen.insert((agent_id.clone(), repository.clone())) {
                    return None;
                }
                let updated = row.get("updated");
                let first = row.get::<Option<i64>, _>("first").unwrap_or(updated);
                // App-launched Agents have no Run. Give their events a stable
                // subject key without creating a Run or a spawn receipt.
                let key = row
                    .get::<Option<String>, _>("operation_id")
                    .unwrap_or_else(|| format!("claim:{:x}", Sha256::digest(agent_id.as_str())));
                Some((
                    BranchRunV1 {
                        source: PullRequestSourceV1::Claim,
                        run: OperationIdV1::new(key).ok()?,
                        agent_id,
                        checkout_path: row.get("root_path"),
                        git_common_dir: repository,
                        branch: row.get::<Option<String>, _>("branch")?,
                        started_at_ms: updated,
                    },
                    first,
                ))
            })
            .collect())
    }

    /// Replace claims of this holder or agent in the repository. Report other
    /// claims it overlaps, read in the same transaction as the write.
    pub async fn put_work_claim(
        &self,
        request: &WorkClaimPutRequestV1,
        observed_at_ms: i64,
        agent_id: WorkClaimAgentV1,
    ) -> Result<WorkClaimPutReceiptV1, DomainStoreErrorV1> {
        request.validate()?;
        if observed_at_ms < 0 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "observedAtMs",
                reason: "must be nonnegative".into(),
            });
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("put_work_claim", error))?;
        begin_immediate(&mut connection, "put_work_claim").await?;
        let result = async {
            let mut claim = WorkClaimRecordV1 {
                schema_version: WORK_CLAIM_SCHEMA_VERSION_V1,
                claim: request.claim.clone(),
                agent_id,
                claimed_at_ms: observed_at_ms,
                updated_at_ms: observed_at_ms,
            };
            let previous = other_agent_claims_on(
                &mut connection,
                &request.claim.repository,
                &request.claim.holder,
                Some(&claim),
                request.dry_run,
            )
            .await?;
            let mut held = repository_claims_on(&mut connection, &request.claim.repository).await?;
            if request.dry_run && !previous.is_empty() {
                // Preview the same overlaps without deleting the superseded rows.
                let replaced: std::collections::BTreeSet<_> =
                    previous.iter().map(|old| &old.claim.holder).collect();
                held.retain(|row| !replaced.contains(&row.claim.holder));
            }
            if let Some(current) = held
                .iter()
                .find(|record| record.claim.holder == request.claim.holder)
            {
                claim.claimed_at_ms = current.claimed_at_ms;
                claim.updated_at_ms = observed_at_ms.max(current.updated_at_ms);
            }
            let overlaps = work_claim_overlaps(&request.claim, &held);
            if !request.dry_run {
                sqlx::query(
                    "INSERT INTO work_claims (repository, holder, record_json) VALUES (?1, ?2, ?3) \
                    ON CONFLICT(repository, holder) DO UPDATE SET record_json = excluded.record_json",
                )
                .bind(&claim.claim.repository)
                .bind(&claim.claim.holder)
                .bind(encode(&claim)?)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("write_work_claim", error))?;
            }
            Ok(WorkClaimPutReceiptV1 {
                schema_version: WORK_CLAIM_SCHEMA_VERSION_V1,
                claim,
                recorded: !request.dry_run,
                overlaps,
            })
        }
        .await;
        finish_transaction(&mut connection, "put_work_claim", result).await
    }

    /// Claims ordered by repository and holder, at most
    /// `MAX_WORK_CLAIMS_LISTED_V1`; the flag says whether that is all of them.
    pub async fn work_claims(
        &self,
        repository: Option<&str>,
    ) -> Result<(Vec<WorkClaimRecordV1>, bool), DomainStoreErrorV1> {
        let limit = i64::try_from(MAX_WORK_CLAIMS_LISTED_V1 + 1).unwrap_or(i64::MAX);
        let rows = sqlx::query_scalar::<_, String>(
            "SELECT record_json FROM work_claims WHERE ?1 IS NULL OR repository = ?1 \
            ORDER BY repository, holder LIMIT ?2",
        )
        .bind(repository)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("list_work_claims", error))?;
        let complete = rows.len() <= MAX_WORK_CLAIMS_LISTED_V1;
        let claims = rows
            .iter()
            .take(MAX_WORK_CLAIMS_LISTED_V1)
            .map(|source| decode(source))
            .collect::<Result<_, _>>()?;
        Ok((claims, complete))
    }

    /// Release the named claim and any earlier claims by the same agent.
    pub async fn release_work_claim(
        &self,
        repository: &str,
        holder: &str,
    ) -> Result<Option<WorkClaimRecordV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("release_work_claim", error))?;
        begin_immediate(&mut connection, "release_work_claim").await?;
        let result = async {
            let current = sqlx::query_scalar::<_, String>(
                "DELETE FROM work_claims WHERE repository = ?1 AND holder = ?2 RETURNING record_json",
            )
            .bind(repository)
            .bind(holder)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("delete_work_claim", error))?
            .as_deref()
            .map(decode)
            .transpose()?;
            let previous =
                other_agent_claims_on(&mut connection, repository, holder, current.as_ref(), false)
                    .await?;
            Ok(current.or_else(|| previous.into_iter().max_by_key(|row| row.updated_at_ms)))
        }
        .await;
        finish_transaction(&mut connection, "release_work_claim", result).await
    }
}

#[cfg(test)]
mod tests {
    use dure_app::WorkClaimAgentV1::Session;
    use dure_app::{
        CURRENT_STORE_SCHEMA_VERSION, DomainStore, WorkClaimOverlapReasonV1, WorkClaimV1,
    };
    use tempfile::TempDir;

    use crate::SqliteDomainStore;

    use super::*;

    #[tokio::test]
    async fn branch_claims_find_one_historical_session_by_index_with_or_without_statistics() {
        check_branch_claim_index(false).await;
        check_branch_claim_index(true).await;
    }

    async fn check_branch_claim_index(mixed: bool) {
        use sqlx::Row;
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        for statement in [
            "INSERT INTO projects (project_id,root_path,display_name,created_at_ms,updated_at_ms) VALUES ('p','/repo','Project',1,1)",
            "INSERT INTO workspaces (workspace_id,project_id,root_path,created_at_ms,updated_at_ms) VALUES ('w','p','/repo',1,1)",
            "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n<2000)
             INSERT INTO agents (agent_id,workspace_id,provider_id,display_name,created_at_ms,updated_at_ms)
             SELECT 'agent-'||n,'w','provider.codex','Agent '||n,1,1 FROM numbers",
            "INSERT INTO agent_runtime_session_history (session_id,runtime_workspace_id,agent_id,first_bound_at_ms)
             SELECT 'session-'||agent_id,'workspace',agent_id,1 FROM agents",
            "INSERT INTO work_claims (repository,holder,record_json)
             SELECT '/repo/.git',session_id,json_object('claim',json_object('sessionId',session_id,'workspaceId',runtime_workspace_id,
                'branch',agent_id),'claimedAtMs',1,'updatedAtMs',1) FROM agent_runtime_session_history LIMIT 300"
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        if mixed {
            // Keep half the rows in the old format. The rest have only a proven agent.
            sqlx::query(
                "UPDATE work_claims SET record_json = json_remove(
                    json_set(record_json,'$.agentId',json_extract(record_json,'$.claim.branch')),
                    '$.claim.sessionId','$.claim.workspaceId') WHERE rowid % 2 = 0",
            )
            .execute(&store.pool)
            .await
            .unwrap();
        }
        for analyzed in [false, true] {
            if analyzed {
                sqlx::query("ANALYZE").execute(&store.pool).await.unwrap();
            }
            let plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(format!(
                "EXPLAIN QUERY PLAN {}",
                branch_claim_query()
            )))
            .bind(0_i64)
            .bind(None::<&str>)
            .fetch_all(&store.pool)
            .await
            .unwrap()
            .iter()
            .map(|r| r.get("detail"))
            .collect();
            assert!(
                plan.iter()
                    .any(|step| step.contains("agent_runtime_session_history")
                        && step.contains("(session_id=? AND runtime_workspace_id=?")),
                "{plan:#?}"
            );
            assert!(
                !plan.iter().any(|s| s.starts_with("SCAN history")
                    || s.starts_with("SCAN sb")
                    || s.starts_with("SCAN a ")),
                "{plan:#?}"
            );
            assert_eq!(
                store.branch_claim_candidates(0, None).await.unwrap().len(),
                300
            );
        }
    }

    fn request(holder: &str, issue: &str, paths: &[&str]) -> WorkClaimPutRequestV1 {
        WorkClaimPutRequestV1 {
            schema_version: 1,
            claim: WorkClaimV1 {
                repository: "/work/repo/.git".into(),
                holder: holder.into(),
                session_id: None,
                workspace_id: None,
                issue: Some(issue.into()),
                branch: None,
                worktree: None,
                paths: paths.iter().map(|path| (*path).into()).collect(),
                note: None,
            },
            dry_run: false,
        }
    }

    fn session(id: &str) -> WorkClaimPutRequestV1 {
        let mut req = request(id, "2", &[]);
        req.claim.session_id = Some(id.into());
        req.claim.workspace_id = Some("work".into());
        req
    }

    async fn rebound_claims() -> (TempDir, SqliteDomainStore) {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        for statement in [
            "INSERT INTO projects (project_id,root_path,display_name,created_at_ms,updated_at_ms) VALUES ('p','/repo','Project',1,1)",
            "INSERT INTO workspaces (workspace_id,project_id,root_path,created_at_ms,updated_at_ms) VALUES ('w','p','/repo',1,1)",
            "INSERT INTO agents (agent_id,workspace_id,provider_id,display_name,created_at_ms,updated_at_ms)
             VALUES ('a','w','provider.codex','A',1,1),('b','w','provider.codex','B',1,1)",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        // Old rows can coexist, including ones recorded before attribution.
        for id in ["one", "two", "shared", "unknown", "other"] {
            store.put_work_claim(&session(id), 1, Session).await.unwrap();
        }
        let mut elsewhere = session("one");
        elsewhere.claim.repository = "/other/.git".into();
        store.put_work_claim(&elsewhere, 1, Session).await.unwrap();
        sqlx::query(
            "INSERT INTO agent_runtime_session_history VALUES
            ('one','work','a',1),('two','work','a',1),('new','work','a',1),
            ('shared','work','a',1),('shared','work','b',1),('other','work','b',1)",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        (root, store)
    }

    #[tokio::test]
    async fn mixed_claims_choose_one_newest_row_and_release_only_its_agent() {
        let (_root, store) = rebound_claims().await;
        let repo = "/work/repo/.git";
        // A legacy terminal row and a newer Chat row of A already coexist.
        // The Chat reported B's session. Neither it nor an unplaced caller
        // can use those fields to claim B's branch or clear B's rows.
        sqlx::query(
            "UPDATE work_claims SET record_json=json_set(record_json,'$.claim.branch',holder)
             WHERE repository=?1 AND holder IN ('one','other')",
        )
        .bind(repo)
        .execute(&store.pool)
        .await
        .unwrap();
        for (holder, agent) in [("chat", Some("a")), ("outside", None)] {
            sqlx::query(
                "INSERT INTO work_claims SELECT repository, ?1, json_set(record_json,
                    '$.agentId',?2,'$.claim.holder',?1,'$.claim.branch',?1,'$.updatedAtMs',2)
                 FROM work_claims WHERE holder='other'",
            )
            .bind(holder)
            .bind(agent)
            .execute(&store.pool)
            .await
            .unwrap();
        }
        let candidates = store.branch_claim_candidates(0, None).await.unwrap();
        assert_eq!(
            candidates
                .iter()
                .map(|(run, _)| (run.agent_id.as_str(), run.branch.as_str()))
                .collect::<Vec<_>>(),
            [("a", "chat"), ("b", "other")]
        );
        store.release_work_claim(repo, "outside").await.unwrap();
        store.release_work_claim(repo, "chat").await.unwrap();
        assert_eq!(
            store
                .work_claims(Some(repo))
                .await
                .unwrap()
                .0
                .iter()
                .map(|row| row.claim.holder.as_str())
                .collect::<Vec<_>>(),
            ["other", "shared", "unknown"]
        );
    }

    #[tokio::test]
    async fn replacing_agent_claims_on_release_also_clears_existing_sibling_rows() {
        let (_root, store) = rebound_claims().await;
        let repo = "/work/repo/.git";
        let released = store
            .release_work_claim(repo, "two")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(released.claim.holder, "two");
        let rows = store.work_claims(Some(repo)).await.unwrap().0;
        assert_eq!(
            rows.iter()
                .map(|r| r.claim.holder.as_str())
                .collect::<Vec<_>>(),
            ["other", "shared", "unknown"]
        );
        assert_eq!(
            store
                .work_claims(Some("/other/.git"))
                .await
                .unwrap()
                .0
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn replacing_agent_claims_respects_dry_runs_ambiguity_and_repository_boundaries() {
        let (_root, store) = rebound_claims().await;
        let repo = "/work/repo/.git";
        for id in ["unknown", "shared"] {
            store.put_work_claim(&session(id), 2, Session).await.unwrap();
            assert_eq!(store.work_claims(Some(repo)).await.unwrap().0.len(), 5);
            store.release_work_claim(repo, id).await.unwrap().unwrap();
            assert_eq!(store.work_claims(Some(repo)).await.unwrap().0.len(), 4);
            store.put_work_claim(&session(id), 3, Session).await.unwrap();
        }
        let mut next = session("new");
        next.dry_run = true;
        let checked = store.put_work_claim(&next, 4, Session).await.unwrap();
        assert_eq!(store.work_claims(Some(repo)).await.unwrap().0.len(), 5);
        assert_eq!(
            checked
                .overlaps
                .iter()
                .map(|o| o.held.claim.holder.as_str())
                .collect::<Vec<_>>(),
            ["other", "shared", "unknown"]
        );
        next.dry_run = false;
        let recorded = store.put_work_claim(&next, 5, Session).await.unwrap();
        assert_eq!(recorded.overlaps, checked.overlaps);
        assert_eq!(store.work_claims(Some(repo)).await.unwrap().0.len(), 4);
        assert_eq!(
            store
                .work_claims(Some("/other/.git"))
                .await
                .unwrap()
                .0
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn claims_replace_per_holder_report_overlaps_and_release() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();

        let first = store
            .put_work_claim(&request("engine-1", "2", &["Sources/Engine/**"]), 10, Session)
            .await
            .unwrap();
        assert!(first.recorded);
        assert!(first.overlaps.is_empty());
        assert_eq!(first.claim.claimed_at_ms, 10);

        let mut check = request("engine-2", "3", &["Sources/Engine/Core"]);
        check.dry_run = true;
        let checked = store.put_work_claim(&check, 20, Session).await.unwrap();
        assert!(!checked.recorded);
        assert_eq!(checked.overlaps.len(), 1);
        assert_eq!(checked.overlaps[0].held, first.claim);
        assert_eq!(
            checked.overlaps[0].reasons,
            vec![WorkClaimOverlapReasonV1::Paths]
        );
        assert_eq!(store.work_claims(None).await.unwrap().0.len(), 1);

        let second = store
            .put_work_claim(&request("engine-2", "2", &["Sources/UI/**"]), 30, Session)
            .await
            .unwrap();
        assert_eq!(
            second.overlaps[0].reasons,
            vec![WorkClaimOverlapReasonV1::Issue]
        );

        // The same holder replaces its claim and keeps when it first claimed.
        let replaced = store
            .put_work_claim(&request("engine-1", "4", &["Docs/**"]), 25, Session)
            .await
            .unwrap();
        assert!(replaced.overlaps.is_empty());
        assert_eq!(replaced.claim.claimed_at_ms, 10);
        assert_eq!(replaced.claim.updated_at_ms, 25);

        let mut elsewhere = request("engine-1", "2", &["Sources/Engine/**"]);
        elsewhere.claim.repository = "/work/other/.git".into();
        store.put_work_claim(&elsewhere, 40, Session).await.unwrap();

        let (all, complete) = store.work_claims(None).await.unwrap();
        assert!(complete);
        assert_eq!(
            all.iter()
                .map(|record| (
                    record.claim.repository.as_str(),
                    record.claim.holder.as_str()
                ))
                .collect::<Vec<_>>(),
            vec![
                ("/work/other/.git", "engine-1"),
                ("/work/repo/.git", "engine-1"),
                ("/work/repo/.git", "engine-2"),
            ]
        );
        assert_eq!(
            store
                .work_claims(Some("/work/repo/.git"))
                .await
                .unwrap()
                .0
                .len(),
            2
        );

        let released = store
            .release_work_claim("/work/repo/.git", "engine-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(released, replaced.claim);
        assert_eq!(
            store
                .release_work_claim("/work/repo/.git", "engine-1")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .work_claims(Some("/work/repo/.git"))
                .await
                .unwrap()
                .0
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn invalid_claims_are_not_written() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let mut empty = request("engine-1", "2", &[]);
        empty.claim.issue = None;
        assert!(matches!(
            store.put_work_claim(&empty, 1, Session).await,
            Err(DomainStoreErrorV1::InvalidRecord { field: "claim", .. })
        ));
        assert!(store.work_claims(None).await.unwrap().0.is_empty());
    }

    #[tokio::test]
    async fn schema_fifty_three_gains_the_claim_table() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        sqlx::query("DROP TABLE work_claims")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE store_metadata SET schema_version = 53")
            .execute(&store.pool)
            .await
            .unwrap();
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        migrated
            .put_work_claim(&request("engine-1", "2", &["src/**"]), 1, Session)
            .await
            .unwrap();
        assert_eq!(migrated.work_claims(None).await.unwrap().0.len(), 1);
    }
}
