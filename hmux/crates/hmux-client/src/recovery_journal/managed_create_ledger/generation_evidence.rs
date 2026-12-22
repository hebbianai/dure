use super::*;

/// Loads the exact owner-only recovery recipe bound at create admission.
/// `None` means either no logical session exists or it predates recipe storage;
/// rehost callers treat both cases as a typed pre-destructive refusal.
pub fn managed_rehost_recipe(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedRehostSourceRecipe>, String> {
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            );
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, workspace_id, session_id)?;
    let Some(serialized) = record.canonical_rehost_recipe.as_deref() else {
        return Ok(None);
    };
    decode_canonical_rehost_recipe(serialized, workspace_id, session_id).map(Some)
}

/// Loads the immutable create receipt for one live logical generation without
/// reserving or mutating ledger state. Presentation handoff callers use this
/// receipt instead of reconstructing the create idempotency key from a session
/// name or recovery convention.
pub fn completed_create_receipt(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedCreateReceipt>, String> {
    read_completed_generation(discovery_root, workspace_id, session_id, false)
        .map(|evidence| evidence.map(|evidence| evidence.receipt))
}

/// Read an immutable completed create, including one already retiring or
/// retired. This is ancestry evidence, never live or destructive authority.
pub fn historical_create_receipt(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedCreateReceipt>, String> {
    read_completed_generation(discovery_root, workspace_id, session_id, true)
        .map(|evidence| evidence.map(|evidence| evidence.receipt))
}

/// Reads the exact completed source receipt together with the conversation
/// identity persisted by its canonical create admission. This is deliberately
/// not a protocol projection: only Hmux lifecycle brokers consume it.
pub fn completed_generation_evidence(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateCompletedGenerationEvidence>, String> {
    request
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let evidence = read_completed_generation(
        discovery_root,
        request.workspace_id(),
        request.session_id(),
        false,
    )?;
    if evidence
        .as_ref()
        .is_some_and(|evidence| evidence.receipt.idempotency_key() != request.idempotency_key())
    {
        return Err(
            "hmux_managed_create_reconcile_authority_unavailable: idempotency identity changed"
                .to_string(),
        );
    }
    Ok(evidence)
}

pub(super) fn read_completed_generation(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
    include_retired: bool,
) -> Result<Option<ManagedCreateCompletedGenerationEvidence>, String> {
    refuse_legacy_writer(discovery_root)?;
    let bounded = |value: &str| {
        !value.is_empty() && value.len() <= 4_096 && !value.chars().any(char::is_control)
    };
    if !bounded(workspace_id) || !bounded(session_id) {
        return Err("hmux_managed_create_ledger_invalid: identity is malformed".to_string());
    }
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            );
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, workspace_id, session_id)?;
    let ManagedCreateLedgerRecordState::Completed {
        receipt,
        retired,
        retiring_stop_receipt,
    } = &record.state
    else {
        return Ok(None);
    };
    if !include_retired && (*retired || retiring_stop_receipt.is_some()) {
        return Ok(None);
    }
    let receipt: ManagedCreateReceipt = serde_json::from_str(receipt).map_err(|_| {
        "hmux_managed_create_ledger_invalid: completed create receipt is malformed".to_string()
    })?;
    receipt
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    if receipt.workspace_id() != workspace_id
        || receipt.session_id() != session_id
        || receipt.idempotency_key() != record.idempotency_key
        || record
            .conversation_identity
            .as_ref()
            .is_some_and(|identity| identity.provider_id() != receipt.provider_id())
    {
        return Err(
            "hmux_managed_create_ledger_conflict: completed create identity changed".to_string(),
        );
    }
    Ok(Some(ManagedCreateCompletedGenerationEvidence {
        receipt,
        conversation_identity: record.conversation_identity.clone(),
    }))
}

/// Checkpoints the exact provider generation while the Host still owns the
/// Starting lifetime lock. Only the Host process already recorded by the
/// launch-released create intent may publish this evidence.
pub fn checkpoint_starting_generation_exact(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
    idempotency_key: &str,
    generation: ManagedStartingGeneration,
) -> Result<(), String> {
    validate_starting_generation(&generation)?;
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory)?;
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let mut record = shard.records.get(&record_key).cloned().ok_or_else(|| {
        "hmux_managed_create_ledger_invalid: Starting generation has no create intent".to_string()
    })?;
    validate_record(&record, workspace_id, session_id)?;
    if record.idempotency_key != idempotency_key || generation.idempotency_key != idempotency_key {
        return Err(
            "hmux_managed_create_ledger_conflict: Starting generation changed create identity"
                .to_string(),
        );
    }
    let identity = ManagedCreateReconcileRequest::new(idempotency_key, session_id, workspace_id)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    if record_has_direct_cleanup_fence(&record)
        || successor_cleanup_is_closed(
            &directory,
            shard_index(&record_key)?,
            &record_key,
            &identity,
        )
        .map_err(|error| error.to_string())?
    {
        return Err(
            "hmux_managed_create_retired_exact: cleanup closed this create generation".to_string(),
        );
    }
    record.state = match &record.state {
        ManagedCreateLedgerRecordState::LaunchReleased {
            host_process,
            starting_generation,
        } if *host_process == generation.host_process => {
            if starting_generation
                .as_ref()
                .is_some_and(|existing| existing.as_ref() != &generation)
            {
                return Err(
                    "hmux_managed_create_ledger_conflict: Starting generation changed".to_string(),
                );
            }
            ManagedCreateLedgerRecordState::LaunchReleased {
                host_process: host_process.clone(),
                starting_generation: Some(Box::new(generation)),
            }
        }
        ManagedCreateLedgerRecordState::LaunchReleased { .. } => {
            return Err(
                "hmux_managed_create_ledger_conflict: Starting Host generation changed".to_string(),
            );
        }
        _ => {
            return Err(
                "hmux_managed_create_ledger_invalid: Starting generation is not launch-released"
                    .to_string(),
            );
        }
    };
    shard.records.insert(record_key, record);
    write_shard(&directory, &shard_path, &shard)
}

/// Reads exact Starting generation evidence without reopening or mutating the
/// create intent. Missing evidence is a typed `None`, never inferred from a
/// client request or the process table.
pub fn starting_generation(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedStartingGeneration>, String> {
    refuse_legacy_writer(discovery_root)?;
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
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, workspace_id, session_id)?;
    let ManagedCreateLedgerRecordState::LaunchReleased {
        starting_generation: Some(generation),
        ..
    } = &record.state
    else {
        return Ok(None);
    };
    validate_starting_generation(generation)?;
    Ok(Some(generation.as_ref().clone()))
}

/// Reads exact launch-release evidence for an identity-only recovery caller.
/// No provider or generation fence is inferred here; those remain manifest
/// facts that the destructive runtime must match before stopping anything.
pub fn launched_generation_evidence(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateLaunchedGenerationEvidence>, String> {
    request
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err("hmux_managed_create_ledger_invalid: directory is unreadable".to_string());
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(request.workspace_id(), request.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, request.workspace_id(), request.session_id())?;
    if record.idempotency_key != request.idempotency_key() {
        return Err(
            "hmux_managed_create_ledger_conflict: launched generation identity changed".to_string(),
        );
    }
    let ManagedCreateLedgerRecordState::LaunchReleased {
        host_process,
        starting_generation,
    } = &record.state
    else {
        return Ok(None);
    };
    Ok(Some(ManagedCreateLaunchedGenerationEvidence {
        host_process: host_process.clone(),
        conversation_identity: record.conversation_identity.clone(),
        starting_generation: starting_generation.as_deref().cloned(),
    }))
}
