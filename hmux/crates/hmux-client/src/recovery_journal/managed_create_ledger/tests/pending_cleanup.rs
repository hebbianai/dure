use super::*;

#[test]
fn unborn_cleanup_is_one_authority_for_create_and_successor_admission() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-unborn-cleanup",
    )
    .unwrap();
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
    source_reservation.checkpoint_pre_spawn_absence().unwrap();
    source_reservation.abandon_before_completion().unwrap();

    let legacy_digest = request_digest(2);
    let canonical_digest = request_digest(3);
    let target_identity = identity_in_shard(
        source.workspace_id(),
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap(),
        "unborn-target",
    );
    let allocated = ManagedCreateSuccessorIdentity::with_policy_digests(
        target_identity.session_id(),
        target_identity.idempotency_key(),
        &legacy_digest,
        &canonical_digest,
        None,
    )
    .unwrap();
    let ManagedCreateSuccessorLedgerState::Created(expected) =
        reserve_terminal_successor(root.path(), &source, || Ok(allocated.clone())).unwrap()
    else {
        panic!("source must publish one unborn successor")
    };
    let target = ManagedCreateReconcileRequest::new(
        expected.idempotency_key(),
        expected.session_id(),
        source.workspace_id(),
    )
    .unwrap();
    assert!(matches!(
        resolve_successor_chain(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::Pending { .. }
    ));

    claim_unborn_successor_cleanup(root.path(), &target, &expected).unwrap();
    ensure_successor_digest_projection(root.path(), &source, &expected, &canonical_digest, None)
        .unwrap();
    assert_eq!(
        resolve_successor_chain(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
            chain: successor_chain(vec![source.clone(), target.clone()]),
            stop_receipt: None,
        },
        "split-policy projection must not reopen a cleanup-closed target",
    );

    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &canonical_digest,
            None,
            None,
        )
        .unwrap(),
        ManagedCreateLedgerState::Retired
    ));
    let allocations = AtomicUsize::new(0);
    assert_eq!(
        reserve_terminal_successor(root.path(), &target, || {
            allocations.fetch_add(1, Ordering::SeqCst);
            ManagedCreateSuccessorIdentity::new("session-never", "create-never", request_digest(5))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Closed,
    );
    assert_eq!(allocations.load(Ordering::SeqCst), 0);

    let target_key = logical_key(target.workspace_id(), target.session_id());
    let target_index = shard_index(&target_key).unwrap();
    let target_successors = read_successor_shard_or_default(
        &root
            .path()
            .join(LEDGER_DIRECTORY)
            .join(format!("successor_{target_index:02x}.json")),
    )
    .unwrap();
    assert!(
        !target_successors.records.contains_key(&target_key),
        "the create tombstone itself must be the only unborn cleanup authority",
    );
}

#[test]
fn pending_cleanup_fences_stale_launch_then_converges() {
    let root = secure_root();
    let request = ManagedCreateReconcileRequest::new(
        "create-pending",
        "session-pending",
        "workspace-pending-cleanup",
    )
    .unwrap();
    let ManagedCreateLedgerState::Prepared(mut stale_creator) = reserve(
        root.path(),
        request.workspace_id(),
        request.session_id(),
        request.idempotency_key(),
        &request_digest(1),
    )
    .unwrap() else {
        panic!("target must be prepared")
    };
    stale_creator.checkpoint_pre_spawn_absence().unwrap();

    assert_eq!(
        claim_successor_chain_cleanup(root.path(), &request).unwrap(),
        ManagedCreateSuccessorChainResolution::Pending {
            chain: successor_chain(vec![request.clone()]),
        },
    );
    let record_key = logical_key(request.workspace_id(), request.session_id());
    let index = shard_index(&record_key).unwrap();
    let shard_path = root
        .path()
        .join(LEDGER_DIRECTORY)
        .join(format!("shard_{index:02x}.json"));
    assert!(
        !legacy_v2_writer_accepts_shard(&fs::read(&shard_path).unwrap()),
        "a rolling v2 writer must reject the v3 cleanup authority",
    );
    let successor_path = root
        .path()
        .join(LEDGER_DIRECTORY)
        .join(format!("successor_{index:02x}.json"));
    assert!(
        !private_path_exists(&successor_path).unwrap(),
        "v3 cleanup must not publish a sibling successor authority",
    );
    assert!(matches!(
        ledger_record(root.path(), &request)
            .authority
            .unwrap()
            .successor,
        ManagedCreateSuccessorSlotV3::Closed { .. }
    ));
    assert!(matches!(
        reserve(
            root.path(),
            request.workspace_id(),
            request.session_id(),
            request.idempotency_key(),
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Retired
    ));
    let allocations = AtomicUsize::new(0);
    assert_eq!(
        reserve_terminal_successor(root.path(), &request, || {
            allocations.fetch_add(1, Ordering::SeqCst);
            ManagedCreateSuccessorIdentity::new("session-never", "create-never", request_digest(2))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Closed,
    );
    assert_eq!(allocations.load(Ordering::SeqCst), 0);
    let launch_error = stale_creator.mark_spawn_reserved(process(101)).unwrap_err();
    assert!(
        launch_error.contains("hmux_managed_create_retired_exact"),
        "cleanup must fence the first launch effect: {launch_error}",
    );

    let ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(mut recovery) =
        reconcile_identity(root.path(), &request).unwrap()
    else {
        panic!("the cleanup-fenced reservation must remain recoverable")
    };
    recovery.abandon_before_completion().unwrap();
    assert_eq!(
        ledger_record(root.path(), &request).schema_version,
        LEDGER_RECORD_SCHEMA_VERSION,
    );
    assert_eq!(
        claim_successor_chain_cleanup(root.path(), &request).unwrap(),
        ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
            chain: successor_chain(vec![request]),
            stop_receipt: None,
        },
    );
}

#[test]
fn pending_cleanup_fences_a_rolling_v2_writer() {
    let root = secure_root();
    let request = ManagedCreateReconcileRequest::new(
        "create-pending",
        "session-pending",
        "workspace-pending-closure-upgrade",
    )
    .unwrap();
    assert!(matches!(
        reserve(
            root.path(),
            request.workspace_id(),
            request.session_id(),
            request.idempotency_key(),
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
    let ManagedCreateSuccessorInspection::Found {
        source: ManagedCreateSuccessorSourceState::Pending,
        slot: ManagedCreateSuccessorSlot::Vacant(reservation),
        ..
    } = inspect_successor_node(root.path(), &request, None).unwrap()
    else {
        panic!("the legacy pending source must expose a vacant successor slot")
    };
    close_successor_slot(*reservation, &request).unwrap();

    assert!(matches!(
        claim_successor_chain_cleanup(root.path(), &request).unwrap(),
        ManagedCreateSuccessorChainResolution::Pending { .. }
    ));
    let record = ledger_record(root.path(), &request);
    assert_eq!(record.schema_version, LEDGER_RECORD_SCHEMA_VERSION);
    let record_key = logical_key(request.workspace_id(), request.session_id());
    let index = shard_index(&record_key).unwrap();
    let shard_path = root
        .path()
        .join(LEDGER_DIRECTORY)
        .join(format!("shard_{index:02x}.json"));
    assert!(!legacy_v2_writer_accepts_shard(
        &fs::read(shard_path).unwrap()
    ));
}

#[test]
fn cleanup_terminal_observation_cannot_be_followed_by_successor_allocation() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-successor-cleanup-race",
    )
    .unwrap();
    let ManagedCreateLedgerState::Prepared(mut reservation) = reserve(
        root.path(),
        source.workspace_id(),
        source.session_id(),
        source.idempotency_key(),
        &request_digest(1),
    )
    .unwrap() else {
        panic!("source must be prepared")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.abandon_before_completion().unwrap();

    assert_eq!(
        claim_successor_chain_cleanup(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
            chain: successor_chain(vec![source.clone()]),
            stop_receipt: None,
        },
        "stop recovery must first observe the exact terminal source",
    );

    let allocations = AtomicUsize::new(0);
    let late_advance = reserve_terminal_successor(root.path(), &source, || {
        allocations.fetch_add(1, Ordering::SeqCst);
        ManagedCreateSuccessorIdentity::new(
            "session-late-successor",
            "create-late-successor",
            request_digest(2),
        )
    })
    .unwrap();
    assert!(
        !matches!(
            late_advance,
            ManagedCreateSuccessorLedgerState::Created(_)
                | ManagedCreateSuccessorLedgerState::Existing(_)
        ),
        "a cleanup terminal decision must fence a late orphaned advance, got {late_advance:?}",
    );
    assert_eq!(
        allocations.load(Ordering::SeqCst),
        0,
        "the late advance allocator must remain outside the cleanup fence",
    );
}

#[test]
fn pending_cleanup_closes_before_reconcile_can_enable_a_queued_advance() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-pending-cleanup-race",
    )
    .unwrap();
    let ManagedCreateLedgerState::Prepared(mut stale_creator) = reserve(
        root.path(),
        source.workspace_id(),
        source.session_id(),
        source.idempotency_key(),
        &request_digest(1),
    )
    .unwrap() else {
        panic!("source must be prepared")
    };
    stale_creator.checkpoint_pre_spawn_absence().unwrap();

    assert!(matches!(
        claim_successor_chain_cleanup(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::Pending { .. },
    ));

    // Reconciliation may now make the formerly pending create terminal,
    // but the destructive claim already owns the direct successor slot.
    stale_creator.abandon_before_completion().unwrap();
    let allocations = AtomicUsize::new(0);
    assert_eq!(
        reserve_terminal_successor(root.path(), &source, || {
            allocations.fetch_add(1, Ordering::SeqCst);
            ManagedCreateSuccessorIdentity::new(
                "session-late-successor",
                "create-late-successor",
                request_digest(2),
            )
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Closed,
    );
    assert_eq!(allocations.load(Ordering::SeqCst), 0);
}

#[test]
fn cleanup_claim_and_successor_reservation_have_one_atomic_winner() {
    let root = secure_root();
    for index in 0..32 {
        let source = ManagedCreateReconcileRequest::new(
            format!("create-source-{index}"),
            format!("session-source-{index}"),
            "workspace-successor-cleanup-race",
        )
        .unwrap();
        let ManagedCreateLedgerState::Prepared(mut reservation) = reserve(
            root.path(),
            source.workspace_id(),
            source.session_id(),
            source.idempotency_key(),
            &request_digest(1),
        )
        .unwrap() else {
            panic!("source must be prepared")
        };
        reservation.checkpoint_pre_spawn_absence().unwrap();
        reservation.abandon_before_completion().unwrap();

        let start = Arc::new(Barrier::new(3));
        let allocations = Arc::new(AtomicUsize::new(0));
        let cleanup = {
            let root = root.path().to_path_buf();
            let source = source.clone();
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                claim_successor_chain_cleanup(&root, &source).unwrap()
            })
        };
        let advance = {
            let root = root.path().to_path_buf();
            let source = source.clone();
            let start = Arc::clone(&start);
            let allocations = Arc::clone(&allocations);
            thread::spawn(move || {
                start.wait();
                reserve_terminal_successor(&root, &source, || {
                    allocations.fetch_add(1, Ordering::SeqCst);
                    Ok(successor_in_source_shard(
                        &source,
                        &format!("race-target-{index}"),
                        &request_digest(2),
                    ))
                })
                .unwrap()
            })
        };
        start.wait();
        let cleanup = cleanup.join().unwrap();
        let advance = advance.join().unwrap();
        match (cleanup, advance) {
            (
                ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor { .. },
                ManagedCreateSuccessorLedgerState::Closed,
            ) => assert_eq!(allocations.load(Ordering::SeqCst), 0),
            (
                ManagedCreateSuccessorChainResolution::Pending { .. },
                ManagedCreateSuccessorLedgerState::Created(_),
            ) => assert_eq!(allocations.load(Ordering::SeqCst), 1),
            (cleanup, advance) => panic!(
                "cleanup and advance must serialize to one durable winner, got {cleanup:?} and {advance:?}"
            ),
        }
    }
}
