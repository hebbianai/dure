use super::*;
use std::io::{Seek, SeekFrom};

fn write_precoverage_v3_root_generation(
    root: &Path,
    identity: &ManagedCreateReconcileRequest,
    digest: &str,
) {
    let directory = root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    assert!(!directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
    let record_key = logical_key(identity.workspace_id(), identity.session_id());
    let (_, shard_path) = shard_paths(&directory, &record_key).unwrap();
    let mut shard = read_shard_or_default(&shard_path).unwrap();
    shard.schema_version = LEDGER_SHARD_SCHEMA_VERSION;
    shard.records.insert(
        record_key,
        ManagedCreateLedgerRecord {
            schema_version: LEDGER_RECORD_SCHEMA_VERSION,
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
            authority: Some(ManagedCreateLedgerAuthorityV3 {
                lineage: ManagedCreateLineageAuthorityV3::Root {
                    legacy_predecessor_absence_proven: true,
                },
                successor: ManagedCreateSuccessorSlotV3::Vacant,
            }),
            state: ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified,
        },
    );
    write_shard(&directory, &shard_path, &shard).unwrap();
}

fn write_precoverage_v3_predecessor_generation(
    root: &Path,
    source: &ManagedCreateReconcileRequest,
    target: &ManagedCreateReconcileRequest,
    digest: &str,
) {
    let directory = root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    assert!(!directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
    let source_key = logical_key(source.workspace_id(), source.session_id());
    let target_key = logical_key(target.workspace_id(), target.session_id());
    let source_index = shard_index(&source_key).unwrap();
    assert_eq!(source_index, shard_index(&target_key).unwrap());
    let (_, shard_path) = shard_paths(&directory, &source_key).unwrap();
    let mut shard = read_shard_or_default(&shard_path).unwrap();
    let successor = successor_for_target(target, digest);
    let edge_fingerprint = successor_edge_fingerprint(source, &successor).unwrap();
    shard.schema_version = LEDGER_SHARD_SCHEMA_VERSION;
    shard.records.insert(
        source_key,
        ManagedCreateLedgerRecord {
            schema_version: LEDGER_RECORD_SCHEMA_VERSION,
            workspace_id: source.workspace_id().to_string(),
            session_id: source.session_id().to_string(),
            idempotency_key: source.idempotency_key().to_string(),
            request_digest: digest.to_string(),
            conversation_identity: None,
            conversation_writer_released: false,
            observed_conversation_identity: None,
            observed_conversation_order: None,
            prior_observed_conversations: Vec::new(),
            canonical_rehost_recipe: None,
            created_unix_ms: unix_time_ms(),
            authority: Some(ManagedCreateLedgerAuthorityV3 {
                lineage: ManagedCreateLineageAuthorityV3::Root {
                    legacy_predecessor_absence_proven: true,
                },
                successor: ManagedCreateSuccessorSlotV3::Intent {
                    successor: Box::new(successor.clone()),
                    policy_digests: successor.policy_digests.clone(),
                },
            }),
            state: ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion,
        },
    );
    shard.records.insert(
        target_key,
        ManagedCreateLedgerRecord {
            schema_version: LEDGER_RECORD_SCHEMA_VERSION,
            workspace_id: target.workspace_id().to_string(),
            session_id: target.session_id().to_string(),
            idempotency_key: target.idempotency_key().to_string(),
            request_digest: digest.to_string(),
            conversation_identity: None,
            conversation_writer_released: false,
            observed_conversation_identity: None,
            observed_conversation_order: None,
            prior_observed_conversations: Vec::new(),
            canonical_rehost_recipe: None,
            created_unix_ms: unix_time_ms(),
            authority: Some(ManagedCreateLedgerAuthorityV3 {
                lineage: ManagedCreateLineageAuthorityV3::Predecessor {
                    source: source.clone(),
                    edge_fingerprint,
                },
                successor: ManagedCreateSuccessorSlotV3::Vacant,
            }),
            state: ManagedCreateLedgerRecordState::SuccessorLineagePending,
        },
    );
    validate_shard(&shard, source_index).unwrap();
    write_shard(&directory, &shard_path, &shard).unwrap();
}

#[test]
fn predecessor_coverage_retries_after_a_partial_locator_scan() {
    let root = secure_root();
    let workspace_id = "workspace-predecessor-coverage-retry";
    let digest = request_digest(1);
    let first_source = identity_in_shard(workspace_id, 0, "coverage-source-a");
    let first_target =
        ManagedCreateReconcileRequest::new("create-b", "session-b", workspace_id).unwrap();
    abandon_legacy_generation(root.path(), &first_source, &digest);
    let second_source = identity_in_shard(workspace_id, 1, "coverage-source-b");
    let second_target =
        ManagedCreateReconcileRequest::new("create-d", "session-d", workspace_id).unwrap();
    abandon_legacy_generation(root.path(), &second_source, &digest);
    publish_legacy_successor_without_chain_bound(
        root.path(),
        &first_source,
        &first_target,
        &digest,
    );
    publish_legacy_successor_without_chain_bound(
        root.path(),
        &second_source,
        &second_target,
        &digest,
    );

    let directory = root.path().join(LEDGER_DIRECTORY);
    let error = ensure_successor_predecessor_coverage_with_interleave(&directory, |index| {
        if index == 0 {
            return Err(ManagedCreateAdmissionError::Ledger(
                "injected predecessor coverage crash".to_string(),
            ));
        }
        Ok(())
    })
    .unwrap_err()
    .to_string();
    assert_eq!(error, "injected predecessor coverage crash");
    assert!(!directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
    let first_target_index = shard_index(&logical_key(
        first_target.workspace_id(),
        first_target.session_id(),
    ))
    .unwrap();
    assert!(
        !predecessor_locator::shard_path(&directory, first_target_index).exists(),
        "an interrupted forward scan must not publish a partial locator shard",
    );
    assert!(predecessor_projection_record(&directory, &first_target).is_none());
    assert!(predecessor_projection_record(&directory, &second_target).is_none());

    ensure_successor_predecessor_coverage(&directory).unwrap();
    assert!(directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
    assert_eq!(
        oldest_successor_ancestor(root.path(), &first_target).unwrap(),
        (first_source, 2),
    );
    assert_eq!(
        oldest_successor_ancestor(root.path(), &second_target).unwrap(),
        (second_source.clone(), 2),
        "a retry must finish every retained forward shard before publishing coverage",
    );
    assert!(matches!(
        predecessor_projection(root.path(), &second_target).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Predecessor(predecessor)
            if predecessor == second_source
    ));
    assert!(predecessor_projection_record(&directory, &first_target).is_none());
    assert!(predecessor_projection_record(&directory, &second_target).is_none());
}

#[test]
fn predecessor_coverage_accepts_a_retained_quiescent_rehost_recipe() {
    let root = secure_root();
    let identity = identity_in_shard("workspace-quiescent-recipe", 2, "quiescent-recipe");
    write_retained_v2_generation(
        root.path(),
        &identity,
        &request_digest(1),
        ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion,
    );
    let create = ManagedCreateRequest::new(
        identity.idempotency_key(),
        identity.session_id(),
        identity.workspace_id(),
        "codex",
        PermissionMode::Default,
        "/tmp/work",
        vec!["codex".into()],
        24,
        80,
    )
    .unwrap()
    .with_required_managed_stop_request_version(MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION)
    .unwrap()
    .with_managed_rehost_recipe(
        ManagedRehostRecipe::new(
            vec![
                "codex".into(),
                "resume".into(),
                MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
            ],
            None,
        )
        .unwrap(),
    )
    .unwrap();
    let source = ManagedRehostSourceRecipe::from_create_request(&create)
        .unwrap()
        .unwrap();
    let mut persisted = serde_json::to_value(source).unwrap();
    persisted["requiredManagedStopRequestVersion"] = MANAGED_STOP_QUIESCENT_REQUEST_VERSION.into();

    let directory = root.path().join(LEDGER_DIRECTORY);
    let record_key = logical_key(identity.workspace_id(), identity.session_id());
    let (_, shard_path) = shard_paths(&directory, &record_key).unwrap();
    let mut shard = read_shard_or_default(&shard_path).unwrap();
    shard
        .records
        .get_mut(&record_key)
        .unwrap()
        .canonical_rehost_recipe = Some(serde_json::to_string(&persisted).unwrap());
    write_shard(&directory, &shard_path, &shard).unwrap();

    ensure_successor_predecessor_coverage(&directory).unwrap();

    let upgraded = read_shard_or_default(&shard_path).unwrap();
    assert_eq!(upgraded.schema_version, LEDGER_SHARD_SCHEMA_VERSION);
    assert!(directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
}

#[test]
fn predecessor_coverage_retries_after_locator_publish_before_receipt() {
    let root = secure_root();
    let workspace_id = "workspace-predecessor-locator-publish-retry";
    let source = identity_in_shard(workspace_id, 7, "locator-publish-source");
    let target = ManagedCreateReconcileRequest::new(
        "locator-publish-target-create",
        "locator-publish-target-session",
        workspace_id,
    )
    .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &request_digest(2));
    let directory = root.path().join(LEDGER_DIRECTORY);

    let error = ensure_successor_predecessor_coverage_with_interleave(&directory, |index| {
        if index == LEDGER_SHARDS {
            return Err(ManagedCreateAdmissionError::Ledger(
                "injected crash after predecessor locator publish".to_string(),
            ));
        }
        Ok(())
    })
    .unwrap_err()
    .to_string();

    assert_eq!(error, "injected crash after predecessor locator publish");
    let target_index =
        shard_index(&logical_key(target.workspace_id(), target.session_id())).unwrap();
    let locator_path = predecessor_locator::shard_path(&directory, target_index);
    assert!(locator_path.exists());
    assert!(!directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
    let interrupted_locator = fs::read(&locator_path).unwrap();

    let coverage = ensure_successor_predecessor_coverage(&directory).unwrap();

    assert!(directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
    assert_eq!(fs::read(locator_path).unwrap(), interrupted_locator);
    assert_eq!(
        scan_frozen_legacy_predecessor(&directory, &coverage, &target).unwrap(),
        Some(source),
        "retry must converge on the same immutable locator before publishing coverage",
    );
}

#[test]
fn unknown_predecessor_coverage_schema_blocks_create_without_mutation() {
    let root = secure_root();
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    write_successor_shard(
        &directory,
        &directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE),
        &ManagedCreateSuccessorPredecessorCoverageReceipt {
            schema_version: SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION + 1,
            legacy_source_shards_by_target: Vec::new(),
            locator_shards: Vec::new(),
        },
    )
    .unwrap();
    let identity = ManagedCreateReconcileRequest::new(
        "create-unknown-coverage",
        "session-unknown-coverage",
        "workspace-unknown-coverage",
    )
    .unwrap();

    let error = match reserve(
        root.path(),
        identity.workspace_id(),
        identity.session_id(),
        identity.idempotency_key(),
        &request_digest(1),
    ) {
        Err(error) => error,
        Ok(_) => panic!("an unknown coverage receipt must reject admission"),
    };
    assert!(error.contains("predecessor coverage schema changed"));
    assert!(
        read_lineage_create_record(root.path(), &identity)
            .unwrap()
            .is_none(),
        "an unknown coverage receipt must fail before create authority is written",
    );
}

#[test]
fn legacy_coverage_receipt_keeps_its_materialized_reverse_semantics() {
    let root = secure_root();
    let workspace_id = "workspace-legacy-coverage-receipt";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    let successor = publish_legacy_successor_without_chain_bound(
        root.path(),
        &source,
        &target,
        &request_digest(2),
    );
    project_predecessor(root.path(), &source, &successor);
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_successor_predecessor_coverage(&directory).unwrap();
    write_successor_shard(
        &directory,
        &directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE),
        &ManagedCreateSuccessorPredecessorCoverageReceipt {
            schema_version: LEGACY_SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION,
            legacy_source_shards_by_target: Vec::new(),
            locator_shards: Vec::new(),
        },
    )
    .unwrap();

    assert!(matches!(
        read_successor_predecessor_coverage(&directory).unwrap(),
        Some(CompleteSuccessorPredecessorCoverage::LegacyReverseIndex)
    ));
    assert!(matches!(
        predecessor_projection(root.path(), &target).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Predecessor(predecessor)
            if predecessor == source
    ));
}

#[test]
fn legacy_bitmap_coverage_receipt_upgrades_before_bounded_lookup() {
    let root = secure_root();
    let workspace_id = "workspace-legacy-bitmap-coverage";
    let source = identity_in_shard(workspace_id, 41, "legacy-bitmap-source");
    let target = ManagedCreateReconcileRequest::new(
        "legacy-bitmap-target-create",
        "legacy-bitmap-target-session",
        workspace_id,
    )
    .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &request_digest(2));
    let directory = root.path().join(LEDGER_DIRECTORY);
    let source_index =
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap();
    let target_index =
        shard_index(&logical_key(target.workspace_id(), target.session_id())).unwrap();
    let mut legacy_source_shards_by_target =
        vec![[0; SUCCESSOR_PREDECESSOR_BITMAP_WORDS]; LEDGER_SHARDS];
    legacy_source_shards_by_target[target_index][source_index / 64] |= 1_u64 << (source_index % 64);
    write_successor_shard(
        &directory,
        &directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE),
        &ManagedCreateSuccessorPredecessorCoverageReceipt {
            schema_version: LEGACY_BITMAP_SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION,
            legacy_source_shards_by_target,
            locator_shards: Vec::new(),
        },
    )
    .unwrap();
    assert!(matches!(
        read_successor_predecessor_coverage(&directory).unwrap(),
        Some(CompleteSuccessorPredecessorCoverage::LegacyBitmapRequiresUpgrade),
    ));

    let interrupted = ensure_successor_predecessor_coverage_with_interleave(&directory, |index| {
        if index == LEDGER_SHARDS {
            return Err(ManagedCreateAdmissionError::Ledger(
                "injected bitmap upgrade crash after locator publish".to_string(),
            ));
        }
        Ok(())
    })
    .unwrap_err()
    .to_string();
    assert_eq!(
        interrupted,
        "injected bitmap upgrade crash after locator publish"
    );
    assert!(matches!(
        read_successor_predecessor_coverage(&directory).unwrap(),
        Some(CompleteSuccessorPredecessorCoverage::LegacyBitmapRequiresUpgrade),
    ));
    let locator_path = predecessor_locator::shard_path(&directory, target_index);
    let interrupted_locator = fs::read(&locator_path).unwrap();

    let coverage = ensure_successor_predecessor_coverage(&directory).unwrap();

    assert_eq!(fs::read(locator_path).unwrap(), interrupted_locator);
    assert!(matches!(
        coverage,
        CompleteSuccessorPredecessorCoverage::FrozenForwardLocator { .. }
    ));
    let receipt: ManagedCreateSuccessorPredecessorCoverageReceipt = serde_json::from_slice(
        &fs::read(directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        receipt.schema_version,
        SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION
    );
    assert!(receipt.legacy_source_shards_by_target.is_empty());
    assert_eq!(receipt.locator_shards.len(), LEDGER_SHARDS);
    assert_eq!(
        scan_frozen_legacy_predecessor(&directory, &coverage, &target).unwrap(),
        Some(source),
    );
}

#[test]
fn frozen_forward_locator_fails_closed_when_a_covered_source_shard_disappears() {
    let root = secure_root();
    let workspace_id = "workspace-missing-covered-source";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &request_digest(2));
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_successor_predecessor_coverage(&directory).unwrap();
    let source_index =
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap();
    fs::remove_file(directory.join(format!("successor_{source_index:02x}.json"))).unwrap();

    let error = match predecessor_projection(root.path(), &target) {
        Err(error) => error.to_string(),
        Ok(_) => panic!("covered source shard disappearance must fail closed"),
    };
    assert!(error.contains("located forward edge disappeared"));
}

#[test]
fn frozen_forward_locator_fails_closed_when_a_locator_shard_disappears() {
    let root = secure_root();
    let workspace_id = "workspace-missing-predecessor-locator";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &request_digest(2));
    let directory = root.path().join(LEDGER_DIRECTORY);
    let coverage = ensure_successor_predecessor_coverage(&directory).unwrap();
    let target_index =
        shard_index(&logical_key(target.workspace_id(), target.session_id())).unwrap();
    fs::remove_file(predecessor_locator::shard_path(&directory, target_index)).unwrap();

    let error = scan_frozen_legacy_predecessor(&directory, &coverage, &target)
        .unwrap_err()
        .to_string();

    assert!(error.contains("predecessor locator shard disappeared"));
}

#[test]
fn frozen_forward_locator_fails_closed_when_a_locator_node_is_tampered() {
    let root = secure_root();
    let workspace_id = "workspace-tampered-predecessor-locator";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &request_digest(2));
    let directory = root.path().join(LEDGER_DIRECTORY);
    let coverage = ensure_successor_predecessor_coverage(&directory).unwrap();
    let target_index =
        shard_index(&logical_key(target.workspace_id(), target.session_id())).unwrap();
    let CompleteSuccessorPredecessorCoverage::FrozenForwardLocator {
        coverage: locator_coverage,
    } = &coverage
    else {
        panic!("current coverage must name the immutable locator shards")
    };
    let root_offset = predecessor_locator::root_offset(locator_coverage, target_index);
    let manifest_path = predecessor_locator::shard_path(&directory, target_index);
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&manifest_path)
        .unwrap();
    file.seek(SeekFrom::Start(root_offset)).unwrap();
    let mut first = [0];
    file.read_exact(&mut first).unwrap();
    first[0] ^= 1;
    file.seek(SeekFrom::Start(root_offset)).unwrap();
    file.write_all(&first).unwrap();
    file.sync_all().unwrap();

    let error = scan_frozen_legacy_predecessor(&directory, &coverage, &target)
        .unwrap_err()
        .to_string();

    assert!(error.contains("predecessor locator node digest changed"));
}

#[test]
fn frozen_forward_locator_records_duplicate_target_as_exact_conflict() {
    let root = secure_root();
    let workspace_id = "workspace-duplicate-predecessor-locator";
    let first_source = identity_in_shard(workspace_id, 3, "duplicate-source-a");
    let second_source = identity_in_shard(workspace_id, 197, "duplicate-source-b");
    let target = ManagedCreateReconcileRequest::new(
        "duplicate-target-create",
        "duplicate-target-session",
        workspace_id,
    )
    .unwrap();
    abandon_legacy_generation(root.path(), &first_source, &request_digest(1));
    abandon_legacy_generation(root.path(), &second_source, &request_digest(1));
    publish_legacy_successor_without_chain_bound(
        root.path(),
        &first_source,
        &target,
        &request_digest(2),
    );
    publish_legacy_successor_without_chain_bound(
        root.path(),
        &second_source,
        &target,
        &request_digest(2),
    );
    let directory = root.path().join(LEDGER_DIRECTORY);
    let coverage = ensure_successor_predecessor_coverage(&directory).unwrap();

    let (result, forward_reads) = measure_frozen_predecessor_forward_reads(|| {
        scan_frozen_legacy_predecessor(&directory, &coverage, &target)
    });

    assert!(matches!(
        result,
        Err(ManagedCreateAdmissionError::SuccessorLineageConflict)
    ));
    assert_eq!(
        forward_reads, 0,
        "cutover must persist the duplicate fact without reopening every competing shard",
    );
    let unrelated = ManagedCreateReconcileRequest::new(
        "unrelated-target-create",
        "unrelated-target-session",
        workspace_id,
    )
    .unwrap();
    assert_eq!(
        scan_frozen_legacy_predecessor(&directory, &coverage, &unrelated).unwrap(),
        None,
        "a duplicate target must not block unrelated exact locator absence",
    );
}

#[test]
fn coverage_fences_an_indexed_v2_writer_that_crashes_before_reverse_publish() {
    let root = secure_root();
    let workspace_id = "workspace-indexed-v2-root-race";
    let digest = request_digest(1);
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    abandon_legacy_generation(root.path(), &source, &digest);
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    let successor = successor_for_target(&target, &digest);

    let (writer_locked_tx, writer_locked_rx) = mpsc::channel();
    let (publish_tx, publish_rx) = mpsc::channel();
    let writer_root = root.path().to_path_buf();
    let writer_source = source.clone();
    let writer_target = target.clone();
    let writer_successor = successor.clone();
    let writer = thread::spawn(move || {
        let ManagedCreateSuccessorInspection::Found {
            slot: ManagedCreateSuccessorSlot::Vacant(source_reservation),
            ..
        } = inspect_successor_node(&writer_root, &writer_source, None).unwrap()
        else {
            panic!("the retained writer must own the source create lock")
        };
        let reverse = reserve_successor_predecessor_projection(
            &writer_root.join(LEDGER_DIRECTORY),
            &writer_source,
            &writer_successor,
        )
        .unwrap();
        writer_locked_tx.send(()).unwrap();
        publish_rx.recv().unwrap();
        publish_legacy_successor_without_chain_bound(
            &writer_root,
            &writer_source,
            &writer_target,
            &digest,
        );
        drop(reverse);
        drop(source_reservation);
    });
    writer_locked_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("the indexed v2 writer must own source and target locks");

    let (root_result_tx, root_result_rx) = mpsc::channel();
    let contender_root = root.path().to_path_buf();
    let contender_target = target.clone();
    let contender_digest = request_digest(1);
    let contender = thread::spawn(move || {
        root_result_tx
            .send(reserve_with_rehost_recipe_and_conversation(
                &contender_root,
                contender_target.workspace_id(),
                contender_target.session_id(),
                contender_target.idempotency_key(),
                &contender_digest,
                None,
                None,
            ))
            .unwrap();
    });
    assert!(matches!(
        root_result_rx.recv_timeout(Duration::from_millis(250)),
        Err(mpsc::RecvTimeoutError::Timeout),
    ));
    publish_tx.send(()).unwrap();
    writer.join().unwrap();
    assert!(matches!(
        root_result_rx
            .recv_timeout(Duration::from_secs(15))
            .unwrap(),
        Err(ManagedCreateAdmissionError::SuccessorLineageConflict),
    ));
    contender.join().unwrap();
}

#[test]
fn precoverage_v3_root_does_not_mask_a_retained_predecessor() {
    let root = secure_root();
    let workspace_id = "workspace-precoverage-v3-root";
    let digest = request_digest(1);
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    abandon_legacy_generation(root.path(), &source, &digest);
    write_precoverage_v3_root_generation(root.path(), &target, &digest);
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &digest);

    assert!(matches!(
        predecessor_projection(root.path(), &target),
        Err(ManagedCreateAdmissionError::SuccessorLineageConflict),
    ));
    assert!(predecessor_projection_record(&root.path().join(LEDGER_DIRECTORY), &target).is_none());
}

#[test]
fn precoverage_v3_predecessor_does_not_mask_a_competing_retained_predecessor() {
    let root = secure_root();
    let workspace_id = "workspace-precoverage-v3-predecessor";
    let digest = request_digest(1);
    let direct_source =
        ManagedCreateReconcileRequest::new("create-direct", "session-direct", workspace_id)
            .unwrap();
    let direct_index = shard_index(&logical_key(
        direct_source.workspace_id(),
        direct_source.session_id(),
    ))
    .unwrap();
    let target = identity_in_shard(workspace_id, direct_index, "direct-target");
    let retained_source = identity_in_shard(
        workspace_id,
        (direct_index + 1) % LEDGER_SHARDS,
        "retained-source",
    );
    write_precoverage_v3_predecessor_generation(root.path(), &direct_source, &target, &digest);
    abandon_legacy_generation(root.path(), &retained_source, &digest);
    publish_legacy_successor_without_chain_bound(root.path(), &retained_source, &target, &digest);

    assert!(matches!(
        predecessor_projection(root.path(), &target),
        Err(ManagedCreateAdmissionError::SuccessorLineageConflict),
    ));
    assert!(predecessor_projection_record(&root.path().join(LEDGER_DIRECTORY), &target).is_none());
}

#[test]
fn present_predecessor_fingerprint_mismatch_fails_without_scan_fallback() {
    let root = secure_root();
    let workspace_id = "workspace-predecessor-fingerprint";
    let source = ManagedCreateReconcileRequest::new("create-a", "session-a", workspace_id).unwrap();
    let target = ManagedCreateReconcileRequest::new("create-b", "session-b", workspace_id).unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    let successor = publish_legacy_successor_without_chain_bound(
        root.path(),
        &source,
        &target,
        &request_digest(2),
    );
    project_predecessor(root.path(), &source, &successor);
    assert_eq!(
        oldest_successor_ancestor(root.path(), &target).unwrap(),
        (source, 2),
    );

    let directory = root.path().join(LEDGER_DIRECTORY);
    let target_key = logical_key(target.workspace_id(), target.session_id());
    let (_, shard_path, index) = predecessor_shard_paths(&directory, &target_key).unwrap();
    let mut shard: ManagedCreateSuccessorPredecessorShard =
        read_successor_state_or_default(&shard_path).unwrap();
    let ManagedCreateSuccessorPredecessorAuthority::Predecessor {
        edge_fingerprint, ..
    } = &mut shard.records.get_mut(&target_key).unwrap().authority
    else {
        panic!("legacy edge must backfill a predecessor projection");
    };
    *edge_fingerprint = request_digest(99);
    write_successor_shard(&directory, &shard_path, &shard).unwrap();
    validate_successor_predecessor_shard(&shard, index).unwrap();
    let projection_before = fs::read(&shard_path).unwrap();

    let error = oldest_successor_ancestor(root.path(), &target)
        .unwrap_err()
        .to_string();
    assert!(error.contains("predecessor projection fingerprint mismatch"));
    assert_eq!(
        fs::read(shard_path).unwrap(),
        projection_before,
        "a present but invalid projection must fail closed without invoking legacy backfill",
    );
}

#[test]
fn fresh_coverage_batches_all_empty_shards_behind_one_synced_fence_inode() {
    let root = secure_root();
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();

    ensure_successor_predecessor_coverage(&directory).unwrap();

    let fence = fs::metadata(directory.join(EMPTY_V3_CREATE_SHARD_FENCE_FILE)).unwrap();
    for index in 0..LEDGER_SHARDS {
        let shard = fs::metadata(directory.join(format!("shard_{index:02x}.json"))).unwrap();
        assert_eq!(
            (shard.dev(), shard.ino()),
            (fence.dev(), fence.ino()),
            "a fresh cutover must link empty shard {index:02x} to the one synced template",
        );
    }
}

#[test]
fn predecessor_coverage_falls_back_when_hard_links_are_unavailable() {
    let root = secure_root();
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    let legacy_index = 73;
    let legacy_path = directory.join(format!("shard_{legacy_index:02x}.json"));
    let legacy_empty_shard = ManagedCreateLedgerShard {
        schema_version: LEDGER_SHARD_SCHEMA_VERSION_V2,
        ..ManagedCreateLedgerShard::default()
    };
    write_shard(&directory, &legacy_path, &legacy_empty_shard).unwrap();

    let coverage = INJECT_EMPTY_V3_CREATE_SHARD_HARD_LINK_FAILURE.with(|injected| {
        injected.set(true);
        let result = ensure_successor_predecessor_coverage(&directory);
        injected.set(false);
        result
    });
    assert!(matches!(
        coverage.unwrap(),
        CompleteSuccessorPredecessorCoverage::FrozenForwardLocator { .. }
    ));

    let fence = fs::metadata(directory.join(EMPTY_V3_CREATE_SHARD_FENCE_FILE)).unwrap();
    for index in 0..LEDGER_SHARDS {
        let shard_path = directory.join(format!("shard_{index:02x}.json"));
        assert_eq!(
            read_shard_or_default(&shard_path).unwrap(),
            ManagedCreateLedgerShard::default(),
        );
        let shard = fs::metadata(shard_path).unwrap();
        assert_ne!(
            (shard.dev(), shard.ino()),
            (fence.dev(), fence.ino()),
            "fallback shard {index:02x} must be independently atomically published",
        );
    }
}
