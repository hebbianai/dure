use super::*;

fn conversation() -> ProviderConversationIdentitySeed {
    ProviderConversationIdentitySeed::new("test-provider", "conversation-handoff").unwrap()
}

fn create(workspace: &str, key: &str, session: &str, command: &str) -> ManagedCreateRequest {
    ManagedCreateRequest::new(
        key,
        session,
        workspace,
        "test-provider",
        PermissionMode::Default,
        "/tmp",
        vec![command.into(), "60".into()],
        24,
        80,
    )
    .unwrap()
    .with_conversation_identity(conversation())
    .unwrap()
}

fn identity(request: &ManagedCreateRequest) -> ManagedCreateReconcileRequest {
    ManagedCreateReconcileRequest::new(
        request.idempotency_key(),
        request.session_id(),
        request.workspace_id(),
    )
    .unwrap()
}

fn session(request: &ManagedCreateRequest) -> ConversationWriterSession {
    ConversationWriterSession::new(request.workspace_id(), request.session_id()).unwrap()
}

fn root() -> (tempfile::TempDir, PathBuf) {
    let directory = secure_root();
    let root = directory.path().canonicalize().unwrap();
    (directory, root)
}

fn admit(root: &Path, request: &ManagedCreateRequest) -> Result<(), ManagedCreateAdmissionError> {
    reserve_request(root, request, ManagedCreateLineageAdmission::Root).map(|_| ())
}

/// The source owns the conversation's writer claim, as a running session does.
fn owned_source(root: &Path) -> (ManagedCreateRequest, ManagedCreateLedgerReservation) {
    let source = create(
        "workspace-source",
        "create-source",
        "session-source",
        "sleep",
    );
    let ManagedCreateLedgerState::Prepared(owner) =
        reserve_request(root, &source, ManagedCreateLineageAdmission::Root).unwrap()
    else {
        panic!("the source must own the writer claim");
    };
    (source, owner)
}

/// End the source the way a stop does: its writer claim is released.
fn release_source(mut owner: ManagedCreateLedgerReservation) {
    owner.checkpoint_pre_spawn_absence().unwrap();
    owner.abandon_before_completion().unwrap();
}

fn claim_json(root: &Path) -> serde_json::Value {
    let key = conversation_writer_key(&conversation());
    let index = shard_index(&key).unwrap();
    let path = root
        .join(LEDGER_DIRECTORY)
        .join(format!("conversation_writer_{index:02x}.json"));
    let shard: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    shard["claims"][key].clone()
}

fn is_handoff_refusal(error: &ManagedCreateAdmissionError, holder: &str, stopped: bool) -> bool {
    let wording = if stopped {
        format!(
            "held for the runtime switch of {holder}, whose old session workspace-source/session-source has stopped; it starts workspace-target/session-target next"
        )
    } else {
        format!(
            "held for the runtime switch of {holder}, which waits for its old session workspace-source/session-source to stop before it starts workspace-target/session-target"
        )
    };
    matches!(error, ManagedCreateAdmissionError::ConversationWriterHandoffPending(refusal)
        if refusal.holder == holder && refusal.source_stopped == stopped)
        && error.code() == Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
        && error.to_string().contains(&wording)
}

#[test]
fn a_pending_handoff_admits_only_its_exact_target_and_only_once_the_source_released_it() {
    let (_directory, root) = root();
    let (source, owner) = owned_source(&root);
    // The target is in another workspace, as a project move's is.
    let target = create(
        "workspace-target",
        "create-target",
        "session-target",
        "sleep",
    );
    let other = create("workspace-other", "create-other", "session-other", "sleep");

    assert_eq!(
        prepare_conversation_writer_handoff(
            &root,
            &session(&source),
            &target,
            "agent-switching",
            "backend-a"
        )
        .unwrap(),
        ConversationWriterHandoffPreparation::Prepared
    );
    assert_eq!(claim_json(&root)["schemaVersion"], 3);
    // While the source runs, the target waits for it and anyone else is told
    // who holds the conversation.
    assert!(matches!(
        admit(&root, &target),
        Err(ManagedCreateAdmissionError::ConversationWriterConflict { owner_session_id, .. })
            if owner_session_id == "session-source"
    ));
    assert!(is_handoff_refusal(
        &admit(&root, &other).unwrap_err(),
        "agent-switching",
        false
    ));

    release_source(owner);
    // Released, the claim still passes only to the exact target.
    assert!(is_handoff_refusal(
        &admit(&root, &other).unwrap_err(),
        "agent-switching",
        true
    ));
    let changed = create(
        "workspace-target",
        "create-target",
        "session-target",
        "other-command",
    );
    assert!(is_handoff_refusal(
        &admit(&root, &changed).unwrap_err(),
        "agent-switching",
        true
    ));
    admit(&root, &target).unwrap();

    let claim = claim_json(&root);
    assert_eq!(claim["schemaVersion"], 1);
    assert_eq!(claim["owner"]["sessionId"], "session-target");
    assert!(claim.get("handoff").is_none());
    assert!(
        pending_conversation_writer_handoffs(&root)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        admit(&root, &other),
        Err(ManagedCreateAdmissionError::ConversationWriterConflict { owner_session_id, .. })
            if owner_session_id == "session-target"
    ));
    assert_eq!(
        prepare_conversation_writer_handoff(
            &root,
            &session(&source),
            &target,
            "agent-switching",
            "backend-a"
        )
        .unwrap(),
        ConversationWriterHandoffPreparation::Taken
    );
}

#[test]
fn a_handoff_is_prepared_once_per_switch_and_only_by_the_exact_owner() {
    let (_directory, root) = root();
    let target = create(
        "workspace-target",
        "create-target",
        "session-target",
        "sleep",
    );
    let source = create(
        "workspace-source",
        "create-source",
        "session-source",
        "sleep",
    );
    assert_eq!(
        prepare_conversation_writer_handoff(
            &root,
            &session(&source),
            &target,
            "agent-switching",
            "backend-a"
        )
        .unwrap(),
        ConversationWriterHandoffPreparation::Unclaimed
    );

    let (source, _owner) = owned_source(&root);
    for _ in 0..2 {
        assert_eq!(
            prepare_conversation_writer_handoff(
                &root,
                &session(&source),
                &target,
                "agent-switching",
                "backend-a"
            )
            .unwrap(),
            ConversationWriterHandoffPreparation::Prepared
        );
    }
    // The same switch may re-prepare a changed request: the claim then names
    // the new digest, and the old request is no longer the target.
    let changed = create(
        "workspace-target",
        "create-target",
        "session-target",
        "other-command",
    );
    prepare_conversation_writer_handoff(
        &root,
        &session(&source),
        &changed,
        "agent-switching",
        "backend-a",
    )
    .unwrap();
    assert_eq!(
        claim_json(&root)["handoff"]["target"]["requestDigest"],
        super::super::request_admission::create_request_digest(&changed).unwrap()
    );
    assert_eq!(
        pending_conversation_writer_handoffs(&root).unwrap(),
        vec![PendingConversationWriterHandoff {
            conversation: conversation(),
            source: identity(&source),
            target: identity(&changed),
            holder: "agent-switching".into(),
            preparer: "backend-a".into(),
        }]
    );

    let second = create(
        "workspace-second",
        "create-second",
        "session-second",
        "sleep",
    );
    // The same Agent may replace the handoff it left to another target; the
    // source still owns the claim, so that target never started.
    let retried = create(
        "workspace-target",
        "create-retried",
        "session-retried",
        "sleep",
    );
    assert_eq!(
        prepare_conversation_writer_handoff(
            &root,
            &session(&source),
            &retried,
            "agent-switching",
            "backend-a"
        )
        .unwrap(),
        ConversationWriterHandoffPreparation::Prepared
    );
    assert_eq!(
        claim_json(&root)["handoff"]["target"]["sessionId"],
        "session-retried"
    );
    // Another backend's switch of the same Agent ID can't replace it.
    assert!(matches!(
        prepare_conversation_writer_handoff(
            &root,
            &session(&source),
            &target,
            "agent-switching",
            "backend-b"
        ),
        Err(ManagedCreateAdmissionError::ConversationWriterHandoffPending(_))
    ));
    assert_eq!(claim_json(&root)["handoff"]["preparer"], "backend-a");
    assert!(matches!(
        prepare_conversation_writer_handoff(&root, &session(&source), &second, "agent-second", "backend-a"),
        Err(ManagedCreateAdmissionError::ConversationWriterHandoffPending(refusal))
            if refusal.holder == "agent-switching"
    ));
    let not_owner = create(
        "workspace-source",
        "create-elsewhere",
        "session-elsewhere",
        "sleep",
    );
    assert!(matches!(
        prepare_conversation_writer_handoff(&root, &session(&not_owner), &second, "agent-second", "backend-a"),
        Err(ManagedCreateAdmissionError::ConversationWriterConflict { owner_session_id, .. })
            if owner_session_id == "session-source"
    ));
    assert!(
        prepare_conversation_writer_handoff(
            &root,
            &session(&source),
            &target,
            "agent\nswitching",
            "backend-a"
        )
        .is_err()
    );
}

#[test]
fn the_owner_admitting_itself_again_keeps_its_handoff() {
    let (_directory, root) = root();
    let (source, _owner) = owned_source(&root);
    let target = create(
        "workspace-target",
        "create-target",
        "session-target",
        "sleep",
    );
    prepare_conversation_writer_handoff(
        &root,
        &session(&source),
        &target,
        "agent-switching",
        "backend-a",
    )
    .unwrap();

    admit(&root, &source).unwrap();

    assert_eq!(
        claim_json(&root)["handoff"]["holder"],
        "agent-switching",
        "backend-a"
    );
    assert_eq!(
        pending_conversation_writer_handoffs(&root).unwrap().len(),
        1
    );
}

#[test]
fn only_the_switch_or_its_exact_source_ends_a_handoff_and_the_claim_returns_to_v1() {
    let (_directory, root) = root();
    let (source, owner) = owned_source(&root);
    let target = create(
        "workspace-target",
        "create-target",
        "session-target",
        "sleep",
    );
    let other = create("workspace-other", "create-other", "session-other", "sleep");
    prepare_conversation_writer_handoff(
        &root,
        &session(&source),
        &target,
        "agent-switching",
        "backend-a",
    )
    .unwrap();

    for wrong in [
        ConversationWriterHandoffRelease::Target(&identity(&other)),
        ConversationWriterHandoffRelease::Source(&session(&other)),
        ConversationWriterHandoffRelease::Source(&session(&target)),
    ] {
        assert!(!release_conversation_writer_handoff(&root, &conversation(), wrong).unwrap());
    }
    assert!(
        release_conversation_writer_handoff(
            &root,
            &conversation(),
            ConversationWriterHandoffRelease::Target(&identity(&target))
        )
        .unwrap()
    );
    let claim = claim_json(&root);
    assert_eq!(claim["schemaVersion"], 1);
    assert!(claim.get("handoff").is_none());
    assert!(
        !release_conversation_writer_handoff(
            &root,
            &conversation(),
            ConversationWriterHandoffRelease::Target(&identity(&target))
        )
        .unwrap()
    );

    prepare_conversation_writer_handoff(
        &root,
        &session(&source),
        &target,
        "agent-switching",
        "backend-a",
    )
    .unwrap();
    release_source(owner);
    assert!(
        release_conversation_writer_handoff(
            &root,
            &conversation(),
            ConversationWriterHandoffRelease::Source(&session(&source))
        )
        .unwrap()
    );
    // With no handoff, a released claim is free again.
    admit(&root, &other).unwrap();
}

#[test]
fn the_exact_source_cannot_end_a_handoff_its_target_already_took() {
    let (_directory, root) = root();
    let (source, owner) = owned_source(&root);
    let target = create(
        "workspace-target",
        "create-target",
        "session-target",
        "sleep",
    );
    prepare_conversation_writer_handoff(
        &root,
        &session(&source),
        &target,
        "agent-switching",
        "backend-a",
    )
    .unwrap();
    release_source(owner);
    let ManagedCreateLedgerState::Prepared(mut launched) =
        reserve_request(&root, &target, ManagedCreateLineageAdmission::Root).unwrap()
    else {
        panic!("the target must take the claim");
    };
    launched.checkpoint_pre_spawn_absence().unwrap();
    // The target took the claim, so the source's handoff is gone with it.
    assert!(
        !release_conversation_writer_handoff(
            &root,
            &conversation(),
            ConversationWriterHandoffRelease::Source(&session(&source))
        )
        .unwrap()
    );
    assert_eq!(claim_json(&root)["owner"]["sessionId"], "session-target");
}

#[test]
fn a_writer_record_from_a_newer_runtime_asks_for_an_update() {
    let (_directory, root) = root();
    let (source, _owner) = owned_source(&root);
    let key = conversation_writer_key(&conversation());
    let index = shard_index(&key).unwrap();
    let path = root
        .join(LEDGER_DIRECTORY)
        .join(format!("conversation_writer_{index:02x}.json"));
    let mut shard: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    shard["claims"][&key]["schemaVersion"] =
        (OBSERVED_CONVERSATION_WRITER_SCHEMA_VERSION + 1).into();
    fs::write(&path, serde_json::to_vec(&shard).unwrap()).unwrap();

    let error = admit(&root, &source).unwrap_err().to_string();

    assert!(
        error.starts_with("hmux_managed_conversation_writer_newer: "),
        "{error}"
    );
    assert!(error.contains("update Dure here"), "{error}");
}

#[test]
fn the_exact_source_cannot_end_a_handoff_whose_target_may_already_run() {
    let (_directory, root) = root();
    let (source, _owner) = owned_source(&root);
    let target = create(
        "workspace-target",
        "create-target",
        "session-target",
        "sleep",
    );
    prepare_conversation_writer_handoff(
        &root,
        &session(&source),
        &target,
        "agent-switching",
        "backend-a",
    )
    .unwrap();
    // A record of the target that reached a spawn without taking the claim.
    let ManagedCreateLedgerState::Prepared(mut spawned) = reserve(
        &root,
        target.workspace_id(),
        target.session_id(),
        target.idempotency_key(),
        &request_digest(3),
    )
    .unwrap() else {
        panic!("the target record must be prepared");
    };
    spawned.checkpoint_pre_spawn_absence().unwrap();
    spawned.mark_spawn_reserved(process(101)).unwrap();

    let refused = release_conversation_writer_handoff(
        &root,
        &conversation(),
        ConversationWriterHandoffRelease::Source(&session(&source)),
    )
    .unwrap_err();

    assert!(
        refused.starts_with("hmux_managed_conversation_writer_handoff_target_exists"),
        "{refused}"
    );
    assert_eq!(
        pending_conversation_writer_handoffs(&root).unwrap().len(),
        1
    );
}
