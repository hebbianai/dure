use super::*;

/// Cancels an unlaunched successor. V3 updates its already-reserved target
/// record; retained v2 topology creates the legacy target tombstone.
#[cfg(any(feature = "local-runtime", test))]
pub fn claim_unborn_successor_cleanup(
    discovery_root: &Path,
    target: &ManagedCreateReconcileRequest,
    expected: &ManagedCreateSuccessorIdentity,
) -> Result<(), String> {
    target
        .validate()
        .map_err(|error| format!("hmux_managed_create_successor_invalid: {error}"))?;
    validate_successor_identity(expected).map_err(|error| error.to_string())?;
    if expected.session_id != target.session_id()
        || expected.idempotency_key != target.idempotency_key()
    {
        return Err(
            "hmux_managed_create_successor_invalid: unborn target changed edge identity"
                .to_string(),
        );
    }
    refuse_legacy_writer(discovery_root).map_err(|error| error.to_string())?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).map_err(|error| error.to_string())?;
    let record_key = logical_key(target.workspace_id(), target.session_id());
    let (lock_path, shard_path) =
        shard_paths(&directory, &record_key).map_err(|error| error.to_string())?;
    let _target_lock = acquire_shard_lock(&lock_path).map_err(|error| error.to_string())?;
    let mut shard = read_shard_or_default(&shard_path).map_err(|error| error.to_string())?;
    let index = shard_index(&record_key).map_err(|error| error.to_string())?;
    validate_shard(&shard, index).map_err(|error| error.to_string())?;
    if let Some(record) = shard.records.get(&record_key).cloned() {
        validate_record(&record, target.workspace_id(), target.session_id())
            .map_err(|error| error.to_string())?;
        if record.idempotency_key != target.idempotency_key() {
            return Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict.to_string());
        }
        ensure_expected_successor_record(expected, &record).map_err(|error| error.to_string())?;
        if matches!(
            record.state,
            ManagedCreateLedgerRecordState::SuccessorLineagePending
        ) {
            let mut closed = record;
            closed.state = ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission;
            shard.records.insert(record_key, closed);
            write_shard(&directory, &shard_path, &shard)?;
        }
        return Ok(());
    }

    let successor_path = directory.join(format!("successor_{index:02x}.json"));
    let successors =
        read_successor_shard_or_default(&successor_path).map_err(|error| error.to_string())?;
    validate_successor_shard(&successors, index).map_err(|error| error.to_string())?;
    let successor_digest_path = directory.join(format!("successor_digest_{index:02x}.json"));
    let successor_digests = read_successor_digest_shard_or_default(&successor_digest_path)
        .map_err(|error| error.to_string())?;
    validate_successor_digest_shard(&successor_digests, &successors, index)
        .map_err(|error| error.to_string())?;
    if let Some(record) = successors.records.get(&record_key) {
        validate_successor_record(record, target, &record_key, index)
            .map_err(|error| error.to_string())?;
        if record.successor.is_some() {
            return Err(
                "hmux_managed_create_successor_invalid: unborn target already has a successor"
                    .to_string(),
            );
        }
    }

    if shard.records.len() >= MAX_SHARD_RECORDS {
        return Err(format!(
            "hmux_managed_create_ledger_capacity: shard reached {MAX_SHARD_RECORDS} logical sessions"
        ));
    }
    let record = ManagedCreateLedgerRecord {
        schema_version: LEDGER_RECORD_SCHEMA_VERSION_V2,
        workspace_id: target.workspace_id().to_string(),
        session_id: target.session_id().to_string(),
        idempotency_key: target.idempotency_key().to_string(),
        request_digest: expected.request_digest.clone(),
        conversation_identity: None,
        conversation_writer_released: false,
        observed_conversation_identity: None,
        canonical_rehost_recipe: None,
        created_unix_ms: unix_time_ms(),
        authority: None,
        state: ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission,
    };
    shard.records.insert(record_key, record);
    write_shard(&directory, &shard_path, &shard).map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn preflight_successor_source_ancestry(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<usize, ManagedCreateAdmissionError> {
    // Recovery of an unproven retained Root may write the source create shard.
    // Resolve it before inspect_successor_node returns that shard's lock.
    oldest_successor_ancestor(discovery_root, source).map(|(_, ancestry_len)| ancestry_len)
}

pub(super) fn prepare_successor_candidate<F>(
    source: &ManagedCreateReconcileRequest,
    source_ancestry_len: usize,
    reservation: &SuccessorSlotReservation,
    allocate: &mut F,
) -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>
where
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    let limit = max_successor_chain_identities();
    if source_ancestry_len >= limit {
        return Err(ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_capacity: successor would exceed {limit} identities"
        )));
    }
    if reservation.source_shard.records.len() >= MAX_SHARD_RECORDS {
        return Err(ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_ledger_capacity: shard reached {MAX_SHARD_RECORDS} logical sessions"
        )));
    }
    let source_index = shard_index(&reservation.record_key)?;
    let mut attempted = BTreeSet::new();
    loop {
        let successor = allocate()?;
        validate_successor_identity(&successor)?;
        if successor.session_id == source.session_id()
            || successor.idempotency_key == source.idempotency_key()
        {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: successor reused the terminal source identity"
                    .to_string(),
            ));
        }
        let candidate = (
            successor.session_id.clone(),
            successor.idempotency_key.clone(),
        );
        if !attempted.insert(candidate) {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_conflict: target create authority is already claimed"
                    .to_string(),
            ));
        }
        let target_key = logical_key(source.workspace_id(), successor.session_id());
        if shard_index(&target_key)? != source_index {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: deterministic target is not in the source create shard"
                    .to_string(),
            ));
        }
        if !reservation.source_shard.records.contains_key(&target_key) {
            return Ok(successor);
        }
    }
}

pub(super) fn single_successor_allocator<F>(
    allocate: F,
) -> impl FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>
where
    F: FnOnce() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    let mut allocate = Some(allocate);
    move || match allocate.take() {
        Some(allocate) => allocate(),
        None => Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_conflict: target create authority is already claimed"
                .to_string(),
        )),
    }
}

/// Durably reserves one immutable successor intent before a caller retires a
/// live source. A forward edge on a non-terminal source is not actionable:
/// source terminal state remains the sole target-launch gate. Exact retries
/// replay an existing edge, including a legacy randomly allocated identity.
pub fn reserve_successor_intent<F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnOnce() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    reserve_successor_intent_with_conversation(
        discovery_root,
        source,
        None,
        single_successor_allocator(allocate),
    )
}

pub fn reserve_successor_intent_with_conversation<F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    conversation_identity: Option<&ProviderConversationIdentitySeed>,
    allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    reserve_successor_intent_with_conversation_and_lock_attempt(
        discovery_root,
        source,
        conversation_identity,
        || {},
        allocate,
    )
}

pub(super) fn reserve_successor_intent_with_conversation_and_lock_attempt<B, F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    conversation_identity: Option<&ProviderConversationIdentitySeed>,
    before_conversation_lock: B,
    mut allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    B: FnOnce(),
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    before_conversation_lock();
    let mut conversation_writer_admission = conversation_identity
        .map(|identity| begin_conversation_writer_admission(&directory, identity))
        .transpose()?;
    let released_claim = released_successor_conversation_writer_claim(
        discovery_root,
        conversation_writer_admission.as_ref(),
    )?;
    let mut preflight_ancestry_len = None;
    let (mut reservation, source_ancestry_len) = loop {
        match inspect_successor_node(discovery_root, source, None)? {
            ManagedCreateSuccessorInspection::NotFound => {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: intent source is absent".to_string(),
                ));
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::CleanupClosed,
                ..
            }
            | ManagedCreateSuccessorInspection::Found {
                slot: ManagedCreateSuccessorSlot::Closed,
                ..
            } => {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: successor intent slot is closed"
                        .to_string(),
                ));
            }
            ManagedCreateSuccessorInspection::Found {
                slot: ManagedCreateSuccessorSlot::Existing(successor),
                source_record,
                source_lock,
                ..
            } => {
                let _source_lock = source_lock;
                let successor = *successor;
                if let Err(error) = ensure_successor_conversation_writer_available(
                    conversation_writer_admission.as_ref(),
                    released_claim.as_ref(),
                    conversation_identity,
                    &source_record,
                    source,
                    &successor,
                ) {
                    return Ok(ManagedCreateSuccessorLedgerState::ExistingUnavailable {
                        successor,
                        error: Box::new(error),
                    });
                }
                reserve_observed_conversation_for_successor(
                    conversation_writer_admission.as_mut(),
                    conversation_identity,
                    &source_record,
                    &successor,
                )?;
                if !successor_has_direct_lineage(discovery_root, source, &successor)? {
                    let mut predecessor = reserve_successor_predecessor_projection(
                        &discovery_root.join(LEDGER_DIRECTORY),
                        source,
                        &successor,
                    )?;
                    predecessor.publish()?;
                }
                return Ok(ManagedCreateSuccessorLedgerState::Existing(successor));
            }
            ManagedCreateSuccessorInspection::Found {
                slot: ManagedCreateSuccessorSlot::Vacant(reservation),
                ..
            } => {
                if let Some(ancestry_len) = preflight_ancestry_len {
                    break (reservation, ancestry_len);
                }
                drop(reservation);
                preflight_ancestry_len =
                    Some(preflight_successor_source_ancestry(discovery_root, source)?);
            }
        }
    };
    let successor =
        prepare_successor_candidate(source, source_ancestry_len, &reservation, &mut allocate)?;
    ensure_successor_conversation_identity(conversation_identity, &successor)?;
    ensure_successor_conversation_writer_available(
        conversation_writer_admission.as_ref(),
        released_claim.as_ref(),
        conversation_identity,
        &reservation.source_record,
        source,
        &successor,
    )?;
    publish_successor_candidate(&mut reservation, source, &successor, || Ok(()))?;
    reserve_observed_conversation_for_successor(
        conversation_writer_admission.as_mut(),
        conversation_identity,
        &reservation.source_record,
        &successor,
    )?;
    Ok(ManagedCreateSuccessorLedgerState::Created(successor))
}

/// Reserves exactly one immutable successor for a terminal managed-create
/// source. Current records atomically own both directions and target capacity
/// in the source create shard; existing v2 edges replay through their
/// decode-only sibling topology, while a vacant v2 source upgrades to v3.
/// Returning `Pending` or `NotFound` never allocates.
pub fn reserve_terminal_successor<F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnOnce() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    reserve_terminal_successor_with_conversation(
        discovery_root,
        source,
        None,
        single_successor_allocator(allocate),
    )
}

pub fn reserve_terminal_successor_with_conversation<F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    conversation_identity: Option<&ProviderConversationIdentitySeed>,
    allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    reserve_terminal_successor_with_conversation_and_interleave(
        discovery_root,
        source,
        conversation_identity,
        allocate,
        || Ok(()),
    )
}

pub(super) fn reserve_terminal_successor_with_conversation_and_interleave<F, G>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    conversation_identity: Option<&ProviderConversationIdentitySeed>,
    mut allocate: F,
    after_atomic_publish: G,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
    G: FnOnce() -> Result<(), ManagedCreateAdmissionError>,
{
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let mut conversation_writer_admission = conversation_identity
        .map(|identity| begin_conversation_writer_admission(&directory, identity))
        .transpose()?;
    let released_claim = released_successor_conversation_writer_claim(
        discovery_root,
        conversation_writer_admission.as_ref(),
    )?;
    let mut preflight_ancestry_len = None;
    let (mut reservation, source_ancestry_len) = loop {
        match inspect_successor_node(discovery_root, source, None)? {
            ManagedCreateSuccessorInspection::NotFound => {
                return Ok(ManagedCreateSuccessorLedgerState::NotFound);
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::CleanupClosed,
                ..
            } => return Ok(ManagedCreateSuccessorLedgerState::Closed),
            ManagedCreateSuccessorInspection::Found {
                slot: ManagedCreateSuccessorSlot::Closed,
                ..
            } => return Ok(ManagedCreateSuccessorLedgerState::Closed),
            ManagedCreateSuccessorInspection::Found { source, .. } if !source.is_terminal() => {
                return Ok(ManagedCreateSuccessorLedgerState::Pending);
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { .. },
                slot: ManagedCreateSuccessorSlot::Existing(successor),
                source_record,
                source_lock,
            } => {
                let _source_lock = source_lock;
                let successor = *successor;
                if let Err(error) = ensure_successor_conversation_writer_available(
                    conversation_writer_admission.as_ref(),
                    released_claim.as_ref(),
                    conversation_identity,
                    &source_record,
                    source,
                    &successor,
                ) {
                    return Ok(ManagedCreateSuccessorLedgerState::ExistingUnavailable {
                        successor,
                        error: Box::new(error),
                    });
                }
                reserve_observed_conversation_for_successor(
                    conversation_writer_admission.as_mut(),
                    conversation_identity,
                    &source_record,
                    &successor,
                )?;
                if !successor_has_direct_lineage(discovery_root, source, &successor)? {
                    let mut predecessor = reserve_successor_predecessor_projection(
                        &discovery_root.join(LEDGER_DIRECTORY),
                        source,
                        &successor,
                    )?;
                    predecessor.publish()?;
                }
                return Ok(ManagedCreateSuccessorLedgerState::Existing(successor));
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { .. },
                slot: ManagedCreateSuccessorSlot::Vacant(reservation),
                ..
            } => {
                if let Some(ancestry_len) = preflight_ancestry_len {
                    break (reservation, ancestry_len);
                }
                drop(reservation);
                preflight_ancestry_len =
                    Some(preflight_successor_source_ancestry(discovery_root, source)?);
            }
            ManagedCreateSuccessorInspection::Found { .. } => {
                return Ok(ManagedCreateSuccessorLedgerState::Pending);
            }
        }
    };
    let successor =
        prepare_successor_candidate(source, source_ancestry_len, &reservation, &mut allocate)?;
    ensure_successor_conversation_identity(conversation_identity, &successor)?;
    ensure_successor_conversation_writer_available(
        conversation_writer_admission.as_ref(),
        released_claim.as_ref(),
        conversation_identity,
        &reservation.source_record,
        source,
        &successor,
    )?;
    publish_successor_candidate(&mut reservation, source, &successor, after_atomic_publish)?;
    reserve_observed_conversation_for_successor(
        conversation_writer_admission.as_mut(),
        conversation_identity,
        &reservation.source_record,
        &successor,
    )?;
    Ok(ManagedCreateSuccessorLedgerState::Created(successor))
}

pub(super) fn publish_successor_candidate<G>(
    reservation: &mut SuccessorSlotReservation,
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
    after_atomic_publish: G,
) -> Result<(), ManagedCreateAdmissionError>
where
    G: FnOnce() -> Result<(), ManagedCreateAdmissionError>,
{
    let source_index =
        shard_index(&reservation.record_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    let target_key = logical_key(
        reservation.source_record.workspace_id.as_str(),
        successor.session_id(),
    );
    if target_key == reservation.record_key || shard_index(&target_key)? != source_index {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: deterministic target is not in the source create shard"
                .to_string(),
        ));
    }
    if reservation.source_shard.records.contains_key(&target_key) {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_conflict: target create authority is already claimed"
                .to_string(),
        ));
    }
    if reservation.source_shard.records.len() >= MAX_SHARD_RECORDS {
        return Err(ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_ledger_capacity: shard reached {MAX_SHARD_RECORDS} logical sessions"
        )));
    }
    let edge_fingerprint = successor_edge_fingerprint(source, successor)?;
    let policy = successor.policy_digests.as_ref().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: target policy authority is absent".to_string(),
        )
    })?;
    if policy.rehost_recipe_digest.is_some() != policy.canonical_rehost_recipe.is_some() {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: target rehost authority is incomplete"
                .to_string(),
        ));
    }
    let canonical_rehost_recipe = policy.canonical_rehost_recipe.clone();
    let conversation_identity = policy.conversation_identity.clone();
    let source_authority =
        reservation
            .source_record
            .authority
            .get_or_insert(ManagedCreateLedgerAuthorityV3 {
                lineage: ManagedCreateLineageAuthorityV3::LegacyV2,
                successor: ManagedCreateSuccessorSlotV3::Vacant,
            });
    if !matches!(
        source_authority.successor,
        ManagedCreateSuccessorSlotV3::Vacant
    ) {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_conflict: v3 successor slot changed".to_string(),
        ));
    }
    source_authority.successor = ManagedCreateSuccessorSlotV3::Intent {
        successor: Box::new(successor.clone()),
        policy_digests: successor.policy_digests.clone(),
    };
    reservation.source_record.schema_version = LEDGER_RECORD_SCHEMA_VERSION;
    reservation.source_shard.schema_version = LEDGER_SHARD_SCHEMA_VERSION;
    reservation.source_shard.records.insert(
        reservation.record_key.clone(),
        reservation.source_record.clone(),
    );
    reservation.source_shard.records.insert(
        target_key,
        ManagedCreateLedgerRecord {
            schema_version: LEDGER_RECORD_SCHEMA_VERSION,
            workspace_id: source.workspace_id().to_string(),
            session_id: successor.session_id().to_string(),
            idempotency_key: successor.idempotency_key().to_string(),
            request_digest: successor_canonical_request_digest(successor).to_string(),
            conversation_identity,
            conversation_writer_released: false,
            observed_conversation_identity: None,
            canonical_rehost_recipe,
            created_unix_ms: unix_time_ms(),
            authority: Some(ManagedCreateLedgerAuthorityV3 {
                lineage: ManagedCreateLineageAuthorityV3::Predecessor {
                    source: source.clone(),
                    edge_fingerprint,
                },
                successor: ManagedCreateSuccessorSlotV3::Vacant,
            }),
            state: ManagedCreateLedgerRecordState::SuccessorLineagePending,
        },
    );
    validate_shard(&reservation.source_shard, source_index)
        .map_err(ManagedCreateAdmissionError::Ledger)?;
    write_shard(
        &reservation.directory,
        &reservation.source_path,
        &reservation.source_shard,
    )
    .map_err(ManagedCreateAdmissionError::Ledger)?;
    after_atomic_publish()?;
    Ok(())
}

/// Publishes the additive split-digest projection for an exact retained v1
/// edge. The v1 edge remains the sole lineage authority and is written first;
/// this operation can therefore safely backfill an interrupted or legacy
/// advance without choosing a new target.
pub fn ensure_successor_digest_projection(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    expected: &ManagedCreateSuccessorIdentity,
    canonical_request_digest: &str,
    rehost_recipe_digest: Option<&str>,
) -> Result<(), ManagedCreateAdmissionError> {
    source.validate().map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    validate_successor_identity(expected)?;
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory)?;
    let record_key = logical_key(source.workspace_id(), source.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    let _source_lock = acquire_shard_lock(&lock_path)?;
    let source_shard = read_shard_or_default(&shard_path)?;
    let index = shard_index(&record_key)?;
    validate_shard(&source_shard, index)?;
    let source_record = source_shard.records.get(&record_key).ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: projection source disappeared".to_string(),
        )
    })?;
    if source_record.idempotency_key != source.idempotency_key() {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: projection source identity changed".to_string(),
        ));
    }
    if let Some(ManagedCreateLedgerAuthorityV3 {
        successor:
            ManagedCreateSuccessorSlotV3::Intent {
                successor,
                policy_digests,
            },
        ..
    }) = source_record.authority.as_ref()
    {
        let mut successor = successor.as_ref().clone();
        successor.policy_digests = policy_digests.clone();
        if successor.session_id != expected.session_id
            || successor.idempotency_key != expected.idempotency_key
        {
            return Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict);
        }
        successor.ensure_request_policy_digests(
            &expected.request_digest,
            canonical_request_digest,
            rehost_recipe_digest,
        )?;
        return Ok(());
    }

    let successor_path = directory.join(format!("successor_{index:02x}.json"));
    let successors = read_successor_shard_or_default(&successor_path)?;
    validate_successor_shard(&successors, index)?;
    let record = successors.records.get(&record_key).ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: projection edge disappeared".to_string(),
        )
    })?;
    validate_successor_record(record, source, &record_key, index)?;
    let actual = record.successor.as_ref().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: projection edge was closed".to_string(),
        )
    })?;
    if actual.session_id != expected.session_id
        || actual.idempotency_key != expected.idempotency_key
        || actual.request_digest != expected.request_digest
    {
        return Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict);
    }

    let successor_digest_path = directory.join(format!("successor_digest_{index:02x}.json"));
    let mut successor_digests = read_successor_digest_shard_or_default(&successor_digest_path)?;
    validate_successor_digest_shard(&successor_digests, &successors, index)?;
    if let Some(existing) = successor_digests.records.get(&record_key) {
        let actual = attach_successor_policy_digests(actual.clone(), Some(existing));
        actual.ensure_request_policy_digests(
            &expected.request_digest,
            canonical_request_digest,
            rehost_recipe_digest,
        )?;
        return Ok(());
    }
    if successor_digests.records.len() >= MAX_SHARD_RECORDS {
        return Err(ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_capacity: digest shard reached {MAX_SHARD_RECORDS} logical sessions"
        )));
    }
    let projected = ManagedCreateSuccessorIdentity::with_policy_digests(
        &actual.session_id,
        &actual.idempotency_key,
        &actual.request_digest,
        canonical_request_digest,
        rehost_recipe_digest.map(str::to_string),
    )?;
    let digest_record = successor_digest_record(source, &projected)?.ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_failed: digest projection was not constructed"
                .to_string(),
        )
    })?;
    successor_digests.records.insert(record_key, digest_record);
    write_successor_shard(&directory, &successor_digest_path, &successor_digests)?;
    Ok(())
}
