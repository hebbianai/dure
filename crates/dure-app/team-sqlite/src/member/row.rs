//! The membership records, read from their rows.

use dure_team::identity::{EntryHash, Gone, LogEntry, LogHead};
use dure_team::member::{Attempt, Charter, Device, Invite, Join, Person};
use rusqlite::Row;

use crate::error::StoreError;
use crate::row::{decoded, maybe_token, named, number, token};

pub(crate) fn charter(row: &Row<'_>) -> Result<Charter, StoreError> {
    Ok(Charter {
        name: row.get("name")?,
        kind: named(row, "kind")?,
        root: token(row, "root")?,
    })
}

pub(crate) fn person(row: &Row<'_>) -> Result<Person, StoreError> {
    Ok(Person {
        id: token(row, "id")?,
        key: named(row, "key")?,
        handle: token(row, "handle")?,
        display_name: row.get("display_name")?,
        role: token(row, "role")?,
        came: maybe_number(row, "came")?,
        gone: gone(row)?,
        join: join(row)?,
    })
}

fn gone(row: &Row<'_>) -> Result<Option<Gone>, StoreError> {
    let how: Option<String> = row.get("gone")?;
    let Some(how) = how else {
        return Ok(None);
    };
    let seq = number(row, "gone_seq")?;
    match how.as_str() {
        "removed" => Ok(Some(Gone::Removed { seq })),
        "left" => Ok(Some(Gone::Left { seq })),
        other => Err(StoreError::corrupt("gone", other)),
    }
}

/// How a person is gone, as its two columns hold it.
pub(crate) fn gone_columns(gone: Option<Gone>) -> (Option<&'static str>, Option<i64>) {
    match gone {
        None => (None, None),
        Some(Gone::Removed { seq }) => (Some("removed"), Some(crate::row::bound(seq))),
        Some(Gone::Left { seq }) => (Some("left"), Some(crate::row::bound(seq))),
    }
}

fn join(row: &Row<'_>) -> Result<Option<Join>, StoreError> {
    let Some(invite) = maybe_token(row, "join_invite")? else {
        return Ok(None);
    };
    Ok(Some(Join {
        invite,
        commitment: named(row, "join_commitment")?,
        request: decoded(row, "join_request")?,
        answer: maybe_decoded(row, "join_answer")?,
        random: maybe_named(row, "join_random")?,
        left_out: decoded(row, "join_left_out")?,
    }))
}

pub(crate) fn device(row: &Row<'_>) -> Result<Device, StoreError> {
    Ok(Device {
        id: token(row, "id")?,
        principal: token(row, "principal")?,
        key: named(row, "key")?,
        kind: token(row, "kind")?,
        keystore: token(row, "keystore")?,
        added_at_ms: row.get("added_at_ms")?,
        certificate: maybe_decoded(row, "certificate")?,
        uses: number(row, "uses")?,
    })
}

pub(crate) fn invite(row: &Row<'_>) -> Result<Invite, StoreError> {
    let attempt = match maybe_named(row, "attempt_commitment")? {
        None => None,
        Some(commitment) => Some(Attempt {
            commitment,
            principal: token(row, "attempt_principal")?,
            device: token(row, "attempt_device")?,
        }),
    };
    let hellos: i64 = row.get("hellos")?;
    Ok(Invite {
        id: token(row, "id")?,
        statement: decoded(row, "statement")?,
        hellos: u32::try_from(hellos).map_err(|why| StoreError::corrupt("hellos", why))?,
        cancelled: row.get("cancelled")?,
        attempt,
    })
}

pub(crate) fn entry(row: &Row<'_>) -> Result<LogEntry, StoreError> {
    decoded(row, "entry")
}

pub(crate) fn head(row: &Row<'_>) -> Result<LogHead, StoreError> {
    Ok(LogHead {
        seq: number(row, "seq")?,
        hash: named(row, "hash")?,
    })
}

pub(crate) fn hash(row: &Row<'_>) -> Result<EntryHash, StoreError> {
    named(row, "hash")
}

fn maybe_number(row: &Row<'_>, column: &'static str) -> Result<Option<u64>, StoreError> {
    let number: Option<i64> = row.get(column)?;
    number
        .map(|number| u64::try_from(number).map_err(|why| StoreError::corrupt(column, why)))
        .transpose()
}

fn maybe_named<T: serde::de::DeserializeOwned>(
    row: &Row<'_>,
    column: &'static str,
) -> Result<Option<T>, StoreError> {
    let text: Option<String> = row.get(column)?;
    text.map(|text| {
        serde_json::from_value(serde_json::Value::String(text))
            .map_err(|why| StoreError::corrupt(column, why))
    })
    .transpose()
}

fn maybe_decoded<T: serde::de::DeserializeOwned>(
    row: &Row<'_>,
    column: &'static str,
) -> Result<Option<T>, StoreError> {
    let text: Option<String> = row.get(column)?;
    text.map(|text| serde_json::from_str(&text).map_err(|why| StoreError::corrupt(column, why)))
        .transpose()
}
