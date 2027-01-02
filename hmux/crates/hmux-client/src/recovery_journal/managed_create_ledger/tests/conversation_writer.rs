use super::*;
use crate::state_wait::STATE_WAIT;

struct ConversationSuccessorFixture {
    conversation: ProviderConversationIdentitySeed,
    source: ManagedCreateReconcileRequest,
    target: ManagedCreateSuccessorIdentity,
    source_index: usize,
}

fn abandoned_conversation_successor_fixture(
    root: &Path,
    workspace_id: &str,
    conversation_id: &str,
    target_prefix: &str,
) -> ConversationSuccessorFixture {
    let conversation = ProviderConversationIdentitySeed::new("fixture", conversation_id).unwrap();
    let source = ManagedCreateReconcileRequest::new(
        "create-conversation-source",
        "session-conversation-source",
        workspace_id,
    )
    .unwrap();
    let ManagedCreateLedgerState::Prepared(mut reservation) =
        reserve_with_rehost_recipe_and_conversation(
            root,
            source.workspace_id(),
            source.session_id(),
            source.idempotency_key(),
            &request_digest(1),
            None,
            Some(&conversation),
        )
        .unwrap()
    else {
        panic!("source must be prepared")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.abandon_before_completion().unwrap();
    let source_index =
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap();
    let target_identity = identity_in_shard(workspace_id, source_index, target_prefix);
    let target = ManagedCreateSuccessorIdentity::with_target_policy(
        target_identity.session_id(),
        target_identity.idempotency_key(),
        request_digest(2),
        request_digest(2),
        None,
        None,
        Some(conversation.clone()),
    )
    .unwrap();
    ConversationSuccessorFixture {
        conversation,
        source,
        target,
        source_index,
    }
}

#[test]
fn prepared_exact_conversation_recovers_its_claim_before_any_spawn() {
    let root = secure_root();
    let digest = request_digest(7);
    let identity = ProviderConversationIdentitySeed::new("codex", "conversation-claim").unwrap();
    assert!(matches!(
        reserve(root.path(), "workspace-1", "session-1", "create-1", &digest,).unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));

    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &digest,
            None,
            Some(&identity),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &digest,
            None,
            Some(&identity),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));

    let conflict = match reserve_with_rehost_recipe_and_conversation(
        root.path(),
        "workspace-2",
        "session-2",
        "create-2",
        &request_digest(8),
        None,
        Some(&identity),
    ) {
        Err(error) => error,
        Ok(_) => panic!("a second logical session must not acquire the same conversation"),
    };
    assert_eq!(
        conflict.code(),
        Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
    );

    let other_provider =
        ProviderConversationIdentitySeed::new("claude", "conversation-claim").unwrap();
    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            "workspace-3",
            "session-3",
            "create-3",
            &request_digest(9),
            None,
            Some(&other_provider),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
}

#[test]
fn checkpointed_reconcile_tombstone_releases_the_exact_conversation_writer() {
    let root = secure_root();
    let digest = request_digest(7);
    let identity = ProviderConversationIdentitySeed::new("fixture", "conversation-claim").unwrap();
    let ManagedCreateLedgerState::Prepared(mut initial) =
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &digest,
            None,
            Some(&identity),
        )
        .unwrap()
    else {
        panic!("the exact writer must be prepared")
    };
    initial.checkpoint_pre_spawn_absence().unwrap();
    drop(initial);

    let mismatch_request =
        ManagedCreateReconcileRequest::new("another-create", "session-1", "workspace-1").unwrap();
    let mismatch = match reconcile_identity(root.path(), &mismatch_request) {
        Err(error) => error,
        Ok(_) => panic!("a different idempotency identity must not observe the record"),
    };
    assert!(mismatch.contains("idempotency identity changed"));

    let exact = ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1").unwrap();
    let ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(mut reservation) =
        reconcile_identity(root.path(), &exact).unwrap()
    else {
        panic!("the exact prepared record must remain intact after a mismatched lookup")
    };
    reservation.abandon_before_completion().unwrap();
    assert!(matches!(
        reconcile_identity(root.path(), &exact).unwrap(),
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion
    ));
    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &digest,
            None,
            Some(&identity),
        )
        .unwrap(),
        ManagedCreateLedgerState::Retired
    ));
    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            "workspace-2",
            "session-2",
            "create-2",
            &request_digest(8),
            None,
            Some(&identity),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
}

#[test]
fn released_conversation_writer_is_reserved_for_the_exact_successor() {
    let root = secure_root();
    let workspace_id = "workspace-successor-conversation-handoff";
    let conversation =
        ProviderConversationIdentitySeed::new("fixture", "conversation-successor").unwrap();
    let source = ManagedCreateReconcileRequest::new(
        "create-conversation-source",
        "session-conversation-source",
        workspace_id,
    )
    .unwrap();
    let source_index =
        shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap();
    let target_identity = identity_in_shard(workspace_id, source_index, "conversation-target");
    let target = ManagedCreateSuccessorIdentity::with_target_policy(
        target_identity.session_id(),
        target_identity.idempotency_key(),
        request_digest(2),
        request_digest(2),
        None,
        None,
        Some(conversation.clone()),
    )
    .unwrap();
    let ManagedCreateLedgerState::Prepared(mut source_reservation) =
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            source.workspace_id(),
            source.session_id(),
            source.idempotency_key(),
            &request_digest(1),
            None,
            Some(&conversation),
        )
        .unwrap()
    else {
        panic!("source must be prepared")
    };
    source_reservation.checkpoint_pre_spawn_absence().unwrap();
    source_reservation.abandon_before_completion().unwrap();
    assert_eq!(
        reserve_successor_intent_with_conversation(
            root.path(),
            &source,
            Some(&conversation),
            || Ok(target.clone()),
        )
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(target.clone())
    );

    let competitor = ManagedCreateReconcileRequest::new(
        "create-conversation-competitor",
        "session-conversation-competitor",
        workspace_id,
    )
    .unwrap();
    let conflict = admission_error(reserve_with_rehost_recipe_and_conversation(
        root.path(),
        competitor.workspace_id(),
        competitor.session_id(),
        competitor.idempotency_key(),
        &request_digest(3),
        None,
        Some(&conversation),
    ));
    assert_eq!(
        conflict.code(),
        Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
    );

    assert!(matches!(
        reserve_successor_with_rehost_recipe_and_conversation(
            root.path(),
            source.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &target.request_digest,
            None,
            Some(&conversation),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
}

#[test]
fn successor_publish_holds_the_conversation_claim_against_a_racing_root() {
    let root = secure_root();
    let workspace_id = "workspace-successor-conversation-advance-first";
    let ConversationSuccessorFixture {
        conversation,
        source,
        target,
        source_index,
    } = abandoned_conversation_successor_fixture(
        root.path(),
        workspace_id,
        "conversation-advance-first",
        "advance-first-target",
    );
    let competing = identity_in_shard(
        workspace_id,
        (source_index + 1) % LEDGER_SHARDS,
        "advance-first-root",
    );

    let (allocation_started_tx, allocation_started_rx) = mpsc::channel();
    let (resume_advance_tx, resume_advance_rx) = mpsc::channel();
    let advance_root = root.path().to_path_buf();
    let advance_source = source.clone();
    let advance_target = target.clone();
    let advance_conversation = conversation.clone();
    let advance = thread::spawn(move || {
        reserve_successor_intent_with_conversation(
            &advance_root,
            &advance_source,
            Some(&advance_conversation),
            || {
                allocation_started_tx.send(()).unwrap();
                resume_advance_rx.recv().unwrap();
                Ok(advance_target.clone())
            },
        )
    });
    allocation_started_rx
        .recv_timeout(STATE_WAIT)
        .expect("advance must reach allocation while owning its admission locks");

    let (root_result_tx, root_result_rx) = mpsc::channel();
    let (root_lock_attempt_tx, root_lock_attempt_rx) = mpsc::channel();
    let competing_root = root.path().to_path_buf();
    let competing_conversation = conversation.clone();
    let competing_thread = thread::spawn(move || {
        let result = reserve_with_lineage_admission_with_hooks(
            &competing_root,
            (
                competing.workspace_id(),
                competing.session_id(),
                competing.idempotency_key(),
            ),
            &request_digest(3),
            ManagedCreateLineageContext {
                canonical_rehost_recipe: None,
                conversation_identity: Some(&competing_conversation),
                admission: ManagedCreateLineageAdmission::Root,
            },
            || root_lock_attempt_tx.send(()).unwrap(),
            || Ok(()),
        );
        root_result_tx.send(result).unwrap();
    });
    root_lock_attempt_rx
        .recv_timeout(STATE_WAIT)
        .expect("Root contender must reach the conversation lock attempt");
    assert!(
        matches!(
            root_result_rx.recv_timeout(Duration::from_millis(250)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "a Root claim must wait while successor publication owns the conversation shard",
    );
    resume_advance_tx.send(()).unwrap();
    assert_eq!(
        advance.join().unwrap().unwrap(),
        ManagedCreateSuccessorLedgerState::Created(target),
    );
    let competing_result = root_result_rx.recv_timeout(STATE_WAIT).unwrap();
    let conflict = admission_error(competing_result);
    assert_eq!(
        conflict.code(),
        Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
    );
    competing_thread.join().unwrap();
}

#[test]
fn successor_publish_refuses_a_root_claim_that_won_the_conversation_shard() {
    let root = secure_root();
    let workspace_id = "workspace-successor-conversation-root-first";
    let ConversationSuccessorFixture {
        conversation,
        source,
        target,
        source_index,
    } = abandoned_conversation_successor_fixture(
        root.path(),
        workspace_id,
        "conversation-root-first",
        "root-first-target",
    );
    let competing = identity_in_shard(
        workspace_id,
        (source_index + 1) % LEDGER_SHARDS,
        "root-first-winner",
    );
    let competing_digest = request_digest(3);

    let (root_published_tx, root_published_rx) = mpsc::channel();
    let (resume_root_tx, resume_root_rx) = mpsc::channel();
    let competing_root = root.path().to_path_buf();
    let competing_conversation = conversation.clone();
    let competing_for_thread = competing.clone();
    let root_thread = thread::spawn(move || {
        reserve_with_lineage_admission_with_interleave(
            &competing_root,
            competing_for_thread.workspace_id(),
            competing_for_thread.session_id(),
            competing_for_thread.idempotency_key(),
            &competing_digest,
            ManagedCreateLineageContext {
                canonical_rehost_recipe: None,
                conversation_identity: Some(&competing_conversation),
                admission: ManagedCreateLineageAdmission::Root,
            },
            || {
                root_published_tx.send(()).unwrap();
                resume_root_rx.recv().unwrap();
                Ok(())
            },
        )
    });
    root_published_rx
        .recv_timeout(STATE_WAIT)
        .expect("Root must pause after publishing while its claim lock remains held");

    let (conversation_lock_attempt_tx, conversation_lock_attempt_rx) = mpsc::channel();
    let (allocation_started_tx, allocation_started_rx) = mpsc::channel();
    let advance_root = root.path().to_path_buf();
    let advance_source = source.clone();
    let advance_target = target.clone();
    let advance_conversation = conversation.clone();
    let advance = thread::spawn(move || {
        reserve_successor_intent_with_conversation_and_lock_attempt(
            &advance_root,
            &advance_source,
            Some(&advance_conversation),
            || conversation_lock_attempt_tx.send(()).unwrap(),
            || {
                allocation_started_tx.send(()).unwrap();
                Ok(advance_target.clone())
            },
        )
    });
    conversation_lock_attempt_rx
        .recv_timeout(STATE_WAIT)
        .expect("advance contender must reach the conversation lock attempt");
    let advanced_while_root_held = allocation_started_rx
        .recv_timeout(Duration::from_millis(250))
        .is_ok();
    resume_root_tx.send(()).unwrap();
    assert!(matches!(
        root_thread.join().unwrap().unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
    let advance_error = advance.join().unwrap().unwrap_err();
    assert!(
        !advanced_while_root_held,
        "successor allocation must wait for the conversation-first Root transaction",
    );
    assert_eq!(
        advance_error.code(),
        Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
    );
    assert!(matches!(
        ledger_record(root.path(), &source)
            .authority
            .expect("current source must retain v3 authority")
            .successor,
        ManagedCreateSuccessorSlotV3::Vacant,
    ));
}

#[test]
fn existing_successor_replay_reports_durable_edge_with_unrelated_conversation_claim() {
    let root = secure_root();
    let workspace_id = "workspace-successor-conversation-existing-conflict";
    let ConversationSuccessorFixture {
        conversation,
        source,
        target,
        source_index,
    } = abandoned_conversation_successor_fixture(
        root.path(),
        workspace_id,
        "conversation-existing-conflict",
        "existing-conflict-target",
    );
    let competing = identity_in_shard(
        workspace_id,
        (source_index + 1) % LEDGER_SHARDS,
        "existing-conflict-root",
    );
    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            competing.workspace_id(),
            competing.session_id(),
            competing.idempotency_key(),
            &request_digest(3),
            None,
            Some(&conversation),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_),
    ));

    let ManagedCreateSuccessorInspection::Found {
        slot: ManagedCreateSuccessorSlot::Vacant(mut reservation),
        ..
    } = inspect_successor_node(root.path(), &source, None).unwrap()
    else {
        panic!("the released source must still expose its vacant successor slot")
    };
    publish_successor_candidate(&mut reservation, &source, &target, || Ok(())).unwrap();
    drop(reservation);

    let allocations = AtomicUsize::new(0);
    let replay = reserve_successor_intent_with_conversation(
        root.path(),
        &source,
        Some(&conversation),
        || {
            allocations.fetch_add(1, Ordering::SeqCst);
            Ok(target.clone())
        },
    )
    .unwrap();
    let ManagedCreateSuccessorLedgerState::ExistingUnavailable { successor, error } = replay else {
        panic!("an unavailable replay must retain the durable successor edge")
    };
    assert_eq!(successor, target);
    assert_eq!(
        error.code(),
        Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
    );
    assert_eq!(allocations.load(Ordering::SeqCst), 0);
    assert!(matches!(
        ledger_record(root.path(), &source)
            .authority
            .expect("source must retain direct lineage")
            .successor,
        ManagedCreateSuccessorSlotV3::Intent { .. },
    ));
}

#[test]
fn exact_retry_refuses_a_changed_claim_owner_fingerprint() {
    let root = secure_root();
    let digest = request_digest(7);
    let identity = ProviderConversationIdentitySeed::new("codex", "conversation-claim").unwrap();
    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &digest,
            None,
            Some(&identity),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));

    let directory = root.path().join(LEDGER_DIRECTORY);
    let claim_key = conversation_writer_key(&identity);
    let shard_path = directory.join(format!(
        "conversation_writer_{:02x}.json",
        shard_index(&claim_key).unwrap()
    ));
    let mut shard = read_conversation_writer_shard_or_default(&shard_path).unwrap();
    shard
        .claims
        .get_mut(&claim_key)
        .unwrap()
        .owner
        .request_digest = request_digest(8);
    write_conversation_writer_shard(&directory, &shard_path, &shard).unwrap();

    let error = match reserve_with_rehost_recipe_and_conversation(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &digest,
        None,
        Some(&identity),
    ) {
        Err(error) => error,
        Ok(_) => panic!("a changed owner fingerprint must not be repaired or replaced"),
    };
    assert_eq!(error.code(), None);
    assert_eq!(
        error.to_string(),
        "hmux_managed_conversation_writer_invalid: claim owner changed"
    );
    assert_eq!(
        read_conversation_writer_shard_or_default(&shard_path)
            .unwrap()
            .claims
            .get(&claim_key)
            .unwrap()
            .owner
            .request_digest,
        request_digest(8),
        "admission must leave conflicting durable evidence untouched"
    );
}

#[test]
fn recovery_finishes_a_successor_claim_interrupted_after_record_activation() {
    let root = secure_root();
    let ConversationSuccessorFixture {
        conversation,
        source,
        target,
        ..
    } = abandoned_conversation_successor_fixture(root.path(), "workspace", "interrupted", "target");
    reserve_successor_intent_with_conversation(root.path(), &source, Some(&conversation), || {
        Ok(target.clone())
    })
    .unwrap();
    // A crash after writing the target record but before committing the
    // writer leaves the same state as metadata-only admission.
    reservation::prepare_request_metadata(
        root.path(),
        (
            source.workspace_id(),
            target.session_id(),
            target.idempotency_key(),
        ),
        successor_canonical_request_digest(&target),
        ManagedCreateLineageContext {
            canonical_rehost_recipe: None,
            conversation_identity: Some(&conversation),
            admission: ManagedCreateLineageAdmission::Successor,
        },
    )
    .unwrap();
    let ManagedCreateSuccessorChainResolution::Pending { chain } =
        prepare_chain_reconciliation(root.path(), &source).unwrap()
    else {
        panic!("expected an unstarted target")
    };
    let ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(mut launch) =
        reconcile_identity(root.path(), chain.effective()).unwrap()
    else {
        panic!("expected the original reservation")
    };
    launch.checkpoint_pre_spawn_absence().unwrap();
    launch.abandon_before_completion().unwrap();
    assert_eq!(
        conversation_writer_holder(root.path(), &conversation, &[]).unwrap(),
        None
    );
}
