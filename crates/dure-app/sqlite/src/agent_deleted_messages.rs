//! A message its sender deleted, in the conversation of an agent whose turn
//! took it (#5097).
//!
//! Nothing takes a message back from a turn, and what acts on a conversation
//! reads its rows as they were written: the notice of a cut turn, a
//! recovery, a provider's bridge. So the message's row stays, with its
//! words. The delete adds one row that names the message
//! ([`crate::SqliteDomainStore::say_agent_input_deleted`]), and a client
//! reads the message's own row as that fact, in the message's place and
//! without the words ([`show_on`]). It draws the sentence Work has for a
//! deleted message there.

use std::collections::BTreeMap;

use dure_app::{
    AgentClientMessageIdV1, AgentInteractionBindingV1, AgentInteractionSessionIdV1,
    AgentStartTurnIntentV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
    AgentTimelineItemIdV1, AgentTimelineMessageRoleV1, AgentTimelineRowV1, DomainStoreErrorV1,
};
use sqlx::SqliteConnection;

use crate::SqliteDomainStore;
use crate::agent_timeline::{append_item_on, binding_on, stable_item_id};
use crate::error::{map_sqlx, serialization};

impl SqliteDomainStore {
    /// Says in the agent's conversation that the sender of `original`
    /// deleted it, for each form of it that a turn took: the message
    /// itself, its edits, and a copy of either that a turn took from the
    /// queue. An edit that replaced its words is no delete, and says
    /// nothing.
    ///
    /// It is a write of its own, after the one that withdraws what turns
    /// hold of the message
    /// ([`SqliteDomainStore::withdraw_held_agent_input`]): that one decides
    /// what an agent is given, this one what a person reads. True when a row
    /// was written: the conversation's readers have something new to read.
    pub async fn say_agent_input_deleted(
        &self,
        session: &AgentInteractionSessionIdV1,
        original: &AgentClientMessageIdV1,
        at_ms: i64,
    ) -> Result<bool, DomainStoreErrorV1> {
        let failed = |error| map_sqlx("say_agent_input_deleted", error);
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(failed)?;
        let Some(binding) = binding_on(&mut tx, session).await? else {
            return Ok(false);
        };
        let mut said = false;
        for held in crate::agent_queued_steer::held_on(&mut tx, session, original).await? {
            said |= say_on(&mut tx, &binding, &held.intent, at_ms).await?;
        }
        tx.commit().await.map_err(failed)?;
        Ok(said)
    }
}

/// The message's own row, as a client reads it once the message was deleted:
/// the sentence stands here.
const MESSAGE: &str = "message";
/// The row that said the message's delivery could not be confirmed, as a
/// client reads it then. It draws nothing. A client still reads from it why
/// a turn that the message began ended as failed.
const UNCONFIRMED: &str = "unconfirmed";

/// The row that says the sender of the message `id` deleted it. The delete's
/// own row says only that, at the place in the conversation where it
/// happened, and a client draws nothing for it. `was` names the row that a
/// client reads as this fact instead: [`MESSAGE`] or [`UNCONFIRMED`]. The
/// value is an object so that it can say more later, such as whether the
/// agent was told.
fn deleted(id: &AgentClientMessageIdV1, was: Option<&str>) -> AgentTimelineItemBodyV1 {
    let mut value = serde_json::json!({ "clientMessageId": id.as_str() });
    if let Some(was) = was {
        value[was] = true.into();
    }
    AgentTimelineItemBodyV1::ProviderEvidence {
        namespace: "dure.delivery".into(),
        kind: "deleted".into(),
        value,
    }
}

/// The ID of the one row that says so of `id`. It names the rows that the
/// conversation has now, so rows that began anew since can say it of a
/// message that they show.
fn said_id(
    binding: &AgentInteractionBindingV1,
    id: &AgentClientMessageIdV1,
) -> Result<AgentTimelineItemIdV1, DomainStoreErrorV1> {
    stable_item_id(
        "message-deleted",
        &(&binding.interaction_session_id, &binding.timeline_epoch, id),
    )
}

/// Whether the conversation says that the sender of the message `id`
/// deleted it.
async fn said_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    id: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 AND item_id = ?2)",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(said_id(binding, id)?.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_deleted_agent_message", error))
}

/// Whether `input`, which a turn took under `id`, is not given again: its
/// sender deleted it, or it is Dure's notice of a cut turn with several
/// messages inside it, of which a sender deleted one. Such a notice is one
/// input, and nothing takes a message's words out of what a turn took: what
/// would give it again gives nothing (#3633). What a failed turn offers for
/// sending again and what a recovery gives its agent ask this of each input.
///
/// The notice names no message, so a message is known there by its words,
/// as where a waiting notice is put together again.
pub(crate) async fn holds_deleted_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    id: Option<&str>,
    input: &str,
) -> Result<bool, DomainStoreErrorV1> {
    if let Some(id) = id
        && let Ok(id) = AgentClientMessageIdV1::new(id)
        && said_on(connection, binding, &id).await?
    {
        return Ok(true);
    }
    let given = dure_app::cut_notice_messages(input);
    if given.len() < 2 {
        return Ok(false);
    }
    let given = serde_json::to_string(&given)
        .map_err(|error| serialization("messages of a notice", error))?;
    let sent = sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT client_message_id \
         FROM agent_timeline_rows INDEXED BY agent_timeline_rows_user_messages \
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 \
           AND client_message_id IS NOT NULL \
           AND body_type = 'message' AND json_extract(body_json, '$.role') = 'user' \
           AND json_extract(body_json, '$.markdown') IN (SELECT value FROM json_each(?3))",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(given)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_deleted_agent_message", error))?;
    for id in sent {
        if let Ok(id) = AgentClientMessageIdV1::new(id)
            && said_on(connection, binding, &id).await?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Says in the conversation that the sender of `held`, input a turn took,
/// deleted it: one row at the conversation's end, once. A turn can hold a
/// message before a row shows it: an agent in a cloud is handed a queued
/// message, and its rows are written once the cloud admits the turn. So this
/// does not ask for such a row, and one written later reads as deleted too
/// ([`show_on`]). False where the conversation says so already. False too
/// for Dure's notice of a cut turn with several messages inside it, which is
/// one row: the others stand.
async fn say_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    held: &AgentStartTurnIntentV1,
    at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let id = &held.client_message_id;
    if dure_app::cut_notice_messages(&held.input).len() > 1
        || said_on(connection, binding, id).await?
    {
        return Ok(false);
    }
    append_item_on(
        connection,
        binding,
        &AgentTimelineItemDraftV1 {
            item_id: said_id(binding, id)?,
            // It is about a message, and no row of the turn that took it.
            turn_id: None,
            client_message_id: Some(id.clone()),
            provider_message_id: None,
            body: deleted(id, None),
            created_at_ms: at_ms,
        },
    )
    .await
}

/// Whether the conversation's rows show a message under `id`.
async fn shows_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    id: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_timeline_rows \
         INDEXED BY agent_timeline_rows_user_messages \
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 \
           AND client_message_id = ?3 AND body_type = 'message' \
           AND json_extract(body_json, '$.role') = 'user')",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_deleted_agent_message", error))
}

/// Gives `rows`, a page that a client reads, with each message whose sender
/// deleted it as that fact in its place, without its words. A row under it
/// that says its delivery could not be confirmed reads as the fact too:
/// nothing stands under a deleted message.
///
/// A message given again stands where the turn that took its copy began
/// (`dure_app::input_shown_once`), so it reads as deleted there, and its
/// first row says only that it was deleted: a client draws the sentence
/// once.
pub(crate) async fn show_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    rows: &mut [AgentTimelineRowV1],
) -> Result<(), DomainStoreErrorV1> {
    let mut gone = BTreeMap::new();
    for row in rows {
        let Some(id) = row.item.client_message_id.as_ref() else {
            continue;
        };
        // The message itself, or what a row under it reads as.
        let under = match &row.item.body {
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                ..
            } => None,
            // A cloud's agent says it in words of its own, which no client
            // reads as the cause of a failed turn.
            AgentTimelineItemBodyV1::Error { code, message }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
            {
                Some((message == dure_app::AGENT_INPUT_UNCONFIRMED_WORDS).then_some(UNCONFIRMED))
            }
            _ => continue,
        };
        if !said_once_on(connection, binding, &mut gone, id).await? {
            continue;
        }
        let was = match under {
            Some(under) => under,
            None => {
                let again = given_again_on(connection, binding, &mut gone, id).await?;
                (!again).then_some(MESSAGE)
            }
        };
        row.item.body = deleted(id, was);
    }
    Ok(())
}

/// Whether the deleted message `id` stands where a turn took its copy: the
/// conversation says that the copy was deleted, and shows a row of it.
async fn given_again_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    gone: &mut BTreeMap<String, bool>,
    id: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    // An ID too long for a second one was never given again.
    let Ok(copy) = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(id.as_str()))
    else {
        return Ok(false);
    };
    Ok(said_once_on(connection, binding, gone, &copy).await?
        && shows_on(connection, binding, &copy).await?)
}

/// [`said_on`], read once for each message of a page.
async fn said_once_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    gone: &mut BTreeMap<String, bool>,
    id: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    if let Some(said) = gone.get(id.as_str()) {
        return Ok(*said);
    }
    let said = said_on(connection, binding, id).await?;
    gone.insert(id.to_string(), said);
    Ok(said)
}
