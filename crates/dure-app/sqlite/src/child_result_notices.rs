use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    AgentClientMessageIdV1, AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentNoticeV1,
    AgentProviderMessageIdV1, AgentStartTurnIntentV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineMessageRoleV1, ChildResultNoticeV1, DomainStoreErrorV1,
    OperationIdV1, child_results_notice,
};
use sqlx::{Row, SqliteConnection};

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
    /// A refused start whose notice still waits outside the queue.
    pub async fn refused_child_result_start(
        &self,
        session: &AgentInteractionSessionIdV1,
    ) -> Result<Option<dure_app::AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
        let waiting = sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT json_extract(record_json, '$.pending.inputId') AS pending \
             FROM child_result_notices WHERE interaction_session_id = ?1 \
             AND json_valid(record_json) AND pending IS NOT NULL",
        )
        .bind(session.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_child_result_notices", error))?;
        for pending in waiting {
            if let Some(id) = pending.strip_suffix("-dropped")
                && let Ok(input) = AgentClientMessageIdV1::new(id)
                && let Some(effect) = self.agent_input_effect(session, &input).await?
                && effect.state == dure_app::AgentTurnEffectStateV1::Failed
                && !dure_app::agent_input_is_unanswered(effect.provider_receipt.as_ref())
            {
                return Ok(Some(effect));
            }
        }
        Ok(None)
    }

    /// The next ID of a dropped notice that a copy before it may have
    /// delivered already. The line that says so, and the limit of two
    /// unconfirmed copies, follow the IDs. None without such a copy.
    pub async fn unconfirmed_child_result_id(
        &self,
        binding: &AgentInteractionBindingV1,
        waiting: &AgentClientMessageIdV1,
    ) -> Result<Option<AgentClientMessageIdV1>, DomainStoreErrorV1> {
        let session = &binding.interaction_session_id;
        let Some(input) = waiting.as_str().strip_suffix("-dropped") else {
            return Ok(None);
        };
        let Ok(input) = AgentClientMessageIdV1::new(input) else {
            return Ok(None);
        };
        let Some(effect) = self.agent_input_effect(session, &input).await? else {
            return Ok(None);
        };
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_child_result_notices", error))?;
        let unconfirmed = crate::agent_queued_steer::original_unanswered_on(
            &mut connection,
            &binding.timeline_epoch,
            &effect.intent,
        )
        .await?;
        Ok(unconfirmed
            .then(|| dure_app::refused_steer_queue_id(input.as_str()))
            .and_then(|id| AgentClientMessageIdV1::new(id).ok()))
    }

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

    /// One child Run's part, in whichever parent conversation holds it.
    pub async fn child_result_notice(
        &self,
        operation_id: &OperationIdV1,
    ) -> Result<Option<ChildResultNoticeV1>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT record_json FROM child_result_notices WHERE operation_id = ?1",
        )
        .bind(operation_id.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_child_result_notice", error))?
        .map(|source| {
            serde_json::from_str(&source)
                .map_err(|error| serialization("child result notice", error))
        })
        .transpose()
    }

    /// Replaces each child's part, together: a notice that changes changes
    /// every part in it at once. A part written for another conversation
    /// replaces the child's part in the one before.
    pub async fn put_child_result_notices(
        &self,
        notices: &[ChildResultNoticeV1],
    ) -> Result<(), DomainStoreErrorV1> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))?;
        put_on(&mut tx, notices).await?;
        tx.commit()
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))
    }

    /// Replaces each child's part, together, only while each is still what
    /// its writer read (`None`: no part yet) and no part is put in a queued
    /// notice that has left the queue. A turn that took a notice, or a
    /// person who withdrew one, may have heard parts since, or would never
    /// read one added now; then nothing is written, and the writer reads
    /// again.
    pub async fn replace_child_result_notices(
        &self,
        changes: &[(Option<ChildResultNoticeV1>, ChildResultNoticeV1)],
    ) -> Result<(), DomainStoreErrorV1> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))?;
        for (read, written) in changes {
            if part_on(&mut tx, &written.operation_id).await? != *read
                || !current_on(&mut tx, written).await?
            {
                return Err(DomainStoreErrorV1::IdentityConflict {
                    entity: "child_result_notice",
                    id: written.operation_id.to_string(),
                    reason: "the part changed since it was read".into(),
                });
            }
            if let Some(pending) = &written.pending
                && left_the_queue_on(&mut tx, &written.interaction_session_id, &pending.input_id)
                    .await?
            {
                return Err(DomainStoreErrorV1::IdentityConflict {
                    entity: "child_result_notice",
                    id: written.operation_id.to_string(),
                    reason: "its notice left the queue".into(),
                });
            }
        }
        let written: Vec<_> = changes.iter().map(|(_, written)| written.clone()).collect();
        put_on(&mut tx, &written).await?;
        tx.commit()
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))
    }

    /// Puts back the outcomes these steered notices gave a parent that its
    /// provider dropped when the person stopped the turn. Returns the parts
    /// that wait again.
    pub async fn unhear_child_result_notices(
        &self,
        conversation: &AgentInteractionSessionIdV1,
        dropped: &[AgentClientMessageIdV1],
    ) -> Result<Vec<ChildResultNoticeV1>, DomainStoreErrorV1> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))?;
        let parts = unhear_and_save_on(&mut tx, conversation, dropped).await?;
        tx.commit()
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))?;
        Ok(parts)
    }
}

async fn unhear_and_save_on(
    connection: &mut SqliteConnection,
    conversation: &AgentInteractionSessionIdV1,
    dropped: &[AgentClientMessageIdV1],
) -> Result<Vec<ChildResultNoticeV1>, DomainStoreErrorV1> {
    let parts = unhear_on(connection, conversation, dropped).await?;
    put_on(connection, &parts).await?;
    Ok(parts)
}

/// Undoes the dispatch of a refused start. A notice this version can't read
/// never keeps the refusal itself from being recorded.
pub(crate) async fn refused_on(
    connection: &mut SqliteConnection,
    conversation: &AgentInteractionSessionIdV1,
    refused: &AgentClientMessageIdV1,
) -> Result<(), DomainStoreErrorV1> {
    if conversation_on(connection, conversation).await.is_err() {
        return Ok(());
    }
    unhear_and_save_on(connection, conversation, std::slice::from_ref(refused)).await?;
    Ok(())
}

/// A stopped agent keeps its own queue. Only moved workers can have
/// their unread results handed on before this conversation resumes. What
/// cannot be read proves nothing, and never keeps an agent from stopping.
pub(crate) async fn stopped_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<(), DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    let Ok(unread) = crate::agent_queued_steer::stopped_unread_on(connection, binding).await else {
        return Ok(());
    };
    if unread.is_empty() || conversation_on(connection, session).await.is_err() {
        return Ok(());
    }
    unhear_on(connection, session, &unread).await?;
    Ok(())
}

/// Transfer moved parts now. Return local changes to the caller, which
/// commits them for an interrupt or a refused start.
async fn unhear_on(
    connection: &mut SqliteConnection,
    conversation: &AgentInteractionSessionIdV1,
    dropped: &[AgentClientMessageIdV1],
) -> Result<Vec<ChildResultNoticeV1>, DomainStoreErrorV1> {
    let mut parts = Vec::new();
    for mut part in conversation_on(connection, conversation).await? {
        if part.unhear(dropped) {
            if current_on(connection, &part).await? {
                parts.push(part);
            } else if crate::agent_spawn::validated_receipt_by_operation(
                connection,
                &part.operation_id,
            )
            .await
            .is_ok()
            {
                // An unreadable receipt leaves the part as it is: it names
                // the outcome's ID, and must not keep an agent from stopping.
                transfer_on(connection, &mut part).await?;
                put_on(connection, &[part]).await?;
            }
        }
    }
    Ok(parts)
}

/// The queue and its recipient must agree in the transaction writing the
/// part. A stale writer may have read no earlier part to compare against.
async fn current_on(
    connection: &mut SqliteConnection,
    part: &ChildResultNoticeV1,
) -> Result<bool, DomainStoreErrorV1> {
    let Some(child) = part
        .pending
        .as_ref()
        .or(part.heard_part.as_ref())
        .and_then(|p| p.agent_id.as_ref())
    else {
        return Ok(true);
    };
    let (owner, parent, session): (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT s.agent_id, coalesce(m.parent_id,
             json_extract(r.receipt_json,'$.plan.request.parentAgent.agentId')),
             json_extract(r.receipt_json,'$.plan.request.parent')
         FROM agent_interaction_sessions s
         LEFT JOIN agent_notice_parents m ON m.agent_id=?2 AND m.active=1
         LEFT JOIN agent_spawn_receipts r ON r.operation_id=?3
         WHERE s.interaction_session_id=?1",
    )
    .bind(part.interaction_session_id.as_str())
    .bind(child.as_str())
    .bind(part.operation_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|e| map_sqlx("check_child_recipient", e))?;
    if let Some(parent) = parent {
        return Ok(owner == parent);
    }
    // Older Runs can name only a Session. Use the same owner as delivery
    // when a move back (or removal) has released the last override.
    // Without a single lead there is no evidence this conversation lost it.
    let Some(session) = session else {
        return Ok(true);
    };
    let session =
        serde_json::from_str(&session).map_err(|e| serialization("child parent session", e))?;
    let recorded = crate::session_agents::recorded_agents(connection, &[session]).await?;
    Ok(
        crate::session_agents::sole_lead(recorded.iter().map(|(_, id)| id), Some(child))
            .is_none_or(|lead| lead.as_str() == owner),
    )
}

async fn transfer_on(
    connection: &mut SqliteConnection,
    part: &mut ChildResultNoticeV1,
) -> Result<(), DomainStoreErrorV1> {
    if let Some(pending) = part.pending.take() {
        crate::orchestration::child_transfers::transfer_chat_on(
            connection,
            &part.operation_id,
            &pending,
        )
        .await?;
    }
    Ok(())
}

/// Detach just this Run from the old queue. A turn taking the same input
/// serializes here, so its committed heard marker wins over a move.
pub(crate) async fn detach_on(
    connection: &mut SqliteConnection,
    run: &OperationIdV1,
    previous: Option<(&dure_app::AgentIdV1, &dure_app::AgentIdV1)>,
    now: i64,
    removing: bool,
) -> Result<Option<AgentInteractionSessionIdV1>, DomainStoreErrorV1> {
    let Some(mut part) = part_on(connection, run).await? else {
        return Ok(None);
    };
    let session = part.interaction_session_id.clone();
    // A queued input taken for steering is marked heard before the
    // provider replies. Prepared is not evidence of delivery. On refusal
    // the copy in the fallback queue belongs to this same part.
    let input = part
        .pending
        .as_ref()
        .or(part.heard_part.as_ref())
        .map(|p| p.input_id.clone());
    if let Some(mut input) = input {
        if let Some(effect) =
            crate::agent_timeline::turn_effect_on(connection, &session, &input).await?
        {
            use dure_app::AgentTurnEffectStateV1 as Effect;
            match effect.state {
                // A stopped parent being removed will never attach to settle
                // this claim. A queued steer may already have been taken.
                Effect::Prepared if removing => {
                    if part.pending.is_none() {
                        part.unhear(std::slice::from_ref(&input));
                        if let Some(pending) = &mut part.pending {
                            pending.input_id = input.clone();
                        }
                    }
                }
                Effect::Prepared => {
                    return Err(crate::error::identity_conflict(
                        "child_steer",
                        run.as_str(),
                        "waiting for the provider",
                    ));
                }
                Effect::Failed
                    if !dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref()) =>
                {
                    input = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(
                        input.as_str(),
                    ))
                    .map_err(|e| crate::error::corrupt_identifier("child_steer", e))?;
                    if let Some(pending) = &mut part.pending {
                        pending.input_id = input.clone();
                    }
                }
                _ => part.hear_pending(),
            }
        }
        if part.pending.is_none()
            && crate::agent_queue::receipt_on(connection, &session, &input)
                .await?
                .is_some_and(|r| r.state == dure_app::AgentQueuedTurnStateV1::Queued)
        {
            part.unhear(std::slice::from_ref(&input));
            if let Some(pending) = &mut part.pending {
                pending.input_id = input;
            }
        }
    }
    let pending = part.pending.as_ref().map(|p| p.input_id.clone());
    // Keep the input identity of an accepted steer until a newer outcome
    // replaces it. Stop can still report that this input went unread.
    if pending.is_some() {
        part.heard_part = None;
        transfer_on(connection, &mut part).await?;
    }
    if let Some(marker) = part.heard.as_deref()
        && (marker.starts_with("input_required:") || marker.starts_with("approval_required:"))
    {
        if let Some((child, parent)) = previous {
            sqlx::query(
                "INSERT INTO agent_notice_parents(agent_id,parent_id,active,last_question)
               VALUES(?1,?2,0,?3) ON CONFLICT(agent_id,parent_id) DO UPDATE SET last_question=?3",
            )
            .bind(child.as_str())
            .bind(parent.as_str())
            .bind(marker)
            .execute(&mut *connection)
            .await
            .map_err(|e| map_sqlx("keep_question_receipt", e))?;
        }
        part.heard_part = None;
        part.heard.clone_from(&part.heard_turn);
    }
    put_on(connection, &[part]).await?;
    let Some(pending) = pending else {
        return Ok(None);
    };
    refresh_input_on(connection, &session, &pending, None, now).await?;
    Ok(Some(session))
}

/// A refused steer or a cut turn waits under a second ID. Its saved
/// timeline text is immutable, so splitting it must restore the remaining
/// parts as a live notice before the old queue can be read again.
pub(crate) async fn refresh_input_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
    original: Option<(&AgentClientMessageIdV1, &AgentNoticeV1)>,
    now: i64,
) -> Result<(), DomainStoreErrorV1> {
    if dure_app::refused_steer_original_id(input.as_str()).is_some() {
        let mut remaining = Vec::new();
        let mut missing: BTreeSet<_> = original
            .into_iter()
            .flat_map(|(_, notice)| &notice.parts)
            .filter_map(|p| p.agent_id.as_ref())
            .collect();
        let mut detached = false;
        for mut part in conversation_on(connection, session).await? {
            // A newer outcome can replace the held input without the
            // worker moving. The earlier notice keeps its original words.
            let listed = part
                .pending
                .as_ref()
                .or(part.heard_part.as_ref())
                .and_then(|p| p.agent_id.as_ref())
                .is_some_and(|child| missing.remove(child));
            let held = part.pending.iter().chain(&part.heard_part).find(|held| {
                &held.input_id == input || original.is_some_and(|(id, _)| &held.input_id == id)
            });
            if !listed && held.is_none() {
                continue;
            }
            let current = current_on(connection, &part).await?;
            detached |= !current;
            let Some(held) = held else { continue };
            let id = held.input_id.clone();
            if !part.unhear(&[id]) {
                continue;
            }
            if current {
                if let Some(pending) = &mut part.pending {
                    pending.input_id = input.clone();
                }
                remaining.push(part);
            } else {
                transfer_on(connection, &mut part).await?;
                put_on(connection, &[part]).await?;
            }
        }
        // An absent input alone proves nothing. Only split the frozen
        // notice if a route, transfer or removal took a worker away.
        if original.is_some() && !detached {
            for child in missing {
                if detached_on(connection, session, child).await? {
                    detached = true;
                    break;
                }
            }
            if !detached {
                return Ok(());
            }
        }
        put_on(connection, &remaining).await?;
    }
    if held_by_on(connection, session, input).await?.is_empty()
        && let Some(row) = crate::agent_queue::receipt_on(connection, session, input).await?
        && row.state == dure_app::AgentQueuedTurnStateV1::Queued
    {
        let binding = crate::agent_timeline::required_binding(connection, session).await?;
        crate::agent_queue::record_state_on(
            connection,
            &binding,
            &row.intent,
            dure_app::AgentQueuedTurnStateV1::Canceled,
            now,
        )
        .await?;
    }
    Ok(())
}

async fn detached_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    child: &dure_app::AgentIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    use crate::agent_runtime_close::REMOVAL_OWNS_CLOSE;
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS(
            SELECT 1 FROM agent_interaction_sessions s
            JOIN agent_notice_parents m ON m.agent_id=?1 AND m.active=1
            WHERE s.interaction_session_id=?2 AND m.parent_id<>s.agent_id
            UNION ALL
            SELECT 1 FROM agent_spawn_receipts r
            JOIN child_result_notices n USING(operation_id)
            WHERE r.planned_agent_id=?1 AND (n.interaction_session_id<>?2 OR EXISTS(
                SELECT 1 FROM child_result_terminal_deliveries d
                WHERE d.operation_id=r.operation_id AND d.generation>0))
            UNION ALL
            SELECT 1 FROM agent_interaction_sessions s
            JOIN agent_runtime_closes closes ON closes.agent_id=s.agent_id
            WHERE s.interaction_session_id=?2 AND closes.state='stopped' AND {REMOVAL_OWNS_CLOSE})"
    )))
    .bind(child.as_str())
    .bind(session.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("check_detached_child_notice", error))
}

async fn part_on(
    connection: &mut SqliteConnection,
    operation_id: &OperationIdV1,
) -> Result<Option<ChildResultNoticeV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM child_result_notices WHERE operation_id = ?1",
    )
    .bind(operation_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_child_result_notice", error))?
    .map(|source| {
        serde_json::from_str(&source).map_err(|error| serialization("child result notice", error))
    })
    .transpose()
}

async fn conversation_on(
    connection: &mut SqliteConnection,
    conversation: &AgentInteractionSessionIdV1,
) -> Result<Vec<ChildResultNoticeV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM child_result_notices WHERE interaction_session_id = ?1 \
         ORDER BY operation_id",
    )
    .bind(conversation.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_child_result_notices", error))?
    .iter()
    .map(|source| {
        serde_json::from_str(source).map_err(|error| serialization("child result notice", error))
    })
    .collect()
}

async fn put_on(
    connection: &mut SqliteConnection,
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
    for (notice, record) in notices.iter().zip(rows) {
        sqlx::query(
            "INSERT INTO child_result_notices (operation_id, interaction_session_id, record_json) \
             VALUES (?1, ?2, ?3) ON CONFLICT(operation_id) DO UPDATE SET \
             interaction_session_id = excluded.interaction_session_id, record_json = excluded.record_json",
        )
        .bind(notice.operation_id.as_str())
        .bind(notice.interaction_session_id.as_str())
        .bind(record)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("write_child_result_notices", error))?;
    }
    Ok(())
}

/// Whether this input was queued and a turn took it or it was withdrawn
/// since. Input that was never queued, such as a steer, has not.
async fn left_the_queue_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    Ok(sqlx::query_scalar::<_, String>(
        "SELECT state FROM agent_queued_turns WHERE interaction_session_id = ?1 \
         AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(input.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_queued_turn", error))?
    .is_some_and(|state| state != "queued"))
}

/// The parts whose outcomes wait in one input of the conversation: Dure's
/// notice, when there are any.
async fn held_by_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
) -> Result<Vec<ChildResultNoticeV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM child_result_notices WHERE interaction_session_id = ?1 \
         AND json_extract(record_json, '$.pending.inputId') = ?2 ORDER BY operation_id",
    )
    .bind(session.as_str())
    .bind(input.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_child_result_notices", error))?
    .iter()
    .map(|source| {
        serde_json::from_str(source).map_err(|error| serialization("child result notice", error))
    })
    .collect()
}

/// The row a turn's input is in its timeline: Dure's notice when the input
/// holds children's outcomes, and otherwise the person's message.
pub(crate) async fn input_body_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
) -> Result<AgentTimelineItemBodyV1, DomainStoreErrorV1> {
    let rendered = read_notice_on(
        connection,
        &intent.interaction_session_id,
        &intent.client_message_id,
    )
    .await?;
    Ok(match rendered {
        Some((notice, _)) => AgentTimelineItemBodyV1::Notice {
            notice,
            markdown: intent.input.clone(),
        },
        None => AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: intent.input.clone(),
        },
    })
}

/// A queued notice is taken into a turn: what it says is rendered from the
/// outcomes that wait in it now, which are heard, in the dispatch's own
/// transaction. `None` for an input that holds none.
pub(crate) async fn take_notice_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
) -> Result<Option<(AgentNoticeV1, String)>, DomainStoreErrorV1> {
    let mut parts = held_by_on(connection, session, input).await?;
    let rendered = child_results_notice(&parts.iter().collect::<Vec<_>>());
    if rendered.is_some() {
        for part in &mut parts {
            part.hear_pending();
        }
        put_on(connection, &parts).await?;
    } else {
        return Ok(
            crate::child_result_refused::read_on(connection, session, input)
                .await?
                .and_then(|read| read.notice),
        );
    }
    Ok(rendered)
}

/// A person withdraws a queued notice: what waits in it is heard, and is not
/// sent again. A revision that is no longer the notice's refuses it, so a
/// notice that changed since the person saw it is not withdrawn unseen.
pub(crate) async fn withdraw_notice_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
    revision: Option<&str>,
) -> Result<(), DomainStoreErrorV1> {
    let mut parts = held_by_on(connection, session, input).await?;
    let refused = if parts.is_empty() {
        crate::child_result_refused::read_on(connection, session, input).await?
    } else {
        None
    };
    let pruned = refused.as_ref().is_some_and(|read| read.notice.is_none());
    let current = child_results_notice(&parts.iter().collect::<Vec<_>>())
        .or_else(|| refused.and_then(|read| read.notice))
        .map(|(notice, _)| notice.revision);
    if let Some(revision) = revision
        && current.as_deref() != Some(revision)
        && !pruned
    {
        return Err(DomainStoreErrorV1::IdentityConflict {
            entity: "agent_notice",
            id: input.to_string(),
            reason: "the notice changed since that revision".into(),
        });
    }
    for part in &mut parts {
        part.hear_pending();
    }
    put_on(connection, &parts).await
}

/// A queued input as it reads now: Dure's notice says what waits in it, as
/// the outcomes that wait in it render, and any other input what it was
/// queued with. Every record and receipt of queued input is written or read
/// through this, so none keeps words of a notice's own.
pub(crate) async fn as_it_reads_on(
    connection: &mut SqliteConnection,
    mut intent: AgentStartTurnIntentV1,
) -> Result<AgentStartTurnIntentV1, DomainStoreErrorV1> {
    let rendered = read_notice_on(
        connection,
        &intent.interaction_session_id,
        &intent.client_message_id,
    )
    .await?;
    if let Some((_, text)) = rendered {
        intent.input = text;
    }
    Ok(intent)
}

async fn read_notice_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
) -> Result<Option<(AgentNoticeV1, String)>, DomainStoreErrorV1> {
    let parts = held_by_on(connection, session, input).await?;
    match child_results_notice(&parts.iter().collect::<Vec<_>>()) {
        Some(rendered) => Ok(Some(rendered)),
        None => Ok(
            crate::child_result_refused::read_on(connection, session, input)
                .await?
                .and_then(|read| read.notice),
        ),
    }
}

/// The notices that wait in the conversation's queue, by input, each with
/// what it says now.
pub(crate) async fn waiting_notices_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
) -> Result<BTreeMap<AgentClientMessageIdV1, (AgentNoticeV1, String)>, DomainStoreErrorV1> {
    let parts: Vec<ChildResultNoticeV1> = sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM child_result_notices WHERE interaction_session_id = ?1 \
         AND json_extract(record_json, '$.pending') IS NOT NULL ORDER BY operation_id",
    )
    .bind(session.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_child_result_notices", error))?
    .iter()
    .map(|source| {
        serde_json::from_str(source).map_err(|error| serialization("child result notice", error))
    })
    .collect::<Result<_, _>>()?;
    let mut by_input: BTreeMap<AgentClientMessageIdV1, Vec<&ChildResultNoticeV1>> = BTreeMap::new();
    for part in &parts {
        if let Some(pending) = &part.pending {
            by_input
                .entry(pending.input_id.clone())
                .or_default()
                .push(part);
        }
    }
    Ok(by_input
        .into_iter()
        .filter_map(|(input, parts)| Some((input, child_results_notice(&parts)?)))
        .collect())
}

/// Dure's own notice records for user messages in a provider transcript page
/// (`items`), keyed by `provider_message_id`. Matches strictly by the
/// `(provider_id, provider_conversation_ref)` and Dure's recorded
/// `provider_message_id -> client_message_id -> Notice` lineage — never by
/// message text — so a person's message with identical text stays a user
/// message, and a missing record stays a plain message (#2236).
pub(crate) async fn resolve_history_notices_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    items: &[AgentTimelineItemDraftV1],
) -> Result<BTreeMap<AgentProviderMessageIdV1, AgentNoticeV1>, DomainStoreErrorV1> {
    let Some(conversation_ref) = binding.provider_conversation_ref.as_deref() else {
        return Ok(BTreeMap::new());
    };
    let candidate_ids: BTreeSet<&str> = items
        .iter()
        .filter(|item| {
            matches!(
                item.body,
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    ..
                }
            )
        })
        .filter_map(|item| {
            item.provider_message_id
                .as_ref()
                .map(AgentProviderMessageIdV1::as_str)
        })
        .collect();
    if candidate_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let ids_json = serde_json::to_string(&candidate_ids.into_iter().collect::<Vec<_>>())
        .map_err(|error| serialization("history_notice_ids", error))?;
    let rows = sqlx::query(
        r#"
        SELECT ev.provider_message_id, nr.body_json
        FROM agent_interaction_sessions AS s
        JOIN agent_timeline_rows AS ev
          ON ev.interaction_session_id = s.interaction_session_id
         AND ev.provider_message_id IS NOT NULL
         AND ev.client_message_id IS NOT NULL
        JOIN agent_timeline_rows AS nr
          ON nr.interaction_session_id = ev.interaction_session_id
         AND nr.client_message_id = ev.client_message_id
         AND json_extract(nr.body_json, '$.type') = 'notice'
        WHERE s.provider_id = ?1
          AND s.provider_conversation_ref = ?2
          AND ev.provider_message_id IN (SELECT value FROM json_each(?3))
        ORDER BY nr.created_at_ms DESC, nr.sequence DESC
        "#,
    )
    .bind(binding.provider_id.as_str())
    .bind(conversation_ref)
    .bind(&ids_json)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_history_notices", error))?;
    let mut resolved = BTreeMap::new();
    for row in rows {
        let raw_id: String = row
            .try_get("provider_message_id")
            .map_err(|error| map_sqlx("read_history_notices", error))?;
        let Ok(provider_message_id) = AgentProviderMessageIdV1::new(raw_id) else {
            continue;
        };
        if resolved.contains_key(&provider_message_id) {
            continue;
        }
        let body_json: String = row
            .try_get("body_json")
            .map_err(|error| map_sqlx("read_history_notices", error))?;
        let Ok(AgentTimelineItemBodyV1::Notice { notice, .. }) =
            serde_json::from_str::<AgentTimelineItemBodyV1>(&body_json)
        else {
            continue;
        };
        if notice.validate_written().is_ok() {
            resolved.insert(provider_message_id, notice);
        }
    }
    Ok(resolved)
}

/// Projects a transcript history item as Dure's `Notice` row when its
/// `provider_message_id` matches a recorded notice in `notices`.
pub(crate) fn apply_recorded_notice(
    item: &AgentTimelineItemDraftV1,
    notices: &BTreeMap<AgentProviderMessageIdV1, AgentNoticeV1>,
) -> AgentTimelineItemDraftV1 {
    if let (
        Some(provider_message_id),
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown,
        },
    ) = (&item.provider_message_id, &item.body)
        && let Some(notice) = notices.get(provider_message_id)
    {
        let mut rebuilt = item.clone();
        rebuilt.body = AgentTimelineItemBodyV1::Notice {
            notice: notice.clone(),
            markdown: markdown.clone(),
        };
        return rebuilt;
    }
    item.clone()
}
