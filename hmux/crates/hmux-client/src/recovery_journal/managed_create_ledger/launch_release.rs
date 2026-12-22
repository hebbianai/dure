use super::*;

impl ManagedCreateLedgerReservation {
    /// Resolves replaceable launch colors without changing the immutable
    /// create reservation. A stored rehost source recipe owns its original
    /// presentation seed; ordinary creates use the current request value.
    ///
    /// A recipe that carries no seed does not own one, so it falls through to
    /// the request. Letting `Some(None)` win instead left the session with the
    /// type's default — opaque black — and a TUI that asks for the background
    /// before painting then chose its own dark surface against a themed
    /// terminal (2026-09-01: Codex rendered #1e1e1e under every scheme).
    pub fn resolve_terminal_default_colors(
        &self,
        request_colors: Option<TerminalDefaultColors>,
    ) -> Result<Option<TerminalDefaultColors>, String> {
        self.record
            .canonical_rehost_recipe
            .as_deref()
            .map(|serialized| {
                decode_canonical_rehost_recipe(
                    serialized,
                    &self.record.workspace_id,
                    &self.record.session_id,
                )
                .map(|recipe| recipe.terminal_default_colors())
            })
            .transpose()
            .map(|stored| resolved_launch_colors(stored, request_colors))
    }

    /// Checkpoints absence while discovery maintenance is held, after the
    /// pre-ledger lookup and before any Host child is spawned. Plain legacy
    /// `Prepared` records carry no such proof and remain non-abandonable.
    pub fn checkpoint_pre_spawn_absence(&mut self) -> Result<(), String> {
        match self.record.state {
            ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed => return Ok(()),
            ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified => {}
            ManagedCreateLedgerRecordState::Prepared => {
                return Err(
                    "hmux_managed_create_recovery_required: an earlier prepared reservation has no durable pre-spawn absence proof"
                        .to_string(),
                );
            }
            _ => {
                return Err(
                    "hmux_managed_create_ledger_invalid: pre-spawn absence checkpoint followed launch"
                        .to_string(),
                );
            }
        }
        let mut next = self.record.clone();
        next.state = ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed;
        self.publish(next)
    }

    /// Records the exact inert Host child while it is still blocked on stdin.
    pub fn mark_spawn_reserved(&mut self, host_process: ProcessDescriptor) -> Result<(), String> {
        validate_process(&host_process)?;
        if !matches!(
            self.record.state,
            ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed
        ) {
            return Err(
                "hmux_managed_create_ledger_invalid: spawn reservation changed twice".to_string(),
            );
        }
        let mut next = self.record.clone();
        next.state = ManagedCreateLedgerRecordState::SpawnReserved { host_process };
        self.publish_forward(next)
    }

    /// Publishes exact barrier capability before crossing the durable boundary
    /// after which the launch packet may be sent. Both projections share the
    /// create-shard lock, so a crash leaves either `SpawnReserved`, which is
    /// inert, or `LaunchReleased` with its matching recovery proof.
    pub fn release_with_barrier_proof(&mut self) -> Result<(), String> {
        let ManagedCreateLedgerRecordState::SpawnReserved { host_process } = &self.record.state
        else {
            return Err(
                "hmux_managed_create_ledger_invalid: launch release preceded spawn reservation"
                    .to_string(),
            );
        };
        let mut next = self.record.clone();
        next.state = ManagedCreateLedgerRecordState::LaunchReleased {
            host_process: host_process.clone(),
            starting_generation: None,
        };
        let launch_fingerprint = provider_release_launch_fingerprint(&next)?;
        let _lock = acquire_shard_lock(&self.lock_path)?;
        let mut shard = read_shard_or_default(&self.shard_path)?;
        let index = shard_index(&self.record_key)?;
        validate_shard(&shard, index)?;
        let current = shard.records.get(&self.record_key).ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: reserved record disappeared".to_string()
        })?;
        if record_has_direct_cleanup_fence(current)
            || successor_cleanup_is_closed(
                &self.directory,
                index,
                &self.record_key,
                &ManagedCreateReconcileRequest::new(
                    current.idempotency_key.clone(),
                    current.session_id.clone(),
                    current.workspace_id.clone(),
                )
                .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?,
            )
            .map_err(|error| error.to_string())?
        {
            return Err(
                "hmux_managed_create_retired_exact: cleanup closed this create generation"
                    .to_string(),
            );
        }
        if current != &self.record {
            return Err(
                "hmux_managed_create_ledger_conflict: record advanced concurrently".to_string(),
            );
        }
        let guard_path = provider_release_guard_path(&self.directory, index);
        let mut guards = read_provider_release_guard_shard_or_default(&guard_path)?;
        validate_provider_release_guard_shard(&guards, index)?;
        if guards.records.len() >= MAX_SHARD_RECORDS
            && !guards.records.contains_key(&self.record_key)
        {
            return Err(format!(
                "hmux_managed_provider_release_guard_capacity: shard reached {MAX_SHARD_RECORDS} logical sessions"
            ));
        }
        guards.records.insert(
            self.record_key.clone(),
            ManagedProviderReleaseGuardRecord {
                schema_version: PROVIDER_RELEASE_GUARD_SCHEMA_VERSION,
                launch_fingerprint,
            },
        );
        write_provider_release_guard_shard(&self.directory, &guard_path, &guards)?;
        shard.records.insert(self.record_key.clone(), next.clone());
        write_shard(&self.directory, &self.shard_path, &shard)?;
        self.record = next;
        Ok(())
    }

    /// Reopens only an exact attempt whose live broker or shared reconcile
    /// authority proved all launch effects stopped. Recovered callers must not
    /// infer that proof from Host absence alone.
    pub fn reset_after_definite_pre_ready_failure(&mut self) -> Result<(), String> {
        if !matches!(
            self.record.state,
            ManagedCreateLedgerRecordState::SpawnReserved { .. }
                | ManagedCreateLedgerRecordState::LaunchReleased { .. }
        ) {
            return Err(
                "hmux_managed_create_ledger_invalid: no started launch can be reset".to_string(),
            );
        }
        let mut next = self.record.clone();
        next.state = ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified;
        self.publish_forward(next)
    }

    pub fn complete(&mut self, receipt: String) -> Result<String, String> {
        validate_create_receipt(&receipt)?;
        if !matches!(
            self.record.state,
            ManagedCreateLedgerRecordState::LaunchReleased { .. }
        ) {
            return Err(
                "hmux_managed_create_ledger_invalid: completion preceded launch release"
                    .to_string(),
            );
        }
        let _lock = acquire_shard_lock(&self.lock_path)?;
        let mut shard = read_shard_or_default(&self.shard_path)?;
        validate_shard(&shard, shard_index(&self.record_key)?)?;
        let current = shard.records.get(&self.record_key).ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: reserved record disappeared".to_string()
        })?;
        let current = &with_observation_of(&mut self.record, current)?;
        if current != &self.record {
            match &current.state {
                ManagedCreateLedgerRecordState::Completed {
                    receipt: canonical,
                    retired: false,
                    retiring_stop_receipt: None,
                } => {
                    if !same_record_identity(current, &self.record)
                        || !same_completed_generation(canonical, &receipt)?
                    {
                        return Err(
                            "hmux_managed_create_ledger_conflict: completion changed generation"
                                .to_string(),
                        );
                    }
                    self.record = current.clone();
                    return Ok(canonical.clone());
                }
                ManagedCreateLedgerRecordState::LaunchReleased { .. }
                    if is_exact_host_starting_checkpoint(&self.record, current) => {}
                _ => {
                    return Err(
                        "hmux_managed_create_ledger_conflict: record advanced concurrently"
                            .to_string(),
                    );
                }
            }
        }
        let mut next = current.clone();
        validate_starting_completion(current, &receipt)?;
        next.state = ManagedCreateLedgerRecordState::Completed {
            receipt: receipt.clone(),
            retired: false,
            retiring_stop_receipt: None,
        };
        shard.records.insert(self.record_key.clone(), next.clone());
        write_shard(&self.directory, &self.shard_path, &shard)?;
        self.record = next;
        Ok(receipt)
    }

    /// Publishes a terminal no-create tombstone after the runtime has proved
    /// this exact record never released a live generation, or that its recorded
    /// Host generation and discovery identity are both absent. The CAS rejects
    /// any concurrent launch advancement.
    pub fn abandon_before_completion(&mut self) -> Result<(), String> {
        if !matches!(
            self.record.state,
            ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed
                | ManagedCreateLedgerRecordState::SpawnReserved { .. }
                | ManagedCreateLedgerRecordState::LaunchReleased {
                    starting_generation: None,
                    ..
                }
        ) {
            return Err(
                "hmux_managed_create_ledger_invalid: create generation is not abandonable"
                    .to_string(),
            );
        }
        let mut next = self.record.clone();
        next.conversation_writer_released = next.conversation_identity.is_some();
        next.state = ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion;
        self.publish(next)?;
        forget_released_observation(&self.directory, &self.record);
        Ok(())
    }

    /// Publishes the same terminal tombstone after the runtime retired the
    /// exact checkpointed Starting manifest and proved both recorded process
    /// generations absent. The expected checkpoint keeps this CAS bound to the
    /// evidence that was actually inspected.
    pub fn abandon_starting_before_completion(
        &mut self,
        expected: &ManagedStartingGeneration,
    ) -> Result<(), String> {
        let ManagedCreateLedgerRecordState::LaunchReleased {
            starting_generation: Some(current),
            ..
        } = &self.record.state
        else {
            return Err(
                "hmux_managed_create_ledger_invalid: no Starting generation is abandonable"
                    .to_string(),
            );
        };
        if current.as_ref() != expected {
            return Err(
                "hmux_managed_create_ledger_conflict: Starting generation changed".to_string(),
            );
        }
        let mut next = self.record.clone();
        next.conversation_writer_released = next.conversation_identity.is_some();
        next.state = ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion;
        self.publish(next)?;
        forget_released_observation(&self.directory, &self.record);
        Ok(())
    }

    fn publish(&mut self, next: ManagedCreateLedgerRecord) -> Result<(), String> {
        self.publish_with_cleanup_fence(next, false)
    }

    pub(super) fn publish_forward(
        &mut self,
        next: ManagedCreateLedgerRecord,
    ) -> Result<(), String> {
        self.publish_with_cleanup_fence(next, true)
    }

    fn publish_with_cleanup_fence(
        &mut self,
        next: ManagedCreateLedgerRecord,
        refuse_cleanup_closed: bool,
    ) -> Result<(), String> {
        let _lock = acquire_shard_lock(&self.lock_path)?;
        let mut shard = read_shard_or_default(&self.shard_path)?;
        let index = shard_index(&self.record_key)?;
        validate_shard(&shard, index)?;
        let current = shard.records.get(&self.record_key).ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: reserved record disappeared".to_string()
        })?;
        let current = &with_observation_of(&mut self.record, current)?;
        let mut next = next;
        if next.observed_conversation_identity.is_none() {
            next.observed_conversation_identity = current.observed_conversation_identity.clone();
        }
        if current == &next {
            self.record = next;
            return Ok(());
        }
        if refuse_cleanup_closed && record_has_direct_cleanup_fence(current) {
            return Err(
                "hmux_managed_create_retired_exact: cleanup closed this create generation"
                    .to_string(),
            );
        }
        if current != &self.record {
            let cleanup_only_advanced = !refuse_cleanup_closed
                && same_record_identity(current, &self.record)
                && current.state == self.record.state
                && matches!(
                    (
                        current.authority.as_ref(),
                        self.record.authority.as_ref(),
                    ),
                    (
                        Some(ManagedCreateLedgerAuthorityV3 {
                            lineage: current_lineage,
                            successor: ManagedCreateSuccessorSlotV3::Closed { .. },
                        }),
                        Some(ManagedCreateLedgerAuthorityV3 {
                            lineage: reserved_lineage,
                            successor: ManagedCreateSuccessorSlotV3::Vacant,
                        }),
                    ) if current_lineage == reserved_lineage
                );
            if cleanup_only_advanced {
                let mut merged = next;
                merged.authority = current.authority.clone();
                shard
                    .records
                    .insert(self.record_key.clone(), merged.clone());
                write_shard(&self.directory, &self.shard_path, &shard)?;
                self.record = merged;
                return Ok(());
            }
            return Err(
                "hmux_managed_create_ledger_conflict: record advanced concurrently".to_string(),
            );
        }
        if refuse_cleanup_closed {
            let identity = ManagedCreateReconcileRequest::new(
                current.idempotency_key.clone(),
                current.session_id.clone(),
                current.workspace_id.clone(),
            )
            .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
            if successor_cleanup_is_closed(&self.directory, index, &self.record_key, &identity)
                .map_err(|error| error.to_string())?
            {
                return Err(
                    "hmux_managed_create_retired_exact: cleanup closed this create generation"
                        .to_string(),
                );
            }
        }
        shard.records.insert(self.record_key.clone(), next.clone());
        write_shard(&self.directory, &self.shard_path, &shard)?;
        self.record = next;
        Ok(())
    }
}

pub(super) fn same_record_identity(
    left: &ManagedCreateLedgerRecord,
    right: &ManagedCreateLedgerRecord,
) -> bool {
    left.schema_version == right.schema_version
        && left.workspace_id == right.workspace_id
        && left.session_id == right.session_id
        && left.idempotency_key == right.idempotency_key
        && left.request_digest == right.request_digest
        && left.conversation_identity == right.conversation_identity
        && left.conversation_writer_released == right.conversation_writer_released
        && left.canonical_rehost_recipe == right.canonical_rehost_recipe
        && left.created_unix_ms == right.created_unix_ms
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ManagedProviderReleaseLaunchIdentity<'a> {
    workspace_id: &'a str,
    session_id: &'a str,
    idempotency_key: &'a str,
    request_digest: &'a str,
    conversation_identity: &'a Option<ProviderConversationIdentitySeed>,
    canonical_rehost_recipe: &'a Option<String>,
    created_unix_ms: u64,
    host_process: &'a ProcessDescriptor,
}

/// Fingerprints only the immutable create record identity plus the exact Host
/// generation. Later Starting checkpoints, cleanup projections, and terminal
/// writer release cannot invalidate evidence for this launch.
pub(super) fn provider_release_launch_fingerprint(
    record: &ManagedCreateLedgerRecord,
) -> Result<String, String> {
    let ManagedCreateLedgerRecordState::LaunchReleased { host_process, .. } = &record.state else {
        return Err(
            "hmux_managed_provider_release_guard_invalid: record is not launch-released"
                .to_string(),
        );
    };
    let identity = ManagedProviderReleaseLaunchIdentity {
        workspace_id: &record.workspace_id,
        session_id: &record.session_id,
        idempotency_key: &record.idempotency_key,
        request_digest: &record.request_digest,
        conversation_identity: &record.conversation_identity,
        canonical_rehost_recipe: &record.canonical_rehost_recipe,
        created_unix_ms: record.created_unix_ms,
        host_process,
    };
    let serialized = serde_json::to_string(&identity).map_err(|_| {
        "hmux_managed_provider_release_guard_failed: launch fingerprint serialization failed"
            .to_string()
    })?;
    Ok(request_fingerprint(&[
        "managed-create-provider-release-guard-v1",
        &serialized,
    ]))
}

pub(super) fn matching_provider_release_guard(
    directory: &Path,
    record_key: &str,
    record: &ManagedCreateLedgerRecord,
) -> Result<bool, String> {
    let index = shard_index(record_key)?;
    let path = provider_release_guard_path(directory, index);
    if !private_path_exists(&path)? {
        return Ok(false);
    }
    let guards = read_provider_release_guard_shard_or_default(&path)?;
    validate_provider_release_guard_shard(&guards, index)?;
    let Some(guard) = guards.records.get(record_key) else {
        return Ok(false);
    };
    Ok(guard.launch_fingerprint == provider_release_launch_fingerprint(record)?)
}

/// The current record as a create that reserved `reserved` compares it. The
/// Host keeps the conversation it observed first while the create still
/// advances its record, and an older runtime that rewrites the shard drops
/// it; neither is a conflict, and the field is kept in both. A different
/// observation is.
pub(super) fn with_observation_of(
    reserved: &mut ManagedCreateLedgerRecord,
    current: &ManagedCreateLedgerRecord,
) -> Result<ManagedCreateLedgerRecord, String> {
    let observed = match (
        &reserved.observed_conversation_identity,
        &current.observed_conversation_identity,
    ) {
        (Some(reserved), Some(current)) if reserved != current => {
            return Err(
                "hmux_managed_create_ledger_conflict: observed conversation changed".to_string(),
            );
        }
        (reserved, current) => reserved.clone().or_else(|| current.clone()),
    };
    reserved.observed_conversation_identity = observed.clone();
    let mut current = current.clone();
    current.observed_conversation_identity = observed;
    Ok(current)
}

/// The managed Host is the only writer allowed to add this exact checkpoint
/// after the broker released launch. Let the broker consume that additive
/// evidence when it completes the same launch, while every other concurrent
/// state change remains a conflict.
pub(super) fn is_exact_host_starting_checkpoint(
    broker_record: &ManagedCreateLedgerRecord,
    current: &ManagedCreateLedgerRecord,
) -> bool {
    if !same_record_identity(broker_record, current) {
        return false;
    }
    matches!(
        (&broker_record.state, &current.state),
        (
            ManagedCreateLedgerRecordState::LaunchReleased {
                host_process: broker_host,
                starting_generation: None,
            },
            ManagedCreateLedgerRecordState::LaunchReleased {
                host_process: current_host,
                starting_generation: Some(generation),
            },
        ) if broker_host == current_host && generation.host_process() == current_host
    )
}

pub(super) fn validate_starting_completion(
    record: &ManagedCreateLedgerRecord,
    serialized: &str,
) -> Result<(), String> {
    let ManagedCreateLedgerRecordState::LaunchReleased {
        starting_generation: Some(starting),
        ..
    } = &record.state
    else {
        return Ok(());
    };
    let receipt: ManagedCreateReceipt = serde_json::from_str(serialized).map_err(|_| {
        "hmux_managed_create_ledger_invalid: completed create receipt is malformed".to_string()
    })?;
    receipt.validate().map_err(|error| {
        format!("hmux_managed_create_ledger_invalid: completed create receipt: {error}")
    })?;
    if receipt.idempotency_key() != record.idempotency_key
        || receipt.workspace_id() != record.workspace_id
        || receipt.session_id() != record.session_id
        || receipt.generation_fence() != Some(starting.generation_fence())
        || starting
            .conversation_identity()
            .is_some_and(|identity| identity.provider_id() != receipt.provider_id())
    {
        return Err(
            "hmux_managed_create_ledger_conflict: completion changed Starting generation"
                .to_string(),
        );
    }
    Ok(())
}

pub(super) fn same_completed_generation(left: &str, right: &str) -> Result<bool, String> {
    let left: ManagedCreateReceipt = serde_json::from_str(left).map_err(|_| {
        "hmux_managed_create_ledger_invalid: canonical create receipt is malformed".to_string()
    })?;
    let right: ManagedCreateReceipt = serde_json::from_str(right).map_err(|_| {
        "hmux_managed_create_ledger_invalid: competing create receipt is malformed".to_string()
    })?;
    left.validate().map_err(|error| {
        format!("hmux_managed_create_ledger_invalid: canonical create receipt: {error}")
    })?;
    right.validate().map_err(|error| {
        format!("hmux_managed_create_ledger_invalid: competing create receipt: {error}")
    })?;
    Ok(left.idempotency_key() == right.idempotency_key()
        && left.session_id() == right.session_id()
        && left.workspace_id() == right.workspace_id()
        && left.provider_id() == right.provider_id()
        && left.permission_mode() == right.permission_mode()
        && left.discovery_root() == right.discovery_root()
        && left.generation_fence() == right.generation_fence())
}
