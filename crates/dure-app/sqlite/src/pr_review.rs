//! One question per opening and head. The inbox may still owe the author
//! an earlier answer when the reader changes it.
use crate::{
    SqliteDomainStore,
    error::{corrupt_identifier, map_sqlx, serialization},
    schema::{begin_immediate, finish_transaction},
};
use dure_app::{AgentIdV1, DomainStoreErrorV1 as Error, PullRequestEventV1};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};
use std::collections::BTreeMap;

pub(crate) const CREATE_READERS: &str = r#"
CREATE TABLE IF NOT EXISTS project_readers (
    project_id TEXT PRIMARY KEY NOT NULL,
    reader TEXT NOT NULL,
    name TEXT NOT NULL,
    backend TEXT
)
"#;

pub(crate) const CREATE_QUESTIONS: &str = r#"
CREATE TABLE IF NOT EXISTS pull_request_questions (
    slot INTEGER PRIMARY KEY,
    opening TEXT NOT NULL REFERENCES pull_request_events(event_id) ON DELETE CASCADE,
    head TEXT NOT NULL,
    request_id INTEGER UNIQUE,
    revision INTEGER,
    reader TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('waiting','yes','not-yet')),
    review_json TEXT NOT NULL CHECK (json_valid(review_json)),
    UNIQUE (opening, head)
)
"#;

pub(crate) const CREATE_MESSAGES: &str = r#"
CREATE TABLE IF NOT EXISTS pull_request_review_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    slot INTEGER NOT NULL REFERENCES pull_request_questions(slot) ON DELETE CASCADE,
    state TEXT NOT NULL,
    speaker TEXT NOT NULL,
    reason TEXT,
    delivery TEXT NOT NULL DEFAULT 'waiting',
    attempts INTEGER NOT NULL DEFAULT 0,
    due_ms INTEGER NOT NULL DEFAULT 0
)
"#;

pub(crate) const ADD_ANSWERED_BY: &str =
    "ALTER TABLE pull_request_review_messages ADD COLUMN answered_by TEXT";

pub(crate) const PENDING: &str = r#"
CREATE INDEX IF NOT EXISTS pull_request_questions_pending ON pull_request_review_messages(due_ms, id) WHERE delivery IN ('waiting','retry')
"#;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Details {
    pub author: AgentIdV1,
    pub number: u64,
    pub url: String,
    pub base: String,
    pub asked: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
    /// How many paths `files` leaves out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more_files: Option<usize>,
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub reason: Option<String>,
    pub answered: Option<i64>,
    pub previous: Option<String>,
    /// Whether the yes on `previous` was the person's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub previous_by_person: bool,
    pub proof: Option<serde_json::Value>,
}

#[derive(Clone, Debug)]
pub struct Review {
    pub id: i64,
    pub revision: i64,
    pub opening: String,
    pub head: String,
    pub reader: AgentIdV1,
    pub state: String,
    pub details: Details,
    pub delivery: String,
    /// From the message being read, which need not be the latest decision.
    pub by_person: bool,
}

pub struct Message {
    pub id: i64,
    pub question: Review,
}

impl Review {
    pub fn ask(
        event: &PullRequestEventV1,
        reader: AgentIdV1,
        head: String,
        base: String,
        asked: i64,
    ) -> Self {
        Self {
            id: 0,
            revision: 0,
            opening: event.event_id.clone(),
            reader,
            head,
            state: "waiting".into(),
            delivery: "waiting".into(),
            by_person: false,
            details: Details {
                author: event.subject.agent_id.clone(),
                number: event.pull_request.number,
                url: event.pull_request.url.clone(),
                base,
                asked,
                files: None,
                more_files: None,
                backend: None,
                project: None,
                reason: None,
                answered: None,
                previous: None,
                previous_by_person: false,
                proof: None,
            },
        }
    }

    fn read(row: &SqliteRow) -> Result<Self, Error> {
        Ok(Self {
            id: row.get::<Option<i64>, _>("request_id").unwrap_or_default(),
            revision: row.get::<Option<i64>, _>("revision").unwrap_or_default(),
            opening: row.get("opening"),
            head: row.get("head"),
            reader: AgentIdV1::new(row.get::<String, _>("reader"))
                .map_err(|e| corrupt_identifier("reader", e))?,
            state: row.get("state"),
            delivery: row.get("delivery"),
            by_person: row.get::<Option<&str>, _>("answered_by") == Some("person"),
            details: serde_json::from_str(row.get("review_json"))
                .map_err(|e| serialization("pull_request_questions", e))?,
        })
    }
}

const WRITE: &str = "pull_request_questions";
fn failed(e: sqlx::Error) -> Error {
    map_sqlx(WRITE, e)
}

async fn current(
    db: &mut SqliteConnection,
    opening: &str,
    head: &str,
) -> Result<Option<Review>, Error> {
    sqlx::query("SELECT q.*, m.answered_by, m.delivery FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision
        WHERE q.opening=? AND q.head=?")
        .bind(opening).bind(head).fetch_optional(db).await.map_err(failed)?.as_ref().map(Review::read).transpose()
}

async fn version(db: &mut SqliteConnection, opening: &str) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT coalesce(max(revision),0) FROM pull_request_questions WHERE opening=?",
    )
    .bind(opening)
    .fetch_one(db)
    .await
    .map_err(failed)
}

pub struct ProjectReader {
    pub id: AgentIdV1,
    pub name: String,
    pub backend: Option<String>,
}

impl SqliteDomainStore {
    pub async fn observes_reviews(&self) -> Result<bool, Error> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM project_readers) OR EXISTS(
            SELECT 1 FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision
            WHERE q.state='waiting' AND (m.delivery<>'cancelled' OR m.reason='reader_ended'))")
            .fetch_one(&self.pool).await.map_err(failed)
    }

    pub async fn set_project_reader(
        &self,
        project: &str,
        reader: Option<&ProjectReader>,
    ) -> Result<(), Error> {
        if let Some(reader) = reader {
            sqlx::query("INSERT INTO project_readers(project_id,reader,name,backend) VALUES(?,?,?,?)
                ON CONFLICT(project_id) DO UPDATE SET reader=excluded.reader,name=excluded.name,backend=excluded.backend")
                .bind(project).bind(reader.id.as_str()).bind(&reader.name).bind(&reader.backend)
                .execute(&self.pool).await.map_err(failed)?;
        } else {
            sqlx::query("DELETE FROM project_readers WHERE project_id=?")
                .bind(project)
                .execute(&self.pool)
                .await
                .map_err(failed)?;
        }
        Ok(())
    }

    pub async fn project_reader(&self, project: &str) -> Result<Option<ProjectReader>, Error> {
        sqlx::query("SELECT reader,name,backend FROM project_readers WHERE project_id=?")
            .bind(project)
            .fetch_optional(&self.pool)
            .await
            .map_err(failed)?
            .map(|row| {
                Ok(ProjectReader {
                    id: AgentIdV1::new(row.get::<String, _>("reader"))
                        .map_err(|e| corrupt_identifier("reader", e))?,
                    name: row.get("name"),
                    backend: row.get("backend"),
                })
            })
            .transpose()
    }

    /// The same automatic questions that hold a place in pending_reviews.
    /// Only a delivered question is in the reader's hands. Older deliveries
    /// lack a final timestamp, so use the time the question was saved.
    pub async fn reader_queue(&self, reader: &AgentIdV1) -> Result<Option<(i64, i64, i64)>, Error> {
        sqlx::query_as(
            "SELECT number, since_ms, waiting FROM (
                SELECT json_extract(q.review_json,'$.number') AS number,
                    coalesce(nullif(m.due_ms,0), json_extract(q.review_json,'$.asked')) AS since_ms,
                    count(*) OVER () - 1 AS waiting, m.delivery
                FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision
                WHERE q.reader=? AND q.state='waiting' AND json_extract(q.review_json,'$.project') IS NOT NULL
                AND m.delivery NOT IN ('cancelled','uncertain') ORDER BY m.id LIMIT 1
            ) WHERE delivery='told'"
        ).bind(reader.as_str()).fetch_optional(&self.pool).await.map_err(failed)
    }

    /// A failed delivery to an ended reader leaves the question open for
    /// the person. Closing the PR or retiring its head cancels it outright.
    pub async fn waiting_reviews(&self, before: i64) -> Result<Vec<Review>, Error> {
        let rows = sqlx::query(
            "SELECT q.*, m.delivery, m.answered_by
             FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision
             WHERE q.state='waiting' AND json_extract(q.review_json,'$.asked') < ?
               AND (m.delivery<>'cancelled' OR m.reason='reader_ended')
             ORDER BY json_extract(q.review_json,'$.asked'), q.request_id",
        )
        .bind(before)
        .fetch_all(&self.pool)
        .await
        .map_err(failed)?;
        rows.iter().map(Review::read).collect()
    }

    /// A reader that left the last commit unanswered has been silent since
    /// that question, not since the push that replaced it.
    pub async fn unanswered_since(
        &self,
        opening: &str,
        reader: &AgentIdV1,
    ) -> Result<Option<i64>, Error> {
        let newest: Option<Option<i64>> = sqlx::query_scalar(
            "SELECT CASE WHEN state='waiting' THEN json_extract(review_json,'$.asked') END
             FROM pull_request_questions WHERE opening=? AND reader=? AND revision IS NOT NULL
             ORDER BY revision DESC LIMIT 1",
        )
        .bind(opening)
        .bind(reader.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(failed)?;
        Ok(newest.flatten())
    }

    /// The latest answer or outstanding question per URL, across all listed Runs.
    /// An explanation has no revision. Cancelling delivery of a question retires
    /// it, while an answer stands even before the author has heard it.
    pub async fn listed_reviews(
        &self,
        openings: &[&str],
    ) -> Result<BTreeMap<String, (Review, String)>, Error> {
        if openings.is_empty() {
            return Ok(BTreeMap::new());
        }
        let rows = sqlx::query(
            "WITH ranked AS (
                SELECT q.*, m.answered_by, m.delivery, row_number() OVER (
                    PARTITION BY json_extract(q.review_json,'$.url') ORDER BY q.revision DESC
                ) AS position
                FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision
                WHERE q.opening IN (SELECT value FROM json_each(?))
                AND (q.state<>'waiting' OR m.delivery<>'cancelled')
            )
            SELECT q.*, coalesce(a.given_name,p.name,r.planned_agent_name,q.reader) AS reader_name
            FROM ranked q
            LEFT JOIN agents a ON a.agent_id=q.reader
            LEFT JOIN project_readers p ON p.project_id=json_extract(q.review_json,'$.project') AND p.reader=q.reader
            LEFT JOIN agent_spawn_receipts r ON r.planned_agent_id=q.reader
            WHERE q.position=1",
        )
        .bind(serde_json::to_string(openings).map_err(|e| serialization(WRITE, e))?)
        .fetch_all(&self.pool)
        .await
        .map_err(failed)?;
        rows.iter()
            .map(|row| {
                let review = Review::read(row)?;
                Ok((review.details.url.clone(), (review, row.get("reader_name"))))
            })
            .collect()
    }

    /// Use the saved opening even when a later Run has taken over its branch.
    pub async fn review_opening(&self, opening: &str) -> Result<Option<PullRequestEventV1>, Error> {
        sqlx::query_scalar::<_, String>(
            "SELECT event_json FROM pull_request_events WHERE event_id=? AND kind IN ('pr.opened','claim.pr') AND json_extract(event_json,'$.kind')='pr.opened'",
        )
        .bind(opening)
        .fetch_optional(&self.pool)
        .await
        .map_err(failed)?
        .map(|s| serde_json::from_str(&s).map_err(|e| serialization(WRITE, e)))
        .transpose()
    }

    /// A new head frees the reader even if the new head isn't ready, or
    /// changes only unowned files and will never need a question.
    /// A stale answer retires only the revision it checked, even when
    /// the base changed but the head stayed the same.
    pub async fn retire_review(
        &self,
        opening: &str,
        head: &str,
        revision: Option<i64>,
    ) -> Result<(), Error> {
        sqlx::query("UPDATE pull_request_review_messages SET delivery='cancelled',reason=CASE WHEN state<>'waiting' THEN reason END
            WHERE state IN ('waiting','notice','blocked') AND slot IN (SELECT slot FROM pull_request_questions WHERE opening=?
            AND state='waiting' AND ((?3 IS NULL AND head<>?2) OR revision=?3))
            AND (delivery<>'cancelled' OR reason='reader_ended')")
            .bind(opening).bind(head).bind(revision).execute(&self.pool).await.map_err(failed)?;
        Ok(())
    }

    /// Reserve only the opening/head slot for the author's explanation, or
    /// take it over from the lost question whose revision is given. Without a
    /// request ID or revision there is nothing to answer. A subsequent manual
    /// request can still use the slot.
    pub async fn explain_review(
        &self,
        q: &Review,
        reason: &str,
        lost: Option<i64>,
    ) -> Result<(), Error> {
        let mut db = self.pool.acquire().await.map_err(failed)?;
        begin_immediate(&mut db, WRITE).await?;
        let result=async {
            let slot:Option<i64>=sqlx::query_scalar("INSERT INTO pull_request_questions(opening,head,reader,state,review_json)
                SELECT ?,?,?,'waiting',? WHERE EXISTS(SELECT 1 FROM project_readers WHERE project_id=? AND reader=?)
                ON CONFLICT(opening,head) DO UPDATE SET reader=excluded.reader,review_json=excluded.review_json,request_id=NULL,revision=NULL
                WHERE revision=? AND state='waiting' RETURNING slot")
                .bind(&q.opening).bind(&q.head).bind(q.reader.as_str())
                .bind(serde_json::to_string(&q.details).map_err(|e|serialization(WRITE,e))?)
                .bind(&q.details.project).bind(q.reader.as_str()).bind(lost)
                .fetch_optional(&mut *db).await.map_err(failed)?;
            if let Some(slot)=slot {
                sqlx::query("UPDATE pull_request_review_messages SET delivery='cancelled' WHERE slot=? AND state IN ('waiting','notice','blocked') AND delivery IN ('waiting','retry','uncertain')")
                    .bind(slot).execute(&mut *db).await.map_err(failed)?;
                sqlx::query("INSERT INTO pull_request_review_messages(slot,state,speaker,reason) VALUES (?,'blocked',?,?)")
                    .bind(slot).bind(q.reader.as_str()).bind(reason).execute(&mut *db).await.map_err(failed)?;
            }
            Ok(())
        }.await;
        finish_transaction(&mut db, WRITE, result).await
    }

    pub async fn review_agent_present(&self, agent: &AgentIdV1) -> Result<bool, Error> {
        sqlx::query_scalar(crate::agent_runtime_removal::PRESENT_AGENT)
            .bind(agent.as_str())
            .fetch_one(&self.pool)
            .await
            .map_err(failed)
    }

    /// An agent placed this start, though Dure may not know which one.
    pub async fn review_agent_started_by_agent(&self, agent: &AgentIdV1) -> Result<bool, Error> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_spawn_events WHERE agent_id=? AND sequence=1 AND started_by_agent=1)")
            .bind(agent.as_str())
            .fetch_one(&self.pool)
            .await
            .map_err(failed)
    }

    pub async fn review(&self, id: i64) -> Result<Option<Review>, Error> {
        sqlx::query("SELECT q.*,m.answered_by,m.delivery FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision WHERE q.request_id=?")
            .bind(id).fetch_optional(&self.pool).await.map_err(failed)?.as_ref().map(Review::read).transpose()
    }

    pub async fn review_version(&self, opening: &str) -> Result<i64, Error> {
        let mut db = self.pool.acquire().await.map_err(failed)?;
        version(&mut db, opening).await
    }

    pub async fn review_at(&self, opening: &str, head: &str) -> Result<Option<Review>, Error> {
        let mut db = self.pool.acquire().await.map_err(failed)?;
        current(&mut db, opening, head).await
    }

    /// The reader's newest answer against this base, if that is a yes. A
    /// later "not yet" on any commit ends every earlier yes.
    pub async fn latest_yes(
        &self,
        opening: &str,
        reader: &AgentIdV1,
        base: &str,
    ) -> Result<Option<Review>, Error> {
        let newest = sqlx::query("SELECT q.*,m.answered_by,m.delivery FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision
            WHERE q.opening=? AND q.reader=? AND q.state<>'waiting' AND json_extract(q.review_json,'$.base')=? ORDER BY q.revision DESC LIMIT 1")
            .bind(opening).bind(reader.as_str()).bind(base).fetch_optional(&self.pool).await.map_err(failed)?.as_ref().map(Review::read).transpose()?;
        Ok(newest.filter(|q| q.state == "yes"))
    }

    // No transaction spans a forge request, Git or an inbox call. Compare the
    // opening's version seen before the request, including changes on other heads.
    // Only the sender can tell whether an uncertain message is still being
    // typed. A retry names the exact message it wants to replace.
    pub async fn save_review(
        &self,
        q: &Review,
        expected: i64,
        reissue: Option<i64>,
    ) -> Result<Option<Review>, Error> {
        let mut db = self.pool.acquire().await.map_err(failed)?;
        begin_immediate(&mut db, WRITE).await?;
        let result = save(&mut db, q, expected, reissue).await;
        finish_transaction(&mut db, WRITE, result).await
    }

    // Answers to the author stay in order. A question goes to the reader
    // and never waits for an answer to reach the author. Earlier questions
    // were cancelled by the write that replaced them.
    pub async fn pending_reviews(&self, now: i64) -> Result<Vec<Message>, Error> {
        let rows = sqlx::query(
            "SELECT q.*,CASE WHEN m.state='notice' THEN asked.delivery ELSE m.delivery END AS delivery,
                m.id AS message_id,m.state AS decision,m.reason,m.speaker,m.answered_by
            FROM pull_request_review_messages m JOIN pull_request_questions q ON q.slot=m.slot
            LEFT JOIN pull_request_review_messages asked ON asked.id=q.revision
            WHERE m.delivery IN ('waiting','retry') AND m.due_ms<=?
            AND (m.state<>'waiting' OR json_extract(q.review_json,'$.project') IS NULL OR NOT EXISTS (
                SELECT 1 FROM pull_request_questions older JOIN pull_request_review_messages prior ON prior.id=older.revision
                WHERE older.reader=q.reader AND older.state='waiting' AND older.revision<m.id
                AND json_extract(older.review_json,'$.project') IS NOT NULL AND prior.delivery NOT IN ('cancelled','uncertain')))
            AND (m.state<>'notice' OR asked.delivery IN ('told','uncertain'))
            AND (m.state='waiting' OR NOT EXISTS (
                SELECT 1 FROM pull_request_review_messages earlier
                WHERE earlier.slot=m.slot AND earlier.id<m.id AND earlier.state<>'waiting'
                AND earlier.delivery IN ('waiting','retry')))
            ORDER BY m.id LIMIT 128",
        )
        .bind(now)
        .fetch_all(&self.pool)
        .await
        .map_err(failed)?;
        rows.iter()
            .map(|row| {
                let mut question = Review::read(row)?;
                question.reader = AgentIdV1::new(row.get::<String, _>("speaker"))
                    .map_err(|e| corrupt_identifier("speaker", e))?;
                question.state = row.get("decision");
                question.details.reason = row.get("reason");
                Ok(Message {
                    id: row.get("message_id"),
                    question,
                })
            })
            .collect()
    }

    pub async fn message_delivery(&self, id: i64) -> Result<Option<String>, Error> {
        sqlx::query_scalar("SELECT delivery FROM pull_request_review_messages WHERE id=?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(failed)
    }

    pub async fn review_delivery(&self, id: i64, status: &str, now: i64) -> Result<bool, Error> {
        let result=sqlx::query("UPDATE pull_request_review_messages SET delivery=CASE WHEN ?1='reader_ended' THEN 'cancelled' ELSE ?1 END,
            reason=CASE WHEN ?1='reader_ended' THEN ?1 ELSE reason END,
            due_ms=CASE ?1 WHEN 'told' THEN ?2
                           WHEN 'waiting' THEN ?2+15000
                           WHEN 'retry' THEN ?2+min(1800000,15000 << min(attempts,7)) ELSE 0 END,
            attempts=attempts+(?1='retry')
            WHERE id=?3 AND (delivery IN ('waiting','retry') OR (delivery='uncertain' AND ?1 IN ('told','waiting')))")
            .bind(status).bind(now).bind(id).execute(&self.pool).await.map_err(failed)?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn sweep_reviews(&self, now: i64) -> Result<(), Error> {
        sqlx::query("DELETE FROM pull_request_questions AS q WHERE (
            SELECT CASE WHEN kind IN ('pr.closed','pr.merged') THEN occurred_at_ms END
            FROM pull_request_events WHERE json_extract(event_json,'$.pullRequest.url')=json_extract(q.review_json,'$.url')
            AND kind<>'pr.checks' ORDER BY occurred_at_ms DESC,sequence DESC LIMIT 1) < ?")
            .bind(now-90*86400000_i64).execute(&self.pool).await.map_err(failed)?;
        Ok(())
    }
}

async fn save(
    db: &mut SqliteConnection,
    q: &Review,
    expected: i64,
    reissue: Option<i64>,
) -> Result<Option<Review>, Error> {
    let old = current(db, &q.opening, &q.head).await?;
    let asking = q.id == 0;
    if asking && let Some(project) = &q.details.project {
        let reader: Option<String> =
            sqlx::query_scalar("SELECT reader FROM project_readers WHERE project_id=?")
                .bind(project)
                .fetch_optional(&mut *db)
                .await
                .map_err(failed)?;
        // The caller saw that nobody can answer the automatic question here.
        let taken = old
            .as_ref()
            .is_some_and(|old| old.state != "waiting" || old.details.project.is_none());
        if taken || reader.as_deref() != Some(q.reader.as_str()) {
            return Ok(None);
        }
    }
    let mut request = None;
    if let Some(prev) = old.as_ref() {
        if !asking
            && (prev.id != q.id
                || prev.details.base != q.details.base
                || prev.reader != q.reader
                || (prev.by_person && !q.by_person)
                || (q.by_person && prev.revision != q.revision))
        {
            return Ok(None);
        }
        if prev.details.base == q.details.base {
            if asking && prev.reader != q.reader && prev.state != "waiting" {
                return Ok(None);
            }
            if prev.reader == q.reader {
                let retry = reissue == Some(prev.revision)
                    && (prev.delivery == "uncertain" || (asking && prev.delivery == "cancelled"));
                if (asking && prev.state != "waiting")
                    || (!retry
                        && (asking
                            || (prev.by_person == q.by_person
                                && prev.state == q.state
                                && prev.details.reason == q.details.reason)))
                {
                    return Ok(old);
                }
                request = Some(prev.id);
            }
        }
        if !asking && prev.revision != q.revision {
            return Ok(None);
        }
    } else if !asking {
        return Ok(None);
    }
    if version(db, &q.opening).await? != expected {
        return Ok(None);
    }

    // Keep earlier decisions queued. Only questions become obsolete.
    sqlx::query(
        "UPDATE pull_request_review_messages SET delivery='cancelled',reason=CASE WHEN state<>'waiting' THEN reason END
        WHERE state IN ('waiting','notice','blocked')
        AND (delivery IN ('waiting','retry','uncertain') OR (state='waiting' AND (delivery='told' OR reason='reader_ended')))
        AND slot IN (SELECT slot FROM pull_request_questions WHERE opening=?)",
    )
    .bind(&q.opening)
    .execute(&mut *db)
    .await
    .map_err(failed)?;
    let slot:i64=sqlx::query_scalar(
        "INSERT INTO pull_request_questions (opening,head,reader,state,review_json)
         VALUES (?,?,?,?,?) ON CONFLICT(opening,head) DO UPDATE SET
         reader=excluded.reader,state=excluded.state,review_json=excluded.review_json RETURNING slot")
        .bind(&q.opening).bind(&q.head).bind(q.reader.as_str()).bind(&q.state)
        .bind(serde_json::to_string(&q.details).map_err(|e|serialization(WRITE,e))?)
        .fetch_one(&mut *db).await.map_err(failed)?;

    // A message has one immutable ID even when the same decision comes back
    // later. The first message also names the question until it is replaced.
    let id=sqlx::query("INSERT INTO pull_request_review_messages (slot,state,speaker,reason,delivery,answered_by) VALUES (?,?,?,?,?,?)")
        .bind(slot).bind(&q.state).bind(q.reader.as_str()).bind(&q.details.reason)
        .bind(if q.details.proof.is_some(){"told"}else{"waiting"})
        .bind(q.by_person.then_some("person"))
        .execute(&mut *db).await.map_err(failed)?.last_insert_rowid();
    sqlx::query("UPDATE pull_request_questions SET request_id=?, revision=? WHERE slot=?")
        .bind(request.unwrap_or(id))
        .bind(id)
        .bind(slot)
        .execute(&mut *db)
        .await
        .map_err(failed)?;
    if asking && q.state == "waiting" && q.details.project.is_some() {
        sqlx::query(
            "INSERT INTO pull_request_review_messages(slot,state,speaker) VALUES (?,'notice',?)",
        )
        .bind(slot)
        .bind(q.reader.as_str())
        .execute(&mut *db)
        .await
        .map_err(failed)?;
    }
    current(db, &q.opening, &q.head).await
}
