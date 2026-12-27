//! A fence in the ordinary input queue. The terminal has no interaction
//! session, so its pending action must survive independently of that queue.
use super::*;
use serde::{Deserialize, Serialize};

pub(crate) const CREATE: &str = "CREATE TABLE IF NOT EXISTS agent_context_actions (
    agent_id TEXT PRIMARY KEY NOT NULL,
    chat TEXT UNIQUE,
    terminal TEXT UNIQUE,
    input_id TEXT NOT NULL,
    active INTEGER NOT NULL,
    record_json TEXT NOT NULL
)";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ContextStep {
    Waiting,
    Writing { turns: u64, offset: u64 },
    Ready(String),
    Starting,
    Failed(String),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextAction {
    pub agent: AgentIdV1,
    pub revision: i64,
    pub conversation: String,
    pub chat: Option<AgentInteractionSessionIdV1>,
    pub terminal: Option<String>,
    pub key: String,
    pub compact: bool,
    pub earlier: BTreeSet<String>,
    pub step: ContextStep,
}

fn error(error: sqlx::Error) -> DomainStoreErrorV1 {
    map_sqlx("agent_context_action", error)
}

// No input may join the writing turn or pass the request. Earlier input
// still starts normally. The request losing its place by cancellation
// also stops the drain until the worker has observed that cancellation.
pub(crate) async fn held(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    steer: bool,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_context_actions a
        WHERE chat=?1 AND active AND (?2 OR NOT EXISTS (
            SELECT 1 FROM agent_queued_turns q WHERE q.interaction_session_id=?1
            AND q.client_message_id=a.input_id AND q.state='queued')))",
    )
    .bind(session.as_str())
    .bind(steer)
    .fetch_one(connection)
    .await
    .map_err(error)
}

// Capture just receipt IDs from this terminal's outstanding inbox. Neither
// message text nor a scan of acknowledged history is needed.
async fn outstanding(
    connection: &mut SqliteConnection,
    session: &str,
) -> Result<BTreeSet<String>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_,String>("SELECT d.receipt_id
        FROM workflow_dispatch_launches l INDEXED BY workflow_dispatch_launches_active_session_idx
        CROSS JOIN workflow_interaction_authorities a ON a.dispatch_id=l.dispatch_id
        CROSS JOIN workflow_interaction_deliveries d INDEXED BY workflow_interaction_deliveries_unacknowledged
          ON d.authority_key=a.authority_key
        JOIN workflow_interaction_events e ON e.authority_key=d.authority_key AND e.cursor=d.event_cursor
        WHERE l.state='active' AND l.session_id=?1 AND d.delivery_state <> 'acknowledged'
          AND d.delivery_state='queued' AND json_extract(e.event_json,'$.target.dispatchId')=l.dispatch_id
          AND json_extract(d.delivery_json,'$.receipt.wake.state') IN ('pending','queued_until_next_turn','claimed')")
        .bind(session).fetch_all(connection).await.map(|rows|rows.into_iter().collect()).map_err(error)
}

impl SqliteDomainStore {
    pub async fn context_action(
        &self,
        id: &AgentIdV1,
    ) -> Result<Option<ContextAction>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT record_json FROM agent_context_actions WHERE agent_id=?1",
        )
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(error)?
        .map(|s| serde_json::from_str(&s).map_err(|e| serialization("agent_context_action", e)))
        .transpose()
    }

    pub async fn context_actions(&self) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>("SELECT agent_id FROM agent_context_actions WHERE active")
            .fetch_all(&self.pool)
            .await
            .map_err(error)?
            .into_iter()
            .map(|s| AgentIdV1::new(s).map_err(|e| corrupt_identifier("context agent", e)))
            .collect()
    }

    pub async fn context_holds_terminal(
        &self,
        session: &str,
        receipt: Option<&str>,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_context_actions WHERE terminal=?1 AND active
            AND (?2 IS NULL OR NOT EXISTS (SELECT 1 FROM json_each(record_json,'$.earlier') WHERE value=?2)))")
            .bind(session).bind(receipt).fetch_one(&self.pool).await.map_err(error)
    }
    pub async fn context_has_earlier(
        &self,
        session: &str,
        earlier: &BTreeSet<String>,
    ) -> Result<bool, DomainStoreErrorV1> {
        let mut conn = self.pool.acquire().await.map_err(error)?;
        Ok(!outstanding(&mut conn, session).await?.is_disjoint(earlier))
    }

    /// Caller holds the agent operation lock. A request and its queue
    /// position, or the answer and the first position, commit together.
    pub async fn keep_context_action(
        &self,
        action: &ContextAction,
        input: Option<&AgentStartTurnIntentV1>,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(error)?;
        let mut action = action.clone();
        if let Some(session) = &action.terminal
            && action.step == ContextStep::Waiting
        {
            action.earlier = outstanding(&mut tx, session).await?;
        }
        let failed = matches!(action.step, ContextStep::Failed(_));
        let first = action.step == ContextStep::Starting;
        let key = if first {
            format!("{}-first", action.key)
        } else {
            action.key.clone()
        };
        if let Some(intent) = input {
            intent.validate()?;
            let binding =
                validate_current_runtime(&mut tx, &intent.interaction_session_id, &intent.runtime)
                    .await?;
            if binding.agent_id != action.agent
                || action.chat.as_ref() != Some(&intent.interaction_session_id)
                || intent.client_message_id.as_str() != key
            {
                return Err(conflict(
                    &intent.client_message_id,
                    "context action does not match binding",
                ));
            }
            let place = if first {
                place_before_all_on(&mut tx, &intent.interaction_session_id).await?
            } else {
                None
            };
            record_on(
                &mut tx,
                &binding,
                intent,
                AgentQueuedTurnStateV1::Queued,
                intent.requested_at_ms,
                place,
            )
            .await?;
        } else if failed && let Some(session) = &action.chat {
            let id = AgentClientMessageIdV1::new(&action.key)
                .map_err(|e| corrupt_identifier("context input", e))?;
            if let Some(queued) = receipt_on(&mut tx, session, &id).await?
                && queued.state == AgentQueuedTurnStateV1::Queued
            {
                let binding = required_binding(&mut tx, session).await?;
                record_state_on(
                    &mut tx,
                    &binding,
                    &queued.intent,
                    AgentQueuedTurnStateV1::Canceled,
                    binding.updated_at_ms.max(queued.intent.requested_at_ms),
                )
                .await?;
            }
        }
        sqlx::query(
            "INSERT INTO agent_context_actions(agent_id,chat,terminal,input_id,active,record_json)
            VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(agent_id) DO UPDATE SET
            chat=excluded.chat, terminal=excluded.terminal,input_id=excluded.input_id,
            active=excluded.active,record_json=excluded.record_json",
        )
        .bind(action.agent.as_str())
        .bind(action.chat.as_ref().map(|s| s.as_str()))
        .bind(&action.terminal)
        .bind(key)
        .bind(!failed)
        .bind(serde_json::to_string(&action).map_err(|e| serialization("agent_context_action", e))?)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)
    }

    pub async fn finish_context_action(&self, id: &AgentIdV1) -> Result<(), DomainStoreErrorV1> {
        sqlx::query("DELETE FROM agent_context_actions WHERE agent_id=?1")
            .bind(id.as_str())
            .execute(&self.pool)
            .await
            .map_err(error)?;
        Ok(())
    }
}
