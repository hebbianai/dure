//! A session whose create named no conversation claims the first one its Host
//! observes, so it can be ordered against a newer session of it (#2958).

use super::*;

fn conversation(id: &str) -> ProviderConversationIdentitySeed {
    ProviderConversationIdentitySeed::new("fixture", id).unwrap()
}

fn identity(n: u8) -> ManagedCreateReconcileRequest {
    ManagedCreateReconcileRequest::new(
        format!("create-{n}"),
        format!("session-{n}"),
        format!("workspace-{n}"),
    )
    .unwrap()
}

/// A prepared create of session `n` that names `conversation`, or none.
fn prepare(
    root: &Path,
    n: u8,
    conversation: Option<&ProviderConversationIdentitySeed>,
) -> Result<ManagedCreateLedgerReservation, ManagedCreateAdmissionError> {
    let identity = identity(n);
    match reserve_with_rehost_recipe_and_conversation(
        root,
        identity.workspace_id(),
        identity.session_id(),
        identity.idempotency_key(),
        &request_digest(n),
        None,
        conversation,
    )? {
        ManagedCreateLedgerState::Prepared(reservation) => Ok(reservation),
        _ => panic!("session {n} must be prepared"),
    }
}

fn observe_first(
    root: &Path,
    n: u8,
    observed: &ProviderConversationIdentitySeed,
) -> ConversationContinuationClaim {
    let identity = identity(n);
    claim_first_observed_conversation(
        root,
        identity.workspace_id(),
        identity.session_id(),
        observed,
    )
    .unwrap()
}

fn continue_into(
    root: &Path,
    n: u8,
    continued: &ProviderConversationIdentitySeed,
) -> ConversationContinuationClaim {
    let identity = identity(n);
    claim_continued_conversation(
        root,
        identity.workspace_id(),
        identity.session_id(),
        continued,
    )
    .unwrap()
}

fn claim(
    root: &Path,
    conversation: &ProviderConversationIdentitySeed,
) -> ManagedConversationWriterClaim {
    let directory = existing_ledger_directory(root).unwrap().unwrap();
    begin_conversation_writer_admission(&directory, conversation)
        .unwrap()
        .claim()
        .cloned()
        .expect("the conversation has a writer claim")
}

fn holder(root: &Path, conversation: &ProviderConversationIdentitySeed) -> Option<String> {
    conversation_writer_holder(root, conversation, &[])
        .unwrap()
        .map(|holder| holder.session_id().to_string())
}

fn writer_after(
    root: &Path,
    conversation: &ProviderConversationIdentitySeed,
    n: u8,
) -> Option<String> {
    let source = identity(n);
    conversation_writer_after(
        root,
        conversation,
        source.workspace_id(),
        source.session_id(),
    )
    .unwrap()
    .map(|writer| writer.session_id().to_string())
}

fn conflict_owner(error: ManagedCreateAdmissionError) -> String {
    match error {
        ManagedCreateAdmissionError::ConversationWriterConflict {
            owner_session_id, ..
        } => owner_session_id,
        other => panic!("expected the named writer conflict, got {other}"),
    }
}

/// An older runtime rewrites session `n`'s create shard without the field it
/// doesn't know.
fn drop_observation(root: &Path, n: u8) {
    let identity = identity(n);
    let directory = existing_ledger_directory(root).unwrap().unwrap();
    let record_key = logical_key(identity.workspace_id(), identity.session_id());
    let (_lock_path, shard_path) = shard_paths(&directory, &record_key).unwrap();
    let mut shard = read_shard_or_default(&shard_path).unwrap();
    shard
        .records
        .get_mut(&record_key)
        .unwrap()
        .observed_conversation_identity = None;
    write_shard(&directory, &shard_path, &shard).unwrap();
}

fn abandon(mut reservation: ManagedCreateLedgerReservation) {
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.abandon_before_completion().unwrap();
}

#[test]
fn a_fresh_create_claims_the_first_conversation_its_host_observes() {
    let root = secure_root();
    let observed = conversation("observed");
    let _fresh = prepare(root.path(), 1, None).unwrap();

    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );

    let record = ledger_record(root.path(), &identity(1));
    assert_eq!(record.conversation_identity, None);
    assert_eq!(
        record.observed_conversation_identity,
        Some(observed.clone())
    );
    let claim = claim(root.path(), &observed);
    assert!(claim.observed);
    assert_eq!(
        claim.schema_version,
        OBSERVED_CONVERSATION_WRITER_SCHEMA_VERSION
    );
    assert_eq!(claim.continued_from, None);
    assert_eq!(holder(root.path(), &observed).as_deref(), Some("session-1"));
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Held
    );
    // While it runs, no other create starts a second writer of it.
    let refused = prepare(root.path(), 2, Some(&observed)).err().unwrap();
    assert_eq!(conflict_owner(refused), "session-1");
}

#[test]
fn a_conversation_another_live_session_writes_is_not_observed_into_a_fresh_one() {
    let root = secure_root();
    let observed = conversation("held");
    let _writer = prepare(root.path(), 1, Some(&observed)).unwrap();
    let _fresh = prepare(root.path(), 2, None).unwrap();

    assert_eq!(
        observe_first(root.path(), 2, &observed),
        ConversationContinuationClaim::HeldByAnother {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
        }
    );
    assert_eq!(
        ledger_record(root.path(), &identity(2)).observed_conversation_identity,
        None
    );
    assert_eq!(holder(root.path(), &observed).as_deref(), Some("session-1"));
}

#[test]
fn a_create_that_named_its_conversation_claims_no_other_first_observation() {
    let root = secure_root();
    let created = conversation("created");
    let other = conversation("other");
    let _named = prepare(root.path(), 1, Some(&created)).unwrap();

    assert_eq!(
        observe_first(root.path(), 1, &created),
        ConversationContinuationClaim::Held
    );
    assert_eq!(
        observe_first(root.path(), 1, &other),
        ConversationContinuationClaim::CreateNamedAnother
    );
    assert_eq!(holder(root.path(), &other), None);
    assert_eq!(
        ledger_record(root.path(), &identity(1)).observed_conversation_identity,
        None
    );
}

#[test]
fn an_observed_session_continues_from_the_conversation_it_observed_first() {
    let root = secure_root();
    let first = conversation("first");
    let cleared = conversation("cleared");
    let resumed = conversation("resumed");
    let _fresh = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &first),
        ConversationContinuationClaim::Claimed
    );

    // `/clear` reports the conversation it continued from.
    assert_eq!(
        continue_into(root.path(), 1, &cleared),
        ConversationContinuationClaim::Claimed
    );
    let continued = claim(root.path(), &cleared);
    assert!(continued.observed);
    assert_eq!(continued.continued_from, Some(first.clone()));
    // A later provider run names another conversation first.
    assert_eq!(
        observe_first(root.path(), 1, &resumed),
        ConversationContinuationClaim::Claimed
    );
    assert_eq!(
        claim(root.path(), &resumed).continued_from,
        Some(first.clone())
    );
    assert_eq!(
        ledger_record(root.path(), &identity(1)).observed_conversation_identity,
        Some(first),
        "the record keeps the first observation"
    );
    for conversation in [&cleared, &resumed] {
        assert_eq!(
            holder(root.path(), conversation).as_deref(),
            Some("session-1")
        );
    }

    // A continuation the record has no conversation for claims nothing.
    let _unobserved = prepare(root.path(), 2, None).unwrap();
    assert_eq!(
        continue_into(root.path(), 2, &conversation("unknown-predecessor")),
        ConversationContinuationClaim::NotManaged
    );
    assert_eq!(
        ledger_record(root.path(), &identity(2)).observed_conversation_identity,
        None
    );
}

#[test]
fn a_fresh_source_that_observed_its_conversation_is_ordered_against_a_newer_writer() {
    let root = secure_root();
    let went_on = conversation("went-on");
    let older = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &went_on),
        ConversationContinuationClaim::Claimed
    );
    assert_eq!(writer_after(root.path(), &went_on, 1), None);
    abandon(older);

    // The conversation went on in a newer session once the older one ended.
    let _newer = prepare(root.path(), 2, Some(&went_on)).unwrap();

    assert_eq!(
        writer_after(root.path(), &went_on, 1).as_deref(),
        Some("session-2"),
        "a fresh source that observed the conversation is ordered by the claim"
    );
    assert_eq!(writer_after(root.path(), &went_on, 2), None);
}

#[test]
fn an_observed_claim_outlives_an_older_runtime_rewriting_its_record() {
    let root = secure_root();
    let observed = conversation("rewritten");
    let fresh = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );

    drop_observation(root.path(), 1);

    // Its owner is unchanged: it still holds the conversation while it runs.
    assert_eq!(holder(root.path(), &observed).as_deref(), Some("session-1"));
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Held
    );
    let refused = prepare(root.path(), 2, Some(&observed)).err().unwrap();
    assert_eq!(conflict_owner(refused), "session-1");
    abandon(fresh);
    let _newer = prepare(root.path(), 2, Some(&observed)).unwrap();
    // Without its observation the source is not ordered, as before.
    assert_eq!(writer_after(root.path(), &observed, 1), None);
}

#[test]
fn a_create_advances_after_its_host_recorded_the_observed_conversation() {
    let root = secure_root();
    let observed = conversation("raced");
    let mut fresh = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );

    // The create read its record before the observation was recorded.
    fresh.checkpoint_pre_spawn_absence().unwrap();
    assert_eq!(
        ledger_record(root.path(), &identity(1)).observed_conversation_identity,
        Some(observed.clone())
    );

    // An older runtime drops the field while the create still advances: the
    // create keeps it.
    drop_observation(root.path(), 1);
    fresh.abandon_before_completion().unwrap();
    assert_eq!(
        ledger_record(root.path(), &identity(1)).observed_conversation_identity,
        Some(observed)
    );
}

#[test]
fn a_replay_of_an_observed_create_names_only_its_observed_conversation() {
    let root = secure_root();
    let observed = conversation("observed-replay");
    let _fresh = prepare(root.path(), 1, None).unwrap();
    observe_first(root.path(), 1, &observed);

    prepare(root.path(), 1, Some(&observed)).unwrap();
    assert_eq!(
        ledger_record(root.path(), &identity(1)).conversation_identity,
        None
    );
    assert!(matches!(
        prepare(root.path(), 1, Some(&conversation("another"))).err(),
        Some(ManagedCreateAdmissionError::CanonicalConversationIdentityConflict)
    ));
}

#[test]
fn an_observed_claim_needs_its_version_and_a_newer_claim_is_refused() {
    let root = secure_root();
    let observed = conversation("versioned");
    let _fresh = prepare(root.path(), 1, None).unwrap();
    observe_first(root.path(), 1, &observed);
    let directory = existing_ledger_directory(root.path()).unwrap().unwrap();
    let key = conversation_writer_key(&observed);
    let shard_path = directory.join(format!(
        "conversation_writer_{:02x}.json",
        shard_index(&key).unwrap()
    ));
    let rewrite = |schema_version: u16| {
        let mut shard = read_conversation_writer_shard_or_default(&shard_path).unwrap();
        shard.claims.get_mut(&key).unwrap().schema_version = schema_version;
        write_conversation_writer_shard(&directory, &shard_path, &shard).unwrap();
    };

    rewrite(CONVERSATION_WRITER_SCHEMA_VERSION);
    let invalid = conversation_writer_holder(root.path(), &observed, &[]).unwrap_err();
    assert!(invalid.contains("claim identity changed"), "{invalid}");

    rewrite(OBSERVED_CONVERSATION_WRITER_SCHEMA_VERSION + 1);
    let newer = conversation_writer_holder(root.path(), &observed, &[]).unwrap_err();
    assert_eq!(newer, MANAGED_CONVERSATION_WRITER_NEWER);
}
