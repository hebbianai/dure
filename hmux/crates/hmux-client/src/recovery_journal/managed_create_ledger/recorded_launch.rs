//! The latest launch recorded for a session, or for a conversation: what a new
//! session that goes on with the conversation starts from (#4526).

use super::*;

/// One recorded launch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedRecordedLaunch {
    pub recipe: Option<ManagedRehostSourceRecipe>,
    /// When the session that ran last was created.
    pub created_unix_ms: u64,
    /// Whether its session may still start or run: false only on the proof of
    /// its end that also releases its conversation.
    pub may_run: bool,
}

/// The launch a create of this exact session reaches: its own, or the one of
/// the last session that succeeded it.
pub fn session_recorded_launch(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedRecordedLaunch>, String> {
    refuse_legacy_writer(discovery_root)?;
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(None);
    };
    let read = |session_id: &str| read_record(&directory, workspace_id, session_id);
    let Some(record) = read(session_id)? else {
        return Ok(None);
    };
    let source =
        ManagedCreateReconcileRequest::new(&record.idempotency_key, session_id, workspace_id)
            .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let (chain, may_run) = match resolve_successor_chain(discovery_root, &source)? {
        ManagedCreateSuccessorChainResolution::NotFound => return Ok(None),
        ManagedCreateSuccessorChainResolution::Completed { chain, .. } => (chain, None),
        ManagedCreateSuccessorChainResolution::Pending { chain }
        | ManagedCreateSuccessorChainResolution::Retiring { chain, .. } => (chain, Some(true)),
        ManagedCreateSuccessorChainResolution::UnbornSuccessor { chain, .. }
        | ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor { chain, .. } => {
            (chain, Some(false))
        }
    };
    // A successor that was never born has no record; the one before it does.
    let mut last = None;
    for identity in chain.identities().iter().rev() {
        last = read(identity.session_id())?;
        if last.is_some() {
            break;
        }
    }
    let Some(last) = last else {
        return Ok(None);
    };
    // A create reserves the successor before it stops the session. From then
    // on, only that successor's own launch is admitted.
    if let Some(ManagedCreateSuccessorSlotV3::Intent { successor, .. }) = last
        .authority
        .as_ref()
        .map(|authority| &authority.successor)
        && let Some(reserved) = read(successor.session_id())?
    {
        // It has not run yet: turns still count from the launch that has.
        return Ok(Some(ManagedRecordedLaunch {
            created_unix_ms: last.created_unix_ms,
            ..launch_of(&reserved, true)?
        }));
    }
    let may_run = match may_run {
        Some(may_run) => may_run,
        None => {
            !conversation_writer_is_released(&last)
                && !completed_conversation_writer_has_exited(discovery_root, &last)?
        }
    };
    launch_of(&last, may_run).map(Some)
}

fn launch_of(
    record: &ManagedCreateLedgerRecord,
    may_run: bool,
) -> Result<ManagedRecordedLaunch, String> {
    Ok(ManagedRecordedLaunch {
        recipe: record
            .canonical_rehost_recipe
            .as_deref()
            .map(|recipe| {
                decode_canonical_rehost_recipe(recipe, &record.workspace_id, &record.session_id)
            })
            .transpose()?,
        created_unix_ms: record.created_unix_ms,
        may_run,
    })
}

/// The launch of the session that wrote this exact conversation last.
pub fn conversation_recorded_launch(
    discovery_root: &Path,
    identity: &ProviderConversationIdentitySeed,
) -> Result<Option<ManagedRecordedLaunch>, String> {
    refuse_legacy_writer(discovery_root)?;
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(None);
    };
    match last_conversation_writer(discovery_root, &directory, identity)? {
        Some(writer) => {
            session_recorded_launch(discovery_root, &writer.workspace_id, &writer.session_id)
        }
        None => Ok(None),
    }
}

fn read_record(
    directory: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedCreateLedgerRecord>, String> {
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.remove(&record_key) else {
        return Ok(None);
    };
    validate_record(&record, workspace_id, session_id)?;
    Ok(Some(record))
}
