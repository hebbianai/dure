use super::*;
use crate::state_wait::STATE_WAIT;

fn reserve_terminal_successor_with_interleave<F, G>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    allocate: F,
    after_atomic_publish: G,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
    G: FnOnce() -> Result<(), ManagedCreateAdmissionError>,
{
    reserve_terminal_successor_with_conversation_and_interleave(
        discovery_root,
        source,
        None,
        allocate,
        after_atomic_publish,
    )
}

fn downgrade_root_lineage_proof(root: &Path, identity: &ManagedCreateReconcileRequest) {
    let directory = root.join(LEDGER_DIRECTORY);
    let record_key = logical_key(identity.workspace_id(), identity.session_id());
    let (_, shard_path) = shard_paths(&directory, &record_key).unwrap();
    let mut shard = read_shard_or_default(&shard_path).unwrap();
    let Some(ManagedCreateLedgerAuthorityV3 {
        lineage:
            ManagedCreateLineageAuthorityV3::Root {
                legacy_predecessor_absence_proven,
            },
        ..
    }) = shard
        .records
        .get_mut(&record_key)
        .and_then(|record| record.authority.as_mut())
    else {
        panic!("the generation must have direct Root authority")
    };
    *legacy_predecessor_absence_proven = false;
    write_shard(&directory, &shard_path, &shard).unwrap();
}

fn write_successor_shard_one_slot_from_capacity(
    directory: &Path,
    index: usize,
    workspace_id: &str,
    excluded_session_ids: &[&str],
) {
    let mut shard = ManagedCreateSuccessorShard::default();
    let mut candidate = 0_u32;
    while shard.records.len() < MAX_SHARD_RECORDS - 1 {
        let source = ManagedCreateReconcileRequest::new(
            format!("capacity-create-{candidate}"),
            format!("capacity-session-{candidate}"),
            workspace_id,
        )
        .unwrap();
        candidate += 1;
        if excluded_session_ids.contains(&source.session_id()) {
            continue;
        }
        let record_key = logical_key(source.workspace_id(), source.session_id());
        if shard_index(&record_key).unwrap() != index {
            continue;
        }
        let successor = ManagedCreateSuccessorIdentity::new(
            format!("capacity-target-session-{candidate}"),
            format!("capacity-target-create-{candidate}"),
            request_digest(7),
        )
        .unwrap();
        shard.records.insert(
            record_key,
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
    }
    write_successor_shard(
        directory,
        &directory.join(format!("successor_{index:02x}.json")),
        &shard,
    )
    .unwrap();
}

fn fill_create_shard_to_capacity(root: &Path, index: usize, workspace_id: &str) {
    let directory = root.join(LEDGER_DIRECTORY);
    let shard_path = directory.join(format!("shard_{index:02x}.json"));
    let mut shard = read_shard_or_default(&shard_path).unwrap();
    let mut candidate = 0_u32;
    while shard.records.len() < MAX_SHARD_RECORDS {
        let identity = ManagedCreateReconcileRequest::new(
            format!("full-create-{candidate}"),
            format!("full-session-{candidate}"),
            workspace_id,
        )
        .unwrap();
        candidate += 1;
        let record_key = logical_key(identity.workspace_id(), identity.session_id());
        if shard_index(&record_key).unwrap() != index || shard.records.contains_key(&record_key) {
            continue;
        }
        shard.records.insert(
            record_key,
            ManagedCreateLedgerRecord {
                schema_version: LEDGER_RECORD_SCHEMA_VERSION_V2,
                workspace_id: identity.workspace_id().to_string(),
                session_id: identity.session_id().to_string(),
                idempotency_key: identity.idempotency_key().to_string(),
                request_digest: request_digest(0x7f),
                conversation_identity: None,
                conversation_writer_released: false,
                observed_conversation_identity: None,
                observed_conversation_order: None,
                prior_observed_conversations: Vec::new(),
                canonical_rehost_recipe: None,
                created_unix_ms: unix_time_ms(),
                authority: None,
                state: ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission,
            },
        );
    }
    write_shard(&directory, &shard_path, &shard).unwrap();
}

#[test]
fn successor_intent_replays_before_its_source_retires() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-intent-replay",
    )
    .unwrap();
    let first_target = successor_in_source_shard(&source, "first-target", &request_digest(2));
    let retry_target = successor_in_source_shard(&source, "retry-target", &request_digest(2));
    assert_ne!(first_target, retry_target);
    let ManagedCreateLedgerState::Prepared(reservation) = reserve(
        root.path(),
        source.workspace_id(),
        source.session_id(),
        source.idempotency_key(),
        &request_digest(1),
    )
    .unwrap() else {
        panic!("source must be prepared")
    };

    assert_eq!(
        reserve_successor_intent(root.path(), &source, || Ok(first_target.clone())).unwrap(),
        ManagedCreateSuccessorLedgerState::Created(first_target.clone()),
    );
    // The first try stops here: its source is still not terminal.
    drop(reservation);
    assert_eq!(
        reserve_successor_intent(root.path(), &source, || Ok(retry_target)).unwrap(),
        ManagedCreateSuccessorLedgerState::Existing(first_target),
        "a retry before source retirement must not allocate a different target",
    );
}

#[test]
fn successor_intent_replays_after_the_retirement_crash_boundary() {
    let root = secure_root();
    let workspace_id = "workspace-preflight-target-replay";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let first_target = successor_in_source_shard(&source, "first-target", &request_digest(2));
    let retry_target = ManagedCreateSuccessorIdentity::new(
        "session-retry-target",
        "create-retry-target",
        request_digest(2),
    )
    .unwrap();
    let ManagedCreateLedgerState::Prepared(reservation) = reserve(
        root.path(),
        source.workspace_id(),
        source.session_id(),
        source.idempotency_key(),
        &request_digest(1),
    )
    .unwrap() else {
        panic!("source must be prepared")
    };

    assert_eq!(
        reserve_successor_intent(root.path(), &source, || Ok(first_target.clone())).unwrap(),
        ManagedCreateSuccessorLedgerState::Created(first_target.clone()),
    );
    assert!(matches!(
        resolve_successor_chain(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::Pending { .. }
    ));
    let admission_error = admission_error(reserve_successor_with_rehost_recipe_and_conversation(
        root.path(),
        source.workspace_id(),
        first_target.session_id(),
        first_target.idempotency_key(),
        &request_digest(2),
        None,
        None,
    ))
    .to_string();
    assert!(admission_error.contains("predecessor source is not terminal"));
    drop(reservation);
    let ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(mut reservation) =
        reconcile_identity(root.path(), &source).unwrap()
    else {
        panic!("the direct intent must retain the source create lifecycle")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.abandon_before_completion().unwrap();

    let ManagedCreateSuccessorLedgerState::Existing(replayed) =
        reserve_terminal_successor(root.path(), &source, || Ok(retry_target)).unwrap()
    else {
        panic!("retired source must consume its durable successor intent")
    };
    assert_eq!(
        replayed, first_target,
        "a restart after source retirement must not allocate a different target",
    );
    assert!(matches!(
        reserve_successor_with_rehost_recipe_and_conversation(
            root.path(),
            source.workspace_id(),
            replayed.session_id(),
            replayed.idempotency_key(),
            &request_digest(2),
            None,
            None,
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));
}

#[test]
fn unproven_v3_root_successor_intent_recovers_before_source_lock() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-unproven-intent",
        "session-unproven-intent",
        "workspace-unproven-intent",
    )
    .unwrap();
    assert!(matches!(
        reserve(
            root.path(),
            source.workspace_id(),
            source.session_id(),
            source.idempotency_key(),
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));
    downgrade_root_lineage_proof(root.path(), &source);
    let target = successor_in_source_shard(&source, "unproven-intent-target", &request_digest(2));
    let worker_root = root.path().to_path_buf();
    let worker_source = source.clone();
    let worker_target = target.clone();
    let (result_tx, result_rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        result_tx
            .send(reserve_successor_intent(
                &worker_root,
                &worker_source,
                || Ok(worker_target),
            ))
            .unwrap();
    });

    assert_eq!(
        result_rx
            .recv_timeout(STATE_WAIT)
            .expect("Root proof recovery must not reacquire the held source lock")
            .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(target),
    );
    worker.join().unwrap();
}

#[test]
fn unproven_v3_root_terminal_successor_recovers_before_source_lock() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-unproven-terminal",
        "session-unproven-terminal",
        "workspace-unproven-terminal",
    )
    .unwrap();
    abandon_generation(root.path(), &source, &request_digest(1));
    downgrade_root_lineage_proof(root.path(), &source);
    let target = successor_in_source_shard(&source, "unproven-terminal-target", &request_digest(2));
    let worker_root = root.path().to_path_buf();
    let worker_source = source.clone();
    let worker_target = target.clone();
    let (result_tx, result_rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        result_tx
            .send(reserve_terminal_successor(
                &worker_root,
                &worker_source,
                || Ok(worker_target),
            ))
            .unwrap();
    });

    assert_eq!(
        result_rx
            .recv_timeout(STATE_WAIT)
            .expect("Root proof recovery must not reacquire the held source lock")
            .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(target),
    );
    worker.join().unwrap();
}

#[test]
fn successor_intent_owns_capacity_across_source_retirement() {
    let root = secure_root();
    let workspace_id = "workspace-preflight-capacity-race";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let source_key = logical_key(source.workspace_id(), source.session_id());
    let source_index = shard_index(&source_key).unwrap();
    let ManagedCreateLedgerState::Prepared(mut source_reservation) = reserve(
        root.path(),
        source.workspace_id(),
        source.session_id(),
        source.idempotency_key(),
        &request_digest(1),
    )
    .unwrap() else {
        panic!("source must be prepared")
    };
    let target_identity = identity_in_shard(workspace_id, source_index, "preflight-target");
    let expected = successor_for_target(&target_identity, &request_digest(2));

    source_reservation.checkpoint_pre_spawn_absence().unwrap();
    source_reservation.abandon_before_completion().unwrap();
    assert_eq!(
        reserve_successor_intent(root.path(), &source, || Ok(expected.clone())).unwrap(),
        ManagedCreateSuccessorLedgerState::Created(expected.clone()),
    );

    let ManagedCreateSuccessorLedgerState::Existing(replayed) =
        reserve_terminal_successor(root.path(), &source, || Ok(expected.clone())).unwrap()
    else {
        panic!("intent must own one successor slot before source retirement")
    };
    assert_eq!(replayed, expected);
}

#[test]
fn successor_intent_owns_target_create_capacity_before_source_retirement() {
    let root = secure_root();
    let workspace_id = "workspace-target-create-capacity";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let source_key = logical_key(source.workspace_id(), source.session_id());
    let source_index = shard_index(&source_key).unwrap();
    let target = identity_in_shard(workspace_id, source_index, "same-shard-target");
    let target = ManagedCreateSuccessorIdentity::new(
        target.session_id(),
        target.idempotency_key(),
        request_digest(2),
    )
    .unwrap();
    assert!(matches!(
        reserve(
            root.path(),
            source.workspace_id(),
            source.session_id(),
            source.idempotency_key(),
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
    fill_create_shard_to_capacity(root.path(), source_index, workspace_id);

    let error = reserve_successor_intent(root.path(), &source, || Ok(target.clone()))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("hmux_managed_create_ledger_capacity"),
        "target create capacity must fail before source retirement: {error}"
    );
    assert!(matches!(
        reconcile_identity(root.path(), &source).unwrap(),
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(_)
    ));
}

#[test]
fn successor_allocation_skips_an_occupied_same_shard_candidate() {
    let root = secure_root();
    let workspace_id = "workspace-successor-occupied-candidate";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    abandon_generation(root.path(), &source, &request_digest(1));
    let source_index =
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap();
    let occupied = identity_in_shard(workspace_id, source_index, "occupied-candidate");
    let available = identity_in_shard(workspace_id, source_index, "available-candidate");
    assert_ne!(occupied.session_id(), available.session_id());
    assert!(matches!(
        reserve(
            root.path(),
            occupied.workspace_id(),
            occupied.session_id(),
            occupied.idempotency_key(),
            &request_digest(2),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));

    let mut candidates = [
        successor_for_target(&occupied, &request_digest(3)),
        successor_for_target(&available, &request_digest(4)),
    ]
    .into_iter();
    assert_eq!(
        reserve_terminal_successor_with_conversation(root.path(), &source, None, || {
            Ok(candidates
                .next()
                .expect("bounded allocator must not request a third candidate"))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(successor_for_target(
            &available,
            &request_digest(4),
        )),
    );
}

#[test]
fn successor_intent_owns_forward_capacity_across_reverse_publish_crash() {
    let root = secure_root();
    let workspace_id = "workspace-successor-forward-capacity-crash";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let source_key = logical_key(source.workspace_id(), source.session_id());
    let source_index = shard_index(&source_key).unwrap();
    let target_identity = identity_in_shard(workspace_id, source_index, "forward-target");
    let target = successor_for_target(&target_identity, &request_digest(2));
    abandon_generation(root.path(), &source, &request_digest(1));
    let competing_source = identity_in_shard(workspace_id, source_index, "forward-competitor");
    abandon_generation(root.path(), &competing_source, &request_digest(3));
    let directory = root.path().join(LEDGER_DIRECTORY);
    write_successor_shard_one_slot_from_capacity(
        &directory,
        source_index,
        workspace_id,
        &[source.session_id(), competing_source.session_id()],
    );

    let error = reserve_terminal_successor_with_interleave(
        root.path(),
        &source,
        || Ok(target.clone()),
        || {
            Err(ManagedCreateAdmissionError::Ledger(
                "injected crash after reverse publish".to_string(),
            ))
        },
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "injected crash after reverse publish");
    assert!(matches!(
        reserve_terminal_successor(root.path(), &competing_source, || {
            let competing_target =
                identity_in_shard(workspace_id, source_index, "forward-competitor-target");
            Ok(successor_for_target(&competing_target, &request_digest(4)))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(_)
    ));

    assert_eq!(
        reserve_terminal_successor(root.path(), &source, || Ok(target.clone())).unwrap(),
        ManagedCreateSuccessorLedgerState::Existing(target)
    );
}

#[test]
fn successor_atomic_publish_survives_response_loss_and_refuses_racing_root() {
    let root = secure_root();
    let workspace_id = "workspace-successor-claim-crash";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let source_digest = request_digest(1);
    let target_digest = request_digest(2);
    abandon_generation(root.path(), &source, &source_digest);
    let target = identity_in_shard(
        workspace_id,
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap(),
        "claim-crash-target",
    );

    let error = reserve_terminal_successor_with_interleave(
        root.path(),
        &source,
        || Ok(successor_for_target(&target, &target_digest)),
        || {
            Err(ManagedCreateAdmissionError::Ledger(
                "injected crash after first lineage publication".to_string(),
            ))
        },
    )
    .unwrap_err()
    .to_string();
    assert_eq!(error, "injected crash after first lineage publication");

    let root_path = root.path().to_path_buf();
    let racing_target = target.clone();
    let racing_digest = target_digest.clone();
    let root_admission = thread::spawn(move || {
        reserve(
            &root_path,
            racing_target.workspace_id(),
            racing_target.session_id(),
            racing_target.idempotency_key(),
            &racing_digest,
        )
    })
    .join()
    .unwrap();
    let root_error = match root_admission {
        Err(error) => error,
        Ok(_) => panic!("the racing Root create must be rejected"),
    };
    assert!(
        root_error.contains("target lineage is already claimed"),
        "the durable successor claim must defeat a racing Root create: {root_error}",
    );

    assert!(matches!(
        reserve_terminal_successor(root.path(), &source, || {
            ManagedCreateSuccessorIdentity::new(
                target.session_id(),
                target.idempotency_key(),
                &target_digest,
            )
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Existing(_),
    ));
    assert!(matches!(
        reserve_successor_with_rehost_recipe_and_conversation(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &target_digest,
            None,
            None,
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));
}
