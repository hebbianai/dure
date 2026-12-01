use super::*;

fn write_legacy_target_bucket_over_reverse_capacity(
    directory: &Path,
    workspace_id: &str,
    target_index: usize,
) -> (ManagedCreateReconcileRequest, ManagedCreateReconcileRequest) {
    let source_indexes = [0, 1];
    let mut successor_shards = [
        ManagedCreateSuccessorShard::default(),
        ManagedCreateSuccessorShard::default(),
    ];
    let mut first = None;
    let mut source_candidate = 0_u64;
    let mut target_candidate = 0_u64;
    for edge_index in 0..=MAX_SHARD_RECORDS {
        let source_index = source_indexes[edge_index % source_indexes.len()];
        let source = loop {
            let source = ManagedCreateReconcileRequest::new(
                format!("overflow-source-create-{source_candidate}"),
                format!("overflow-source-session-{source_candidate}"),
                workspace_id,
            )
            .unwrap();
            source_candidate += 1;
            if shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap()
                == source_index
            {
                break source;
            }
        };
        let target = loop {
            let target = ManagedCreateReconcileRequest::new(
                format!("overflow-target-create-{target_candidate}"),
                format!("overflow-target-session-{target_candidate}"),
                workspace_id,
            )
            .unwrap();
            target_candidate += 1;
            if shard_index(&logical_key(target.workspace_id(), target.session_id())).unwrap()
                == target_index
            {
                break target;
            }
        };
        let successor = ManagedCreateSuccessorIdentity::new(
            target.session_id(),
            target.idempotency_key(),
            request_digest(2),
        )
        .unwrap();
        successor_shards[edge_index % source_indexes.len()]
            .records
            .insert(
                logical_key(source.workspace_id(), source.session_id()),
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
        if first.is_none() {
            first = Some((source, target));
        }
    }
    for (slot, source_index) in source_indexes.into_iter().enumerate() {
        write_successor_shard(
            directory,
            &directory.join(format!("successor_{source_index:02x}.json")),
            &successor_shards[slot],
        )
        .unwrap();
    }
    first.unwrap()
}

fn write_legacy_edge_in_every_source_shard_for_one_target_bucket(
    directory: &Path,
    workspace_id: &str,
    target_index: usize,
    selected_source_index: usize,
) -> (ManagedCreateReconcileRequest, ManagedCreateReconcileRequest) {
    let mut selected = None;
    let mut source_candidate = 0_u64;
    let mut target_candidate = 0_u64;
    for source_index in 0..LEDGER_SHARDS {
        let source = loop {
            let source = ManagedCreateReconcileRequest::new(
                format!("dense-source-create-{source_candidate}"),
                format!("dense-source-session-{source_candidate}"),
                workspace_id,
            )
            .unwrap();
            source_candidate += 1;
            if shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap()
                == source_index
            {
                break source;
            }
        };
        let target = loop {
            let target = ManagedCreateReconcileRequest::new(
                format!("dense-target-create-{target_candidate}"),
                format!("dense-target-session-{target_candidate}"),
                workspace_id,
            )
            .unwrap();
            target_candidate += 1;
            if shard_index(&logical_key(target.workspace_id(), target.session_id())).unwrap()
                == target_index
            {
                break target;
            }
        };
        let successor = ManagedCreateSuccessorIdentity::new(
            target.session_id(),
            target.idempotency_key(),
            request_digest(2),
        )
        .unwrap();
        let mut shard = ManagedCreateSuccessorShard::default();
        shard.records.insert(
            logical_key(source.workspace_id(), source.session_id()),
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
        write_successor_shard(
            directory,
            &directory.join(format!("successor_{source_index:02x}.json")),
            &shard,
        )
        .unwrap();
        if source_index == selected_source_index {
            selected = Some((source, target));
        }
    }
    selected.unwrap()
}

#[test]
fn successor_admission_backfills_a_legacy_edge_before_target_create() {
    let root = secure_root();
    let workspace_id = "workspace-legacy-successor-admission";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let digest = request_digest(1);
    abandon_legacy_generation(root.path(), &source, &digest);
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &digest);

    assert!(matches!(
        reserve_successor_with_rehost_recipe_and_conversation(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &digest,
            None,
            None,
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));
    assert!(matches!(
        predecessor_projection(root.path(), &target).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Predecessor(predecessor)
            if predecessor == source
    ));
}

#[test]
fn legacy_topology_over_the_old_record_budget_is_located_without_reverse_writes() {
    let root = secure_root();
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    let workspace_id = "w";
    let expected_index = 0;
    let edges = write_legacy_successor_shard_over_old_record_budget(
        &directory,
        expected_index,
        workspace_id,
    );
    let first_target = edges.first().unwrap().1.clone();

    let (_, ancestry_len) = oldest_successor_ancestor(root.path(), &first_target).unwrap();
    assert_eq!(ancestry_len, 2);
    for (source, target) in &edges {
        assert!(matches!(
            predecessor_projection(root.path(), target).unwrap(),
            ManagedCreateSuccessorPredecessorProjection::Predecessor(predecessor)
                if predecessor == *source
        ));
        assert!(predecessor_projection_record(&directory, target).is_none());
    }
    assert!(directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
    for index in 0..LEDGER_SHARDS {
        let shard_path = directory.join(format!("shard_{index:02x}.json"));
        let payload = fs::read(&shard_path).unwrap();
        assert!(!legacy_v2_writer_accepts_shard(&payload));
    }
}

#[test]
fn target_bucket_over_reverse_capacity_cuts_over_without_record_backfill() {
    let root = secure_root();
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    let (source, target) = write_legacy_target_bucket_over_reverse_capacity(
        &directory,
        "workspace-reverse-overflow",
        2,
    );
    abandon_legacy_generation(root.path(), &source, &request_digest(1));

    let coverage = ensure_successor_predecessor_coverage(&directory).unwrap();

    assert!(matches!(
        coverage,
        CompleteSuccessorPredecessorCoverage::FrozenForwardLocator { .. }
    ));
    assert!(matches!(
        predecessor_projection(root.path(), &target).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Predecessor(predecessor)
            if predecessor == source
    ));
    assert!(predecessor_projection_record(&directory, &target).is_none());
}

#[test]
fn dense_target_bucket_opens_one_forward_shard_for_exact_predecessor_lookup() {
    let root = secure_root();
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    let (source, target) = write_legacy_edge_in_every_source_shard_for_one_target_bucket(
        &directory,
        "workspace-dense-target-bucket",
        2,
        173,
    );
    let coverage = ensure_successor_predecessor_coverage(&directory).unwrap();
    assert!(
        fs::metadata(directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE))
            .unwrap()
            .len()
            <= MAX_RECORD_BYTES,
        "coverage must remain a bounded marker instead of carrying target locators",
    );

    let ((predecessor, forward_reads), locator_reads) = predecessor_locator::measure_reads(|| {
        measure_frozen_predecessor_forward_reads(|| {
            scan_frozen_legacy_predecessor(&directory, &coverage, &target).unwrap()
        })
    });

    assert_eq!(predecessor, Some(source));
    assert_eq!(locator_reads.shard_files, 1);
    assert!(
        (1..=32).contains(&locator_reads.nodes),
        "an exact lookup must stay within the authenticated balanced-tree depth",
    );
    assert_eq!(
        forward_reads, 1,
        "exact locator lookup must be independent of valid target-bucket density",
    );
}
