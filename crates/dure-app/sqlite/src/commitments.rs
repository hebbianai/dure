use dure_app::{
    AgentIdV1, COMMITMENT_SCHEMA_VERSION_V1, CommitmentAddOutcomeV1, CommitmentListFilterV1,
    CommitmentMutationOutcomeV1, CommitmentPartyKindV1, CommitmentRecordV1, CommitmentStatusV1,
    CommitmentWakeOutcomeV1, DomainStoreErrorV1, MAX_COMMITMENTS_LISTED_V1,
    MAX_OPEN_COMMITMENTS_PER_AGENT_V1, NewCommitmentV1, validate_commitment_id, validate_due_at_ms,
    validate_optional_note,
};
use sqlx::{QueryBuilder, Sqlite, SqliteConnection};

use crate::SqliteDomainStore;
use crate::error::{corrupt_identifier, map_sqlx};
use crate::schema::{begin_immediate, finish_transaction};

pub(crate) const CREATE_COMMITMENTS: &str = r#"
CREATE TABLE IF NOT EXISTS commitments (
    commitment_id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    owner_agent_id TEXT,
    counterpart TEXT NOT NULL,
    counterpart_kind TEXT NOT NULL CHECK (counterpart_kind IN ('person', 'agent')),
    counterpart_agent_id TEXT,
    text TEXT NOT NULL,
    due_at_ms INTEGER NOT NULL CHECK (due_at_ms >= 0),
    status TEXT NOT NULL CHECK (status IN ('open', 'done', 'cancelled')),
    note TEXT,
    idempotency_key TEXT UNIQUE,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    closed_at_ms INTEGER CHECK (closed_at_ms IS NULL OR closed_at_ms >= created_at_ms),
    woken_for_due_at_ms INTEGER CHECK (woken_for_due_at_ms IS NULL OR woken_for_due_at_ms >= 0),
    woken_at_ms INTEGER CHECK (woken_at_ms IS NULL OR woken_at_ms >= 0),
    wake_outcome TEXT CHECK (wake_outcome IS NULL OR wake_outcome IN ('sent', 'agent_gone')),
    last_compaction_stop_ms INTEGER CHECK (last_compaction_stop_ms IS NULL OR last_compaction_stop_ms >= 0)
)
"#;

pub(crate) const CREATE_COMMITMENTS_OPEN_DUE_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS commitments_open_due_idx
ON commitments (due_at_ms, created_at_ms, commitment_id)
WHERE status = 'open'
"#;

pub(crate) const CREATE_COMMITMENTS_OWNER_AGENT_OPEN_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS commitments_owner_agent_open_idx
ON commitments (owner_agent_id, due_at_ms, commitment_id)
WHERE status = 'open' AND owner_agent_id IS NOT NULL
"#;

pub(crate) const CREATE_COMMITMENTS_COUNTERPART_AGENT_OPEN_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS commitments_counterpart_agent_open_idx
ON commitments (counterpart_agent_id, due_at_ms, commitment_id)
WHERE status = 'open' AND counterpart_agent_id IS NOT NULL
"#;

type CommitmentRow = (
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    String,
    i64,
    String,
    Option<String>,
    i64,
    i64,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
);

macro_rules! select_commitments {
    ($clause:literal) => {
        concat!(
            "SELECT commitment_id, owner, owner_agent_id, counterpart, counterpart_kind, \
             counterpart_agent_id, text, due_at_ms, status, note, created_at_ms, updated_at_ms, \
             closed_at_ms, woken_at_ms, woken_for_due_at_ms, wake_outcome \
             FROM commitments ",
            $clause
        )
    };
}

const SELECT_BY_ID: &str = select_commitments!("WHERE commitment_id = ?1");
const SELECT_BY_IDEMPOTENCY_KEY: &str = select_commitments!("WHERE idempotency_key = ?1");
const SELECT_LIST_PREFIX: &str = select_commitments!("WHERE 1 = 1");
const SELECT_DUE: &str = select_commitments!(
    "WHERE status = 'open' \
       AND owner_agent_id IS NOT NULL \
       AND (woken_for_due_at_ms IS NULL OR woken_for_due_at_ms <> due_at_ms) \
       AND due_at_ms <= ?1 \
     ORDER BY due_at_ms ASC, created_at_ms ASC, commitment_id ASC \
     LIMIT ?2"
);
const SELECT_DUE_AFTER: &str = select_commitments!(
    "WHERE status = 'open' \
       AND owner_agent_id IS NOT NULL \
       AND (woken_for_due_at_ms IS NULL OR woken_for_due_at_ms <> due_at_ms) \
       AND due_at_ms <= ?1 \
       AND (due_at_ms, created_at_ms, commitment_id) > (?2, ?3, ?4) \
     ORDER BY due_at_ms ASC, created_at_ms ASC, commitment_id ASC \
     LIMIT ?5"
);
const SELECT_OPEN_FOR_AGENT: &str = select_commitments!(
    "WHERE status = 'open' AND owner_agent_id = ?1 \
     ORDER BY due_at_ms ASC, created_at_ms ASC, commitment_id ASC \
     LIMIT ?2"
);

fn decode(row: CommitmentRow) -> Result<CommitmentRecordV1, DomainStoreErrorV1> {
    let (
        commitment_id,
        owner,
        owner_agent_id,
        counterpart,
        counterpart_kind,
        counterpart_agent_id,
        text,
        due_at_ms,
        status,
        note,
        created_at_ms,
        updated_at_ms,
        closed_at_ms,
        woken_at_ms,
        woken_for_due_at_ms,
        wake_outcome,
    ) = row;
    let owner_agent_id = owner_agent_id
        .map(AgentIdV1::new)
        .transpose()
        .map_err(|error| corrupt_identifier("owner_agent_id", error))?;
    let counterpart_agent_id = counterpart_agent_id
        .map(AgentIdV1::new)
        .transpose()
        .map_err(|error| corrupt_identifier("counterpart_agent_id", error))?;
    Ok(CommitmentRecordV1 {
        schema_version: COMMITMENT_SCHEMA_VERSION_V1,
        commitment_id,
        owner,
        owner_agent_id,
        counterpart,
        counterpart_kind: CommitmentPartyKindV1::from_db(&counterpart_kind)?,
        counterpart_agent_id,
        text,
        due_at_ms,
        status: CommitmentStatusV1::from_db(&status)?,
        note,
        created_at_ms,
        updated_at_ms,
        closed_at_ms,
        woken_at_ms,
        woken_for_due_at_ms,
        wake_outcome: wake_outcome
            .as_deref()
            .map(CommitmentWakeOutcomeV1::from_db)
            .transpose()?,
    })
}

async fn load_by_id(
    connection: &mut SqliteConnection,
    commitment_id: &str,
) -> Result<Option<CommitmentRecordV1>, DomainStoreErrorV1> {
    let row: Option<CommitmentRow> = sqlx::query_as(SELECT_BY_ID)
        .bind(commitment_id)
        .fetch_optional(connection)
        .await
        .map_err(|error| map_sqlx("load_commitment", error))?;
    row.map(decode).transpose()
}

async fn load_by_idempotency_key(
    connection: &mut SqliteConnection,
    key: &str,
) -> Result<Option<CommitmentRecordV1>, DomainStoreErrorV1> {
    let row: Option<CommitmentRow> = sqlx::query_as(SELECT_BY_IDEMPOTENCY_KEY)
        .bind(key)
        .fetch_optional(connection)
        .await
        .map_err(|error| map_sqlx("load_commitment_by_idempotency_key", error))?;
    row.map(decode).transpose()
}

fn matches_idempotent_create(existing: &CommitmentRecordV1, request: &NewCommitmentV1) -> bool {
    let same_owner = existing.owner_agent_id == request.owner_agent_id
        && (existing.owner_agent_id.is_some() || existing.owner == request.owner);
    let same_counterpart = existing.counterpart_agent_id == request.counterpart_agent_id
        && (existing.counterpart_agent_id.is_some() || existing.counterpart == request.counterpart);
    same_owner
        && same_counterpart
        && existing.counterpart_kind == request.counterpart_kind
        && existing.text == request.text
        && existing.due_at_ms == request.due_at_ms
}

impl SqliteDomainStore {
    pub async fn add_commitment(
        &self,
        new: &NewCommitmentV1,
        now_ms: i64,
    ) -> Result<CommitmentAddOutcomeV1, DomainStoreErrorV1> {
        new.validate()?;
        if now_ms < 0 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "createdAtMs",
                reason: "must be a non-negative Unix timestamp".to_owned(),
            });
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("acquire_add_commitment", error))?;
        begin_immediate(&mut connection, "begin_add_commitment").await?;
        let outcome = async {
            if let Some(key) = new.idempotency_key.as_deref()
                && let Some(existing) = load_by_idempotency_key(&mut connection, key).await?
            {
                if matches_idempotent_create(&existing, new) {
                    return Ok(CommitmentAddOutcomeV1 {
                        commitment: existing,
                        created: false,
                    });
                }
                return Err(DomainStoreErrorV1::IdempotencyConflict {
                    reason: format!(
                        "idempotency key {key} already used for a different commitment"
                    ),
                });
            }
            if load_by_id(&mut connection, &new.commitment_id)
                .await?
                .is_some()
            {
                return Err(DomainStoreErrorV1::IdentityConflict {
                    entity: "commitment_id",
                    id: new.commitment_id.clone(),
                    reason: "commitment id already exists".to_owned(),
                });
            }
            if let Some(owner_agent_id) = &new.owner_agent_id {
                let open_count: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM commitments WHERE status = 'open' AND owner_agent_id = ?1",
                )
                .bind(owner_agent_id.as_str())
                .fetch_one(&mut *connection)
                .await
                .map_err(|error| map_sqlx("count_agent_open_commitments", error))?;
                if open_count >= MAX_OPEN_COMMITMENTS_PER_AGENT_V1 as i64 {
                    return Err(DomainStoreErrorV1::Unavailable {
                        entity: "commitment_open_limit",
                        id: owner_agent_id.as_str().to_owned(),
                        reason: format!(
                            "agent already has {MAX_OPEN_COMMITMENTS_PER_AGENT_V1} open commitments; complete or cancel one first"
                        ),
                    });
                }
            }
            sqlx::query(
                "INSERT INTO commitments (
                    commitment_id, owner, owner_agent_id, counterpart, counterpart_kind,
                    counterpart_agent_id, text, due_at_ms, status, note, idempotency_key,
                    created_at_ms, updated_at_ms, closed_at_ms,
                    woken_for_due_at_ms, woken_at_ms, wake_outcome, last_compaction_stop_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'open', NULL, ?9, ?10, ?10, NULL, NULL, NULL, NULL, NULL)",
            )
            .bind(&new.commitment_id)
            .bind(&new.owner)
            .bind(new.owner_agent_id.as_ref().map(AgentIdV1::as_str))
            .bind(&new.counterpart)
            .bind(new.counterpart_kind.as_str())
            .bind(new.counterpart_agent_id.as_ref().map(AgentIdV1::as_str))
            .bind(&new.text)
            .bind(new.due_at_ms)
            .bind(new.idempotency_key.as_deref())
            .bind(now_ms)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("insert_commitment", error))?;
            Ok(CommitmentAddOutcomeV1 {
                commitment: CommitmentRecordV1 {
                    schema_version: COMMITMENT_SCHEMA_VERSION_V1,
                    commitment_id: new.commitment_id.clone(),
                    owner: new.owner.clone(),
                    owner_agent_id: new.owner_agent_id.clone(),
                    counterpart: new.counterpart.clone(),
                    counterpart_kind: new.counterpart_kind,
                    counterpart_agent_id: new.counterpart_agent_id.clone(),
                    text: new.text.clone(),
                    due_at_ms: new.due_at_ms,
                    status: CommitmentStatusV1::Open,
                    note: None,
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                    closed_at_ms: None,
                    woken_at_ms: None,
                    woken_for_due_at_ms: None,
                    wake_outcome: None,
                },
                created: true,
            })
        }
        .await;
        finish_transaction(&mut connection, "commit_add_commitment", outcome).await
    }

    pub async fn commitment(
        &self,
        commitment_id: &str,
    ) -> Result<Option<CommitmentRecordV1>, DomainStoreErrorV1> {
        validate_commitment_id(commitment_id)?;
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("acquire_commitment", error))?;
        load_by_id(&mut connection, commitment_id).await
    }

    pub async fn list_commitments(
        &self,
        filter: &CommitmentListFilterV1,
    ) -> Result<(Vec<CommitmentRecordV1>, bool), DomainStoreErrorV1> {
        let mut query = QueryBuilder::<Sqlite>::new(SELECT_LIST_PREFIX);
        if let Some(status) = filter.status {
            query.push(" AND status = ").push_bind(status.as_str());
        }
        match (&filter.owner_agent_id, &filter.owner) {
            (Some(agent_id), Some(owner)) => {
                query
                    .push(" AND (owner_agent_id = ")
                    .push_bind(agent_id.as_str())
                    .push(" OR (owner_agent_id IS NULL AND LOWER(owner) = LOWER(")
                    .push_bind(owner.as_str())
                    .push(")))");
            }
            (Some(agent_id), None) => {
                query
                    .push(" AND owner_agent_id = ")
                    .push_bind(agent_id.as_str());
            }
            (None, Some(owner)) => {
                query
                    .push(" AND (LOWER(owner) = LOWER(")
                    .push_bind(owner.as_str())
                    .push(") OR owner_agent_id = ")
                    .push_bind(owner.as_str())
                    .push(")");
            }
            (None, None) => {}
        }
        match (&filter.counterpart_agent_id, &filter.counterpart) {
            (Some(agent_id), Some(counterpart)) => {
                query
                    .push(" AND (counterpart_agent_id = ")
                    .push_bind(agent_id.as_str())
                    .push(" OR (counterpart_agent_id IS NULL AND LOWER(counterpart) = LOWER(")
                    .push_bind(counterpart.as_str())
                    .push(")))");
            }
            (Some(agent_id), None) => {
                query
                    .push(" AND counterpart_agent_id = ")
                    .push_bind(agent_id.as_str());
            }
            (None, Some(counterpart)) => {
                query
                    .push(" AND (LOWER(counterpart) = LOWER(")
                    .push_bind(counterpart.as_str())
                    .push(") OR counterpart_agent_id = ")
                    .push_bind(counterpart.as_str())
                    .push(")");
            }
            (None, None) => {}
        }
        if let Some(agent_id) = &filter.involving_agent_id {
            query
                .push(" AND (owner_agent_id = ")
                .push_bind(agent_id.as_str())
                .push(" OR counterpart_agent_id = ")
                .push_bind(agent_id.as_str())
                .push(")");
        }
        query.push(
            " ORDER BY CASE status WHEN 'open' THEN 0 WHEN 'done' THEN 1 ELSE 2 END, \
              due_at_ms ASC, created_at_ms ASC, commitment_id ASC LIMIT ",
        );
        query.push_bind((MAX_COMMITMENTS_LISTED_V1 + 1) as i64);

        let rows: Vec<CommitmentRow> = query
            .build_query_as()
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("list_commitments", error))?;
        let complete = rows.len() <= MAX_COMMITMENTS_LISTED_V1;
        let items = rows
            .into_iter()
            .take(MAX_COMMITMENTS_LISTED_V1)
            .map(decode)
            .collect::<Result<Vec<_>, _>>()?;
        Ok((items, complete))
    }

    pub async fn move_commitment(
        &self,
        commitment_id: &str,
        due_at_ms: i64,
        note: Option<&str>,
        now_ms: i64,
    ) -> Result<CommitmentMutationOutcomeV1, DomainStoreErrorV1> {
        validate_commitment_id(commitment_id)?;
        validate_due_at_ms(due_at_ms)?;
        validate_optional_note(note)?;
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("acquire_move_commitment", error))?;
        begin_immediate(&mut connection, "begin_move_commitment").await?;
        let outcome = async {
            let Some(mut existing) = load_by_id(&mut connection, commitment_id).await? else {
                return Err(DomainStoreErrorV1::NotFound {
                    entity: "commitment",
                    id: commitment_id.to_owned(),
                });
            };
            if existing.status != CommitmentStatusV1::Open {
                return Err(DomainStoreErrorV1::IdentityConflict {
                    entity: "commitment",
                    id: commitment_id.to_owned(),
                    reason: format!(
                        "commitment is already {} and cannot be moved",
                        existing.status.as_str()
                    ),
                });
            }
            let due_changed = existing.due_at_ms != due_at_ms;
            let note_changed = note.is_some() && existing.note.as_deref() != note;
            if !due_changed && !note_changed {
                return Ok(CommitmentMutationOutcomeV1 {
                    commitment: existing,
                    changed: false,
                });
            }
            let updated_at_ms = now_ms.max(existing.updated_at_ms);
            let next_note = note
                .map(ToOwned::to_owned)
                .or_else(|| existing.note.clone());
            if due_changed {
                sqlx::query(
                    "UPDATE commitments
                     SET due_at_ms = ?2,
                         note = ?3,
                         updated_at_ms = ?4,
                         woken_for_due_at_ms = NULL,
                         woken_at_ms = NULL,
                         wake_outcome = NULL
                     WHERE commitment_id = ?1",
                )
                .bind(commitment_id)
                .bind(due_at_ms)
                .bind(next_note.as_deref())
                .bind(updated_at_ms)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("move_commitment", error))?;
                existing.due_at_ms = due_at_ms;
                existing.woken_for_due_at_ms = None;
                existing.woken_at_ms = None;
                existing.wake_outcome = None;
            } else {
                sqlx::query(
                    "UPDATE commitments SET note = ?2, updated_at_ms = ?3 WHERE commitment_id = ?1",
                )
                .bind(commitment_id)
                .bind(next_note.as_deref())
                .bind(updated_at_ms)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("move_commitment_note", error))?;
            }
            existing.note = next_note;
            existing.updated_at_ms = updated_at_ms;
            Ok(CommitmentMutationOutcomeV1 {
                commitment: existing,
                changed: true,
            })
        }
        .await;
        finish_transaction(&mut connection, "commit_move_commitment", outcome).await
    }

    pub async fn close_commitment(
        &self,
        commitment_id: &str,
        target: CommitmentStatusV1,
        note: Option<&str>,
        now_ms: i64,
    ) -> Result<CommitmentMutationOutcomeV1, DomainStoreErrorV1> {
        validate_commitment_id(commitment_id)?;
        validate_optional_note(note)?;
        if target == CommitmentStatusV1::Open {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "status",
                reason: "close status must be done or cancelled".to_owned(),
            });
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("acquire_close_commitment", error))?;
        begin_immediate(&mut connection, "begin_close_commitment").await?;
        let outcome = async {
            let Some(mut existing) = load_by_id(&mut connection, commitment_id).await? else {
                return Err(DomainStoreErrorV1::NotFound {
                    entity: "commitment",
                    id: commitment_id.to_owned(),
                });
            };
            if existing.status == target {
                if note.is_none() || existing.note.as_deref() == note {
                    return Ok(CommitmentMutationOutcomeV1 {
                        commitment: existing,
                        changed: false,
                    });
                }
                let updated_at_ms = now_ms.max(existing.updated_at_ms);
                sqlx::query(
                    "UPDATE commitments SET note = ?2, updated_at_ms = ?3 WHERE commitment_id = ?1",
                )
                .bind(commitment_id)
                .bind(note)
                .bind(updated_at_ms)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("update_closed_commitment_note", error))?;
                existing.note = note.map(ToOwned::to_owned);
                existing.updated_at_ms = updated_at_ms;
                return Ok(CommitmentMutationOutcomeV1 {
                    commitment: existing,
                    changed: true,
                });
            }
            if existing.status != CommitmentStatusV1::Open {
                return Err(DomainStoreErrorV1::IdentityConflict {
                    entity: "commitment",
                    id: commitment_id.to_owned(),
                    reason: format!("commitment is already {}", existing.status.as_str()),
                });
            }
            let updated_at_ms = now_ms.max(existing.updated_at_ms);
            let closed_at_ms = now_ms.max(existing.created_at_ms);
            let next_note = note
                .map(ToOwned::to_owned)
                .or_else(|| existing.note.clone());
            sqlx::query(
                "UPDATE commitments
                 SET status = ?2,
                     note = ?3,
                     updated_at_ms = ?4,
                     closed_at_ms = ?5
                 WHERE commitment_id = ?1",
            )
            .bind(commitment_id)
            .bind(target.as_str())
            .bind(next_note.as_deref())
            .bind(updated_at_ms)
            .bind(closed_at_ms)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("close_commitment", error))?;
            existing.status = target;
            existing.note = next_note;
            existing.updated_at_ms = updated_at_ms;
            existing.closed_at_ms = Some(closed_at_ms);
            Ok(CommitmentMutationOutcomeV1 {
                commitment: existing,
                changed: true,
            })
        }
        .await;
        finish_transaction(&mut connection, "commit_close_commitment", outcome).await
    }

    /// Open commitments owned by an agent whose due time has arrived and that
    /// have not yet been woken for their current `due_at_ms`, paginated past
    /// `after` `(due_at_ms, created_at_ms, commitment_id)`, together with the
    /// earliest upcoming unwoken `due_at_ms` after `now_ms`.
    pub async fn due_commitments(
        &self,
        now_ms: i64,
        after: Option<(i64, i64, &str)>,
        limit: usize,
    ) -> Result<(Vec<CommitmentRecordV1>, Option<i64>), DomainStoreErrorV1> {
        let bound_limit = limit.max(1) as i64;
        let rows: Vec<CommitmentRow> = match after {
            Some((due_at_ms, created_at_ms, commitment_id)) => sqlx::query_as(SELECT_DUE_AFTER)
                .bind(now_ms)
                .bind(due_at_ms)
                .bind(created_at_ms)
                .bind(commitment_id)
                .bind(bound_limit)
                .fetch_all(&self.pool)
                .await
                .map_err(|error| map_sqlx("due_commitments_after", error))?,
            None => sqlx::query_as(SELECT_DUE)
                .bind(now_ms)
                .bind(bound_limit)
                .fetch_all(&self.pool)
                .await
                .map_err(|error| map_sqlx("due_commitments", error))?,
        };
        let due = rows
            .into_iter()
            .map(decode)
            .collect::<Result<Vec<_>, _>>()?;

        let next_due_ms: Option<i64> = sqlx::query_scalar(
            "SELECT MIN(due_at_ms) FROM commitments
             WHERE status = 'open'
               AND owner_agent_id IS NOT NULL
               AND (woken_for_due_at_ms IS NULL OR woken_for_due_at_ms <> due_at_ms)
               AND due_at_ms > ?1",
        )
        .bind(now_ms)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("next_due_commitment", error))?;
        Ok((due, next_due_ms))
    }

    /// Records that the due wake for `for_due_at_ms` settled. Matches on
    /// `due_at_ms` so a concurrent move to a new due time is never overwritten.
    pub async fn mark_commitment_woken(
        &self,
        commitment_id: &str,
        for_due_at_ms: i64,
        woken_at_ms: i64,
        outcome: CommitmentWakeOutcomeV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let updated = sqlx::query(
            "UPDATE commitments
             SET woken_for_due_at_ms = ?2,
                 woken_at_ms = ?3,
                 wake_outcome = ?4
             WHERE commitment_id = ?1
               AND status = 'open'
               AND due_at_ms = ?2",
        )
        .bind(commitment_id)
        .bind(for_due_at_ms)
        .bind(woken_at_ms.max(0))
        .bind(outcome.as_str())
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("mark_commitment_woken", error))?;
        Ok(updated.rows_affected() > 0)
    }

    /// Open commitments owned by `owner_agent_id`, ordered by due time, up to
    /// `limit`, together with the total open count for that agent.
    pub async fn open_commitments_for_agent(
        &self,
        owner_agent_id: &AgentIdV1,
        limit: usize,
    ) -> Result<(Vec<CommitmentRecordV1>, usize), DomainStoreErrorV1> {
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM commitments
             WHERE status = 'open' AND owner_agent_id = ?1",
        )
        .bind(owner_agent_id.as_str())
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("count_open_commitments_for_agent", error))?;
        if total <= 0 {
            return Ok((Vec::new(), 0));
        }
        let rows: Vec<CommitmentRow> = sqlx::query_as(SELECT_OPEN_FOR_AGENT)
            .bind(owner_agent_id.as_str())
            .bind(limit.max(1) as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("open_commitments_for_agent", error))?;
        let items = rows
            .into_iter()
            .map(decode)
            .collect::<Result<Vec<_>, _>>()?;
        let total = usize::try_from(total).unwrap_or(items.len());
        Ok((items, total))
    }

    /// Returns open commitments for `owner_agent_id` when at least one open
    /// commitment existed before `stop_end_ms` and has not yet been reminded
    /// for a compaction at or after `stop_end_ms`.
    pub async fn commitments_needing_compaction_reminder(
        &self,
        owner_agent_id: &AgentIdV1,
        stop_end_ms: i64,
        limit: usize,
    ) -> Result<(Vec<CommitmentRecordV1>, usize), DomainStoreErrorV1> {
        let needs: i64 = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM commitments
                 WHERE status = 'open'
                   AND owner_agent_id = ?1
                   AND created_at_ms <= ?2
                   AND (last_compaction_stop_ms IS NULL OR last_compaction_stop_ms < ?2)
             )",
        )
        .bind(owner_agent_id.as_str())
        .bind(stop_end_ms)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("commitments_needing_compaction_reminder", error))?;
        if needs == 0 {
            return Ok((Vec::new(), 0));
        }
        self.open_commitments_for_agent(owner_agent_id, limit).await
    }

    pub async fn mark_commitments_compaction_reminded(
        &self,
        owner_agent_id: &AgentIdV1,
        stop_end_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query(
            "UPDATE commitments
             SET last_compaction_stop_ms = MAX(COALESCE(last_compaction_stop_ms, 0), ?2)
             WHERE status = 'open'
               AND owner_agent_id = ?1
               AND created_at_ms <= ?2",
        )
        .bind(owner_agent_id.as_str())
        .bind(stop_end_ms.max(0))
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("mark_commitments_compaction_reminded", error))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentIdV1, CURRENT_STORE_SCHEMA_VERSION, CommitmentListFilterV1, CommitmentPartyKindV1,
        CommitmentStatusV1, CommitmentWakeOutcomeV1, DomainStore, DomainStoreErrorV1,
        NewCommitmentV1,
    };

    use crate::SqliteDomainStore;

    fn sample(id: &str, due_at_ms: i64) -> NewCommitmentV1 {
        NewCommitmentV1 {
            commitment_id: id.into(),
            owner: "scout".into(),
            owner_agent_id: Some(AgentIdV1::new("agent-scout").unwrap()),
            counterpart: "lead".into(),
            counterpart_kind: CommitmentPartyKindV1::Agent,
            counterpart_agent_id: Some(AgentIdV1::new("agent-lead").unwrap()),
            text: "Report test run".into(),
            due_at_ms,
            idempotency_key: None,
        }
    }

    #[tokio::test]
    async fn commitment_lifecycle_wakes_and_compaction_reminders_work() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(&dir.path().join("domain.sqlite"))
            .await
            .unwrap();
        assert_eq!(
            store.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );

        let mut first = sample("owe-0000000001", 2_000);
        first.idempotency_key = Some("idem-1".into());
        let added = store.add_commitment(&first, 1_000).await.unwrap();
        assert!(added.created);
        assert_eq!(added.commitment.status, CommitmentStatusV1::Open);

        // Idempotent replay returns the same commitment without duplicating.
        let replay = store.add_commitment(&first, 1_500).await.unwrap();
        assert!(!replay.created);
        assert_eq!(replay.commitment, added.commitment);

        // Conflicting payload with the same idempotency key is rejected.
        let mut conflicting = first.clone();
        conflicting.text = "Different promise".into();
        assert!(matches!(
            store.add_commitment(&conflicting, 1_600).await,
            Err(DomainStoreErrorV1::IdempotencyConflict { .. })
        ));

        let second = sample("owe-0000000002", 1_500);
        store.add_commitment(&second, 1_100).await.unwrap();

        // List orders by due_at_ms ascending and matches both owner and counterpart.
        let (for_lead, complete) = store
            .list_commitments(&CommitmentListFilterV1 {
                status: Some(CommitmentStatusV1::Open),
                involving_agent_id: Some(AgentIdV1::new("agent-lead").unwrap()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(complete);
        assert_eq!(
            for_lead
                .iter()
                .map(|c| c.commitment_id.as_str())
                .collect::<Vec<_>>(),
            vec!["owe-0000000002", "owe-0000000001"]
        );

        // Due query returns only items with due_at_ms <= now and names the next upcoming due time.
        let (due, next_ms) = store.due_commitments(1_600, None, 10).await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].commitment_id, "owe-0000000002");
        assert_eq!(next_ms, Some(2_000));

        // Concurrent move invalidates stale due_at_ms wake settlement.
        assert!(
            !store
                .mark_commitment_woken(
                    "owe-0000000002",
                    1_499,
                    1_600,
                    CommitmentWakeOutcomeV1::Sent
                )
                .await
                .unwrap()
        );
        assert!(
            store
                .mark_commitment_woken(
                    "owe-0000000002",
                    1_500,
                    1_600,
                    CommitmentWakeOutcomeV1::Sent
                )
                .await
                .unwrap()
        );
        let (due_again, next_ms) = store.due_commitments(1_600, None, 10).await.unwrap();
        assert!(due_again.is_empty());
        assert_eq!(next_ms, Some(2_000));

        // Moving to a new due time re-arms the wake.
        let moved = store
            .move_commitment("owe-0000000002", 3_000, Some("Waiting on CI"), 1_700)
            .await
            .unwrap();
        assert!(moved.changed);
        assert_eq!(moved.commitment.due_at_ms, 3_000);
        assert_eq!(moved.commitment.woken_for_due_at_ms, None);
        assert_eq!(moved.commitment.note.as_deref(), Some("Waiting on CI"));

        // Compaction reminder triggers once for stops after created_at_ms.
        let scout = AgentIdV1::new("agent-scout").unwrap();
        let (early, _) = store
            .commitments_needing_compaction_reminder(&scout, 900, 8)
            .await
            .unwrap();
        assert!(early.is_empty());
        let (after, total) = store
            .commitments_needing_compaction_reminder(&scout, 1_800, 8)
            .await
            .unwrap();
        assert_eq!(total, 2);
        assert_eq!(after.len(), 2);
        store
            .mark_commitments_compaction_reminded(&scout, 1_800)
            .await
            .unwrap();
        let (repeated, _) = store
            .commitments_needing_compaction_reminder(&scout, 1_800, 8)
            .await
            .unwrap();
        assert!(repeated.is_empty());

        // Done closes cleanly and prevents later move or cancel.
        let done = store
            .close_commitment(
                "owe-0000000001",
                CommitmentStatusV1::Done,
                Some("Sent report"),
                1_900,
            )
            .await
            .unwrap();
        assert!(done.changed);
        assert_eq!(done.commitment.status, CommitmentStatusV1::Done);
        assert_eq!(done.commitment.closed_at_ms, Some(1_900));
        assert!(
            !store
                .close_commitment("owe-0000000001", CommitmentStatusV1::Done, None, 1_950)
                .await
                .unwrap()
                .changed
        );
        assert!(matches!(
            store
                .move_commitment("owe-0000000001", 4_000, None, 1_950)
                .await,
            Err(DomainStoreErrorV1::IdentityConflict { .. })
        ));
        assert!(matches!(
            store
                .close_commitment("owe-0000000001", CommitmentStatusV1::Cancelled, None, 1_950)
                .await,
            Err(DomainStoreErrorV1::IdentityConflict { .. })
        ));
    }

    #[tokio::test]
    async fn name_reuse_pagination_clock_skew_and_renamed_idempotency_hold() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(&dir.path().join("domain.sqlite"))
            .await
            .unwrap();

        // Older agent "agent-old" and newer agent "agent-new" both had display name "scout".
        let mut old_agent_row = sample("owe-old0000001", 2_000);
        old_agent_row.owner = "scout".into();
        old_agent_row.owner_agent_id = Some(AgentIdV1::new("agent-old").unwrap());
        store.add_commitment(&old_agent_row, 1_000).await.unwrap();

        let mut new_agent_row = sample("owe-new0000001", 3_000);
        new_agent_row.owner = "scout".into();
        new_agent_row.owner_agent_id = Some(AgentIdV1::new("agent-new").unwrap());
        new_agent_row.idempotency_key = Some("idem-rename".into());
        let created = store.add_commitment(&new_agent_row, 1_100).await.unwrap();

        // Idempotent replay succeeds even if display name changed after agent rename.
        let mut renamed_replay = new_agent_row.clone();
        renamed_replay.owner = "scout-renamed".into();
        renamed_replay.counterpart = "lead-renamed".into();
        let replayed = store.add_commitment(&renamed_replay, 1_200).await.unwrap();
        assert!(!replayed.created);
        assert_eq!(
            replayed.commitment.commitment_id,
            created.commitment.commitment_id
        );

        // Filtering for agent-new ("scout") never leaks agent-old's row.
        let (filtered, _) = store
            .list_commitments(&CommitmentListFilterV1 {
                status: Some(CommitmentStatusV1::Open),
                owner: Some("scout".into()),
                owner_agent_id: Some(AgentIdV1::new("agent-new").unwrap()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            filtered
                .iter()
                .map(|c| c.commitment_id.as_str())
                .collect::<Vec<_>>(),
            vec!["owe-new0000001"]
        );

        // Keyset pagination advances cleanly past the first due row.
        let (page1, _) = store.due_commitments(5_000, None, 1).await.unwrap();
        assert_eq!(page1.len(), 1);
        assert_eq!(page1[0].commitment_id, "owe-old0000001");
        let cursor = (
            page1[0].due_at_ms,
            page1[0].created_at_ms,
            page1[0].commitment_id.as_str(),
        );
        let (page2, _) = store.due_commitments(5_000, Some(cursor), 1).await.unwrap();
        assert_eq!(page2.len(), 1);
        assert_eq!(page2[0].commitment_id, "owe-new0000001");

        // Clock skew (now_ms < created_at_ms) never violates CHECK constraints on move or close.
        let moved = store
            .move_commitment("owe-new0000001", 4_000, Some("Skew move"), 500)
            .await
            .unwrap();
        assert_eq!(moved.commitment.updated_at_ms, 1_100);
        let closed = store
            .close_commitment("owe-new0000001", CommitmentStatusV1::Done, None, 500)
            .await
            .unwrap();
        assert_eq!(closed.commitment.closed_at_ms, Some(1_100));
        assert_eq!(closed.commitment.updated_at_ms, 1_100);
    }

    #[tokio::test]
    async fn per_agent_open_commitment_limit_refuses_new_writes_until_one_closes() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(&dir.path().join("domain.sqlite"))
            .await
            .unwrap();

        for i in 0..dure_app::MAX_OPEN_COMMITMENTS_PER_AGENT_V1 {
            let mut row = sample(&format!("owe-cap{i:07x}"), 10_000 + i as i64);
            if i == 0 {
                row.idempotency_key = Some("cap-key-0".into());
            }
            store.add_commitment(&row, 1_000).await.unwrap();
        }

        // At capacity: idempotent replay of an existing commitment still succeeds.
        let mut replay = sample("owe-capreplay1", 10_000);
        replay.idempotency_key = Some("cap-key-0".into());
        let replayed = store.add_commitment(&replay, 1_100).await.unwrap();
        assert!(!replayed.created);
        assert_eq!(replayed.commitment.commitment_id, "owe-cap0000000");

        // A new open commitment for the same agent is refused.
        let overflow = sample("owe-overflow01", 99_999);
        let err = store.add_commitment(&overflow, 1_200).await.unwrap_err();
        assert!(
            matches!(
                err,
                DomainStoreErrorV1::Unavailable {
                    entity: "commitment_open_limit",
                    ..
                }
            ),
            "{err:?}"
        );

        // Closing one commitment frees a slot for the next open commitment.
        store
            .close_commitment("owe-cap0000000", CommitmentStatusV1::Done, None, 1_300)
            .await
            .unwrap();
        let admitted = store.add_commitment(&overflow, 1_400).await.unwrap();
        assert!(admitted.created);
        assert_eq!(admitted.commitment.commitment_id, "owe-overflow01");
    }
}
