use super::*;

pub(super) fn begin_conversation_writer_admission(
    directory: &Path,
    identity: &ProviderConversationIdentitySeed,
) -> Result<ManagedConversationWriterAdmission, String> {
    let claim_key = conversation_writer_key(identity);
    let index = shard_index(&claim_key)?;
    let paths = ConversationWriterPaths::new(directory, index);
    let lock = acquire_shard_lock(&paths.lock)?;
    let (shard, observed) = read_conversation_writer_shards(&paths, index)?;
    let observed_first = observed_claims_outranking_ordinary(directory, &shard, &observed);
    Ok(ManagedConversationWriterAdmission {
        directory: directory.to_path_buf(),
        shard_path: paths.ordinary,
        claim_key,
        shard,
        observed_path: paths.observed,
        observed,
        observed_first,
        _lock: lock,
    })
}

/// The conversations of one shard whose observed claim outranks the ordinary
/// claim: that owner released it while the observed claim's session still
/// runs. Both files hold a conversation only after a move was cut short, or
/// once an older runtime claimed it where it can't see the observed claim.
/// An unreleased ordinary claim wins, and so does one whose owner this
/// runtime can't read. Read under the shard's lock, before any record lock,
/// the order every admission keeps.
pub(super) fn observed_claims_outranking_ordinary(
    directory: &Path,
    ordinary: &ManagedConversationWriterShard,
    observed: &ManagedConversationWriterShard,
) -> BTreeSet<String> {
    let Some(discovery_root) = directory.parent() else {
        return BTreeSet::new();
    };
    let released = |claim: &ManagedConversationWriterClaim| {
        conversation_writer_owner_is_released(discovery_root, directory, claim)
    };
    observed
        .claims
        .iter()
        .filter(|(key, observed_claim)| {
            ordinary.claims.get(*key).is_some_and(|ordinary_claim| {
                matches!(released(ordinary_claim), Ok(true))
                    && matches!(released(observed_claim), Ok(false))
            })
        })
        .map(|(key, _)| key.clone())
        .collect()
}

/// The claim of each conversation in one shard, ordered as
/// [`ManagedConversationWriterAdmission::claim`] orders them.
pub(super) fn conversation_writer_claims<'a>(
    ordinary: &'a ManagedConversationWriterShard,
    observed: &'a ManagedConversationWriterShard,
    observed_first: &'a BTreeSet<String>,
) -> impl Iterator<Item = &'a ManagedConversationWriterClaim> {
    ordinary
        .claims
        .iter()
        .filter(|(key, _)| !observed_first.contains(*key))
        .chain(observed.claims.iter().filter(|(key, _)| {
            observed_first.contains(*key) || !ordinary.claims.contains_key(*key)
        }))
        .map(|(_, claim)| claim)
}

/// The files of one conversation writer shard. Both are read and written
/// only under `lock`.
pub(super) struct ConversationWriterPaths {
    pub(super) lock: PathBuf,
    pub(super) ordinary: PathBuf,
    pub(super) observed: PathBuf,
}

impl ConversationWriterPaths {
    pub(super) fn new(directory: &Path, index: usize) -> Self {
        Self {
            lock: directory.join(format!("{CONVERSATION_WRITER_FILE}_{index:02x}.lock")),
            ordinary: directory.join(format!("{CONVERSATION_WRITER_FILE}_{index:02x}.json")),
            observed: directory.join(format!(
                "{OBSERVED_CONVERSATION_WRITER_FILE}_{index:02x}.json"
            )),
        }
    }
}

/// Both files of one shard, validated, under its lock. An observed claim
/// never continues another conversation.
pub(super) fn read_conversation_writer_shards(
    paths: &ConversationWriterPaths,
    index: usize,
) -> Result<
    (
        ManagedConversationWriterShard,
        ManagedConversationWriterShard,
    ),
    String,
> {
    let shard = read_conversation_writer_shard_or_default(&paths.ordinary)?;
    validate_conversation_writer_shard(&shard, index)?;
    let mut observed = read_conversation_writer_shard_or_default(&paths.observed)?;
    validate_conversation_writer_shard(&observed, index)?;
    for claim in observed.claims.values_mut() {
        if claim.continued_from.is_some() {
            return Err(
                "hmux_managed_conversation_writer_invalid: an observed claim continues another"
                    .to_string(),
            );
        }
        claim.observed = true;
    }
    Ok((shard, observed))
}

impl ManagedConversationWriterAdmission {
    /// The conversation's claim. An ordinary claim wins over an observed one,
    /// as every runtime reads it, unless its owner released it while the
    /// observed claim's session still runs: that session still writes the
    /// conversation, so a new create of it is refused.
    pub(super) fn claim(&self) -> Option<&ManagedConversationWriterClaim> {
        let observed = self.observed.claims.get(&self.claim_key);
        if self.observed_first.contains(&self.claim_key) {
            return observed;
        }
        self.shard.claims.get(&self.claim_key).or(observed)
    }

    pub(super) fn commit(
        &mut self,
        identity: &ProviderConversationIdentitySeed,
        owner: ManagedConversationWriterOwner,
    ) -> Result<(), String> {
        // The owner admitting itself again leaves its claim, and a handoff it
        // prepared, as they are.
        if self.claim().is_some_and(|claim| claim.owner == owner) {
            return Ok(());
        }
        let claim = ManagedConversationWriterClaim {
            schema_version: CONVERSATION_WRITER_SCHEMA_VERSION,
            conversation_identity: identity.clone(),
            owner,
            continued_from: None,
            handoff: None,
            observed: false,
        };
        self.write_claim(claim)
    }

    /// Write the conversation's claim into the file its kind belongs in. The
    /// new claim is written first, and only then is the other file's claim
    /// of the same conversation removed: an ordinary claim replaces an
    /// observed one when a create that names the conversation takes it, and
    /// an observed claim replaces an ordinary one only once that owner has
    /// released it with no successor. A crash between leaves both, which
    /// reads as the observed claim while its session runs, and as the
    /// ordinary one once it stops. Every write also drops observed claims
    /// that an ordinary one in this shard outranks.
    pub(super) fn write_claim(
        &mut self,
        claim: ManagedConversationWriterClaim,
    ) -> Result<(), String> {
        if self.claim() == Some(&claim) {
            return Ok(());
        }
        let key = self.claim_key.clone();
        if claim.observed {
            insert_conversation_writer_claim(&mut self.observed, &key, claim)?;
            self.drop_outranked_observations(Some(&key));
            write_conversation_writer_shard(&self.directory, &self.observed_path, &self.observed)?;
            if self.shard.claims.remove(&key).is_some() {
                write_conversation_writer_shard(&self.directory, &self.shard_path, &self.shard)?;
            }
        } else {
            insert_conversation_writer_claim(&mut self.shard, &key, claim)?;
            write_conversation_writer_shard(&self.directory, &self.shard_path, &self.shard)?;
            self.observed_first.remove(&key);
            if self.drop_outranked_observations(None) {
                write_conversation_writer_shard(
                    &self.directory,
                    &self.observed_path,
                    &self.observed,
                )?;
            }
        }
        Ok(())
    }

    /// Drop observed claims of conversations the ordinary file also claims
    /// and outranks, except `keep`. Whether any went.
    fn drop_outranked_observations(&mut self, keep: Option<&String>) -> bool {
        let before = self.observed.claims.len();
        let ordinary = &self.shard.claims;
        let observed_first = &self.observed_first;
        self.observed.claims.retain(|key, _| {
            Some(key) == keep || !ordinary.contains_key(key) || observed_first.contains(key)
        });
        self.observed.claims.len() != before
    }

    /// Drop this shard's observed claims whose owners retired or abandoned
    /// their records, or no longer own them, and that reserve nothing for a
    /// successor. A claim whose owner hands the conversation to a switch's
    /// target, or names a successor that takes it, stays until that successor
    /// takes it or closes, as an ordinary released claim does. Takes each
    /// owner's record locks after this shard's, the order every admission
    /// keeps.
    pub(super) fn prune_released_observations(&mut self) -> Result<(), String> {
        let directory = &self.directory;
        let before = self.observed.claims.len();
        self.observed.claims.retain(|_, claim| {
            !observed_owner_is_gone(directory, claim)
                || !matches!(
                    conversation_writer_successor_owner(directory, claim),
                    Ok(None)
                )
        });
        if self.observed.claims.len() == before {
            return Ok(());
        }
        write_conversation_writer_shard(&self.directory, &self.observed_path, &self.observed)
    }
}

pub(super) fn insert_conversation_writer_claim(
    shard: &mut ManagedConversationWriterShard,
    key: &str,
    claim: ManagedConversationWriterClaim,
) -> Result<(), String> {
    if !shard.claims.contains_key(key) && shard.claims.len() >= MAX_SHARD_RECORDS {
        return Err(format!(
            "hmux_managed_conversation_writer_capacity: shard reached {MAX_SHARD_RECORDS} exact conversations"
        ));
    }
    shard.claims.insert(key.to_string(), claim);
    Ok(())
}

/// Whether an observed claim's owner no longer writes its conversation: its
/// record retired or abandoned, or is no longer the claim's owner. A record
/// this runtime can't read keeps the claim.
pub(super) fn observed_owner_is_gone(
    directory: &Path,
    claim: &ManagedConversationWriterClaim,
) -> bool {
    let record_key = logical_key(&claim.owner.workspace_id, &claim.owner.session_id);
    let record = (|| -> Result<Option<ManagedCreateLedgerRecord>, String> {
        let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
        if !private_path_exists(&shard_path)? {
            return Ok(None);
        }
        let _lock = acquire_shard_lock(&lock_path)?;
        let mut shard = read_shard_or_default(&shard_path)?;
        validate_shard(&shard, shard_index(&record_key)?)?;
        Ok(shard.records.remove(&record_key))
    })();
    match record {
        Ok(None) => true,
        Ok(Some(record)) => {
            record.idempotency_key != claim.owner.idempotency_key
                || record.request_digest != claim.owner.request_digest
                || !claim.owner_record_names_conversation(&record)
                || conversation_writer_is_released(&record)
        }
        Err(_) => false,
    }
}

/// Drop the observed claim of `record`, which retired or abandoned, from the
/// shard of the conversation its Host observed first, unless it reserves
/// that conversation for a successor. The caller holds no
/// ledger lock: this takes the conversation shard's and then the record's.
/// It is best effort, as the record's own transition is already durable: a
/// claim it leaves (a crash, a shard this runtime can't read, or a record an
/// older runtime rewrote without its observation) goes with the next
/// observed claim written in its shard.
pub(super) fn forget_released_observation(directory: &Path, record: &ManagedCreateLedgerRecord) {
    let Some(observed) = record.observed_conversation_identity.as_ref() else {
        return;
    };
    if record.conversation_identity.is_some() || !conversation_writer_is_released(record) {
        return;
    }
    if let Ok(mut admission) = begin_conversation_writer_admission(directory, observed) {
        let _ = admission.prune_released_observations();
    }
}

/// A source whose create named no conversation reserves the one its Host
/// observed for the successor it now names, as an ordinary claim does. Its
/// own claim went when it retired or abandoned, so with no claim left it
/// writes it again, under the conversation shard lock the successor's
/// reservation holds. The successor's own claim replaces it.
///
/// Only a successor not yet admitted needs it. Once the successor was
/// admitted it held the conversation itself, under this lock, so no claim
/// left means it let the conversation go, and a replayed Resume must not
/// reserve it again.
pub(super) fn reserve_observed_conversation_for_successor(
    admission: Option<&mut ManagedConversationWriterAdmission>,
    identity: Option<&ProviderConversationIdentitySeed>,
    source_record: &ManagedCreateLedgerRecord,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<(), String> {
    let (Some(admission), Some(identity)) = (admission, identity) else {
        return Ok(());
    };
    if admission.claim().is_some()
        || source_record.conversation_identity.is_some()
        || source_record.observed_conversation_identity.as_ref() != Some(identity)
    {
        return Ok(());
    }
    let target = ManagedCreateReconcileRequest::new(
        successor.idempotency_key(),
        successor.session_id(),
        &source_record.workspace_id,
    )
    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let awaits_admission = read_lineage_create_record_from_directory(&admission.directory, &target)
        .map_err(|error| error.to_string())?
        .is_some_and(|record| {
            matches!(
                record.state,
                ManagedCreateLedgerRecordState::SuccessorLineagePending
            )
        });
    if !awaits_admission {
        return Ok(());
    }
    admission.write_claim(ManagedConversationWriterClaim {
        schema_version: CONVERSATION_WRITER_SCHEMA_VERSION,
        conversation_identity: identity.clone(),
        owner: ManagedConversationWriterOwner {
            workspace_id: source_record.workspace_id.clone(),
            session_id: source_record.session_id.clone(),
            idempotency_key: source_record.idempotency_key.clone(),
            request_digest: source_record.request_digest.clone(),
        },
        continued_from: None,
        handoff: None,
        observed: true,
    })
}

pub(super) fn ensure_successor_conversation_identity(
    expected_identity: Option<&ProviderConversationIdentitySeed>,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<(), ManagedCreateAdmissionError> {
    let successor_identity = successor
        .policy_digests
        .as_ref()
        .and_then(|policy| policy.conversation_identity.as_ref());
    if successor_identity != expected_identity {
        return Err(ManagedCreateAdmissionError::CanonicalConversationIdentityConflict);
    }
    Ok(())
}

pub(super) struct ReleasedSuccessorConversationClaim {
    successor_owner: Option<ManagedConversationWriterOwner>,
}

pub(super) fn released_successor_conversation_writer_claim(
    discovery_root: &Path,
    admission: Option<&ManagedConversationWriterAdmission>,
) -> Result<Option<ReleasedSuccessorConversationClaim>, ManagedCreateAdmissionError> {
    let Some(admission) = admission else {
        return Ok(None);
    };
    let Some(claim) = admission.claim() else {
        return Ok(None);
    };
    if !conversation_writer_owner_is_released(discovery_root, &admission.directory, claim)? {
        return Ok(None);
    }
    Ok(Some(ReleasedSuccessorConversationClaim {
        successor_owner: conversation_writer_successor_owner(&admission.directory, claim)?,
    }))
}

pub(super) fn ensure_successor_conversation_writer_available(
    admission: Option<&ManagedConversationWriterAdmission>,
    released_claim: Option<&ReleasedSuccessorConversationClaim>,
    expected_identity: Option<&ProviderConversationIdentitySeed>,
    source_record: &ManagedCreateLedgerRecord,
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<(), ManagedCreateAdmissionError> {
    let (Some(admission), Some(_)) = (admission, expected_identity) else {
        return Ok(());
    };
    let Some(claim) = admission.claim() else {
        return Ok(());
    };
    let source_owner = ManagedConversationWriterOwner {
        workspace_id: source.workspace_id().to_string(),
        session_id: source.session_id().to_string(),
        idempotency_key: source.idempotency_key().to_string(),
        request_digest: source_record.request_digest.clone(),
    };
    let target_owner = ManagedConversationWriterOwner {
        workspace_id: source.workspace_id().to_string(),
        session_id: successor.session_id().to_string(),
        idempotency_key: successor.idempotency_key().to_string(),
        request_digest: successor_canonical_request_digest(successor).to_string(),
    };
    if let Some(handoff) = &claim.handoff
        && handoff.target != target_owner
    {
        return Err(handoff.refusal(claim, released_claim.is_some()));
    }
    if (claim.owner == source_owner && claim.owner_record_names_conversation(source_record))
        || claim.owner == target_owner
    {
        return Ok(());
    }
    if released_claim.is_some_and(|released| {
        released
            .successor_owner
            .as_ref()
            .is_none_or(|owner| owner == &target_owner)
    }) {
        return Ok(());
    }
    Err(ManagedCreateAdmissionError::ConversationWriterConflict {
        provider_id: claim.conversation_identity.provider_id().to_string(),
        owner_workspace_id: claim.owner.workspace_id.clone(),
        owner_session_id: claim.owner.session_id.clone(),
    })
}

/// The caller keeps the exact conversation shard locked through the target
/// session's Prepared publish and the final claim update.
pub(super) fn ensure_conversation_writer_available(
    discovery_root: &Path,
    directory: &Path,
    admission: &ManagedConversationWriterAdmission,
    candidate: &ManagedConversationWriterOwner,
) -> Result<(), ManagedCreateAdmissionError> {
    let Some(claim) = admission.claim() else {
        return Ok(());
    };
    if claim.owner == *candidate {
        return Ok(());
    }
    if let Some(handoff) = &claim.handoff
        && handoff.target != *candidate
    {
        let stopped = conversation_writer_owner_is_released(discovery_root, directory, claim)?;
        return Err(handoff.refusal(claim, stopped));
    }
    if claim.owner.workspace_id == candidate.workspace_id
        && claim.owner.session_id == candidate.session_id
    {
        if claim.owner.idempotency_key == candidate.idempotency_key
            && conversation_writer_claim_matches_owner_record(directory, claim)?
        {
            // The immutable logical owner is intact. Its canonical request
            // digest is classified by the create ledger below; the claim is
            // not rewritten on this path.
            return Ok(());
        }
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_conversation_writer_invalid: claim owner changed".to_string(),
        ));
    }
    if conversation_writer_owner_is_released(discovery_root, directory, claim)? {
        if let Some(successor_owner) = conversation_writer_successor_owner(directory, claim)? {
            if *candidate == successor_owner {
                return Ok(());
            }
            return Err(ManagedCreateAdmissionError::ConversationWriterConflict {
                provider_id: claim.conversation_identity.provider_id().to_string(),
                owner_workspace_id: successor_owner.workspace_id,
                owner_session_id: successor_owner.session_id,
            });
        }
        return Ok(());
    }
    Err(ManagedCreateAdmissionError::ConversationWriterConflict {
        provider_id: claim.conversation_identity.provider_id().to_string(),
        owner_workspace_id: claim.owner.workspace_id.clone(),
        owner_session_id: claim.owner.session_id.clone(),
    })
}

pub(super) fn conversation_writer_successor_owner(
    directory: &Path,
    claim: &ManagedConversationWriterClaim,
) -> Result<Option<ManagedConversationWriterOwner>, String> {
    if let Some(handoff) = &claim.handoff {
        return Ok(Some(handoff.target.clone()));
    }
    let source = ManagedCreateReconcileRequest::new(
        &claim.owner.idempotency_key,
        &claim.owner.session_id,
        &claim.owner.workspace_id,
    )
    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let Some(record) = read_lineage_create_record_from_directory(directory, &source)
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let Some(ManagedCreateLedgerAuthorityV3 {
        successor:
            ManagedCreateSuccessorSlotV3::Intent {
                successor,
                policy_digests,
            },
        ..
    }) = record.authority.as_ref()
    else {
        return Ok(None);
    };
    let mut successor = successor.as_ref().clone();
    successor.policy_digests = policy_digests.clone();
    let target = ManagedCreateReconcileRequest::new(
        successor.idempotency_key(),
        successor.session_id(),
        source.workspace_id(),
    )
    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let target_record = read_lineage_create_record_from_directory(directory, &target)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: reserved conversation successor is absent"
                .to_string()
        })?;
    if matches!(
        target_record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) {
        return Ok(None);
    }
    if target_record.conversation_identity.as_ref() != Some(&claim.conversation_identity) {
        return Ok(None);
    }
    Ok(Some(ManagedConversationWriterOwner {
        workspace_id: source.workspace_id().to_string(),
        session_id: successor.session_id().to_string(),
        idempotency_key: successor.idempotency_key().to_string(),
        request_digest: successor_canonical_request_digest(&successor).to_string(),
    }))
}

pub(super) fn conversation_writer_claim_matches_owner_record(
    directory: &Path,
    claim: &ManagedConversationWriterClaim,
) -> Result<bool, String> {
    let record_key = logical_key(&claim.owner.workspace_id, &claim.owner.session_id);
    let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(false);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(false);
    };
    Ok(record.workspace_id == claim.owner.workspace_id
        && record.session_id == claim.owner.session_id
        && record.idempotency_key == claim.owner.idempotency_key
        && record.request_digest == claim.owner.request_digest
        && claim.owner_record_names_conversation(record))
}

pub(super) fn conversation_writer_owner_is_released(
    discovery_root: &Path,
    directory: &Path,
    claim: &ManagedConversationWriterClaim,
) -> Result<bool, String> {
    let record_key = logical_key(&claim.owner.workspace_id, &claim.owner.session_id);
    let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Err(
            "hmux_managed_create_ledger_invalid: conversation writer owner shard is absent"
                .to_string(),
        );
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let record = shard.records.get(&record_key).cloned().ok_or_else(|| {
        "hmux_managed_create_ledger_invalid: conversation writer owner is absent".to_string()
    })?;
    if record.workspace_id != claim.owner.workspace_id
        || record.session_id != claim.owner.session_id
        || record.idempotency_key != claim.owner.idempotency_key
        || record.request_digest != claim.owner.request_digest
        || !claim.owner_record_names_conversation(&record)
    {
        return Err(
            "hmux_managed_create_ledger_invalid: conversation writer owner changed".to_string(),
        );
    }
    if conversation_writer_is_released(&record) {
        return Ok(true);
    }
    if !completed_conversation_writer_has_exited(discovery_root, &record)? {
        return Ok(false);
    }
    // Every shipped reader refuses the release flag on a record whose create
    // named no conversation. An observed claim is released by the same exit
    // proof each time, until retirement retires the record with its tombstone.
    if record.conversation_identity.is_none() {
        return Ok(true);
    }
    let mut released = record;
    released.conversation_writer_released = true;
    shard.records.insert(record_key, released);
    write_shard(directory, &shard_path, &shard)?;
    Ok(true)
}

/// Persist the terminal writer fact immediately after the managed Host
/// publishes its exact Exited generation. A later admission repeats the same
/// proof, while GC protects the tombstone until this checkpoint succeeds.
pub fn release_exited_conversation_writer(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<bool, String> {
    SessionLookupKey::new(workspace_id, session_id)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(false);
    };
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(false);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key).cloned() else {
        return Ok(false);
    };
    if record.workspace_id != workspace_id || record.session_id != session_id {
        return Err(
            "hmux_managed_create_ledger_invalid: exited writer identity changed".to_string(),
        );
    }
    if record.conversation_identity.is_none() || conversation_writer_is_released(&record) {
        return Ok(false);
    }
    if !completed_conversation_writer_has_exited(discovery_root, &record)? {
        return Ok(false);
    }
    let mut released = record;
    released.conversation_writer_released = true;
    shard.records.insert(record_key, released);
    write_shard(&directory, &shard_path, &shard)?;
    Ok(true)
}

/// The live generation, other than `own`, that holds this exact
/// conversation's writer claim. A caller that retires its own generation
/// before it starts a replacement asks this first, so a conflict held by
/// another generation stops nothing. Only the exit checkpoint every admission
/// repeats is written.
pub fn conversation_writer_holder(
    discovery_root: &Path,
    identity: &ProviderConversationIdentitySeed,
    own: &[&ManagedCreateReconcileRequest],
) -> Result<Option<ManagedCreateReconcileRequest>, String> {
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(None);
    };
    let admission = begin_conversation_writer_admission(&directory, identity)?;
    let Some(claim) = admission.claim() else {
        return Ok(None);
    };
    let is_own = |owner: &ManagedConversationWriterOwner| {
        own.iter().any(|request| {
            request.workspace_id() == owner.workspace_id
                && request.session_id() == owner.session_id
                && request.idempotency_key() == owner.idempotency_key
        })
    };
    if is_own(&claim.owner) {
        return Ok(None);
    }
    let holder = if conversation_writer_owner_is_released(discovery_root, &directory, claim)? {
        conversation_writer_successor_owner(&directory, claim)?
    } else {
        Some(claim.owner.clone())
    };
    holder
        .filter(|owner| !is_own(owner))
        .map(|owner| {
            ManagedCreateReconcileRequest::new(
                owner.idempotency_key,
                owner.session_id,
                owner.workspace_id,
            )
            .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))
        })
        .transpose()
}

/// The session that wrote this exact conversation after `source` did: the
/// claim's owner, or once that owner exited, the one create it hands the
/// conversation to or continues it into, when that is not `source`. Unlike
/// [`conversation_writer_holder`], an owner that exited without a successor
/// still counts: no session wrote the conversation after it.
///
/// Only a source that claimed this conversation is ordered by the claim: its
/// create named it, or its create named none and its Host observed this one
/// first. For any other source, and when nobody ever claimed the
/// conversation, the answer is `None`. So is it for a source whose record an
/// older runtime rewrote without its observation.
pub fn conversation_writer_after(
    discovery_root: &Path,
    identity: &ProviderConversationIdentitySeed,
    source_workspace_id: &str,
    source_session_id: &str,
) -> Result<Option<ManagedCreateReconcileRequest>, String> {
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(None);
    };
    let source_key = logical_key(source_workspace_id, source_session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &source_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let source_claimed_it = {
        let _lock = acquire_shard_lock(&lock_path)?;
        let shard = read_shard_or_default(&shard_path)?;
        validate_shard(&shard, shard_index(&source_key)?)?;
        shard
            .records
            .get(&source_key)
            .is_some_and(|record| record.claimed_conversation() == Some(identity))
    };
    if !source_claimed_it {
        return Ok(None);
    }
    let admission = begin_conversation_writer_admission(&directory, identity)?;
    let Some(claim) = admission.claim() else {
        return Ok(None);
    };
    let writer = if conversation_writer_owner_is_released(discovery_root, &directory, claim)? {
        conversation_writer_successor_owner(&directory, claim)?
            .unwrap_or_else(|| claim.owner.clone())
    } else {
        claim.owner.clone()
    };
    if writer.workspace_id == source_workspace_id && writer.session_id == source_session_id {
        return Ok(None);
    }
    ManagedCreateReconcileRequest::new(
        writer.idempotency_key,
        writer.session_id,
        writer.workspace_id,
    )
    .map(Some)
    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))
}

pub(super) fn conversation_writer_is_released(record: &ManagedCreateLedgerRecord) -> bool {
    record.conversation_writer_released
        || matches!(
            record.state,
            ManagedCreateLedgerRecordState::Completed { retired: true, .. }
                | ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { .. }
                | ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion
        )
}

pub(super) fn conversation_writer_key(identity: &ProviderConversationIdentitySeed) -> String {
    digest(&format!(
        "managed-conversation-writer-v1\0{}\0{}",
        identity.provider_id(),
        identity.conversation_id()
    ))
}

pub(super) fn validate_conversation_writer_shard(
    shard: &ManagedConversationWriterShard,
    expected_index: usize,
) -> Result<(), String> {
    if shard.schema_version > CONVERSATION_WRITER_SCHEMA_VERSION
        || shard
            .claims
            .values()
            .any(|claim| claim.schema_version > HANDOFF_CONVERSATION_WRITER_SCHEMA_VERSION)
    {
        return Err(MANAGED_CONVERSATION_WRITER_NEWER.to_string());
    }
    if shard.schema_version != CONVERSATION_WRITER_SCHEMA_VERSION
        || shard.claims.len() > MAX_SHARD_RECORDS
    {
        return Err(
            "hmux_managed_conversation_writer_invalid: shard schema or capacity changed"
                .to_string(),
        );
    }
    for (key, claim) in &shard.claims {
        claim
            .conversation_identity
            .validate()
            .map_err(|error| format!("hmux_managed_conversation_writer_invalid: {error}"))?;
        validate_identity(
            &claim.owner.workspace_id,
            &claim.owner.session_id,
            &claim.owner.idempotency_key,
            &claim.owner.request_digest,
        )?;
        let continuation_valid = claim.continued_from.as_ref().is_none_or(|created| {
            created.validate().is_ok() && *created != claim.conversation_identity
        });
        let handoff_valid = claim
            .handoff
            .as_ref()
            .is_none_or(|handoff| handoff.validate(&claim.owner).is_ok());
        if claim.schema_version != claim.required_schema_version()
            || !continuation_valid
            || !handoff_valid
            || conversation_writer_key(&claim.conversation_identity) != *key
            || shard_index(key)? != expected_index
        {
            return Err(
                "hmux_managed_conversation_writer_invalid: claim identity changed".to_string(),
            );
        }
    }
    Ok(())
}

pub(super) fn read_conversation_writer_shard_or_default(
    path: &Path,
) -> Result<ManagedConversationWriterShard, String> {
    if !private_path_exists(path)? {
        return Ok(ManagedConversationWriterShard::default());
    }
    let file = open_private_existing(path, "managed conversation writer shard")?;
    let metadata = file
        .metadata()
        .map_err(|_| "hmux_managed_conversation_writer_invalid: shard is unreadable".to_string())?;
    if metadata.len() > MAX_SHARD_BYTES {
        return Err("hmux_managed_conversation_writer_capacity: shard is too large".to_string());
    }
    let mut payload = Vec::new();
    file.take(MAX_SHARD_BYTES + 1)
        .read_to_end(&mut payload)
        .map_err(|_| "hmux_managed_conversation_writer_invalid: shard is unreadable".to_string())?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err("hmux_managed_conversation_writer_capacity: shard is too large".to_string());
    }
    serde_json::from_slice(&payload)
        .map_err(|_| "hmux_managed_conversation_writer_invalid: shard is malformed".to_string())
}

pub(super) fn write_conversation_writer_shard(
    directory: &Path,
    path: &Path,
    shard: &ManagedConversationWriterShard,
) -> Result<(), String> {
    let payload = serde_json::to_vec(shard).map_err(|_| {
        "hmux_managed_conversation_writer_failed: shard serialization failed".to_string()
    })?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err("hmux_managed_conversation_writer_capacity: shard is too large".to_string());
    }
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            "hmux_managed_conversation_writer_invalid: shard path is malformed".to_string()
        })?;
    let temporary = directory.join(format!(".{stem}.tmp"));
    if private_path_exists(&temporary)? {
        let stale =
            open_private_existing(&temporary, "managed conversation writer temporary shard")?;
        ensure_same_open_file(&temporary, &stale)?;
        fs::remove_file(&temporary).map_err(|_| {
            "hmux_managed_conversation_writer_failed: stale temporary removal failed".to_string()
        })?;
        sync_private_directory(directory)?;
    }
    let write_result = (|| -> Result<(), String> {
        let mut file = open_private_new(&temporary)?;
        file.write_all(&payload).map_err(|_| {
            "hmux_managed_conversation_writer_failed: shard write failed".to_string()
        })?;
        file.sync_all().map_err(|_| {
            "hmux_managed_conversation_writer_failed: shard sync failed".to_string()
        })?;
        ensure_same_open_file(&temporary, &file)?;
        if private_path_exists(path)? {
            let existing = open_private_existing(path, "managed conversation writer shard")?;
            ensure_same_open_file(path, &existing)?;
        }
        drop(file);
        replace_private_file(&temporary, path).map_err(|_| {
            "hmux_managed_conversation_writer_failed: shard publish failed".to_string()
        })?;
        sync_private_directory(directory)
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result
}
