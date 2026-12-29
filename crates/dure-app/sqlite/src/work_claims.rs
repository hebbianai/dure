mod progress;
pub use progress::*;

use dure_app::{
    AgentIdV1, DomainStoreErrorV1, MAX_WORK_CLAIMS_LISTED_V1, WORK_CLAIM_SCHEMA_VERSION_V1,
    WorkClaimPutReceiptV1, WorkClaimPutRequestV1, WorkClaimRecordV1, work_claim_overlaps,
};
use sqlx::SqliteConnection;

use crate::SqliteDomainStore;
use crate::error::{corrupt_identifier, map_sqlx, serialization};
use crate::schema::{begin_immediate, finish_transaction};

pub(crate) const CREATE_CLAIMS: &str = r#"
CREATE TABLE IF NOT EXISTS work_claims (
    repository TEXT NOT NULL,
    holder TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (repository, holder)
)
"#;

pub(crate) const ADD_PROVEN_AGENT: &str = "ALTER TABLE work_claims ADD COLUMN proven_agent_id TEXT";
pub(crate) const ADD_PROOF_UPDATED_AT: &str =
    "ALTER TABLE work_claims ADD COLUMN proof_updated_at_ms INTEGER";

pub(crate) const ADD_OTHER_ISSUES: &str =
    "ALTER TABLE work_claims ADD COLUMN other_issues_json TEXT";

// The newest put stays in the old, strict format. Bind the other records
// to its exact bytes and proof, since older writers leave this column alone
// and two puts can have the same timestamp. An identical rewrite is invisible.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct OtherIssues {
    primary: String,
    agent: Option<AgentIdV1>,
    claims: Vec<WorkClaimRecordV1>,
}

// All readers, including the branch observer, see the same individual claims.
// A legacy write may also have left the primary's timestamped proof behind.
const CLAIMS: &str = r#"
    WITH claims AS (
        SELECT repository, holder, record_json, 0 AS position,
            CASE WHEN proof_updated_at_ms = json_extract(record_json,'$.updatedAtMs')
                AND (other_issues_json IS NULL
                    OR json_extract(other_issues_json,'$.primary') = record_json
                    OR json_extract(other_issues_json,'$.agent') IS NOT proven_agent_id
                    OR json_extract(json_extract(other_issues_json,'$.primary'),'$.updatedAtMs') <> proof_updated_at_ms)
                THEN proven_agent_id END AS proof
        FROM work_claims
        UNION ALL
        SELECT repository, holder, item.value, item.key + 1, json_extract(item.value,'$.agentId')
        FROM work_claims, json_each(other_issues_json,'$.claims') item
        WHERE json_extract(other_issues_json,'$.primary') = record_json
          AND json_extract(other_issues_json,'$.agent') IS proven_agent_id
    )"#;

// Without a current proof, keep the unique historical terminal lookup.
const CLAIM_AGENT: &str = "coalesce(claims.proof, (SELECT min(history.agent_id)
    FROM agent_runtime_session_history history
    WHERE history.session_id = json_extract(claims.record_json,'$.claim.sessionId')
      AND history.runtime_workspace_id = json_extract(claims.record_json,'$.claim.workspaceId')
    HAVING count(*) = 1))";

type ClaimRow = (String, Option<String>);

fn decode((source, agent): ClaimRow) -> Result<WorkClaimRecordV1, DomainStoreErrorV1> {
    let mut record: WorkClaimRecordV1 =
        serde_json::from_str(&source).map_err(|error| serialization("work claim record", error))?;
    record.agent_id = agent
        .map(AgentIdV1::new)
        .transpose()
        .map_err(|error| corrupt_identifier("proven_agent_id", error))?;
    Ok(record)
}

async fn write_holder_on(
    connection: &mut SqliteConnection,
    repository: &str,
    holder: &str,
    mut records: Vec<WorkClaimRecordV1>,
) -> Result<(), DomainStoreErrorV1> {
    if records.is_empty() {
        sqlx::query("DELETE FROM work_claims WHERE repository=?1 AND holder=?2")
            .bind(repository)
            .bind(holder)
            .execute(connection)
            .await
            .map_err(|e| map_sqlx("delete_work_claim", e))?;
        return Ok(());
    }
    let mut primary = records.remove(0);
    let agent = primary.agent_id.take();
    let record = serde_json::to_string(&primary).map_err(|e| serialization("work claim", e))?;
    let others = if records.is_empty() {
        None
    } else {
        Some(
            serde_json::to_string(&OtherIssues {
                primary: record.clone(),
                agent: agent.clone(),
                claims: records,
            })
            .map_err(|e| serialization("other work claims", e))?,
        )
    };
    sqlx::query(
        "INSERT INTO work_claims (repository, holder, record_json, proven_agent_id, proof_updated_at_ms, other_issues_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(repository, holder) DO UPDATE SET record_json = excluded.record_json,
             proven_agent_id = excluded.proven_agent_id,
             proof_updated_at_ms = excluded.proof_updated_at_ms,
             other_issues_json = excluded.other_issues_json",
    )
    .bind(repository)
    .bind(holder)
    .bind(record)
    .bind(agent.as_ref().map(AgentIdV1::as_str))
    .bind(agent.map(|_| primary.updated_at_ms))
    .bind(others)
    .execute(connection)
    .await
    .map_err(|e| map_sqlx("write_work_claim", e))?;
    Ok(())
}

// A given name stands alone. Only default holders (an agent ID or its
// session) can pick up that agent's other sessions. A release from a new
// session has no workspace, so require one agent across all workspaces.
async fn default_agent_on(
    connection: &mut SqliteConnection,
    holder: &str,
    record: Option<&WorkClaimRecordV1>,
) -> Result<Option<String>, DomainStoreErrorV1> {
    let workspace = if let Some(record) = record {
        let session = record.claim.session_id.as_deref() == Some(holder);
        if let Some(id) = &record.agent_id {
            return Ok((session || id.as_str() == holder).then(|| id.as_str().to_owned()));
        }
        if !session || record.claim.workspace_id.is_none() {
            return Ok(None);
        }
        record.claim.workspace_id.as_deref()
    } else {
        None
    };
    sqlx::query_scalar(
        "SELECT min(agent_id) FROM agent_runtime_session_history
         WHERE session_id=?1 AND (?2 IS NULL OR runtime_workspace_id=?2)
         HAVING count(DISTINCT agent_id)=1",
    )
    .bind(holder)
    .bind(workspace)
    .fetch_optional(connection)
    .await
    .map_err(|e| map_sqlx("work_claims_of_agent", e))
}

struct RepositoryClaims {
    owned: Vec<WorkClaimRecordV1>,
    others: Vec<WorkClaimRecordV1>,
}

impl RepositoryClaims {
    async fn read(
        connection: &mut SqliteConnection,
        repository: &str,
        holder: &str,
        incoming: Option<&WorkClaimRecordV1>,
    ) -> Result<Self, DomainStoreErrorV1> {
        let rows = sqlx::query_as::<_, (String, Option<String>, Option<String>)>(
            sqlx::AssertSqlSafe(format!(
                "{CLAIMS} SELECT record_json, proof, {CLAIM_AGENT}
                 FROM claims WHERE repository=?1 ORDER BY holder, position"
            )),
        )
        .bind(repository)
        .fetch_all(&mut *connection)
        .await
        .map_err(|e| map_sqlx("read_work_claims", e))?
        .into_iter()
        .map(|(source, proof, agent)| Ok((decode((source, proof))?, agent)))
        .collect::<Result<Vec<_>, DomainStoreErrorV1>>()?;
        let current = rows.iter().find(|(row, _)| row.claim.holder == holder);
        let caller = default_agent_on(
            connection,
            holder,
            incoming.or_else(|| current.map(|(row, _)| row)),
        )
        .await?;
        let mut owned = Vec::new();
        let mut others = Vec::new();
        for (row, agent) in rows {
            let default = row.claim.session_id.as_ref() == Some(&row.claim.holder)
                || agent.as_ref() == Some(&row.claim.holder);
            if row.claim.holder == holder || (default && caller.is_some() && agent == caller) {
                owned.push(row);
            } else {
                others.push(row);
            }
        }
        // Keep the legacy release answer: this holder first, then the
        // newest other session. Position zero is the last put for a holder.
        owned.sort_by_key(|row| {
            (row.claim.holder != holder).then_some(std::cmp::Reverse(row.updated_at_ms))
        });
        Ok(Self { owned, others })
    }

    fn for_put(&self, new: &WorkClaimRecordV1, per_issue: bool) -> Vec<WorkClaimRecordV1> {
        let mut records = vec![new.clone()];
        if !per_issue {
            return records;
        }
        // Older sessions can have duplicate issues. Prefer the current
        // holder's record, then the newest of the other sessions.
        let mut seen = std::collections::BTreeSet::from([None, new.claim.issue.as_ref()]);
        for old in &self.owned {
            if !seen.insert(old.claim.issue.as_ref()) {
                continue;
            }
            let mut carried = old.clone();
            if carried.claim.holder != new.claim.holder {
                carried.claim.holder.clone_from(&new.claim.holder);
                // Each issue keeps its own proof. A terminal claim moved
                // to Chat may still need its historical session lookup.
                if new.claim.session_id.is_some() || carried.agent_id.is_some() {
                    carried.claim.session_id.clone_from(&new.claim.session_id);
                    carried
                        .claim
                        .workspace_id
                        .clone_from(&new.claim.workspace_id);
                }
            }
            records.push(carried);
        }
        records
    }

    // Only rewrite affected holders. An alias may also contain a claim
    // whose proof or session identifies a different agent.
    async fn replace(
        &self,
        connection: &mut SqliteConnection,
        repository: &str,
        replacement: Vec<WorkClaimRecordV1>,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut changed = std::collections::BTreeMap::<String, Vec<_>>::new();
        for record in &self.owned {
            changed.entry(record.claim.holder.clone()).or_default();
        }
        for record in replacement {
            changed
                .entry(record.claim.holder.clone())
                .or_default()
                .push(record);
        }
        for record in &self.others {
            if let Some(records) = changed.get_mut(&record.claim.holder) {
                records.push(record.clone());
            }
        }
        for (holder, records) in changed {
            write_holder_on(connection, repository, &holder, records).await?;
        }
        Ok(())
    }
}

pub(crate) async fn claim_started_issue(
    connection: &mut SqliteConnection,
    issue: &dure_app::QueuedIssueV1,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
) -> Result<(), DomainStoreErrorV1> {
    use dure_app::AgentSpawnJournalStateV1::{PromptDeliveryUncertain, Succeeded};
    if !matches!(receipt.state, Succeeded | PromptDeliveryUncertain) {
        return Ok(());
    }
    let plan = &receipt.plan;
    let session_id = receipt
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => {
                Some(session.session_id.clone())
            }
            _ => None,
        });
    // A Chat has no terminal session. The backend has the agent's own launch proof.
    let holder = session_id
        .clone()
        .unwrap_or_else(|| plan.agent_id.as_str().to_owned());
    let claim = WorkClaimRecordV1 {
        schema_version: WORK_CLAIM_SCHEMA_VERSION_V1,
        agent_id: Some(plan.agent_id.clone()),
        claimed_at_ms: receipt.updated_at_ms,
        updated_at_ms: receipt.updated_at_ms,
        claim: dure_app::WorkClaimV1 {
            repository: issue.repository.clone(),
            holder: holder.clone(),
            session_id,
            workspace_id: Some(plan.workspace_id.as_str().to_owned()),
            issue: Some(issue.issue.clone()),
            paths: Vec::new(),
            branch: None,
            worktree: None,
            note: None,
        },
    };
    claim.claim.validate()?;
    let held = RepositoryClaims::read(connection, &issue.repository, &holder, Some(&claim)).await?;
    // The worker may already have declared a branch or paths while its launch was finishing.
    if held
        .owned
        .iter()
        .any(|old| old.claim.issue.is_none() || old.claim.issue == claim.claim.issue)
    {
        return Ok(());
    }
    held.replace(connection, &issue.repository, held.for_put(&claim, true))
        .await
}

fn branch_claim_query() -> String {
    use crate::agent_runtime_close::{EFFECTIVE_CLOSE, REMOVAL_OWNS_CLOSE};
    format!(
        r#"
            {CLAIMS}
            SELECT claims.repository, json_extract(claims.record_json,'$.claim.branch') AS branch,
                   json_extract(claims.record_json,'$.updatedAtMs') AS updated,
                   json_extract(claims.record_json,'$.claimedAtMs') AS first,
                   a.agent_id, w.root_path, r.operation_id
            FROM claims
            CROSS JOIN agents a ON a.agent_id = {CLAIM_AGENT}
            JOIN workspaces w ON w.workspace_id = a.workspace_id
            LEFT JOIN agent_spawn_receipts r ON r.planned_agent_id = a.agent_id AND r.state = 'succeeded'
            LEFT JOIN agent_runtime_selections selections ON selections.agent_id = a.agent_id
            WHERE json_extract(claims.record_json,'$.updatedAtMs') >= ?1
              AND (?2 IS NULL OR a.agent_id = ?2)
              AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes closes
                  WHERE {EFFECTIVE_CLOSE} AND {REMOVAL_OWNS_CLOSE})
            ORDER BY updated DESC, a.agent_id, claims.repository, claims.holder, claims.position"#
    )
}

impl SqliteDomainStore {
    /// A session remains attributable after a restart only if exactly one
    /// registered agent has used it. Return each branch once per agent and
    /// repository, newest claim first. The caller checks the folder.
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
                let branch = row.get::<Option<String>, _>("branch")?;
                if !seen.insert((agent_id.clone(), repository.clone(), branch.clone())) {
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
                        branch,
                        started_at_ms: updated,
                    },
                    first,
                ))
            })
            .collect())
    }

    /// Read overlaps and replace the holder's issue or whole set atomically.
    pub async fn put_work_claim(
        &self,
        request: &WorkClaimPutRequestV1,
        observed_at_ms: i64,
        agent_id: Option<AgentIdV1>,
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
            let repository = &request.claim.repository;
            let holder = &request.claim.holder;
            let held =
                RepositoryClaims::read(&mut connection, repository, holder, Some(&claim)).await?;
            let per_issue = request.keep_other_issues && request.claim.issue.is_some();
            if let Some(current) = held.owned.iter().find(|old| {
                if per_issue {
                    old.claim.issue == request.claim.issue
                } else {
                    old.claim.holder == *holder
                }
            }) {
                claim.claimed_at_ms = current.claimed_at_ms;
                claim.updated_at_ms = observed_at_ms.max(current.updated_at_ms);
            }
            let overlaps = work_claim_overlaps(&request.claim, &held.others);
            if !request.dry_run {
                let records = held.for_put(&claim, per_issue);
                held.replace(&mut connection, repository, records).await?;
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
        let rows = sqlx::query_as::<_, ClaimRow>(sqlx::AssertSqlSafe(format!(
            "{CLAIMS} SELECT record_json, proof FROM claims WHERE ?1 IS NULL OR repository = ?1 \
            ORDER BY repository, holder, position LIMIT ?2"
        )))
        .bind(repository)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("list_work_claims", error))?;
        let complete = rows.len() <= MAX_WORK_CLAIMS_LISTED_V1;
        let claims = rows
            .into_iter()
            .take(MAX_WORK_CLAIMS_LISTED_V1)
            .map(decode)
            .collect::<Result<_, _>>()?;
        Ok((claims, complete))
    }

    /// Release the holder's claim. A default claim takes the agent's other
    /// default ones with it.
    pub async fn release_work_claim(
        &self,
        repository: &str,
        holder: &str,
    ) -> Result<Option<WorkClaimRecordV1>, DomainStoreErrorV1> {
        Ok(self
            .release_work_claims(repository, holder, None)
            .await?
            .into_iter()
            .next())
    }

    /// Return every released record, with the legacy answer first. A scoped
    /// release must not drop a different issue held under an earlier session.
    pub async fn release_work_claims(
        &self,
        repository: &str,
        holder: &str,
        issue: Option<&str>,
    ) -> Result<Vec<WorkClaimRecordV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("release_work_claim", error))?;
        begin_immediate(&mut connection, "release_work_claim").await?;
        let result = async {
            let held = RepositoryClaims::read(&mut connection, repository, holder, None).await?;
            let (released, kept): (Vec<_>, _) = held
                .owned
                .iter()
                .cloned()
                .partition(|record| issue.is_none() || record.claim.issue.as_deref() == issue);
            if !released.is_empty() {
                held.replace(&mut connection, repository, kept).await?;
            }
            Ok(released)
        }
        .await;
        finish_transaction(&mut connection, "release_work_claim", result).await
    }
}

#[cfg(test)]
mod tests {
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
                "UPDATE work_claims SET proven_agent_id = json_extract(record_json,'$.claim.branch'),
                    proof_updated_at_ms = 1,
                    record_json = json_remove(record_json,'$.claim.sessionId','$.claim.workspaceId')
                 WHERE rowid % 2 = 0",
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
            keep_other_issues: false,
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
            store.put_work_claim(&session(id), 1, None).await.unwrap();
        }
        let mut elsewhere = session("one");
        elsewhere.claim.repository = "/other/.git".into();
        store.put_work_claim(&elsewhere, 1, None).await.unwrap();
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
    async fn claim_issues_follow_the_agent_and_keep_their_own_time_and_proof() {
        let (_root, store) = rebound_claims().await;
        let repo = "/work/repo/.git";
        let agent = || Some(AgentIdV1::new("a").unwrap());
        let put = async |holder: &str, issue: &str, at, proof| {
            let mut request = session(holder);
            request.keep_other_issues = true;
            request.claim.issue = Some(issue.into());
            request.claim.branch = Some(format!("topic-{issue}"));
            store.put_work_claim(&request, at, proof).await.unwrap()
        };
        let first = put("one", "7", 10, agent()).await;
        assert_eq!(first.claim.claimed_at_ms, 10);
        put("one", "8", 20, None).await;
        let refreshed = put("new", "8", 30, None).await;
        assert!(refreshed.overlaps.is_empty());
        assert_eq!(refreshed.claim.claimed_at_ms, 20);
        assert_eq!(refreshed.claim.updated_at_ms, 30);
        let rows = store.work_claims(Some(repo)).await.unwrap().0;
        assert!(
            rows.iter()
                .all(|r| !matches!(r.claim.holder.as_str(), "one" | "two"))
        );
        let carried = rows
            .iter()
            .find(|r| r.claim.issue.as_deref() == Some("7"))
            .unwrap();
        assert_eq!(carried.claim.holder, "new");
        assert_eq!(carried.agent_id, agent());
        assert_eq!(carried.updated_at_ms, 10);
        assert_eq!(refreshed.claim.agent_id, None);
        let conflict = put("other", "7", 40, None).await;
        assert_eq!(conflict.overlaps.len(), 1);
        assert_eq!(&conflict.overlaps[0].held, carried);
        let released = store
            .release_work_claims(repo, "two", Some("8"))
            .await
            .unwrap();
        assert_eq!(released, [refreshed.claim]);
        assert!(
            store
                .work_claims(Some(repo))
                .await
                .unwrap()
                .0
                .contains(carried)
        );
        let released = store
            .release_work_claim(repo, "two")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&released, carried);
        assert_eq!(store.work_claims(Some(repo)).await.unwrap().0.len(), 4);
    }

    #[tokio::test]
    async fn each_named_issue_needs_its_own_proof_or_unique_session() {
        let (_root, store) = rebound_claims().await;
        for (branch, proof) in [
            ("hidden", None),
            ("first", Some("a")),
            ("second", Some("b")),
        ] {
            let mut claim = session("shared");
            claim.claim.holder = "named".into();
            claim.claim.branch = Some(branch.into());
            claim.claim.issue = Some(branch.into());
            claim.keep_other_issues = true;
            let agent = proof.map(|id| AgentIdV1::new(id).unwrap());
            store.put_work_claim(&claim, 10, agent).await.unwrap();
        }
        let runs = store.branch_claim_candidates(0, None).await.unwrap();
        assert_eq!(
            runs.iter()
                .map(|(run, _)| (run.agent_id.as_str(), run.branch.as_str()))
                .collect::<Vec<_>>(),
            [("a", "first"), ("b", "second")]
        );
        let repo = "/work/repo/.git";
        store
            .release_work_claims(repo, "named", Some("second"))
            .await
            .unwrap();
        let promoted = store
            .release_work_claim(repo, "named")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(promoted.agent_id.unwrap().as_str(), "a");
        assert_eq!(store.work_claims(Some(repo)).await.unwrap().0.len(), 5);
    }

    #[tokio::test]
    async fn claim_issues_obey_the_list_limit_even_for_one_holder() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        for n in 0..=MAX_WORK_CLAIMS_LISTED_V1 {
            let mut claim = request("lead", &n.to_string(), &[]);
            claim.keep_other_issues = true;
            store.put_work_claim(&claim, 1, None).await.unwrap();
        }
        let (claims, complete) = store.work_claims(None).await.unwrap();
        assert!(!complete);
        assert_eq!(claims.len(), MAX_WORK_CLAIMS_LISTED_V1);
        let mut reset = request("lead", "1", &["src/**"]);
        reset.claim.issue = None;
        let only = store.put_work_claim(&reset, 2, None).await.unwrap();
        assert!(only.overlaps.is_empty());
        assert_eq!(
            store.work_claims(None).await.unwrap(),
            (vec![only.claim], true)
        );
    }

    #[tokio::test]
    async fn claim_issues_disappear_on_an_older_writers_same_time_upsert_or_delete() {
        let (_root, store) = rebound_claims().await;
        let repo = "/work/repo/.git";
        let agent = || Some(AgentIdV1::new("a").unwrap());
        let read = async || {
            store
                .work_claims(Some(repo))
                .await
                .unwrap()
                .0
                .into_iter()
                .filter(|r| r.claim.holder == "named")
                .collect::<Vec<_>>()
        };
        for delete in [false, true] {
            for issue in ["7", "8"] {
                let mut claim = request("named", issue, &[]);
                claim.keep_other_issues = true;
                claim.claim.branch = Some(issue.into());
                store.put_work_claim(&claim, 10, agent()).await.unwrap();
            }
            let rows = read().await;
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|row| row.agent_id == agent()));
            let old: String =
                sqlx::query_scalar("SELECT record_json FROM work_claims WHERE holder='named'")
                    .fetch_one(&store.pool)
                    .await
                    .unwrap();
            let mut current: WorkClaimRecordV1 = serde_json::from_str(&old).unwrap();
            assert_eq!(current.agent_id, None);
            assert_eq!(current.claim.issue.as_deref(), Some("8"));
            if delete {
                sqlx::query("DELETE FROM work_claims WHERE repository=?1 AND holder='named'")
                    .bind(repo)
                    .execute(&store.pool)
                    .await
                    .unwrap();
                assert!(read().await.is_empty());
            } else {
                current.claim = request("named", "9", &[]).claim;
                sqlx::query("INSERT INTO work_claims (repository, holder, record_json) VALUES (?1,'named',?2)
                    ON CONFLICT(repository, holder) DO UPDATE SET record_json=excluded.record_json")
                    .bind(repo).bind(serde_json::to_string(&current).unwrap()).execute(&store.pool).await.unwrap();
                assert_eq!(read().await, [current]);
                store.release_work_claim(repo, "named").await.unwrap();
            }
            assert!(
                store
                    .branch_claim_candidates(0, None)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[tokio::test]
    async fn an_older_backend_can_read_and_rewrite_a_proven_claim_without_inheriting_its_proof() {
        let (_root, store) = rebound_claims().await;
        let repo = "/work/repo/.git";
        let mut chat = request("writer", "2", &[]);
        chat.claim.branch = Some("topic".into());
        let agent = dure_app::AgentIdV1::new("a").unwrap();
        let receipt = store.put_work_claim(&chat, 2, Some(agent)).await.unwrap();
        let record: String =
            sqlx::query_scalar("SELECT record_json FROM work_claims WHERE holder='writer'")
                .fetch_one(&store.pool)
                .await
                .unwrap();
        let expected = serde_json::json!({
            "schemaVersion":1, "claim":chat.claim, "claimedAtMs":2, "updatedAtMs":2
        });
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&record).unwrap(),
            expected
        );
        let listed = store.work_claims(Some(repo)).await.unwrap().0;
        assert!(listed.contains(&receipt.claim));
        assert_eq!(serde_json::json!(receipt.claim)["agentId"], "a");

        // The previous writer only updates record_json for the same holder.
        let mut replacement = session("other").claim;
        replacement.holder = "writer".into();
        replacement.branch = Some("new".into());
        sqlx::query(
            "INSERT INTO work_claims (repository, holder, record_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(repository, holder) DO UPDATE SET record_json = excluded.record_json",
        )
        .bind(repo)
        .bind("writer")
        .bind(
            serde_json::json!({
                "schemaVersion":1, "claim":replacement, "claimedAtMs":2, "updatedAtMs":3
            })
            .to_string(),
        )
        .execute(&store.pool)
        .await
        .unwrap();
        let listed = store.work_claims(Some(repo)).await.unwrap().0;
        let current = listed.iter().find(|r| r.claim.holder == "writer").unwrap();
        assert!(serde_json::json!(current).get("agentId").is_none());
        let runs = store.branch_claim_candidates(0, None).await.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].0.agent_id.as_str(), "b");
        assert_eq!(runs[0].0.branch, "new");
        let released = store
            .release_work_claim(repo, "writer")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&released, current);
        // "writer" is a given name, so B's own claim stays.
        let left = store.work_claims(Some(repo)).await.unwrap().0;
        assert!(left.iter().any(|row| row.claim.holder == "other"));
    }

    #[tokio::test]
    async fn claims_under_given_names_stand_alone_beside_the_agents_default_one() {
        let (_root, store) = rebound_claims().await;
        let repo = "/work/repo/.git";
        let agent = || Some(AgentIdV1::new("a").unwrap());
        // One lead claims for two workers, then for itself in Chat and terminal.
        for holder in ["worker-a", "worker-b", "a", "worker-a"] {
            store
                .put_work_claim(&request(holder, "7", &[]), 2, agent())
                .await
                .unwrap();
        }
        let holders = async || {
            let rows = store.work_claims(Some(repo)).await.unwrap().0;
            rows.into_iter()
                .map(|row| row.claim.holder)
                .collect::<Vec<_>>()
        };
        // Its default claim replaced its two sessions' rows, not the workers'.
        assert_eq!(
            holders().await,
            ["a", "other", "shared", "unknown", "worker-a", "worker-b"]
        );
        store
            .put_work_claim(&session("new"), 3, agent())
            .await
            .unwrap();
        assert_eq!(
            holders().await,
            ["new", "other", "shared", "unknown", "worker-a", "worker-b"]
        );
        // The second worker's overlap with the first is reported, not deleted.
        let mut again = request("worker-b", "7", &[]);
        again.dry_run = true;
        let checked = store.put_work_claim(&again, 4, agent()).await.unwrap();
        assert_eq!(checked.overlaps.len(), 1);
        assert_eq!(checked.overlaps[0].held.claim.holder, "worker-a");
        store.release_work_claim(repo, "worker-a").await.unwrap();
        assert_eq!(
            holders().await,
            ["new", "other", "shared", "unknown", "worker-b"]
        );
        store.release_work_claim(repo, "new").await.unwrap();
        assert_eq!(holders().await, ["other", "shared", "unknown", "worker-b"]);
    }

    #[tokio::test]
    async fn mixed_claims_watch_each_branch_and_release_only_its_agent() {
        let (_root, store) = rebound_claims().await;
        let repo = "/work/repo/.git";
        // A legacy terminal row and a newer Chat row of A already coexist.
        // Chat reported B's session, but its process identified A. The
        // second unproven row has B's session and uses the historical lookup.
        sqlx::query(
            "UPDATE work_claims SET record_json=json_set(record_json,'$.claim.branch',holder)
             WHERE repository=?1 AND holder IN ('one','other')",
        )
        .bind(repo)
        .execute(&store.pool)
        .await
        .unwrap();
        for (holder, agent) in [("a", Some("a")), ("outside", None)] {
            sqlx::query(
                "INSERT INTO work_claims (repository, holder, record_json, proven_agent_id, proof_updated_at_ms)
                 SELECT repository, ?1, json_set(record_json,
                    '$.claim.holder',?1,'$.claim.branch',?1,'$.updatedAtMs',2),
                    ?2, CASE WHEN ?2 IS NOT NULL THEN 2 END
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
            [("a", "a"), ("b", "outside"), ("a", "one"), ("b", "other")]
        );
        store.release_work_claim(repo, "a").await.unwrap();
        assert_eq!(
            store
                .work_claims(Some(repo))
                .await
                .unwrap()
                .0
                .iter()
                .map(|row| row.claim.holder.as_str())
                .collect::<Vec<_>>(),
            ["other", "outside", "shared", "unknown"]
        );
        store.release_work_claim(repo, "outside").await.unwrap();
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
            store.put_work_claim(&session(id), 2, None).await.unwrap();
            assert_eq!(store.work_claims(Some(repo)).await.unwrap().0.len(), 5);
            store.release_work_claim(repo, id).await.unwrap().unwrap();
            assert_eq!(store.work_claims(Some(repo)).await.unwrap().0.len(), 4);
            store.put_work_claim(&session(id), 3, None).await.unwrap();
        }
        let mut next = session("new");
        next.dry_run = true;
        let checked = store.put_work_claim(&next, 4, None).await.unwrap();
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
        let recorded = store.put_work_claim(&next, 5, None).await.unwrap();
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
            .put_work_claim(&request("engine-1", "2", &["Sources/Engine/**"]), 10, None)
            .await
            .unwrap();
        assert!(first.recorded);
        assert!(first.overlaps.is_empty());
        assert_eq!(first.claim.claimed_at_ms, 10);

        let mut check = request("engine-2", "3", &["Sources/Engine/Core"]);
        check.dry_run = true;
        let checked = store.put_work_claim(&check, 20, None).await.unwrap();
        assert!(!checked.recorded);
        assert_eq!(checked.overlaps.len(), 1);
        assert_eq!(checked.overlaps[0].held, first.claim);
        assert_eq!(
            checked.overlaps[0].reasons,
            vec![WorkClaimOverlapReasonV1::Paths]
        );
        assert_eq!(store.work_claims(None).await.unwrap().0.len(), 1);

        let second = store
            .put_work_claim(&request("engine-2", "2", &["Sources/UI/**"]), 30, None)
            .await
            .unwrap();
        assert_eq!(
            second.overlaps[0].reasons,
            vec![WorkClaimOverlapReasonV1::Issue]
        );

        // The same holder replaces its claim and keeps when it first claimed.
        let replaced = store
            .put_work_claim(&request("engine-1", "4", &["Docs/**"]), 25, None)
            .await
            .unwrap();
        assert!(replaced.overlaps.is_empty());
        assert_eq!(replaced.claim.claimed_at_ms, 10);
        assert_eq!(replaced.claim.updated_at_ms, 25);

        let mut elsewhere = request("engine-1", "2", &["Sources/Engine/**"]);
        elsewhere.claim.repository = "/work/other/.git".into();
        store.put_work_claim(&elsewhere, 40, None).await.unwrap();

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
            store.put_work_claim(&empty, 1, None).await,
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
            .put_work_claim(&request("engine-1", "2", &["src/**"]), 1, None)
            .await
            .unwrap();
        assert_eq!(migrated.work_claims(None).await.unwrap().0.len(), 1);
    }
}
