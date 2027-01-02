use super::*;

fn starting_generation_fixture(provider_process_id: u32) -> ManagedStartingGeneration {
    ManagedStartingGeneration::new(
        "create-1",
        process(101),
        process(provider_process_id),
        ManagedCreateGenerationFence::new("principal-1", "runner-1", 7, "host-1", "terminal-1")
            .unwrap(),
        LocalEndpoint {
            kind: hmux_host::local_discovery::LocalEndpointKind::UnixSocket,
            address: "/tmp/session-1.sock".into(),
        },
        "capability-1",
        Some(ProviderConversationIdentitySeed::new("codex", "conversation-1").unwrap()),
    )
    .unwrap()
}

fn create_receipt(root: &Path, terminal_epoch: &str) -> String {
    serde_json::to_string(
        &ManagedCreateReceipt::new(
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
            ManagedCreateGenerationFence::new(
                "principal-1",
                "runner-1",
                7,
                "host-1",
                terminal_epoch,
            )
            .unwrap(),
        )
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn exact_host_starting_checkpoint_is_idempotent_and_completes_once() {
    let root = secure_root();
    let ManagedCreateLedgerState::Prepared(mut broker) = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .unwrap() else {
        panic!("first reservation must be prepared")
    };
    broker.checkpoint_pre_spawn_absence().unwrap();
    broker.mark_spawn_reserved(process(101)).unwrap();
    broker.release_with_barrier_proof().unwrap();
    let starting = starting_generation_fixture(202)
        .with_provider_containment(ManagedStartingProviderContainment::PosixSessionV1)
        .unwrap();

    checkpoint_starting_generation_exact(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        starting.clone(),
    )
    .unwrap();
    checkpoint_starting_generation_exact(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        starting.clone(),
    )
    .unwrap();
    assert_eq!(
        starting_generation(root.path(), "workspace-1", "session-1")
            .unwrap()
            .unwrap(),
        starting
    );

    let receipt = create_receipt(root.path(), "terminal-1");
    assert_eq!(broker.complete(receipt.clone()).unwrap(), receipt);
    assert!(matches!(
        reserve(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Completed(_)
    ));
}

#[test]
fn pending_cleanup_fences_host_starting_checkpoint_before_provider_release() {
    let root = secure_root();
    let request =
        ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1").unwrap();
    let ManagedCreateLedgerState::Prepared(mut broker) = reserve(
        root.path(),
        request.workspace_id(),
        request.session_id(),
        request.idempotency_key(),
        &request_digest(1),
    )
    .unwrap() else {
        panic!("first reservation must be prepared")
    };
    broker.checkpoint_pre_spawn_absence().unwrap();
    broker.mark_spawn_reserved(process(101)).unwrap();
    broker.release_with_barrier_proof().unwrap();

    assert_eq!(
        claim_successor_chain_cleanup(root.path(), &request).unwrap(),
        ManagedCreateSuccessorChainResolution::Pending {
            chain: successor_chain(vec![request.clone()]),
        },
    );

    let mut provider_effect_released = false;
    let checkpoint = checkpoint_starting_generation_exact(
        root.path(),
        request.workspace_id(),
        request.session_id(),
        request.idempotency_key(),
        starting_generation_fixture(202),
    );
    if checkpoint.is_ok() {
        provider_effect_released = true;
    }
    assert_eq!(
        checkpoint.unwrap_err(),
        "hmux_managed_create_retired_exact: cleanup closed this create generation",
    );
    assert!(!provider_effect_released);
    assert_eq!(
        starting_generation(root.path(), request.workspace_id(), request.session_id()).unwrap(),
        None,
    );
}

#[test]
fn starting_checkpoint_and_completion_refuse_changed_generations() {
    let root = secure_root();
    let ManagedCreateLedgerState::Prepared(mut broker) = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .unwrap() else {
        panic!("first reservation must be prepared")
    };
    broker.checkpoint_pre_spawn_absence().unwrap();
    broker.mark_spawn_reserved(process(101)).unwrap();
    broker.release_with_barrier_proof().unwrap();
    checkpoint_starting_generation_exact(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        starting_generation_fixture(202),
    )
    .unwrap();

    let checkpoint_error = checkpoint_starting_generation_exact(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        starting_generation_fixture(303),
    )
    .unwrap_err();
    assert!(checkpoint_error.contains("Starting generation changed"));
    let completion_error = broker
        .complete(create_receipt(root.path(), "terminal-changed"))
        .unwrap_err();
    assert!(completion_error.contains("completion changed Starting generation"));
}

#[test]
fn starting_generation_reconcile_is_pending_and_preserves_the_record() {
    let root = secure_root();
    let ManagedCreateLedgerState::Prepared(mut reservation) = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .unwrap() else {
        panic!("the first reservation must be prepared")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.mark_spawn_reserved(process(101)).unwrap();
    reservation.release_with_barrier_proof().unwrap();
    checkpoint_starting_generation_exact(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        starting_generation_fixture(202),
    )
    .unwrap();
    let request =
        ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1").unwrap();

    let ManagedCreateReconcileLedgerState::LaunchReleased {
        starting_generation: Some(reconciled),
        ..
    } = reconcile_identity(root.path(), &request).unwrap()
    else {
        panic!("Starting evidence must remain a typed launch-release state")
    };
    assert_eq!(reconciled.provider_process(), &process(202));
    assert_eq!(
        starting_generation(root.path(), "workspace-1", "session-1")
            .unwrap()
            .unwrap()
            .provider_process(),
        &process(202)
    );
}

#[test]
fn exact_completed_receipt_replay_does_not_mutate_covered_ledger() {
    let root = secure_root();
    complete_generation(root.path());
    let directory = root.path().join(LEDGER_DIRECTORY);
    let entries_before = fs::read_dir(&directory)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| {
            let metadata = entry.metadata().unwrap();
            (
                entry.file_name(),
                (
                    metadata.dev(),
                    metadata.ino(),
                    metadata.size(),
                    metadata.mtime(),
                    metadata.mtime_nsec(),
                ),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let ManagedCreateLedgerState::Completed(_) = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .unwrap() else {
        panic!("completion must replay")
    };
    assert_eq!(
        fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| {
                let metadata = entry.metadata().unwrap();
                (
                    entry.file_name(),
                    (
                        metadata.dev(),
                        metadata.ino(),
                        metadata.size(),
                        metadata.mtime(),
                        metadata.mtime_nsec(),
                    ),
                )
            })
            .collect::<BTreeMap<_, _>>(),
        entries_before,
        "an exact replay must not rewrite or allocate covered ledger files",
    );
    assert_eq!(
        (0..LEDGER_SHARDS)
            .filter(|index| directory.join(format!("shard_{index:02x}.json")).exists())
            .count(),
        LEDGER_SHARDS,
        "coverage permanently materializes every create shard as the v3 writer fence",
    );
    assert!(directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
}

#[test]
fn completed_create_receipt_reads_exact_live_authority_without_reserving() {
    let root = secure_root();
    complete_generation(root.path());

    let receipt = completed_create_receipt(root.path(), "workspace-1", "session-1")
        .unwrap()
        .expect("completed live create must be readable");

    assert_eq!(receipt.idempotency_key(), "create-1");
    assert_eq!(receipt.session_id(), "session-1");
    assert_eq!(receipt.workspace_id(), "workspace-1");
    assert_eq!(
        receipt
            .generation_fence()
            .expect("complete create requires its fence")
            .terminal_epoch(),
        "terminal-1"
    );
}

#[test]
fn completed_create_receipt_hides_retired_generation() {
    let root = secure_root();
    let stop = complete_generation(root.path());
    checkpoint_retirement_exact(root.path(), &stop).unwrap();
    finalize_retirement_exact(root.path(), &stop).unwrap();

    assert!(
        completed_create_receipt(root.path(), "workspace-1", "session-1")
            .unwrap()
            .is_none()
    );
}

#[test]
fn historical_create_receipt_preserves_identity_across_retirement_without_live_authority() {
    let root = secure_root();
    let stop = complete_generation(root.path());
    let original = completed_create_receipt(root.path(), "workspace-1", "session-1")
        .unwrap()
        .unwrap();
    assert_eq!(
        historical_create_receipt(root.path(), "workspace-1", "session-1").unwrap(),
        Some(original.clone())
    );
    checkpoint_retirement_exact(root.path(), &stop).unwrap();
    assert!(
        completed_create_receipt(root.path(), "workspace-1", "session-1")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        historical_create_receipt(root.path(), "workspace-1", "session-1").unwrap(),
        Some(original.clone())
    );
    finalize_retirement_exact(root.path(), &stop).unwrap();
    assert!(
        completed_create_receipt(root.path(), "workspace-1", "session-1")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        historical_create_receipt(root.path(), "workspace-1", "session-1").unwrap(),
        Some(original)
    );
    assert!(
        historical_create_receipt(root.path(), "workspace-1", "another-session")
            .unwrap()
            .is_none()
    );
    assert!(
        historical_create_receipt(root.path(), "another-workspace", "session-1")
            .unwrap()
            .is_none()
    );
}

#[test]
fn concurrent_exact_completions_converge_on_the_first_canonical_receipt() {
    let root = secure_root();
    let ManagedCreateLedgerState::Prepared(mut creator) = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .unwrap() else {
        panic!("first reservation must be prepared")
    };
    creator.checkpoint_pre_spawn_absence().unwrap();
    creator.mark_spawn_reserved(process(101)).unwrap();
    creator.release_with_barrier_proof().unwrap();
    let ManagedCreateLedgerState::LaunchReleased {
        reservation: mut reuser,
        ..
    } = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .unwrap()
    else {
        panic!("concurrent retry must observe launch release")
    };
    let receipt = |outcome| {
        ManagedCreateReceipt::new(
            "create-1",
            "session-1",
            "workspace-1",
            "codex",
            PermissionMode::Default,
            root.path(),
            outcome,
        )
        .unwrap()
        .with_generation_fence(
            ManagedCreateGenerationFence::new("principal-1", "runner-1", 7, "host-1", "terminal-1")
                .unwrap(),
        )
        .unwrap()
    };
    let reused = serde_json::to_string(&receipt(ManagedCreateOutcome::Reused)).unwrap();
    let created = serde_json::to_string(&receipt(ManagedCreateOutcome::Created)).unwrap();

    assert_eq!(reuser.complete(reused.clone()).unwrap(), reused);
    assert_eq!(creator.complete(created).unwrap(), reused);
}

#[test]
fn an_older_shard_rewrite_preserves_both_ways_to_complete_a_release() {
    let root = secure_root();
    let launch =
        ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1").unwrap();
    let request = ManagedCreateRequest::new(
        launch.idempotency_key(),
        launch.session_id(),
        launch.workspace_id(),
        "codex",
        PermissionMode::Default,
        root.path(),
        vec!["provider".into()],
        24,
        80,
    )
    .unwrap();
    let ManagedCreateLedgerState::Prepared(mut broker) =
        reserve_request(root.path(), &request, ManagedCreateLineageAdmission::Root).unwrap()
    else {
        panic!("first launch")
    };
    broker.checkpoint_pre_spawn_absence().unwrap();
    broker.mark_spawn_reserved(process(101)).unwrap();
    broker.release_request(&request).unwrap();

    // Older writers reserialize every record without newer optional fields.
    let mut stored = read_shard_or_default(&broker.shard_path).unwrap();
    let record = stored.records.get_mut(&broker.record_key).unwrap();
    let value = serde_json::to_value(&*record).unwrap();
    assert!(value.get("receipt_policy").is_none());
    assert!(value.get("receiptPolicy").is_none());
    *record = serde_json::from_value(value).unwrap();
    write_shard(&broker.directory, &broker.shard_path, &stored).unwrap();
    checkpoint_starting_generation_exact(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        starting_generation_fixture(202),
    )
    .unwrap();
    let evidence = launched_generation_evidence(root.path(), &launch)
        .unwrap()
        .unwrap();
    assert_eq!(
        evidence.receipt_policy.unwrap().permission_mode,
        request.permission_mode()
    );
    let receipt = create_receipt(root.path(), "terminal-1");
    assert_eq!(broker.complete(receipt.clone()).unwrap(), receipt);
}
