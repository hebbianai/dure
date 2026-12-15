use dure_app::{AgentInteractionSessionIdV1, ChildResultNoticeV1, DomainStoreErrorV1};

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};

/// One row per child Run whose outcomes a Chat parent's conversation was
/// given ([`ChildResultNoticeV1`]).
pub(crate) const CREATE_ALL: [&str; 2] = [
    r#"
CREATE TABLE IF NOT EXISTS child_result_notices (
    operation_id TEXT PRIMARY KEY,
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    record_json TEXT NOT NULL
)
"#,
    "CREATE INDEX IF NOT EXISTS child_result_notices_conversation \
     ON child_result_notices(interaction_session_id)",
];

impl SqliteDomainStore {
    /// The children's parts in the notices of one parent conversation.
    pub async fn child_result_notices(
        &self,
        conversation: &AgentInteractionSessionIdV1,
    ) -> Result<Vec<ChildResultNoticeV1>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT record_json FROM child_result_notices WHERE interaction_session_id = ?1 \
             ORDER BY operation_id",
        )
        .bind(conversation.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_child_result_notices", error))?
        .iter()
        .map(|source| {
            serde_json::from_str(source)
                .map_err(|error| serialization("child result notice", error))
        })
        .collect()
    }

    /// The parent conversations in which a child's outcome waits.
    pub async fn child_result_notice_conversations(
        &self,
    ) -> Result<Vec<AgentInteractionSessionIdV1>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT interaction_session_id FROM child_result_notices \
             WHERE json_extract(record_json, '$.pending') IS NOT NULL ORDER BY interaction_session_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_child_result_notices", error))?
        .into_iter()
        .map(|id| {
            AgentInteractionSessionIdV1::new(id)
                .map_err(|error| crate::error::corrupt_identifier("child result notice", error))
        })
        .collect()
    }

    /// Replaces each child's part, together: a notice that changes changes
    /// every part in it at once. A part written for another conversation
    /// replaces the child's part in the one before.
    pub async fn put_child_result_notices(
        &self,
        notices: &[ChildResultNoticeV1],
    ) -> Result<(), DomainStoreErrorV1> {
        let mut rows = Vec::with_capacity(notices.len());
        for notice in notices {
            notice.validate()?;
            rows.push(
                serde_json::to_string(notice)
                    .map_err(|error| serialization("child result notice", error))?,
            );
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))?;
        for (notice, record) in notices.iter().zip(rows) {
            sqlx::query(
                "INSERT INTO child_result_notices (operation_id, interaction_session_id, record_json) \
                 VALUES (?1, ?2, ?3) ON CONFLICT(operation_id) DO UPDATE SET \
                 interaction_session_id = excluded.interaction_session_id, record_json = excluded.record_json",
            )
            .bind(notice.operation_id.as_str())
            .bind(notice.interaction_session_id.as_str())
            .bind(record)
            .execute(&mut *tx)
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))?;
        }
        tx.commit()
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))
    }
}
