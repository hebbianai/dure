use super::*;

fn fill_predecessor_shard_one_slot_from_capacity(root: &Path, index: usize, workspace_id: &str) {
    let directory = root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    let shard_path = directory.join(format!("successor_predecessor_{index:02x}.json"));
    let mut shard = ManagedCreateSuccessorPredecessorShard::default();
    let mut candidate = 0_u32;
    while shard.records.len() < MAX_SHARD_RECORDS - 1 {
        let identity = ManagedCreateReconcileRequest::new(
            format!("predecessor-capacity-create-{candidate}"),
            format!("predecessor-capacity-session-{candidate}"),
            workspace_id,
        )
        .unwrap();
        candidate += 1;
        let record_key = logical_key(identity.workspace_id(), identity.session_id());
        if shard_index(&record_key).unwrap() != index {
            continue;
        }
        shard.records.insert(
            record_key,
            ManagedCreateSuccessorPredecessorRecord {
                schema_version: SUCCESSOR_PREDECESSOR_LEDGER_SCHEMA_VERSION,
                workspace_id: identity.workspace_id().to_string(),
                target_session_id: identity.session_id().to_string(),
                target_idempotency_key: identity.idempotency_key().to_string(),
                authority: ManagedCreateSuccessorPredecessorAuthority::Root {
                    create_fingerprint: request_digest(0x6f),
                    legacy_predecessor_absence_proven: true,
                },
                created_unix_ms: unix_time_ms(),
            },
        );
    }
    write_successor_shard(&directory, &shard_path, &shard).unwrap();
}

#[test]
fn fresh_root_admission_preserves_a_forward_only_legacy_predecessor() {
    let root = secure_root();
    let workspace_id = "workspace-legacy-root-conflict";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let digest = request_digest(1);
    abandon_legacy_generation(root.path(), &source, &digest);
    let source_index =
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap();
    let target = identity_in_shard(workspace_id, source_index, "legacy-root-target");
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &digest);

    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &digest,
            None,
            None,
        ),
        Err(ManagedCreateAdmissionError::SuccessorLineageConflict),
    ));
    assert!(
        read_lineage_create_record(root.path(), &target)
            .unwrap()
            .is_none(),
        "a Root conflict must not consume the predecessor-owned target",
    );
    assert!(matches!(
        predecessor_projection(root.path(), &target).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Predecessor(predecessor)
            if predecessor == source
    ));
}

#[test]
fn fresh_root_admission_preserves_a_live_indexed_legacy_predecessor() {
    let root = secure_root();
    let source =
        ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1").unwrap();
    let digest = request_digest(1);
    abandon_legacy_generation(root.path(), &source, &digest);
    let source_index =
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap();
    let target = identity_in_shard(
        source.workspace_id(),
        source_index,
        "live-legacy-root-target",
    );
    let successor =
        publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &digest);
    project_predecessor(root.path(), &source, &successor);

    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &digest,
            None,
            None,
        ),
        Err(ManagedCreateAdmissionError::SuccessorLineageConflict),
    ));
    assert!(
        read_lineage_create_record(root.path(), &target)
            .unwrap()
            .is_none(),
        "a Root conflict must not consume a live predecessor-owned target",
    );
}

#[test]
fn fresh_root_admission_migrates_oversized_legacy_topology() {
    let root = secure_root();
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    let workspace_id = "workspace-unindexed-root";
    drop(write_legacy_successor_shard_over_old_record_budget(
        &directory,
        0,
        workspace_id,
    ));
    let target = identity_in_shard(workspace_id, 1, "unindexed-root-target");

    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &request_digest(1),
            None,
            None,
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));
    assert!(
        read_lineage_create_record(root.path(), &target)
            .unwrap()
            .is_some()
    );
}

#[test]
fn existing_root_retry_bypasses_an_oversized_legacy_scan() {
    let root = secure_root();
    let workspace_id = "workspace-projected-root";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let digest = request_digest(1);

    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    let source_key = logical_key(source.workspace_id(), source.session_id());
    let target = identity_in_shard(
        workspace_id,
        shard_index(&source_key).unwrap(),
        "fresh-root-target",
    );
    let unrelated_index = (shard_index(&source_key).unwrap() + 1) % LEDGER_SHARDS;
    drop(write_legacy_successor_shard_over_old_record_budget(
        &directory,
        unrelated_index,
        workspace_id,
    ));
    abandon_generation(root.path(), &source, &digest);

    assert!(matches!(
        reserve(
            root.path(),
            source.workspace_id(),
            source.session_id(),
            source.idempotency_key(),
            &digest,
        )
        .unwrap(),
        ManagedCreateLedgerState::Retired,
    ));
    assert!(matches!(
        predecessor_projection(root.path(), &source).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Root,
    ));
    assert!(matches!(
        reserve_terminal_successor(root.path(), &source, || {
            Ok(successor_for_target(&target, &digest))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(_),
    ));

    assert_eq!(
        oldest_successor_ancestor(root.path(), &target).unwrap(),
        (source, 2),
        "an existing Root and its direct successor must reuse complete predecessor coverage",
    );
}

#[test]
fn retained_v2_root_lineage_pending_migrates_once_then_replays_from_coverage() {
    let root = secure_root();
    let identity = ManagedCreateReconcileRequest::new(
        "create-retained-root",
        "session-retained-root",
        "workspace-retained-root",
    )
    .unwrap();
    let digest = request_digest(1);
    let directory = root.path().join(LEDGER_DIRECTORY);
    let record_key = logical_key(identity.workspace_id(), identity.session_id());
    let index = shard_index(&record_key).unwrap();
    let shard_path = directory.join(format!("shard_{index:02x}.json"));
    write_retained_v2_generation(
        root.path(),
        &identity,
        &digest,
        ManagedCreateLedgerRecordState::RootLineagePending,
    );
    assert!(
        !legacy_v2_writer_accepts_shard(&fs::read(&shard_path).unwrap()),
        "the retained pending state must fence a reader that predates Root recovery",
    );

    let crash = match reserve_with_lineage_admission_with_interleave(
        root.path(),
        identity.workspace_id(),
        identity.session_id(),
        identity.idempotency_key(),
        &digest,
        ManagedCreateLineageContext {
            canonical_rehost_recipe: None,
            conversation_identity: None,
            admission: ManagedCreateLineageAdmission::Root,
        },
        || {
            Err(ManagedCreateAdmissionError::Ledger(
                "injected retained Root replay crash".to_string(),
            ))
        },
    ) {
        Err(error) => error.to_string(),
        Ok(_) => panic!("the retained Root replay fault must interrupt admission"),
    };
    assert_eq!(crash, "injected retained Root replay crash");
    assert!(matches!(
        ledger_record(root.path(), &identity).state,
        ManagedCreateLedgerRecordState::RootLineagePending,
    ));

    assert!(matches!(
        reserve(
            root.path(),
            identity.workspace_id(),
            identity.session_id(),
            identity.idempotency_key(),
            &digest,
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));
    assert!(matches!(
        predecessor_projection(root.path(), &identity).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Root,
    ));
    assert!(!legacy_v2_writer_accepts_shard(
        &fs::read(&shard_path).unwrap()
    ));
    let (_, predecessor_path, _) = predecessor_shard_paths(&directory, &record_key).unwrap();
    assert!(
        !read_successor_state_or_default::<ManagedCreateSuccessorPredecessorShard>(
            &predecessor_path,
        )
        .unwrap()
        .records
        .contains_key(&record_key),
        "schema-v3 locator coverage must not materialize a reverse Root record",
    );
}

#[test]
fn retained_v2_root_lineage_pending_preserves_a_forward_only_predecessor() {
    let root = secure_root();
    let workspace_id = "workspace-retained-root-conflict";
    let digest = request_digest(1);
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    abandon_legacy_generation(root.path(), &source, &digest);
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    write_retained_v2_generation(
        root.path(),
        &target,
        &digest,
        ManagedCreateLedgerRecordState::RootLineagePending,
    );
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &digest);

    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &digest,
            None,
            None,
        ),
        Err(ManagedCreateAdmissionError::SuccessorLineageConflict),
    ));
    assert!(matches!(
        ledger_record(root.path(), &target).state,
        ManagedCreateLedgerRecordState::RootLineagePending,
    ));
}

#[test]
fn root_authority_replays_after_crash_after_create_write() {
    let root = secure_root();
    let request_with_recipe = |colors, launch_reference: &str| {
        ManagedCreateRequest::new(
            "create-root",
            "session-root",
            "workspace-root-replay",
            "fixture",
            PermissionMode::Default,
            "/tmp",
            vec!["fixture".into()],
            24,
            80,
        )
        .unwrap()
        .with_required_managed_stop_request_version(
            hmux_runtime_contract::MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION,
        )
        .unwrap()
        .with_managed_rehost_recipe(
            ManagedRehostRecipe::new(
                vec![
                    "fixture".into(),
                    MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
                ],
                Some(launch_reference.into()),
            )
            .unwrap(),
        )
        .unwrap()
        .with_terminal_default_colors(colors)
        .unwrap()
    };
    let original_request = request_with_recipe(
        TerminalDefaultColors::new(0x12_34_56, 0x65_43_21).unwrap(),
        "credential-reference-1",
    );
    let changed_request = request_with_recipe(
        TerminalDefaultColors::new(0xab_cd_ef, 0xfe_dc_ba).unwrap(),
        "credential-reference-2",
    );
    let canonical_identity = original_request.canonical_create_identity_json().unwrap();
    assert_eq!(
        changed_request.canonical_create_identity_json().unwrap(),
        canonical_identity,
        "terminal defaults and rehost authority are intentionally outside the create digest",
    );
    let digest = request_fingerprint(&[&canonical_identity]);
    let original_source_recipe = ManagedRehostSourceRecipe::from_create_request(&original_request)
        .unwrap()
        .unwrap();
    let changed_source_recipe = ManagedRehostSourceRecipe::from_create_request(&changed_request)
        .unwrap()
        .unwrap();
    let original_recipe = serde_json::to_string(&original_source_recipe).unwrap();
    let changed_recipe = serde_json::to_string(&changed_source_recipe).unwrap();
    assert_ne!(original_recipe, changed_recipe);
    let identity = ManagedCreateReconcileRequest::new(
        original_request.idempotency_key(),
        original_request.session_id(),
        original_request.workspace_id(),
    )
    .unwrap();
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    let target_key = logical_key(identity.workspace_id(), identity.session_id());
    let error = match reserve_with_lineage_admission_with_interleave(
        root.path(),
        identity.workspace_id(),
        identity.session_id(),
        identity.idempotency_key(),
        &digest,
        ManagedCreateLineageContext {
            canonical_rehost_recipe: Some(&original_recipe),
            conversation_identity: None,
            admission: ManagedCreateLineageAdmission::Root,
        },
        || {
            Err(ManagedCreateAdmissionError::Ledger(
                "injected crash after Root create reservation".to_string(),
            ))
        },
    ) {
        Err(error) => error.to_string(),
        Ok(_) => panic!("the injected crash must stop before Root projection publication"),
    };
    assert_eq!(error, "injected crash after Root create reservation");
    let record = read_lineage_create_record(root.path(), &identity)
        .unwrap()
        .expect("the create reservation must be durable");
    assert!(matches!(
        &record.state,
        ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified
    ));
    assert!(matches!(
        record.authority.as_ref(),
        Some(ManagedCreateLedgerAuthorityV3 {
            lineage: ManagedCreateLineageAuthorityV3::Root {
                legacy_predecessor_absence_proven: true,
            },
            successor: ManagedCreateSuccessorSlotV3::Vacant,
        })
    ));
    let (_, predecessor_path, _) = predecessor_shard_paths(&directory, &target_key).unwrap();
    assert!(
        !read_successor_state_or_default::<ManagedCreateSuccessorPredecessorShard>(
            &predecessor_path,
        )
        .unwrap()
        .records
        .contains_key(&target_key),
        "a v3 Root keeps its proof in the create record, not a sibling projection",
    );
    let (_, shard_path) = shard_paths(&directory, &target_key).unwrap();
    assert!(
        !legacy_v2_writer_accepts_shard(&fs::read(&shard_path).unwrap()),
        "a pre-index v2 writer must fail closed on the Root recovery marker",
    );

    let competing_source = identity_in_shard(
        identity.workspace_id(),
        shard_index(&target_key).unwrap(),
        "root-replay-competitor",
    );
    abandon_generation(root.path(), &competing_source, &request_digest(9));
    let successor_error = reserve_terminal_successor(root.path(), &competing_source, || {
        ManagedCreateSuccessorIdentity::new(
            identity.session_id(),
            identity.idempotency_key(),
            &digest,
        )
    })
    .unwrap_err()
    .to_string();
    assert!(successor_error.contains("target create authority is already claimed"));
    let competing_key = logical_key(
        competing_source.workspace_id(),
        competing_source.session_id(),
    );
    let competing_index = shard_index(&competing_key).unwrap();
    assert!(
        !read_successor_shard_or_default(
            &directory.join(format!("successor_{competing_index:02x}.json")),
        )
        .unwrap()
        .records
        .contains_key(&competing_key),
        "current successor admission must reject before its forward edge publication",
    );

    let changed_error = match reserve_with_rehost_recipe(
        root.path(),
        identity.workspace_id(),
        identity.session_id(),
        identity.idempotency_key(),
        &digest,
        Some(&changed_recipe),
    ) {
        Err(error) => error,
        Ok(_) => panic!("a changed Root recipe must not acquire create authority"),
    };
    assert!(changed_error.contains("canonical rehost recipe changed"));
    assert!(
        read_lineage_create_record(root.path(), &identity)
            .unwrap()
            .is_some_and(|persisted| persisted == record),
        "a changed recipe must not replace the v3 Root authority",
    );

    assert!(matches!(
        reserve_with_rehost_recipe(
            root.path(),
            identity.workspace_id(),
            identity.session_id(),
            identity.idempotency_key(),
            &digest,
            Some(&original_recipe),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));
    assert!(!legacy_v2_writer_accepts_shard(
        &fs::read(shard_path).unwrap()
    ));
    assert_eq!(
        managed_rehost_recipe(root.path(), identity.workspace_id(), identity.session_id()).unwrap(),
        Some(original_source_recipe),
        "the first Root reservation must retain its terminal-default recipe",
    );
    assert!(matches!(
        predecessor_projection(root.path(), &identity).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Root,
    ));
}

#[test]
fn root_create_owns_lineage_capacity_across_the_create_publish_crash() {
    let root = secure_root();
    let workspace_id = "workspace-root-capacity-crash";
    let identity = ManagedCreateReconcileRequest::new(
        "create-root-capacity",
        "session-root-capacity",
        workspace_id,
    )
    .unwrap();
    let target_key = logical_key(identity.workspace_id(), identity.session_id());
    let index = shard_index(&target_key).unwrap();
    let digest = request_digest(1);
    fill_predecessor_shard_one_slot_from_capacity(root.path(), index, workspace_id);

    let error = match reserve_with_lineage_admission_with_interleave(
        root.path(),
        identity.workspace_id(),
        identity.session_id(),
        identity.idempotency_key(),
        &digest,
        ManagedCreateLineageContext {
            canonical_rehost_recipe: None,
            conversation_identity: None,
            admission: ManagedCreateLineageAdmission::Root,
        },
        || {
            Err(ManagedCreateAdmissionError::Ledger(
                "injected crash after Root create reservation".to_string(),
            ))
        },
    ) {
        Err(error) => error,
        Ok(_) => panic!("the injected crash must interrupt Root admission"),
    };
    assert_eq!(
        error.to_string(),
        "injected crash after Root create reservation"
    );

    let competitor = identity_in_shard(workspace_id, index, "root-capacity-competitor");
    assert!(matches!(
        reserve(
            root.path(),
            competitor.workspace_id(),
            competitor.session_id(),
            competitor.idempotency_key(),
            &request_digest(2),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));

    assert!(matches!(
        reserve(
            root.path(),
            identity.workspace_id(),
            identity.session_id(),
            identity.idempotency_key(),
            &digest,
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
}

#[test]
fn exact_successor_retry_repairs_forward_before_target_create_after_cutover() {
    let root = secure_root();
    let workspace_id = "workspace-successor-replay";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    let digest = request_digest(1);
    abandon_legacy_generation(root.path(), &source, &digest);
    let expected =
        publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &digest);

    let directory = root.path().join(LEDGER_DIRECTORY);
    let source_key = logical_key(source.workspace_id(), source.session_id());
    let unrelated_index = (shard_index(&source_key).unwrap() + 1) % LEDGER_SHARDS;
    drop(write_legacy_successor_shard_over_old_record_budget(
        &directory,
        unrelated_index,
        workspace_id,
    ));
    let target_key = logical_key(target.workspace_id(), target.session_id());
    let (_, predecessor_path, _) = predecessor_shard_paths(&directory, &target_key).unwrap();
    assert!(
        !read_successor_state_or_default::<ManagedCreateSuccessorPredecessorShard>(
            &predecessor_path,
        )
        .unwrap()
        .records
        .contains_key(&target_key),
        "the fault fixture must retain only the forward edge",
    );

    let ManagedCreateSuccessorLedgerState::Existing(replayed) =
        reserve_terminal_successor(root.path(), &source, || {
            panic!("an exact edge retry must not allocate another target")
        })
        .unwrap()
    else {
        panic!("the exact forward edge must replay")
    };
    assert_eq!(replayed, expected);
    assert!(matches!(
        predecessor_projection(root.path(), &target).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Predecessor(predecessor)
            if predecessor == source
    ));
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
}

#[test]
fn legacy_root_is_projected_after_one_bounded_scan() {
    let root = secure_root();
    let identity =
        ManagedCreateReconcileRequest::new("create-root", "session-root", "workspace-legacy-root")
            .unwrap();
    abandon_legacy_generation(root.path(), &identity, &request_digest(1));

    let directory = root.path().join(LEDGER_DIRECTORY);
    let target_key = logical_key(identity.workspace_id(), identity.session_id());
    let (_, predecessor_path, _) = predecessor_shard_paths(&directory, &target_key).unwrap();
    let predecessors: ManagedCreateSuccessorPredecessorShard =
        read_successor_state_or_default(&predecessor_path).unwrap();
    assert!(!predecessors.records.contains_key(&target_key));

    assert_eq!(
        oldest_successor_ancestor(root.path(), &identity).unwrap(),
        (identity.clone(), 1),
    );
    assert!(matches!(
        predecessor_projection(root.path(), &identity).unwrap(),
        ManagedCreateSuccessorPredecessorProjection::Root,
    ));
}

#[test]
fn root_conflict_is_rejected_before_forward_edge_publication() {
    let root = secure_root();
    let workspace_id = "workspace-predecessor-preflight";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    abandon_generation(root.path(), &source, &request_digest(1));
    let target = identity_in_shard(
        workspace_id,
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap(),
        "root-conflict-target",
    );
    assert!(matches!(
        reserve(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &request_digest(2),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));

    let error = reserve_terminal_successor(root.path(), &source, || {
        ManagedCreateSuccessorIdentity::new(
            target.session_id(),
            target.idempotency_key(),
            request_digest(3),
        )
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("target create authority is already claimed"));
    let directory = root.path().join(LEDGER_DIRECTORY);
    let source_key = logical_key(source.workspace_id(), source.session_id());
    let source_index = shard_index(&source_key).unwrap();
    assert!(
        !read_successor_shard_or_default(
            &directory.join(format!("successor_{source_index:02x}.json")),
        )
        .unwrap()
        .records
        .contains_key(&source_key),
        "reverse conflict preflight must reject before publishing the forward edge",
    );
}
