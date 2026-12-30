use super::*;
use dure_app::{
    AGENT_RUNTIME_AT_REST_DEADLINE_PASSED, AgentRuntimeAtRestChangeV1, AgentRuntimeAtRestChoiceV1,
    AgentRuntimeAtRestEndKindV1, AgentRuntimeAtRestEndV1, AgentRuntimeAtRestPickV1,
    AgentRuntimeAtRestPutV1, AgentRuntimeAtRestRowV1, AgentRuntimeAtRestStore,
    AgentRuntimeCloseAdvanceRequestV1, AgentRuntimeCloseAdvanceV1, AgentRuntimeCloseIntentV1,
    AgentRuntimeCloseStore, AgentRuntimeRequestOutcomeV1, agent_runtime_at_rest_change_id,
};

/// The change a request named `request` asks for: another model.
fn change(request: &str) -> AgentRuntimeAtRestChangeV1 {
    AgentRuntimeAtRestChangeV1 {
        agent_id: AgentIdV1::new("agent-1").unwrap(),
        change_id: agent_runtime_at_rest_change_id(request),
        asked_revision: 1,
        choice: AgentRuntimeAtRestChoiceV1 {
            account: Some(AgentRuntimeAtRestPickV1 {
                id: Some("account-home".into()),
            }),
            model: Some(AgentRuntimeAtRestPickV1 {
                id: Some(AgentSpawnModelSelectionV1::parse("sonnet").unwrap()),
            }),
            // The provider's own default, chosen: not the same as no choice.
            effort: Some(AgentRuntimeAtRestPickV1 { id: None }),
            interaction_profile: None,
            move_to: None,
        },
        shares_conversations: true,
        goes_on_from: Some("terminal-1:attention-1".into()),
        asked_at_ms: 1_000,
        deadline_ms: 61_000,
        cause: None,
        tries: 0,
    }
}

fn put(request: &str, replaces: Option<&AgentRuntimeAtRestChangeV1>) -> AgentRuntimeAtRestPutV1 {
    AgentRuntimeAtRestPutV1 {
        change: change(request),
        replaces: replaces.map(|held| held.change_id.clone()),
        fingerprint: format!("fingerprint-{request}"),
        reason_code: "agent_working".into(),
    }
}

/// The mark of a transition that ends the change `request` asked for.
fn ends(request: &str, kind: AgentRuntimeAtRestEndKindV1) -> AgentRuntimeAtRestEndV1 {
    AgentRuntimeAtRestEndV1 {
        change_id: Some(change(request).change_id),
        kind,
    }
}

async fn held(store: &SqliteDomainStore) -> Option<AgentRuntimeAtRestChangeV1> {
    store
        .agent_runtime_at_rest_row(&AgentIdV1::new("agent-1").unwrap())
        .await
        .unwrap()
        .and_then(AgentRuntimeAtRestRowV1::into_change)
}

/// A store whose one Agent runs in a terminal and keeps the change `first`.
async fn store_keeping(root: &TempDir, first: &str) -> SqliteDomainStore {
    let store = initialized_store(&database_path(root)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    store
        .put_agent_runtime_at_rest_change(&put(first, None))
        .await
        .unwrap();
    store
}

/// Drives `plan`, already admitted, through its stop and its start to its
/// commit.
async fn commit(store: &SqliteDomainStore, plan: &AgentRuntimeTransitionIntentV1) {
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    start_and_commit(store, &plan.operation_id, 2, 130).await;
}

/// Starts the target of `operation`, whose source stopped and whose journal
/// is at `revision`, and commits it.
async fn start_and_commit(
    store: &SqliteDomainStore,
    operation: &OperationIdV1,
    revision: i64,
    at_ms: i64,
) {
    let target_authority = structured_authority();
    publish_runtime_authority(store, &target_authority).await;
    store
        .advance_agent_runtime_transition(&advance(
            operation,
            revision,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: None,
                authority: Box::new(target_authority),
            },
            at_ms,
        ))
        .await
        .unwrap();
    let committed = store
        .advance_agent_runtime_transition(&advance(
            operation,
            revision + 1,
            AgentRuntimeTransitionAdvanceV1::Committed,
            at_ms + 10,
        ))
        .await
        .unwrap();
    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
}

#[tokio::test]
async fn a_change_reads_back_as_it_was_written() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    assert_eq!(held(&store).await, Some(change("first")));
    assert_eq!(
        store.agent_runtime_at_rest_changes().await.unwrap(),
        vec![Ok(change("first"))]
    );
    let reopened = SqliteDomainStore::open(database_path(&root)).await.unwrap();
    assert_eq!(held(&reopened).await, Some(change("first")));
}

#[tokio::test]
async fn a_row_that_cannot_be_read_hides_no_other() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    // A row this build can't read: its change ID is not one.
    sqlx::query(
        "INSERT INTO agent_runtime_at_rest_changes (agent_id, change_id, asked_revision, \
         changes_account, changes_model, model, changes_effort, shares_conversations, \
         asked_at_ms, deadline_ms) \
         VALUES ('agent-0', 'not a change ID', 1, 0, 1, 'sonnet', 0, 0, 1000, 61000)",
    )
    .execute(&store.pool)
    .await
    .unwrap();

    // By Agent: the unreadable row comes first, as its own error that names
    // its Agent, and the other row reads as it was written.
    let rows = store.agent_runtime_at_rest_changes().await.unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        matches!(
            &rows[0],
            Err(dure_app::DomainStoreErrorV1::Storage { detail, .. }) if detail.contains("agent-0")
        ),
        "{rows:?}"
    );
    assert_eq!(rows[1], Ok(change("first")));
    assert_eq!(held(&store).await, Some(change("first")));
}

/// A store from the step before gains the table, and none of its Agents a
/// change.
#[tokio::test]
async fn schema_ninety_six_gains_the_changes_kept_for_rest() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    for statement in [
        "DROP TABLE agent_runtime_at_rest_changes",
        "UPDATE store_metadata SET schema_version = 96, min_reader_version = 96, \
         min_writer_version = 96",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let migrated = SqliteDomainStore::open(database_path(&root)).await.unwrap();
    assert_eq!(
        migrated.schema_info.schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(held(&migrated).await, None);
    assert!(
        migrated
            .agent_runtime_at_rest_changes()
            .await
            .unwrap()
            .is_empty()
    );
    migrated
        .put_agent_runtime_at_rest_change(&put("first", None))
        .await
        .unwrap();
    assert_eq!(held(&migrated).await, Some(change("first")));
}

/// A store from the step before gains the column, and the change it kept
/// stays what it was: no move.
#[tokio::test]
async fn schema_ninety_eight_gains_the_move_into_chat() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    for statement in [
        "ALTER TABLE agent_runtime_at_rest_changes DROP COLUMN interaction_profile",
        "UPDATE store_metadata SET schema_version = 98, min_reader_version = 98, \
         min_writer_version = 98",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let migrated = SqliteDomainStore::open(database_path(&root)).await.unwrap();
    assert_eq!(
        migrated.schema_info.schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(held(&migrated).await, Some(change("first")));
    let mut moves = put("second", Some(&change("first")));
    moves.change.choice.interaction_profile = Some(AgentInteractionProfileV1::StructuredProtocol);
    migrated
        .put_agent_runtime_at_rest_change(&moves)
        .await
        .unwrap();
    assert_eq!(held(&migrated).await, Some(moves.change));
}

/// A store from the step before gains the column, and the change it kept stays
/// with its provider. A move to another one is kept whole; read without its
/// column, as an older build reads it, the row holds no change (#2857).
#[tokio::test]
async fn schema_one_hundred_twenty_seven_gains_the_move_to_another_provider() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    for statement in [
        "ALTER TABLE agent_runtime_at_rest_changes DROP COLUMN move_to_json",
        "UPDATE store_metadata SET schema_version = 127",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;

    let migrated = SqliteDomainStore::open(database_path(&root)).await.unwrap();
    assert_eq!(held(&migrated).await, Some(change("first")));
    let mut moves = put("second", Some(&change("first")));
    moves.change.choice = AgentRuntimeAtRestChoiceV1::moving_to(
        ProviderIdV1::new("codex").unwrap(),
        &AgentExecutionProfileV1::ProviderDefault,
    );
    migrated
        .put_agent_runtime_at_rest_change(&moves)
        .await
        .unwrap();
    assert_eq!(held(&migrated).await, Some(moves.change.clone()));

    sqlx::query("UPDATE agent_runtime_at_rest_changes SET move_to_json = NULL")
        .execute(&migrated.pool)
        .await
        .unwrap();
    let agent_id = AgentIdV1::new("agent-1").unwrap();
    let row = migrated.agent_runtime_at_rest_row(&agent_id).await.unwrap();
    assert!(
        matches!(&row, Some(AgentRuntimeAtRestRowV1::Unread { change_id, .. }) if *change_id == moves.change.change_id),
        "{row:?}"
    );
}

/// The move into Chat is kept beside what else its person chose, or alone.
/// A profile this build doesn't know makes the row one it can't read, never
/// a change without the move, and no row keeps the way back.
#[tokio::test]
async fn a_change_keeps_the_move_into_chat_beside_what_else_was_chosen() {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let mut both = put("second", Some(&change("first")));
    both.change.choice.interaction_profile = Some(StructuredProtocol);
    let answered = store.put_agent_runtime_at_rest_change(&both).await.unwrap();
    assert_eq!(answered, both.change);
    assert_eq!(held(&store).await, Some(both.change.clone()));

    let mut alone = put("third", Some(&both.change));
    alone.change.choice = AgentRuntimeAtRestChoiceV1 {
        interaction_profile: Some(StructuredProtocol),
        ..AgentRuntimeAtRestChoiceV1::default()
    };
    store
        .put_agent_runtime_at_rest_change(&alone)
        .await
        .unwrap();
    assert_eq!(held(&store).await, Some(alone.change.clone()));
    let stored: (bool, bool, bool, Option<String>) = sqlx::query_as(
        "SELECT changes_account, changes_model, changes_effort, interaction_profile \
         FROM agent_runtime_at_rest_changes",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(
        stored,
        (false, false, false, Some("structured_protocol".into()))
    );

    let mut back = put("fourth", Some(&alone.change));
    back.change.choice.interaction_profile = Some(NativeCli);
    assert!(matches!(
        store.put_agent_runtime_at_rest_change(&back).await,
        Err(DomainStoreErrorV1::InvalidRecord { .. })
    ));
    assert_eq!(held(&store).await, Some(alone.change.clone()));

    sqlx::query("UPDATE agent_runtime_at_rest_changes SET interaction_profile = 'somewhere_else'")
        .execute(&store.pool)
        .await
        .unwrap();
    let row = store
        .agent_runtime_at_rest_row(&alone.change.agent_id)
        .await
        .unwrap();
    assert!(
        matches!(&row, Some(AgentRuntimeAtRestRowV1::Unread { change_id, .. }) if *change_id == alone.change.change_id),
        "{row:?}"
    );
}

#[tokio::test]
async fn a_newer_request_replaces_the_change_only_when_it_was_built_on_it() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let first = change("first");

    // Built on nothing, or on a change the Agent no longer keeps.
    for stale in [put("second", None), put("second", Some(&change("other")))] {
        assert!(matches!(
            store.put_agent_runtime_at_rest_change(&stale).await,
            Err(DomainStoreErrorV1::IdentityConflict { .. })
        ));
        assert_eq!(held(&store).await, Some(first.clone()));
    }

    let second = store
        .put_agent_runtime_at_rest_change(&put("second", Some(&first)))
        .await
        .unwrap();
    assert_eq!(second, change("second"));
    assert_eq!(held(&store).await, Some(second));
}

#[tokio::test]
async fn the_same_request_reads_the_answer_it_got_whatever_became_of_the_row() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let first = change("first");
    store
        .put_agent_runtime_at_rest_change(&put("second", Some(&first)))
        .await
        .unwrap();

    // The first request again: its stored answer, and the row stays the second's.
    assert_eq!(
        store
            .put_agent_runtime_at_rest_change(&put("first", None))
            .await
            .unwrap(),
        first
    );
    assert_eq!(held(&store).await, Some(change("second")));
    assert_eq!(
        store
            .agent_runtime_request_receipt(&first.change_id)
            .await
            .unwrap()
            .map(|receipt| receipt.outcome),
        Some(AgentRuntimeRequestOutcomeV1::AtRest {
            change: Box::new(first.clone()),
            reason_code: "agent_working".into(),
        })
    );

    let mut other_body = put("first", None);
    other_body.fingerprint = "another-body".into();
    assert!(matches!(
        store.put_agent_runtime_at_rest_change(&other_body).await,
        Err(DomainStoreErrorV1::IdempotencyConflict { .. })
    ));
}

#[tokio::test]
async fn the_commit_that_names_the_change_removes_it_in_its_own_transaction() {
    use AgentRuntimeAtRestEndKindV1::{Applies, Asked, Immediate};
    for kind in [Applies, Asked, Immediate] {
        let root = TempDir::new().unwrap();
        let store = store_keeping(&root, "first").await;
        let plan = intent("transition-1", "switch-agent-1-to-chat");
        let admitted = store
            .admit_agent_runtime_transition_ending_at_rest(&plan, &ends("first", kind))
            .await
            .unwrap();
        assert_eq!(admitted.applies_at_rest(), kind == Applies);
        assert_eq!(admitted.never_ends_work(), kind != Immediate);
        // Admitted is not committed: the change still waits.
        assert_eq!(held(&store).await, Some(change("first")));
        commit(&store, &plan).await;
        assert_eq!(held(&store).await, None, "{kind:?}");
    }
}

/// Drives `plan`, already admitted for a terminal session, through its stop
/// and that session's start to its commit.
async fn commit_in_a_terminal(store: &SqliteDomainStore, plan: &AgentRuntimeTransitionIntentV1) {
    let operation = &plan.operation_id;
    store
        .advance_agent_runtime_transition(&advance(
            operation,
            1,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    let AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: mut target,
    } = native_authority()
    else {
        unreachable!()
    };
    target.binding.session_id = "session-b".into();
    target.binding.credential_reference_id = Some("account-b".into());
    target.binding.binding_generation = 2;
    target.binding.bound_at_ms = 130;
    target.runner_principal = "runner-principal-b".into();
    target.runner_instance = "runner-instance-b".into();
    target.channel_epoch = "2".into();
    target.host_instance_id = "host-instance-b".into();
    target.terminal_epoch = "terminal-epoch-b".into();
    target.updated_at_ms = 130;
    store
        .upsert_agent_checkpoint_binding_authority(&target)
        .await
        .unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            operation,
            2,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: Some("runtime-native-successor-key".into()),
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: target,
                }),
            },
            130,
        ))
        .await
        .unwrap();
    let committed = store
        .advance_agent_runtime_transition(&advance(
            operation,
            3,
            AgentRuntimeTransitionAdvanceV1::Committed,
            140,
        ))
        .await
        .unwrap();
    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
}

/// Prompts an Agent scheduled for later hold its move into Chat, and only
/// the move: the change applies what else it chose in the terminal, and
/// that commit leaves the row for the move alone. What the Agent runs on
/// since no longer waits, so a change the backend makes later is not undone
/// at the next rest. A successor that took the Agent elsewhere under the
/// same mark takes from the row only what the Agent then runs on. The
/// commit that makes the move removes the row. So does a person's change,
/// wherever it takes the Agent.
#[tokio::test]
async fn a_commit_in_the_terminal_keeps_the_row_for_the_move_into_chat_it_did_not_make() {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    use AgentRuntimeAtRestEndKindV1::{Applies, Asked, Immediate};
    for (kind, target, takes_what_it_chose, kept) in [
        (Applies, NativeCli, true, true),
        (Applies, NativeCli, false, true),
        (Applies, StructuredProtocol, true, false),
        (Asked, NativeCli, true, false),
        (Immediate, NativeCli, true, false),
    ] {
        let root = TempDir::new().unwrap();
        let store = store_keeping(&root, "first").await;
        let mut moves = put("moves", Some(&change("first")));
        moves.change.choice.interaction_profile = Some(StructuredProtocol);
        if takes_what_it_chose {
            moves.change.choice.account = Some(AgentRuntimeAtRestPickV1 {
                id: Some("account-b".into()),
            });
        }
        store
            .put_agent_runtime_at_rest_change(&moves)
            .await
            .unwrap();

        let mut plan = intent("transition-1", "apply-agent-1");
        if target == NativeCli {
            plan.target_interaction_profile = NativeCli;
            plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-b".into(),
                credential_generation: Some("credential-b-1".into()),
            };
            if takes_what_it_chose {
                plan.target_launch_selection = Some(moves.change.choice.launch_over(&plan.source));
            }
        }
        store
            .admit_agent_runtime_transition_ending_at_rest(&plan, &ends("moves", kind))
            .await
            .unwrap();
        if target == NativeCli {
            commit_in_a_terminal(&store, &plan).await;
        } else {
            commit(&store, &plan).await;
        }
        let left = kept.then(|| AgentRuntimeAtRestChangeV1 {
            choice: if takes_what_it_chose {
                AgentRuntimeAtRestChoiceV1 {
                    interaction_profile: Some(StructuredProtocol),
                    ..Default::default()
                }
            } else {
                // On another account and no model of its choice: only the
                // default effort it chose is what the Agent runs on.
                AgentRuntimeAtRestChoiceV1 {
                    effort: None,
                    ..moves.change.choice.clone()
                }
            },
            // The session it left was the one that stood at the stop.
            goes_on_from: None,
            ..moves.change.clone()
        });
        assert_eq!(
            held(&store).await,
            left,
            "{kind:?} into {target:?}, takes what it chose: {takes_what_it_chose}"
        );
    }
}

#[tokio::test]
async fn a_commit_that_names_no_change_or_another_one_keeps_it() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    // As the backend's own changes are admitted: recovery, a wake, a rehost.
    let plan = intent("transition-1", "switch-agent-1-to-chat");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    commit(&store, &plan).await;
    assert_eq!(held(&store).await, Some(change("first")));

    // A try of a change a newer request has replaced since.
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    store
        .put_agent_runtime_at_rest_change(&put("second", Some(&change("first"))))
        .await
        .unwrap();
    store
        .admit_agent_runtime_transition_ending_at_rest(
            &plan,
            &ends("first", AgentRuntimeAtRestEndKindV1::Applies),
        )
        .await
        .unwrap();
    commit(&store, &plan).await;
    assert_eq!(held(&store).await, Some(change("second")));

    // A request that asked to wait and found nothing waiting.
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    store
        .admit_agent_runtime_transition_ending_at_rest(
            &plan,
            &AgentRuntimeAtRestEndV1 {
                change_id: None,
                kind: AgentRuntimeAtRestEndKindV1::Asked,
            },
        )
        .await
        .unwrap();
    commit(&store, &plan).await;
    assert_eq!(held(&store).await, Some(change("first")));
}

/// The way back after a target that failed commits under the mark of the
/// change that applied itself. Its cause stays to be read. A person's own
/// change removes it, cause and all.
#[tokio::test]
async fn an_ended_change_outlives_its_own_way_back_but_not_a_persons_change() {
    use AgentRuntimeAtRestEndKindV1::{Applies, Asked, Immediate};
    for (kind, stays) in [(Applies, true), (Asked, false), (Immediate, false)] {
        let root = TempDir::new().unwrap();
        let store = store_keeping(&root, "first").await;
        let first = change("first");
        let plan = intent("transition-1", "switch-agent-1-to-chat");
        store
            .admit_agent_runtime_transition_ending_at_rest(&plan, &ends("first", kind))
            .await
            .unwrap();
        store
            .end_agent_runtime_at_rest_change(&first.agent_id, &first.change_id, "launch_failed")
            .await
            .unwrap();
        commit(&store, &plan).await;
        // It keeps what it chose, to be read with its cause.
        assert_eq!(
            held(&store).await.map(|ended| (ended.choice, ended.cause)),
            stays.then(|| (first.choice.clone(), Some("launch_failed".into()))),
            "{kind:?}"
        );
    }
}

/// A change that applied itself and whose target did not start is replaced
/// by a successor. The backend's own way back stands to the ended change as
/// the try did, so its cause stays to be read. A person's change that
/// replaces the try ends the change their Agent keeps, cause and all.
#[tokio::test]
async fn a_successor_ends_the_change_a_person_names_or_stands_as_the_try_it_replaces() {
    use AgentRuntimeAtRestEndKindV1::{Applies, Immediate};
    for by_a_person in [false, true] {
        let root = TempDir::new().unwrap();
        let store = store_keeping(&root, "first").await;
        let first = change("first");
        let plan = intent("transition-1", "switch-agent-1-to-chat");
        store
            .admit_agent_runtime_transition_ending_at_rest(&plan, &ends("first", Applies))
            .await
            .unwrap();
        store
            .advance_agent_runtime_transition(&advance(
                &plan.operation_id,
                1,
                AgentRuntimeTransitionAdvanceV1::SourceStopped,
                120,
            ))
            .await
            .unwrap();
        let parked = store
            .advance_agent_runtime_transition(&advance(
                &plan.operation_id,
                2,
                AgentRuntimeTransitionAdvanceV1::RepairRequired {
                    replacement_workspace: None,
                    failure: AgentRuntimeTargetFailureV1::new(
                        AgentRuntimeTargetFailureKindV1::LaunchFailed,
                        "claude_launch_failed",
                    )
                    .unwrap(),
                    replacement_authority:
                        AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
                },
                130,
            ))
            .await
            .unwrap();
        store
            .end_agent_runtime_at_rest_change(&first.agent_id, &first.change_id, "launch_failed")
            .await
            .unwrap();

        let mut successor_intent = plan.clone();
        successor_intent.operation_id = OperationIdV1::new("transition-successor").unwrap();
        successor_intent.idempotency_key = "switch-successor".into();
        successor_intent.requested_at_ms = 140;
        let request = AgentRuntimeTransitionSupersedeRequestV1 {
            schema_version: 1,
            operation_id: plan.operation_id.clone(),
            expected_journal_revision: parked.journal_revision,
            successor_intent,
            superseded_at_ms: 140,
        };
        let outcome = if by_a_person {
            store
                .supersede_agent_runtime_transition_ending_at_rest(
                    &request,
                    &ends("first", Immediate),
                )
                .await
        } else {
            store.supersede_agent_runtime_transition(&request).await
        };
        let AgentRuntimeTransitionEffectAuthorizationV1::Authorized(successor) = outcome.unwrap()
        else {
            panic!("the supersede creates its successor")
        };
        assert_eq!(
            successor.ends_at_rest,
            Some(ends("first", if by_a_person { Immediate } else { Applies }))
        );
        start_and_commit(&store, &successor.intent.operation_id, 1, 150).await;
        assert_eq!(held(&store).await.is_some(), !by_a_person);
    }
}

/// A Chat takes a pick in place and commits it at once: the change its mark
/// names goes in that same commit.
#[tokio::test]
async fn a_pick_in_place_removes_the_change_its_mark_names() {
    use super::in_place::{chat_selection, chat_store, pick};
    for named in [true, false] {
        let root = TempDir::new().unwrap();
        let store = chat_store(&root).await;
        store
            .put_agent_runtime_at_rest_change(&put("first", None))
            .await
            .unwrap();
        let chosen = pick("pick-1", chat_selection(), "gpt-5.4", None, 140);
        let committed = if named {
            store
                .commit_agent_runtime_transition_in_place_ending_at_rest(
                    &chosen,
                    &ends("first", AgentRuntimeAtRestEndKindV1::Immediate),
                )
                .await
        } else {
            store
                .commit_agent_runtime_transition_in_place(&chosen)
                .await
        }
        .unwrap();
        assert!(committed.is_committed_in_place());
        assert_eq!(held(&store).await.is_some(), !named);
    }
}

#[tokio::test]
async fn a_kept_source_keeps_the_change_and_the_next_try_has_its_own_identity() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let first = change("first");
    let plan = intent("transition-1", "switch-agent-1-to-chat");
    store
        .admit_agent_runtime_transition_ending_at_rest(
            &plan,
            &ends("first", AgentRuntimeAtRestEndKindV1::Applies),
        )
        .await
        .unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            1,
            AgentRuntimeTransitionAdvanceV1::source_retained(Some("agent_working")),
            120,
        ))
        .await
        .unwrap();
    store
        .count_agent_runtime_at_rest_try(&first.agent_id, &first.change_id)
        .await
        .unwrap();
    let waiting = held(&store).await.unwrap();
    assert_eq!(waiting.tries, 1);
    assert_ne!(
        waiting.try_identity().unwrap(),
        first.try_identity().unwrap()
    );
    assert!(waiting.waits_at(2_000));
}

#[tokio::test]
async fn an_ended_change_stays_with_its_first_cause_until_replaced() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let first = change("first");
    for cause in ["credential_profile_not_found", "another_cause"] {
        store
            .end_agent_runtime_at_rest_change(&first.agent_id, &first.change_id, cause)
            .await
            .unwrap();
    }
    let ended = held(&store).await.unwrap();
    assert_eq!(ended.cause_at(2_000), Some("credential_profile_not_found"));
    // Its deadline is a cause too, with nothing written.
    assert_eq!(
        first.cause_at(first.deadline_ms),
        Some(AGENT_RUNTIME_AT_REST_DEADLINE_PASSED)
    );

    let second = store
        .put_agent_runtime_at_rest_change(&put("second", Some(&ended)))
        .await
        .unwrap();
    assert!(second.waits_at(2_000));
    assert!(
        store
            .remove_agent_runtime_at_rest_change(&second.agent_id, &second.change_id)
            .await
            .unwrap()
    );
    assert_eq!(held(&store).await, None);
}

#[tokio::test]
async fn a_stop_deletes_the_change_once_it_stopped_the_agent_and_not_before() {
    for stops in [true, false] {
        let root = TempDir::new().unwrap();
        let store = store_keeping(&root, "first").await;
        let first = change("first");
        record_drop(&store, &first).await;
        let admitted = store
            .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
                schema_version: 1,
                operation_id: OperationIdV1::new("runtime-close-1").unwrap(),
                idempotency_key: "runtime-close-agent-1".into(),
                source: native_selection(),
                source_authority: native_authority(),
                stopped_transition: None,
                requested_at_ms: 110,
            })
            .await
            .unwrap();
        // Under way: the Agent takes no new change, and keeps the one it has.
        assert!(matches!(
            store
                .put_agent_runtime_at_rest_change(&put("second", Some(&first)))
                .await,
            Err(DomainStoreErrorV1::IdentityConflict { .. })
        ));
        assert_eq!(held(&store).await, Some(first.clone()));

        store
            .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
                schema_version: 1,
                operation_id: admitted.intent.operation_id.clone(),
                expected_journal_revision: admitted.journal_revision,
                advance: if stops {
                    AgentRuntimeCloseAdvanceV1::Stopped
                } else {
                    AgentRuntimeCloseAdvanceV1::source_retained(None)
                },
                advanced_at_ms: 120,
            })
            .await
            .unwrap();
        // A stop that was refused left the Agent running, with its change.
        assert_eq!(held(&store).await, (!stops).then_some(first.clone()));
        assert_eq!(
            store
                .restart_outcomes(&first.change_id)
                .await
                .unwrap()
                .unwrap()
                .is_empty(),
            stops
        );
        assert_eq!(
            store
                .put_agent_runtime_at_rest_change(&put("second", Some(&first)))
                .await
                .is_ok(),
            !stops
        );
        if stops {
            // A request that asked to wait and found its Agent stopped starts
            // it, as any request does. Its journal still says what the
            // request was, so the same request sent again reads as the same.
            let asked = AgentRuntimeAtRestEndV1 {
                change_id: None,
                kind: AgentRuntimeAtRestEndKindV1::Asked,
            };
            let mut plan = intent("transition-1", "switch-agent-1-to-chat");
            plan.requested_at_ms = 130;
            let started = store
                .admit_agent_runtime_transition_ending_at_rest(&plan, &asked)
                .await
                .unwrap();
            assert_eq!(started.state, AgentRuntimeTransitionStateV1::SourceStopped);
            assert_eq!(started.ends_at_rest, Some(asked));
        }
    }
}

#[tokio::test]
async fn keeping_the_login_a_try_was_moving_from_ends_its_change() {
    use AgentRuntimeAtRestEndKindV1::{Applies, Immediate};
    for kind in [Applies, Immediate] {
        let root = TempDir::new().unwrap();
        let store = store_keeping(&root, "first").await;
        let source = store
            .agent_runtime_selection(&AgentIdV1::new("agent-1").unwrap())
            .await
            .unwrap()
            .unwrap();
        let mut plan = intent("to-home", "switch-home");
        plan.target_interaction_profile = source.interaction_profile;
        plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
            reference_id: "home".into(),
            credential_generation: Some("generation-home".into()),
        };
        store
            .admit_agent_runtime_transition_ending_at_rest(&plan, &ends("first", kind))
            .await
            .unwrap();
        store
            .record_agent_runtime_unchanged_request(
                "stay",
                "fingerprint",
                &source,
                &plan.source_authority,
                Some(&advance(
                    &plan.operation_id,
                    1,
                    AgentRuntimeTransitionAdvanceV1::SourceRetained {
                        reason: None,
                        login: None,
                    },
                    120,
                )),
            )
            .await
            .unwrap();
        // The waiting change's own try: its person said no to it. Their own
        // switch, declined, replaced nothing.
        assert_eq!(
            held(&store).await,
            (kind == Immediate).then(|| change("first")),
            "{kind:?}"
        );
    }
}

/// Each sample of the answer of a request that waits, as store-rows.sql
/// holds it: one from before a change could hold the move into Chat, one that
/// holds it, and one that moves to another provider.
#[test]
fn the_sample_stored_answers_are_ones_this_build_reads() {
    let moves = include_str!("../../store-rows.sql")
        .lines()
        .filter_map(|line| {
            line.split('\'')
                .find(|part| part.starts_with(r#"{"kind":"at_rest""#))
        })
        .map(|sample| {
            let AgentRuntimeRequestOutcomeV1::AtRest { change, .. } =
                serde_json::from_str(sample).unwrap()
            else {
                panic!("not the answer of a request that waits: {sample}");
            };
            change.validate().unwrap();
            let choice = change.choice;
            (
                choice.interaction_profile.is_some(),
                choice.move_to.is_some(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(moves, [(false, false), (true, false), (false, true)]);
}

/// A row this build can't read, as a newer build writes one that changes
/// only what that build knows. Its ID is still read, a request that names no
/// change replaces it, and the column it used goes back to its default.
#[tokio::test]
async fn a_row_that_cannot_be_read_keeps_its_id_and_is_replaced_whole() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let later = agent_runtime_at_rest_change_id("a newer build's request");
    sqlx::query("ALTER TABLE agent_runtime_at_rest_changes ADD COLUMN later TEXT")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO agent_runtime_at_rest_changes (agent_id, change_id, asked_revision, \
         changes_account, changes_model, changes_effort, shares_conversations, asked_at_ms, \
         deadline_ms, later) VALUES ('agent-1', ?1, 1, 0, 0, 0, 0, 1000, 61000, 'kept')",
    )
    .bind(&later)
    .execute(&store.pool)
    .await
    .unwrap();

    let agent_id = AgentIdV1::new("agent-1").unwrap();
    let row = store.agent_runtime_at_rest_row(&agent_id).await.unwrap();
    assert!(
        matches!(&row, Some(AgentRuntimeAtRestRowV1::Unread { change_id, .. }) if *change_id == later),
        "{row:?}"
    );
    assert_eq!(held(&store).await, None);
    let listed = store.agent_runtime_at_rest_changes().await.unwrap();
    assert!(matches!(listed.as_slice(), [Err(_)]), "{listed:?}");

    // No client could read it, so none can name it.
    let mut names_it = put("first", None);
    names_it.replaces = Some(later.clone());
    assert!(matches!(
        store.put_agent_runtime_at_rest_change(&names_it).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    store
        .put_agent_runtime_at_rest_change(&put("first", None))
        .await
        .unwrap();
    assert_eq!(held(&store).await, Some(change("first")));
    let kept: Option<String> =
        sqlx::query_scalar("SELECT later FROM agent_runtime_at_rest_changes")
            .fetch_one(&store.pool)
            .await
            .unwrap();
    assert_eq!(kept, None);
}

#[tokio::test]
async fn an_agent_the_store_does_not_know_takes_no_change() {
    let root = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&root)).await;
    let mut unknown = put("first", None);
    unknown.change.agent_id = AgentIdV1::new("agent-unknown").unwrap();
    assert!(matches!(
        store.put_agent_runtime_at_rest_change(&unknown).await,
        Err(DomainStoreErrorV1::NotFound { .. })
    ));
}

#[tokio::test]
async fn restart_outcomes_survive_the_wait_without_changing_the_original_answer() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let first = change("first");
    let key = &first.change_id;
    let original = store.agent_runtime_request_receipt(key).await.unwrap();
    let outcomes = "SELECT restart_outcomes_json FROM agent_runtime_transition_requests WHERE idempotency_key = ?1";
    let initial: Option<String> = sqlx::query_scalar(outcomes)
        .bind(key)
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(initial, None);
    let operation = dure_app::OperationIdV1::new("drop").unwrap();
    store
        .record_restart_outcome(
            &first.agent_id,
            &operation,
            first.asked_at_ms,
            None,
            Some(vec![crate::RestartProcess {
                pid: 42,
                start_time: 12,
                stopped: Some("sleep".into()),
            }]),
        )
        .await
        .unwrap();
    store
        .record_restart_outcome(&first.agent_id, &operation, first.asked_at_ms, None, None)
        .await
        .unwrap();
    assert!(store.settled_restart_changes().await.unwrap().is_empty());
    store
        .remove_agent_runtime_at_rest_change(&first.agent_id, key)
        .await
        .unwrap();
    store.close().await;
    let reopened = SqliteDomainStore::open(database_path(&root)).await.unwrap();
    assert_eq!(
        reopened.agent_runtime_request_receipt(key).await.unwrap(),
        original
    );
    let kept: String = sqlx::query_scalar(outcomes)
        .bind(key)
        .fetch_one(&reopened.pool)
        .await
        .unwrap();
    assert!(kept.contains("sleep"));
    assert_eq!(
        reopened.settled_restart_changes().await.unwrap(),
        std::slice::from_ref(&first)
    );
    reopened.consume_restart_outcomes(key).await.unwrap();
    assert!(
        reopened
            .restart_outcomes(key)
            .await
            .unwrap()
            .unwrap()
            .is_empty()
    );
    assert!(reopened.settled_restart_changes().await.unwrap().is_empty());
}

async fn record_drop(store: &SqliteDomainStore, change: &AgentRuntimeAtRestChangeV1) {
    store
        .record_restart_outcome(
            &change.agent_id,
            &OperationIdV1::new("drop").unwrap(),
            change.asked_at_ms,
            None,
            Some(Vec::new()),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_replacement_that_still_switches_accounts_inherits_the_restart_once() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let first = change("first");
    record_drop(&store, &first).await;
    let next = put("second", Some(&first));
    for _ in 0..2 {
        store.put_agent_runtime_at_rest_change(&next).await.unwrap();
        assert!(store.settled_restart_changes().await.unwrap().is_empty());
        let outcomes = store
            .restart_outcomes(&next.change.change_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes.contains_key(&OperationIdV1::new("drop").unwrap()));
    }
}

#[tokio::test]
async fn a_switch_made_after_its_change_ended_still_joins_the_restart_report() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let first = change("first");
    record_drop(&store, &first).await;
    sqlx::query("UPDATE agent_runtime_at_rest_changes SET cause = 'target_failed'")
        .execute(&store.pool)
        .await
        .unwrap();
    let ended = first.change_id.as_str();
    for (operation, switching) in [("later-drop", None), ("switch", Some(ended))] {
        store
            .record_restart_outcome(
                &first.agent_id,
                &OperationIdV1::new(operation).unwrap(),
                first.asked_at_ms,
                switching,
                Some(Vec::new()),
            )
            .await
            .unwrap();
    }
    let outcomes = store.restart_outcomes(ended).await.unwrap().unwrap();
    let operations: Vec<_> = outcomes.keys().map(OperationIdV1::as_str).collect();
    assert_eq!(operations, ["drop", "switch"]);
}

#[tokio::test]
async fn an_unreadable_restart_request_does_not_hide_another_agents_change() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let first = change("first");
    record_drop(&store, &first).await;
    store
        .remove_agent_runtime_at_rest_change(&first.agent_id, &first.change_id)
        .await
        .unwrap();
    sqlx::query("INSERT INTO agents (agent_id, workspace_id, provider_id, display_name, created_at_ms, updated_at_ms)
                 VALUES ('agent-0', 'workspace-1', 'claude', 'Other', 1, 1)")
        .execute(&store.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO agent_runtime_transition_requests
        (idempotency_key, agent_id, fingerprint, outcome_json, restart_outcomes_json)
        VALUES ('unreadable', 'agent-0', 'future', 'not-json', '{\"drop\":null}')",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    assert_eq!(store.settled_restart_changes().await.unwrap(), [first]);
    let dropped = store.restart_outcomes("unreadable").await.unwrap();
    assert!(
        dropped.unwrap().is_empty(),
        "it is reported in the log once"
    );
}

#[tokio::test]
async fn removal_drops_even_a_restart_whose_change_was_already_withdrawn() {
    let root = TempDir::new().unwrap();
    let store = store_keeping(&root, "first").await;
    let first = change("first");
    record_drop(&store, &first).await;
    store
        .remove_agent_runtime_at_rest_change(&first.agent_id, &first.change_id)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
        journal_revision, record_json, removal_json, created_at_ms, updated_at_ms) \
        VALUES ('remove', 'remove', 'agent-1', 'stopped', 2, '{}', '{}', 1, 1)",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    store
        .finish_agent_runtime_removal(&OperationIdV1::new("remove").unwrap(), 30)
        .await
        .unwrap();
    assert!(store.settled_restart_changes().await.unwrap().is_empty());
}
