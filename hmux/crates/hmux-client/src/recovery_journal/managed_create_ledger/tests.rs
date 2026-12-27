mod abandoned_cleanup;
mod conversation_handoff;
mod conversation_writer;
mod create_record;
mod generation_evidence;
mod launch_release;
mod legacy_successor_index;
mod observed_conversation;
mod older_runtimes;
mod pending_cleanup;
mod predecessor_coverage;
mod retired_cleanup;
mod retirement;
mod root_lineage;
mod successor_chain;
mod successor_intent;

use super::reservation::{
    reserve_with_lineage_admission_with_hooks, reserve_with_lineage_admission_with_interleave,
};
use super::*;
use hmux_runtime_contract::{
    MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
    MANAGED_STOP_QUIESCENT_REQUEST_VERSION, ManagedCreateGenerationFence, ManagedCreateOutcome,
    ManagedCreateRequest, ManagedRehostRecipe, ManagedRehostSourceRecipe, ManagedStopOutcome,
    PermissionMode,
};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;

fn secure_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    root
}

fn request_digest(seed: u8) -> String {
    format!("{seed:02x}").repeat(32)
}

fn admission_error(
    result: Result<ManagedCreateLedgerState, ManagedCreateAdmissionError>,
) -> ManagedCreateAdmissionError {
    match result {
        Err(error) => error,
        Ok(_) => panic!("managed create admission unexpectedly succeeded"),
    }
}

fn process(id: u32) -> ProcessDescriptor {
    ProcessDescriptor {
        process_id: id,
        start_marker: format!("exact-{id}"),
    }
}

fn successor_chain(identities: Vec<ManagedCreateReconcileRequest>) -> ManagedCreateSuccessorChain {
    ManagedCreateSuccessorChain::new(identities, Vec::new())
}

fn ledger_record(
    root: &Path,
    identity: &ManagedCreateReconcileRequest,
) -> ManagedCreateLedgerRecord {
    let record_key = logical_key(identity.workspace_id(), identity.session_id());
    let index = shard_index(&record_key).unwrap();
    let shard = read_shard_or_default(
        &root
            .join(LEDGER_DIRECTORY)
            .join(format!("shard_{index:02x}.json")),
    )
    .unwrap();
    shard.records.get(&record_key).unwrap().clone()
}

fn legacy_v2_writer_accepts_shard(payload: &[u8]) -> bool {
    const LEGACY_STATES: &[&str] = &[
        "pre_spawn_absence_unverified",
        "prepared",
        "pre_spawn_absence_checkpointed",
        "spawn_reserved",
        "launch_released",
        "completed",
        "retiring_before_create_completion",
        "retired_before_create_completion",
        "abandoned_before_create_completion",
        "cleanup_closed_before_create_admission",
    ];
    serde_json::from_slice::<serde_json::Value>(payload).is_ok_and(|shard| {
        shard["schemaVersion"] == LEDGER_SHARD_SCHEMA_VERSION_V2
            && shard["records"].as_object().is_some_and(|records| {
                records.values().all(|record| {
                    record["schemaVersion"] == LEDGER_RECORD_SCHEMA_VERSION_V2
                        && record["state"]
                            .as_str()
                            .is_some_and(|state| LEGACY_STATES.contains(&state))
                })
            })
    })
}

fn abandon_generation(root: &Path, identity: &ManagedCreateReconcileRequest, digest: &str) {
    let ManagedCreateLedgerState::Prepared(mut reservation) = reserve(
        root,
        identity.workspace_id(),
        identity.session_id(),
        identity.idempotency_key(),
        digest,
    )
    .unwrap() else {
        panic!("generation must be prepared")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.abandon_before_completion().unwrap();
}

fn abandon_legacy_generation(root: &Path, identity: &ManagedCreateReconcileRequest, digest: &str) {
    write_retained_v2_generation(
        root,
        identity,
        digest,
        ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion,
    );
}

fn write_retained_v2_generation(
    root: &Path,
    identity: &ManagedCreateReconcileRequest,
    digest: &str,
    state: ManagedCreateLedgerRecordState,
) {
    let directory = root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    assert!(
        !directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists(),
        "a retained v2 fixture must precede predecessor coverage",
    );
    let record_key = logical_key(identity.workspace_id(), identity.session_id());
    let (_, shard_path) = shard_paths(&directory, &record_key).unwrap();
    let mut shard = read_shard_or_default(&shard_path).unwrap();
    assert!(
        shard
            .records
            .values()
            .all(|record| record.schema_version == LEDGER_RECORD_SCHEMA_VERSION_V2),
        "a retained v2 fixture cannot be mixed into a current shard",
    );
    shard.schema_version = LEDGER_SHARD_SCHEMA_VERSION_V2;
    shard.records.insert(
        record_key,
        ManagedCreateLedgerRecord {
            schema_version: LEDGER_RECORD_SCHEMA_VERSION_V2,
            workspace_id: identity.workspace_id().to_string(),
            session_id: identity.session_id().to_string(),
            idempotency_key: identity.idempotency_key().to_string(),
            request_digest: digest.to_string(),
            conversation_identity: None,
            conversation_writer_released: false,
            observed_conversation_identity: None,
            observed_conversation_order: None,
            prior_observed_conversations: Vec::new(),
            canonical_rehost_recipe: None,
            created_unix_ms: unix_time_ms(),
            authority: None,
            state,
        },
    );
    write_shard(&directory, &shard_path, &shard).unwrap();
}

fn publish_legacy_successor_without_chain_bound(
    root: &Path,
    source: &ManagedCreateReconcileRequest,
    target: &ManagedCreateReconcileRequest,
    digest: &str,
) -> ManagedCreateSuccessorIdentity {
    let directory = root.join(LEDGER_DIRECTORY);
    let target_key = logical_key(target.workspace_id(), target.session_id());
    let (_, predecessor_path, _) = predecessor_shard_paths(&directory, &target_key).unwrap();
    let mut predecessors: ManagedCreateSuccessorPredecessorShard =
        read_successor_state_or_default(&predecessor_path).unwrap();
    if matches!(
        predecessors
            .records
            .get(&target_key)
            .map(|record| &record.authority),
        Some(ManagedCreateSuccessorPredecessorAuthority::Root { .. })
    ) {
        predecessors.records.remove(&target_key);
        write_successor_shard(&directory, &predecessor_path, &predecessors).unwrap();
    }
    let source_key = logical_key(source.workspace_id(), source.session_id());
    let source_index = shard_index(&source_key).unwrap();
    let successor_path = directory.join(format!("successor_{source_index:02x}.json"));
    let mut successors = read_successor_shard_or_default(&successor_path).unwrap();
    let successor =
        ManagedCreateSuccessorIdentity::new(target.session_id(), target.idempotency_key(), digest)
            .unwrap();
    successors.records.insert(
        source_key,
        ManagedCreateSuccessorRecord {
            schema_version: SUCCESSOR_LEDGER_SCHEMA_VERSION,
            workspace_id: source.workspace_id().to_string(),
            source_session_id: source.session_id().to_string(),
            source_idempotency_key: source.idempotency_key().to_string(),
            successor: Some(successor.clone()),
            cleanup_closed_unix_ms: None,
            created_unix_ms: unix_time_ms(),
        },
    );
    write_successor_shard(&directory, &successor_path, &successors).unwrap();
    successor
}

fn project_predecessor(
    root: &Path,
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
) {
    reserve_successor_predecessor_projection(&root.join(LEDGER_DIRECTORY), source, successor)
        .unwrap()
        .publish()
        .unwrap();
}

fn predecessor_projection_record(
    directory: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Option<ManagedCreateSuccessorPredecessorAuthority> {
    let target_key = logical_key(target.workspace_id(), target.session_id());
    let (_, path, _) = predecessor_shard_paths(directory, &target_key).unwrap();
    read_successor_state_or_default::<ManagedCreateSuccessorPredecessorShard>(&path)
        .unwrap()
        .records
        .get(&target_key)
        .map(|record| record.authority.clone())
}

fn write_legacy_successor_shard_over_old_record_budget(
    directory: &Path,
    index: usize,
    workspace_id: &str,
) -> Vec<(ManagedCreateReconcileRequest, ManagedCreateReconcileRequest)> {
    const OLD_SCAN_RECORD_LIMIT: usize = 128;
    assert!(
        !directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists(),
        "a retained v2 fixture must be written before coverage is complete",
    );
    let mut successor_shard = ManagedCreateSuccessorShard::default();
    let mut create_shard = ManagedCreateLedgerShard {
        schema_version: LEDGER_SHARD_SCHEMA_VERSION_V2,
        records: BTreeMap::new(),
    };
    let mut edges = Vec::new();
    let mut candidate = 0_u32;
    while successor_shard.records.len() <= OLD_SCAN_RECORD_LIMIT {
        let source = ManagedCreateReconcileRequest::new(
            format!("i{candidate}"),
            format!("s{candidate}"),
            workspace_id,
        )
        .unwrap();
        let record_key = logical_key(source.workspace_id(), source.session_id());
        candidate += 1;
        if shard_index(&record_key).unwrap() != index {
            continue;
        }
        let target = ManagedCreateReconcileRequest::new(
            format!("j{candidate}"),
            format!("t{candidate}"),
            workspace_id,
        )
        .unwrap();
        let successor = ManagedCreateSuccessorIdentity::new(
            target.session_id(),
            target.idempotency_key(),
            request_digest(2),
        )
        .unwrap();
        successor_shard.records.insert(
            record_key.clone(),
            ManagedCreateSuccessorRecord {
                schema_version: SUCCESSOR_LEDGER_SCHEMA_VERSION,
                workspace_id: source.workspace_id().to_string(),
                source_session_id: source.session_id().to_string(),
                source_idempotency_key: source.idempotency_key().to_string(),
                successor: Some(successor),
                cleanup_closed_unix_ms: None,
                created_unix_ms: unix_time_ms(),
            },
        );
        create_shard.records.insert(
            record_key,
            ManagedCreateLedgerRecord {
                schema_version: LEDGER_RECORD_SCHEMA_VERSION_V2,
                workspace_id: source.workspace_id().to_string(),
                session_id: source.session_id().to_string(),
                idempotency_key: source.idempotency_key().to_string(),
                request_digest: request_digest(1),
                conversation_identity: None,
                conversation_writer_released: false,
                observed_conversation_identity: None,
                observed_conversation_order: None,
                prior_observed_conversations: Vec::new(),
                canonical_rehost_recipe: None,
                created_unix_ms: unix_time_ms(),
                authority: None,
                state: ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion,
            },
        );
        edges.push((source, target));
    }
    write_successor_shard(
        directory,
        &directory.join(format!("successor_{index:02x}.json")),
        &successor_shard,
    )
    .unwrap();
    write_shard(
        directory,
        &directory.join(format!("shard_{index:02x}.json")),
        &create_shard,
    )
    .unwrap();
    edges
}

fn identity_in_shard(
    workspace_id: &str,
    index: usize,
    prefix: &str,
) -> ManagedCreateReconcileRequest {
    (0_u32..)
        .map(|candidate| {
            ManagedCreateReconcileRequest::new(
                format!("{prefix}-create-{candidate}"),
                format!("{prefix}-session-{candidate}"),
                workspace_id,
            )
            .unwrap()
        })
        .find(|identity| {
            shard_index(&logical_key(identity.workspace_id(), identity.session_id())).unwrap()
                == index
        })
        .unwrap()
}

fn successor_in_source_shard(
    source: &ManagedCreateReconcileRequest,
    prefix: &str,
    digest: &str,
) -> ManagedCreateSuccessorIdentity {
    let index = shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap();
    let target = identity_in_shard(source.workspace_id(), index, prefix);
    successor_for_target(&target, digest)
}

fn successor_for_target(
    target: &ManagedCreateReconcileRequest,
    digest: &str,
) -> ManagedCreateSuccessorIdentity {
    ManagedCreateSuccessorIdentity::with_policy_digests(
        target.session_id(),
        target.idempotency_key(),
        digest,
        digest,
        None,
    )
    .unwrap()
}

fn complete_and_retire_generation(
    root: &Path,
    identity: &ManagedCreateReconcileRequest,
    digest: &str,
    seed: u32,
    lineage: ManagedCreateLineageAdmission,
) -> ManagedStopReceipt {
    let ManagedCreateLedgerState::Prepared(mut reservation) = reserve_with_lineage_admission(
        root,
        identity.workspace_id(),
        identity.session_id(),
        identity.idempotency_key(),
        digest,
        ManagedCreateLineageContext {
            canonical_rehost_recipe: None,
            conversation_identity: None,
            admission: lineage,
        },
    )
    .unwrap() else {
        panic!("generation must be prepared")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation
        .mark_spawn_reserved(process(1_000 + seed))
        .unwrap();
    reservation.release_with_barrier_proof().unwrap();
    let runner_principal = format!("principal-{seed}");
    let runner_instance = format!("runner-{seed}");
    let host_instance = format!("host-{seed}");
    let terminal_epoch = format!("terminal-{seed}");
    let create = ManagedCreateReceipt::new(
        identity.idempotency_key(),
        identity.session_id(),
        identity.workspace_id(),
        "codex",
        PermissionMode::Default,
        root,
        ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        ManagedCreateGenerationFence::new(
            &runner_principal,
            &runner_instance,
            u64::from(seed),
            &host_instance,
            &terminal_epoch,
        )
        .unwrap(),
    )
    .unwrap();
    reservation
        .complete(serde_json::to_string(&create).unwrap())
        .unwrap();
    let stop = hmux_runtime_contract::ManagedStopRequest::new(
        format!("stop-{seed}"),
        identity.session_id(),
        identity.workspace_id(),
    )
    .unwrap()
    .with_expected_fence(
        &runner_principal,
        &runner_instance,
        u64::from(seed),
        &host_instance,
        &terminal_epoch,
    )
    .unwrap();
    let receipt = ManagedStopReceipt::from_request(
        &stop,
        ManagedStopOutcome::Stopped,
        "managed_provider_stopped",
    )
    .unwrap();
    checkpoint_retirement_exact(root, &receipt).unwrap();
    finalize_retirement_exact(root, &receipt).unwrap();
    receipt
}

fn complete_generation(root: &Path) -> ManagedStopReceipt {
    let ManagedCreateLedgerState::Prepared(mut reservation) = reserve(
        root,
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .unwrap() else {
        panic!("first reservation must be prepared")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.mark_spawn_reserved(process(101)).unwrap();
    reservation.release_with_barrier_proof().unwrap();
    let create = ManagedCreateReceipt::new(
        "create-1",
        "session-1",
        "workspace-1",
        "codex",
        PermissionMode::Default,
        root,
        ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        ManagedCreateGenerationFence::new("principal-1", "runner-1", 7, "host-1", "terminal-1")
            .unwrap(),
    )
    .unwrap();
    reservation
        .complete(serde_json::to_string(&create).unwrap())
        .unwrap();
    let stop = hmux_runtime_contract::ManagedStopRequest::new("stop-1", "session-1", "workspace-1")
        .unwrap()
        .with_expected_fence("principal-1", "runner-1", 7, "host-1", "terminal-1")
        .unwrap();
    ManagedStopReceipt::from_request(
        &stop,
        ManagedStopOutcome::Stopped,
        "managed_provider_stopped",
    )
    .unwrap()
}

fn measure_frozen_predecessor_forward_reads<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    FROZEN_PREDECESSOR_FORWARD_READS.with(|reads| {
        assert_eq!(reads.replace(Some(0)), None);
        let result = operation();
        let measured = reads.replace(None).unwrap();
        (result, measured)
    })
}

fn predecessor_projection(
    discovery_root: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManagedCreateSuccessorPredecessorProjection::Missing);
        }
        Err(_) => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            ));
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let coverage = ensure_successor_predecessor_coverage(&directory)?;
    predecessor_projection_with_coverage(discovery_root, &coverage, target)
}
