//! A session whose create named no conversation claims the first one its Host
//! observes, so it can be ordered against a newer session of it (#2958).

use super::*;
use crate::state_wait::STATE_WAIT;
use std::time::Instant;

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

/// The files of `conversation`'s writer shard, which may not exist yet.
fn shard_files(
    root: &Path,
    conversation: &ProviderConversationIdentitySeed,
) -> ConversationWriterPaths {
    let directory = root.join(LEDGER_DIRECTORY);
    let index = shard_index(&conversation_writer_key(conversation)).unwrap();
    ConversationWriterPaths::new(&directory, index)
}

/// The claims one file of a writer shard holds.
fn claims_in(path: &Path) -> BTreeMap<String, ManagedConversationWriterClaim> {
    read_conversation_writer_shard_or_default(path)
        .unwrap()
        .claims
}

/// A conversation of the same provider whose claim shares `conversation`'s
/// writer shard.
fn neighbour_of(
    conversation: &ProviderConversationIdentitySeed,
    name: &str,
) -> ProviderConversationIdentitySeed {
    let index = shard_index(&conversation_writer_key(conversation)).unwrap();
    (0_u32..)
        .map(|n| {
            ProviderConversationIdentitySeed::new(conversation.provider_id(), format!("{name}-{n}"))
                .unwrap()
        })
        .find(|candidate| shard_index(&conversation_writer_key(candidate)).unwrap() == index)
        .unwrap()
}

/// A create in its own workspace that names `conversation`, as a runtime
/// switch's target does.
fn target_request(
    name: &str,
    conversation: &ProviderConversationIdentitySeed,
) -> ManagedCreateRequest {
    ManagedCreateRequest::new(
        format!("create-{name}"),
        format!("session-{name}"),
        format!("workspace-{name}"),
        conversation.provider_id(),
        PermissionMode::Default,
        "/tmp",
        vec!["sleep".into(), "60".into()],
        24,
        80,
    )
    .unwrap()
    .with_conversation_identity(conversation.clone())
    .unwrap()
}

/// Whether another thread takes the lock at `path`, which it does unless
/// someone keeps it. It lets the lock go at once.
fn lock_is_free(path: &Path) -> bool {
    let path = path.to_path_buf();
    let (taken_tx, taken_rx) = mpsc::channel();
    thread::spawn(move || {
        let _lock = acquire_shard_lock(&path).unwrap();
        let _ = taken_tx.send(());
    });
    taken_rx.recv_timeout(STATE_WAIT).is_ok()
}

/// An older runtime rewrites session `n`'s create shard without the field it
/// doesn't know.
fn drop_observation(root: &Path, n: u8) {
    let identity = identity(n);
    let directory = existing_ledger_directory(root).unwrap().unwrap();
    let record_key = logical_key(identity.workspace_id(), identity.session_id());
    let (_lock_path, shard_path) = shard_paths(&directory, &record_key).unwrap();
    let mut shard = read_shard_or_default(&shard_path).unwrap();
    let record = shard.records.get_mut(&record_key).unwrap();
    record.observed_conversation_identity = None;
    record.observed_conversation_order = None;
    record.prior_observed_conversations.clear();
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
    assert_eq!(claim.schema_version, CONVERSATION_WRITER_SCHEMA_VERSION);
    assert_eq!(claim.continued_from, None);
    // Only the observed file holds it: the file every runtime reads names no
    // writer that a record without a conversation would contradict.
    let files = shard_files(root.path(), &observed);
    let key = conversation_writer_key(&observed);
    assert!(!claims_in(&files.ordinary).contains_key(&key));
    assert!(claims_in(&files.observed).contains_key(&key));
    let raw = fs::read_to_string(&files.observed).unwrap();
    assert!(!raw.contains("\"observed\":"), "{raw}");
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
        ConversationContinuationClaim::ClaimsAnother
    );
    assert_eq!(holder(root.path(), &other), None);
    assert_eq!(
        ledger_record(root.path(), &identity(1)).observed_conversation_identity,
        None
    );
}

#[test]
fn an_observed_session_replaces_its_claim_when_it_switches_conversations() {
    let root = secure_root();
    let first = conversation("first");
    let cleared = conversation("cleared");
    let same_shard = neighbour_of(&cleared, "same-shard");
    let held_by_other = conversation("held-by-other");
    let _fresh = prepare(root.path(), 1, None).unwrap();
    let _other = prepare(root.path(), 2, Some(&held_by_other)).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &first),
        ConversationContinuationClaim::Claimed
    );

    // `/clear` or `/resume` replaces the session's observed claim, dropping
    // the superseded one so the observed file stays bounded to at most one
    // entry per running session.
    assert_eq!(
        continue_into(root.path(), 1, &cleared),
        ConversationContinuationClaim::Claimed
    );
    assert_eq!(holder(root.path(), &first), None);
    assert!(claims_in(&shard_files(root.path(), &first).observed).is_empty());
    assert_eq!(holder(root.path(), &cleared).as_deref(), Some("session-1"));
    assert_eq!(
        claims_in(&shard_files(root.path(), &cleared).observed).len(),
        1
    );
    assert_eq!(
        ledger_record(root.path(), &identity(1)).observed_conversation_identity,
        Some(cleared.clone())
    );

    // Switching to another conversation in the same writer shard still leaves
    // only one entry for the running session.
    assert_eq!(
        observe_first(root.path(), 1, &same_shard),
        ConversationContinuationClaim::Claimed
    );
    assert_eq!(holder(root.path(), &cleared), None);
    assert_eq!(
        holder(root.path(), &same_shard).as_deref(),
        Some("session-1")
    );
    let same_shard_claims = claims_in(&shard_files(root.path(), &same_shard).observed);
    assert_eq!(same_shard_claims.len(), 1);
    assert!(same_shard_claims.contains_key(&conversation_writer_key(&same_shard)));

    // Switching to a conversation held by another live session is refused and
    // keeps the current observed claim intact.
    assert_eq!(
        continue_into(root.path(), 1, &held_by_other),
        ConversationContinuationClaim::HeldByAnother {
            workspace_id: "workspace-2".into(),
            session_id: "session-2".into(),
        }
    );
    assert_eq!(
        holder(root.path(), &same_shard).as_deref(),
        Some("session-1")
    );
    assert_eq!(
        ledger_record(root.path(), &identity(1)).observed_conversation_identity,
        Some(same_shard)
    );
}

#[test]
fn a_fresh_session_that_resumes_a_stopped_agents_conversation_after_a_turn_holds_it() {
    for via_continuation in [true, false] {
        let root = secure_root();
        let own = conversation("observer-own");
        let taken = conversation("stopped-agents-conversation");

        // 1. Agent `fresh` (session-1) claims conversation C and stops.
        let fresh = prepare(root.path(), 1, Some(&taken)).unwrap();
        abandon(fresh);

        // 2. Fresh agent `observer` (session-2) runs a turn in its own
        // conversation A.
        let observer = prepare(root.path(), 2, None).unwrap();
        assert_eq!(
            observe_first(root.path(), 2, &own),
            ConversationContinuationClaim::Claimed
        );
        assert_eq!(holder(root.path(), &own).as_deref(), Some("session-2"));

        // 3. `observer` switches to conversation C (`/resume C`).
        let claim_result = if via_continuation {
            continue_into(root.path(), 2, &taken)
        } else {
            observe_first(root.path(), 2, &taken)
        };
        assert_eq!(claim_result, ConversationContinuationClaim::Claimed);

        // 4. `observer` now holds C (and no longer holds A); restarting the
        // older record of C is refused with the named writer conflict.
        assert_eq!(holder(root.path(), &own), None);
        assert!(claims_in(&shard_files(root.path(), &own).observed).is_empty());
        assert_eq!(holder(root.path(), &taken).as_deref(), Some("session-2"));
        assert_eq!(
            writer_after(root.path(), &taken, 1).as_deref(),
            Some("session-2")
        );
        let refused = prepare(root.path(), 3, Some(&taken)).err().unwrap();
        assert_eq!(
            refused.code(),
            Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
        );
        assert_eq!(conflict_owner(refused), "session-2");

        // Stopping `observer` drops its observed claim cleanly.
        abandon(observer);
        assert!(claims_in(&shard_files(root.path(), &taken).observed).is_empty());
    }
}

#[test]
fn a_superseded_observed_claim_left_by_a_crash_is_released_and_pruned() {
    let root = secure_root();
    let first = conversation("crash-first");
    let second = conversation("crash-second");
    let _fresh = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &first),
        ConversationContinuationClaim::Claimed
    );
    let first_files = shard_files(root.path(), &first);
    let stale_first = fs::read(&first_files.observed).unwrap();

    assert_eq!(
        continue_into(root.path(), 1, &second),
        ConversationContinuationClaim::Claimed
    );
    assert!(claims_in(&first_files.observed).is_empty());

    // Simulate a crash after the record updated to `second` and before the
    // superseded claim in `first`'s shard was removed.
    fs::write(&first_files.observed, &stale_first).unwrap();
    assert_eq!(holder(root.path(), &first), None);
    let _new_writer = prepare(root.path(), 2, Some(&first)).unwrap();
    assert_eq!(holder(root.path(), &first).as_deref(), Some("session-2"));
    assert!(claims_in(&first_files.observed).is_empty());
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
        Some(observed.clone())
    );
    // So abandoning it still finds and drops its claim.
    assert!(claims_in(&shard_files(root.path(), &observed).observed).is_empty());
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
fn an_observed_claim_never_continues_and_a_newer_one_asks_for_an_update() {
    let root = secure_root();
    let observed = conversation("versioned");
    let _fresh = prepare(root.path(), 1, None).unwrap();
    observe_first(root.path(), 1, &observed);
    let directory = existing_ledger_directory(root.path()).unwrap().unwrap();
    let key = conversation_writer_key(&observed);
    let path = shard_files(root.path(), &observed).observed;
    let rewrite = |change: &dyn Fn(&mut ManagedConversationWriterClaim)| {
        let mut shard = read_conversation_writer_shard_or_default(&path).unwrap();
        change(shard.claims.get_mut(&key).unwrap());
        write_conversation_writer_shard(&directory, &path, &shard).unwrap();
    };

    rewrite(&|claim| {
        claim.continued_from = Some(conversation("before"));
        claim.schema_version = claim.required_schema_version();
    });
    let invalid = conversation_writer_holder(root.path(), &observed, &[]).unwrap_err();
    assert!(
        invalid.contains("an observed claim continues another"),
        "{invalid}"
    );

    rewrite(&|claim| {
        claim.continued_from = None;
        claim.schema_version = HANDOFF_CONVERSATION_WRITER_SCHEMA_VERSION + 1;
    });
    let newer = conversation_writer_holder(root.path(), &observed, &[]).unwrap_err();
    assert_eq!(newer, MANAGED_CONVERSATION_WRITER_NEWER);
}

#[test]
fn a_writer_an_older_runtime_admitted_outranks_an_observed_claim() {
    let root = secure_root();
    let observed = conversation("resumed-by-older");
    let _fresh = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );
    // An older runtime never opens the observed file, so it admits a resume
    // of the conversation; this build stands in for it with the file away.
    let files = shard_files(root.path(), &observed);
    let key = conversation_writer_key(&observed);
    let aside = files.observed.with_extension("aside");
    fs::rename(&files.observed, &aside).unwrap();
    let _older = prepare(root.path(), 2, Some(&observed)).unwrap();
    fs::rename(&aside, &files.observed).unwrap();
    assert!(claims_in(&files.observed).contains_key(&key));

    // This build follows the ordinary claim, and names its writer to others.
    assert_eq!(holder(root.path(), &observed).as_deref(), Some("session-2"));
    let refused = prepare(root.path(), 3, Some(&observed)).err().unwrap();
    assert_eq!(conflict_owner(refused), "session-2");
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::HeldByAnother {
            workspace_id: "workspace-2".into(),
            session_id: "session-2".into(),
        }
    );

    // The next write under the shard's lock drops the outranked claim.
    let _neighbour = prepare(root.path(), 4, Some(&neighbour_of(&observed, "neighbour"))).unwrap();
    assert!(!claims_in(&files.observed).contains_key(&key));
    assert_eq!(
        claims_in(&files.ordinary)[&key].owner.session_id,
        "session-2"
    );
}

#[test]
fn a_move_cut_short_between_the_two_files_reads_as_the_ordinary_claim() {
    let root = secure_root();
    let observed = conversation("switched");
    let source = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );
    // A runtime switch hands the observed conversation to its target.
    let target = target_request("switched", &observed);
    assert_eq!(
        prepare_conversation_writer_handoff(
            root.path(),
            &ConversationWriterSession::new("workspace-1", "session-1").unwrap(),
            &target,
            "agent-switching",
            "backend-a",
        )
        .unwrap(),
        ConversationWriterHandoffPreparation::Prepared
    );
    // The handoff keeps the claim once its source stops.
    abandon(source);
    let files = shard_files(root.path(), &observed);
    let key = conversation_writer_key(&observed);
    assert!(claims_in(&files.observed)[&key].handoff.is_some());
    assert_eq!(
        pending_conversation_writer_handoffs(root.path())
            .unwrap()
            .len(),
        1
    );
    let before_move = fs::read(&files.observed).unwrap();

    // The target takes it: its claim goes into the ordinary file, and then
    // the observed one goes.
    reserve_request(root.path(), &target, ManagedCreateLineageAdmission::Root).unwrap();
    assert_eq!(
        claims_in(&files.ordinary)[&key].owner.session_id,
        "session-switched"
    );
    assert!(!claims_in(&files.observed).contains_key(&key));

    // A crash between the two writes leaves both.
    fs::write(&files.observed, &before_move).unwrap();
    for _ in 0..2 {
        assert_eq!(
            holder(root.path(), &observed).as_deref(),
            Some("session-switched")
        );
        assert!(
            pending_conversation_writer_handoffs(root.path())
                .unwrap()
                .is_empty()
        );
        let refused = prepare(root.path(), 3, Some(&observed)).err().unwrap();
        assert_eq!(conflict_owner(refused), "session-switched");
    }

    // The next write under the shard's lock drops the stale observed claim.
    let _neighbour = prepare(root.path(), 4, Some(&neighbour_of(&observed, "neighbour"))).unwrap();
    assert!(!claims_in(&files.observed).contains_key(&key));
    assert_eq!(
        holder(root.path(), &observed).as_deref(),
        Some("session-switched")
    );
}

#[test]
fn retiring_a_session_drops_its_observed_claim() {
    let root = secure_root();
    let observed = ProviderConversationIdentitySeed::new("codex", "retired").unwrap();
    let stop = complete_generation(root.path());
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );
    let files = shard_files(root.path(), &observed);

    // A checkpoint is not yet a retirement.
    checkpoint_retirement_exact(root.path(), &stop).unwrap();
    assert_eq!(claims_in(&files.observed).len(), 1);
    finalize_retirement_exact(root.path(), &stop).unwrap();
    assert!(claims_in(&files.observed).is_empty());
    // A repeated finalize finds nothing more to drop.
    finalize_retirement_exact(root.path(), &stop).unwrap();
    assert!(claims_in(&files.observed).is_empty());
    assert_eq!(holder(root.path(), &observed), None);
    // The record keeps its observation, which orders it against a newer
    // session of the conversation.
    assert_eq!(
        ledger_record(root.path(), &identity(1)).observed_conversation_identity,
        Some(observed)
    );
}

#[test]
fn the_observed_file_holds_no_more_than_the_sessions_that_still_run() {
    let root = secure_root();
    let first = conversation("bounded");
    let conversations: Vec<_> = std::iter::once(first.clone())
        .chain((0..11).map(|n| neighbour_of(&first, &format!("bounded-{n}"))))
        .collect();
    let path = shard_files(root.path(), &first).observed;
    for (round, observed) in conversations.iter().enumerate() {
        let n = u8::try_from(round + 1).unwrap();
        let fresh = prepare(root.path(), n, None).unwrap();
        assert_eq!(
            observe_first(root.path(), n, observed),
            ConversationContinuationClaim::Claimed
        );
        assert_eq!(
            claims_in(&path).len(),
            1,
            "round {round}: only the running session's claim"
        );
        // An older runtime rewrote every other record without its
        // observation, so abandoning it can't find its claim: the next
        // observed claim in the shard drops it.
        let rewritten = round % 2 == 1;
        if rewritten {
            drop_observation(root.path(), n);
        }
        abandon(fresh);
        assert_eq!(
            claims_in(&path).len(),
            usize::from(rewritten),
            "round {round}"
        );
    }
}

#[test]
fn both_files_share_one_lock_taken_before_any_record_lock() {
    let root = secure_root();
    let observed = ProviderConversationIdentitySeed::new("codex", "lock-order").unwrap();
    let stop = complete_generation(root.path());
    let files = shard_files(root.path(), &observed);
    let key = conversation_writer_key(&observed);
    let directory = existing_ledger_directory(root.path()).unwrap().unwrap();
    let (record_lock, _) =
        shard_paths(&directory, &logical_key("workspace-1", "session-1")).unwrap();

    // An observed claim waits for the shard's one lock before it reads any
    // record.
    let held = acquire_shard_lock(&files.lock).unwrap();
    let (claimed_tx, claimed_rx) = mpsc::channel();
    let claim_root = root.path().to_path_buf();
    let claim_conversation = observed.clone();
    let claimant = thread::spawn(move || {
        let claim = claim_first_observed_conversation(
            &claim_root,
            "workspace-1",
            "session-1",
            &claim_conversation,
        );
        claimed_tx.send(()).unwrap();
        claim
    });
    assert!(
        claimed_rx.recv_timeout(Duration::from_millis(250)).is_err(),
        "the claim waits for the conversation shard"
    );
    assert!(
        lock_is_free(&record_lock),
        "it holds no record lock meanwhile"
    );
    drop(held);
    assert_eq!(
        claimant.join().unwrap().unwrap(),
        ConversationContinuationClaim::Claimed
    );
    assert!(claims_in(&files.observed).contains_key(&key));

    // Retirement retires the record and lets its lock go before it waits
    // for the conversation shard to drop the claim.
    checkpoint_retirement_exact(root.path(), &stop).unwrap();
    let held = acquire_shard_lock(&files.lock).unwrap();
    let (retired_tx, retired_rx) = mpsc::channel();
    let retire_root = root.path().to_path_buf();
    let retiring = thread::spawn(move || {
        let retirement = finalize_retirement_exact(&retire_root, &stop);
        retired_tx.send(()).unwrap();
        retirement
    });
    let deadline = Instant::now() + STATE_WAIT;
    while !conversation_writer_is_released(&ledger_record(root.path(), &identity(1))) {
        assert!(Instant::now() < deadline, "the record must retire");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        retired_rx.recv_timeout(Duration::from_millis(250)).is_err(),
        "dropping the claim waits for the conversation shard"
    );
    assert!(lock_is_free(&record_lock), "without the record's lock");
    assert!(claims_in(&files.observed).contains_key(&key));
    drop(held);
    retiring.join().unwrap().unwrap();
    assert!(claims_in(&files.observed).is_empty());
}

#[test]
fn a_first_report_the_claim_already_holds_restores_the_records_observation() {
    let root = secure_root();
    let observed = conversation("restored");
    let fresh = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );
    drop_observation(root.path(), 1);

    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Held
    );
    assert_eq!(
        ledger_record(root.path(), &identity(1)).observed_conversation_identity,
        Some(observed.clone())
    );
    // So abandoning it finds and drops its claim.
    abandon(fresh);
    assert!(claims_in(&shard_files(root.path(), &observed).observed).is_empty());
}

/// A successor of session 1 in its create shard that names `conversation`.
fn successor_naming(
    name: &str,
    conversation: &ProviderConversationIdentitySeed,
) -> ManagedCreateSuccessorIdentity {
    let source = identity(1);
    let index = shard_index(&logical_key(source.workspace_id(), source.session_id())).unwrap();
    let target = identity_in_shard(source.workspace_id(), index, name);
    ManagedCreateSuccessorIdentity::with_target_policy(
        target.session_id(),
        target.idempotency_key(),
        request_digest(9),
        request_digest(9),
        None,
        None,
        Some(conversation.clone()),
    )
    .unwrap()
}

/// The successor's create, as its Resume admits it.
fn admit_successor(
    root: &Path,
    successor: &ManagedCreateSuccessorIdentity,
    conversation: &ProviderConversationIdentitySeed,
) {
    assert!(matches!(
        reserve_successor_with_rehost_recipe_and_conversation(
            root,
            identity(1).workspace_id(),
            successor.session_id(),
            successor.idempotency_key(),
            &successor.request_digest,
            None,
            Some(conversation),
        )
        .unwrap(),
        ManagedCreateLedgerState::Prepared(_)
    ));
}

#[test]
fn a_resume_keeps_the_observed_conversation_for_its_target_when_the_source_retires() {
    let root = secure_root();
    let observed = ProviderConversationIdentitySeed::new("codex", "resumed-running").unwrap();
    let stop = complete_generation(root.path());
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );
    // The Resume names its target while the source still runs, then stops
    // the source.
    let target = successor_naming("running-target", &observed);
    assert_eq!(
        reserve_successor_intent_with_conversation(
            root.path(),
            &identity(1),
            Some(&observed),
            || Ok(target.clone()),
        )
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(target.clone())
    );
    checkpoint_retirement_exact(root.path(), &stop).unwrap();
    finalize_retirement_exact(root.path(), &stop).unwrap();

    // The retired source's claim stays, reserved for the target alone.
    let files = shard_files(root.path(), &observed);
    let key = conversation_writer_key(&observed);
    assert!(claims_in(&files.observed).contains_key(&key));
    assert_eq!(
        holder(root.path(), &observed).as_deref(),
        Some(target.session_id())
    );
    let refused = prepare(root.path(), 3, Some(&observed)).err().unwrap();
    assert_eq!(conflict_owner(refused), target.session_id());

    // The target takes it into the ordinary file.
    admit_successor(root.path(), &target, &observed);
    assert!(!claims_in(&files.observed).contains_key(&key));
    assert_eq!(
        claims_in(&files.ordinary)[&key].owner.session_id,
        target.session_id()
    );
}

#[test]
fn a_resume_of_a_stopped_fresh_session_reserves_its_conversation_for_the_target() {
    let root = secure_root();
    let observed = conversation("resumed-stopped");
    let source = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );
    // Stopped with no successor, its claim goes.
    abandon(source);
    let files = shard_files(root.path(), &observed);
    let key = conversation_writer_key(&observed);
    assert!(claims_in(&files.observed).is_empty());

    // Its Resume names a target: the observed conversation is reserved for
    // it, as a released ordinary claim is.
    let target = successor_naming("stopped-target", &observed);
    assert_eq!(
        reserve_successor_intent_with_conversation(
            root.path(),
            &identity(1),
            Some(&observed),
            || Ok(target.clone()),
        )
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Created(target.clone())
    );
    assert_eq!(
        claims_in(&files.observed)[&key].owner.session_id,
        "session-1"
    );
    let refused = prepare(root.path(), 3, Some(&observed)).err().unwrap();
    assert_eq!(conflict_owner(refused), target.session_id());
    // A replay of the reservation leaves it as it is.
    assert_eq!(
        reserve_successor_intent_with_conversation(
            root.path(),
            &identity(1),
            Some(&observed),
            || Ok(target.clone()),
        )
        .unwrap(),
        ManagedCreateSuccessorLedgerState::Existing(target.clone())
    );

    admit_successor(root.path(), &target, &observed);
    assert!(!claims_in(&files.observed).contains_key(&key));
    assert_eq!(
        claims_in(&files.ordinary)[&key].owner.session_id,
        target.session_id()
    );
}

#[test]
fn a_replayed_resume_reserves_nothing_once_its_target_let_the_conversation_go() {
    let root = secure_root();
    let observed = conversation("resumed-let-go");
    let source = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );
    abandon(source);
    let target = successor_naming("let-go-target", &observed);
    let reserve = || {
        reserve_successor_intent_with_conversation(
            root.path(),
            &identity(1),
            Some(&observed),
            || Ok(target.clone()),
        )
        .unwrap()
    };
    assert_eq!(
        reserve(),
        ManagedCreateSuccessorLedgerState::Created(target.clone())
    );
    // The target takes the conversation, then stops with no successor.
    let ManagedCreateLedgerState::Prepared(admitted) =
        reserve_successor_with_rehost_recipe_and_conversation(
            root.path(),
            identity(1).workspace_id(),
            target.session_id(),
            target.idempotency_key(),
            &target.request_digest,
            None,
            Some(&observed),
        )
        .unwrap()
    else {
        panic!("the target must be prepared");
    };
    abandon(admitted);
    // A fresh session observes it next and stops too, so no claim is left.
    let fresh = prepare(root.path(), 3, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 3, &observed),
        ConversationContinuationClaim::Claimed
    );
    abandon(fresh);
    let files = shard_files(root.path(), &observed);
    assert!(claims_in(&files.ordinary).is_empty());
    assert!(claims_in(&files.observed).is_empty());

    // A replay of the source's Resume finds its target and reserves nothing
    // for it again.
    assert_eq!(
        reserve(),
        ManagedCreateSuccessorLedgerState::Existing(target.clone())
    );
    assert!(claims_in(&files.observed).is_empty());
    assert_eq!(holder(root.path(), &observed), None);
    prepare(root.path(), 4, Some(&observed)).unwrap();
}

#[test]
fn a_released_ordinary_claim_gives_way_to_the_observed_session_that_still_runs() {
    let root = secure_root();
    let observed = conversation("released-by-older");
    let fresh = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );
    // An older runtime, which never opens the observed file, admits a resume
    // of the conversation, and that session stops while the fresh one runs.
    let files = shard_files(root.path(), &observed);
    let key = conversation_writer_key(&observed);
    let aside = files.observed.with_extension("aside");
    fs::rename(&files.observed, &aside).unwrap();
    let older = prepare(root.path(), 2, Some(&observed)).unwrap();
    fs::rename(&aside, &files.observed).unwrap();
    assert_eq!(holder(root.path(), &observed).as_deref(), Some("session-2"));
    abandon(older);
    assert!(claims_in(&files.ordinary).contains_key(&key));
    assert!(claims_in(&files.observed).contains_key(&key));

    // The fresh session still writes the conversation, so a new create of it
    // is refused, every time.
    for _ in 0..2 {
        assert_eq!(holder(root.path(), &observed).as_deref(), Some("session-1"));
        let refused = prepare(root.path(), 3, Some(&observed)).err().unwrap();
        assert_eq!(conflict_owner(refused), "session-1");
        assert_eq!(
            observe_first(root.path(), 1, &observed),
            ConversationContinuationClaim::Held
        );
    }
    // A write of another conversation in the shard keeps that claim.
    let _neighbour = prepare(root.path(), 4, Some(&neighbour_of(&observed, "neighbour"))).unwrap();
    assert!(claims_in(&files.observed).contains_key(&key));
    assert_eq!(holder(root.path(), &observed).as_deref(), Some("session-1"));

    // Once the fresh session stops too, the conversation is free.
    abandon(fresh);
    assert_eq!(holder(root.path(), &observed), None);
    prepare(root.path(), 5, Some(&observed)).unwrap();
}

#[test]
fn a_move_into_the_observed_file_cut_short_still_refuses_a_second_writer() {
    let root = secure_root();
    let observed = conversation("taken-over");
    let named = prepare(root.path(), 2, Some(&observed)).unwrap();
    abandon(named);
    let files = shard_files(root.path(), &observed);
    let key = conversation_writer_key(&observed);
    let released = fs::read(&files.ordinary).unwrap();

    // A fresh session takes the released conversation: its observed claim is
    // written, then the released ordinary one goes.
    let _fresh = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &observed),
        ConversationContinuationClaim::Claimed
    );
    assert!(!claims_in(&files.ordinary).contains_key(&key));
    // A crash between the two writes leaves both.
    fs::write(&files.ordinary, &released).unwrap();
    assert!(claims_in(&files.observed).contains_key(&key));

    for _ in 0..2 {
        assert_eq!(holder(root.path(), &observed).as_deref(), Some("session-1"));
        let refused = prepare(root.path(), 3, Some(&observed)).err().unwrap();
        assert_eq!(conflict_owner(refused), "session-1");
    }
}

#[test]
fn an_older_record_stays_ordered_after_a_fresh_agent_that_took_over_stops() {
    let root = secure_root();
    let conv = conversation("taken-over-then-stopped");

    // 1. Agent R (session-1) claims conversation C and stops.
    let older = prepare(root.path(), 1, Some(&conv)).unwrap();
    abandon(older);

    // 2. Fresh agent N (session-2) observes C.
    let fresh = prepare(root.path(), 2, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 2, &conv),
        ConversationContinuationClaim::Claimed
    );
    let files = shard_files(root.path(), &conv);
    assert_eq!(claims_in(&files.observed).len(), 1);
    assert_eq!(
        writer_after(root.path(), &conv, 1).as_deref(),
        Some("session-2")
    );
    assert_eq!(writer_after(root.path(), &conv, 2), None);

    // 3. N stops too; its live claim leaves the observed file so the file
    // stays bounded to running sessions.
    abandon(fresh);
    assert!(claims_in(&files.observed).is_empty());
    assert!(claims_in(&files.ordinary).is_empty());
    assert_eq!(holder(root.path(), &conv), None);

    // 4. Recovery reaching R still sees N after R, while resuming N itself is
    // allowed because N was the latest writer of C.
    assert_eq!(
        writer_after(root.path(), &conv, 1).as_deref(),
        Some("session-2")
    );
    assert_eq!(writer_after(root.path(), &conv, 2), None);

    // Same when N is retired via `finalize_retirement_exact`.
    let retired_root = secure_root();
    let retired_conv = ProviderConversationIdentitySeed::new("codex", "retired-takeover").unwrap();
    let older = prepare(retired_root.path(), 2, Some(&retired_conv)).unwrap();
    abandon(older);
    let stop = complete_generation(retired_root.path());
    assert_eq!(
        observe_first(retired_root.path(), 1, &retired_conv),
        ConversationContinuationClaim::Claimed
    );
    checkpoint_retirement_exact(retired_root.path(), &stop).unwrap();
    finalize_retirement_exact(retired_root.path(), &stop).unwrap();
    let retired_files = shard_files(retired_root.path(), &retired_conv);
    assert!(claims_in(&retired_files.observed).is_empty());
    assert_eq!(
        writer_after(retired_root.path(), &retired_conv, 2).as_deref(),
        Some("session-1")
    );
    assert_eq!(writer_after(retired_root.path(), &retired_conv, 1), None);
}

#[test]
fn two_stopped_fresh_agents_on_the_same_conversation_stay_ordered() {
    let root = secure_root();
    let conv = conversation("fresh-then-fresh");

    let first = prepare(root.path(), 1, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 1, &conv),
        ConversationContinuationClaim::Claimed
    );
    abandon(first);
    assert_eq!(writer_after(root.path(), &conv, 1), None);

    let second = prepare(root.path(), 2, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 2, &conv),
        ConversationContinuationClaim::Claimed
    );
    abandon(second);

    assert!(claims_in(&shard_files(root.path(), &conv).observed).is_empty());
    assert_eq!(
        writer_after(root.path(), &conv, 1).as_deref(),
        Some("session-2")
    );
    assert_eq!(writer_after(root.path(), &conv, 2), None);
}

#[test]
fn an_older_record_stays_ordered_after_a_fresh_agent_resumes_it_then_switches_and_stops() {
    let root = secure_root();
    let own = conversation("observer-initial");
    let taken = conversation("older-record-conv");
    let later = conversation("observer-later");

    // Fresh N (session-2) starts BEFORE R (session-1) and runs its own
    // conversation first.
    let observer = prepare(root.path(), 2, None).unwrap();
    assert_eq!(
        observe_first(root.path(), 2, &own),
        ConversationContinuationClaim::Claimed
    );

    // Older record R (session-1) claims `taken` and stops.
    let older = prepare(root.path(), 1, Some(&taken)).unwrap();
    abandon(older);

    // N takes over `taken` via `/resume`, then switches to `later` and stops.
    assert_eq!(
        continue_into(root.path(), 2, &taken),
        ConversationContinuationClaim::Claimed
    );
    assert_eq!(
        continue_into(root.path(), 2, &later),
        ConversationContinuationClaim::Claimed
    );
    abandon(observer);

    // All observed files stay empty once N stops.
    for conv in [&own, &taken, &later] {
        assert!(claims_in(&shard_files(root.path(), conv).observed).is_empty());
    }
    // R is still ordered after N even though N was created before R, switched
    // away to `later`, and stopped.
    assert_eq!(
        writer_after(root.path(), &taken, 1).as_deref(),
        Some("session-2")
    );
    assert_eq!(writer_after(root.path(), &taken, 2), None);
}
