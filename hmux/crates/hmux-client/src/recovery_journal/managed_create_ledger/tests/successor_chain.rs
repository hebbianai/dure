use super::*;

#[test]
fn terminal_source_reserves_one_successor_across_concurrent_callers() {
    let root = secure_root();
    let ManagedCreateLedgerState::Prepared(mut source) = reserve(
        root.path(),
        "workspace-successor",
        "session-source",
        "create-source",
        &request_digest(1),
    )
    .unwrap() else {
        panic!("source must be prepared")
    };
    source.checkpoint_pre_spawn_absence().unwrap();
    source.abandon_before_completion().unwrap();
    drop(source);

    let start = Arc::new(Barrier::new(9));
    let allocations = Arc::new(AtomicUsize::new(0));
    let mut workers = Vec::new();
    for index in 0..8 {
        let root = root.path().to_path_buf();
        let start = Arc::clone(&start);
        let allocations = Arc::clone(&allocations);
        workers.push(thread::spawn(move || {
            let source = ManagedCreateReconcileRequest::new(
                "create-source",
                "session-source",
                "workspace-successor",
            )
            .unwrap();
            start.wait();
            reserve_terminal_successor(&root, &source, || {
                allocations.fetch_add(1, Ordering::SeqCst);
                Ok(successor_in_source_shard(
                    &source,
                    &format!("successor-{index}"),
                    &request_digest((index + 2) as u8),
                ))
            })
            .unwrap()
        }));
    }
    start.wait();
    let results = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(allocations.load(Ordering::SeqCst), 1);
    let created = results
        .iter()
        .filter_map(|result| match result {
            ManagedCreateSuccessorLedgerState::Created(successor) => Some(successor),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(created.len(), 1);
    let successor = created[0];
    assert!(results.iter().all(|result| match result {
        ManagedCreateSuccessorLedgerState::Created(candidate)
        | ManagedCreateSuccessorLedgerState::Existing(candidate) => candidate == successor,
        ManagedCreateSuccessorLedgerState::ExistingUnavailable { .. }
        | ManagedCreateSuccessorLedgerState::NotFound
        | ManagedCreateSuccessorLedgerState::Pending
        | ManagedCreateSuccessorLedgerState::Closed => false,
    }));
    assert!(matches!(
        reserve(
            root.path(),
            "workspace-successor",
            "session-source",
            "create-source",
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Retired
    ));
    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-successor",
    )
    .unwrap();
    assert_eq!(
        reserve_terminal_successor(root.path(), &source, || {
            panic!("an ordinary legacy ledger retry must not erase the sibling successor")
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Existing(successor.clone())
    );
    assert!(matches!(
        successor.ensure_request_policy_digests(&request_digest(99), &request_digest(99), None,),
        Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict)
    ));
}

#[test]
fn legacy_successor_v1_replays_after_digest_domain_upgrade() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-successor-legacy",
    )
    .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));

    let target = ManagedCreateReconcileRequest::new(
        "create-target",
        "session-target",
        source.workspace_id(),
    )
    .unwrap();
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &request_digest(2));

    let directory = root.path().join(LEDGER_DIRECTORY);
    let key = logical_key(source.workspace_id(), source.session_id());
    let successor_path =
        directory.join(format!("successor_{:02x}.json", shard_index(&key).unwrap()));
    let shard: serde_json::Value =
        serde_json::from_slice(&fs::read(&successor_path).unwrap()).unwrap();
    let durable = shard["records"][&key]["successor"].as_object().unwrap();
    assert!(durable.contains_key("requestDigest"));
    assert!(!durable.contains_key("canonicalRequestDigest"));
    assert!(!durable.contains_key("rehostRecipeDigest"));

    let replayed = reserve_terminal_successor(root.path(), &source, || {
        panic!("a retained v1 edge must replay without allocating another successor")
    })
    .unwrap();
    let ManagedCreateSuccessorLedgerState::Existing(replayed) = replayed else {
        panic!("the retained v1 edge must remain the successor")
    };
    assert_eq!(replayed.session_id(), "session-target");
    assert_eq!(replayed.idempotency_key(), "create-target");
}

#[test]
fn exact_retry_backfills_split_digests_for_a_retained_v1_edge() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-successor-backfill",
    )
    .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));

    let legacy = request_digest(2);
    let canonical = request_digest(3);
    let recipe = request_digest(4);
    let target = ManagedCreateReconcileRequest::new(
        "create-target",
        "session-target",
        source.workspace_id(),
    )
    .unwrap();
    let created =
        publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &legacy);
    created
        .ensure_request_policy_digests(&legacy, &canonical, Some(&recipe))
        .unwrap();

    ensure_successor_digest_projection(root.path(), &source, &created, &canonical, Some(&recipe))
        .unwrap();
    let ManagedCreateSuccessorLedgerState::Existing(projected) =
        reserve_terminal_successor(root.path(), &source, || {
            panic!("projection backfill must not allocate a new edge")
        })
        .unwrap()
    else {
        panic!("the projected edge must replay")
    };
    projected
        .ensure_request_policy_digests(&legacy, &canonical, Some(&recipe))
        .unwrap();
    assert!(matches!(
        projected.ensure_request_policy_digests(&legacy, &request_digest(5), Some(&recipe),),
        Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict)
    ));
    assert!(matches!(
        projected.ensure_request_policy_digests(&legacy, &canonical, Some(&request_digest(6)),),
        Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict)
    ));
}

#[test]
fn reverse_snapshot_accepts_edge_then_digest_writer_interleaving() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-successor-snapshot",
    )
    .unwrap();
    let target = ManagedCreateReconcileRequest::new(
        "create-target",
        "session-target",
        source.workspace_id(),
    )
    .unwrap();
    abandon_generation(root.path(), &source, &request_digest(1));

    let directory = root.path().join(LEDGER_DIRECTORY);
    let record_key = logical_key(source.workspace_id(), source.session_id());
    let index = shard_index(&record_key).unwrap();
    let successor_path = directory.join(format!("successor_{index:02x}.json"));
    let successor_digest_path = directory.join(format!("successor_digest_{index:02x}.json"));
    let successor = ManagedCreateSuccessorIdentity::with_policy_digests(
        target.session_id(),
        target.idempotency_key(),
        request_digest(2),
        request_digest(3),
        None,
    )
    .unwrap();

    let (successors, digest_snapshot) =
        read_successor_topology_snapshot_with_interleave(&directory, index, || {
            let mut successors = ManagedCreateSuccessorShard::default();
            successors.records.insert(
                record_key.clone(),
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

            let mut digests = ManagedCreateSuccessorDigestShard::default();
            digests.records.insert(
                record_key.clone(),
                successor_digest_record(&source, &successor)
                    .unwrap()
                    .unwrap(),
            );
            write_successor_shard(&directory, &successor_digest_path, &digests).unwrap();
        })
        .unwrap();

    assert!(successors.records.contains_key(&record_key));
    assert!(
        digest_snapshot.records.is_empty(),
        "the unlocked snapshot must retain the older optional digest view",
    );
}

#[test]
fn successor_chain_read_distinguishes_absent_pending_and_terminal_without_allocating() {
    let root = secure_root();
    let unknown = ManagedCreateReconcileRequest::new(
        "create-unknown",
        "session-unknown",
        "workspace-successor-read",
    )
    .unwrap();
    assert_eq!(
        resolve_successor_chain(root.path(), &unknown).unwrap(),
        ManagedCreateSuccessorChainResolution::NotFound,
    );

    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-successor-read",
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
    assert_eq!(
        resolve_successor_chain(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::Pending {
            chain: successor_chain(vec![source.clone()]),
        },
    );
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.abandon_before_completion().unwrap();
    assert_eq!(
        resolve_successor_chain(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
            chain: successor_chain(vec![source.clone()]),
            stop_receipt: None,
        },
    );

    let allocations = AtomicUsize::new(0);
    assert_eq!(allocations.load(Ordering::SeqCst), 0);
    let target = successor_in_source_shard(&source, "read-target", &request_digest(2));
    assert!(matches!(
        reserve_terminal_successor(root.path(), &source, || {
            allocations.fetch_add(1, Ordering::SeqCst);
            Ok(target.clone())
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(_),
    ));
    assert_eq!(allocations.load(Ordering::SeqCst), 1);
    assert!(matches!(
        resolve_successor_chain(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::Pending { chain }
            if chain.identities().len() == 2
                && chain.identities()[0] == source
                && chain.identities()[1].session_id() == target.session_id()
    ));
}

#[test]
fn successor_resolution_recovers_oldest_ancestor_and_prior_stop_receipts() {
    let root = secure_root();
    let workspace_id = "workspace-ancestor-chain";
    let ancestor =
        ManagedCreateReconcileRequest::new("create-a", "session-a", workspace_id).unwrap();
    let ancestor_index =
        shard_index(&logical_key(ancestor.workspace_id(), ancestor.session_id())).unwrap();
    let requested = identity_in_shard(workspace_id, ancestor_index, "ancestor-b");
    let effective = identity_in_shard(workspace_id, ancestor_index, "ancestor-c");
    let digest_a = request_digest(1);
    let digest_b = request_digest(2);
    let digest_c = request_digest(3);

    let stop_a = complete_and_retire_generation(
        root.path(),
        &ancestor,
        &digest_a,
        1,
        ManagedCreateLineageAdmission::Root,
    );
    assert!(matches!(
        reserve_terminal_successor(root.path(), &ancestor, || {
            Ok(successor_for_target(&requested, &digest_b))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(_)
    ));
    let stop_b = complete_and_retire_generation(
        root.path(),
        &requested,
        &digest_b,
        2,
        ManagedCreateLineageAdmission::Successor,
    );
    assert!(matches!(
        reserve_terminal_successor(root.path(), &requested, || {
            Ok(successor_for_target(&effective, &digest_c))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(_)
    ));
    assert!(matches!(
        reserve_successor_with_rehost_recipe_and_conversation(
            root.path(),
            effective.workspace_id(),
            effective.session_id(),
            effective.idempotency_key(),
            &digest_c,
            None,
            None,
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));

    let ManagedCreateSuccessorChainResolution::Pending { chain } =
        claim_successor_chain_cleanup(root.path(), &requested).unwrap()
    else {
        panic!("the requested successor must resolve through its pending tail")
    };
    assert_eq!(
        chain.identities(),
        &[ancestor.clone(), requested, effective.clone()],
        "a stop requested at B must recover the immutable A -> B ancestry",
    );
    assert_eq!(chain.effective(), &effective);
    assert_eq!(chain.prior_stop_receipts(), &[stop_a, stop_b]);
}

#[test]
fn ancestor_ambiguity_isolated_to_the_exact_target_after_coverage() {
    let root = secure_root();
    let workspace_id = "workspace-ancestor-ambiguity";
    let target =
        ManagedCreateReconcileRequest::new("create-target", "session-target", workspace_id)
            .unwrap();
    for index in 0..2 {
        let source = ManagedCreateReconcileRequest::new(
            format!("create-source-{index}"),
            format!("session-source-{index}"),
            workspace_id,
        )
        .unwrap();
        abandon_legacy_generation(root.path(), &source, &request_digest(1));
        publish_legacy_successor_without_chain_bound(
            root.path(),
            &source,
            &target,
            &request_digest(2),
        );
    }

    let unrelated =
        ManagedCreateReconcileRequest::new("create-unrelated", "session-unrelated", workspace_id)
            .unwrap();
    assert!(matches!(
        reserve(
            root.path(),
            unrelated.workspace_id(),
            unrelated.session_id(),
            unrelated.idempotency_key(),
            &request_digest(3),
        ),
        Ok(ManagedCreateLedgerState::Prepared(_))
    ));
    assert!(
        root.path()
            .join(LEDGER_DIRECTORY)
            .join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE)
            .exists(),
        "the locator can cover ambiguous topology without choosing an owner",
    );
    assert!(
        matches!(
            predecessor_projection(root.path(), &target),
            Err(ManagedCreateAdmissionError::SuccessorLineageConflict),
        ),
        "only the ambiguous target must fail closed",
    );
}

#[test]
fn successor_admission_refuses_the_129th_identity_before_allocator() {
    assert_eq!(
        max_successor_chain_identities(),
        MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES
    );
    let root = secure_root();
    let workspace_id = "workspace-successor-admission-bound";
    let digest = request_digest(1);
    let identities = (0..=MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES)
        .map(|index| {
            ManagedCreateReconcileRequest::new(
                format!("create-{index}"),
                format!("session-{index}"),
                workspace_id,
            )
            .unwrap()
        })
        .collect::<Vec<_>>();

    for identity in identities
        .iter()
        .take(MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES)
    {
        abandon_legacy_generation(root.path(), identity, &digest);
    }
    for pair in identities[..MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES].windows(2) {
        let successor =
            publish_legacy_successor_without_chain_bound(root.path(), &pair[0], &pair[1], &digest);
        project_predecessor(root.path(), &pair[0], &successor);
    }

    let source = &identities[MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES - 1];
    let target = &identities[MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES];
    let allocations = AtomicUsize::new(0);
    let error = reserve_terminal_successor(root.path(), source, || {
        allocations.fetch_add(1, Ordering::SeqCst);
        ManagedCreateSuccessorIdentity::new(target.session_id(), target.idempotency_key(), &digest)
    })
    .unwrap_err();
    let error = error.to_string();
    assert!(
        error.contains("hmux_managed_create_successor_capacity"),
        "the protocol-size bound must reject successor admission: {error}",
    );
    assert_eq!(allocations.load(Ordering::SeqCst), 0);
    let record_key = logical_key(source.workspace_id(), source.session_id());
    let index = shard_index(&record_key).unwrap();
    assert!(
        !read_successor_shard_or_default(
            &root
                .path()
                .join(LEDGER_DIRECTORY)
                .join(format!("successor_{index:02x}.json")),
        )
        .unwrap()
        .records
        .contains_key(&record_key),
        "the 129th successor edge must not be published",
    );
}

#[test]
fn destructive_resolution_rejects_a_legacy_oversized_chain_before_claim() {
    let root = secure_root();
    let workspace_id = "workspace-legacy-chain-bound";
    let digest = request_digest(1);
    let identities = (0..=MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES)
        .map(|index| {
            ManagedCreateReconcileRequest::new(
                format!("create-{index}"),
                format!("session-{index}"),
                workspace_id,
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    for identity in &identities {
        abandon_legacy_generation(root.path(), identity, &digest);
    }
    for pair in identities.windows(2) {
        let successor =
            publish_legacy_successor_without_chain_bound(root.path(), &pair[0], &pair[1], &digest);
        project_predecessor(root.path(), &pair[0], &successor);
    }

    let effective = identities.last().unwrap();
    let error = claim_successor_chain_cleanup(root.path(), effective).unwrap_err();
    assert!(
        error.contains("hmux_managed_create_successor_capacity"),
        "the legacy protocol-size bound must fail before cleanup: {error}",
    );
    let effective_record = ledger_record(root.path(), effective);
    assert_eq!(
        effective_record.schema_version,
        LEDGER_RECORD_SCHEMA_VERSION_V2
    );
    let record_key = logical_key(effective.workspace_id(), effective.session_id());
    let index = shard_index(&record_key).unwrap();
    assert!(
        !read_successor_shard_or_default(
            &root
                .path()
                .join(LEDGER_DIRECTORY)
                .join(format!("successor_{index:02x}.json")),
        )
        .unwrap()
        .records
        .contains_key(&record_key),
        "an oversized legacy chain must not publish a cleanup closure",
    );
}

#[test]
fn successor_chain_requires_edge_digest_to_match_target_admission() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new(
        "create-source",
        "session-source",
        "workspace-successor-digest",
    )
    .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    let target = ManagedCreateReconcileRequest::new(
        "create-target",
        "session-target",
        source.workspace_id(),
    )
    .unwrap();
    let successor = publish_legacy_successor_without_chain_bound(
        root.path(),
        &source,
        &target,
        &request_digest(2),
    );
    ensure_successor_digest_projection(root.path(), &source, &successor, &request_digest(2), None)
        .unwrap();
    assert!(matches!(
        reserve_successor_with_rehost_recipe_and_conversation(
            root.path(),
            source.workspace_id(),
            "session-target",
            "create-target",
            &request_digest(3),
            None,
            None,
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));

    let error = resolve_successor_chain(root.path(), &source).unwrap_err();
    assert!(
        error.contains("hmux_managed_create_successor_digest_conflict"),
        "unexpected authority error: {error}",
    );
}

#[test]
fn successor_chain_requires_raw_rehost_digest_to_match_target_admission() {
    let root = secure_root();
    let workspace_id = "workspace-successor-recipe-digest";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    let target_identity = ManagedCreateReconcileRequest::new(
        "create-target",
        "session-target",
        source.workspace_id(),
    )
    .unwrap();
    let successor = publish_legacy_successor_without_chain_bound(
        root.path(),
        &source,
        &target_identity,
        &request_digest(2),
    );
    ensure_successor_digest_projection(
        root.path(),
        &source,
        &successor,
        &request_digest(3),
        Some(&request_digest(4)),
    )
    .unwrap();

    let target = ManagedCreateRequest::new(
        "create-target",
        "session-target",
        workspace_id,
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
                "changed".into(),
                MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
            ],
            None,
        )
        .unwrap(),
    )
    .unwrap();
    let source_recipe = ManagedRehostSourceRecipe::from_create_request(&target)
        .unwrap()
        .unwrap();
    let source_recipe = serde_json::to_string(&source_recipe).unwrap();
    assert!(matches!(
        reserve_successor_with_rehost_recipe_and_conversation(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &request_digest(3),
            Some(&source_recipe),
            None,
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));

    let error = resolve_successor_chain(root.path(), &source).unwrap_err();
    assert!(
        error.contains("hmux_managed_create_successor_digest_conflict"),
        "unexpected authority error: {error}",
    );
}

#[test]
fn recipe_bearing_legacy_successor_replays_and_claims_after_target_admission() {
    let root = secure_root();
    let workspace_id = "workspace-successor-legacy-recipe";
    let source =
        ManagedCreateReconcileRequest::new("create-source", "session-source", workspace_id)
            .unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));

    let target = ManagedCreateRequest::new(
        "create-target",
        "session-target",
        workspace_id,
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
            None,
        )
        .unwrap(),
    )
    .unwrap();
    let legacy_request = target
        .clone()
        .with_terminal_default_colors_option(None)
        .unwrap();
    let legacy_digest = request_fingerprint(&[&serde_json::to_string(&legacy_request).unwrap()]);
    let canonical_digest =
        request_fingerprint(&[&target.canonical_create_identity_json().unwrap()]);
    assert_ne!(
        legacy_digest, canonical_digest,
        "a recipe-bearing v1 edge used the old combined digest domain"
    );
    let target_identity = ManagedCreateReconcileRequest::new(
        target.idempotency_key(),
        target.session_id(),
        target.workspace_id(),
    )
    .unwrap();
    publish_legacy_successor_without_chain_bound(
        root.path(),
        &source,
        &target_identity,
        &legacy_digest,
    );

    let source_recipe = ManagedRehostSourceRecipe::from_create_request(&target)
        .unwrap()
        .unwrap();
    let source_recipe = serde_json::to_string(&source_recipe).unwrap();
    let ManagedCreateLedgerState::Prepared(mut target_reservation) =
        reserve_successor_with_rehost_recipe_and_conversation(
            root.path(),
            target.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &canonical_digest,
            Some(&source_recipe),
            None,
        )
        .unwrap()
    else {
        panic!("target must be admitted")
    };
    target_reservation.checkpoint_pre_spawn_absence().unwrap();
    target_reservation.abandon_before_completion().unwrap();

    assert_eq!(
        resolve_successor_chain(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
            chain: successor_chain(vec![source.clone(), target_identity.clone()]),
            stop_receipt: None,
        },
    );
    assert_eq!(
        claim_successor_chain_cleanup(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
            chain: successor_chain(vec![source.clone(), target_identity.clone()]),
            stop_receipt: None,
        },
    );
    assert_eq!(
        reserve_terminal_successor(root.path(), &target_identity, || {
            panic!("cleanup claim must close the legacy target's successor slot")
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Closed,
    );
}

#[test]
fn unknown_and_pending_sources_do_not_run_the_successor_allocator() {
    let root = secure_root();
    let pending = ManagedCreateReconcileRequest::new(
        "create-pending",
        "session-pending",
        "workspace-successor",
    )
    .unwrap();
    let unknown = ManagedCreateReconcileRequest::new(
        "create-unknown",
        "session-unknown",
        "workspace-successor",
    )
    .unwrap();
    let called = AtomicBool::new(false);
    assert!(matches!(
        reserve_terminal_successor(root.path(), &unknown, || {
            called.store(true, Ordering::SeqCst);
            ManagedCreateSuccessorIdentity::new("never-session", "never-create", request_digest(1))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::NotFound
    ));
    assert!(!called.load(Ordering::SeqCst));

    assert!(matches!(
        reserve(
            root.path(),
            pending.workspace_id(),
            pending.session_id(),
            pending.idempotency_key(),
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
    assert!(matches!(
        reserve_terminal_successor(root.path(), &pending, || {
            called.store(true, Ordering::SeqCst);
            ManagedCreateSuccessorIdentity::new("never-session", "never-create", request_digest(1))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Pending
    ));
    assert!(!called.load(Ordering::SeqCst));
}

#[test]
fn unknown_source_bypasses_unrelated_legacy_predecessor_scan() {
    let root = secure_root();
    let unknown = ManagedCreateReconcileRequest::new(
        "create-unknown-scan",
        "session-unknown-scan",
        "workspace-unknown-scan",
    )
    .unwrap();
    let directory = root.path().join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).unwrap();
    drop(write_legacy_successor_shard_over_old_record_budget(
        &directory,
        0,
        unknown.workspace_id(),
    ));
    let called = AtomicBool::new(false);

    assert!(matches!(
        reserve_terminal_successor(root.path(), &unknown, || {
            called.store(true, Ordering::SeqCst);
            ManagedCreateSuccessorIdentity::new("never-session", "never-create", request_digest(1))
        })
        .unwrap(),
        ManagedCreateSuccessorLedgerState::NotFound,
    ));
    assert!(!called.load(Ordering::SeqCst));
}

#[test]
fn reconciliation_prepares_a_legacy_edge_without_a_target_record() {
    let root = secure_root();
    let source = ManagedCreateReconcileRequest::new("create-a", "source", "workspace").unwrap();
    let target = ManagedCreateReconcileRequest::new("create-b", "target", "workspace").unwrap();
    abandon_legacy_generation(root.path(), &source, &request_digest(1));
    publish_legacy_successor_without_chain_bound(root.path(), &source, &target, &request_digest(2));
    assert!(matches!(
        resolve_successor_chain(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::UnbornSuccessor { .. }
    ));
    assert!(matches!(
        prepare_chain_reconciliation(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::Pending { chain } if chain.effective() == &target
    ));
    let ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(mut reservation) =
        reconcile_identity(root.path(), &target).unwrap()
    else {
        panic!("only the original reservation should exist")
    };
    assert_eq!(reservation.record.request_digest, request_digest(2));
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.abandon_before_completion().unwrap();
    assert!(matches!(
        resolve_successor_chain(root.path(), &source).unwrap(),
        ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor { chain, .. }
            if chain.effective() == &target
    ));
}
