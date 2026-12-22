use super::*;

/// Permanent retirement is independent of discovery and the bounded journal.
/// A missing ledger is a legacy observation, not proof of an absent process.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManagedSessionRetirementObservation {
    NoLedger,
    NotFinalized,
    Finalized { receipt: Box<ManagedStopReceipt> },
}

/// Observe only this immutable logical identity. A final exact receipt does
/// not close its successor slot or grant authority over a successor session.
pub fn observe_session_retirement(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<ManagedSessionRetirementObservation, String> {
    let Some(record) = read_retirement_record(discovery_root, workspace_id, session_id)? else {
        return Ok(ManagedSessionRetirementObservation::NoLedger);
    };
    Ok(match persisted_final_stop(&record)? {
        Some(receipt) => ManagedSessionRetirementObservation::Finalized {
            receipt: Box::new(receipt),
        },
        None => ManagedSessionRetirementObservation::NotFinalized,
    })
}

/// The stop that owns this logical session's retirement once one was
/// checkpointed, final or not. Ledger retirement is exact to one stop, so only
/// that stop may finish it; any other stop of the same generation must defer.
pub fn retiring_stop_receipt(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedStopReceipt>, String> {
    let Some(record) = read_retirement_record(discovery_root, workspace_id, session_id)? else {
        return Ok(None);
    };
    let serialized = match &record.state {
        ManagedCreateLedgerRecordState::Completed {
            retiring_stop_receipt: Some(receipt),
            ..
        }
        | ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion {
            stop_receipt: receipt,
        }
        | ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion {
            stop_receipt: receipt,
        } => receipt,
        _ => return Ok(None),
    };
    let receipt = decode_persisted_stop_receipt(
        serialized,
        "hmux_managed_create_ledger_invalid: retiring stop receipt is malformed",
    )?;
    if receipt.session_id() != record.session_id || receipt.workspace_id() != record.workspace_id {
        return Err(
            "hmux_managed_create_ledger_invalid: retiring stop receipt changed ledger identity"
                .into(),
        );
    }
    Ok(Some(receipt))
}

/// Replays the final exact stop receipt after the bounded operation journal
/// has compacted it. The create ledger is permanent for the logical session,
/// so this lookup can never retarget a later generation.
pub fn final_stop_receipt(
    discovery_root: &Path,
    request: &ManagedStopReconcileRequest,
) -> Result<Option<ManagedStopReceipt>, String> {
    request
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let ManagedSessionRetirementObservation::Finalized { receipt } =
        observe_session_retirement(discovery_root, request.workspace_id(), request.session_id())?
    else {
        return Ok(None);
    };
    if receipt.session_id() != request.session_id()
        || receipt.workspace_id() != request.workspace_id()
        || receipt.runner_principal() != request.expected_runner_principal()
        || receipt.runner_instance() != request.expected_runner_instance()
        || receipt.channel_epoch() != request.expected_channel_epoch()
        || receipt.host_instance_id() != request.expected_host_instance_id()
        || receipt.terminal_epoch() != request.expected_terminal_epoch()
    {
        return Err(
            "hmux_managed_create_ledger_conflict: final stop receipt changed operation identity"
                .to_string(),
        );
    }
    if receipt.stop_id() != request.stop_id() {
        return Ok(None);
    }
    Ok(Some(*receipt))
}

fn persisted_final_stop(
    record: &ManagedCreateLedgerRecord,
) -> Result<Option<ManagedStopReceipt>, String> {
    let serialized = match &record.state {
        ManagedCreateLedgerRecordState::Completed {
            retired: true,
            retiring_stop_receipt: Some(receipt),
            ..
        }
        | ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion {
            stop_receipt: receipt,
        } => receipt,
        _ => return Ok(None),
    };
    let receipt = decode_persisted_stop_receipt(
        serialized,
        "hmux_managed_create_ledger_invalid: final stop receipt is malformed",
    )?;
    if receipt.session_id() != record.session_id || receipt.workspace_id() != record.workspace_id {
        return Err(
            "hmux_managed_create_ledger_invalid: final stop receipt changed ledger identity".into(),
        );
    }
    if let ManagedCreateLedgerRecordState::Completed {
        receipt: create, ..
    } = &record.state
    {
        validate_completed_generation(create, &receipt)?;
    }
    Ok(Some(receipt))
}

/// Finalized retirement is durable even after a caller loses the replacement
/// response. The immutable create key selects the receipt; atomic tip closure
/// still rejects a competing successor without following or stopping it.
#[cfg(any(feature = "local-runtime", test))]
pub fn close_finalized_create(
    discovery_root: &Path,
    identity: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateSuccessorChain>, ManagedCreateAdmissionError> {
    let Some(record) = read_retirement_record(
        discovery_root,
        identity.workspace_id(),
        identity.session_id(),
    )?
    else {
        return Ok(None);
    };
    if record.idempotency_key != identity.idempotency_key() {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_reconcile_authority_unavailable: idempotency identity changed"
                .into(),
        ));
    }
    let Some(receipt) = persisted_final_stop(&record)? else {
        return Ok(None);
    };
    close_stopped_identity(discovery_root, identity, &receipt)
}

/// Close only the finalized creation proved by this stop. The permanent ledger
/// owns its create key, so callers need no extra identity hint or manifest.
/// Legacy sessions without a create ledger have no successor slot to close.
#[cfg(any(feature = "local-runtime", test))]
pub fn close_stopped_creation(
    discovery_root: &Path,
    receipt: &ManagedStopReceipt,
) -> Result<Option<ManagedCreateSuccessorChain>, ManagedCreateAdmissionError> {
    receipt.validate().map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!("hmux_managed_create_ledger_invalid: {error}"))
    })?;
    let Some(record) =
        read_retirement_record(discovery_root, receipt.workspace_id(), receipt.session_id())?
    else {
        return Ok(None);
    };
    let identity = ManagedCreateReconcileRequest::new(
        record.idempotency_key,
        record.session_id,
        record.workspace_id,
    )
    .map_err(|error| ManagedCreateAdmissionError::Ledger(error.to_string()))?;
    close_stopped_identity(discovery_root, &identity, receipt)?
        .map(Some)
        .ok_or_else(|| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_close_conflict: stopped creation is not an exact finalized tip".to_string(),
            )
        })
}

#[cfg(any(feature = "local-runtime", test))]
fn close_stopped_identity(
    discovery_root: &Path,
    identity: &ManagedCreateReconcileRequest,
    receipt: &ManagedStopReceipt,
) -> Result<Option<ManagedCreateSuccessorChain>, ManagedCreateAdmissionError> {
    let fence = ManagedCreateGenerationFence::new(
        receipt.runner_principal(),
        receipt.runner_instance(),
        receipt.channel_epoch(),
        receipt.host_instance_id(),
        receipt.terminal_epoch(),
    )
    .map_err(|error| ManagedCreateAdmissionError::Ledger(error.to_string()))?;
    // This second, mutating boundary rechecks the exact finalized generation
    // while holding the same shard lock as competing successor admission.
    close_retired_create(discovery_root, identity, &fence)
}

pub(super) fn read_retirement_record(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedCreateLedgerRecord>, String> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err("hmux_managed_create_ledger_invalid: directory is unreadable".to_string());
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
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

pub fn checkpoint_retirement_exact(
    discovery_root: &Path,
    receipt: &ManagedStopReceipt,
) -> Result<ManagedCreateRetirement, String> {
    update_retirement_exact(discovery_root, receipt, false)
}

pub fn finalize_retirement_exact(
    discovery_root: &Path,
    receipt: &ManagedStopReceipt,
) -> Result<ManagedCreateRetirement, String> {
    update_retirement_exact(discovery_root, receipt, true)
}

pub(super) fn update_retirement_exact(
    discovery_root: &Path,
    receipt: &ManagedStopReceipt,
    finalize: bool,
) -> Result<ManagedCreateRetirement, String> {
    let retirement = update_retirement_record(discovery_root, receipt, finalize)?;
    // A retired record no longer writes the conversation its Host observed.
    // Read again without the record's lock, so that the conversation shard
    // is taken first; a retry after a crash forgets it then.
    if finalize
        && let Ok(Some(record)) =
            read_retirement_record(discovery_root, receipt.workspace_id(), receipt.session_id())
    {
        forget_released_observation(&discovery_root.join(LEDGER_DIRECTORY), &record);
    }
    Ok(retirement)
}

pub(super) fn update_retirement_record(
    discovery_root: &Path,
    receipt: &ManagedStopReceipt,
    finalize: bool,
) -> Result<ManagedCreateRetirement, String> {
    receipt
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Ok(_) => ensure_private_directory(&directory)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManagedCreateRetirement::NoLedger);
        }
        Err(_) => {
            return Err("hmux_managed_create_ledger_invalid: directory is unreadable".to_string());
        }
    }
    let record_key = logical_key(receipt.workspace_id(), receipt.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(mut record) = shard.records.get(&record_key).cloned() else {
        return Ok(ManagedCreateRetirement::NoLedger);
    };
    validate_record(&record, receipt.workspace_id(), receipt.session_id())?;
    record.state = match &record.state {
        ManagedCreateLedgerRecordState::Completed {
            receipt: create_receipt,
            retired,
            retiring_stop_receipt,
        } => {
            validate_completed_generation(create_receipt, receipt)?;
            if *retired {
                return Ok(ManagedCreateRetirement::Exact);
            }
            validate_retirement_owner(retiring_stop_receipt.as_deref(), receipt, finalize)?;
            ManagedCreateLedgerRecordState::Completed {
                receipt: create_receipt.clone(),
                retired: finalize,
                retiring_stop_receipt: Some(encode_stop_receipt(receipt)?),
            }
        }
        ManagedCreateLedgerRecordState::LaunchReleased {
            host_process,
            starting_generation,
        } => {
            validate_uncompleted_generation(
                discovery_root,
                &record,
                host_process,
                starting_generation.as_deref(),
                receipt,
            )?;
            if finalize {
                return Err(
                    "hmux_managed_create_ledger_invalid: retirement was not checkpointed"
                        .to_string(),
                );
            }
            ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion {
                stop_receipt: encode_stop_receipt(receipt)?,
            }
        }
        ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion { stop_receipt } => {
            validate_same_stop_generation(stop_receipt, receipt)?;
            if finalize {
                ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion {
                    stop_receipt: stop_receipt.clone(),
                }
            } else {
                record.state.clone()
            }
        }
        ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { stop_receipt } => {
            validate_same_stop_generation(stop_receipt, receipt)?;
            return Ok(ManagedCreateRetirement::Exact);
        }
        ManagedCreateLedgerRecordState::RootLineagePending => {
            return Err(
                "hmux_managed_create_ledger_invalid: Root lineage is not yet admitted".to_string(),
            );
        }
        ManagedCreateLedgerRecordState::SuccessorLineagePending => {
            return Err(
                "hmux_managed_create_ledger_invalid: successor lineage is not yet actionable"
                    .to_string(),
            );
        }
        ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified
        | ManagedCreateLedgerRecordState::Prepared
        | ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed => {
            if finalize {
                return Err(
                    "hmux_managed_create_ledger_invalid: retirement was not checkpointed"
                        .to_string(),
                );
            }
            // A current broker reserves `prepared` before checking for an
            // already-running managed generation. When that generation
            // predates the create ledger, the broker deliberately refuses to
            // adopt it and leaves this side-effect-free reservation behind.
            // An exact managed-stop receipt proves the independently fenced
            // predecessor has now exited. Permanently retire the logical ID
            // before allowing the recovery saga to create its fresh target;
            // a concurrent creator still has to CAS this prepared record and
            // therefore cannot release another Host after this checkpoint.
            ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion {
                stop_receipt: encode_stop_receipt(receipt)?,
            }
        }
        ManagedCreateLedgerRecordState::SpawnReserved { .. } => {
            return Err(
                "hmux_managed_create_ledger_invalid: stop does not match a released create generation"
                    .to_string(),
            );
        }
        ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion => {
            return Err(
                "hmux_managed_create_ledger_invalid: abandoned create has no stopped generation"
                    .to_string(),
            );
        }
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission => {
            return Err(
                "hmux_managed_create_ledger_invalid: cleanup-closed create has no stopped generation"
                    .to_string(),
            );
        }
    };
    shard.records.insert(record_key, record);
    write_shard(&directory, &shard_path, &shard)?;
    Ok(ManagedCreateRetirement::Exact)
}

pub(super) fn validate_uncompleted_generation(
    discovery_root: &Path,
    record: &ManagedCreateLedgerRecord,
    host_process: &ProcessDescriptor,
    starting_generation: Option<&ManagedStartingGeneration>,
    stop: &ManagedStopReceipt,
) -> Result<(), String> {
    let root = DiscoveryRoot::open(discovery_root)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let found = root
        .find_manifest_by_session(&record.workspace_id, &record.session_id)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let DiscoveryManifest::Exited(exited) = &found.manifest else {
        return Err(
            "hmux_managed_create_ledger_invalid: stopped uncompleted generation changed"
                .to_string(),
        );
    };
    let common = found.manifest.common();
    let generation = found.manifest.generation();
    if common.session_class != SessionClass::Managed
        || common.claim_linkage.kickoff_action_id.as_deref()
            != Some(record.idempotency_key.as_str())
        || common.host_process.process_id != host_process.process_id
        || common.host_process.start_marker != host_process.start_marker
        || common.lifetime.runner_principal != stop.runner_principal()
        || common.lifetime.runner_instance != stop.runner_instance()
        || common.lifetime.channel_epoch != stop.channel_epoch()
        || generation.host_instance_id != stop.host_instance_id()
        || generation.terminal_epoch.as_deref() != Some(stop.terminal_epoch())
        || starting_generation.is_some_and(|starting| {
            starting.host_process != *host_process
                || starting.provider_process.process_id
                    != exited.tombstone.provider_process.process_id
                || starting.provider_process.start_marker
                    != exited.tombstone.provider_process.start_marker
                || !starting.generation_fence.matches_generation(
                    stop.runner_principal(),
                    stop.runner_instance(),
                    &stop.channel_epoch().to_string(),
                    stop.host_instance_id(),
                    stop.terminal_epoch(),
                )
        })
    {
        return Err(
            "hmux_managed_create_ledger_invalid: stopped uncompleted generation changed"
                .to_string(),
        );
    }
    Ok(())
}

pub(super) fn validate_completed_generation(
    serialized: &str,
    stop: &ManagedStopReceipt,
) -> Result<(), String> {
    let create: ManagedCreateReceipt = serde_json::from_str(serialized).map_err(|_| {
        "hmux_managed_create_ledger_invalid: completed create receipt is malformed".to_string()
    })?;
    create
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let fence = create.generation_fence().ok_or_else(|| {
        "hmux_managed_create_ledger_invalid: completed create receipt has no generation fence"
            .to_string()
    })?;
    if create.workspace_id() != stop.workspace_id()
        || create.session_id() != stop.session_id()
        || !fence.matches_generation(
            stop.runner_principal(),
            stop.runner_instance(),
            &stop.channel_epoch().to_string(),
            stop.host_instance_id(),
            stop.terminal_epoch(),
        )
    {
        return Err(
            "hmux_managed_create_ledger_invalid: stopped generation does not match create receipt"
                .to_string(),
        );
    }
    Ok(())
}

pub(super) fn validate_retirement_owner(
    serialized: Option<&str>,
    receipt: &ManagedStopReceipt,
    finalize: bool,
) -> Result<(), String> {
    match serialized {
        Some(existing) => validate_same_stop_generation(existing, receipt),
        None if finalize => {
            Err("hmux_managed_create_ledger_invalid: retirement was not checkpointed".to_string())
        }
        None => Ok(()),
    }
}

pub(super) fn validate_same_stop_generation(
    serialized: &str,
    receipt: &ManagedStopReceipt,
) -> Result<(), String> {
    let existing = decode_persisted_stop_receipt(
        serialized,
        "hmux_managed_create_ledger_invalid: retiring stop receipt is malformed",
    )?;
    let changed = if existing.stop_id() != receipt.stop_id() {
        Some("stop id")
    } else if existing.workspace_id() != receipt.workspace_id() {
        Some("workspace id")
    } else if existing.session_id() != receipt.session_id() {
        Some("session id")
    } else if existing.runner_principal() != receipt.runner_principal() {
        Some("runner principal")
    } else if existing.runner_instance() != receipt.runner_instance() {
        Some("runner instance")
    } else if existing.channel_epoch() != receipt.channel_epoch() {
        Some("channel epoch")
    } else if existing.host_instance_id() != receipt.host_instance_id() {
        Some("Host instance id")
    } else if existing.terminal_epoch() != receipt.terminal_epoch() {
        Some("terminal epoch")
    } else {
        None
    };
    if let Some(changed) = changed {
        return Err(format!(
            "hmux_managed_create_ledger_invalid: another generation owns retirement ({changed} changed)"
        ));
    }
    Ok(())
}

pub(super) fn encode_stop_receipt(receipt: &ManagedStopReceipt) -> Result<String, String> {
    serde_json::to_string(receipt).map_err(|_| {
        "hmux_managed_create_ledger_failed: stop receipt serialization failed".to_string()
    })
}
