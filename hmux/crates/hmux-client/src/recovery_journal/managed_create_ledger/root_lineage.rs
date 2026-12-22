use super::*;

pub(super) fn admit_create_lineage(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
    create_record: &mut ManagedCreateLedgerRecord,
    create_shard: &ManagedCreateLedgerShard,
    admission: ManagedCreateLineageAdmission,
    record_is_new: bool,
) -> Result<Option<SuccessorPredecessorReservation>, ManagedCreateAdmissionError> {
    if record_is_new && matches!(admission, ManagedCreateLineageAdmission::Root) {
        return prove_root_lineage(discovery_root, predecessor_coverage, target, create_record);
    }
    if let Some(authority) = &create_record.authority {
        match (&authority.lineage, admission) {
            (ManagedCreateLineageAuthorityV3::Root { .. }, ManagedCreateLineageAdmission::Root) => {
                return prove_root_lineage(
                    discovery_root,
                    predecessor_coverage,
                    target,
                    create_record,
                );
            }
            (
                ManagedCreateLineageAuthorityV3::Predecessor { source, .. },
                ManagedCreateLineageAdmission::Successor,
            ) => {
                let source_key = logical_key(source.workspace_id(), source.session_id());
                let source_record = create_shard.records.get(&source_key).ok_or_else(|| {
                    ManagedCreateAdmissionError::Ledger(
                        "hmux_managed_create_successor_invalid: predecessor create authority is absent"
                            .to_string(),
                    )
                })?;
                ensure_successor_predecessor_record_terminal(source_record)?;
                return Ok(None);
            }
            (ManagedCreateLineageAuthorityV3::LegacyV2, _) => {}
            (ManagedCreateLineageAuthorityV3::Root { .. }, _) => {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_conflict: Root create authority is already claimed"
                        .to_string(),
                ));
            }
            (ManagedCreateLineageAuthorityV3::Predecessor { .. }, _) => {
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
        }
    }
    // A retained v2 Root-pending record is its explicit write-ahead marker.
    // Successor admission can never reinterpret that legacy Root authority.
    if matches!(
        &create_record.state,
        ManagedCreateLedgerRecordState::RootLineagePending
    ) {
        return match admission {
            ManagedCreateLineageAdmission::Root => {
                prove_legacy_root_projection(discovery_root, predecessor_coverage, target).map(Some)
            }
            ManagedCreateLineageAdmission::Successor => Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_conflict: Root create authority is already claimed"
                    .to_string(),
            )),
        };
    }
    match (
        admission,
        predecessor_projection_with_coverage(discovery_root, predecessor_coverage, target)?,
    ) {
        (
            ManagedCreateLineageAdmission::Root,
            ManagedCreateSuccessorPredecessorProjection::Missing,
        ) => prove_legacy_root_projection(discovery_root, predecessor_coverage, target).map(Some),
        (
            ManagedCreateLineageAdmission::Root,
            ManagedCreateSuccessorPredecessorProjection::Root,
        ) => Ok(None),
        (
            ManagedCreateLineageAdmission::Root,
            ManagedCreateSuccessorPredecessorProjection::Predecessor(_),
        ) => Err(ManagedCreateAdmissionError::SuccessorLineageConflict),
        (
            ManagedCreateLineageAdmission::Successor,
            ManagedCreateSuccessorPredecessorProjection::Predecessor(source),
        ) => {
            ensure_successor_predecessor_terminal(discovery_root, &source)?;
            Ok(None)
        }
        (
            ManagedCreateLineageAdmission::Successor,
            ManagedCreateSuccessorPredecessorProjection::Root
            | ManagedCreateSuccessorPredecessorProjection::Missing,
        ) => Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: successor create has no predecessor authority"
                .to_string(),
        )),
    }
}

pub(super) fn prove_root_lineage(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
    create_record: &mut ManagedCreateLedgerRecord,
) -> Result<Option<SuccessorPredecessorReservation>, ManagedCreateAdmissionError> {
    let Some(ManagedCreateLedgerAuthorityV3 {
        lineage: ManagedCreateLineageAuthorityV3::Root { .. },
        ..
    }) = create_record.authority.as_ref()
    else {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: Root proof has no Root create authority"
                .to_string(),
        ));
    };
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let locked = lock_successor_predecessor_shard(&directory, target)?;
    if let Some(projected) = locked.shard.records.get(&locked.target_key) {
        match &projected.authority {
            ManagedCreateSuccessorPredecessorAuthority::Predecessor { .. } => {
                verify_successor_predecessor_projection(discovery_root, projected, target)?;
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: true,
                ..
            } => {
                verify_successor_root_projection(discovery_root, projected, target)?;
                mark_root_lineage_proven(create_record)?;
                return Ok(Some(locked.hold()));
            }
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            } => {
                verify_successor_root_projection(discovery_root, projected, target)?;
            }
        }
    }
    if scan_frozen_legacy_predecessor(&directory, predecessor_coverage, target)?.is_some() {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    mark_root_lineage_proven(create_record)?;
    Ok(Some(locked.hold()))
}

pub(super) fn prove_legacy_root_projection(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
) -> Result<SuccessorPredecessorReservation, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let locked = lock_successor_predecessor_shard(&directory, target)?;
    if let Some(projected) = locked.shard.records.get(&locked.target_key) {
        match &projected.authority {
            ManagedCreateSuccessorPredecessorAuthority::Predecessor { .. } => {
                verify_successor_predecessor_projection(discovery_root, projected, target)?;
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: true,
                ..
            } => {
                verify_successor_root_projection(discovery_root, projected, target)?;
                return Ok(locked.hold());
            }
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            } => {
                verify_successor_root_projection(discovery_root, projected, target)?;
            }
        }
    }
    if scan_frozen_legacy_predecessor(&directory, predecessor_coverage, target)?.is_some() {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    Ok(locked.hold())
}

pub(super) fn mark_root_lineage_proven(
    create_record: &mut ManagedCreateLedgerRecord,
) -> Result<(), ManagedCreateAdmissionError> {
    let Some(ManagedCreateLedgerAuthorityV3 {
        lineage:
            ManagedCreateLineageAuthorityV3::Root {
                legacy_predecessor_absence_proven,
            },
        ..
    }) = create_record.authority.as_mut()
    else {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: Root proof authority changed".to_string(),
        ));
    };
    *legacy_predecessor_absence_proven = true;
    Ok(())
}

pub(super) fn ensure_successor_predecessor_terminal(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<(), ManagedCreateAdmissionError> {
    let record = read_lineage_create_record(discovery_root, source)?.ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor create authority is absent"
                .to_string(),
        )
    })?;
    ensure_successor_predecessor_record_terminal(&record)
}

pub(super) fn ensure_successor_predecessor_record_terminal(
    record: &ManagedCreateLedgerRecord,
) -> Result<(), ManagedCreateAdmissionError> {
    if matches!(
        &record.state,
        ManagedCreateLedgerRecordState::Completed {
            retired: true,
            retiring_stop_receipt: Some(_),
            ..
        } | ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { .. }
            | ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion
    ) {
        Ok(())
    } else {
        Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor source is not terminal".to_string(),
        ))
    }
}

pub(super) fn predecessor_projection_with_coverage(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    if let Some(target_record) = read_lineage_create_record_from_directory(&directory, target)? {
        if let Some(projection) = direct_create_predecessor_projection(
            discovery_root,
            predecessor_coverage,
            target,
            &target_record,
        )? {
            return Ok(projection);
        }
    }
    let target_key = logical_key(target.workspace_id(), target.session_id());
    let (_, shard_path, index) = predecessor_shard_paths(&directory, &target_key)?;
    let shard: ManagedCreateSuccessorPredecessorShard =
        read_successor_state_or_default(&shard_path)?;
    validate_successor_predecessor_shard(&shard, index)?;
    if let Some(record) = shard.records.get(&target_key) {
        validate_successor_predecessor_record(record, target, &target_key, index)?;
        if !matches!(
            record.authority,
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            }
        ) {
            return verify_successor_predecessor_projection(discovery_root, record, target);
        }
    }

    let locked = lock_successor_predecessor_shard(&directory, target)?;
    if let Some(record) = locked.shard.records.get(&locked.target_key) {
        validate_successor_predecessor_record(record, target, &locked.target_key, index)?;
        let unproven_root = matches!(
            &record.authority,
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            }
        );
        if unproven_root {
            verify_successor_root_projection(discovery_root, record, target)?;
            if let Some(predecessor) =
                scan_frozen_legacy_predecessor(&directory, predecessor_coverage, target)?
            {
                return Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
                    predecessor,
                ));
            }
            return Ok(ManagedCreateSuccessorPredecessorProjection::Root);
        }
        return verify_successor_predecessor_projection(discovery_root, record, target);
    }

    if let Some(predecessor) =
        scan_frozen_legacy_predecessor(&directory, predecessor_coverage, target)?
    {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
            predecessor,
        ));
    }

    let Some(create_record) = read_lineage_create_record(discovery_root, target)? else {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Missing);
    };
    if matches!(
        create_record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Missing);
    }
    if create_record.authority.as_ref().is_some_and(|authority| {
        !matches!(authority.lineage, ManagedCreateLineageAuthorityV3::LegacyV2)
    }) {
        drop(locked);
        return direct_create_predecessor_projection(
            discovery_root,
            predecessor_coverage,
            target,
            &create_record,
        )?
        .ok_or_else(|| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: direct lineage authority disappeared"
                    .to_string(),
            )
        });
    }
    Ok(ManagedCreateSuccessorPredecessorProjection::Root)
}

pub(super) fn direct_create_predecessor_projection(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
    target_record: &ManagedCreateLedgerRecord,
) -> Result<Option<ManagedCreateSuccessorPredecessorProjection>, ManagedCreateAdmissionError> {
    let Some(authority) = &target_record.authority else {
        return Ok(None);
    };
    match &authority.lineage {
        ManagedCreateLineageAuthorityV3::Root {
            legacy_predecessor_absence_proven: true,
        } => {
            if scan_frozen_legacy_predecessor(
                &discovery_root.join(LEDGER_DIRECTORY),
                predecessor_coverage,
                target,
            )?
            .is_some()
            {
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            confirm_direct_root_projection(discovery_root, target).map(Some)
        }
        ManagedCreateLineageAuthorityV3::Root {
            legacy_predecessor_absence_proven: false,
        } => recover_unproven_root_lineage(discovery_root, predecessor_coverage, target).map(Some),
        ManagedCreateLineageAuthorityV3::Predecessor {
            source,
            edge_fingerprint,
        } => {
            if scan_frozen_legacy_predecessor(
                &discovery_root.join(LEDGER_DIRECTORY),
                predecessor_coverage,
                target,
            )?
            .is_some_and(|legacy_source| legacy_source != *source)
            {
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            let directory = discovery_root.join(LEDGER_DIRECTORY);
            let source_record = read_lineage_create_record_from_directory(&directory, source)?
                .ok_or_else(|| {
                    ManagedCreateAdmissionError::Ledger(
                        "hmux_managed_create_successor_invalid: v3 predecessor source is absent"
                            .to_string(),
                    )
                })?;
            let Some(ManagedCreateLedgerAuthorityV3 {
                successor:
                    ManagedCreateSuccessorSlotV3::Intent {
                        successor,
                        policy_digests,
                    },
                ..
            }) = source_record.authority.as_ref()
            else {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: v3 predecessor has no matching intent"
                        .to_string(),
                ));
            };
            let mut successor = successor.as_ref().clone();
            successor.policy_digests = policy_digests.clone();
            if successor.session_id() != target.session_id()
                || successor.idempotency_key() != target.idempotency_key()
                || successor_edge_fingerprint(source, &successor)? != *edge_fingerprint
            {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: v3 reverse lineage changed".to_string(),
                ));
            }
            ensure_expected_successor_record(&successor, target_record)?;
            confirm_direct_predecessor_projection(discovery_root, target, source, edge_fingerprint)
                .map(Some)
        }
        ManagedCreateLineageAuthorityV3::LegacyV2 => Ok(None),
    }
}

pub(super) fn confirm_direct_predecessor_projection(
    discovery_root: &Path,
    target: &ManagedCreateReconcileRequest,
    source: &ManagedCreateReconcileRequest,
    edge_fingerprint: &str,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let locked = lock_successor_predecessor_shard(&directory, target)?;
    let Some(record) = locked.shard.records.get(&locked.target_key) else {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
            source.clone(),
        ));
    };
    let index = shard_index(&locked.target_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    validate_successor_predecessor_record(record, target, &locked.target_key, index)?;
    match &record.authority {
        ManagedCreateSuccessorPredecessorAuthority::Predecessor {
            predecessor,
            edge_fingerprint: projected_fingerprint,
        } => {
            verify_successor_predecessor_projection(discovery_root, record, target)?;
            if predecessor != source || projected_fingerprint != edge_fingerprint {
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
                source.clone(),
            ))
        }
        ManagedCreateSuccessorPredecessorAuthority::Root { .. } => {
            verify_successor_root_projection(discovery_root, record, target)?;
            Err(ManagedCreateAdmissionError::SuccessorLineageConflict)
        }
    }
}

pub(super) fn confirm_direct_root_projection(
    discovery_root: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let locked = lock_successor_predecessor_shard(&directory, target)?;
    let Some(record) = locked.shard.records.get(&locked.target_key) else {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Root);
    };
    let index = shard_index(&locked.target_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    validate_successor_predecessor_record(record, target, &locked.target_key, index)?;
    match &record.authority {
        ManagedCreateSuccessorPredecessorAuthority::Predecessor { .. } => {
            verify_successor_predecessor_projection(discovery_root, record, target)?;
            Err(ManagedCreateAdmissionError::SuccessorLineageConflict)
        }
        ManagedCreateSuccessorPredecessorAuthority::Root {
            legacy_predecessor_absence_proven: true,
            ..
        } => {
            verify_successor_root_projection(discovery_root, record, target)?;
            Ok(ManagedCreateSuccessorPredecessorProjection::Root)
        }
        ManagedCreateSuccessorPredecessorAuthority::Root {
            legacy_predecessor_absence_proven: false,
            ..
        } => {
            verify_successor_root_projection(discovery_root, record, target)?;
            Ok(ManagedCreateSuccessorPredecessorProjection::Root)
        }
    }
}

pub(super) fn recover_unproven_root_lineage(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let record_key = logical_key(target.workspace_id(), target.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    let _create_lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let mut record = shard.records.get(&record_key).cloned().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: Root proof has no create authority".to_string(),
        )
    })?;
    validate_record(&record, target.workspace_id(), target.session_id())?;
    if record.idempotency_key != target.idempotency_key() {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    let authority_before = record.authority.clone();
    let mut lineage_lock =
        prove_root_lineage(discovery_root, predecessor_coverage, target, &mut record)?;
    if record.authority != authority_before {
        shard.records.insert(record_key, record);
        write_shard(&directory, &shard_path, &shard)?;
    }
    if let Some(lineage_lock) = lineage_lock.as_mut() {
        lineage_lock.publish()?;
    }
    Ok(ManagedCreateSuccessorPredecessorProjection::Root)
}

pub(super) fn verify_successor_predecessor_projection(
    discovery_root: &Path,
    projected: &ManagedCreateSuccessorPredecessorRecord,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    let ManagedCreateSuccessorPredecessorAuthority::Predecessor {
        predecessor: source,
        edge_fingerprint,
    } = &projected.authority
    else {
        verify_successor_root_projection(discovery_root, projected, target)?;
        return Ok(ManagedCreateSuccessorPredecessorProjection::Root);
    };
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let record_key = logical_key(source.workspace_id(), source.session_id());
    let index = shard_index(&record_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    let (successors, _) = read_successor_topology_snapshot(&directory, index)?;
    let Some(record) = successors.records.get(&record_key) else {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor projection has no forward edge"
                .to_string(),
        ));
    };
    validate_successor_record(record, source, &record_key, index)?;
    let successor = record.successor.as_ref().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor projection targets a closure"
                .to_string(),
        )
    })?;
    if successor.session_id() != target.session_id()
        || successor.idempotency_key() != target.idempotency_key()
        || source.workspace_id() != target.workspace_id()
        || edge_fingerprint != &successor_edge_fingerprint(source, successor)?
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor projection fingerprint mismatch"
                .to_string(),
        ));
    }
    Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
        source.clone(),
    ))
}

pub(super) fn verify_successor_root_projection(
    discovery_root: &Path,
    projected: &ManagedCreateSuccessorPredecessorRecord,
    target: &ManagedCreateReconcileRequest,
) -> Result<(), ManagedCreateAdmissionError> {
    let ManagedCreateSuccessorPredecessorAuthority::Root {
        create_fingerprint, ..
    } = &projected.authority
    else {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: root projection authority changed".to_string(),
        ));
    };
    let record = read_lineage_create_record(discovery_root, target)?.ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: root projection has no create authority"
                .to_string(),
        )
    })?;
    if matches!(
        record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) || create_fingerprint != &managed_create_root_fingerprint(&record)
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: root projection fingerprint mismatch"
                .to_string(),
        ));
    }
    Ok(())
}

pub(super) fn read_lineage_create_record(
    discovery_root: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateLedgerRecord>, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    read_lineage_create_record_from_directory(&directory, target)
}

pub(super) fn read_lineage_create_record_from_directory(
    directory: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateLedgerRecord>, ManagedCreateAdmissionError> {
    let record_key = logical_key(target.workspace_id(), target.session_id());
    let (_, shard_path) =
        shard_paths(directory, &record_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let shard = read_shard_or_default(&shard_path).map_err(ManagedCreateAdmissionError::Ledger)?;
    let index = shard_index(&record_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    validate_shard(&shard, index).map_err(ManagedCreateAdmissionError::Ledger)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, target.workspace_id(), target.session_id())
        .map_err(ManagedCreateAdmissionError::Ledger)?;
    if record.idempotency_key != target.idempotency_key() {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: create lineage identity changed".to_string(),
        ));
    }
    Ok(Some(record.clone()))
}

/// Walks target-keyed lineage while verifying every hop against its immutable
/// forward edge. The one-time coverage receipt binds the exact target-sharded
/// locator trees used to prove a missing retained predecessor before absence
/// is accepted.
pub(super) fn oldest_successor_ancestor(
    discovery_root: &Path,
    requested: &ManagedCreateReconcileRequest,
) -> Result<(ManagedCreateReconcileRequest, usize), ManagedCreateAdmissionError> {
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((requested.clone(), 1));
        }
        Err(_) => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            ));
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let predecessor_coverage = ensure_successor_predecessor_coverage(&directory)?;

    let limit = max_successor_chain_identities();
    let mut current = requested.clone();
    let mut visited = BTreeSet::new();
    loop {
        let current_key = (
            current.workspace_id().to_string(),
            current.session_id().to_string(),
            current.idempotency_key().to_string(),
        );
        if !visited.insert(current_key.clone()) {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: successor ancestry contains an identity cycle"
                    .to_string(),
            ));
        }
        if visited.len() > limit {
            return Err(ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_capacity: successor chain exceeds {limit} identities"
            )));
        }
        match predecessor_projection_with_coverage(discovery_root, &predecessor_coverage, &current)?
        {
            ManagedCreateSuccessorPredecessorProjection::Predecessor(predecessor) => {
                current = predecessor;
            }
            ManagedCreateSuccessorPredecessorProjection::Root
            | ManagedCreateSuccessorPredecessorProjection::Missing => {
                return Ok((current, visited.len()));
            }
        }
    }
}
