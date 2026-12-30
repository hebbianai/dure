//! One route per handoff. The spawn journal owns starts and the inbox owns
//! deliveries. Never change from one to the other after an ambiguous result.
use crate::{SqliteDomainStore, error::map_sqlx};
use dure_app::{AgentIdV1, DomainStoreErrorV1};

pub(crate) const CREATE: &str = "CREATE TABLE IF NOT EXISTS agent_hand_offs (
    agent_id TEXT NOT NULL,
    request_key TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    conversation_key TEXT NOT NULL,
    episode_start_ms INTEGER,
    reserved_at_ms INTEGER NOT NULL,
    reuse_id TEXT,
    recipient TEXT,
    summary TEXT,
    completed_at_ms INTEGER,
    reporters_pending TEXT,
    PRIMARY KEY(agent_id, request_key)
)";

pub(crate) const ADD_WORKERS: &str = "ALTER TABLE agent_hand_offs ADD COLUMN workers_json TEXT";

pub struct HandOffRequest<'a> {
    pub key: &'a str,
    pub fingerprint: &'a str,
    pub conversation: &'a str,
    pub episode: Option<i64>,
    pub lookup_only: bool,
    pub reuse: Option<&'a AgentIdV1>,
    pub now: i64,
}

pub struct HandOff {
    pub key: String,
    pub fingerprint: String,
    pub reuse_id: Option<String>,
    pub recipient: Option<String>,
    pub reporters_pending: Option<String>,
    pub fresh: bool,
}

impl SqliteDomainStore {
    /// Only a confirmed handoff is evidence of a relationship.
    pub async fn handed_to(
        &self,
        from: &AgentIdV1,
        to: &AgentIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_hand_offs
            WHERE agent_id=?1 AND recipient=?2 AND completed_at_ms IS NOT NULL)",
        )
        .bind(from.as_str())
        .bind(to.as_str())
        .fetch_one(&self.pool)
        .await
        .map_err(|e| map_sqlx("handed_to", e))
    }

    /// Only the caller that inserts the row may write to an idle terminal.
    /// New Runs can retry through their own idempotent start.
    pub async fn reserve_hand_off(
        &self,
        agent: &AgentIdV1,
        request: HandOffRequest<'_>,
    ) -> Result<Option<HandOff>, DomainStoreErrorV1> {
        let mut tx = self.begin_immediate_with_retry("reserve_hand_off").await?;
        // A lost reply does not require the agent to remember a retry key.
        let key: Option<String> = sqlx::query_scalar(
            "SELECT request_key FROM agent_hand_offs WHERE agent_id=?1 AND conversation_key=?3
             AND (episode_start_ms=?5 OR (fingerprint=?2 AND (recipient IS NULL OR completed_at_ms>=?4)))
             ORDER BY episode_start_ms=?5 DESC, reserved_at_ms DESC LIMIT 1",
        )
        .bind(agent.as_str())
        .bind(request.fingerprint)
        .bind(request.conversation)
        .bind(request.now - 30 * 60_000)
        .bind(request.episode)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| map_sqlx("reserve_hand_off", e))?;
        let mut key = key.unwrap_or_else(|| request.key.to_owned());
        let fresh = !request.lookup_only && sqlx::query(
            "INSERT INTO agent_hand_offs(agent_id,request_key,fingerprint,conversation_key,episode_start_ms,reserved_at_ms,reuse_id)
             VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(agent_id,request_key) DO NOTHING",
        )
        .bind(agent.as_str()).bind(&key).bind(request.fingerprint).bind(request.conversation)
        .bind(request.episode).bind(request.now).bind(request.reuse.map(AgentIdV1::as_str))
        .execute(&mut *tx).await.map_err(|e| map_sqlx("reserve_hand_off", e))?.rows_affected() == 1;
        if !fresh && !request.lookup_only && request.reuse.is_none() {
            // No journal or queued start yet: keep the key so two racing
            // previews still compete for one Run. Only a final failure frees a
            // new key. A terminal delivery has no such proof and can never be
            // replaced.
            let queued: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM agent_start_queue WHERE idempotency_key=?1 LIMIT 1",
            )
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| map_sqlx("reserve_hand_off", e))?;
            let status: Option<String> = sqlx::query_scalar(
                "SELECT state FROM agent_spawn_receipts WHERE idempotency_key=?1",
            )
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| map_sqlx("reserve_hand_off", e))?;
            if queued.is_none() && matches!(status.as_deref(), None | Some("failed")) {
                let renewed: Option<String> = sqlx::query_scalar(
                    "UPDATE agent_hand_offs SET fingerprint=?3, reserved_at_ms=?4,
                     request_key=CASE WHEN ?5 THEN 'split-' || lower(hex(randomblob(32))) ELSE request_key END
                     WHERE agent_id=?1 AND request_key=?2 AND recipient IS NULL AND reuse_id IS NULL
                     AND (?5 OR fingerprint<>?3) RETURNING request_key",
                )
                .bind(agent.as_str()).bind(&key).bind(request.fingerprint).bind(request.now)
                .bind(status.is_some()).fetch_optional(&mut *tx).await
                .map_err(|e| map_sqlx("reserve_hand_off", e))?;
                if let Some(renewed) = renewed {
                    key = renewed;
                }
            }
        }
        let row = sqlx::query_as(
            "SELECT fingerprint,reuse_id,recipient,reporters_pending FROM agent_hand_offs
             WHERE agent_id=?1 AND request_key=?2",
        )
        .bind(agent.as_str())
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| map_sqlx("reserve_hand_off", e))?;
        tx.commit()
            .await
            .map_err(|e| map_sqlx("reserve_hand_off", e))?;
        Ok(row.map(
            |(fingerprint, reuse_id, recipient, reporters_pending)| HandOff {
                key,
                fingerprint,
                reuse_id,
                recipient,
                reporters_pending,
                fresh,
            },
        ))
    }

    pub async fn pending_hand_off(
        &self,
        agent: &AgentIdV1,
        key: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM agent_hand_offs
             WHERE agent_id=?1 AND request_key=?2 AND recipient IS NULL AND reuse_id IS NULL LIMIT 1",
        )
        .bind(agent.as_str())
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| map_sqlx("pending_hand_off", e))?;
        Ok(found.is_some())
    }

    /// Only the winner may notify reporters. Until it records their receipts
    /// a replay reports them as unconfirmed, never as delivered.
    pub async fn complete_hand_off(
        &self,
        agent: &AgentIdV1,
        key: &str,
        recipient: &AgentIdV1,
        summary: &str,
        reporters: &str,
        now: i64,
    ) -> Result<bool, DomainStoreErrorV1> {
        Ok(sqlx::query(
            "UPDATE agent_hand_offs SET recipient=?3,summary=?4,completed_at_ms=?5,reporters_pending=?6
             WHERE agent_id=?1 AND request_key=?2 AND recipient IS NULL",
        )
        .bind(agent.as_str()).bind(key).bind(recipient.as_str()).bind(summary).bind(now).bind(reporters)
        .execute(&self.pool).await.map_err(|e| map_sqlx("complete_hand_off", e))?.rows_affected() == 1)
    }

    pub async fn hand_off_reporters_left(
        &self,
        agent: &AgentIdV1,
        key: &str,
        reporters: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query(
            "UPDATE agent_hand_offs SET reporters_pending=?3 WHERE agent_id=?1 AND request_key=?2",
        )
        .bind(agent.as_str())
        .bind(key)
        .bind(reporters)
        .execute(&self.pool)
        .await
        .map_err(|e| map_sqlx("hand_off_reporters_left", e))?;
        Ok(())
    }

    pub async fn hand_off_episode(
        &self,
        agent: &AgentIdV1,
        conversation: &str,
    ) -> Result<Option<(i64, i64)>, DomainStoreErrorV1> {
        sqlx::query_as(
            "SELECT episode_start_ms,coalesce(completed_at_ms,reserved_at_ms) AS at_ms
             FROM agent_hand_offs WHERE agent_id=?1 AND conversation_key=?2
             AND episode_start_ms IS NOT NULL ORDER BY at_ms DESC LIMIT 1",
        )
        .bind(agent.as_str())
        .bind(conversation)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| map_sqlx("hand_off_episode", e))
    }

    /// Workers included in this confirmed handoff, including those moved before a retry.
    pub async fn hand_off_workers(
        &self,
        agent: &AgentIdV1,
        key: &str,
    ) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        let json: Option<String> = sqlx::query_scalar(
            "SELECT workers_json FROM agent_hand_offs WHERE agent_id=?1 AND request_key=?2",
        )
        .bind(agent.as_str())
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| map_sqlx("hand_off_workers", e))?
        .flatten();
        serde_json::from_str(json.as_deref().unwrap_or("[]"))
            .map_err(|e| crate::error::serialization("handoff workers", e))
    }

    /// The current quiet line. An unconfirmed dispatch has no line.
    pub async fn recent_hand_off(
        &self,
        agent: &AgentIdV1,
        since: i64,
    ) -> Result<Option<(String, String, i64, i64)>, DomainStoreErrorV1> {
        sqlx::query_as(
            "SELECT recipient,summary,completed_at_ms,coalesce(json_array_length(workers_json),0) FROM agent_hand_offs
             WHERE agent_id=?1 AND completed_at_ms>?2 ORDER BY completed_at_ms DESC, rowid DESC LIMIT 1",
        )
        .bind(agent.as_str()).bind(since).fetch_optional(&self.pool).await
        .map_err(|e| map_sqlx("recent_hand_off", e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_lost_reply_never_changes_routes_or_repeats_a_send() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let parent = AgentIdV1::new("parent").unwrap();
        let child = AgentIdV1::new("child").unwrap();
        let request = |key| HandOffRequest {
            key,
            fingerprint: "task",
            conversation: "room",
            episode: Some(10),
            lookup_only: false,
            reuse: Some(&child),
            now: 20,
        };
        let first = store
            .reserve_hand_off(&parent, request("one"))
            .await
            .unwrap()
            .unwrap();
        assert!(first.fresh);
        assert!(store.recent_hand_off(&parent, 0).await.unwrap().is_none());
        drop(store);
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let retry = store
            .reserve_hand_off(&parent, request("two"))
            .await
            .unwrap()
            .unwrap();
        assert!(!retry.fresh);
        assert_eq!(retry.key, "one");
        assert_eq!(retry.reuse_id.as_deref(), Some("child"));
        assert!(
            store
                .complete_hand_off(&parent, "one", &child, "Review", "reporter", 25)
                .await
                .unwrap()
        );
        assert!(
            !store
                .complete_hand_off(&parent, "one", &child, "Changed", "", 26)
                .await
                .unwrap()
        );
        assert_eq!(
            store.hand_off_episode(&parent, "room").await.unwrap(),
            Some((10, 25))
        );
        assert_eq!(
            store.recent_hand_off(&parent, 0).await.unwrap(),
            Some(("child".into(), "Review".into(), 25, 0))
        );
        assert!(store.recent_hand_off(&parent, 25).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn queued_hand_off_cannot_be_overwritten_by_another_fingerprint() {
        use dure_app::{
            AGENT_START_QUEUE_SCHEMA_VERSION_V1, QueuedStartRequestV1, QueuedStartSourceV1,
            queue_id_for_key,
        };
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let parent = AgentIdV1::new("parent").unwrap();
        let child = AgentIdV1::new("child").unwrap();
        let first = store
            .reserve_hand_off(
                &parent,
                HandOffRequest {
                    key: "split-queued",
                    fingerprint: "fp-one",
                    conversation: "room",
                    episode: Some(10),
                    lookup_only: false,
                    reuse: None,
                    now: 20,
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert!(first.fresh);
        assert!(
            store
                .pending_hand_off(&parent, "split-queued")
                .await
                .unwrap()
        );

        let queue_id = queue_id_for_key("local", "split-queued").unwrap();
        let req = QueuedStartRequestV1 {
            issue: None,
            schema_version: AGENT_START_QUEUE_SCHEMA_VERSION_V1,
            start_body: serde_json::json!({
                "schemaVersion": 1,
                "idempotencyKey": "split-queued",
                "note": "Review PR",
                "place": { "kind": "no_project" },
                "providerId": "claude",
            }),
            permission_inherited: false,
            source: QueuedStartSourceV1::DesktopOrCli,
            title: "Review PR".into(),
            project_name: None,
            account_name: None,
            notify: None,
            no_recovery: false,
            ephemeral: false,
            memory_only: true,
            hand_off: None,
            schedule: false,
        };
        store
            .enqueue_agent_start(&queue_id, "split-queued", &req, None, 21)
            .await
            .unwrap();

        // A different brief in the same episode must NOT overwrite the queued hand-off.
        let other = store
            .reserve_hand_off(
                &parent,
                HandOffRequest {
                    key: "split-other",
                    fingerprint: "fp-two",
                    conversation: "room",
                    episode: Some(10),
                    lookup_only: false,
                    reuse: None,
                    now: 22,
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(other.key, "split-queued");
        assert_eq!(other.fingerprint, "fp-one");

        assert!(
            store
                .complete_hand_off(&parent, "split-queued", &child, "Review PR", "", 25)
                .await
                .unwrap()
        );
        assert!(
            !store
                .pending_hand_off(&parent, "split-queued")
                .await
                .unwrap()
        );
    }
}
