use super::*;

#[test]
fn spawn_reservation_and_launch_release_are_distinct_durable_states() {
    let root = secure_root();
    let ManagedCreateLedgerState::Prepared(mut reservation) = reserve(
        root.path(),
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
    drop(reservation);
    assert!(matches!(
        reserve(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::SpawnReserved { .. }
    ));
    let ManagedCreateLedgerState::SpawnReserved {
        mut reservation, ..
    } = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .unwrap()
    else {
        panic!("spawn reservation must replay")
    };
    reservation.release_with_barrier_proof().unwrap();
    drop(reservation);
    assert!(matches!(
        reconcile_identity(
            root.path(),
            &ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1",).unwrap(),
        )
        .unwrap(),
        ManagedCreateReconcileLedgerState::LaunchReleased {
            provider_release_guard: true,
            ..
        }
    ));
}

#[test]
fn release_guard_is_durable_before_launch_release_record() {
    let root = secure_root();
    let ManagedCreateLedgerState::Prepared(mut reservation) = reserve(
        root.path(),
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

    let directory = root.path().join(LEDGER_DIRECTORY);
    let record_key = logical_key("workspace-1", "session-1");
    let index = shard_index(&record_key).unwrap();
    let ledger_temporary = directory.join(format!(".shard_{index:02x}.tmp"));
    fs::create_dir(&ledger_temporary).unwrap();

    assert!(reservation.release_with_barrier_proof().is_err());
    let record = ledger_record(
        root.path(),
        &ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1").unwrap(),
    );
    assert!(matches!(
        record.state,
        ManagedCreateLedgerRecordState::SpawnReserved { .. }
    ));
    let guards = read_provider_release_guard_shard_or_default(&provider_release_guard_path(
        &directory, index,
    ))
    .unwrap();
    assert!(guards.records.contains_key(&record_key));

    fs::remove_dir(&ledger_temporary).unwrap();
    reservation.release_with_barrier_proof().unwrap();
    assert!(matches!(
        reconcile_identity(
            root.path(),
            &ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1",).unwrap(),
        )
        .unwrap(),
        ManagedCreateReconcileLedgerState::LaunchReleased {
            provider_release_guard: true,
            ..
        }
    ));
}

#[test]
fn guardless_legacy_launch_release_never_inherits_a_stale_guard() {
    let root = secure_root();
    let ManagedCreateLedgerState::Prepared(mut reservation) = reserve(
        root.path(),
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
    reservation
        .reset_after_definite_pre_ready_failure()
        .unwrap();
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.mark_spawn_reserved(process(102)).unwrap();
    let mut legacy_release = reservation.record.clone();
    legacy_release.state = ManagedCreateLedgerRecordState::LaunchReleased {
        host_process: process(102),
        starting_generation: None,
        receipt_policy: None,
    };
    reservation.publish_forward(legacy_release).unwrap();
    assert!(matches!(
        reconcile_identity(
            root.path(),
            &ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1",).unwrap(),
        )
        .unwrap(),
        ManagedCreateReconcileLedgerState::LaunchReleased {
            provider_release_guard: false,
            ..
        }
    ));
}
