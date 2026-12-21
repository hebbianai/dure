use std::collections::BTreeMap;

use dure_app::{
    AgentClientMessageIdV1, AgentInteractionSessionIdV1, AgentNoticeV1, AgentStartTurnIntentV1,
    AgentTimelineItemBodyV1, AgentTimelineMessageRoleV1, ChildResultNoticeV1, DomainStoreErrorV1,
    OperationIdV1, child_results_notice,
};
use sqlx::SqliteConnection;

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
            if part_on(&mut tx, &written.operation_id).await? != *read {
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
        let mut parts = conversation_on(&mut tx, conversation).await?;
        parts.retain_mut(|part| part.unhear(dropped));
        put_on(&mut tx, &parts).await?;
        tx.commit()
            .await
            .map_err(|error| map_sqlx("write_child_result_notices", error))?;
        Ok(parts)
    }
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
