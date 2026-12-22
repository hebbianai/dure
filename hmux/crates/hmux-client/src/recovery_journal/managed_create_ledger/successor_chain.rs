use super::*;

#[cfg(any(feature = "local-runtime", test))]
pub(super) fn terminal_stop_receipt(
    record: &ManagedCreateLedgerRecord,
) -> Result<Option<Box<ManagedStopReceipt>>, ManagedCreateAdmissionError> {
    let serialized = match &record.state {
        ManagedCreateLedgerRecordState::Completed {
            retired: true,
            retiring_stop_receipt,
            ..
        } => Some(retiring_stop_receipt.as_deref().ok_or_else(|| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_ledger_invalid: retired completion has no stop receipt"
                    .to_string(),
            )
        })?),
        ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { stop_receipt } => {
            Some(stop_receipt.as_str())
        }
        ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion
        | ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission => None,
        ManagedCreateLedgerRecordState::RootLineagePending => None,
        _ => None,
    };
    serialized
        .map(|serialized| {
            decode_persisted_stop_receipt(
                serialized,
                "hmux_managed_create_ledger_invalid: terminal stop receipt is malformed",
            )
            .map(Box::new)
            .map_err(ManagedCreateAdmissionError::Ledger)
        })
        .transpose()
}

pub(super) fn admitted_rehost_recipe_digest(
    record: &ManagedCreateLedgerRecord,
) -> Result<Option<String>, ManagedCreateAdmissionError> {
    record
        .canonical_rehost_recipe
        .as_deref()
        .map(|serialized| {
            let source_recipe = decode_canonical_rehost_recipe(
                serialized,
                &record.workspace_id,
                &record.session_id,
            )?;
            let rehost = serde_json::to_string(source_recipe.rehost()).map_err(|error| {
                format!("hmux_managed_create_ledger_invalid: rehost recipe digest failed: {error}")
            })?;
            Ok(request_fingerprint(&[&rehost]))
        })
        .transpose()
}

pub(super) fn ensure_expected_successor_record(
    expected: &ManagedCreateSuccessorIdentity,
    record: &ManagedCreateLedgerRecord,
) -> Result<(), ManagedCreateAdmissionError> {
    if matches!(
        record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) {
        let direct_predecessor = matches!(
            record
                .authority
                .as_ref()
                .map(|authority| &authority.lineage),
            Some(ManagedCreateLineageAuthorityV3::Predecessor { .. })
        );
        return if record.request_digest
            == if direct_predecessor {
                successor_canonical_request_digest(expected)
            } else {
                expected.request_digest.as_str()
            } {
            Ok(())
        } else {
            Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict)
        };
    }
    let rehost_recipe_digest = admitted_rehost_recipe_digest(record)?;
    expected.ensure_admitted_policy_digests(&record.request_digest, rehost_recipe_digest.as_deref())
}

pub(super) fn successor_edge_fingerprint(
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<String, ManagedCreateAdmissionError> {
    let serialized = serde_json::to_string(successor).map_err(|_| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: edge fingerprint serialization failed"
                .to_string(),
        )
    })?;
    Ok(request_fingerprint(&[
        "managed-create-successor-digest-v1",
        source.workspace_id(),
        source.session_id(),
        source.idempotency_key(),
        &serialized,
    ]))
}

pub(super) fn managed_create_root_fingerprint(record: &ManagedCreateLedgerRecord) -> String {
    let (recipe_presence, canonical_rehost_recipe) = match &record.canonical_rehost_recipe {
        Some(recipe) => ("present", recipe.as_str()),
        None => ("absent", ""),
    };
    request_fingerprint(&[
        "managed-create-successor-root-v1",
        &record.workspace_id,
        &record.session_id,
        &record.idempotency_key,
        &record.request_digest,
        recipe_presence,
        canonical_rehost_recipe,
    ])
}

pub(super) fn attach_successor_policy_digests(
    mut successor: ManagedCreateSuccessorIdentity,
    record: Option<&ManagedCreateSuccessorDigestRecord>,
) -> ManagedCreateSuccessorIdentity {
    if let Some(record) = record {
        successor.policy_digests = Some(ManagedCreateSuccessorPolicyDigests {
            canonical_request_digest: record.canonical_request_digest.clone(),
            rehost_recipe_digest: record.raw_rehost_recipe_digest.clone(),
            canonical_rehost_recipe: None,
            conversation_identity: None,
        });
    }
    successor
}

pub(super) fn successor_digest_record(
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<Option<ManagedCreateSuccessorDigestRecord>, ManagedCreateAdmissionError> {
    successor
        .policy_digests
        .as_ref()
        .map(|policy| {
            Ok(ManagedCreateSuccessorDigestRecord {
                schema_version: SUCCESSOR_DIGEST_LEDGER_SCHEMA_VERSION,
                edge_fingerprint: successor_edge_fingerprint(source, successor)?,
                canonical_request_digest: policy.canonical_request_digest.clone(),
                raw_rehost_recipe_digest: policy.rehost_recipe_digest.clone(),
                created_unix_ms: unix_time_ms(),
            })
        })
        .transpose()
}

pub(super) fn successor_canonical_request_digest(
    successor: &ManagedCreateSuccessorIdentity,
) -> &str {
    successor
        .policy_digests
        .as_ref()
        .map_or(successor.request_digest.as_str(), |policy| {
            policy.canonical_request_digest.as_str()
        })
}

pub(super) fn successor_has_direct_lineage(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    expected: &ManagedCreateSuccessorIdentity,
) -> Result<bool, ManagedCreateAdmissionError> {
    let Some(record) = read_lineage_create_record(discovery_root, source)? else {
        return Ok(false);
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
        return Ok(false);
    };
    let mut successor = successor.as_ref().clone();
    successor.policy_digests = policy_digests.clone();
    successor.ensure_request_policy_digests(
        &expected.request_digest,
        expected
            .policy_digests
            .as_ref()
            .map_or(expected.request_digest.as_str(), |policy| {
                policy.canonical_request_digest.as_str()
            }),
        expected
            .policy_digests
            .as_ref()
            .and_then(|policy| policy.rehost_recipe_digest.as_deref()),
    )?;
    Ok(successor.session_id == expected.session_id
        && successor.idempotency_key == expected.idempotency_key)
}

pub(super) fn inspect_successor_node(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    expected_successor: Option<&ManagedCreateSuccessorIdentity>,
) -> Result<ManagedCreateSuccessorInspection, ManagedCreateAdmissionError> {
    source.validate().map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManagedCreateSuccessorInspection::NotFound);
        }
        Err(_) => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            ));
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(source.workspace_id(), source.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(ManagedCreateSuccessorInspection::NotFound);
    }
    let source_lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    let index = shard_index(&record_key)?;
    validate_shard(&shard, index)?;
    let Some(source_record) = shard.records.get(&record_key).cloned() else {
        return Ok(ManagedCreateSuccessorInspection::NotFound);
    };
    validate_record(&source_record, source.workspace_id(), source.session_id())?;
    if source_record.idempotency_key != source.idempotency_key() {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_advance_authority_unavailable: source idempotency identity changed"
                .to_string(),
        ));
    }
    if let Some(expected) = expected_successor {
        ensure_expected_successor_record(expected, &source_record)?;
    }

    let direct_authority = source_record.authority.is_some();
    let (successors, successor_digests) = if direct_authority {
        (
            ManagedCreateSuccessorShard::default(),
            ManagedCreateSuccessorDigestShard::default(),
        )
    } else {
        read_successor_topology_snapshot(&directory, index)?
    };

    let source_state = match reconcile_record_state(
        &directory,
        &lock_path,
        &shard_path,
        &record_key,
        &source_record,
        source,
    )? {
        ManagedCreateReconcileLedgerState::Completed(receipt) => {
            #[cfg(any(feature = "local-runtime", test))]
            {
                ManagedCreateSuccessorSourceState::Completed(Box::new(receipt))
            }
            #[cfg(not(any(feature = "local-runtime", test)))]
            {
                drop(receipt);
                ManagedCreateSuccessorSourceState::Completed
            }
        }
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion => {
            ManagedCreateSuccessorSourceState::Terminal {
                #[cfg(any(feature = "local-runtime", test))]
                stop_receipt: None,
            }
        }
        ManagedCreateReconcileLedgerState::Retired
            if matches!(
                &source_record.state,
                ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
            ) =>
        {
            ManagedCreateSuccessorSourceState::CleanupClosed
        }
        ManagedCreateReconcileLedgerState::Retired => ManagedCreateSuccessorSourceState::Terminal {
            #[cfg(any(feature = "local-runtime", test))]
            stop_receipt: terminal_stop_receipt(&source_record)?,
        },
        ManagedCreateReconcileLedgerState::Retiring(stop_receipt) => {
            #[cfg(any(feature = "local-runtime", test))]
            {
                ManagedCreateSuccessorSourceState::Retiring(Box::new(stop_receipt))
            }
            #[cfg(not(any(feature = "local-runtime", test)))]
            {
                drop(stop_receipt);
                ManagedCreateSuccessorSourceState::Retiring
            }
        }
        ManagedCreateReconcileLedgerState::NotFound => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: locked source disappeared during inspection"
                    .to_string(),
            ));
        }
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(_)
        | ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(_)
        | ManagedCreateReconcileLedgerState::SpawnReserved { .. }
        | ManagedCreateReconcileLedgerState::LaunchReleased { .. }
        | ManagedCreateReconcileLedgerState::Pending => ManagedCreateSuccessorSourceState::Pending,
    };

    let persisted_slot = if let Some(authority) = &source_record.authority {
        match &authority.successor {
            ManagedCreateSuccessorSlotV3::Vacant => None,
            ManagedCreateSuccessorSlotV3::Intent {
                successor,
                policy_digests,
            } => {
                let mut successor = successor.as_ref().clone();
                successor.policy_digests = policy_digests.clone();
                Some(ManagedCreateSuccessorSlot::Existing(Box::new(successor)))
            }
            ManagedCreateSuccessorSlotV3::Closed { .. } => Some(ManagedCreateSuccessorSlot::Closed),
        }
    } else {
        match successors.records.get(&record_key) {
            Some(existing) => {
                validate_successor_record(existing, source, &record_key, index)?;
                Some(match &existing.successor {
                    Some(successor) => ManagedCreateSuccessorSlot::Existing(Box::new(
                        attach_successor_policy_digests(
                            successor.clone(),
                            successor_digests.records.get(&record_key),
                        ),
                    )),
                    None => ManagedCreateSuccessorSlot::Closed,
                })
            }
            None => None,
        }
    };
    if matches!(
        &persisted_slot,
        Some(ManagedCreateSuccessorSlot::Existing(_))
    ) && matches!(
        &source_state,
        ManagedCreateSuccessorSourceState::CleanupClosed
    ) {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: cleanup-closed target has a successor edge"
                .to_string(),
        ));
    }
    let inspected_source_record = source_record.clone();
    let (slot, retained_source_lock) = if matches!(
        &source_state,
        ManagedCreateSuccessorSourceState::CleanupClosed
    ) {
        (ManagedCreateSuccessorSlot::Closed, Some(source_lock))
    } else {
        match persisted_slot {
            Some(slot) => (slot, Some(source_lock)),
            None => (
                ManagedCreateSuccessorSlot::Vacant(Box::new(SuccessorSlotReservation {
                    _source_lock: source_lock,
                    directory,
                    source_path: shard_path,
                    source_shard: shard,
                    source_record,
                    record_key,
                })),
                None,
            ),
        }
    };
    Ok(ManagedCreateSuccessorInspection::Found {
        source: source_state,
        source_record: Box::new(inspected_source_record),
        source_lock: retained_source_lock,
        slot,
    })
}

#[cfg(any(feature = "local-runtime", test))]
#[derive(Clone, Copy)]
pub(super) enum ManagedCreateSuccessorChainMode {
    ReadOnly,
    ClaimCleanup,
}

/// Follows only already-durable successor edges. This never invokes a runtime,
/// mutates a ledger, or allocates a target identity.
#[cfg(any(feature = "local-runtime", test))]
pub fn resolve_successor_chain(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorChainResolution, String> {
    resolve_successor_chain_with_mode(
        discovery_root,
        source,
        ManagedCreateSuccessorChainMode::ReadOnly,
    )
}

/// Claims the final create record or source slot for destructive cleanup
/// before exposing a completed target or terminal chain. Pending cleanup and
/// advance serialize on the same create-shard lock.
#[cfg(any(feature = "local-runtime", test))]
pub fn claim_successor_chain_cleanup(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorChainResolution, String> {
    resolve_successor_chain_with_mode(
        discovery_root,
        source,
        ManagedCreateSuccessorChainMode::ClaimCleanup,
    )
}

#[cfg(any(feature = "local-runtime", test))]
pub(super) fn resolve_successor_chain_with_mode(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    mode: ManagedCreateSuccessorChainMode,
) -> Result<ManagedCreateSuccessorChainResolution, String> {
    source
        .validate()
        .map_err(|error| format!("hmux_managed_create_successor_invalid: {error}"))?;
    let mut current = if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
        oldest_successor_ancestor(discovery_root, source)
            .map_err(|error| error.to_string())?
            .0
    } else {
        source.clone()
    };
    let recovered_ancestor = current != *source;
    let mut traversal = ManagedCreateSuccessorTraversal::default();
    let mut identities = Vec::new();
    let mut prior_stop_receipts = Vec::new();
    let mut followed_successor = false;
    let mut expected_successor = None;
    let limit = max_successor_chain_identities();
    loop {
        if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup)
            && identities.len() >= limit
        {
            return Err(format!(
                "hmux_managed_create_successor_capacity: successor chain exceeds {limit} identities"
            ));
        }
        if !traversal.visit(&current) {
            return Err(
                "hmux_managed_create_successor_invalid: successor chain contains an identity cycle"
                    .to_string(),
            );
        }
        identities.push(current.clone());
        match inspect_successor_node(discovery_root, &current, expected_successor.as_ref())
            .map_err(|error| error.to_string())?
        {
            ManagedCreateSuccessorInspection::NotFound if followed_successor => {
                let expected = expected_successor.take().ok_or_else(|| {
                    "hmux_managed_create_successor_invalid: unborn target has no predecessor edge"
                        .to_string()
                })?;
                return Ok(ManagedCreateSuccessorChainResolution::UnbornSuccessor {
                    chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                    expected,
                });
            }
            ManagedCreateSuccessorInspection::NotFound if recovered_ancestor => {
                return Err(
                    "hmux_managed_create_successor_invalid: recovered ancestor has no create record"
                        .to_string(),
                );
            }
            ManagedCreateSuccessorInspection::NotFound => {
                return Ok(ManagedCreateSuccessorChainResolution::NotFound);
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Pending,
                slot,
                ..
            } => {
                if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
                    if let ManagedCreateSuccessorSlot::Vacant(reservation) = slot {
                        close_successor_slot(*reservation, &current)
                            .map_err(|error| error.to_string())?;
                    }
                }
                return Ok(ManagedCreateSuccessorChainResolution::Pending {
                    chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                });
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Retiring(stop_receipt),
                slot,
                ..
            } => {
                if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
                    if let ManagedCreateSuccessorSlot::Vacant(reservation) = slot {
                        close_successor_slot(*reservation, &current)
                            .map_err(|error| error.to_string())?;
                    }
                }
                return Ok(ManagedCreateSuccessorChainResolution::Retiring {
                    chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                    stop_receipt,
                });
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::CleanupClosed,
                ..
            } => {
                return Ok(
                    ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
                        chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                        stop_receipt: None,
                    },
                );
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Completed(receipt),
                slot,
                ..
            } => {
                if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
                    if let ManagedCreateSuccessorSlot::Vacant(reservation) = slot {
                        close_successor_slot(*reservation, &current)
                            .map_err(|error| error.to_string())?;
                    }
                }
                return Ok(ManagedCreateSuccessorChainResolution::Completed {
                    chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                    receipt,
                });
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { stop_receipt },
                slot: ManagedCreateSuccessorSlot::Existing(successor),
                ..
            } => {
                if let Some(stop_receipt) = stop_receipt {
                    prior_stop_receipts.push(*stop_receipt);
                }
                let successor = *successor;
                expected_successor = Some(successor.clone());
                current = ManagedCreateReconcileRequest::new(
                    successor.idempotency_key(),
                    successor.session_id(),
                    current.workspace_id(),
                )
                .map_err(|error| format!("hmux_managed_create_successor_invalid: {error}"))?;
                followed_successor = true;
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { stop_receipt },
                slot: ManagedCreateSuccessorSlot::Vacant(reservation),
                ..
            } => {
                if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
                    close_successor_slot(*reservation, &current)
                        .map_err(|error| error.to_string())?;
                }
                return Ok(
                    ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
                        chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                        stop_receipt,
                    },
                );
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { stop_receipt },
                slot: ManagedCreateSuccessorSlot::Closed,
                ..
            } => {
                return Ok(
                    ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
                        chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                        stop_receipt,
                    },
                );
            }
        }
    }
}

pub(super) fn record_has_direct_cleanup_fence(record: &ManagedCreateLedgerRecord) -> bool {
    matches!(
        record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) || matches!(
        record
            .authority
            .as_ref()
            .map(|authority| &authority.successor),
        Some(ManagedCreateSuccessorSlotV3::Closed { .. })
    )
}

pub(super) fn successor_cleanup_is_closed(
    directory: &Path,
    index: usize,
    record_key: &str,
    source: &ManagedCreateReconcileRequest,
) -> Result<bool, ManagedCreateAdmissionError> {
    let (successors, _) = read_successor_topology_snapshot(directory, index)?;
    let Some(record) = successors.records.get(record_key) else {
        return Ok(false);
    };
    validate_successor_record(record, source, record_key, index)?;
    Ok(record.successor.is_none())
}
