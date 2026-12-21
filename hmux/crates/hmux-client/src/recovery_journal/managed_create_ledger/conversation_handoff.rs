//! A runtime switch ends one managed session and starts another on the same
//! conversation. Its source holds the conversation's writer claim until it
//! stops, and nothing else may take that claim before the switch's target
//! does: the source's claim names the one exact create it hands the
//! conversation to. While that handoff is pending, only the target may take
//! the released claim, and every other create is refused with the holder's
//! name. The handoff lives only until the target takes the claim or the
//! switch ends without it.

use super::request_admission::create_request_digest;
use super::*;
use hmux_runtime_contract::ManagedCreateRequest;

/// The most bytes a handoff's holder or preparer label may take.
const MAX_HOLDER_BYTES: usize = 256;

/// The exact create a claim's owner hands its conversation to, and who holds
/// that handoff, for the refusal others get.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ManagedConversationWriterHandoff {
    pub(super) target: ManagedConversationWriterOwner,
    pub(super) holder: String,
    /// Who prepared it, such as one backend's store: only its preparer ends a
    /// handoff whose holder it can't find.
    pub(super) preparer: String,
}

impl ManagedConversationWriterHandoff {
    pub(super) fn validate(&self, owner: &ManagedConversationWriterOwner) -> Result<(), String> {
        validate_identity(
            &self.target.workspace_id,
            &self.target.session_id,
            &self.target.idempotency_key,
            &self.target.request_digest,
        )?;
        validate_holder(&self.holder)?;
        validate_holder(&self.preparer)?;
        if names_session(owner, &self.target) {
            return Err(
                "hmux_managed_conversation_writer_invalid: a handoff names its own owner"
                    .to_string(),
            );
        }
        Ok(())
    }

    pub(super) fn refusal(
        &self,
        claim: &ManagedConversationWriterClaim,
        source_stopped: bool,
    ) -> ManagedCreateAdmissionError {
        ManagedCreateAdmissionError::ConversationWriterHandoffPending(Box::new(
            ConversationWriterHandoffRefusal {
                provider_id: claim.conversation_identity.provider_id().to_string(),
                holder: self.holder.clone(),
                source_workspace_id: claim.owner.workspace_id.clone(),
                source_session_id: claim.owner.session_id.clone(),
                target_workspace_id: self.target.workspace_id.clone(),
                target_session_id: self.target.session_id.clone(),
                source_stopped,
            },
        ))
    }
}

/// The exact session generation that owns a conversation's writer claim: in
/// the create ledger one workspace and session name exactly one create.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConversationWriterSession {
    workspace_id: String,
    session_id: String,
}

impl ConversationWriterSession {
    pub fn new(workspace_id: &str, session_id: &str) -> Result<Self, String> {
        SessionLookupKey::new(workspace_id, session_id).map_err(|error| {
            format!("hmux_managed_conversation_writer_handoff_invalid: {error}")
        })?;
        Ok(Self {
            workspace_id: workspace_id.to_string(),
            session_id: session_id.to_string(),
        })
    }

    #[must_use]
    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    fn owns(&self, claim: &ManagedConversationWriterClaim) -> bool {
        claim.owner.workspace_id == self.workspace_id && claim.owner.session_id == self.session_id
    }
}

/// What preparing a handoff found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConversationWriterHandoffPreparation {
    /// The source's claim now names the target; nothing else may take it.
    Prepared,
    /// The target already holds the claim.
    Taken,
    /// No managed create holds this conversation, so there is no claim to
    /// hand off.
    Unclaimed,
}

/// Who ends a pending handoff.
#[derive(Clone, Copy, Debug)]
pub enum ConversationWriterHandoffRelease<'a> {
    /// The switch that prepared it ends without its target taking the claim.
    Target(&'a ManagedCreateReconcileRequest),
    /// The exact source generation resumes in its own place, which may end a
    /// handoff only while no target create may have started a process.
    Source(&'a ConversationWriterSession),
}

/// A handoff still pending, as the ledger records it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingConversationWriterHandoff {
    pub conversation: ProviderConversationIdentitySeed,
    pub source: ManagedCreateReconcileRequest,
    pub target: ManagedCreateReconcileRequest,
    pub holder: String,
    pub preparer: String,
}

/// Record that the exact source generation `source` hands its conversation's
/// writer claim to the exact create `target`, which names that conversation.
/// The source may still run: the target is admitted only once the source has
/// released the claim, and then only with all four parts of its identity
/// (workspace, session, idempotency key and request digest) unchanged.
/// Preparing again for the same target updates its request digest and holder.
/// The same holder and preparer may replace a handoff they left to another
/// target: the source still owns the claim, so that target was never admitted.
/// `preparer` names who wrote the handoff, so that only it ends one whose
/// holder it can't find.
pub fn prepare_conversation_writer_handoff(
    discovery_root: &Path,
    source: &ConversationWriterSession,
    target: &ManagedCreateRequest,
    holder: &str,
    preparer: &str,
) -> Result<ConversationWriterHandoffPreparation, ManagedCreateAdmissionError> {
    target.validate().map_err(|error| error.to_string())?;
    validate_holder(holder)?;
    validate_holder(preparer)?;
    let conversation = target.conversation_identity().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_conversation_writer_handoff_invalid: the target names no conversation"
                .to_string(),
        )
    })?;
    let target_owner = ManagedConversationWriterOwner {
        workspace_id: target.workspace_id().to_string(),
        session_id: target.session_id().to_string(),
        idempotency_key: target.idempotency_key().to_string(),
        request_digest: create_request_digest(target)?,
    };
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(ConversationWriterHandoffPreparation::Unclaimed);
    };
    let mut admission = begin_conversation_writer_admission(&directory, conversation)?;
    let Some(claim) = admission.claim().cloned() else {
        return Ok(ConversationWriterHandoffPreparation::Unclaimed);
    };
    if claim.owner == target_owner {
        return Ok(ConversationWriterHandoffPreparation::Taken);
    }
    if names_session(&claim.owner, &target_owner) {
        return Err(ManagedCreateAdmissionError::CanonicalRequestDigestConflict);
    }
    if !source.owns(&claim) {
        return Err(ManagedCreateAdmissionError::ConversationWriterConflict {
            provider_id: conversation.provider_id().to_string(),
            owner_workspace_id: claim.owner.workspace_id.clone(),
            owner_session_id: claim.owner.session_id.clone(),
        });
    }
    match &claim.handoff {
        Some(pending)
            if !same_create(&pending.target, &target_owner)
                && (pending.holder != holder || pending.preparer != preparer) =>
        {
            let stopped =
                conversation_writer_owner_is_released(discovery_root, &directory, &claim)?;
            return Err(pending.refusal(&claim, stopped));
        }
        Some(_) => {}
        None => {
            if let Some(successor) = conversation_writer_successor_owner(&directory, &claim)?
                && successor != target_owner
            {
                return Err(ManagedCreateAdmissionError::ConversationWriterConflict {
                    provider_id: conversation.provider_id().to_string(),
                    owner_workspace_id: successor.workspace_id,
                    owner_session_id: successor.session_id,
                });
            }
        }
    }
    let mut handed = claim;
    handed.handoff = Some(ManagedConversationWriterHandoff {
        target: target_owner,
        holder: holder.to_string(),
        preparer: preparer.to_string(),
    });
    handed.schema_version = handed.required_schema_version();
    admission.write_claim(handed)?;
    Ok(ConversationWriterHandoffPreparation::Prepared)
}

/// End a pending handoff of `conversation` without its target taking the
/// claim. Returns whether one ended. A handoff to another target, or one a
/// different source owns, is left as it is.
pub fn release_conversation_writer_handoff(
    discovery_root: &Path,
    conversation: &ProviderConversationIdentitySeed,
    by: ConversationWriterHandoffRelease<'_>,
) -> Result<bool, String> {
    conversation
        .validate()
        .map_err(|error| format!("hmux_managed_conversation_writer_handoff_invalid: {error}"))?;
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(false);
    };
    let mut admission = begin_conversation_writer_admission(&directory, conversation)?;
    let Some(claim) = admission.claim().cloned() else {
        return Ok(false);
    };
    let Some(handoff) = &claim.handoff else {
        return Ok(false);
    };
    match by {
        ConversationWriterHandoffRelease::Target(target) => {
            if !names_create(&handoff.target, target) {
                return Ok(false);
            }
        }
        ConversationWriterHandoffRelease::Source(source) => {
            if !source.owns(&claim) {
                return Ok(false);
            }
            let target = ManagedCreateReconcileRequest::new(
                &handoff.target.idempotency_key,
                &handoff.target.session_id,
                &handoff.target.workspace_id,
            )
            .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
            let record = read_lineage_create_record_from_directory(&directory, &target)
                .map_err(|error| error.to_string())?;
            if record.is_some_and(|record| {
                matches!(
                    record.state,
                    ManagedCreateLedgerRecordState::SpawnReserved { .. }
                        | ManagedCreateLedgerRecordState::LaunchReleased { .. }
                        | ManagedCreateLedgerRecordState::Completed { retired: false, .. }
                        | ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion { .. }
                )
            }) {
                return Err(
                    "hmux_managed_conversation_writer_handoff_target_exists: the switch's new session may already run"
                        .to_string(),
                );
            }
        }
    }
    let mut released = claim;
    released.handoff = None;
    released.schema_version = released.required_schema_version();
    let observed = released.observed;
    admission.write_claim(released)?;
    if observed {
        // Its owner may have retired while the handoff kept the claim.
        admission.prune_released_observations()?;
    }
    Ok(true)
}

/// Every handoff still pending in this discovery root. A shard this runtime
/// can't read is left out: its creates are refused until it can be read.
pub fn pending_conversation_writer_handoffs(
    discovery_root: &Path,
) -> Result<Vec<PendingConversationWriterHandoff>, String> {
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(Vec::new());
    };
    let mut pending = Vec::new();
    for index in 0..LEDGER_SHARDS {
        let paths = ConversationWriterPaths::new(&directory, index);
        if !private_path_exists(&paths.ordinary)? && !private_path_exists(&paths.observed)? {
            continue;
        }
        let _lock = acquire_shard_lock(&paths.lock)?;
        let Ok((shard, observed)) = read_conversation_writer_shards(&paths, index) else {
            continue;
        };
        for claim in shard.claims.values().chain(
            observed
                .claims
                .iter()
                .filter(|(key, _)| !shard.claims.contains_key(*key))
                .map(|(_, claim)| claim),
        ) {
            let Some(handoff) = &claim.handoff else {
                continue;
            };
            let identity = |owner: &ManagedConversationWriterOwner| {
                ManagedCreateReconcileRequest::new(
                    &owner.idempotency_key,
                    &owner.session_id,
                    &owner.workspace_id,
                )
                .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))
            };
            pending.push(PendingConversationWriterHandoff {
                conversation: claim.conversation_identity.clone(),
                source: identity(&claim.owner)?,
                target: identity(&handoff.target)?,
                holder: handoff.holder.clone(),
                preparer: handoff.preparer.clone(),
            });
        }
    }
    Ok(pending)
}

fn validate_holder(holder: &str) -> Result<(), String> {
    if holder.is_empty() || holder.len() > MAX_HOLDER_BYTES || holder.chars().any(char::is_control)
    {
        return Err(
            "hmux_managed_conversation_writer_handoff_invalid: a holder or preparer label is malformed"
                .to_string(),
        );
    }
    Ok(())
}

/// Whether `owner` is the exact create `identity` names.
fn names_create(
    owner: &ManagedConversationWriterOwner,
    identity: &ManagedCreateReconcileRequest,
) -> bool {
    owner.workspace_id == identity.workspace_id()
        && owner.session_id == identity.session_id()
        && owner.idempotency_key == identity.idempotency_key()
}

fn names_session(
    left: &ManagedConversationWriterOwner,
    right: &ManagedConversationWriterOwner,
) -> bool {
    left.workspace_id == right.workspace_id && left.session_id == right.session_id
}

fn same_create(
    left: &ManagedConversationWriterOwner,
    right: &ManagedConversationWriterOwner,
) -> bool {
    names_session(left, right) && left.idempotency_key == right.idempotency_key
}
