//! The question, its one decision and the receipt for the current message.
use crate::{
    SqliteDomainStore,
    error::{map_sqlx, serialization},
};
use dure_app::{AgentIdV1, DomainStoreErrorV1, PullRequestEventV1};
use serde::{Deserialize, Serialize};

pub(crate) const CREATE_QUESTIONS: &str = r#"
CREATE TABLE IF NOT EXISTS pull_request_questions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    opening TEXT NOT NULL REFERENCES pull_request_events(event_id) ON DELETE CASCADE,
    head TEXT NOT NULL,
    review_json TEXT NOT NULL CHECK (json_valid(review_json)),
    delivery TEXT NOT NULL DEFAULT 'waiting',
    UNIQUE (opening, head)
)
"#;
pub(crate) const PENDING: &str = "CREATE INDEX IF NOT EXISTS pull_request_questions_pending ON pull_request_questions(id) WHERE delivery IN ('waiting','retry')";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Review {
    #[serde(skip)]
    pub id: i64,
    pub opening: String,
    pub author: AgentIdV1,
    pub reader: AgentIdV1,
    pub number: u64,
    pub url: String,
    pub head: String,
    pub base: String,
    pub asked: i64,
    pub state: String,
    pub reason: Option<String>,
    pub answered: Option<i64>,
    pub previous: Option<String>,
    pub proof: Option<serde_json::Value>,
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
            opening: event.event_id.clone(),
            author: event.subject.agent_id.clone(),
            reader,
            number: event.pull_request.number,
            url: event.pull_request.url.clone(),
            head,
            base,
            asked,
            state: "waiting".into(),
            reason: None,
            answered: None,
            previous: None,
            proof: None,
        }
    }
    fn decode((id, body): (i64, String)) -> Result<Self, DomainStoreErrorV1> {
        let mut review: Self =
            serde_json::from_str(&body).map_err(|e| serialization("pull_request_questions", e))?;
        review.id = id;
        Ok(review)
    }
    fn encode(&self) -> Result<String, DomainStoreErrorV1> {
        serde_json::to_string(self).map_err(|e| serialization("pull_request_questions", e))
    }
}
fn failed(e: sqlx::Error) -> DomainStoreErrorV1 {
    map_sqlx("pull_request_questions", e)
}

impl SqliteDomainStore {
    pub async fn review_agent_present(
        &self,
        agent: &AgentIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(crate::agent_runtime_removal::PRESENT_AGENT)
            .bind(agent.as_str())
            .fetch_one(&self.pool)
            .await
            .map_err(failed)
    }

    pub async fn review(&self, id: i64) -> Result<Option<Review>, DomainStoreErrorV1> {
        sqlx::query_as("SELECT id,review_json FROM pull_request_questions WHERE id=?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(failed)?
            .map(Review::decode)
            .transpose()
    }

    pub async fn latest_review(&self, opening: &str) -> Result<Option<Review>, DomainStoreErrorV1> {
        sqlx::query_as(
            "SELECT id, review_json FROM pull_request_questions
             WHERE opening = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(opening)
        .fetch_optional(&self.pool)
        .await
        .map_err(failed)?
        .map(Review::decode)
        .transpose()
    }

    // A second caller gets the original question, even if it named a different reader.
    pub async fn ask_review(&self, q: &Review) -> Result<Review, DomainStoreErrorV1> {
        let row = sqlx::query_as(
            "INSERT INTO pull_request_questions (opening, head, review_json, delivery)
             VALUES (?, ?, ?, ?) ON CONFLICT(opening, head) DO UPDATE SET head = excluded.head
             RETURNING id, review_json",
        )
        .bind(&q.opening)
        .bind(&q.head)
        .bind(q.encode()?)
        .bind(if q.proof.is_some() { "told" } else { "waiting" })
        .fetch_one(&self.pool)
        .await
        .map_err(failed)?;
        Review::decode(row)
    }

    // The decision and its pending message commit together. A retry cannot reset its receipt.
    pub async fn answer_review(&self, q: &Review) -> Result<Review, DomainStoreErrorV1> {
        let row = sqlx::query_as(
            "UPDATE pull_request_questions SET review_json = ?, delivery = 'waiting'
             WHERE id = ? AND head = ? AND json_extract(review_json, '$.state') = 'waiting'
             RETURNING id, review_json",
        )
        .bind(q.encode()?)
        .bind(q.id)
        .bind(&q.head)
        .fetch_optional(&self.pool)
        .await
        .map_err(failed)?;
        if let Some(row) = row {
            return Review::decode(row);
        }
        self.review(q.id)
            .await?
            .ok_or_else(|| failed(sqlx::Error::RowNotFound))
    }

    pub async fn pending_reviews(&self) -> Result<Vec<Review>, DomainStoreErrorV1> {
        sqlx::query_as(
            "SELECT id, review_json FROM pull_request_questions
             WHERE delivery IN ('waiting','retry') ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(failed)?
        .into_iter()
        .map(Review::decode)
        .collect()
    }

    pub async fn review_status(&self, q: &Review) -> Result<Option<String>, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT delivery FROM pull_request_questions
             WHERE id = ? AND json_extract(review_json, '$.state') = ?",
        )
        .bind(q.id)
        .bind(&q.state)
        .fetch_optional(&self.pool)
        .await
        .map_err(failed)
    }

    pub async fn review_delivery(
        &self,
        q: &Review,
        status: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query(
            "UPDATE pull_request_questions SET delivery = ?
             WHERE id = ? AND json_extract(review_json, '$.state') = ? AND delivery <> 'told'",
        )
        .bind(status)
        .bind(q.id)
        .bind(&q.state)
        .execute(&self.pool)
        .await
        .map_err(failed)?;
        Ok(())
    }
}
