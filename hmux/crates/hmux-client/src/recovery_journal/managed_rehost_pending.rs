//! Pending managed rehost operations and their deterministic expiry.
//!
//! A reserved `managed_rehost_exact_fence_v1` record fails closed for every
//! reader: resolution reports `hmux_managed_rehost_retry_required` until the
//! operation completes. The client that reserved it normally finishes it in
//! the same process. When that process dies, or when continuation refuses
//! deterministically (after a host reboot the exact source Host's process
//! evidence can no longer be proven), nothing else owns the record: journal GC
//! retires only completed records and protects every pending source. The
//! source then stays unattachable forever (hebbianai/dure#309).
//!
//! This module gives a supervisor the two primitives it needs. Listing exposes
//! every pending rehost with whether it recorded progress past admission and
//! the conversation it resumes. Expiry removes one reserved record. After a
//! refused resumption it does so only when the record itself proves that
//! nothing destructive happened: no source stop receipt, no replacement
//! receipt and no resume checkpoint. When the conversation went on in another
//! session, a recorded source stop is no reason to keep it either (#2958):
//! the operation could only start a second writer of that conversation, or
//! take it from its writer once that one ends. Its replacement must still be
//! unknown to the managed create ledger, because reserving one there claims
//! the conversation before any receipt is journaled. The source then resolves
//! to `not_found` again and the operation identity is free for a fresh
//! admission. Any other operation that recorded progress can only be finished
//! by reconciliation.
//!
//! Listing also exposes every rehost that ran to its receipt and is still
//! journaled, so a supervisor can publish one whose client ended before it
//! told the store, and every edge a completed rehost made, so it can tell a
//! session's predecessors from the sessions it was not rehosted from (#2958).

use super::*;
use std::collections::BTreeMap;

use hmux_runtime_contract::{
    ManagedCreateReconcileRequest, ManagedRehostReconcileRequest, ProviderConversationIdentitySeed,
};
use managed_create_ledger::ManagedCreateReconcileLedgerState;
use managed_rehost_observation::{prepared_identity, with_recovery_directory};

#[cfg(test)]
mod tests;

/// One reserved managed rehost operation, read from its journal record.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingManagedRehostOperation {
    pub operation_id: String,
    pub source_session_id: String,
    pub source_workspace_id: String,
    pub created_unix_ms: u64,
    /// The operation recorded progress past admission: a source stop receipt,
    /// a replacement receipt or a resume checkpoint. Its destructive boundary
    /// may have been crossed, so only reconciliation may finish it.
    pub progress_checkpointed: bool,
    /// The provider conversation its replacement resumes, when the journaled
    /// payload names a valid one.
    pub conversation: Option<ProviderConversationIdentitySeed>,
}

impl PendingManagedRehostOperation {
    /// The exact identity reconciliation and expiry take for this operation.
    pub fn reconcile_request(&self) -> Result<ManagedRehostReconcileRequest, String> {
        ManagedRehostReconcileRequest::by_operation_identity(
            &self.operation_id,
            &self.source_session_id,
            &self.source_workspace_id,
        )
        .map_err(|error| format!("hmux_recovery_journal_invalid: {error}"))
    }

    /// Time since the reservation was admitted; zero when the clock moved back.
    #[must_use]
    pub fn age(&self, now_unix_ms: u64) -> Duration {
        Duration::from_millis(now_unix_ms.saturating_sub(self.created_unix_ms))
    }
}

/// One managed rehost operation that ran to its receipt, read from its
/// journal record. Journal GC retires it after a week at the earliest.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletedManagedRehostOperation {
    pub operation_id: String,
    pub source_session_id: String,
    pub source_workspace_id: String,
    pub created_unix_ms: u64,
    /// When it completed; records from before completions kept their time
    /// have none.
    pub completed_unix_ms: Option<u64>,
    /// The provider conversation its replacement resumes, when the journaled
    /// payload names a valid one.
    pub conversation: Option<ProviderConversationIdentitySeed>,
}

impl CompletedManagedRehostOperation {
    /// Time since it completed, or since its admission when the record kept
    /// no completion time; zero when the clock moved back.
    #[must_use]
    pub fn age(&self, now_unix_ms: u64) -> Duration {
        let since = self.completed_unix_ms.unwrap_or(self.created_unix_ms);
        Duration::from_millis(now_unix_ms.saturating_sub(since))
    }
}

/// The session one completed managed rehost stopped, and the one it created.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedRehostEdge {
    pub source_session_id: String,
    pub source_workspace_id: String,
    pub target_session_id: String,
    pub target_workspace_id: String,
}

/// Every completed managed rehost edge one discovery root knows of: those in
/// the permanent successor index, which journal GC never outruns, and
/// completions it has not indexed yet. A read transaction under the shared
/// admission lock; a missing journal has none.
pub fn managed_rehost_edges(discovery_root: &Path) -> Result<Vec<ManagedRehostEdge>, String> {
    let directory = discovery_root.join(".recovery");
    match fs::symlink_metadata(&directory) {
        Ok(_) => validate_existing_private_directory(&directory)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("hmux_recovery_journal_invalid: directory is unreadable".into()),
    }
    let file = open_private_lock(&directory.join(ADMISSION_LOCK_NAME))?;
    FileExt::lock_shared(&file)
        .map_err(|_| "hmux_recovery_journal_failed: read admission lock failed".to_string())?;
    let _admission = RecoveryLock { file };
    let mut edges = BTreeMap::new();
    for resolution in super::managed_rehost_successor_index::edges(&directory)? {
        let (source, target) = (
            resolution.source_generation(),
            resolution.current_generation(),
        );
        let edge = ManagedRehostEdge {
            source_session_id: source.session_id().to_owned(),
            source_workspace_id: source.workspace_id().to_owned(),
            target_session_id: target.session_id().to_owned(),
            target_workspace_id: target.workspace_id().to_owned(),
        };
        let key = (
            edge.source_workspace_id.clone(),
            edge.source_session_id.clone(),
        );
        edges.insert(key, edge);
    }
    for entry in scan_journal(&directory, true)? {
        let Some(record) = entry.record else { continue };
        if record.action != MANAGED_REHOST_RECOVERY_ACTION {
            continue;
        }
        let RecoveryRecordState::Completed {
            target_session_id,
            target_workspace_id,
            outcome,
            ..
        } = record.state
        else {
            continue;
        };
        if outcome != "rehosted" {
            continue;
        }
        let key = (
            record.source_workspace_id.clone(),
            record.source_session_id.clone(),
        );
        edges.entry(key).or_insert(ManagedRehostEdge {
            source_session_id: record.source_session_id,
            source_workspace_id: record.source_workspace_id,
            target_session_id,
            target_workspace_id,
        });
    }
    Ok(edges.into_values().collect())
}

/// Every journaled managed rehost in one discovery root, each list oldest
/// first. A completion that refused its precondition is in neither.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ManagedRehostOperations {
    pub pending: Vec<PendingManagedRehostOperation>,
    pub completed: Vec<CompletedManagedRehostOperation>,
}

/// Why a supervisor retires a reserved operation, which decides what the
/// record may already have done.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedRehostExpiryCause {
    /// Resuming it was refused. Only a record that proves nothing destructive
    /// happened goes.
    Refused,
    /// Its conversation went on in another session: one writes it now, or was
    /// bound to it after the source. A record whose only progress is its
    /// source stop goes too, while the managed create ledger has never seen
    /// its replacement. One that reserved or created a replacement, or has a
    /// resume checkpoint, stays.
    ConversationWentOn,
    /// The Agent it restarts was stopped after it was admitted. The same
    /// records go as for `ConversationWentOn`.
    AgentStopped,
}

/// Outcome of one expiry attempt. Only `Expired` changed the journal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagedRehostExpiry {
    /// The reserved record and its operation lock were removed.
    Expired,
    /// Another process holds the operation lock and owns the outcome.
    Busy,
    /// No reserved record exists for this operation: it is absent or completed.
    NotPending,
    /// The operation recorded progress that its cause may not forfeit; only
    /// reconciliation may finish it.
    ProgressCheckpointed,
    /// The reservation is younger than the caller's minimum age.
    TooRecent,
}

/// List every reserved managed rehost operation in one discovery root.
pub fn pending_managed_rehost_operations(
    discovery_root: &Path,
) -> Result<Vec<PendingManagedRehostOperation>, String> {
    managed_rehost_operations(discovery_root).map(|operations| operations.pending)
}

/// List every reserved managed rehost operation in one discovery root, and
/// every one that ran to its receipt.
///
/// This is a read transaction under the shared admission lock, like latest
/// successor resolution: concurrent readers proceed, writers wait until the
/// scan finishes. A missing journal is empty.
pub fn managed_rehost_operations(discovery_root: &Path) -> Result<ManagedRehostOperations, String> {
    let directory = discovery_root.join(".recovery");
    match fs::symlink_metadata(&directory) {
        Ok(_) => validate_existing_private_directory(&directory)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManagedRehostOperations::default());
        }
        Err(_) => return Err("hmux_recovery_journal_invalid: directory is unreadable".into()),
    }
    let file = open_private_lock(&directory.join(ADMISSION_LOCK_NAME))?;
    FileExt::lock_shared(&file)
        .map_err(|_| "hmux_recovery_journal_failed: read admission lock failed".to_string())?;
    let _admission = RecoveryLock { file };
    let mut pending = Vec::new();
    let mut completed = Vec::new();
    for entry in scan_journal(&directory, true)? {
        let Some(record) = entry.record else { continue };
        if record.action != MANAGED_REHOST_RECOVERY_ACTION {
            continue;
        }
        let (resume_checkpoint, operation_checkpoint) = match &record.state {
            RecoveryRecordState::Reserved {
                resume_checkpoint,
                operation_checkpoint,
            } => (resume_checkpoint, operation_checkpoint),
            RecoveryRecordState::Completed {
                outcome,
                operation_checkpoint,
                completed_unix_ms,
                ..
            } => {
                if outcome == "rehosted" {
                    completed.push(CompletedManagedRehostOperation {
                        operation_id: rehost_operation_id(&record),
                        conversation: journaled_conversation(operation_checkpoint.as_ref()),
                        completed_unix_ms: *completed_unix_ms,
                        source_session_id: record.source_session_id,
                        source_workspace_id: record.source_workspace_id,
                        created_unix_ms: record.created_unix_ms,
                    });
                }
                continue;
            }
        };
        pending.push(PendingManagedRehostOperation {
            operation_id: rehost_operation_id(&record),
            progress_checkpointed: progress_checkpointed(
                resume_checkpoint.as_ref(),
                operation_checkpoint.as_ref(),
            ),
            conversation: journaled_conversation(operation_checkpoint.as_ref()),
            source_session_id: record.source_session_id,
            source_workspace_id: record.source_workspace_id,
            created_unix_ms: record.created_unix_ms,
        });
    }
    pending.sort_by(|left, right| {
        left.created_unix_ms
            .cmp(&right.created_unix_ms)
            .then_with(|| left.operation_id.cmp(&right.operation_id))
    });
    completed.sort_by(|left, right| {
        left.created_unix_ms
            .cmp(&right.created_unix_ms)
            .then_with(|| left.operation_id.cmp(&right.operation_id))
    });
    Ok(ManagedRehostOperations { pending, completed })
}

/// Retire one reserved managed rehost operation whose progress `cause` may
/// forfeit.
///
/// The record is removed under the journal admission lock while holding its
/// operation lock non-blockingly, exactly like completion acknowledgement. A
/// held operation lock, progress the cause may not forfeit or a reservation
/// younger than `minimum_age` leaves the journal untouched. After a refusal,
/// callers should attempt reconciliation first: a resumable operation
/// finishes with its receipt, and only a refused one is worth forfeiting.
pub fn expire_pending_managed_rehost(
    discovery_root: &Path,
    request: &ManagedRehostReconcileRequest,
    minimum_age: Duration,
    cause: ManagedRehostExpiryCause,
) -> Result<ManagedRehostExpiry, String> {
    expire_pending_managed_rehost_at(discovery_root, request, minimum_age, cause, unix_time_ms())
}

fn expire_pending_managed_rehost_at(
    discovery_root: &Path,
    request: &ManagedRehostReconcileRequest,
    minimum_age: Duration,
    cause: ManagedRehostExpiryCause,
    now_unix_ms: u64,
) -> Result<ManagedRehostExpiry, String> {
    request
        .validate()
        .map_err(|error| format!("hmux_recovery_journal_invalid: {error}"))?;
    with_recovery_directory(discovery_root, |directory| {
        let identity = prepared_identity(request);
        let operation_digest = digest(&identity.recovery_id);
        let record_path = directory.join(format!("operation_{operation_digest}.json"));
        if !private_path_exists(&record_path)? {
            return Ok(ManagedRehostExpiry::NotPending);
        }
        let lock_path = directory.join(format!("operation_{operation_digest}.lock"));
        let Some(lock) = RecoveryLock::try_acquire_for_maintenance(open_private_lock(&lock_path)?)?
        else {
            return Ok(ManagedRehostExpiry::Busy);
        };
        let record = read_record(&record_path)?;
        validate_prepared_record(&record, &identity, None)?;
        let RecoveryRecordState::Reserved {
            resume_checkpoint,
            operation_checkpoint,
        } = &record.state
        else {
            return Ok(ManagedRehostExpiry::NotPending);
        };
        let forfeitable = match cause {
            ManagedRehostExpiryCause::Refused => {
                !progress_checkpointed(resume_checkpoint.as_ref(), operation_checkpoint.as_ref())
            }
            ManagedRehostExpiryCause::ConversationWentOn
            | ManagedRehostExpiryCause::AgentStopped => match operation_checkpoint {
                _ if resume_checkpoint.is_some() => false,
                None => true,
                Some(checkpoint) => {
                    checkpoint.replacement_receipt.is_none()
                        && replacement_never_reserved(discovery_root, checkpoint)
                }
            },
        };
        if !forfeitable {
            return Ok(ManagedRehostExpiry::ProgressCheckpointed);
        }
        if !old_enough(now_unix_ms, record.created_unix_ms, minimum_age) {
            return Ok(ManagedRehostExpiry::TooRecent);
        }
        transactional_remove_record(directory, &record_path, &operation_digest)?;
        remove_opened_file(directory, &lock_path, &lock.file)?;
        drop(lock);
        Ok(ManagedRehostExpiry::Expired)
    })
    .map(|expiry| expiry.unwrap_or(ManagedRehostExpiry::NotPending))
}

/// Whether the managed create ledger has no record of the journaled
/// replacement. Continuation reserves it there, claiming the conversation,
/// right after the source stop and before it launches; only the launch's
/// receipt is journaled. A payload this reader can't decode, or a ledger it
/// can't read, counts as reserved.
fn replacement_never_reserved(
    discovery_root: &Path,
    checkpoint: &RecoveryOperationCheckpoint,
) -> bool {
    #[derive(Deserialize)]
    struct Payload {
        replacement: Replacement,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Replacement {
        idempotency_key: String,
        session_id: String,
        workspace_id: String,
    }
    let Ok(Payload { replacement }) = serde_json::from_str(&checkpoint.canonical_payload) else {
        return false;
    };
    let Ok(target) = ManagedCreateReconcileRequest::new(
        replacement.idempotency_key,
        replacement.session_id,
        replacement.workspace_id,
    ) else {
        return false;
    };
    matches!(
        managed_create_ledger::reconcile_identity(discovery_root, &target),
        Ok(ManagedCreateReconcileLedgerState::NotFound)
    )
}

/// The conversation the journaled replacement resumes. A payload that names
/// none, or one this reader can't decode, is `None`.
fn journaled_conversation(
    checkpoint: Option<&RecoveryOperationCheckpoint>,
) -> Option<ProviderConversationIdentitySeed> {
    #[derive(Deserialize)]
    struct Payload {
        replacement: Replacement,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Replacement {
        conversation_identity: Option<ProviderConversationIdentitySeed>,
    }
    let payload: Payload = serde_json::from_str(&checkpoint?.canonical_payload).ok()?;
    let conversation = payload.replacement.conversation_identity?;
    conversation.validate().ok()?;
    Some(conversation)
}

fn progress_checkpointed(
    resume_checkpoint: Option<&RecoveryResumeCheckpoint>,
    operation_checkpoint: Option<&RecoveryOperationCheckpoint>,
) -> bool {
    resume_checkpoint.is_some()
        || operation_checkpoint.is_some_and(|checkpoint| {
            checkpoint.source_stop_receipt.is_some() || checkpoint.replacement_receipt.is_some()
        })
}
