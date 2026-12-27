//! What Dure keeps beside the accounts about the Claude state they share: the
//! manifest, and what an account that is left out last had.

use super::{SharedState, error, extract, read_file, state_value};
use crate::FileGeneration;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const SCHEMA_VERSION: u64 = 1;
pub(super) const MANIFEST_FILE: &str = ".claude-shared-state-v1.json";
pub(super) const LEFT_OUT_FILE: &str = ".claude-shared-state-left-out-v1.json";

#[derive(Default)]
pub(super) struct Manifest {
    pub(super) authority: SharedState,
    pub(super) sources: BTreeSet<String>,
}

/// What each account that is left out last shared with the others.
pub(super) type LeftOut = BTreeMap<String, SharedState>;

type Record = (Map<String, Value>, FileGeneration);

/// Reads one of the records Dure keeps beside the accounts.
fn read_record(account_root: &Path, name: &str) -> Result<Option<Record>, String> {
    let code = "credential_shared_state_storage_untrusted";
    let Some((bytes, version)) = read_file(&account_root.join(name), code)? else {
        return Ok(None);
    };
    if version.mode & 0o077 != 0 {
        return Err(error(code, "record is not owner-only"));
    }
    let Ok(Value::Object(record)) = serde_json::from_slice(&bytes) else {
        return Err(error(code, "record is not a JSON object"));
    };
    // A field this version doesn't know is a later version's, here and in a
    // state, and is left unread.
    if record.get("schemaVersion").and_then(Value::as_u64) != Some(SCHEMA_VERSION) {
        return Err(error(code, "record schema is unsupported"));
    }
    Ok(Some((record, version)))
}

fn recorded_state(value: Option<&Value>) -> Result<SharedState, String> {
    value
        .and_then(Value::as_object)
        .and_then(|state| extract(state).ok())
        .ok_or_else(|| {
            error(
                "credential_shared_state_storage_untrusted",
                "recorded state is invalid",
            )
        })
}

pub(super) fn read_left_out(
    account_root: &Path,
) -> Result<(LeftOut, Option<FileGeneration>), String> {
    let Some((record, version)) = read_record(account_root, LEFT_OUT_FILE)? else {
        return Ok((LeftOut::new(), None));
    };
    let accounts = record.get("accounts").and_then(Value::as_object);
    let left_out = accounts
        .into_iter()
        .flatten()
        .map(|(id, state)| Ok((id.clone(), recorded_state(Some(state))?)))
        .collect::<Result<_, String>>()?;
    Ok((left_out, Some(version)))
}

pub(super) fn read_manifest(
    account_root: &Path,
) -> Result<(Manifest, Option<FileGeneration>), String> {
    let Some((object, version)) = read_record(account_root, MANIFEST_FILE)? else {
        return Ok((Manifest::default(), None));
    };
    let authority = recorded_state(object.get("authority"))?;
    let sources = object
        .get("sources")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            error(
                "credential_shared_state_storage_untrusted",
                "authority sources are invalid",
            )
        })?
        .iter()
        .map(|value| value.as_str().map(ToOwned::to_owned))
        .collect::<Option<BTreeSet<_>>>()
        .ok_or_else(|| {
            error(
                "credential_shared_state_storage_untrusted",
                "authority sources are invalid",
            )
        })?;
    if sources
        .iter()
        .any(|source| source != "default" && !source.starts_with("claude-"))
    {
        return Err(error(
            "credential_shared_state_storage_untrusted",
            "authority source identity is invalid",
        ));
    }
    Ok((Manifest { authority, sources }, Some(version)))
}

pub(super) fn manifest_value(authority: &SharedState, sources: &BTreeSet<String>) -> Value {
    json!({
        "schemaVersion": SCHEMA_VERSION,
        "authority": state_value(authority),
        "sources": sources,
    })
}

pub(super) fn left_out_value(left_out: &LeftOut) -> Value {
    let accounts: Map<String, Value> = left_out
        .iter()
        .map(|(id, state)| (id.clone(), state_value(state)))
        .collect();
    json!({ "schemaVersion": SCHEMA_VERSION, "accounts": accounts })
}
