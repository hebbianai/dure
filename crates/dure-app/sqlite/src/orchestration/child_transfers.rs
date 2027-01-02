//! Unread terminal messages and dropped Chat inputs follow the current parent.
use super::*;
use dure_app::{ChildOutcomeV1, ChildResultSummaryPart, OperationIdV1};

pub(crate) const ADD_RUN: &str =
    "ALTER TABLE child_result_terminal_deliveries ADD COLUMN operation_id TEXT";
pub(crate) const ADD_PART: &str =
    "ALTER TABLE child_result_terminal_deliveries ADD COLUMN part_json TEXT";
pub(crate) const ADD_GENERATION: &str =
    "ALTER TABLE child_result_terminal_deliveries ADD COLUMN generation INTEGER NOT NULL DEFAULT 0";
pub(crate) const ADD_WAITING: &str =
    "ALTER TABLE child_result_terminal_deliveries ADD COLUMN waiting INTEGER NOT NULL DEFAULT 0";
pub(crate) const BY_RUN: &str = "CREATE INDEX IF NOT EXISTS child_result_terminal_runs ON child_result_terminal_deliveries(operation_id)";
pub(crate) const BY_MESSAGE: &str = "CREATE INDEX IF NOT EXISTS child_result_terminal_messages ON child_result_terminal_deliveries(message_id)";
pub(crate) const WAITING: &str = "CREATE INDEX IF NOT EXISTS child_result_terminal_waiting ON child_result_terminal_deliveries(operation_id) WHERE waiting = 1";

/// Exact words of an unopened part. The worker may already have started
/// its next turn by the time a move is committed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalPart {
    pub run: OperationIdV1,
    pub outcome_id: String,
    pub marker: String,
    pub name: String,
    /// A quiet turn or unfinished work has an episode instead of a turn outcome.
    pub outcome: Option<ChildOutcomeV1>,
    pub title: String,
    pub markdown: String,
}

fn failed(e: sqlx::Error) -> DomainStoreErrorV1 {
    map_sqlx("terminal_child_transfer", e)
}
fn transaction_error(e: StoreError) -> DomainStoreErrorV1 {
    map_orchestration_store("terminal_child_transfer", e)
}

/// Reuse the ordinary transfer retry and its generation fence. The original
/// parent determines the outcome ID, even after several changes of recipient.
pub(crate) async fn transfer_chat_on(
    connection: &mut SqliteConnection,
    run: &OperationIdV1,
    pending: &dure_app::ChildResultPendingNoticeV1,
) -> Result<(), DomainStoreErrorV1> {
    // Questions are sent from the current request, never from a snapshot.
    if matches!(
        pending.outcome,
        ChildOutcomeV1::InputRequired
            | ChildOutcomeV1::ApprovalRequired
            | ChildOutcomeV1::DialogOpen
            | ChildOutcomeV1::HeldPrompts
    ) {
        return Ok(());
    }
    let Some(receipt) = crate::agent_spawn::validated_receipt_by_operation(connection, run).await?
    else {
        return Ok(());
    };
    let request = &receipt.plan.request;
    let (parent, workspace) = match (&request.parent_agent, &request.parent) {
        (Some(agent), _) => (agent.agent_id.as_str(), None),
        (_, Some(session)) => (
            session.session_id.as_str(),
            Some(session.workspace_id.as_str()),
        ),
        _ => return Ok(()),
    };
    let digest = dure_app::child_result_digest(run, parent, workspace, &pending.marker);
    let part = TerminalPart {
        run: run.clone(),
        outcome_id: format!("message.child-result.{digest}"),
        marker: pending.marker.clone(),
        outcome: Some(pending.outcome),
        name: pending.name.clone(),
        title: format!("{} {}", pending.name, pending.outcome.phrase()),
        markdown: pending.markdown.clone(),
    };
    let data = serde_json::to_string(&part).map_err(|e| serialization("terminal part", e))?;
    sqlx::query(
        "INSERT INTO child_result_terminal_deliveries
        (outcome_id,message_id,operation_id,part_json,generation,waiting)
        VALUES (?1,?1 || '.1',?2,?3,1,1)
        ON CONFLICT(outcome_id) DO UPDATE SET waiting=1,generation=generation+1,
        message_id=outcome_id || '.' || (generation+1),operation_id=excluded.operation_id,
        part_json=excluded.part_json WHERE waiting=0",
    )
    .bind(&part.outcome_id)
    .bind(run.as_str())
    .bind(data)
    .execute(&mut *connection)
    .await
    .map_err(failed)?;
    Ok(())
}

// A newer terminal outcome supersedes the last Chat steer just as a
// newer Chat part would. A later Stop cannot revive it.
const SUPERSEDE_STEER: &str =
    "UPDATE child_result_notices SET record_json=json_remove(record_json,'$.heardPart')
     WHERE operation_id=?1 AND json_extract(record_json,'$.heardPart.marker')<>?2";

impl crate::SqliteDomainStore {
    /// Find the Chat that took a notice even after the parent changed. Probe
    /// each session's input key instead of scanning the history of all turns.
    /// The conversation decides if an attempt was accepted or refused.
    pub async fn child_notice_sessions(
        &self,
        input: &dure_app::AgentClientMessageIdV1,
    ) -> Result<Vec<dure_app::AgentInteractionSessionIdV1>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT interaction_session_id FROM agent_queued_turns WHERE client_message_id=?1
             UNION SELECT s.interaction_session_id FROM agent_interaction_sessions s WHERE EXISTS(
                 SELECT 1 FROM agent_turn_effects t
                 WHERE t.interaction_session_id=s.interaction_session_id AND t.client_message_id=?1
             )",
        )
        .bind(input.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(failed)?
        .into_iter()
        .map(|session| {
            dure_app::AgentInteractionSessionIdV1::new(session)
                .map_err(|e| crate::error::corrupt_identifier("child_notice_session", e))
        })
        .collect()
    }

    /// A terminal request has its own live Message, without a transfer row.
    pub async fn supersede_child_steer(
        &self,
        run: &OperationIdV1,
        marker: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query(SUPERSEDE_STEER)
            .bind(run.as_str())
            .bind(marker)
            .execute(&self.pool)
            .await
            .map_err(failed)?;
        Ok(())
    }

    /// Persist the parts before opening the Message. Only a delivery row,
    /// never this link alone, proves the inbox took it.
    pub async fn link_child_message(
        &self,
        parts: &[TerminalPart],
        id: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut tx = self
            .begin_immediate_with_retry("link_child_message")
            .await?;
        for part in parts {
            if part.outcome.is_some() {
                sqlx::query(SUPERSEDE_STEER)
                    .bind(part.run.as_str())
                    .bind(&part.marker)
                    .execute(&mut *tx)
                    .await
                    .map_err(failed)?;
            }
            let data =
                serde_json::to_string(part).map_err(|e| serialization("terminal part", e))?;
            sqlx::query("INSERT INTO child_result_terminal_deliveries (outcome_id,message_id,operation_id,part_json)
                VALUES (?1,?2,?3,?4) ON CONFLICT(outcome_id) DO UPDATE SET
                message_id=excluded.message_id,operation_id=excluded.operation_id,part_json=excluded.part_json")
                .bind(&part.outcome_id).bind(id).bind(part.run.as_str()).bind(data)
                .execute(&mut *tx).await.map_err(failed)?;
        }
        tx.commit().await.map_err(failed)
    }

    /// A plain terminal has no inbox receipt. Keep its prompt key in the
    /// same delivery slot, including when it takes over an unread Message.
    /// Only the current Message can claim it, and only a definite refusal
    /// restores that Message for another attempt.
    pub async fn record_child_typing(
        &self,
        outcome: &str,
        message: &str,
        prompt: &str,
        sending: bool,
    ) -> Result<bool, DomainStoreErrorV1> {
        let change = if sending {
            sqlx::query(
                "INSERT INTO child_result_terminal_deliveries (outcome_id, message_id)
                 VALUES (?1, ?2) ON CONFLICT(outcome_id) DO UPDATE SET message_id=excluded.message_id
                 WHERE message_id=?3",
            )
        } else {
            sqlx::query(
                "UPDATE child_result_terminal_deliveries SET message_id=?3
                 WHERE outcome_id=?1 AND message_id=?2",
            )
        };
        Ok(change
            .bind(outcome)
            .bind(prompt)
            .bind(message)
            .execute(&self.pool)
            .await
            .map_err(failed)?
            .rows_affected()
            == 1)
    }

    pub async fn child_typing_attempted(
        &self,
        outcome: &str,
        prompt: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM child_result_terminal_deliveries
             WHERE outcome_id=?1 AND message_id=?2)",
        )
        .bind(outcome)
        .bind(prompt)
        .fetch_one(&self.pool)
        .await
        .map_err(failed)
    }

    pub async fn child_transfer_waiting(&self, outcome: &str) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM child_result_terminal_deliveries WHERE outcome_id=?1 AND waiting=1)")
            .bind(outcome).fetch_one(&self.pool).await.map_err(failed)
    }

    pub async fn waiting_child_results(
        &self,
    ) -> Result<Vec<(TerminalPart, i64)>, DomainStoreErrorV1> {
        sqlx::query_as::<_,(String,i64)>("SELECT part_json,generation FROM child_result_terminal_deliveries WHERE waiting=1 ORDER BY rowid")
            .fetch_all(&self.pool).await.map_err(failed)?.into_iter().map(|(part,n)|Ok((decode_domain(part,"terminal part")?,n))).collect()
    }

    pub async fn finish_child_transfer(
        &self,
        part: &TerminalPart,
        generation: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query("UPDATE child_result_terminal_deliveries SET waiting=0 WHERE outcome_id=?1 AND generation=?2")
            .bind(&part.outcome_id).bind(generation).execute(&self.pool).await.map_err(failed)?;
        Ok(())
    }
}

pub(crate) async fn detach_on(
    connection: &mut SqliteConnection,
    run: &OperationIdV1,
    next: &str,
    now: i64,
) -> Result<(), DomainStoreErrorV1> {
    let messages = sqlx::query_as::<_, (String, String)>(
        "SELECT outcome_id,message_id FROM child_result_terminal_deliveries WHERE operation_id=?1",
    )
    .bind(run.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(failed)?;
    for (outcome, message) in messages {
        let rows = sqlx::query(message_progress::MESSAGE_PROGRESS_SQL)
            .bind(&message)
            .fetch_all(&mut *connection)
            .await
            .map_err(failed)?;
        for row in rows {
            let delivery: agent_orchestration::contract::DeliveryReceipt =
                decode_domain(row.try_get("receipt").map_err(failed)?, "child delivery")?;
            if delivery.state != DeliveryState::Queued {
                continue;
            }
            let key: String = row.try_get("authority_key").map_err(failed)?;
            // Keep the common progress query covered by its index. Only a
            // withdrawal needs the body of the unopened message.
            let body = sqlx::query_scalar("SELECT record_json FROM workflow_interactions WHERE authority_key=?1 AND interaction_id=?2")
                .bind(&key).bind(&message).fetch_one(&mut *connection).await.map_err(failed)?;
            let record: InteractionRecord = decode_domain(body, "child message")?;
            // Move this part to a fresh Message identity. A retry of a
            // former opening must never wake an inbox it has just left.
            sqlx::query(
                "UPDATE child_result_terminal_deliveries SET waiting=1,generation=generation+1,
                message_id=outcome_id || '.' || (generation+1) WHERE outcome_id=?1",
            )
            .bind(&outcome)
            .execute(&mut *connection)
            .await
            .map_err(failed)?;
            let siblings=sqlx::query_scalar("SELECT part_json FROM child_result_terminal_deliveries WHERE message_id=?1 ORDER BY rowid")
                .bind(&message).fetch_all(&mut *connection).await.map_err(failed)?
                .into_iter().map(|data|decode_domain(data,"terminal sibling")).collect::<Result<Vec<TerminalPart>,_>>()?;
            let authority = &record.common().target.authority;
            let mut snapshot =
                load_state(connection, authority, Scope::Delivery(&delivery.receipt_id))
                    .await
                    .map_err(transaction_error)?;
            let parts = siblings
                .iter()
                .filter_map(|p| {
                    Some(ChildResultSummaryPart {
                        name: &p.name,
                        outcome: p.outcome?,
                        markdown: &p.markdown,
                    })
                })
                .collect::<Vec<_>>();
            let (title, markdown) = if parts.is_empty() {
                let text = format!("{next} handles it now.");
                (text.clone(), text)
            } else {
                dure_app::child_results_summary(
                    &parts,
                    agent_orchestration::domain::MAX_TITLE_BYTES,
                    agent_orchestration::domain::MAX_MARKDOWN_BYTES,
                )
            };
            let changed = if record
                .common()
                .sender
                .as_ref()
                .is_some_and(|s| s.replace_key.is_some())
            {
                snapshot
                    .state
                    .settle_unread_message(&record, title, markdown, now)
            } else {
                snapshot.state.withdraw_message(&record, title, markdown)
            }
            .map_err(transaction_error)?;
            if !changed {
                return Err(identity_conflict(
                    "child_delivery",
                    &message,
                    "the message changed",
                ));
            }
            persist_state(connection, authority, &snapshot)
                .await
                .map_err(transaction_error)?;
            if parts.is_empty() {
                // Retain the redacted Event and idempotency record, but
                // remove the unread delivery and its pending wake together.
                sqlx::query("DELETE FROM workflow_interaction_deliveries WHERE authority_key=?1 AND receipt_id=?2 AND delivery_state='queued'")
                    .bind(key).bind(delivery.receipt_id.as_str()).execute(&mut *connection).await.map_err(failed)?;
            }
        }
    }
    wake_messages::transfer_questions_on(connection, run, next, now).await
}
