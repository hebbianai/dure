//! A managed provider can continue past the conversation it was created with
//! (Claude's `/clear`, or a resume that starts a new session id). Its Host
//! verifies that successor; the ledger then records the same generation as the
//! writer of the continued conversation, so no other create can start a
//! second writer of it while this one runs.

use super::*;

/// How a continuation reached the writer claims.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConversationContinuationClaim {
    /// This generation now holds the continued conversation's writer claim.
    Claimed,
    /// It already held it.
    Held,
    /// Another live generation holds it; that claim is kept.
    HeldByAnother {
        workspace_id: String,
        session_id: String,
    },
    /// No create record grants this session a writer claim (a legacy or
    /// standalone session, or one that already released its writer).
    NotManaged,
}

/// Record that the exact managed session `workspace_id`/`session_id` now writes
/// `continued`, the successor its Host verified. The claim stays owned by the
/// session's create record and is released with it when the session exits.
pub fn claim_continued_conversation(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
    continued: &ProviderConversationIdentitySeed,
) -> Result<ConversationContinuationClaim, String> {
    SessionLookupKey::new(workspace_id, session_id)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    continued
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(ConversationContinuationClaim::NotManaged);
    };
    // Admission order: the conversation shard first, then owner records.
    let mut admission = begin_conversation_writer_admission(&directory, continued)?;
    let Some((owner, created)) = live_writer(&directory, workspace_id, session_id)? else {
        return Ok(ConversationContinuationClaim::NotManaged);
    };
    if created == *continued {
        return Ok(ConversationContinuationClaim::Held);
    }
    if let Some(claim) = admission.claim() {
        if claim.owner == owner {
            return Ok(ConversationContinuationClaim::Held);
        }
        let holder = if conversation_writer_owner_is_released(discovery_root, &directory, claim)? {
            conversation_writer_successor_owner(&directory, claim)?
        } else {
            Some(claim.owner.clone())
        };
        if let Some(holder) = holder {
            return Ok(ConversationContinuationClaim::HeldByAnother {
                workspace_id: holder.workspace_id,
                session_id: holder.session_id,
            });
        }
    }
    admission.write_claim(ManagedConversationWriterClaim {
        schema_version: CONTINUED_CONVERSATION_WRITER_SCHEMA_VERSION,
        conversation_identity: continued.clone(),
        owner,
        continued_from: Some(created),
        handoff: None,
    })?;
    Ok(ConversationContinuationClaim::Claimed)
}

/// The writer owner and create-time conversation of a session whose create
/// record still holds its writer claim.
fn live_writer(
    directory: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<
    Option<(
        ManagedConversationWriterOwner,
        ProviderConversationIdentitySeed,
    )>,
    String,
> {
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    if record.workspace_id != workspace_id || record.session_id != session_id {
        return Err(
            "hmux_managed_create_ledger_invalid: continued writer identity changed".to_string(),
        );
    }
    let Some(created) = record.conversation_identity.clone() else {
        return Ok(None);
    };
    if conversation_writer_is_released(record) {
        return Ok(None);
    }
    Ok(Some((
        ManagedConversationWriterOwner {
            workspace_id: record.workspace_id.clone(),
            session_id: record.session_id.clone(),
            idempotency_key: record.idempotency_key.clone(),
            request_digest: record.request_digest.clone(),
        },
        created,
    )))
}
