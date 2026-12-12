use super::*;

fn rehost_source_recipe() -> (String, String) {
    let request = ManagedCreateRequest::new(
        "create-1",
        "session-1",
        "workspace-1",
        "codex",
        PermissionMode::BypassApprovals,
        "/tmp",
        vec![
            "/bin/sh".into(),
            "-lc".into(),
            "exec provider --token original-secret".into(),
        ],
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
                "codex".into(),
                "resume".into(),
                MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
            ],
            Some("credential-reference-1".into()),
        )
        .unwrap(),
    )
    .unwrap();
    let request_json = serde_json::to_string(&request).unwrap();
    let recipe = ManagedRehostSourceRecipe::from_create_request(&request)
        .unwrap()
        .unwrap();
    (
        crate::recovery_journal::request_fingerprint(&[&request_json]),
        serde_json::to_string(&recipe).unwrap(),
    )
}

#[test]
fn create_admission_persists_only_the_nonsecret_rehost_recipe() {
    let root = secure_root();
    let (digest, recipe) = rehost_source_recipe();

    assert!(matches!(
        reserve_with_rehost_recipe(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &digest,
            Some(&recipe),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
    let recovered = managed_rehost_recipe(root.path(), "workspace-1", "session-1")
        .unwrap()
        .unwrap();
    assert_eq!(recovered.provider_id(), "codex");
    assert_eq!(recovered.permission_mode(), PermissionMode::BypassApprovals);
    assert_eq!(
        recovered.rehost().launch_reference(),
        Some("credential-reference-1")
    );

    let directory = root.path().join(LEDGER_DIRECTORY);
    let ledger = fs::read_dir(directory)
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| fs::read(entry.path()).ok())
        .flatten()
        .collect::<Vec<_>>();
    assert!(!String::from_utf8_lossy(&ledger).contains("original-secret"));
}

#[test]
fn legacy_create_record_is_not_backfilled_or_guessed() {
    let root = secure_root();
    let digest = request_digest(1);
    assert!(matches!(
        reserve(root.path(), "workspace-1", "session-1", "create-1", &digest,).unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
    assert!(
        managed_rehost_recipe(root.path(), "workspace-1", "session-1")
            .unwrap()
            .is_none()
    );

    let (_, recipe) = rehost_source_recipe();
    assert!(matches!(
        reserve_with_rehost_recipe(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &digest,
            Some(&recipe),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
    assert!(
        managed_rehost_recipe(root.path(), "workspace-1", "session-1")
            .unwrap()
            .is_none(),
        "an exact create retry must not backfill rehost authority"
    );
}

#[test]
fn schema_v2_pending_successor_without_predecessor_is_rejected_without_mutation() {
    let root = secure_root();
    let identity = ManagedCreateReconcileRequest::new(
        "create-impossible-pending",
        "session-impossible-pending",
        "workspace-impossible-pending",
    )
    .unwrap();
    let directory = root.path().join(LEDGER_DIRECTORY);
    let record_key = logical_key(identity.workspace_id(), identity.session_id());
    let index = shard_index(&record_key).unwrap();
    let shard_path = directory.join(format!("shard_{index:02x}.json"));
    write_retained_v2_generation(
        root.path(),
        &identity,
        &request_digest(1),
        ManagedCreateLedgerRecordState::SuccessorLineagePending,
    );
    let impossible = ledger_record(root.path(), &identity);

    let reconcile_error = match reconcile_identity(root.path(), &identity) {
        Err(error) => error,
        Ok(_) => panic!("public reconcile must reject predecessor-free pending state"),
    };
    assert!(reconcile_error.contains("pending successor has no predecessor"));
    assert_eq!(ledger_record(root.path(), &identity), impossible);

    let admission_error = match reserve(
        root.path(),
        identity.workspace_id(),
        identity.session_id(),
        identity.idempotency_key(),
        &request_digest(1),
    ) {
        Err(error) => error,
        Ok(_) => panic!("public admission must reject predecessor-free pending state"),
    };
    assert!(admission_error.contains("pending successor has no predecessor"));
    assert_eq!(ledger_record(root.path(), &identity), impossible);
    assert_eq!(
        read_shard_or_default(&shard_path).unwrap().schema_version,
        LEDGER_SHARD_SCHEMA_VERSION_V2,
        "an invalid retained record must be rejected before its shard is rewritten",
    );
    assert!(!directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE).exists());
}

#[test]
fn only_same_idempotency_canonical_digest_conflict_has_the_reconcile_code() {
    let root = secure_root();
    let identity = ProviderConversationIdentitySeed::new("codex", "conversation-1").unwrap();
    let (_, recipe) = rehost_source_recipe();
    assert!(matches!(
        reserve_with_rehost_recipe_and_conversation(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &request_digest(1),
            Some(&recipe),
            Some(&identity),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));

    let digest_conflict = admission_error(reserve_with_rehost_recipe_and_conversation(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(2),
        Some(&recipe),
        Some(&identity),
    ));
    assert!(matches!(
        digest_conflict,
        ManagedCreateAdmissionError::CanonicalRequestDigestConflict
    ));
    assert_eq!(
        digest_conflict.code(),
        Some(hmux_runtime_contract::MANAGED_CREATE_REQUEST_DIGEST_CONFLICT_CODE)
    );

    let changed_conversation = admission_error(reserve_with_rehost_recipe_and_conversation(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(2),
        Some(&recipe),
        Some(&ProviderConversationIdentitySeed::new("codex", "conversation-2").unwrap()),
    ));
    assert_eq!(changed_conversation.code(), None);
    assert!(matches!(
        &changed_conversation,
        ManagedCreateAdmissionError::CanonicalConversationIdentityConflict
    ));
    assert!(changed_conversation.canonical_source_changed());
    assert!(
        changed_conversation
            .to_string()
            .contains("conversation identity changed")
    );

    let changed_recipe = recipe.replace("credential-reference-1", "credential-reference-2");
    let recipe_conflict = admission_error(reserve_with_rehost_recipe_and_conversation(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
        Some(&changed_recipe),
        Some(&identity),
    ));
    assert_eq!(recipe_conflict.code(), None);
    assert!(matches!(
        &recipe_conflict,
        ManagedCreateAdmissionError::CanonicalRehostRecipeConflict
    ));
    assert!(recipe_conflict.canonical_source_changed());
    assert!(
        recipe_conflict
            .to_string()
            .contains("rehost recipe changed")
    );

    let key_conflict = admission_error(reserve_with_rehost_recipe_and_conversation(
        root.path(),
        "workspace-1",
        "session-1",
        "create-2",
        &request_digest(2),
        Some(&recipe),
        Some(&identity),
    ));
    assert_eq!(key_conflict.code(), None);
}

#[test]
fn unrelated_reservations_in_one_shard_do_not_hold_the_publish_lock() {
    let root = secure_root();
    let mut first_by_shard = BTreeMap::<usize, String>::new();
    let (first_session, second_session) = (0..=LEDGER_SHARDS)
        .find_map(|index| {
            let session = format!("colliding-session-{index}");
            let shard = shard_index(&logical_key("workspace-1", &session)).unwrap();
            first_by_shard
                .insert(shard, session.clone())
                .map(|first| (first, session))
        })
        .expect("pigeonhole principle must find one fixed-shard collision");
    let ManagedCreateLedgerState::Prepared(first) = reserve(
        root.path(),
        "workspace-1",
        &first_session,
        "create-1",
        &request_digest(1),
    )
    .unwrap() else {
        panic!("first reservation must be prepared")
    };
    let ManagedCreateLedgerState::Prepared(second) = reserve(
        root.path(),
        "workspace-1",
        &second_session,
        "create-2",
        &request_digest(2),
    )
    .unwrap() else {
        panic!("same-shard reservation must not be blocked by unrelated provider startup")
    };
    drop((first, second));
}

#[test]
fn empty_legacy_directory_does_not_disable_the_fixed_shard_ledger() {
    let root = secure_root();
    fs::create_dir(root.path().join(LEGACY_LEDGER_DIRECTORY)).unwrap();

    assert!(matches!(
        reserve(
            root.path(),
            "workspace-1",
            "session-1",
            "create-1",
            &request_digest(1),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
}

#[test]
fn populated_legacy_directory_requires_explicit_reconciliation() {
    let root = secure_root();
    let legacy = root.path().join(LEGACY_LEDGER_DIRECTORY);
    fs::create_dir(&legacy).unwrap();
    fs::write(legacy.join("record"), b"legacy-state").unwrap();

    let error = reserve(
        root.path(),
        "workspace-1",
        "session-1",
        "create-1",
        &request_digest(1),
    )
    .err()
    .expect("legacy state must never be ignored");
    assert!(error.contains("upgrade_required"), "{error}");
}
