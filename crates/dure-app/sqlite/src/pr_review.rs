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
    pub backend: Option<String>,
    pub reason: Option<String>,
    pub answered: Option<i64>,
    pub previous: Option<String>,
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
            details: Details {
                author: event.subject.agent_id.clone(),
                number: event.pull_request.number,
                url: event.pull_request.url.clone(),
                base,
                asked,
                backend: None,
                reason: None,
                answered: None,
                previous: None,
                proof: None,
            },
        }
    }

    fn read(row: &SqliteRow) -> Result<Self, Error> {
        Ok(Self {
            id: row.get("request_id"),
            revision: row.get("revision"),
            opening: row.get("opening"),
            head: row.get("head"),
            reader: AgentIdV1::new(row.get::<String, _>("reader"))
                .map_err(|e| corrupt_identifier("reader", e))?,
            state: row.get("state"),
            delivery: row.get("delivery"),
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
    sqlx::query("SELECT q.*, m.delivery FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision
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

impl SqliteDomainStore {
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
        sqlx::query("SELECT q.*,m.delivery FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision WHERE q.request_id=?")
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
        let newest = sqlx::query("SELECT q.*,m.delivery FROM pull_request_questions q JOIN pull_request_review_messages m ON m.id=q.revision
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
            "SELECT q.*,m.delivery,m.id AS message_id,m.state AS decision,m.reason,m.speaker
            FROM pull_request_review_messages m JOIN pull_request_questions q ON q.slot=m.slot
            WHERE m.delivery IN ('waiting','retry') AND m.due_ms<=?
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
        let result=sqlx::query("UPDATE pull_request_review_messages SET delivery=?1,
            due_ms=CASE ?1 WHEN 'waiting' THEN ?2+15000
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
    let mut request = None;
    if let Some(prev) = old.as_ref() {
        if !asking
            && (prev.id != q.id || prev.details.base != q.details.base || prev.reader != q.reader)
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
                            || (prev.state == q.state && prev.details.reason == q.details.reason)))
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
        "UPDATE pull_request_review_messages SET delivery='cancelled'
        WHERE state='waiting' AND delivery IN ('waiting','retry','uncertain')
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
    let id=sqlx::query("INSERT INTO pull_request_review_messages (slot,state,speaker,reason,delivery) VALUES (?,?,?,?,?)")
        .bind(slot).bind(&q.state).bind(q.reader.as_str()).bind(&q.details.reason)
        .bind(if q.details.proof.is_some(){"told"}else{"waiting"})
        .execute(&mut *db).await.map_err(failed)?.last_insert_rowid();
    sqlx::query("UPDATE pull_request_questions SET request_id=?, revision=? WHERE slot=?")
        .bind(request.unwrap_or(id))
        .bind(id)
        .bind(slot)
        .execute(&mut *db)
        .await
        .map_err(failed)?;
    current(db, &q.opening, &q.head).await
}
