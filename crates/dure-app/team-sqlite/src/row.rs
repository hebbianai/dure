//! How the core's records are written in columns and read back.
//!
//! A value is checked as it is read: an id that is no id, or a list that
//! does not decode, is a [`StoreError::Corrupt`] and never a guess.

use dure_team::admission::{Counter, CounterKey, Limit, LimitPlace};
use dure_team::audit::{AuditEntry, AuditRecord, Denial};
use dure_team::conversation::{Conversation, Message};
use dure_team::decision::Decision;
use dure_team::file::{Attachment, Upload};
use dure_team::host::LogEntry;
use dure_team::id::{InvalidToken, PrincipalId, ResourceId};
use dure_team::policy::{RelationRow, SetRef, Subject};
use dure_team::principal::{DeviceFacts, OrganizationFacts, PrincipalFacts};
use dure_team::quote::Quote;
use dure_team::resource::{ResourceRef, Scope};
use rusqlite::Row;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::StoreError;

/// A sequence number, a cursor or a page's size as SQLite holds it. What a
/// caller names may be any number. Past the largest SQLite holds there is
/// nothing, so the largest stands for all of them.
pub(crate) fn bound(number: impl TryInto<i64>) -> i64 {
    number.try_into().unwrap_or(i64::MAX)
}

pub(crate) fn counted(number: i64) -> Result<u64, StoreError> {
    u64::try_from(number).map_err(|why| StoreError::corrupt("number", why))
}

/// A record as the JSON one column holds.
pub(crate) fn json(value: &impl Serialize) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(|why| StoreError::corrupt("record", why))
}

/// The name of a value that is one of a few, as documents spell it.
pub(crate) fn name(value: &impl Serialize) -> Result<String, StoreError> {
    match serde_json::to_value(value) {
        Ok(Value::String(name)) => Ok(name),
        Ok(_) => Err(StoreError::corrupt("name", "not a name")),
        Err(why) => Err(StoreError::corrupt("name", why)),
    }
}

/// The columns that say where a limit is set. A place this build does not
/// know has none: no limit is stored there.
pub(crate) fn limit_place(place: &LimitPlace) -> Option<(&str, &str)> {
    match place {
        LimitPlace::Organization => Some(("", "")),
        LimitPlace::Conversation { id } => Some(("", id.as_str())),
        LimitPlace::Principal { id } => Some((id.as_str(), "")),
        LimitPlace::Unknown => None,
    }
}

/// The columns that say whom and where a counter counts for.
pub(crate) fn counted_for(key: &CounterKey) -> (&str, &str) {
    (
        key.principal.as_ref().map_or("", PrincipalId::as_str),
        key.conversation.as_ref().map_or("", ResourceId::as_str),
    )
}

/// The reason in the first column.
pub(crate) fn denial(row: &Row<'_>) -> Result<Denial, StoreError> {
    let name: String = row.get(0)?;
    Denial::try_from(name).map_err(|why| StoreError::corrupt("denied", why))
}

/// The id in the first column.
pub(crate) fn id<T>(row: &Row<'_>) -> Result<T, StoreError>
where
    T: TryFrom<String, Error = InvalidToken>,
{
    parsed("id", row.get(0)?)
}

fn parsed<T>(column: &'static str, text: String) -> Result<T, StoreError>
where
    T: TryFrom<String, Error = InvalidToken>,
{
    T::try_from(text).map_err(|why| StoreError::corrupt(column, why))
}

pub(crate) fn token<T>(row: &Row<'_>, column: &'static str) -> Result<T, StoreError>
where
    T: TryFrom<String, Error = InvalidToken>,
{
    parsed(column, row.get(column)?)
}

pub(crate) fn maybe_token<T>(row: &Row<'_>, column: &'static str) -> Result<Option<T>, StoreError>
where
    T: TryFrom<String, Error = InvalidToken>,
{
    let text: Option<String> = row.get(column)?;
    text.map(|text| parsed(column, text)).transpose()
}

pub(crate) fn number(row: &Row<'_>, column: &'static str) -> Result<u64, StoreError> {
    let number: i64 = row.get(column)?;
    u64::try_from(number).map_err(|why| StoreError::corrupt(column, why))
}

/// One of a few values, by its name. A name this build does not know is
/// read as that type reads it.
pub(crate) fn named<T: DeserializeOwned>(
    row: &Row<'_>,
    column: &'static str,
) -> Result<T, StoreError> {
    serde_json::from_value(Value::String(row.get(column)?))
        .map_err(|why| StoreError::corrupt(column, why))
}

pub(crate) fn maybe_named<T: DeserializeOwned>(
    row: &Row<'_>,
    column: &'static str,
) -> Result<Option<T>, StoreError> {
    let text: Option<String> = row.get(column)?;
    text.map(|text| {
        serde_json::from_value(Value::String(text)).map_err(|why| StoreError::corrupt(column, why))
    })
    .transpose()
}

pub(crate) fn decoded<T: DeserializeOwned>(
    row: &Row<'_>,
    column: &'static str,
) -> Result<T, StoreError> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text).map_err(|why| StoreError::corrupt(column, why))
}

pub(crate) fn maybe_decoded<T: DeserializeOwned>(
    row: &Row<'_>,
    column: &'static str,
) -> Result<Option<T>, StoreError> {
    let text: Option<String> = row.get(column)?;
    text.map(|text| serde_json::from_str(&text).map_err(|why| StoreError::corrupt(column, why)))
        .transpose()
}

pub(crate) fn organization(row: &Row<'_>) -> Result<OrganizationFacts, StoreError> {
    Ok(OrganizationFacts {
        kind: named(row, "kind")?,
        person: maybe_token(row, "person")?,
    })
}

pub(crate) fn principal(row: &Row<'_>, scope: Scope) -> Result<PrincipalFacts, StoreError> {
    Ok(PrincipalFacts {
        scope,
        kind: token(row, "kind")?,
        standing: named(row, "standing")?,
        owner: maybe_token(row, "owner")?,
        expires_at_ms: row.get("expires_at_ms")?,
    })
}

pub(crate) fn device(row: &Row<'_>) -> Result<DeviceFacts, StoreError> {
    Ok(DeviceFacts {
        principal: token(row, "principal")?,
        standing: named(row, "standing")?,
        expires_at_ms: row.get("expires_at_ms")?,
        keystore: token(row, "keystore")?,
    })
}

pub(crate) fn relation(row: &Row<'_>, scope: &Scope) -> Result<RelationRow, StoreError> {
    let subject = match maybe_token(row, "principal")? {
        Some(id) => Subject::Principal { id },
        None => Subject::Set(SetRef {
            object: ResourceRef::new(
                scope.clone(),
                token(row, "set_kind")?,
                token(row, "set_id")?,
            ),
            role: token(row, "set_role")?,
        }),
    };
    Ok(RelationRow {
        id: token(row, "id")?,
        subject,
        role: token(row, "role")?,
        object: ResourceRef::new(
            scope.clone(),
            token(row, "object_kind")?,
            token(row, "object_id")?,
        ),
        condition: decoded(row, "condition")?,
    })
}

/// The set made by a row: everyone who holds its role on its object.
pub(crate) fn set_of(row: &Row<'_>) -> Result<[String; 3], StoreError> {
    Ok([
        row.get("object_kind")?,
        row.get("object_id")?,
        row.get("role")?,
    ])
}

pub(crate) fn conversation(row: &Row<'_>) -> Result<Conversation, StoreError> {
    let parties = maybe_token(row, "party")?.zip(maybe_token(row, "other_party")?);
    Ok(Conversation {
        id: token(row, "id")?,
        kind: named(row, "kind")?,
        visibility: named(row, "visibility")?,
        name: row.get("name")?,
        parties: parties.map(|(party, other)| [party, other]),
        last_seq: number(row, "last_seq")?,
        purged_through: number(row, "purged_through")?,
    })
}

pub(crate) fn message(row: &Row<'_>) -> Result<Message, StoreError> {
    let thread_root: Option<i64> = row.get("thread_root")?;
    let replaced_by: Option<i64> = row.get("replaced_by")?;
    Ok(Message {
        id: token(row, "id")?,
        conversation: token(row, "conversation")?,
        seq: number(row, "seq")?,
        thread_root: thread_root.map(counted).transpose()?,
        author: token(row, "author")?,
        on_behalf_of: decoded(row, "on_behalf_of")?,
        body: row.get("body")?,
        mentions: decoded(row, "mentions")?,
        client_id: token(row, "client_id")?,
        created_at_ms: row.get("created_at_ms")?,
        edited_at_ms: row.get("edited_at_ms")?,
        deleted_at_ms: row.get("deleted_at_ms")?,
        replies: row.get("replies")?,
        not_delivered: decoded(row, "not_delivered")?,
        reactions: decoded(row, "reactions")?,
        // Read from their own rows, by whoever reads the message
        // ([`crate::upload::with_files`]).
        attachments: Vec::new(),
        ask: maybe_decoded(row, "ask")?,
        answers: maybe_decoded(row, "answers")?,
        replaces: maybe_decoded(row, "replaces")?,
        choices: Vec::new(),
        replaced_by: replaced_by.map(counted).transpose()?,
        device: maybe_token(row, "device")?,
        sent_at_ms: maybe_decoded(row, "sent_at_ms")?,
        signed: maybe_decoded(row, "signed")?,
    })
}

/// A file as a message carries it.
pub(crate) fn attachment(row: &Row<'_>) -> Result<Attachment, StoreError> {
    Ok(Attachment {
        id: token(row, "id")?,
        name: row.get("name")?,
        media_type: row.get("media_type")?,
        bytes: number(row, "bytes")?,
        sha256: row.get("sha256")?,
    })
}

/// A file received for a conversation, and the message that carries it
/// once one does.
pub(crate) fn upload(row: &Row<'_>) -> Result<Upload, StoreError> {
    let attached_to: Option<i64> = row.get("attached_to")?;
    Ok(Upload {
        file: attachment(row)?,
        conversation: token(row, "conversation")?,
        uploader: token(row, "uploader")?,
        member: token(row, "member")?,
        client_id: token(row, "client_id")?,
        created_at_ms: row.get("created_at_ms")?,
        attached_to: attached_to.map(counted).transpose()?,
    })
}

pub(crate) fn decision(row: &Row<'_>) -> Result<Decision, StoreError> {
    Ok(Decision {
        number: number(row, "number")?,
        project: row.get("project")?,
        question: row.get("question")?,
        answer: row.get("answer")?,
        asked_by: token(row, "asked_by")?,
        decided_at_ms: row.get("decided_at_ms")?,
        conversation: token(row, "conversation")?,
        seq: number(row, "seq")?,
    })
}

pub(crate) fn quote(row: &Row<'_>) -> Result<Quote, StoreError> {
    Ok(Quote {
        id: token(row, "id")?,
        conversation: token(row, "conversation")?,
        seq: number(row, "seq")?,
        created_by: token(row, "created_by")?,
        created_at_ms: row.get("created_at_ms")?,
    })
}

pub(crate) fn limit(row: &Row<'_>) -> Result<Limit, StoreError> {
    Ok(Limit {
        max: row.get("max")?,
        window_ms: row.get("window_ms")?,
    })
}

pub(crate) fn counter(row: &Row<'_>) -> Result<Counter, StoreError> {
    Ok(Counter {
        window_start_ms: row.get("window_start_ms")?,
        count: row.get("count")?,
    })
}

pub(crate) fn log_entry(row: &Row<'_>) -> Result<LogEntry, StoreError> {
    Ok(LogEntry {
        seq: number(row, "seq")?,
        at_ms: row.get("at_ms")?,
        happened: decoded(row, "happened")?,
    })
}

pub(crate) fn audit_entry(row: &Row<'_>, scope: &Scope) -> Result<AuditEntry, StoreError> {
    let denied: Option<String> = row.get("denied")?;
    Ok(AuditEntry {
        form: row.get("form")?,
        seq: number(row, "seq")?,
        previous_hash: row.get("previous_hash")?,
        hash: row.get("hash")?,
        record: AuditRecord {
            at_ms: row.get("at_ms")?,
            principal: token(row, "principal")?,
            caller: token(row, "caller")?,
            device: maybe_token(row, "device")?,
            home: maybe_token(row, "home")?,
            for_whom: decoded(row, "for_whom")?,
            action: token(row, "action")?,
            resource: ResourceRef::new(
                scope.clone(),
                token(row, "resource_kind")?,
                token(row, "resource_id")?,
            ),
            denied: denied
                .map(Denial::try_from)
                .transpose()
                .map_err(|why| StoreError::corrupt("denied", why))?,
            about: maybe_token(row, "about")?,
        },
    })
}
