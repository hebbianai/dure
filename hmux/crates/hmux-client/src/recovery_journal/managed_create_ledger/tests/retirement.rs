use super::*;

#[test]
fn session_retirement_observation_uses_the_permanent_owner_without_discovery() {
    use ManagedSessionRetirementObservation::{Finalized, NoLedger, NotFinalized};

    let root = secure_root();
    let observe = || observe_session_retirement(root.path(), "workspace-1", "session-1");
    assert_eq!(observe().unwrap(), NoLedger);
    assert!(!root.path().join(LEDGER_DIRECTORY).exists());
    let receipt = complete_generation(root.path());
    assert_eq!(observe().unwrap(), NotFinalized);
    checkpoint_retirement_exact(root.path(), &receipt).unwrap();
    assert_eq!(observe().unwrap(), NotFinalized);
    finalize_retirement_exact(root.path(), &receipt).unwrap();
    let expected = Finalized {
        receipt: Box::new(receipt.clone()),
    };
    let (_, shard_path) = shard_paths(
        &root.path().join(LEDGER_DIRECTORY),
        &logical_key("workspace-1", "session-1"),
    )
    .unwrap();
    let before = fs::read(&shard_path).unwrap();
    assert!(!root.path().join(".recovery").exists());
    assert!(
        !root
            .path()
            .join(
                SessionLookupKey::new("workspace-1", "session-1")
                    .unwrap()
                    .relative_path()
            )
            .exists()
    );
    for _ in 0..2 {
        assert_eq!(observe().unwrap(), expected);
        #[cfg(feature = "local-runtime")]
        assert_eq!(
            crate::LocalSessionCatalog::new(root.path())
                .read_managed_session_retirement("session-1", "workspace-1")
                .unwrap(),
            expected
        );
    }
    assert_eq!(fs::read(&shard_path).unwrap(), before);
    assert_eq!(
        serde_json::to_value(&expected).unwrap(),
        serde_json::json!({"kind": "finalized", "receipt": receipt})
    );
    assert_eq!(
        closed_retired_chain(
            root.path(),
            &ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1").unwrap(),
        )
        .unwrap(),
        None,
        "observing exact retirement must not close a logical successor slot"
    );
    assert_eq!(
        observe_session_retirement(root.path(), "another-workspace", "session-1").unwrap(),
        NoLedger
    );
    assert_eq!(
        observe_session_retirement(root.path(), "workspace-1", "another-session").unwrap(),
        NoLedger
    );
}

#[cfg(feature = "local-runtime")]
#[test]
fn session_retirement_observation_refuses_competing_final_and_unfinished_owners() {
    let canonical = secure_root();
    let compatibility = secure_root();
    let receipt = complete_generation(compatibility.path());
    checkpoint_retirement_exact(compatibility.path(), &receipt).unwrap();
    finalize_retirement_exact(compatibility.path(), &receipt).unwrap();
    let catalog = crate::LocalSessionCatalog::with_read_only_discovery_roots(
        canonical.path(),
        vec![compatibility.path().to_path_buf()],
    )
    .unwrap();
    assert_eq!(
        catalog
            .read_managed_session_retirement("session-1", "workspace-1")
            .unwrap(),
        ManagedSessionRetirementObservation::Finalized {
            receipt: Box::new(receipt),
        }
    );
    assert!(!canonical.path().join(LEDGER_DIRECTORY).exists());
    complete_generation(canonical.path());
    assert!(
        catalog
            .read_managed_session_retirement("session-1", "workspace-1")
            .unwrap_err()
            .to_string()
            .contains("competing discovery")
    );
}

#[test]
fn session_retirement_observation_refuses_receipts_outside_the_recorded_generation() {
    for field in [
        "sessionId",
        "workspaceId",
        "runnerPrincipal",
        "runnerInstance",
        "channelEpoch",
        "hostInstanceId",
        "terminalEpoch",
    ] {
        let root = secure_root();
        let receipt = complete_generation(root.path());
        checkpoint_retirement_exact(root.path(), &receipt).unwrap();
        finalize_retirement_exact(root.path(), &receipt).unwrap();
        let (_, shard_path) = shard_paths(
            &root.path().join(LEDGER_DIRECTORY),
            &logical_key("workspace-1", "session-1"),
        )
        .unwrap();
        let mut shard = read_shard_or_default(&shard_path).unwrap();
        let record = shard
            .records
            .get_mut(&logical_key("workspace-1", "session-1"))
            .unwrap();
        let ManagedCreateLedgerRecordState::Completed {
            retiring_stop_receipt,
            ..
        } = &mut record.state
        else {
            panic!("fixture must retain its completed creation");
        };
        let mut corrupted = serde_json::to_value(receipt).unwrap();
        corrupted[field] = if field == "channelEpoch" {
            8.into()
        } else {
            format!("wrong-{field}").into()
        };
        *retiring_stop_receipt = Some(serde_json::to_string(&corrupted).unwrap());
        fs::write(&shard_path, serde_json::to_vec(&shard).unwrap()).unwrap();
        let before = fs::read(&shard_path).unwrap();
        assert!(
            observe_session_retirement(root.path(), "workspace-1", "session-1").is_err(),
            "changed {field} must not become authoritative retirement evidence"
        );
        assert_eq!(fs::read(&shard_path).unwrap(), before);
    }
}

#[test]
fn retired_generation_keeps_its_final_exact_stop_receipt() {
    let root = secure_root();
    let stop = complete_generation(root.path());
    checkpoint_retirement_exact(root.path(), &stop).unwrap();
    finalize_retirement_exact(root.path(), &stop).unwrap();
    let reconcile = ManagedStopReconcileRequest::from_stop_request(
        &hmux_runtime_contract::ManagedStopRequest::new(
            stop.stop_id(),
            stop.session_id(),
            stop.workspace_id(),
        )
        .unwrap()
        .with_expected_fence(
            stop.runner_principal(),
            stop.runner_instance(),
            stop.channel_epoch(),
            stop.host_instance_id(),
            stop.terminal_epoch(),
        )
        .unwrap(),
    )
    .unwrap();

    assert_eq!(
        final_stop_receipt(root.path(), &reconcile).unwrap(),
        Some(stop.clone())
    );
    assert_eq!(
        crate::recovery_journal::managed_stop::read_completed(root.path(), &reconcile).unwrap(),
        Some(stop)
    );

    let other_operation = ManagedStopReconcileRequest::from_stop_request(
        &hmux_runtime_contract::ManagedStopRequest::new(
            "another-stop-operation",
            "session-1",
            "workspace-1",
        )
        .unwrap()
        .with_expected_fence("principal-1", "runner-1", 7, "host-1", "terminal-1")
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        final_stop_receipt(root.path(), &other_operation).unwrap(),
        None,
        "a receipt owned by another stop operation is not a reconcile match"
    );
    assert_eq!(
        crate::recovery_journal::managed_stop::read_completed(root.path(), &other_operation)
            .unwrap(),
        None
    );
}

#[test]
fn final_retirement_is_readable_before_stop_journal_completion() {
    use crate::recovery_journal::{RecoveryReservationState, managed_stop, reserve_prepared};

    let root = secure_root();
    let receipt = complete_generation(root.path());
    let request = hmux_runtime_contract::ManagedStopRequest::new(
        receipt.stop_id(),
        receipt.session_id(),
        receipt.workspace_id(),
    )
    .unwrap()
    .with_expected_fence(
        receipt.runner_principal(),
        receipt.runner_instance(),
        receipt.channel_epoch(),
        receipt.host_instance_id(),
        receipt.terminal_epoch(),
    )
    .unwrap();
    let identity = managed_stop::identity(
        receipt.stop_id(),
        receipt.session_id(),
        receipt.workspace_id(),
    );
    let RecoveryReservationState::Pending(mut reservation) = reserve_prepared(
        root.path(),
        identity,
        Some(serde_json::to_string(&request).unwrap()),
    )
    .unwrap() else {
        panic!("fixture must retain a pending stop journal");
    };
    reservation
        .checkpoint_source_stop_receipt(serde_json::to_string(&receipt).unwrap())
        .unwrap();
    checkpoint_retirement_exact(root.path(), &receipt).unwrap();
    let reconciliation = ManagedStopReconcileRequest::from_stop_request(&request).unwrap();
    assert_eq!(
        managed_stop::read_completed(root.path(), &reconciliation).unwrap(),
        None,
        "a checkpoint is not final retirement"
    );
    let journal_before = fs::read(reservation.record_path.as_ref()).unwrap();
    finalize_retirement_exact(root.path(), &receipt).unwrap();
    for _ in 0..2 {
        assert_eq!(
            managed_stop::read_completed(root.path(), &reconciliation).unwrap(),
            Some(receipt.clone()),
            "the final ledger receipt survives a crash before journal completion"
        );
    }
    assert_eq!(
        fs::read(reservation.record_path.as_ref()).unwrap(),
        journal_before,
        "completion observation must not advance the pending journal"
    );
}

#[test]
fn archived_untouched_guard_receipt_does_not_block_gc_inventory() {
    let root = secure_root();
    let stop = complete_generation(root.path());
    checkpoint_retirement_exact(root.path(), &stop).unwrap();

    let directory = root.path().join(LEDGER_DIRECTORY);
    let record_key = logical_key("workspace-1", "session-1");
    let (_, shard_path) = shard_paths(&directory, &record_key).unwrap();
    let mut shard = read_shard_or_default(&shard_path).unwrap();
    let record = shard.records.get_mut(&record_key).unwrap();
    let ManagedCreateLedgerRecordState::Completed {
        retiring_stop_receipt: Some(serialized),
        ..
    } = &mut record.state
    else {
        panic!("checkpointed retirement must retain its exact stop receipt")
    };
    let mut archived = serde_json::from_str::<serde_json::Value>(serialized).unwrap();
    archived["schemaVersion"] = serde_json::json!(3);
    archived["requireUntouchedAgent"] = serde_json::json!(true);
    *serialized = serde_json::to_string(&archived).unwrap();
    write_shard(&directory, &shard_path, &shard).unwrap();

    let protected = pending_session_paths(root.path()).unwrap();
    assert_eq!(
        protected,
        BTreeSet::from([SessionLookupKey::new("workspace-1", "session-1")
            .unwrap()
            .relative_path(),]),
        "a retired protocol guard must not make the complete ledger unreadable",
    );
    assert_eq!(
        finalize_retirement_exact(root.path(), &stop).unwrap(),
        ManagedCreateRetirement::Exact,
    );
}

#[test]
fn completed_unretired_gc_protection_requires_a_valid_full_fence() {
    let root = secure_root();
    complete_generation(root.path());
    let directory = root.path().join(LEDGER_DIRECTORY);
    let record_key = logical_key("workspace-1", "session-1");
    let (_, shard_path) = shard_paths(&directory, &record_key).unwrap();
    let original = read_shard_or_default(&shard_path).unwrap();

    let mut missing_fence = original.clone();
    let record = missing_fence.records.get_mut(&record_key).unwrap();
    let ManagedCreateLedgerRecordState::Completed { receipt, .. } = &mut record.state else {
        panic!("fixture must complete its create record")
    };
    let mut value: serde_json::Value = serde_json::from_str(receipt).unwrap();
    value.as_object_mut().unwrap().remove("generationFence");
    *receipt = serde_json::to_string(&value).unwrap();
    write_shard(&directory, &shard_path, &missing_fence).unwrap();
    let error = pending_session_paths(root.path()).unwrap_err();
    assert!(error.contains("has no generation fence"), "{error}");

    let mut malformed = original;
    let record = malformed.records.get_mut(&record_key).unwrap();
    let ManagedCreateLedgerRecordState::Completed { receipt, .. } = &mut record.state else {
        panic!("fixture must complete its create record")
    };
    *receipt = "{}".to_string();
    write_shard(&directory, &shard_path, &malformed).unwrap();
    let error = pending_session_paths(root.path()).unwrap_err();
    assert!(error.contains("receipt is malformed"), "{error}");
}

#[test]
fn unsupported_archived_stop_receipt_stays_fail_closed() {
    let root = secure_root();
    let stop = complete_generation(root.path());
    let mut archived = serde_json::to_value(stop).unwrap();
    archived["schemaVersion"] = serde_json::json!(3);
    archived["requireUntouchedAgent"] = serde_json::json!(false);

    let error =
        decode_persisted_stop_receipt(&serde_json::to_string(&archived).unwrap(), "malformed")
            .unwrap_err();
    assert!(error.contains("unsupported schema"), "{error}");
}

#[test]
fn exact_stop_retires_a_pre_ledger_generation_without_reopening_create() {
    let root = secure_root();
    let ManagedCreateLedgerState::Prepared(mut stale_creator) = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .unwrap() else {
        panic!("pre-ledger adoption attempt must remain prepared")
    };
    let stop = ManagedStopReceipt::from_request(
        &hmux_runtime_contract::ManagedStopRequest::new(
            "stop-pre-ledger",
            "session-1",
            "workspace-1",
        )
        .unwrap()
        .with_expected_fence("principal-1", "runner-1", 7, "host-1", "terminal-1")
        .unwrap(),
        ManagedStopOutcome::Stopped,
        "managed_provider_stopped",
    )
    .unwrap();

    let direct_finalize = finalize_retirement_exact(root.path(), &stop)
        .expect_err("a prepared predecessor must checkpoint its exact stop first");
    assert!(
        direct_finalize.contains("retirement was not checkpointed"),
        "{direct_finalize}",
    );
    assert_eq!(
        checkpoint_retirement_exact(root.path(), &stop).unwrap(),
        ManagedCreateRetirement::Exact,
    );
    assert!(
        stale_creator.mark_spawn_reserved(process(101)).is_err(),
        "a concurrent prepared creator must lose once exact retirement is durable",
    );
    finalize_retirement_exact(root.path(), &stop).unwrap();
    assert!(matches!(
        reserve(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Retired,
    ));

    let changed = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "changed-create",
        &request_digest(2),
    )
    .err()
    .expect("retired pre-ledger identity must never accept another launch");
    assert!(changed.contains("idempotency_conflict"), "{changed}");
}

#[test]
fn logical_session_never_retargets_a_changed_request() {
    let root = secure_root();
    let stop = complete_generation(root.path());
    checkpoint_retirement_exact(root.path(), &stop).unwrap();
    finalize_retirement_exact(root.path(), &stop).unwrap();
    for digest in [request_digest(2), request_digest(3), request_digest(1)] {
        let key = if digest == request_digest(1) {
            "changed-idempotency"
        } else {
            "create-successor"
        };
        let error = match reserve(root.path(), "workspace-1", "session-1", key, &digest) {
            Err(error) => error,
            Ok(_) => panic!("retired logical session must never retarget"),
        };
        assert!(error.contains("idempotency_conflict"), "{error}");
    }
    assert!(matches!(
        reserve(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Retired
    ));
}

#[test]
fn retirement_blocks_changed_request_before_and_after_completion() {
    let root = secure_root();
    let stop = complete_generation(root.path());
    checkpoint_retirement_exact(root.path(), &stop).unwrap();
    let conflict = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-2",
        &request_digest(2),
    )
    .err()
    .expect("retirement checkpoint must reject a changed create");
    assert!(conflict.contains("idempotency_conflict"));
    finalize_retirement_exact(root.path(), &stop).unwrap();
    let conflict = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-2",
        &request_digest(2),
    )
    .err()
    .expect("retired logical session must remain immutable");
    assert!(conflict.contains("idempotency_conflict"));
}
