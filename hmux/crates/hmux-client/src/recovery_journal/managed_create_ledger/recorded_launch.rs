//! The latest launch recorded for a session, or for a conversation: what a new
//! session that goes on with the conversation starts from (#4526).

use super::*;

/// One recorded launch that has a rehost recipe.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedRecordedLaunch {
    pub recipe: ManagedRehostSourceRecipe,
    pub created_unix_ms: u64,
    /// Whether its session may still start or run. False only on the proof of
    /// its end that also releases its conversation.
    pub may_run: bool,
}

/// The launch a create of this exact session reaches: its own, or the one of
/// the last session that succeeded it. A successor without a recipe yet has
/// not run, so the launch before it still counts.
pub fn session_recorded_launch(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedRecordedLaunch>, String> {
    refuse_legacy_writer(discovery_root)?;
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(None);
    };
    let Some(record) = read_record(&directory, workspace_id, session_id)? else {
        return Ok(None);
    };
    let source =
        ManagedCreateReconcileRequest::new(&record.idempotency_key, session_id, workspace_id)
            .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let (chain, ended) = match resolve_successor_chain(discovery_root, &source)? {
        ManagedCreateSuccessorChainResolution::NotFound => return Ok(None),
        ManagedCreateSuccessorChainResolution::Completed { chain, .. } => {
            let last = chain.effective();
            let ended = match read_record(&directory, last.workspace_id(), last.session_id())? {
                Some(record) => {
                    conversation_writer_is_released(&record)
                        || completed_conversation_writer_has_exited(discovery_root, &record)?
                }
                None => false,
            };
            (chain, ended)
        }
        ManagedCreateSuccessorChainResolution::Pending { chain }
        | ManagedCreateSuccessorChainResolution::Retiring { chain, .. } => (chain, false),
        ManagedCreateSuccessorChainResolution::UnbornSuccessor { chain, .. }
        | ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor { chain, .. } => {
            (chain, true)
        }
    };
    for identity in chain.identities().iter().rev() {
        let (workspace_id, session_id) = (identity.workspace_id(), identity.session_id());
        let Some(record) = read_record(&directory, workspace_id, session_id)? else {
            continue;
        };
        let Some(serialized) = record.canonical_rehost_recipe.as_deref() else {
            continue;
        };
        return Ok(Some(ManagedRecordedLaunch {
            recipe: decode_canonical_rehost_recipe(serialized, workspace_id, session_id)?,
            created_unix_ms: record.created_unix_ms,
            may_run: !ended && identity == chain.effective(),
        }));
    }
    Ok(None)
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
