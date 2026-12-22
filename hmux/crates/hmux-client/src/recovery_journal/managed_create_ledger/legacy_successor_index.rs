use super::*;

pub(super) fn index_legacy_successor_source_shard(
    directory: &Path,
    source_index: usize,
    locator_entries: &mut Vec<predecessor_locator::Entry>,
) -> Result<(), ManagedCreateAdmissionError> {
    let (successors, _) = read_successor_topology_snapshot(directory, source_index)?;
    for (source_key, record) in &successors.records {
        let source = ManagedCreateReconcileRequest::new(
            &record.source_idempotency_key,
            &record.source_session_id,
            &record.workspace_id,
        )
        .map_err(|error| {
            ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_invalid: {error}"
            ))
        })?;
        validate_successor_record(record, &source, source_key, source_index)?;
        let Some(successor) = &record.successor else {
            continue;
        };
        let target = ManagedCreateReconcileRequest::new(
            successor.idempotency_key(),
            successor.session_id(),
            source.workspace_id(),
        )
        .map_err(|error| {
            ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_invalid: {error}"
            ))
        })?;
        let target_key = logical_key(target.workspace_id(), target.session_id());
        locator_entries.push(predecessor_locator::Entry::new(
            &target_key,
            source_index,
            source_key,
        )?);
    }
    Ok(())
}

pub(super) fn scan_frozen_legacy_predecessor(
    directory: &Path,
    coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateReconcileRequest>, ManagedCreateAdmissionError> {
    let coverage = match coverage {
        CompleteSuccessorPredecessorCoverage::LegacyReverseIndex => return Ok(None),
        CompleteSuccessorPredecessorCoverage::LegacyBitmapRequiresUpgrade => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: predecessor coverage locator upgrade is incomplete"
                    .to_string(),
            ));
        }
        CompleteSuccessorPredecessorCoverage::FrozenForwardLocator { coverage } => coverage,
    };
    let target_key = logical_key(target.workspace_id(), target.session_id());
    match predecessor_locator::lookup(directory, coverage, &target_key)? {
        None => Ok(None),
        Some(predecessor_locator::LocatedAuthority::Conflict) => {
            Err(ManagedCreateAdmissionError::SuccessorLineageConflict)
        }
        Some(predecessor_locator::LocatedAuthority::Edge {
            source_shard,
            source_record_key,
        }) => read_frozen_predecessor_forward_edge(
            directory,
            source_shard,
            &source_record_key,
            target,
        )
        .map(Some),
    }
}

pub(super) fn read_frozen_predecessor_forward_edge(
    directory: &Path,
    source_index: usize,
    source_key: &str,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateReconcileRequest, ManagedCreateAdmissionError> {
    if shard_index(source_key).map_err(ManagedCreateAdmissionError::Ledger)? != source_index {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor locator source changed".to_string(),
        ));
    }
    let (successors, _) = read_successor_topology_snapshot(directory, source_index)?;
    let record = successors.records.get(source_key).ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: located forward edge disappeared".to_string(),
        )
    })?;
    let source = ManagedCreateReconcileRequest::new(
        &record.source_idempotency_key,
        &record.source_session_id,
        &record.workspace_id,
    )
    .map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    validate_successor_record(record, &source, source_key, source_index)?;
    let successor = record.successor.as_ref().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: located forward edge changed".to_string(),
        )
    })?;
    if record.workspace_id != target.workspace_id() || successor.session_id() != target.session_id()
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor locator target changed".to_string(),
        ));
    }
    if successor.idempotency_key() != target.idempotency_key() {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    Ok(source)
}

pub(super) fn reserve_successor_predecessor_projection(
    directory: &Path,
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<SuccessorPredecessorReservation, ManagedCreateAdmissionError> {
    let target = ManagedCreateReconcileRequest::new(
        successor.idempotency_key(),
        successor.session_id(),
        source.workspace_id(),
    )
    .map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    let locked = lock_successor_predecessor_shard(directory, &target)?;
    let authority = ManagedCreateSuccessorPredecessorAuthority::Predecessor {
        predecessor: source.clone(),
        edge_fingerprint: successor_edge_fingerprint(source, successor)?,
    };
    if read_successor_predecessor_coverage(directory)?.is_some() {
        if locked.shard.records.contains_key(&locked.target_key) {
            let mut verified = locked.reserve(&target, authority)?;
            verified.payload = None;
            return Ok(verified);
        }
        return Ok(locked.hold());
    }
    locked.reserve(&target, authority)
}

pub(super) fn lock_successor_predecessor_shard(
    directory: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Result<LockedSuccessorPredecessorShard, ManagedCreateAdmissionError> {
    let target_key = logical_key(target.workspace_id(), target.session_id());
    let (lock_path, shard_path, index) = predecessor_shard_paths(directory, &target_key)?;
    let lock = RecoveryLock::acquire_admission(open_private_lock(&lock_path)?).map_err(|_| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_failed: predecessor lock acquisition failed".to_string(),
        )
    })?;
    let shard: ManagedCreateSuccessorPredecessorShard =
        read_successor_state_or_default(&shard_path)?;
    validate_successor_predecessor_shard(&shard, index)?;
    Ok(LockedSuccessorPredecessorShard {
        directory: directory.to_path_buf(),
        shard_path,
        target_key,
        shard,
        lock,
    })
}

impl LockedSuccessorPredecessorShard {
    pub(super) fn reserve(
        mut self,
        target: &ManagedCreateReconcileRequest,
        authority: ManagedCreateSuccessorPredecessorAuthority,
    ) -> Result<SuccessorPredecessorReservation, ManagedCreateAdmissionError> {
        let projected = successor_predecessor_record(target, authority);
        let changed =
            merge_successor_predecessor_record(&mut self.shard, &self.target_key, projected)?;
        let payload = changed
            .then(|| serialize_successor_shard(&self.shard))
            .transpose()?;
        Ok(SuccessorPredecessorReservation {
            directory: self.directory,
            shard_path: self.shard_path,
            payload,
            _lock: self.lock,
        })
    }

    pub(super) fn hold(self) -> SuccessorPredecessorReservation {
        SuccessorPredecessorReservation {
            directory: self.directory,
            shard_path: self.shard_path,
            payload: None,
            _lock: self.lock,
        }
    }
}

pub(super) fn successor_predecessor_record(
    target: &ManagedCreateReconcileRequest,
    authority: ManagedCreateSuccessorPredecessorAuthority,
) -> ManagedCreateSuccessorPredecessorRecord {
    ManagedCreateSuccessorPredecessorRecord {
        schema_version: SUCCESSOR_PREDECESSOR_LEDGER_SCHEMA_VERSION,
        workspace_id: target.workspace_id().to_string(),
        target_session_id: target.session_id().to_string(),
        target_idempotency_key: target.idempotency_key().to_string(),
        authority,
        created_unix_ms: unix_time_ms(),
    }
}

pub(super) fn merge_successor_predecessor_record(
    shard: &mut ManagedCreateSuccessorPredecessorShard,
    target_key: &str,
    projected: ManagedCreateSuccessorPredecessorRecord,
) -> Result<bool, ManagedCreateAdmissionError> {
    let Some(record) = shard.records.get(target_key) else {
        if shard.records.len() >= MAX_SHARD_RECORDS {
            return Err(ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_capacity: predecessor shard reached {MAX_SHARD_RECORDS} logical sessions"
            )));
        }
        shard.records.insert(target_key.to_string(), projected);
        return Ok(true);
    };
    if record.authority == projected.authority {
        return Ok(false);
    }
    let upgrade_root = matches!(
        (&record.authority, &projected.authority),
        (
            ManagedCreateSuccessorPredecessorAuthority::Root {
                create_fingerprint: current_fingerprint,
                legacy_predecessor_absence_proven: false,
            },
            ManagedCreateSuccessorPredecessorAuthority::Root {
                create_fingerprint: projected_fingerprint,
                legacy_predecessor_absence_proven: true,
            },
        ) if current_fingerprint == projected_fingerprint
    );
    let replace_unproven_root = matches!(
        (&record.authority, &projected.authority),
        (
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            },
            ManagedCreateSuccessorPredecessorAuthority::Predecessor { .. },
        )
    );
    if !upgrade_root && !replace_unproven_root {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    let mut upgraded = record.clone();
    upgraded.authority = projected.authority;
    shard.records.insert(target_key.to_string(), upgraded);
    Ok(true)
}

impl SuccessorPredecessorReservation {
    pub(super) fn publish(&mut self) -> Result<(), ManagedCreateAdmissionError> {
        if let Some(payload) = self.payload.take() {
            write_bounded_successor_shard(&self.directory, &self.shard_path, payload)?;
        }
        Ok(())
    }
}
