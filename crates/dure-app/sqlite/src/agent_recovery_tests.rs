use super::*;
use crate::provider_credential_profiles::{RegisteredAccounts, RegisteredLogin};
use dure_app::{
    AgentCompleteTurnEffectV1, AgentInteractionProfileV1, AgentProviderConversationPlanV1,
    AgentQueuedTurnStore, AgentRecoveryAttemptV1, AgentRecoveryRecordV1, AgentRecoverySetAsideV1,
    AgentRecoveryStopV1, AgentRecoveryStore, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeSelectionV1, AgentRuntimeSourceStopPolicyV1,
    AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
    AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionStore, ProviderAccountRoomV1,
    ProviderAccountWeekV1, ProviderCredentialProfileDirectoryNameV1,
    ProviderCredentialProfileRegistrationV1, ProviderCredentialProfileStore,
    ProviderCredentialProfileV1, ProviderPermissionModeV1, ProviderRecoveryAccountV1,
    ProviderRecoveryPolicyPutV1, ProviderRecoveryStore, ProviderRecoveryUsageV1,
    agent_runtime_transition_identity,
};

/// The login of a profile that names its generation, which needs no lookup.
fn login(profile: &dure_app::AgentExecutionProfileV1) -> RegisteredLogin {
    RegisteredAccounts::default().login(profile)
}

/// Logins an attempt cannot use, set aside before it selects again.
fn unusable<const N: usize>(profiles: [ProviderCredentialProfileV1; N]) -> AgentRecoverySetAsideV1 {
    AgentRecoverySetAsideV1 {
        unusable: profiles.into(),
        ..AgentRecoverySetAsideV1::default()
    }
}

fn policy() -> ProviderRecoveryPolicyPutV1 {
    let provider_id = interaction_binding().provider_id;
    ProviderRecoveryPolicyPutV1 {
        schema_version: 1,
        provider_id: provider_id.clone(),
        expected_revision: 0,
        idempotency_key: "enable-recovery".into(),
        enabled: true,
        // Each login has its own generation; account-a is the source's.
        accounts: [
            ("credential.account-a", "credential-generation-7"),
            ("credential.account-b", "credential-generation-8"),
            ("credential.account-c", "credential-generation-9"),
        ]
        .into_iter()
        .map(|(reference, generation)| ProviderRecoveryAccountV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: provider_id.clone(),
                reference_id: reference.into(),
                credential_generation: generation.into(),
            },
            name: reference.into(),
        })
        .collect(),
        continue_after_reset: false,
        groups: Vec::new(),
        go_on_with: None,
        terminals_go_on_with: None,
    }
}

async fn initialized(path: &std::path::Path) -> SqliteDomainStore {
    initialized_with(
        path,
        policy(),
        vec![super::failure::failure_row(1, Some("usage_limit"))],
    )
    .await
}

async fn initialized_with(
    path: &std::path::Path,
    policy: ProviderRecoveryPolicyPutV1,
    failure: Vec<dure_app::AgentTimelineMutationV1>,
) -> SqliteDomainStore {
    let store = started(path, policy).await;
    store
        .apply_agent_provider_event(&provider_event(1, failure))
        .await
        .unwrap();
    store
}

/// A store whose agent runs its first turn under `policy`.
async fn started(path: &std::path::Path, policy: ProviderRecoveryPolicyPutV1) -> SqliteDomainStore {
    let store = provision(path).await;
    let binding = interaction_binding();
    store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: binding.agent_id,
            provider_id: binding.provider_id,
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: binding.execution_profile,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 100,
        })
        .await
        .unwrap();
    store
        .put_provider_recovery_policy(&policy, 100)
        .await
        .unwrap();
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    store
}

async fn prepare(store: &SqliteDomainStore) -> AgentRecoveryRecordV1 {
    store
        .prepare_agent_recovery(&interaction_binding().agent_id, 300, None)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap()
}

/// Admits the runtime transition that applies the record's target.
async fn admit_switch(
    store: &SqliteDomainStore,
    record: &AgentRecoveryRecordV1,
    attempt_id: &str,
) -> AgentRuntimeTransitionIntentV1 {
    let (operation_id, idempotency_key) = agent_runtime_transition_identity(attempt_id).unwrap();
    let source = store
        .agent_runtime_selection(&record.source.agent_id)
        .await
        .unwrap()
        .unwrap();
    let plan = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id,
        idempotency_key,
        source,
        source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: record.source.clone(),
        },
        source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: AgentProviderConversationPlanV1::from_option(
            record.source.provider_conversation_ref.clone(),
        )
        .unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        target_execution_profile: record.target.as_ref().unwrap().execution_profile(),
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: 310,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    plan
}

async fn switch(store: &SqliteDomainStore, record: &AgentRecoveryRecordV1, attempt_id: &str) {
    let plan = admit_switch(store, record, attempt_id).await;
    replace(store, record, plan).await;
}

/// Drives the admitted `plan` that replaces the record's source runtime to
/// its commit, as its effects would.
async fn replace(
    store: &SqliteDomainStore,
    record: &AgentRecoveryRecordV1,
    plan: AgentRuntimeTransitionIntentV1,
) {
    let operation_id = plan.operation_id.clone();
    store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 320,
        })
        .await
        .unwrap();
    let binding = store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: 1,
            interaction_session_id: record.source.interaction_session_id.clone(),
            expected_binding_revision: record.source.binding_revision,
            source: record.source.runtime.clone(),
            source_execution_profile: record.source.execution_profile.clone(),
            target: runtime(2),
            target_execution_profile: plan.target_execution_profile.clone(),
            provider_conversation_ref: record.source.provider_conversation_ref.clone(),
            replaced_at_ms: 330,
            target_provider_id: None,
        })
        .await
        .unwrap();
    store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: 2,
            advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                authority: Box::new(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }),
                launch_idempotency_key: None,
            },
            advanced_at_ms: 340,
        })
        .await
        .unwrap();
    store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: 3,
            advance: AgentRuntimeTransitionAdvanceV1::Committed,
            advanced_at_ms: 350,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn recovery_after_switch_waits_for_the_history_result_before_deciding() {
    use super::history_settle::{boundary, seed_large_history, settle};
    use dure_app::{AgentGoalStore, AgentGoalWriter};
    use std::time::Duration;
    for gap in [false, true] {
        let root = TempDir::new().unwrap();
        let store = started(&root.path().join("switch.sqlite"), policy()).await;
        seed_large_history(&store).await;
        let goal = store
            .put_agent_goal(&super::goals::goal_request(), AgentGoalWriter::Person, 129)
            .await
            .unwrap();
        store
            .apply_agent_provider_event(&provider_event(
                10,
                vec![super::failure::failure_row(1, Some("usage_limit"))],
            ))
            .await
            .unwrap();
        // Verification may finish after recovery looks but before the
        // goal runs. This pass must still leave the failure to recovery.
        let check = store.history_checks.start(interaction_binding());
        let decision = store
            .prepare_agent_recovery_with_policy(&goal.agent_id, 300, None, None)
            .await
            .unwrap();
        drop(check);
        assert!(matches!(
            decision,
            crate::RecoveryPreparation::CheckingHistory
        ));
        let record = prepare(&store).await;
        let id = &record.attempt_id;
        switch(&store, &record, id).await;
        if gap {
            let mut missing = provider_event(
                1,
                vec![boundary(dure_app::PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1)],
            );
            missing.event.runtime = runtime(2);
            store.apply_agent_provider_event(&missing).await.unwrap();
        }
        let held = store.history_batches.acquire_many(2).await.unwrap();
        let mut event = provider_event(if gap { 2 } else { 1 }, vec![settle()]);
        event.event.runtime = runtime(2);
        let (done, wake) = tokio::sync::oneshot::channel();
        store
            .apply_agent_provider_event_observed(
                &event,
                Some(Box::new(move |_| done.send(()).unwrap())),
            )
            .await
            .unwrap();
        assert!(
            store
                .prepare_agent_recovery_turn(id, 400)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .agent_recovery(id)
                .await
                .unwrap()
                .unwrap()
                .into_conversation()
                .unwrap()
                .stopped
                .is_none()
        );
        let mut next = super::goals::continuation(&store, goal.revision, "next").await;
        next.intent.runtime = runtime(2);
        assert!(
            store
                .prepare_agent_goal_turn(&next)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .settle_stopped_agent_goal(&goal.agent_id, goal.revision, 400)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store.agent_goal(&goal.agent_id).await.unwrap().as_ref(),
            Some(&goal)
        );
        drop(held);
        tokio::time::timeout(Duration::from_secs(3), wake)
            .await
            .unwrap()
            .unwrap();
        let receipt = store.prepare_agent_recovery_turn(id, 401).await.unwrap();
        assert_eq!(receipt.is_some_and(|r| r.newly_prepared), !gap);
        assert_eq!(
            store
                .agent_recovery(id)
                .await
                .unwrap()
                .unwrap()
                .into_conversation()
                .unwrap()
                .stopped,
            gap.then_some(AgentRecoveryStopV1::Superseded)
        );
    }
}

#[tokio::test]
async fn duplicate_observers_and_restart_keep_one_attempt_and_one_turn_claim() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("recovery.sqlite");
    let store = initialized(&path).await;
    let other = SqliteDomainStore::open(&path).await.unwrap();
    let (left, right) = tokio::join!(prepare(&store), prepare(&other));
    assert_eq!(left, right);
    assert_eq!(
        left.target.as_ref().unwrap().profile.reference_id,
        "credential.account-b"
    );
    // No credential files or usage telemetry were necessary to select an
    // explicitly offered account. Launch owns actual credential failures.
    switch(&store, &left, &left.attempt_id).await;
    store.close().await;
    other.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(prepare(&store).await, left);
    let other = SqliteDomainStore::open(&path).await.unwrap();
    let (first, second) = tokio::join!(
        store.prepare_agent_recovery_turn(&left.attempt_id, 400),
        other.prepare_agent_recovery_turn(&left.attempt_id, 401),
    );
    let first = first.unwrap().unwrap();
    let second = second.unwrap().unwrap();
    assert_ne!(first.newly_prepared, second.newly_prepared);
    assert_eq!(first.intent, second.intent);
    assert_eq!(first.intent.input, start_turn().input);
    assert_eq!(first.intent.runtime, runtime(2));
    assert_eq!(
        tail(&store)
            .await
            .rows
            .iter()
            .filter(|row| row.item.turn_id.as_ref() == Some(&first.intent.turn_id))
            .count(),
        2
    );
    store.close().await;
    other.close().await;
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    let replay = reopened
        .prepare_agent_recovery_turn(&left.attempt_id, 500)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replay.state, AgentTurnEffectStateV1::Uncertain);
    assert!(!replay.newly_prepared);
}

#[tokio::test]
async fn queued_human_direction_wins_after_the_account_transition() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("queued.sqlite")).await;
    let record = prepare(&store).await;
    let human = AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new("human-turn").unwrap(),
        client_message_id: AgentClientMessageIdV1::new("human-input").unwrap(),
        input: "Follow the revised brief".into(),
        ..start_turn()
    };
    store.enqueue_agent_turn(&human, None).await.unwrap();
    switch(&store, &record, &record.attempt_id).await;
    assert!(
        store
            .prepare_agent_recovery_turn(&record.attempt_id, 400)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .agent_recovery(&record.attempt_id)
            .await
            .unwrap()
            .and_then(AgentRecoveryAttemptV1::into_conversation)
            .unwrap()
            .stopped,
        Some(AgentRecoveryStopV1::Superseded)
    );
    let binding = tail(&store).await.binding;
    let queued = store
        .prepare_queued_agent_turn(&binding.interaction_session_id, &binding.runtime, 410)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(queued.intent.input, human.input);
    assert_eq!(queued.intent.runtime, runtime(2));
}

/// After a limit nobody presses anything: the recovery gives the agent the
/// message its failed turn took. A follow-up that the turn's provider refused
/// as a steer, and that the person has since taken back, is not that message
/// (#3633).
#[tokio::test]
async fn a_recovery_resends_no_follow_up_the_failed_turns_provider_refused() {
    let root = TempDir::new().unwrap();
    let store = started(&root.path().join("refused-follow-up.sqlite"), policy()).await;
    let follow_up = super::failure::refused_follow_up(&store, 150).await;
    super::failure::take_back(&store, &follow_up).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![super::failure::failure_row(1, Some("usage_limit"))],
        ))
        .await
        .unwrap();
    let record = prepare(&store).await;
    assert_eq!(record.input, start_turn().input);
    switch(&store, &record, &record.attempt_id).await;
    let sent = store
        .prepare_agent_recovery_turn(&record.attempt_id, 400)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent.intent.input, start_turn().input);
}

/// A recovery prepared while a follow-up was still on its way to the
/// provider: the failed turn's newest message is that follow-up.
async fn prepared_with_a_follow_up_on_its_way(
    store: &SqliteDomainStore,
) -> (AgentRecoveryRecordV1, AgentStartTurnIntentV1) {
    let follow_up = super::failure::follow_up(150);
    super::failure::steer_from_queue(store, &follow_up).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![super::failure::failure_row(1, Some("usage_limit"))],
        ))
        .await
        .unwrap();
    let record = prepare(store).await;
    assert_eq!(record.input, follow_up.input);
    (record, follow_up)
}

/// Where the provider then refuses that follow-up and the person takes it
/// back, the failure is the same one and names the message that opened the
/// turn. The person was told that the agent goes on by itself, so the
/// recovery goes on, with that message (#4399).
#[tokio::test]
async fn a_recovery_prepared_before_a_follow_up_was_refused_sends_the_turns_message() {
    let root = TempDir::new().unwrap();
    let store = started(&root.path().join("late-refusal.sqlite"), policy()).await;
    let (record, follow_up) = prepared_with_a_follow_up_on_its_way(&store).await;
    super::failure::refused(&store, &follow_up).await;
    super::failure::take_back(&store, &follow_up).await;
    switch(&store, &record, &record.attempt_id).await;
    let failure = tail(&store).await.latest_failure;
    let sent = store
        .prepare_agent_recovery_turn(&record.attempt_id, 400)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent.intent.input, start_turn().input);
    let record = store
        .agent_recovery(&record.attempt_id)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    assert_eq!(record.stopped, None);
    assert_eq!(record.input, start_turn().input);
    assert_eq!(
        Some(record.failure),
        failure,
        "the failure as the store read it"
    );
}

/// A refused follow-up that the person leaves in the queue goes first, as
/// any message that waits does, and the recovery stops: the agent is given
/// the follow-up once, and not by the recovery.
#[tokio::test]
async fn a_refused_follow_up_that_waits_again_goes_before_the_recovery() {
    let root = TempDir::new().unwrap();
    let store = started(&root.path().join("waits-again.sqlite"), policy()).await;
    let (record, follow_up) = prepared_with_a_follow_up_on_its_way(&store).await;
    super::failure::refused(&store, &follow_up).await;
    switch(&store, &record, &record.attempt_id).await;
    assert!(
        store
            .prepare_agent_recovery_turn(&record.attempt_id, 400)
            .await
            .unwrap()
            .is_none()
    );
    let record = store
        .agent_recovery(&record.attempt_id)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Superseded));
    assert_eq!(record.continuation, None);
    let binding = tail(&store).await.binding;
    let queued = store
        .prepare_queued_agent_turn(&binding.interaction_session_id, &binding.runtime, 410)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(queued.intent.input, follow_up.input);
    assert!(
        !store
            .has_queued_agent_turns(&binding.interaction_session_id)
            .await
            .unwrap(),
        "nothing else waits"
    );
}

/// A wait for the reset outlives a turn the provider began by itself, after
/// which the failure is no longer the conversation's newest turn. The
/// recovery reads its failure's message again all the same: a follow-up that
/// was refused meanwhile is not what it sends (#4399).
#[tokio::test]
async fn a_wait_that_outlived_a_turn_the_provider_began_sends_no_refused_follow_up() {
    let root = TempDir::new().unwrap();
    let store = started(&root.path().join("outlived.sqlite"), continue_policy()).await;
    let follow_up = super::failure::follow_up(150);
    super::failure::steer_from_queue(&store, &follow_up).await;
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![
                reset_evidence(1, start_turn().client_message_id.as_str(), 10_000),
                super::failure::failure_row(2, Some("usage_limit")),
            ],
        ))
        .await
        .unwrap();
    let record = prepare(&store).await;
    assert_eq!(record.input, follow_up.input);
    let resume_at_ms = record.resume_at_ms.unwrap();
    super::failure::refused(&store, &follow_up).await;
    super::failure::take_back(&store, &follow_up).await;
    let own = |item_id: &str, state| AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(item_id).unwrap(),
        turn_id: Some(AgentTurnIdV1::new("own-turn").unwrap()),
        client_message_id: Some(AgentClientMessageIdV1::new("own-turn").unwrap()),
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::Lifecycle {
            state,
            detail: None,
        },
        created_at_ms: 260,
    };
    let started = AgentTimelineMutationV1::StartTurn {
        item: own("own-started", AgentTimelineLifecycleStateV1::TurnStarted),
    };
    let ended = AgentTimelineMutationV1::Append {
        item: own("own-ended", AgentTimelineLifecycleStateV1::TurnCompleted),
    };
    for (sequence, mutation) in [(2, started), (3, ended)] {
        store
            .apply_agent_provider_event(&provider_event(sequence, vec![mutation]))
            .await
            .unwrap();
    }
    assert_eq!(tail(&store).await.latest_failure, None);
    let sent = store
        .prepare_agent_recovery_turn(&record.attempt_id, resume_at_ms)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent.intent.input, start_turn().input);
}

#[tokio::test]
async fn an_intervening_manual_switch_to_the_same_account_does_not_authorize_resend() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("manual.sqlite")).await;
    let record = prepare(&store).await;
    switch(&store, &record, "explicit-human-selection").await;
    assert!(
        store
            .prepare_agent_recovery_turn(&record.attempt_id, 400)
            .await
            .unwrap()
            .is_none()
    );
    assert!(tail(&store).await.active_turn.is_none());
}

#[tokio::test]
async fn disabled_policy_and_failed_attempt_are_not_retried_after_reopen() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("disabled.sqlite");
    let store = initialized(&path).await;
    let mut disabled = policy();
    disabled.expected_revision = 1;
    disabled.idempotency_key = "disable".into();
    disabled.enabled = false;
    store
        .put_provider_recovery_policy(&disabled, 250)
        .await
        .unwrap();
    assert!(
        store
            .prepare_agent_recovery(&interaction_binding().agent_id, 300, None)
            .await
            .unwrap()
            .and_then(AgentRecoveryAttemptV1::into_conversation)
            .is_none()
    );
    disabled.expected_revision = 2;
    disabled.idempotency_key = "enable".into();
    disabled.enabled = true;
    store
        .put_provider_recovery_policy(&disabled, 300)
        .await
        .unwrap();
    assert!(
        store
            .prepare_agent_recovery(&interaction_binding().agent_id, 400, None)
            .await
            .unwrap()
            .and_then(AgentRecoveryAttemptV1::into_conversation)
            .is_none(),
        "reenabling does not replay an older failure"
    );
    store
        .apply_agent_provider_event(&provider_event(
            2,
            vec![super::failure::failure_row(200, Some("usage_limit"))],
        ))
        .await
        .unwrap();
    let record = prepare(&store).await;
    let stopped = store
        .stop_agent_recovery(
            &record.attempt_id,
            &AgentRecoveryStopV1::Failed {
                code: "credential_unavailable".into(),
            },
        )
        .await
        .unwrap()
        .into_conversation()
        .unwrap();
    store.close().await;
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(prepare(&reopened).await, stopped);
    assert!(
        reopened
            .prepare_agent_recovery_turn(&record.attempt_id, 500)
            .await
            .unwrap()
            .is_none()
    );
}

/// A Chat turn that failed because the sign-in expired retries on the next
/// account like a limit does, and leaves its login recorded as signed out
/// rather than at its limit.
#[tokio::test]
async fn a_chat_sign_in_failure_retries_on_the_next_account_and_records_the_sign_out() {
    let root = TempDir::new().unwrap();
    let store = initialized_with(
        &root.path().join("chat-signed-out.sqlite"),
        policy(),
        vec![super::failure::failure_row(
            1,
            Some("authentication_failed"),
        )],
    )
    .await;
    let record = prepare(&store).await;
    let profiles = policy().accounts;
    assert_eq!(
        record.target.as_ref().map(|target| &target.profile),
        Some(&profiles[1].profile)
    );
    let signed_out = store
        .provider_recovery_signed_out(&profiles[0].profile.provider_id)
        .await
        .unwrap();
    assert_eq!(
        signed_out
            .iter()
            .map(|login| &login.profile)
            .collect::<Vec<_>>(),
        vec![&profiles[0].profile]
    );
    let limited: Option<i64> = sqlx::query_scalar(
        "SELECT reported_at_ms FROM provider_recovery_usage WHERE reference_id = ?1",
    )
    .bind(&profiles[0].profile.reference_id)
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(limited, None, "a sign-out is not a limit");
}

#[tokio::test]
async fn fresh_usage_precedes_unknown_and_recent_limits_survive_restart() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("usage.sqlite");
    let store = initialized(&path).await;
    let profiles = policy().accounts;
    store
        .observe_provider_recovery_usage(&ProviderRecoveryUsageV1 {
            profile: profiles[2].profile.clone(),
            used_percent: Some(25.0),
            observed_at_ms: 250,
        })
        .await
        .unwrap();
    let record = prepare(&store).await;
    assert_eq!(record.target.as_ref().unwrap().profile, profiles[2].profile);
    // An older poll cannot erase the more recent provider failure.
    store
        .observe_provider_recovery_usage(&ProviderRecoveryUsageV1 {
            profile: profiles[0].profile.clone(),
            used_percent: Some(0.0),
            observed_at_ms: 150,
        })
        .await
        .unwrap();
    store.close().await;
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    reopened
        .observe_provider_recovery_usage(&ProviderRecoveryUsageV1 {
            profile: profiles[0].profile.clone(),
            used_percent: None,
            observed_at_ms: 350,
        })
        .await
        .unwrap();
    let mut connection = reopened.pool.acquire().await.unwrap();
    let source = login(&profiles[2].execution_profile());
    let picked =
        crate::provider_recovery_usage::select_on(&mut connection, &profiles, &source, &[], 400)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(picked.profile, profiles[1].profile);
    crate::provider_recovery_usage::report_on(
        &mut connection,
        &profiles[1].profile.provider_id,
        &login(&profiles[1].execution_profile()),
        dure_app::AccountRecoveryCauseV1::Limit,
        410,
    )
    .await
    .unwrap();
    assert!(
        crate::provider_recovery_usage::select_on(&mut connection, &profiles, &source, &[], 420)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        crate::provider_recovery_usage::select_on(
            &mut connection,
            &profiles,
            &source,
            &[],
            31 * 60 * 1000
        )
        .await
        .unwrap()
        .is_some(),
        "stale telemetry does not deny a configured account"
    );
}

/// Between equal headroom, recovery takes a login an Agent already ran on:
/// one no Agent ran on through Dure may open on its provider's one-time
/// notices. More headroom still wins. A login an Agent switched away from
/// still counts, through the switch that left it.
#[tokio::test]
async fn equal_headroom_prefers_a_login_an_agent_ran_on() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("ran.sqlite")).await;
    let profiles = policy().accounts;
    let [ran, never_ran, other] = [&profiles[0], &profiles[1], &profiles[2]];
    let observe = |profile: &ProviderRecoveryAccountV1, used_percent, observed_at_ms| {
        ProviderRecoveryUsageV1 {
            profile: profile.profile.clone(),
            used_percent: Some(used_percent),
            observed_at_ms,
        }
    };
    let mut connection = store.pool.acquire().await.unwrap();
    let source = login(&other.execution_profile());
    let order = [never_ran.clone(), ran.clone()];
    let pick = |picked: Option<ProviderRecoveryAccountV1>| picked.unwrap().profile.reference_id;

    // The store's Agent runs on account-a; neither login has a reading.
    let picked =
        crate::provider_recovery_usage::select_on(&mut connection, &order, &source, &[], 400)
            .await
            .unwrap();
    assert_eq!(pick(picked), ran.profile.reference_id);
    for account in [never_ran, ran] {
        crate::provider_recovery_usage::observe_on(&mut connection, &observe(account, 0.0, 390))
            .await
            .unwrap();
    }
    let picked =
        crate::provider_recovery_usage::select_on(&mut connection, &order, &source, &[], 400)
            .await
            .unwrap();
    assert_eq!(pick(picked), ran.profile.reference_id, "equal readings");
    crate::provider_recovery_usage::observe_on(&mut connection, &observe(ran, 10.0, 395))
        .await
        .unwrap();
    let picked =
        crate::provider_recovery_usage::select_on(&mut connection, &order, &source, &[], 400)
            .await
            .unwrap();
    assert_eq!(
        pick(picked),
        never_ran.profile.reference_id,
        "more headroom wins"
    );
    drop(connection);

    // The Agent moves to account-b; account-a stays a login it ran on.
    let record = prepare(&store).await;
    switch(&store, &record, &record.attempt_id).await;
    let mut connection = store.pool.acquire().await.unwrap();
    let moved = record.target.unwrap();
    assert_eq!(moved.profile, never_ran.profile);
    let picked = crate::provider_recovery_usage::select_on(
        &mut connection,
        &[other.clone(), ran.clone()],
        &login(&moved.execution_profile()),
        &[],
        31 * 60 * 1000,
    )
    .await
    .unwrap();
    assert_eq!(pick(picked), ran.profile.reference_id);
}

const HOUR_MS: i64 = 60 * 60 * 1000;

/// What a look at the pool found for an account just now: how much of its
/// limit is used, and its week as (hours left, another model is used up).
fn room(
    account: &ProviderRecoveryAccountV1,
    used_percent: f64,
    week: Option<(i64, bool)>,
    now: i64,
) -> ProviderAccountRoomV1 {
    ProviderAccountRoomV1 {
        usage: ProviderRecoveryUsageV1 {
            profile: account.profile.clone(),
            used_percent: Some(used_percent),
            observed_at_ms: now,
        },
        week: week.map(|(hours, spares_other_model)| ProviderAccountWeekV1 {
            ends_at_ms: now + hours * HOUR_MS,
            spares_other_model,
        }),
        login_expires_at_ms: None,
    }
}

/// The account recovery takes from `rooms` for `agent`, or for a group that
/// moves together.
async fn ranked(
    store: &SqliteDomainStore,
    rooms: &[ProviderAccountRoomV1],
    agent: Option<&AgentIdV1>,
    now: i64,
) -> String {
    use crate::provider_recovery_usage::{Run, open_accounts_on};

    let pool = policy()
        .accounts
        .into_iter()
        .filter(|account| {
            rooms
                .iter()
                .any(|room| room.usage.profile == account.profile)
        })
        .collect::<Vec<_>>();
    let mut connection = store.pool.acquire().await.unwrap();
    for room in rooms {
        crate::provider_recovery_usage::observe_on(&mut connection, &room.usage)
            .await
            .unwrap();
    }
    let source = login(&dure_app::AgentExecutionProfileV1::ProviderDefault);
    open_accounts_on(&mut connection, &pool, now)
        .await
        .unwrap()
        .usable_from(&source, &[])
        .with_rooms(rooms)
        .best_on(&mut connection, agent.map(Run::Agent), now)
        .await
        .unwrap()
        .unwrap()
        .profile
        .reference_id
}

/// Usage that would be lost first is used first, unless too little is left
/// for real work. Accounts without a week keep the order by use.
#[tokio::test]
async fn the_week_that_would_be_lost_first_is_used_first() {
    let accounts = policy().accounts;
    let [b, c] = [&accounts[1], &accounts[2]];
    let week = |hours| Some((hours, false));
    let spares = |hours| Some((hours, true));
    for (why, on_b, on_c, expected) in [
        ("43% for 22 hours", (0.0, week(160)), (57.0, week(22)), c),
        ("2% for one hour", (40.0, week(100)), (98.0, week(1)), b),
        ("14% beats 2%", (86.0, week(100)), (98.0, week(1)), b),
        ("both ends equal", (40.0, week(50)), (30.0, week(50)), c),
        (
            "other model used up",
            (57.0, week(22)),
            (10.0, spares(160)),
            c,
        ),
        (
            "used up, but no room",
            (40.0, week(100)),
            (95.0, spares(22)),
            b,
        ),
        ("one week unknown", (90.0, week(100)), (98.0, None), b),
        ("no weeks", (30.0, None), (20.0, None), c),
        ("no weeks, little room", (99.0, None), (98.0, None), c),
    ] {
        let root = TempDir::new().unwrap();
        let store = initialized(&root.path().join("week.sqlite")).await;
        let now = 1_000 * HOUR_MS;
        let rooms = [room(b, on_b.0, on_b.1, now), room(c, on_c.0, on_c.1, now)];
        let picked = ranked(&store, &rooms, None, now).await;
        assert_eq!(picked, expected.profile.reference_id, "{why}");
    }
}

/// Usage that cannot be used after a sign-in ends counts as lost then, just as
/// when a weekly window resets. In the last hour before sign-in expiry, no new
/// agent starts there by itself while another login has room.
#[tokio::test]
async fn sign_in_expiry_counts_as_lost_and_last_hour_avoids_new_starts_while_another_has_room() {
    use crate::provider_recovery_usage::Run;

    let accounts = policy().accounts;
    let [b, c] = [&accounts[1], &accounts[2]];
    let now = 1_000 * HOUR_MS;
    let room_with_expiry = |account: &ProviderRecoveryAccountV1,
                            used: f64,
                            week_hours: i64,
                            expiry_mins: Option<i64>| {
        ProviderAccountRoomV1 {
            usage: ProviderRecoveryUsageV1 {
                profile: account.profile.clone(),
                used_percent: Some(used),
                observed_at_ms: now,
            },
            week: Some(ProviderAccountWeekV1 {
                ends_at_ms: now + week_hours * HOUR_MS,
                spares_other_model: false,
            }),
            login_expires_at_ms: expiry_mins.map(|mins| now + mins * 60 * 1000),
        }
    };

    // 40% left with sign-in ending in 20h beats 90% left with week ending in 120h.
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("expiry-rank.sqlite")).await;
    let rooms = [
        room_with_expiry(b, 10.0, 120, None),
        room_with_expiry(c, 60.0, 160, Some(20 * 60)),
    ];
    assert_eq!(
        ranked(&store, &rooms, None, now).await,
        c.profile.reference_id,
        "usage lost at sign-in end ranks ahead of a longer week"
    );

    // Even when neither account reports a weekly window (e.g. only 5h usage
    // observed), comparing on a single scale ensures 90% room expiring in 20h
    // beats 20% room with no impending sign-in expiry.
    let no_week_rooms = [
        ProviderAccountRoomV1 {
            usage: ProviderRecoveryUsageV1 {
                profile: b.profile.clone(),
                used_percent: Some(80.0),
                observed_at_ms: now,
            },
            week: None,
            login_expires_at_ms: None,
        },
        ProviderAccountRoomV1 {
            usage: ProviderRecoveryUsageV1 {
                profile: c.profile.clone(),
                used_percent: Some(10.0),
                observed_at_ms: now,
            },
            week: None,
            login_expires_at_ms: Some(now + 20 * HOUR_MS),
        },
    ];
    assert_eq!(
        ranked(&store, &no_week_rooms, None, now).await,
        c.profile.reference_id,
        "weekless candidates still compare on one %/hour scale when one has a sign-in end"
    );

    // For a new agent launch, a login in its last hour (<= 60m) loses to any
    // other login with room — even one with little room (8% left).
    let request = dure_app::AgentSpawnPreviewIntentV1 {
        schema_version: dure_app::AGENT_SPAWN_SCHEMA_VERSION_V1,
        idempotency_key: "req-last-hour".into(),
        project_id: dure_app::ProjectIdV1::new("proj-1").unwrap(),
        provider_id: dure_app::ProviderIdV1::new("claude").unwrap(),
        execution_profile: dure_app::AgentExecutionProfileV1::ProviderDefault,
        agent_name: "claude-last-hour".into(),
        worktree: dure_app::AgentSpawnWorktreePolicyV1::ProjectRoot,
        provider_conversation_fork: None,
        provider_conversation_ref: Default::default(),
        permission_override: None,
        prompt_digest: None,
        setup_command: None,
        model: None,
        effort: None,
        interaction_preference: None,
        parent: None,
        parent_agent: None,
        parent_client: None,
        send_delivery: None,
        agent_name_supplied: false,
    };
    let saved_policy = store
        .provider_recovery_policy(&policy().provider_id)
        .await
        .unwrap()
        .unwrap();
    let launch_rooms = [
        room_with_expiry(b, 92.0, 160, None),
        room_with_expiry(c, 10.0, 160, Some(45)),
    ];
    let picked = store
        .best_launch_account(
            &saved_policy,
            &dure_app::AgentExecutionProfileV1::ProviderDefault,
            &[],
            &launch_rooms,
            now,
            Run::Launch(&request),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        picked.profile.reference_id, b.profile.reference_id,
        "new agent avoids a login in its last hour while another login has room"
    );

    // When no other login has room, the last-hour login is still chosen.
    let only_last_hour = [
        room_with_expiry(b, 100.0, 160, None),
        room_with_expiry(c, 10.0, 160, Some(45)),
    ];
    let fallback = store
        .best_launch_account(
            &saved_policy,
            &dure_app::AgentExecutionProfileV1::ProviderDefault,
            &[],
            &only_last_hour,
            now,
            Run::Launch(&request),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        fallback.profile.reference_id, c.profile.reference_id,
        "last-hour login still starts when no other login has room"
    );

    // Cross-provider automatic launch also avoids a provider whose login is in its last hour.
    let provider_rooms = [
        dure_app::ProviderLaunchRoomV1 {
            superseded_sign_out_at_ms: None,
            provider_id: dure_app::ProviderIdV1::new("claude").unwrap(),
            account: Some(c.clone()),
            reading: Some((10.0, now)),
            week: Some(ProviderAccountWeekV1 {
                ends_at_ms: now + 160 * HOUR_MS,
                spares_other_model: false,
            }),
            login_expires_at_ms: Some(now + 30 * 60 * 1000),
        },
        dure_app::ProviderLaunchRoomV1 {
            superseded_sign_out_at_ms: None,
            provider_id: dure_app::ProviderIdV1::new("codex").unwrap(),
            account: None,
            reading: Some((50.0, now)),
            week: Some(ProviderAccountWeekV1 {
                ends_at_ms: now + 160 * HOUR_MS,
                spares_other_model: false,
            }),
            login_expires_at_ms: None,
        },
    ];
    let selection = store
        .best_provider_for_launch(Some(&request), &provider_rooms, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((selection.index, selection.fresh), (1, true));
    assert_eq!(selection.eligible, [0, 1]);

    // An eligible login with unknown usage still matters for pace. A
    // login already at its limit contributes nothing to the comparison.
    let mut rooms = provider_rooms.to_vec();
    let mut unknown = rooms[0].clone();
    unknown.reading = None;
    rooms[0].reading = Some((100.0, now));
    rooms.push(unknown);
    let selection = store
        .best_provider_for_launch(Some(&request), &rooms, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((selection.index, selection.fresh), (1, true));
    assert_eq!(selection.eligible, [2, 1]);
}

/// A reading doesn't show the agents that came after it yet. They count, so
/// agents that start together don't all land on one account. A group that a
/// person moves to one account together keeps that account.
#[tokio::test]
async fn agents_that_start_together_are_spread_over_the_accounts() {
    let accounts = policy().accounts;
    let [b, c] = [&accounts[1], &accounts[2]];
    let now = 1_000 * HOUR_MS;
    // How many of the ten the account with this use and week gets: as many as
    // still have real room there, then in step with the room left on each.
    for (on_c, expected) in [
        ((57.0, Some((22, true))), 3),
        ((0.0, Some((160, true))), 6),
        ((98.0, Some((1, false))), 0),
    ] {
        let root = TempDir::new().unwrap();
        let store = initialized(&root.path().join("spread.sqlite")).await;
        let rooms = [
            room(b, 0.0, Some((160, false)), now),
            room(c, on_c.0, on_c.1, now),
        ];
        let group = ranked(&store, &rooms, None, now).await;
        let mut landed = 0;
        for index in 0..10 {
            let agent_id = AgentIdV1::new(format!("worker-{index}")).unwrap();
            let picked = ranked(&store, &rooms, Some(&agent_id), now).await;
            store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: agent_id.clone(),
                    workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                    provider_id: policy().provider_id,
                    display_name: format!("Agent {index}"),
                    created_at_ms: now,
                    updated_at_ms: now,
                })
                .await
                .unwrap();
            let account = accounts
                .iter()
                .find(|account| account.profile.reference_id == picked)
                .unwrap();
            store
                .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                    schema_version: 1,
                    agent_id,
                    provider_id: policy().provider_id,
                    interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                    execution_profile: account.execution_profile(),
                    permission_mode: ProviderPermissionModeV1::Default,
                    model: None,
                    effort: None,
                    revision: 1,
                    selected_by_operation_id: None,
                    updated_at_ms: now + 1,
                })
                .await
                .unwrap();
            landed += usize::from(picked == c.profile.reference_id);
        }
        assert_eq!(landed, expected, "{on_c:?}");
        assert_eq!(ranked(&store, &rooms, None, now).await, group);
    }
}

/// Agents that stop at one limit at once are spread before any has moved.
#[tokio::test]
async fn an_account_a_recovery_is_about_to_use_counts_as_taken() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("pending.sqlite")).await;
    let accounts = policy().accounts;
    let [b, c] = [&accounts[1], &accounts[2]];
    let attempt = prepare(&store).await;
    assert_eq!(attempt.target.as_ref().unwrap().profile, b.profile);
    let now = 1_000 * HOUR_MS;
    let week = Some((100, false));
    let rooms = [room(b, 10.0, week, now), room(c, 20.0, week, now)];
    let other = AgentIdV1::new("another-agent").unwrap();
    assert_eq!(
        ranked(&store, &rooms, Some(&other), now).await,
        c.profile.reference_id
    );
    // The Agent's own attempt doesn't move it off its target.
    assert_eq!(
        ranked(&store, &rooms, Some(&attempt.source.agent_id), now).await,
        b.profile.reference_id
    );
}

/// A start counts from its plan on, before its Agent has a login. A receipt
/// that can't be read leaves the choice without the count.
#[tokio::test]
async fn a_planned_start_counts_and_one_that_cannot_be_read_stops_no_choice() {
    use crate::agent_spawn_tests::{planned, spawn_draft};
    use dure_app::{AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1};

    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("planned.sqlite")).await;
    let accounts = policy().accounts;
    let [b, c] = [&accounts[1], &accounts[2]];
    let project = AgentSpawnWorktreePolicyV1::ProjectRoot;
    let mut draft = spawn_draft("start", "start", false, "starting-agent", project);
    draft.request.provider_id = policy().provider_id;
    draft.request.execution_profile = b.execution_profile();
    let plan = dure_app::create_agent_spawn_plan_v1(draft).unwrap();
    store
        .append_agent_spawn_event(&planned(&plan))
        .await
        .unwrap();
    let now = 1_000 * HOUR_MS;
    let week = Some((100, false));
    let rooms = [room(b, 10.0, week, now), room(c, 20.0, week, now)];
    let other = AgentIdV1::new("another-agent").unwrap();
    for (change, expected) in [
        ("created_at_ms = 3600000001, updated_at_ms = 3600000001", c),
        ("created_at_ms = 3599999999", b),
        ("created_at_ms = 3600000001, state = 'failed'", b),
        ("state = 'applying'", c),
        (
            "receipt_json = json_remove(receipt_json, '$.plan.agentId')",
            b,
        ),
        ("receipt_json = 'not JSON'", b),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE agent_spawn_receipts SET {change}"
        )))
        .execute(&store.pool)
        .await
        .unwrap();
        assert_eq!(
            ranked(&store, &rooms, Some(&other), now).await,
            expected.profile.reference_id,
            "{change}"
        );
    }
}

/// A move counts from when it began until the account's next reading. What
/// changes the selection later but keeps the login, such as a restart, doesn't
/// count.
#[tokio::test]
async fn a_move_counts_until_the_next_reading_and_a_restart_never_does() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("moved.sqlite")).await;
    let accounts = policy().accounts;
    let [b, c] = [&accounts[1], &accounts[2]];
    let attempt = prepare(&store).await;
    switch(&store, &attempt, &attempt.attempt_id).await;
    for change in [
        "DELETE FROM agent_recoveries",
        "UPDATE agent_runtime_selections SET updated_at_ms = 10000",
    ] {
        sqlx::query(change).execute(&store.pool).await.unwrap();
    }
    let other = AgentIdV1::new("another-agent").unwrap();
    let week = Some((100, false));
    for (read_at, expected) in [(305, c), (320, b)] {
        let rooms = [room(b, 10.0, week, read_at), room(c, 20.0, week, read_at)];
        assert_eq!(
            ranked(&store, &rooms, Some(&other), read_at).await,
            expected.profile.reference_id,
            "{read_at}"
        );
    }
}

#[tokio::test]
async fn removing_permission_or_changing_the_goal_prevents_retained_resend() {
    use dure_app::{AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore};
    for boundary in ["disabled", "reenabled", "removed", "goal_changed"] {
        let root = TempDir::new().unwrap();
        let store = initialized(&root.path().join("direction.sqlite")).await;
        let record = prepare(&store).await;
        switch(&store, &record, &record.attempt_id).await;
        if boundary == "goal_changed" {
            store
                .put_agent_goal(
                    &AgentGoalPutRequestV1 {
                        schema_version: 1,
                        agent_id: record.source.agent_id.clone(),
                        expected_revision: 0,
                        idempotency_key: "new-direction".into(),
                        objective: "Follow the new shared direction".into(),
                        status: AgentGoalStatusV1::Active,
                        detail: None,
                    },
                    dure_app::AgentGoalWriter::Person,
                    360,
                )
                .await
                .unwrap();
        } else {
            let mut changed = policy();
            changed.expected_revision = 1;
            changed.idempotency_key = "change-policy".into();
            if boundary == "removed" {
                changed.accounts.retain(|account| {
                    Some(&account.profile) != record.target.as_ref().map(|target| &target.profile)
                });
            } else {
                changed.enabled = false;
            }
            store
                .put_provider_recovery_policy(&changed, 360)
                .await
                .unwrap();
            if boundary == "reenabled" {
                changed.expected_revision = 2;
                changed.idempotency_key = "enable-again".into();
                changed.enabled = true;
                store
                    .put_provider_recovery_policy(&changed, 370)
                    .await
                    .unwrap();
            }
        }
        assert!(
            store
                .prepare_agent_recovery_turn(&record.attempt_id, 400)
                .await
                .unwrap()
                .is_none(),
            "{boundary}"
        );
        assert!(tail(&store).await.active_turn.is_none(), "{boundary}");
        assert_eq!(
            store
                .agent_recovery(&record.attempt_id)
                .await
                .unwrap()
                .and_then(AgentRecoveryAttemptV1::into_conversation)
                .unwrap()
                .stopped,
            Some(AgentRecoveryStopV1::Superseded),
            "{boundary}"
        );
    }
}

#[tokio::test]
async fn recovered_goal_input_keeps_its_origin_and_the_goal_can_continue() {
    use dure_app::{
        AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore, AgentGoalTurnRequestV1,
    };
    // `refused`: a follow-up of the person's had joined the goal's turn, its
    // provider refused it as a steer, and the person took it back (#3633).
    // `late`: only after the recovery was prepared (#4399).
    for (pause_before_failure, has_client_id, refused, late) in [
        (false, true, false, false),
        (false, false, false, false),
        (true, true, false, false),
        (false, true, true, false),
        (false, false, true, false),
        (false, true, true, true),
        (false, false, true, true),
        (true, true, true, true),
    ] {
        let root = TempDir::new().unwrap();
        let store = initialized(&root.path().join("goal.sqlite")).await;
        let agent_id = interaction_binding().agent_id;
        store
            .put_agent_goal(
                &AgentGoalPutRequestV1 {
                    schema_version: 1,
                    agent_id: agent_id.clone(),
                    expected_revision: 0,
                    idempotency_key: "goal".into(),
                    objective: "Finish the team's brief".into(),
                    status: AgentGoalStatusV1::Active,
                    detail: None,
                },
                dure_app::AgentGoalWriter::Person,
                210,
            )
            .await
            .unwrap();
        let request = AgentGoalTurnRequestV1 {
            agent_id: agent_id.clone(),
            goal_revision: 1,
            expected_cursor: tail(&store).await.final_cursor,
            intent: AgentStartTurnIntentV1 {
                turn_id: AgentTurnIdV1::new("goal-segment").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("goal-input").unwrap(),
                input: "Continue the explicitly entrusted goal".into(),
                requested_at_ms: 220,
                ..start_turn()
            },
        };
        store
            .prepare_agent_goal_turn(&request)
            .await
            .unwrap()
            .unwrap();
        let follow_up = super::failure::follow_up(222);
        if refused {
            super::failure::steer_from_queue(&store, &follow_up).await;
        }
        if refused && !late {
            super::failure::refused(&store, &follow_up).await;
            super::failure::take_back(&store, &follow_up).await;
        }
        if pause_before_failure {
            let goal = store.agent_goal(&agent_id).await.unwrap().unwrap();
            store
                .put_agent_goal(
                    &AgentGoalPutRequestV1 {
                        schema_version: 1,
                        agent_id: agent_id.clone(),
                        expected_revision: goal.revision,
                        idempotency_key: "pause-before-failure".into(),
                        objective: goal.objective,
                        status: AgentGoalStatusV1::Paused,
                        detail: None,
                    },
                    dure_app::AgentGoalWriter::Person,
                    229,
                )
                .await
                .unwrap();
        }
        let mut failure = super::failure::failure_row(30, Some("usage_limit"));
        if let AgentTimelineMutationV1::Append { item } = &mut failure {
            item.turn_id = Some(request.intent.turn_id.clone());
            item.client_message_id =
                has_client_id.then(|| request.intent.client_message_id.clone());
        }
        store
            .apply_agent_provider_event(&provider_event(2, vec![failure]))
            .await
            .unwrap();
        assert_eq!(
            tail(&store).await.latest_failure.unwrap().user_input,
            late.then(|| follow_up.input.clone())
        );
        if pause_before_failure && !late {
            assert!(
                store
                    .prepare_agent_recovery(&agent_id, 300, None)
                    .await
                    .unwrap()
                    .and_then(AgentRecoveryAttemptV1::into_conversation)
                    .is_none(),
                "a paused goal must not start a new account transition"
            );
            continue;
        }
        let record = prepare(&store).await;
        let mut held = record.failure.clone();
        if late {
            // The follow-up was the failed turn's only message. Once it is
            // refused the failure names none, and the recovery gives the
            // agent the goal's own input, as when the refusal came first.
            assert_eq!(record.input, follow_up.input);
            super::failure::refused(&store, &follow_up).await;
            super::failure::take_back(&store, &follow_up).await;
            held.user_input = None;
        } else {
            assert_eq!(record.input, request.intent.input);
        }
        switch(&store, &record, &record.attempt_id).await;
        assert_eq!(
            tail(&store).await.latest_failure,
            Some(held),
            "replacement must preserve a turn-ID-only terminal failure"
        );
        if pause_before_failure {
            // This recovery was for the person's follow-up. With that
            // refused, what is left is the paused goal's turn: nothing is
            // sent.
            assert!(
                store
                    .prepare_agent_recovery_turn(&record.attempt_id, 400)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                store
                    .agent_recovery(&record.attempt_id)
                    .await
                    .unwrap()
                    .and_then(AgentRecoveryAttemptV1::into_conversation)
                    .unwrap()
                    .stopped,
                Some(AgentRecoveryStopV1::Superseded)
            );
            continue;
        }
        let resumed = store
            .prepare_agent_recovery_turn(&record.attempt_id, 400)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resumed.intent.input, request.intent.input);
        assert!(
            tail(&store)
                .await
                .rows
                .iter()
                .any(|row| row.item.client_message_id.as_ref()
                    == Some(&resumed.intent.client_message_id)
                    && matches!(
                        &row.item.body,
                        AgentTimelineItemBodyV1::GoalContinuation {
                            goal_revision: 1,
                            ..
                        }
                    )),
            "automatic recovery must not become a human message"
        );
        store
            .complete_agent_turn_effect(&dure_app::AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: resumed.intent.interaction_session_id.clone(),
                runtime: resumed.intent.runtime.clone(),
                client_message_id: resumed.intent.client_message_id.clone(),
                state: AgentTurnEffectStateV1::Accepted,
                provider_receipt: None,
                updated_at_ms: 410,
            })
            .await
            .unwrap();
        let mut completed = session_lifecycle(
            "recovered-complete",
            AgentTimelineLifecycleStateV1::TurnCompleted,
            420,
        );
        if let AgentTimelineMutationV1::Append { item } = &mut completed {
            item.turn_id = Some(resumed.intent.turn_id);
            item.client_message_id = Some(resumed.intent.client_message_id);
        }
        let mut event = provider_event(1, vec![completed]);
        event.event.runtime = runtime(2);
        store.apply_agent_provider_event(&event).await.unwrap();
        let next = AgentGoalTurnRequestV1 {
            agent_id,
            goal_revision: 1,
            expected_cursor: tail(&store).await.final_cursor,
            intent: AgentStartTurnIntentV1 {
                turn_id: AgentTurnIdV1::new("next-goal-segment").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("next-goal-input").unwrap(),
                runtime: runtime(2),
                requested_at_ms: 430,
                ..request.intent
            },
        };
        assert!(
            store
                .prepare_agent_goal_turn(&next)
                .await
                .unwrap()
                .is_some(),
            "the recovered quota failure must not fail the next goal segment"
        );
        assert_eq!(
            store
                .agent_goal(&next.agent_id)
                .await
                .unwrap()
                .unwrap()
                .status,
            AgentGoalStatusV1::Active
        );
    }
}

#[tokio::test]
async fn recovery_observation_tracks_its_own_turn_and_expires_on_new_human_input() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("observation.sqlite")).await;
    let record = prepare(&store).await;
    switch(&store, &record, &record.attempt_id).await;
    let turn = store
        .prepare_agent_recovery_turn(&record.attempt_id, 400)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: turn.intent.interaction_session_id.clone(),
            runtime: turn.intent.runtime.clone(),
            client_message_id: turn.intent.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: None,
            updated_at_ms: 450,
        })
        .await
        .unwrap();
    let page = tail(&store).await;
    assert_ne!(
        page.latest_failure.as_ref().unwrap().item_id,
        record.failure.item_id
    );
    assert_eq!(
        page.recovery.unwrap().turn_state,
        Some(AgentTurnEffectStateV1::Failed)
    );
    let mut next = start_turn();
    next.runtime = runtime(2);
    next.turn_id = AgentTurnIdV1::new("later-human-turn").unwrap();
    next.client_message_id = AgentClientMessageIdV1::new("later-human-message").unwrap();
    next.requested_at_ms = 500;
    store.record_agent_turn_intent(&next, None).await.unwrap();
    assert!(
        tail(&store).await.recovery.is_none(),
        "a new human turn must replace the recovery outcome"
    );
    assert!(
        store
            .latest_agent_recovery(&record.source.agent_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn accepted_recovery_does_not_hide_a_new_provider_failure() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("rejected-again.sqlite")).await;
    let record = prepare(&store).await;
    switch(&store, &record, &record.attempt_id).await;
    let turn = store
        .prepare_agent_recovery_turn(&record.attempt_id, 400)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: turn.intent.interaction_session_id.clone(),
            runtime: turn.intent.runtime.clone(),
            client_message_id: turn.intent.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: None,
            updated_at_ms: 410,
        })
        .await
        .unwrap();
    let mut failure = super::failure::failure_row(300, Some("usage_limit"));
    if let AgentTimelineMutationV1::Append { item } = &mut failure {
        item.turn_id = Some(turn.intent.turn_id);
        item.client_message_id = Some(turn.intent.client_message_id);
    }
    let mut event = provider_event(1, vec![failure]);
    event.event.runtime = runtime(2);
    store.apply_agent_provider_event(&event).await.unwrap();
    let page = tail(&store).await;
    assert!(page.latest_failure.is_some());
    assert!(
        page.recovery.is_none(),
        "an accepted send is not a successful recovery of a later failure"
    );
}

mod native {
    use super::*;
    use dure_app::{
        AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, AgentGoOnWindowV1,
        AgentNativeFailureObservationV1, AgentNativeRecoveryContinuationV1,
        AgentNativeRecoveryRecordV1, AgentNativeTurnFailureV1, AgentRuntimeCloseAdvanceRequestV1,
        AgentRuntimeCloseAdvanceV1, AgentRuntimeCloseIntentV1, AgentRuntimeCloseRecordV1,
        AgentRuntimeCloseStore, AgentSignedOutSwitchV1, AgentTurnFailureReasonV1, OperationIdV1,
        WorkflowPromptDeliveryEvidenceV1,
    };

    fn agent() -> AgentIdV1 {
        interaction_binding().agent_id
    }

    fn failure(reason: AgentTurnFailureReasonV1, attention: &str) -> AgentNativeTurnFailureV1 {
        AgentNativeTurnFailureV1 {
            terminal_epoch: "terminal-epoch-1".into(),
            attention_id: attention.into(),
            reason,
            observed_at_ms: 200,
            turn_completed_count: Some(3),
            limit_resets_at_ms: None,
            source_credential_generation: None,
            go_on_window: None,
        }
    }

    /// A limit failure whose login's provider reported when it resets.
    fn reset_failure(attention: &str, resets_at_ms: i64) -> AgentNativeTurnFailureV1 {
        AgentNativeTurnFailureV1 {
            limit_resets_at_ms: Some(resets_at_ms),
            ..failure(AgentTurnFailureReasonV1::UsageLimit, attention)
        }
    }

    /// Types the attempt's continuation, as the owner does once it is due.
    async fn deliver(store: &SqliteDomainStore, attempt_id: &str) {
        store
            .claim_native_agent_recovery_continuation(attempt_id, "recovery:typed")
            .await
            .unwrap();
        let evidence = WorkflowPromptDeliveryEvidenceV1::agent_prompt(
            "terminal-epoch-1",
            "record-1",
            "41",
            Some("7".into()),
        );
        store
            .settle_native_agent_recovery_continuation(attempt_id, Some(&evidence))
            .await
            .unwrap();
    }

    fn authority() -> AgentCheckpointBindingAuthorityV1 {
        AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: agent(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: "hmux-session-1".into(),
                provider_conversation_id: Some("conversation-1".into()),
                credential_reference_id: Some("credential.account-a".into()),
                binding_generation: 1,
                bound_at_ms: 4,
            },
            runtime_workspace_id: "workspace-1".into(),
            runner_principal: "runner-principal-1".into(),
            runner_instance: "runner-instance-1".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-instance-1".into(),
            terminal_epoch: "terminal-epoch-1".into(),
            updated_at_ms: 100,
        }
    }

    fn selection(profile: AgentInteractionProfileV1) -> AgentRuntimeSelectionV1 {
        let binding = interaction_binding();
        AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: binding.agent_id,
            provider_id: binding.provider_id,
            interaction_profile: profile,
            execution_profile: binding.execution_profile,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 100,
        }
    }

    /// A terminal Agent on account A whose provider recovers over the
    /// configured pool. Its timeline holds no failure: only the Host knows.
    async fn native_store(
        path: &std::path::Path,
        profile: AgentInteractionProfileV1,
        policy: ProviderRecoveryPolicyPutV1,
    ) -> SqliteDomainStore {
        let store = provision(path).await;
        store
            .initialize_agent_runtime_selection(&selection(profile))
            .await
            .unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(&authority())
            .await
            .unwrap();
        store
            .put_provider_recovery_policy(&policy, 100)
            .await
            .unwrap();
        store
    }

    fn only_the_source_account() -> ProviderRecoveryPolicyPutV1 {
        let mut policy = policy();
        policy.accounts.truncate(1);
        policy
    }

    async fn prepare_native(
        store: &SqliteDomainStore,
        native: &AgentNativeTurnFailureV1,
    ) -> Option<AgentNativeRecoveryRecordV1> {
        prepare_observed(store, native.into()).await
    }

    async fn prepare_observed(
        store: &SqliteDomainStore,
        native: AgentNativeFailureObservationV1<'_>,
    ) -> Option<AgentNativeRecoveryRecordV1> {
        match store
            .prepare_agent_recovery(&agent(), 300, Some(native.into()))
            .await
            .unwrap()
        {
            Some(AgentRecoveryAttemptV1::Native(record)) => Some(*record),
            Some(AgentRecoveryAttemptV1::Conversation(record)) => {
                panic!("a native failure prepared a conversation attempt: {record:?}")
            }
            None => None,
        }
    }

    /// A person's account switch admitted and still in flight: it owns the
    /// Agent's runtime until it settles.
    async fn admit_manual_switch(store: &SqliteDomainStore) {
        let (operation_id, idempotency_key) =
            agent_runtime_transition_identity("manual-switch").unwrap();
        store
            .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
                schema_version: 1,
                operation_id,
                idempotency_key,
                source: selection(AgentInteractionProfileV1::NativeCli),
                source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: authority(),
                },
                source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
                provider_conversation_ref: AgentProviderConversationPlanV1::resume(
                    "conversation-1",
                )
                .unwrap(),
                target_interaction_profile: AgentInteractionProfileV1::NativeCli,
                target_execution_profile: policy().accounts[2].execution_profile(),
                target_launch_selection: None,
                workspace_move: None,
                requested_at_ms: 250,
                pending_scheduled_prompts: None,
                continues_turn_stopped_by: None,
                target_provider_id: None,
            })
            .await
            .unwrap();
    }

    async fn rows(store: &SqliteDomainStore, predicate: &str) -> i64 {
        sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM agent_recoveries WHERE {predicate}"
        )))
        .fetch_one(&store.pool)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn native_recovery_avoids_a_parent_sessions_login_even_under_an_alias() {
        use crate::agent_spawn_tests::{planned, spawn_draft};
        use dure_app::{AgentSpawnJournalStore, AgentSpawnParentV1, AgentSpawnWorktreePolicyV1};

        let root = TempDir::new().unwrap();
        let mode = AgentInteractionProfileV1::NativeCli;
        let store = native_store(&root.path().join("parent.sqlite"), mode, policy()).await;
        let parent = AgentIdV1::new("lead").unwrap();
        let accounts = policy().accounts;
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: parent.clone(),
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: policy().provider_id,
                display_name: "Lead".into(),
                created_at_ms: 3,
                updated_at_ms: 3,
            })
            .await
            .unwrap();
        let profile = dure_app::AgentExecutionProfileV1::CredentialReference {
            reference_id: "alias".into(),
            credential_generation: Some(accounts[1].profile.credential_generation.clone()),
        };
        store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                agent_id: parent.clone(),
                execution_profile: profile,
                ..selection(mode)
            })
            .await
            .unwrap();
        let mut binding = authority();
        binding.binding.agent_id = parent;
        binding.binding.credential_reference_id = Some("alias".into());
        binding.binding.session_id = "lead-session".into();
        store
            .upsert_agent_checkpoint_binding_authority(&binding)
            .await
            .unwrap();
        let mut draft = spawn_draft(
            "child",
            "child",
            false,
            agent().as_str(),
            AgentSpawnWorktreePolicyV1::ProjectRoot,
        );
        draft.request.provider_id = policy().provider_id;
        draft.request.parent = Some(AgentSpawnParentV1 {
            session_id: binding.binding.session_id,
            workspace_id: binding.runtime_workspace_id,
        });
        let plan = dure_app::create_agent_spawn_plan_v1(draft).unwrap();
        store
            .append_agent_spawn_event(&planned(&plan))
            .await
            .unwrap();

        let native = failure(AgentTurnFailureReasonV1::UsageLimit, "attention");
        let record = prepare_native(&store, &native).await.unwrap();
        assert_eq!(record.target, Some(accounts[2].clone()));
        // A known opening still beats an unknown one. Once both have fresh
        // readings, even a busier login can keep the lead separate.
        for (index, used, expected) in [(1, 5.0, 1), (2, 80.0, 2), (2, 100.0, 1)] {
            let now = 400 + used as i64;
            store
                .observe_provider_recovery_usage(&ProviderRecoveryUsageV1 {
                    profile: accounts[index].profile.clone(),
                    used_percent: Some(used),
                    observed_at_ms: now,
                })
                .await
                .unwrap();
            let attempt = store
                .reselect_agent_recovery_target(
                    &record.attempt_id,
                    &AgentRecoverySetAsideV1::default(),
                    &[],
                    None,
                    now,
                    None,
                )
                .await
                .unwrap();
            assert_eq!(attempt.target(), Some(&accounts[expected]));
        }
    }

    #[tokio::test]
    async fn native_limit_failure_prepares_one_attempt_on_the_next_account() {
        let root = TempDir::new().unwrap();
        for reason in [
            AgentTurnFailureReasonV1::RateLimit,
            AgentTurnFailureReasonV1::UsageLimit,
        ] {
            let path = root.path().join(format!("{}.sqlite", reason.as_token()));
            let store = native_store(&path, AgentInteractionProfileV1::NativeCli, policy()).await;
            let native = failure(reason, "attention-3");
            let record = prepare_native(&store, &native).await.unwrap();
            assert_eq!(
                record
                    .target
                    .as_ref()
                    .map(|target| target.profile.reference_id.as_str()),
                Some("credential.account-b")
            );
            assert_eq!(record.native_failure, native);
            assert_eq!(record.source_selection_revision, 1);
            assert_eq!(
                record.continuation,
                AgentNativeRecoveryContinuationV1::NotStarted
            );
            assert_eq!(record.stopped, None);
            assert!(agent_runtime_transition_identity(&record.attempt_id).is_ok());
            // The Host's failure episode is the identity: a repeated
            // observation and a reopened store find the same attempt.
            assert_eq!(
                prepare_native(&store, &native).await.as_ref(),
                Some(&record)
            );
            store.close().await;
            let reopened = SqliteDomainStore::open(&path).await.unwrap();
            assert_eq!(
                prepare_native(&reopened, &native)
                    .await
                    .map(|record| record.attempt_id),
                Some(record.attempt_id)
            );
            reopened.close().await;
        }
    }

    /// An expired sign-in moves the conversation as a limit does, but
    /// records the login it leaves as signed out, not at its limit: every
    /// Agent's recovery skips it until a newer reading shows it signed in.
    #[tokio::test]
    async fn native_sign_in_failure_moves_on_and_sets_the_login_aside_for_everyone() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("signed-out.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let profiles = policy().accounts;
        let provider_id = profiles[0].profile.provider_id.clone();
        let record = prepare_native(
            &store,
            &failure(
                AgentTurnFailureReasonV1::AuthenticationFailed,
                "attention-3",
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            record.target.as_ref().map(|target| &target.profile),
            Some(&profiles[1].profile)
        );
        assert_eq!(record.stopped, None);
        assert_eq!(
            store
                .provider_recovery_signed_out(&provider_id)
                .await
                .unwrap(),
            vec![dure_app::ProviderRecoverySignedOutV1 {
                profile: profiles[0].profile.clone(),
                signed_out_at_ms: 200,
            }]
        );

        // Another Agent leaving account B skips the signed-out account A.
        let from_b = dure_app::AgentExecutionProfileV1::CredentialReference {
            reference_id: profiles[1].profile.reference_id.clone(),
            credential_generation: Some(profiles[1].profile.credential_generation.clone()),
        };
        let pick = |store: &SqliteDomainStore| {
            let pool = store.pool.clone();
            let profiles = profiles.clone();
            let from_b = from_b.clone();
            async move {
                let mut connection = pool.acquire().await.unwrap();
                crate::provider_recovery_usage::select_on(
                    &mut connection,
                    &profiles,
                    &login(&from_b),
                    &[],
                    300,
                )
                .await
                .unwrap()
                .map(|account| account.profile.reference_id)
            }
        };
        assert_eq!(pick(&store).await.as_deref(), Some("credential.account-c"));

        // A reading older than the sign-out does not bring it back; one at or
        // after it shows the login signed in again.
        for (observed_at_ms, signed_out) in [(150, true), (250, false)] {
            store
                .observe_provider_recovery_usage(&ProviderRecoveryUsageV1 {
                    profile: profiles[0].profile.clone(),
                    used_percent: Some(10.0),
                    observed_at_ms,
                })
                .await
                .unwrap();
            assert_eq!(
                !store
                    .provider_recovery_signed_out(&provider_id)
                    .await
                    .unwrap()
                    .is_empty(),
                signed_out,
                "{observed_at_ms}"
            );
        }
        assert_eq!(pick(&store).await.as_deref(), Some("credential.account-a"));
    }

    /// Nothing resets a signed-out login on its own, so with no other
    /// account the attempt stops for a person instead of waiting.
    #[tokio::test]
    async fn a_native_sign_in_failure_without_another_account_stops_without_waiting() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("signed-out-alone.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            ProviderRecoveryPolicyPutV1 {
                continue_after_reset: true,
                ..only_the_source_account()
            },
        )
        .await;
        let record = prepare_native(
            &store,
            &AgentNativeTurnFailureV1 {
                limit_resets_at_ms: Some(10_000),
                ..failure(
                    AgentTurnFailureReasonV1::AuthenticationFailed,
                    "attention-3",
                )
            },
        )
        .await
        .unwrap();
        assert_eq!(record.target, None);
        assert_eq!(record.resume_at_ms, None);
        assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
    }

    /// The episode an attempt took in the listed terminal, if any.
    enum Taken<'a> {
        Moving(&'a str),
        Stopped(&'a str),
    }

    fn signed_out_switch(
        terminal_epoch: &str,
        taken: Option<Taken>,
    ) -> Vec<AgentSignedOutSwitchV1> {
        vec![AgentSignedOutSwitchV1 {
            agent_id: agent(),
            terminal_epoch: terminal_epoch.into(),
            moving_attention_id: match taken {
                Some(Taken::Moving(attention_id)) => Some(attention_id.into()),
                _ => None,
            },
            stopped_attention_id: match taken {
                Some(Taken::Stopped(attention_id)) => Some(attention_id.into()),
                _ => None,
            },
        }]
    }

    /// An Agent at its first sign-in has no conversation to move, so nothing
    /// promises a move beside the person's wait (#4102).
    #[tokio::test]
    async fn a_native_agent_without_a_conversation_is_promised_no_move() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("switches.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        for (generation, conversation) in [(2, None), (3, Some("conversation-1"))] {
            store
                .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
                    binding: SessionBindingRecordV1 {
                        binding_generation: generation,
                        provider_conversation_id: conversation.map(str::to_owned),
                        ..authority().binding
                    },
                    terminal_epoch: format!("terminal-epoch-{generation}"),
                    updated_at_ms: 100 + generation,
                    ..authority()
                })
                .await
                .unwrap();
            let promised = store.agent_signed_out_switches(300).await.unwrap();
            assert_eq!(promised.len(), usize::from(conversation.is_some()));
        }
    }

    /// The sign-out list promises a move before any attempt exists, names the
    /// episode the owner's attempt takes while it moves the Agent, and the
    /// episode an attempt stopped on, in the terminal it happened in.
    #[tokio::test]
    async fn a_native_agent_is_listed_while_recovery_would_move_its_sign_out() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("switches.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            signed_out_switch("terminal-epoch-1", None)
        );

        let sign_out = failure(
            AgentTurnFailureReasonV1::AuthenticationFailed,
            "attention-3",
        );
        let moving = prepare_native(&store, &sign_out).await.unwrap();
        // The owner took the episode: the list names it, so a client stops
        // waiting for it to be taken.
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            signed_out_switch("terminal-epoch-1", Some(Taken::Moving("attention-3")))
        );
        // The move's own runtime change owns the Agent; it stays listed.
        admit_manual_switch(&store).await;
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            signed_out_switch("terminal-epoch-1", Some(Taken::Moving("attention-3")))
        );

        // Once it stops, the runtime change is not its own: no promise.
        store
            .stop_agent_recovery(&moving.attempt_id, &AgentRecoveryStopV1::Exhausted)
            .await
            .unwrap();
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            Vec::new()
        );

        let settled = native_store(
            &root.path().join("settled.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let stopped = prepare_native(&settled, &sign_out).await.unwrap();
        settled
            .stop_agent_recovery(
                &stopped.attempt_id,
                &AgentRecoveryStopV1::Failed {
                    code: "agent_recovery_target_signed_out".into(),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            settled.agent_signed_out_switches(300).await.unwrap(),
            signed_out_switch("terminal-epoch-1", Some(Taken::Stopped("attention-3"))),
            "the stopped episode waits for a person; a later one is moved again"
        );
        // A later terminal makes the stopped episode history.
        settled
            .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
                binding: SessionBindingRecordV1 {
                    binding_generation: 2,
                    ..authority().binding
                },
                terminal_epoch: "terminal-epoch-2".into(),
                updated_at_ms: 400,
                ..authority()
            })
            .await
            .unwrap();
        assert_eq!(
            settled.agent_signed_out_switches(400).await.unwrap(),
            signed_out_switch("terminal-epoch-2", None)
        );
        // A delivered move stopped nothing.
        let moved = native_store(
            &root.path().join("moved.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let record = prepare_native(&moved, &sign_out).await.unwrap();
        deliver(&moved, &record.attempt_id).await;
        assert_eq!(
            moved.agent_signed_out_switches(300).await.unwrap(),
            signed_out_switch("terminal-epoch-1", None)
        );
    }

    /// No promise where the owner would not move a sign-out: switching off,
    /// no other login, a Chat Agent, or a runtime change it does not own.
    #[tokio::test]
    async fn a_sign_out_recovery_would_not_move_is_not_listed() {
        let root = TempDir::new().unwrap();
        let mut continue_only = policy();
        continue_only.enabled = false;
        continue_only.continue_after_reset = true;
        for (name, profile, policy) in [
            (
                "continue-only",
                AgentInteractionProfileV1::NativeCli,
                continue_only,
            ),
            (
                "alone",
                AgentInteractionProfileV1::NativeCli,
                only_the_source_account(),
            ),
            (
                "chat",
                AgentInteractionProfileV1::StructuredProtocol,
                policy(),
            ),
        ] {
            let store =
                native_store(&root.path().join(format!("{name}.sqlite")), profile, policy).await;
            assert_eq!(
                store.agent_signed_out_switches(300).await.unwrap(),
                Vec::new(),
                "{name}"
            );
        }
        let store = native_store(
            &root.path().join("transitioning.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        admit_manual_switch(&store).await;
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            Vec::new()
        );
    }

    /// Every window reads the sign-out list on a short timer, for every open
    /// terminal Agent. Whether an account is free to move to never depends on
    /// which Agents ran on it, so the list leaves their runtime history unread.
    #[tokio::test]
    async fn the_sign_out_list_reads_no_runtime_history() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("history.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        sqlx::query(
            "INSERT INTO agent_runtime_transitions (operation_id, idempotency_key, agent_id, \
             state, journal_revision, record_json, created_at_ms, updated_at_ms) \
             VALUES ('settled-switch', 'settled-switch', ?1, 'committed', 4, '{', 10, 20)",
        )
        .bind(agent().as_str())
        .execute(&store.pool)
        .await
        .unwrap();
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            signed_out_switch("terminal-epoch-1", None)
        );
    }

    /// The list promises only a move recovery would make. An Agent on an account
    /// the policy leaves out stays there, until a person turns recovery on for
    /// it, and again once they keep it on its account.
    #[tokio::test]
    async fn the_sign_out_list_follows_the_choice_made_for_an_agent() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("choice.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy_without_the_source(),
        )
        .await;
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            Vec::new()
        );
        store
            .put_agent_recovery_pin(&agent(), false, 210)
            .await
            .unwrap();
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            signed_out_switch("terminal-epoch-1", None)
        );
        store
            .put_agent_recovery_pin(&agent(), true, 220)
            .await
            .unwrap();
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            Vec::new()
        );
    }

    /// Recovery that was switched off again leaves its policy behind. Nothing
    /// reads that provider's Agents, here one with an unreadable selection, so
    /// none can keep the others' list from being answered.
    #[tokio::test]
    async fn the_sign_out_list_reads_no_agent_of_a_provider_recovery_is_off_for() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("switched-off.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            ProviderRecoveryPolicyPutV1 {
                enabled: false,
                ..policy()
            },
        )
        .await;
        sqlx::query("UPDATE agent_runtime_selections SET selection_json = '{'")
            .execute(&store.pool)
            .await
            .unwrap();
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            Vec::new()
        );
    }

    /// A close of the terminal Agent's runtime `source` that has not yet
    /// stopped it.
    async fn admit_close(
        store: &SqliteDomainStore,
        source: &AgentRuntimeSelectionV1,
        name: &str,
    ) -> AgentRuntimeCloseRecordV1 {
        store
            .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
                schema_version: 1,
                operation_id: OperationIdV1::new(name).unwrap(),
                idempotency_key: name.into(),
                source: source.clone(),
                source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: authority(),
                },
                stopped_transition: None,
                requested_at_ms: 300,
            })
            .await
            .unwrap()
    }

    async fn settle_close(
        store: &SqliteDomainStore,
        close: AgentRuntimeCloseRecordV1,
        advance: AgentRuntimeCloseAdvanceV1,
    ) {
        store
            .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
                schema_version: 1,
                operation_id: close.intent.operation_id,
                expected_journal_revision: close.journal_revision,
                advance,
                advanced_at_ms: 310,
            })
            .await
            .unwrap();
    }

    /// The Agents the native scan and the sign-out list visit, each with
    /// whether it has an unfinished attempt.
    async fn candidates(store: &SqliteDomainStore) -> Vec<(AgentIdV1, bool)> {
        store
            .agent_native_recovery_candidates(None, 128)
            .await
            .unwrap()
            .into_iter()
            .map(|candidate| (candidate.agent_id, candidate.unfinished_attempt))
            .collect()
    }

    /// The store keeps closed Agents and their checkpoints, so a scan that
    /// visited them would probe Hosts that are gone. Only the close of the
    /// Agent's current runtime counts.
    #[tokio::test]
    async fn a_closed_agent_is_no_native_recovery_candidate() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("closed.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let source = selection(AgentInteractionProfileV1::NativeCli);
        let retained = admit_close(&store, &source, "retained-close").await;
        assert_eq!(candidates(&store).await, Vec::new());
        // A close that could not stop the runtime leaves the Agent open.
        settle_close(
            &store,
            retained,
            AgentRuntimeCloseAdvanceV1::source_retained(None),
        )
        .await;
        assert_eq!(candidates(&store).await, vec![(agent(), false)]);

        let stopped = admit_close(&store, &source, "stopped-close").await;
        settle_close(&store, stopped, AgentRuntimeCloseAdvanceV1::Stopped).await;
        assert_eq!(candidates(&store).await, Vec::new());
        // The owner would prepare nothing for it either.
        let rate_limit = failure(AgentTurnFailureReasonV1::RateLimit, "attention-3");
        assert_eq!(prepare_native(&store, &rate_limit).await, None);

        // Resuming the Agent publishes a runtime that close does not cover.
        let resumed = AgentRuntimeSelectionV1 {
            revision: 2,
            selected_by_operation_id: Some(OperationIdV1::new("resume").unwrap()),
            updated_at_ms: 320,
            ..source.clone()
        };
        let mut connection = store.pool.acquire().await.unwrap();
        crate::agent_runtime_transition::update_selection(&mut connection, &source, &resumed)
            .await
            .unwrap();
        drop(connection);
        assert_eq!(candidates(&store).await, vec![(agent(), false)]);
    }

    /// The owner still has to settle an attempt that its Agent's close
    /// interrupted. After that nothing reads the Agent: here its settled
    /// attempt is unreadable, and the sign-out list still answers.
    #[tokio::test]
    async fn a_closed_agent_is_visited_only_until_its_attempt_settles() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("closed-unfinished.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let sign_out = failure(
            AgentTurnFailureReasonV1::AuthenticationFailed,
            "attention-3",
        );
        let moving = prepare_native(&store, &sign_out).await.unwrap();
        let source = selection(AgentInteractionProfileV1::NativeCli);
        let close = admit_close(&store, &source, "close").await;
        settle_close(&store, close, AgentRuntimeCloseAdvanceV1::Stopped).await;
        assert_eq!(candidates(&store).await, vec![(agent(), true)]);
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            signed_out_switch("terminal-epoch-1", Some(Taken::Moving("attention-3")))
        );

        store
            .stop_agent_recovery(&moving.attempt_id, &AgentRecoveryStopV1::Superseded)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE agent_recoveries SET record_json = '{\"nativeFailure\":{},\"stopped\":{}}'",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            Vec::new()
        );
        assert_eq!(candidates(&store).await, Vec::new());
    }

    /// An Agent of a provider without a recovery policy, in `profile`.
    async fn other_provider_agent(
        store: &SqliteDomainStore,
        name: &str,
        profile: AgentInteractionProfileV1,
    ) -> AgentIdV1 {
        let agent_id = AgentIdV1::new(name).unwrap();
        let provider_id = ProviderIdV1::new("provider.other").unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: provider_id.clone(),
                display_name: name.into(),
                created_at_ms: 3,
                updated_at_ms: 3,
            })
            .await
            .unwrap();
        store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                agent_id: agent_id.clone(),
                provider_id,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                ..selection(profile)
            })
            .await
            .unwrap();
        agent_id
    }

    /// The Agents the Host pass reads once a reader widens it, each with
    /// whether recovery lists it and whether it has an unfinished attempt.
    async fn terminal_agents(
        store: &SqliteDomainStore,
        after: Option<&AgentIdV1>,
    ) -> Vec<(AgentIdV1, bool, bool)> {
        store
            .agent_native_terminal_agents(after, 128)
            .await
            .unwrap()
            .into_iter()
            .map(|agent| {
                (
                    agent.agent_id,
                    agent.recovery_candidate,
                    agent.unfinished_attempt,
                )
            })
            .collect()
    }

    /// The wider list holds every open native terminal Agent, whatever its
    /// provider, and marks exactly the Agents recovery lists.
    #[tokio::test]
    async fn every_open_native_agent_is_listed_with_recovery_candidates_marked() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("terminal-agents.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let other =
            other_provider_agent(&store, "agent-2", AgentInteractionProfileV1::NativeCli).await;
        // A Chat Agent has no Host to read.
        other_provider_agent(
            &store,
            "agent-3",
            AgentInteractionProfileV1::StructuredProtocol,
        )
        .await;
        assert_eq!(candidates(&store).await, vec![(agent(), false)]);
        assert_eq!(
            terminal_agents(&store, None).await,
            vec![(agent(), true, false), (other.clone(), false, false)]
        );
        assert_eq!(
            terminal_agents(&store, Some(&agent())).await,
            vec![(other.clone(), false, false)]
        );

        // A policy that neither switches nor continues lists its provider's
        // Agents only in the wider list.
        let disabled = ProviderRecoveryPolicyPutV1 {
            expected_revision: 1,
            idempotency_key: "disable-recovery".into(),
            enabled: false,
            ..policy()
        };
        store
            .put_provider_recovery_policy(&disabled, 200)
            .await
            .unwrap();
        assert_eq!(candidates(&store).await, Vec::new());
        assert_eq!(
            terminal_agents(&store, None).await,
            vec![(agent(), false, false), (other, false, false)]
        );
    }

    /// A closed Agent leaves the wider list as it leaves recovery's: once
    /// recovery settled the attempt the close interrupted.
    #[tokio::test]
    async fn the_wider_list_leaves_out_closed_agents_as_recovery_does() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("terminal-agents-closed.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let other =
            other_provider_agent(&store, "agent-2", AgentInteractionProfileV1::NativeCli).await;
        let sign_out = failure(
            AgentTurnFailureReasonV1::AuthenticationFailed,
            "attention-3",
        );
        let moving = prepare_native(&store, &sign_out).await.unwrap();
        assert_eq!(
            terminal_agents(&store, None).await,
            vec![(agent(), true, true), (other.clone(), false, false)]
        );
        let source = selection(AgentInteractionProfileV1::NativeCli);
        let close = admit_close(&store, &source, "close").await;
        settle_close(&store, close, AgentRuntimeCloseAdvanceV1::Stopped).await;
        assert_eq!(
            terminal_agents(&store, None).await,
            vec![(agent(), true, true), (other.clone(), false, false)]
        );

        store
            .stop_agent_recovery(&moving.attempt_id, &AgentRecoveryStopV1::Superseded)
            .await
            .unwrap();
        assert_eq!(candidates(&store).await, Vec::new());
        assert_eq!(
            terminal_agents(&store, None).await,
            vec![(other, false, false)]
        );
    }

    /// The idle candidates leave out a stopped Agent, as recovery's
    /// candidates and the wider list do: its Host is no longer the runtime's.
    #[tokio::test]
    async fn the_idle_candidates_leave_out_stopped_agents() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("idle-stopped.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let idle = || store.agent_runtime_idle_candidates(None);
        assert_eq!(idle().await.unwrap(), vec![agent()]);
        let source = selection(AgentInteractionProfileV1::NativeCli);
        let close = admit_close(&store, &source, "close").await;
        assert_eq!(idle().await.unwrap(), Vec::<AgentIdV1>::new());
        settle_close(&store, close, AgentRuntimeCloseAdvanceV1::Stopped).await;
        assert_eq!(idle().await.unwrap(), Vec::<AgentIdV1>::new());
        assert_eq!(candidates(&store).await, Vec::new());
    }

    #[tokio::test]
    async fn native_failures_that_cannot_recover_write_no_attempt() {
        let root = TempDir::new().unwrap();
        let rate_limit = failure(AgentTurnFailureReasonV1::RateLimit, "attention-3");

        let store = native_store(
            &root.path().join("provider-error.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let provider_error = failure(AgentTurnFailureReasonV1::ProviderError, "attention-3");
        assert_eq!(prepare_native(&store, &provider_error).await, None);
        // An episode the checkpoint's Host generation did not see.
        let elsewhere = AgentNativeTurnFailureV1 {
            terminal_epoch: "terminal-epoch-2".into(),
            ..rate_limit.clone()
        };
        assert_eq!(prepare_native(&store, &elsewhere).await, None);
        // A failure from before recovery was enabled is not replayed.
        let earlier = AgentNativeTurnFailureV1 {
            observed_at_ms: 50,
            ..rate_limit.clone()
        };
        assert_eq!(prepare_native(&store, &earlier).await, None);
        assert_eq!(rows(&store, "1").await, 0);

        let mut disabled = policy();
        disabled.enabled = false;
        let store = native_store(
            &root.path().join("disabled.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            disabled,
        )
        .await;
        assert_eq!(prepare_native(&store, &rate_limit).await, None);
        assert_eq!(rows(&store, "1").await, 0);

        let store = native_store(
            &root.path().join("structured.sqlite"),
            AgentInteractionProfileV1::StructuredProtocol,
            policy(),
        )
        .await;
        assert_eq!(prepare_native(&store, &rate_limit).await, None);
        assert_eq!(rows(&store, "1").await, 0);

        // A runtime change already in flight owns the Agent.
        let store = native_store(
            &root.path().join("transitioning.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        admit_manual_switch(&store).await;
        assert_eq!(prepare_native(&store, &rate_limit).await, None);
        assert_eq!(rows(&store, "1").await, 0);
    }

    /// A limit the turn stopped at then, which lasts five hours.
    fn stopped_at(stopped_at_ms: i64) -> Option<AgentGoOnWindowV1> {
        Some(AgentGoOnWindowV1 {
            stopped_at_ms,
            limit_ends_at_ms: 5 * 60 * 60 * 1000,
        })
    }

    fn allowed_elsewhere() -> Vec<ProviderRecoveryAccountV1> {
        going_on(policy()).go_on_with.unwrap()
    }

    /// With both switches off, a terminal Agent goes on elsewhere by the
    /// terminals' own list alone (#2857): at a limit, and only one it stopped
    /// at since that list was allowed, whenever that is observed.
    #[tokio::test]
    async fn a_terminal_goes_on_elsewhere_by_its_own_list_from_its_own_start() {
        let limit = AgentTurnFailureReasonV1::UsageLimit;
        let signed_out = AgentTurnFailureReasonV1::AuthenticationFailed;
        // The policy is saved at 100, the failure observed at 200.
        let over = Some(AgentGoOnWindowV1 {
            stopped_at_ms: 150,
            limit_ends_at_ms: 200,
        });
        for (name, chats, terminals, reason, go_on_window, moves) in [
            ("allowed", false, true, limit, stopped_at(150), true),
            ("chats", true, false, limit, stopped_at(150), false),
            (
                "signed-out",
                false,
                true,
                signed_out,
                stopped_at(150),
                false,
            ),
            ("earlier", false, true, limit, stopped_at(99), false),
            ("unknown", false, true, limit, None, false),
            ("over", false, true, limit, over, false),
        ] {
            let root = TempDir::new().unwrap();
            let store = native_store(
                &root.path().join("store.sqlite"),
                AgentInteractionProfileV1::NativeCli,
                ProviderRecoveryPolicyPutV1 {
                    enabled: false,
                    accounts: Vec::new(),
                    go_on_with: chats.then(allowed_elsewhere),
                    terminals_go_on_with: terminals.then(allowed_elsewhere),
                    ..policy()
                },
            )
            .await;
            let candidates = store.agent_native_recovery_candidates(None, 10).await;
            assert_eq!(candidates.unwrap().len(), usize::from(terminals), "{name}");
            let native = AgentNativeTurnFailureV1 {
                go_on_window,
                ..failure(reason, "attention-3")
            };
            let attempt = prepare_native(&store, &native).await;
            assert_eq!(attempt.is_some(), moves, "{name}");
            let target = attempt.and_then(|attempt| attempt.target);
            assert_eq!(
                target.map(|target| target.profile.provider_id),
                moves.then(other_provider),
                "{name}"
            );
        }
    }

    /// Terminals allowed long after Chats: one that stopped in between stays
    /// on its own provider and waits for its reset, and no other start moves.
    #[tokio::test]
    async fn a_terminal_that_stopped_before_terminals_were_allowed_stays() {
        let root = TempDir::new().unwrap();
        let chats = ProviderRecoveryPolicyPutV1 {
            enabled: false,
            continue_after_reset: true,
            go_on_with: Some(allowed_elsewhere()),
            ..only_the_source_account()
        };
        let store = native_store(
            &root.path().join("store.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            chats.clone(),
        )
        .await;
        let both = store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    expected_revision: 1,
                    idempotency_key: "terminals-too".into(),
                    terminals_go_on_with: Some(allowed_elsewhere()),
                    ..chats
                },
                180,
            )
            .await
            .unwrap();
        assert_eq!(both.activated_at_ms, Some(100));
        assert_eq!(both.terminals_go_on_since_ms, Some(180));
        let at = |stopped_at_ms, attention: &str| AgentNativeTurnFailureV1 {
            go_on_window: stopped_at(stopped_at_ms),
            limit_resets_at_ms: Some(5 * 60 * 60 * 1000),
            ..failure(AgentTurnFailureReasonV1::UsageLimit, attention)
        };
        let earlier = prepare_native(&store, &at(150, "attention-3"))
            .await
            .unwrap();
        assert_eq!(earlier.target, None);
        assert!(earlier.resume_at_ms.is_some());
        store
            .stop_agent_recovery(&earlier.attempt_id, &AgentRecoveryStopV1::Exhausted)
            .await
            .unwrap();
        let later = prepare_native(&store, &at(190, "attention-4"))
            .await
            .unwrap();
        assert_eq!(later.target.unwrap().profile.provider_id, other_provider());
    }

    /// A move that waited until the limit had reset is none any more: the
    /// Agent goes on with its own provider.
    #[tokio::test]
    async fn a_terminal_stays_once_its_limit_has_reset() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("store.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            ProviderRecoveryPolicyPutV1 {
                enabled: false,
                continue_after_reset: true,
                terminals_go_on_with: Some(allowed_elsewhere()),
                ..only_the_source_account()
            },
        )
        .await;
        let resets_at_ms = 60 * 60 * 1000;
        let native = AgentNativeTurnFailureV1 {
            go_on_window: Some(AgentGoOnWindowV1 {
                stopped_at_ms: 150,
                limit_ends_at_ms: resets_at_ms,
            }),
            limit_resets_at_ms: Some(resets_at_ms),
            ..failure(AgentTurnFailureReasonV1::UsageLimit, "attention-3")
        };
        let attempt = prepare_native(&store, &native).await.unwrap();
        assert!(attempt.target.is_some());
        let look_again = async |at_ms, kept_for_text, limit_over| {
            store
                .reselect_agent_recovery_target(
                    &attempt.attempt_id,
                    &AgentRecoverySetAsideV1 {
                        kept_for_text,
                        limit_over,
                        ..AgentRecoverySetAsideV1::default()
                    },
                    &[],
                    None,
                    at_ms,
                    None,
                )
                .await
                .unwrap()
        };
        let look = async |at_ms| look_again(at_ms, false, false).await;
        let same = look(resets_at_ms - 2).await;
        assert!(same.other_provider().is_some());
        // Kept for text typed just before the stop: the same account, by a
        // runtime transition of its own.
        let kept = look_again(resets_at_ms - 2, true, false).await;
        assert_eq!(kept.target(), same.target());
        assert_eq!(kept.unusable_targets(), same.unusable_targets());
        let (first, next) = (same.runtime_operation_id(), kept.runtime_operation_id());
        assert_ne!(first, next);
        assert!(kept.owns_runtime_operation(&first.unwrap()));
        assert!(kept.owns_runtime_operation(&next.unwrap()));
        // A newer reading says that it ended before the time known at the stop.
        let over = look_again(resets_at_ms - 1, false, true).await;
        assert!(over.target().is_none() && over.stopped().is_none());
        // Its own provider goes on from then, within the usual spread.
        let resume_at_ms = over.resume_at_ms().unwrap();
        assert!(resume_at_ms >= resets_at_ms - 1);
        let AgentRecoveryAttemptV1::Native(over) = over else {
            panic!("a terminal's attempt")
        };
        assert_eq!(
            over.native_failure.limit_resets_at_ms,
            Some(resets_at_ms - 1)
        );
    }

    #[tokio::test]
    async fn a_native_limit_without_another_account_is_saved_exhausted() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("exhausted.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            only_the_source_account(),
        )
        .await;
        let native = failure(AgentTurnFailureReasonV1::UsageLimit, "attention-3");
        let record = prepare_native(&store, &native).await.unwrap();
        assert_eq!(record.target, None);
        assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
        assert_eq!(prepare_native(&store, &native).await, Some(record));
        // A recorded reset waits only when continuing after a reset is on.
        let record = prepare_native(&store, &reset_failure("attention-4", 10_000))
            .await
            .unwrap();
        assert_eq!(record.resume_at_ms, None);
        assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
        assert!(
            serde_json::to_value(&record)
                .unwrap()
                .get("resumeAtMs")
                .is_none(),
            "a record that does not wait keeps its stored shape"
        );
    }

    async fn prepare_passing_fault(
        store: &SqliteDomainStore,
        attention: &str,
        observed_at_ms: i64,
        last_turn_finished_at_ms: Option<i64>,
    ) -> AgentNativeRecoveryRecordV1 {
        let failure = AgentNativeTurnFailureV1 {
            observed_at_ms,
            ..failure(AgentTurnFailureReasonV1::ProviderError, attention)
        };
        prepare_observed(
            store,
            AgentNativeFailureObservationV1 {
                failure: &failure,
                last_turn_finished_at_ms,
                passes: true,
            },
        )
        .await
        .unwrap()
    }

    /// A Host with a cron job scheduled counts no turn as completed; the
    /// conversation's records still say that one finished between two faults.
    #[tokio::test]
    async fn a_finished_turn_ends_the_row_of_passing_faults() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("faults.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            continue_policy(),
        )
        .await;
        let first = prepare_passing_fault(&store, "cut-1", 1_000, None).await;
        let resumed_at_ms = first.resume_at_ms.unwrap();
        assert!((16_000..=26_000).contains(&resumed_at_ms), "{first:?}");
        deliver(&store, &first.attempt_id).await;
        let second = prepare_passing_fault(&store, "cut-2", 100_000, Some(resumed_at_ms)).await;
        let resumed_at_ms = second.resume_at_ms.unwrap();
        assert!((160_000..=170_000).contains(&resumed_at_ms), "{second:?}");
        deliver(&store, &second.attempt_id).await;
        let after_finished =
            prepare_passing_fault(&store, "cut-3", 300_000, Some(resumed_at_ms + 1)).await;
        let resumed_at_ms = after_finished.resume_at_ms.unwrap();
        assert!(
            (315_000..=325_000).contains(&resumed_at_ms),
            "{after_finished:?}"
        );
    }

    /// No attempt is ever deleted: only an error the Agent's own terminal can
    /// still show is listed.
    #[tokio::test]
    async fn a_settled_fault_is_listed_while_its_agent_has_that_terminal() {
        let root = TempDir::new().unwrap();
        for closes in [true, false] {
            let store = native_store(
                &root.path().join(format!("settled-{closes}.sqlite")),
                AgentInteractionProfileV1::NativeCli,
                continue_policy(),
            )
            .await;
            let fault = prepare_passing_fault(&store, "cut-1", 1_000, None).await;
            assert_eq!(store.settled_passing_faults().await.unwrap(), Vec::new());
            assert!(
                store
                    .settle_passing_fault(&agent(), &fault.attempt_id, false, 2_000)
                    .await
                    .unwrap()
            );
            let listed = store.settled_passing_faults().await.unwrap();
            assert_eq!(listed.len(), 1, "left stopped in its living terminal");
            assert_eq!(listed[0].attempt_id(), fault.attempt_id);
            if closes {
                let source = selection(AgentInteractionProfileV1::NativeCli);
                let close = admit_close(&store, &source, "stopped-close").await;
                assert_eq!(store.settled_passing_faults().await.unwrap(), listed);
                settle_close(&store, close, AgentRuntimeCloseAdvanceV1::Stopped).await;
            } else {
                store
                    .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
                        binding: SessionBindingRecordV1 {
                            binding_generation: 2,
                            ..authority().binding
                        },
                        terminal_epoch: "terminal-epoch-2".into(),
                        updated_at_ms: 3_000,
                        ..authority()
                    })
                    .await
                    .unwrap();
            }
            assert_eq!(store.settled_passing_faults().await.unwrap(), Vec::new());
        }
    }

    /// Going on after a passing fault waited for no reset: a limit the same
    /// turn meets then still has its one wait.
    #[tokio::test]
    async fn a_limit_after_a_passing_fault_still_waits_for_its_reset() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("fault-then-limit.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            continue_policy(),
        )
        .await;
        let fault = prepare_passing_fault(&store, "cut-1", 1_000, None).await;
        deliver(&store, &fault.attempt_id).await;
        let limited = prepare_native(&store, &reset_failure("attention-4", 400_000))
            .await
            .unwrap();
        assert_eq!(limited.stopped, None);
        assert!(limited.resume_at_ms.is_some_and(|at| at > 400_000));
    }

    #[tokio::test]
    async fn a_native_limit_with_a_recorded_reset_waits_once_in_its_terminal() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("native-reset.sqlite");
        // Continuing after a reset alone recovers a single account and arms
        // the Host scanner.
        let store = native_store(
            &path,
            AgentInteractionProfileV1::NativeCli,
            continue_policy(),
        )
        .await;
        let candidate = |unfinished_attempt| {
            vec![crate::NativeRecoveryCandidateV1 {
                agent_id: agent(),
                provider_id: interaction_binding().provider_id,
                unfinished_attempt,
                recovers: true,
                reads_quota_groups: false,
            }]
        };
        assert_eq!(
            store
                .agent_native_recovery_candidates(None, 128)
                .await
                .unwrap(),
            candidate(false)
        );
        let native = reset_failure("attention-3", 10_000);
        let record = prepare_native(&store, &native).await.unwrap();
        assert_eq!(record.target, None);
        assert_eq!(record.stopped, None);
        assert_eq!(record.native_failure, native);
        let resume_at_ms = record.resume_at_ms.unwrap();
        assert!((70_000..=190_000).contains(&resume_at_ms), "{resume_at_ms}");
        // The wait is unfinished work: it survives a restart, and the
        // scanner and the continuation loop keep waking it.
        store.close().await;
        let store = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            prepare_native(&store, &native).await.as_ref(),
            Some(&record)
        );
        assert_eq!(
            store
                .agent_native_recovery_candidates(None, 128)
                .await
                .unwrap(),
            candidate(true)
        );
        assert!(
            store
                .agents_with_recovery()
                .await
                .unwrap()
                .contains(&agent())
        );
        // Clients list the terminal's wait the same way as a Chat agent's.
        let wait = dure_app::AgentRecoveryWaitV1 {
            agent_id: agent(),
            attempt_id: record.attempt_id.clone(),
            resume_at_ms,
            repairs_passing_fault: false,
            fault_cause: None,
            native_failure: Some(record.native_failure.clone()),
        };
        assert_eq!(store.agent_recovery_waits().await.unwrap(), vec![wait]);
        deliver(&store, &record.attempt_id).await;
        // Once its prompt is typed, the terminal no longer waits.
        assert_eq!(store.agent_recovery_waits().await.unwrap(), Vec::new());

        // Still limited: the continued turn fails again before any turn
        // completes, so recovery stops for a person instead of waiting
        // a second time. An unknown count is no proof of a completed turn.
        for (attention, turn_completed_count) in [("attention-4", Some(3)), ("attention-5", None)] {
            let again = prepare_native(
                &store,
                &AgentNativeTurnFailureV1 {
                    turn_completed_count,
                    ..reset_failure(attention, 400_000)
                },
            )
            .await
            .unwrap();
            assert_ne!(again.attempt_id, record.attempt_id);
            assert_eq!(again.resume_at_ms, None, "{attention}");
            assert_eq!(again.stopped, Some(AgentRecoveryStopV1::Exhausted));
        }

        // Nor is a turn the conversation finished before the wait ended.
        let earlier = prepare_observed(
            &store,
            AgentNativeFailureObservationV1 {
                failure: &reset_failure("attention-6", 400_000),
                last_turn_finished_at_ms: Some(resume_at_ms),
                passes: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(earlier.stopped, Some(AgentRecoveryStopV1::Exhausted));

        // One it finished since ends the chain, though the Host, with a cron
        // job still scheduled, counted none: the next limit waits.
        let after_finished = prepare_observed(
            &store,
            AgentNativeFailureObservationV1 {
                failure: &reset_failure("attention-7", 400_000),
                last_turn_finished_at_ms: Some(resume_at_ms + 1),
                passes: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(after_finished.stopped, None);
        assert!(after_finished.resume_at_ms.is_some_and(|at| at > 400_000));
        store
            .stop_agent_recovery(&after_finished.attempt_id, &AgentRecoveryStopV1::Superseded)
            .await
            .unwrap();

        // So does a turn the Host counted.
        let later = prepare_native(
            &store,
            &AgentNativeTurnFailureV1 {
                turn_completed_count: Some(4),
                ..reset_failure("attention-8", 400_000)
            },
        )
        .await
        .unwrap();
        assert_eq!(later.stopped, None);
        assert!(later.resume_at_ms.is_some_and(|at| at > 400_000));
        // An Exhausted attempt never lists; the new wait does.
        assert_eq!(
            store
                .agent_recovery_waits()
                .await
                .unwrap()
                .into_iter()
                .map(|wait| wait.attempt_id)
                .collect::<Vec<_>>(),
            vec![later.attempt_id]
        );
    }

    #[tokio::test]
    async fn only_a_continued_wait_counts_and_only_a_plausible_reset_waits() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("native-reset-rules.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            continue_policy(),
        )
        .await;
        // A wait a person took over never typed anything: it is no wait.
        let first = prepare_native(&store, &reset_failure("attention-3", 10_000))
            .await
            .unwrap();
        store
            .stop_agent_recovery(&first.attempt_id, &AgentRecoveryStopV1::Superseded)
            .await
            .unwrap();
        let next = prepare_native(&store, &reset_failure("attention-4", 20_000))
            .await
            .unwrap();
        assert!(next.resume_at_ms.is_some_and(|at| at > 20_000));
        store
            .stop_agent_recovery(&next.attempt_id, &AgentRecoveryStopV1::Superseded)
            .await
            .unwrap();
        // A reset before the failure, or more than eight days (past the
        // longest provider window) after it, is not one the provider could
        // have reported for it.
        let past_the_longest_window = 200 + 8 * 24 * 60 * 60 * 1000 + 1;
        for (attention, reset) in [
            ("attention-5", 200),
            ("attention-6", past_the_longest_window),
        ] {
            let record = prepare_native(&store, &reset_failure(attention, reset))
                .await
                .unwrap();
            assert_eq!(record.resume_at_ms, None, "{attention}");
            assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
        }

        // An account to switch to wins over waiting.
        let store = native_store(
            &root.path().join("native-switch-first.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            ProviderRecoveryPolicyPutV1 {
                continue_after_reset: true,
                ..policy()
            },
        )
        .await;
        let record = prepare_native(&store, &reset_failure("attention-3", 10_000))
            .await
            .unwrap();
        assert!(record.target.is_some());
        assert_eq!(record.resume_at_ms, None);
    }

    #[tokio::test]
    async fn a_native_switch_with_every_login_set_aside_waits_for_the_reset() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("native-set-aside-wait.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            ProviderRecoveryPolicyPutV1 {
                continue_after_reset: true,
                ..policy()
            },
        )
        .await;
        let profiles = policy().accounts;
        let record = prepare_native(&store, &reset_failure("attention-3", 10_000))
            .await
            .unwrap();
        assert_eq!(record.target.as_ref().unwrap().profile, profiles[1].profile);
        let mut attempt = AgentRecoveryAttemptV1::Native(Box::new(record.clone()));
        for profile in [&profiles[1].profile, &profiles[2].profile] {
            attempt = store
                .reselect_agent_recovery_target(
                    &record.attempt_id,
                    &unusable([profile.clone()]),
                    &[],
                    Some("agent_recovery_target_signed_out"),
                    300,
                    None,
                )
                .await
                .unwrap();
        }
        let AgentRecoveryAttemptV1::Native(waiting) = attempt else {
            panic!("a native attempt stays native");
        };
        assert_eq!(waiting.target, None);
        assert_eq!(waiting.stopped, None);
        assert_eq!(waiting.unusable_targets.len(), 2);
        let resume_at_ms = waiting.resume_at_ms.unwrap();
        assert!((70_000..=190_000).contains(&resume_at_ms), "{resume_at_ms}");
        // The wait resumes as the terminal's unfinished attempt.
        assert_eq!(
            prepare_native(&store, &reset_failure("attention-3", 10_000)).await,
            Some(*waiting.clone())
        );
        deliver(&store, &record.attempt_id).await;
        // Still limited after the wait: the next limit stops for a person.
        // Once the conversation finished a turn since, it waits (#3611).
        for (attention, last_turn_finished_at_ms, waits) in [
            ("attention-4", None, false),
            ("attention-5", Some(resume_at_ms + 1), true),
        ] {
            let again = prepare_native(&store, &reset_failure(attention, 400_000))
                .await
                .unwrap();
            assert!(again.target.is_some());
            let mut again_attempt = AgentRecoveryAttemptV1::Native(Box::new(again.clone()));
            for profile in [&profiles[1].profile, &profiles[2].profile] {
                again_attempt = store
                    .reselect_agent_recovery_target(
                        &again.attempt_id,
                        &unusable([profile.clone()]),
                        &[],
                        Some("agent_recovery_target_signed_out"),
                        300,
                        last_turn_finished_at_ms,
                    )
                    .await
                    .unwrap();
            }
            assert_eq!(again_attempt.resume_at_ms().is_some(), waits);
            assert_eq!(
                again_attempt.stopped(),
                (!waits)
                    .then(|| AgentRecoveryStopV1::Failed {
                        code: "agent_recovery_target_signed_out".into()
                    })
                    .as_ref()
            );
        }
    }

    /// The list names two other accounts, and neither an expired sign-in nor
    /// a limit moves the Agent to one.
    #[tokio::test]
    async fn an_unlisted_native_source_waits_for_the_reset_instead_of_moving() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("native-unlisted.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            ProviderRecoveryPolicyPutV1 {
                continue_after_reset: true,
                ..policy_without_the_source()
            },
        )
        .await;
        let signed_out = failure(
            AgentTurnFailureReasonV1::AuthenticationFailed,
            "attention-3",
        );
        let record = prepare_native(&store, &signed_out).await.unwrap();
        assert_eq!(record.target, None);
        assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));

        let record = prepare_native(&store, &reset_failure("attention-4", 10_000))
            .await
            .unwrap();
        assert_eq!(record.target, None);
        assert_eq!(record.held(), Some(dure_app::AgentRecoveryHoldV1::Unlisted));
        assert_eq!(record.stopped, None);
        let resume_at_ms = record.resume_at_ms.unwrap();
        assert!((70_000..=190_000).contains(&resume_at_ms), "{resume_at_ms}");
    }

    #[tokio::test]
    async fn a_native_source_taken_off_the_list_before_its_move_stays() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("native-delisted.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let limit = failure(AgentTurnFailureReasonV1::UsageLimit, "attention-3");
        let record = prepare_native(&store, &limit).await.unwrap();
        assert!(record.target.is_some());
        store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    expected_revision: 1,
                    idempotency_key: "leave-the-source-out".into(),
                    ..policy_without_the_source()
                },
                250,
            )
            .await
            .unwrap();
        let attempt = store
            .reselect_agent_recovery_target(
                &record.attempt_id,
                &AgentRecoverySetAsideV1::default(),
                &[],
                None,
                300,
                None,
            )
            .await
            .unwrap();
        assert_eq!(attempt.target(), None);
        assert_eq!(
            attempt.held(),
            Some(dure_app::AgentRecoveryHoldV1::Unlisted)
        );
    }

    /// A login of Claude's, whose account folders the shared fixture's provider
    /// cannot name. `work` is another ID of account A's login.
    /// `policy` for agy, whose quotas are per group of models (#1925).
    fn antigravity_policy(policy: ProviderRecoveryPolicyPutV1) -> ProviderRecoveryPolicyPutV1 {
        let provider_id = ProviderIdV1::new("antigravity").unwrap();
        ProviderRecoveryPolicyPutV1 {
            provider_id: provider_id.clone(),
            accounts: policy
                .accounts
                .into_iter()
                .map(|mut account| {
                    account.profile.provider_id = provider_id.clone();
                    account
                })
                .collect(),
            ..policy
        }
    }

    /// `native_store` for an agy terminal Agent on account A, with `policy`
    /// for agy when there is one.
    async fn antigravity_store(
        path: &std::path::Path,
        policy: Option<ProviderRecoveryPolicyPutV1>,
    ) -> SqliteDomainStore {
        let provider_id = ProviderIdV1::new("antigravity").unwrap();
        let store = provision_with_binding(
            path,
            dure_app::AgentInteractionBindingV1 {
                provider_id: provider_id.clone(),
                ..interaction_binding()
            },
        )
        .await;
        store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                provider_id,
                ..selection(AgentInteractionProfileV1::NativeCli)
            })
            .await
            .unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(&authority())
            .await
            .unwrap();
        if let Some(policy) = policy {
            store
                .put_provider_recovery_policy(&antigravity_policy(policy), 100)
                .await
                .unwrap();
        }
        store
    }

    /// An agy limit never picks another account by itself, since no reading
    /// ranks its accounts: it waits for the reset on its own account, and the
    /// sign-out list promises no move either.
    #[tokio::test]
    async fn a_provider_without_an_account_pool_waits_for_the_reset_on_its_account() {
        let root = TempDir::new().unwrap();
        let store = antigravity_store(
            &root.path().join("agy-wait.sqlite"),
            Some(ProviderRecoveryPolicyPutV1 {
                continue_after_reset: true,
                ..policy()
            }),
        )
        .await;
        // The same record a typed limit writes: an older backend reads it.
        let native = reset_failure("attention-3", 10_000);
        let record = prepare_native(&store, &native).await.unwrap();
        assert_eq!(record.target, None);
        assert_eq!(record.stopped, None);
        assert_eq!(record.held(), None);
        assert_eq!(record.native_failure, native);
        let resume_at_ms = record.resume_at_ms.unwrap();
        assert!((70_000..=190_000).contains(&resume_at_ms), "{resume_at_ms}");
        // Selecting again never finds it an account either.
        let again = store
            .reselect_agent_recovery_target(
                &record.attempt_id,
                &AgentRecoverySetAsideV1::default(),
                &[],
                None,
                300,
                None,
            )
            .await
            .unwrap();
        assert_eq!(again.target(), None);
        assert_eq!(again.resume_at_ms(), Some(resume_at_ms));
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            Vec::<AgentSignedOutSwitchV1>::new()
        );
        assert_eq!(
            store.agent_recovery_waits().await.unwrap(),
            vec![dure_app::AgentRecoveryWaitV1 {
                agent_id: agent(),
                attempt_id: record.attempt_id.clone(),
                resume_at_ms,
                repairs_passing_fault: false,
                fault_cause: None,
                native_failure: Some(record.native_failure.clone()),
            }]
        );

        // With switching on and continuing off, the limit stops for a person.
        let root = TempDir::new().unwrap();
        let store = antigravity_store(&root.path().join("agy-stop.sqlite"), Some(policy())).await;
        let record = prepare_native(&store, &native).await.unwrap();
        assert_eq!(record.target, None);
        assert_eq!(record.resume_at_ms, None);
        assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
    }

    /// The Host pass reads an agy Agent whatever its provider's policy, so
    /// its group's limit is known with recovery off too; it is marked as one
    /// whose provider reports quotas per group of models.
    #[tokio::test]
    async fn an_agent_whose_provider_reports_quota_groups_is_read_with_recovery_off() {
        let root = TempDir::new().unwrap();
        let store = antigravity_store(&root.path().join("agy-listed.sqlite"), None).await;
        let listed = vec![crate::NativeRecoveryCandidateV1 {
            agent_id: agent(),
            provider_id: dure_app::ProviderIdV1::new("antigravity").unwrap(),
            unfinished_attempt: false,
            recovers: false,
            reads_quota_groups: true,
        }];
        assert_eq!(
            store
                .agent_native_recovery_candidates(None, 128)
                .await
                .unwrap(),
            listed
        );
        let wider = store.agent_native_terminal_agents(None, 128).await.unwrap();
        assert_eq!(wider.len(), 1);
        // Listed for its quota groups alone, not for a recovery policy.
        assert!(!wider[0].recovery_candidate && wider[0].reads_quota_groups);
        // With recovery on for agy, it is listed for that policy too.
        store
            .put_provider_recovery_policy(&antigravity_policy(continue_policy()), 100)
            .await
            .unwrap();
        let candidates = store
            .agent_native_recovery_candidates(None, 128)
            .await
            .unwrap();
        assert!(candidates[0].recovers && candidates[0].reads_quota_groups);
        // Another provider's Agent is read for recovery only under a policy.
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("other-listed.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let candidates = store
            .agent_native_recovery_candidates(None, 128)
            .await
            .unwrap();
        assert!(candidates[0].recovers && !candidates[0].reads_quota_groups);
    }

    fn claude_login(reference: &str) -> ProviderCredentialProfileV1 {
        ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: dure_app::ProviderIdV1::new("claude").unwrap(),
            reference_id: reference.into(),
            credential_generation: match reference {
                "credential.account-a" | "work" => "credential-generation-7",
                "credential.account-b" => "credential-generation-8",
                other => panic!("no login {other}"),
            }
            .into(),
        }
    }

    fn claude_policy(references: &[&str]) -> ProviderRecoveryPolicyPutV1 {
        ProviderRecoveryPolicyPutV1 {
            provider_id: claude_login("work").provider_id,
            accounts: references
                .iter()
                .map(|reference| ProviderRecoveryAccountV1 {
                    profile: claude_login(reference),
                    name: (*reference).into(),
                })
                .collect(),
            ..policy()
        }
    }

    /// A terminal Agent whose selection carries the ID of account A alone, as
    /// its first one does. Only the registered account tells which other ID
    /// names its login.
    async fn native_store_without_a_generation(
        path: &std::path::Path,
        policy: ProviderRecoveryPolicyPutV1,
    ) -> SqliteDomainStore {
        let provider_id = policy.provider_id.clone();
        let store = super::super::provision_with_binding(
            path,
            AgentInteractionBindingV1 {
                provider_id: provider_id.clone(),
                ..interaction_binding()
            },
        )
        .await;
        for reference in ["credential.account-a", "work"] {
            store
                .register_provider_credential_profile(
                    None,
                    &ProviderCredentialProfileRegistrationV1 {
                        profile_directory_name: ProviderCredentialProfileDirectoryNameV1::new(
                            &provider_id,
                            "claude-work",
                        )
                        .unwrap(),
                        profile: claude_login(reference),
                        profile_device: 10,
                        profile_inode: 20,
                    },
                )
                .await
                .unwrap();
        }
        store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                provider_id,
                execution_profile: dure_app::AgentExecutionProfileV1::CredentialReference {
                    reference_id: "credential.account-a".into(),
                    credential_generation: None,
                },
                ..selection(AgentInteractionProfileV1::NativeCli)
            })
            .await
            .unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(&authority())
            .await
            .unwrap();
        store
            .put_provider_recovery_policy(&policy, 100)
            .await
            .unwrap();
        store
    }

    #[tokio::test]
    async fn a_native_source_without_a_generation_shares_by_its_registered_login() {
        let root = TempDir::new().unwrap();
        let store = native_store_without_a_generation(
            &root.path().join("native-alias.sqlite"),
            claude_policy(&["credential.account-b", "work"]),
        )
        .await;
        assert_eq!(store.agent_recovery_kept(&agent()).await.unwrap(), None);
        assert!(store.agent_recovery_kept_agents().await.unwrap().is_empty());
        let limit = failure(AgentTurnFailureReasonV1::UsageLimit, "attention-3");
        let record = prepare_native(&store, &limit).await.unwrap();
        assert!(!record.unlisted);
        assert!(record.target.is_some());

        store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    expected_revision: 1,
                    idempotency_key: "leave-the-login-out".into(),
                    ..claude_policy(&["credential.account-b"])
                },
                250,
            )
            .await
            .unwrap();
        assert_eq!(
            store.agent_recovery_kept(&agent()).await.unwrap(),
            Some(dure_app::AgentRecoveryHoldV1::Unlisted)
        );
        assert_eq!(
            store.agent_recovery_kept_agents().await.unwrap(),
            vec![agent()]
        );
    }

    /// A list that names only the Agent's own login, by its other ID, has no
    /// account to move to, so a sign-out is not promised a move either (#1701).
    #[tokio::test]
    async fn a_native_source_without_a_generation_never_moves_to_its_own_login() {
        let root = TempDir::new().unwrap();
        let store = native_store_without_a_generation(
            &root.path().join("own-login.sqlite"),
            claude_policy(&["work"]),
        )
        .await;
        assert_eq!(
            store.agent_signed_out_switches(300).await.unwrap(),
            Vec::new()
        );
        let limit = failure(AgentTurnFailureReasonV1::UsageLimit, "attention-3");
        let record = prepare_native(&store, &limit).await.unwrap();
        assert_eq!(record.target, None);
        assert_eq!(record.held(), None);
        assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
    }

    /// With its first target set aside, an attempt chooses again among the
    /// other logins only.
    #[tokio::test]
    async fn a_native_source_without_a_generation_is_not_chosen_again_later() {
        let root = TempDir::new().unwrap();
        let store = native_store_without_a_generation(
            &root.path().join("own-login-later.sqlite"),
            claude_policy(&["work", "credential.account-b"]),
        )
        .await;
        let limit = failure(AgentTurnFailureReasonV1::UsageLimit, "attention-3");
        let record = prepare_native(&store, &limit).await.unwrap();
        assert_eq!(
            record.target.map(|target| target.profile),
            Some(claude_login("credential.account-b"))
        );
        let attempt = store
            .reselect_agent_recovery_target(
                &record.attempt_id,
                &unusable([claude_login("credential.account-b")]),
                &[],
                None,
                300,
                None,
            )
            .await
            .unwrap();
        assert_eq!(attempt.target(), None);
        // No login is left; the list does name the Agent's own.
        assert_eq!(attempt.held(), None);
        assert_eq!(attempt.stopped(), Some(&AgentRecoveryStopV1::Exhausted));
        // The attempt still names the account as the Agent's selection does.
        assert_eq!(
            attempt.source_execution_profile(),
            &store
                .agent_runtime_selection(&agent())
                .await
                .unwrap()
                .unwrap()
                .execution_profile
        );
    }

    /// What an Agent finds out about its login counts under every ID of it: no
    /// other Agent moves there, until a reading under any of them shows it can
    /// be used again.
    #[tokio::test]
    async fn a_native_source_without_a_generation_reports_its_registered_login() {
        for reason in [
            AgentTurnFailureReasonV1::UsageLimit,
            AgentTurnFailureReasonV1::AuthenticationFailed,
        ] {
            let root = TempDir::new().unwrap();
            let policy = claude_policy(&["work", "credential.account-b"]);
            let store = native_store_without_a_generation(
                &root.path().join("report.sqlite"),
                policy.clone(),
            )
            .await;
            let offered_from_b = async || {
                let mut connection = store.pool.acquire().await.unwrap();
                crate::provider_recovery_usage::select_on(
                    &mut connection,
                    &policy.accounts,
                    &login(&policy.accounts[1].execution_profile()),
                    &[],
                    300,
                )
                .await
                .unwrap()
                .map(|account| account.profile.reference_id)
            };
            let signed_out = async || {
                store
                    .provider_recovery_signed_out(&policy.provider_id)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|report| (report.profile, report.signed_out_at_ms))
                    .collect::<Vec<_>>()
            };
            assert_eq!(offered_from_b().await.as_deref(), Some("work"));

            prepare_native(&store, &failure(reason, "attention-3"))
                .await
                .unwrap();
            assert_eq!(offered_from_b().await, None, "{reason:?}");
            let found_signed_out = match reason {
                AgentTurnFailureReasonV1::AuthenticationFailed => {
                    vec![(claude_login("credential.account-a"), 200)]
                }
                _ => Vec::new(),
            };
            assert_eq!(signed_out().await, found_signed_out, "{reason:?}");

            store
                .observe_provider_recovery_usage(&ProviderRecoveryUsageV1 {
                    profile: claude_login("work"),
                    used_percent: Some(10.0),
                    observed_at_ms: 250,
                })
                .await
                .unwrap();
            assert_eq!(
                offered_from_b().await.as_deref(),
                Some("work"),
                "{reason:?}"
            );
            assert_eq!(signed_out().await, Vec::new(), "{reason:?}");
        }
    }

    /// An Agent ran on its login whichever ID is asked about.
    #[tokio::test]
    async fn a_native_source_without_a_generation_ran_on_its_registered_login() {
        let root = TempDir::new().unwrap();
        let policy = claude_policy(&["work"]);
        let store =
            native_store_without_a_generation(&root.path().join("ran.sqlite"), policy.clone())
                .await;
        assert_eq!(
            store
                .provider_recovery_agent_ran(&policy.provider_id)
                .await
                .unwrap(),
            [claude_login("credential.account-a"), claude_login("work")]
        );
    }

    /// A wait keeps the time it was given, but names the list as its reason
    /// only while the list leaves the account out.
    #[tokio::test]
    async fn a_wait_stops_naming_the_list_once_the_account_is_on_it() {
        let root = TempDir::new().unwrap();
        let unlisted = ProviderRecoveryPolicyPutV1 {
            continue_after_reset: true,
            ..policy_without_the_source()
        };
        let store = native_store(
            &root.path().join("native-listed-later.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            unlisted.clone(),
        )
        .await;
        let record = prepare_native(&store, &reset_failure("attention-4", 10_000))
            .await
            .unwrap();
        let waits = store.agent_recovery_waits().await.unwrap();
        let held = async || store.agent_recovery_held(&record.attempt_id).await.unwrap();
        assert_eq!(waits.len(), 1);
        assert_eq!(held().await, Some(dure_app::AgentRecoveryHoldV1::Unlisted));
        store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    continue_after_reset: true,
                    expected_revision: 1,
                    idempotency_key: "list-the-source".into(),
                    ..policy()
                },
                250,
            )
            .await
            .unwrap();
        assert_eq!(held().await, None);
        assert_eq!(store.agent_recovery_waits().await.unwrap(), waits);

        store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    expected_revision: 2,
                    idempotency_key: "leave-it-out-again".into(),
                    ..unlisted
                },
                260,
            )
            .await
            .unwrap();
        assert_eq!(held().await, Some(dure_app::AgentRecoveryHoldV1::Unlisted));
        store
            .put_agent_recovery_pin(&agent(), false, 270)
            .await
            .unwrap();
        assert_eq!(held().await, None);
    }

    #[tokio::test]
    async fn native_attempt_rows_stay_out_of_conversation_queries() {
        let root = TempDir::new().unwrap();
        let store = native_store(
            &root.path().join("queries.sqlite"),
            AgentInteractionProfileV1::NativeCli,
            policy(),
        )
        .await;
        let first = prepare_native(
            &store,
            &failure(AgentTurnFailureReasonV1::RateLimit, "attention-3"),
        )
        .await
        .unwrap();
        // Queries written before native attempts never select one, so a
        // downgraded backend leaves them alone.
        assert_eq!(
            rows(
                &store,
                "json_extract(record_json, '$.stopped') IS NULL \
                 AND json_extract(record_json, '$.continuation') IS NULL"
            )
            .await,
            0
        );
        assert_eq!(
            rows(
                &store,
                "json_extract(record_json, '$.source.interactionSessionId') IS NOT NULL"
            )
            .await,
            0
        );
        assert_eq!(store.latest_agent_recovery(&agent()).await.unwrap(), None);
        assert!(
            store
                .agents_with_recovery()
                .await
                .unwrap()
                .contains(&agent())
        );
        let candidates = store
            .agent_native_recovery_candidates(None, 128)
            .await
            .unwrap();
        assert_eq!(
            candidates,
            vec![crate::NativeRecoveryCandidateV1 {
                agent_id: agent(),
                provider_id: interaction_binding().provider_id,
                unfinished_attempt: true,
                recovers: true,
                reads_quota_groups: false,
            }]
        );

        // One claim owns the prompt; a second claim changes nothing.
        let claimed = store
            .claim_native_agent_recovery_continuation(&first.attempt_id, "recovery:first")
            .await
            .unwrap();
        let owned = AgentNativeRecoveryContinuationV1::Claimed {
            delivery_idempotency_key: "recovery:first".into(),
        };
        assert_eq!(claimed.continuation, owned);
        assert_eq!(
            store
                .claim_native_agent_recovery_continuation(&first.attempt_id, "recovery:other")
                .await
                .unwrap()
                .continuation,
            owned
        );
        // Nothing written releases it; a delivery settles it for good.
        assert_eq!(
            store
                .settle_native_agent_recovery_continuation(&first.attempt_id, None)
                .await
                .unwrap()
                .continuation,
            AgentNativeRecoveryContinuationV1::NotStarted
        );
        store
            .claim_native_agent_recovery_continuation(&first.attempt_id, "recovery:first")
            .await
            .unwrap();
        let evidence = WorkflowPromptDeliveryEvidenceV1::agent_prompt(
            "terminal-epoch-2",
            "record-1",
            "41",
            Some("7".into()),
        );
        let delivered = store
            .settle_native_agent_recovery_continuation(&first.attempt_id, Some(&evidence))
            .await
            .unwrap();
        assert_eq!(
            delivered.continuation,
            AgentNativeRecoveryContinuationV1::Delivered { evidence }
        );
        // A delivered continuation cannot be stopped, resent or resumed.
        let stop = AgentRecoveryStopV1::Failed {
            code: "late".into(),
        };
        assert_eq!(
            store
                .stop_agent_recovery(&first.attempt_id, &stop)
                .await
                .unwrap()
                .stopped(),
            None
        );
        assert_eq!(
            store
                .claim_native_agent_recovery_continuation(&first.attempt_id, "recovery:again")
                .await
                .unwrap(),
            delivered
        );
        assert!(
            store
                .agent_native_recovery_candidates(None, 128)
                .await
                .unwrap()
                .iter()
                .all(|candidate| !candidate.unfinished_attempt)
        );

        // Unfinished attempts, claimed or not, can still be stopped.
        for (attention, claim) in [("attention-4", false), ("attention-5", true)] {
            let record = prepare_native(
                &store,
                &failure(AgentTurnFailureReasonV1::UsageLimit, attention),
            )
            .await
            .unwrap();
            if claim {
                store
                    .claim_native_agent_recovery_continuation(&record.attempt_id, "recovery:x")
                    .await
                    .unwrap();
            }
            assert_eq!(
                store
                    .stop_agent_recovery(&record.attempt_id, &stop)
                    .await
                    .unwrap()
                    .stopped(),
                Some(&stop),
                "{attention}"
            );
        }
    }
}

#[tokio::test]
async fn set_aside_logins_are_skipped_until_none_remains() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("reselect.sqlite");
    let store = initialized(&path).await;
    let profiles = policy().accounts;
    let first = prepare(&store).await;
    // Account-a is the source; unknown usage keeps policy order.
    assert_eq!(first.target.as_ref().unwrap().profile, profiles[1].profile);
    assert!(
        serde_json::to_value(&first)
            .unwrap()
            .get("unusableTargets")
            .is_none(),
        "a record with nothing set aside keeps its stored shape"
    );
    // Fresh usage alone reorders the choice and keeps the first transition.
    store
        .observe_provider_recovery_usage(&ProviderRecoveryUsageV1 {
            profile: profiles[2].profile.clone(),
            used_percent: Some(10.0),
            observed_at_ms: 290,
        })
        .await
        .unwrap();
    let reordered = store
        .reselect_agent_recovery_target(&first.attempt_id, &unusable([]), &[], None, 300, None)
        .await
        .unwrap();
    assert!(reordered.unusable_targets().is_empty());
    assert_eq!(reordered.runtime_attempt_id(), first.attempt_id);
    let reordered = reordered.into_conversation().unwrap();
    assert_eq!(
        reordered.target.as_ref().unwrap().profile,
        profiles[2].profile
    );
    // A failed target is set aside, and the next one gets its own transition.
    let next = store
        .reselect_agent_recovery_target(
            &first.attempt_id,
            &unusable([profiles[2].profile.clone()]),
            &[],
            Some("agent_runtime_repair_required"),
            300,
            None,
        )
        .await
        .unwrap();
    let first_attempt = AgentRecoveryAttemptV1::Conversation(Box::new(first.clone()));
    assert_eq!(next.target().unwrap().profile, profiles[1].profile);
    assert_eq!(next.unusable_targets(), [profiles[2].profile.clone()]);
    assert_eq!(next.stopped(), None);
    let (first_operation, _) = agent_runtime_transition_identity(&first.attempt_id).unwrap();
    let next_operation = next.runtime_operation_id().unwrap();
    assert_ne!(next_operation, first_operation);
    assert!(next.owns_runtime_operation(&first_operation));
    assert!(next.owns_runtime_operation(&next_operation));
    assert!(!first_attempt.owns_runtime_operation(&next_operation));
    store.close().await;
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        reopened
            .prepare_agent_recovery(&interaction_binding().agent_id, 310, None)
            .await
            .unwrap(),
        Some(next.clone()),
        "an unfinished attempt resumes with what it set aside"
    );
    // With nothing left, a failed target stops the attempt with its reason.
    let stopped = reopened
        .reselect_agent_recovery_target(
            &first.attempt_id,
            &unusable([profiles[1].profile.clone()]),
            &[],
            Some("agent_runtime_repair_required"),
            320,
            None,
        )
        .await
        .unwrap();
    assert_eq!(stopped.target(), None);
    assert_eq!(
        stopped.stopped(),
        Some(&AgentRecoveryStopV1::Failed {
            code: "agent_runtime_repair_required".into()
        })
    );
    assert_eq!(
        reopened
            .reselect_agent_recovery_target(&first.attempt_id, &unusable([]), &[], None, 330, None)
            .await
            .unwrap(),
        stopped,
        "a finished attempt is not selected again"
    );
}

#[tokio::test]
async fn logins_set_aside_without_a_failure_exhaust_the_attempt() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("exhausted.sqlite")).await;
    let profiles = policy().accounts;
    let record = prepare(&store).await;
    let exhausted = store
        .reselect_agent_recovery_target(
            &record.attempt_id,
            &unusable([profiles[1].profile.clone(), profiles[2].profile.clone()]),
            &[],
            None,
            300,
            None,
        )
        .await
        .unwrap();
    assert_eq!(exhausted.target(), None);
    assert_eq!(exhausted.stopped(), Some(&AgentRecoveryStopV1::Exhausted));
}

#[tokio::test]
async fn lead_limit_notice_requires_an_active_switch_policy_to_count_a_target() {
    let root = TempDir::new().unwrap();
    let store = started(&root.path().join("policy.sqlite"), policy()).await;
    let source = interaction_binding();
    let mut policy = store
        .provider_recovery_policy(&source.provider_id)
        .await
        .unwrap()
        .unwrap();
    for (enabled, now, expected) in [(true, 100, true), (true, 99, false), (false, 100, false)] {
        policy.enabled = enabled;
        policy.continue_after_reset = true;
        let available = store
            .recovery_has_target(&policy, &source.execution_profile, unusable([]), now)
            .await
            .unwrap();
        assert_eq!(available, expected, "enabled={enabled}, now={now}");
    }
}

#[tokio::test]
async fn selection_skips_every_id_of_the_source_or_a_set_aside_login() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("aliases.sqlite")).await;
    let mut accounts = policy().accounts;
    // A second ID registered for account-c's profile directory is one login.
    let mut alias = accounts[2].clone();
    alias.profile.reference_id = "credential.account-c-alias".into();
    accounts.push(alias);
    // A second ID for the source's login shares its generation.
    let mut source_alias = accounts[0].clone();
    source_alias.profile.reference_id = "credential.account-a-alias".into();
    accounts.insert(0, source_alias);
    let source = login(&interaction_binding().execution_profile);
    let mut connection = store.pool.acquire().await.unwrap();
    // accounts: a-alias, a (the source), b, c, c-alias.
    let picked = crate::provider_recovery_usage::select_on(
        &mut connection,
        &accounts,
        &source,
        &[accounts[2].profile.clone()],
        300,
    )
    .await
    .unwrap();
    assert_eq!(picked.unwrap().profile.reference_id, "credential.account-c");
    let picked = crate::provider_recovery_usage::select_on(
        &mut connection,
        &accounts,
        &source,
        &[accounts[2].profile.clone(), accounts[3].profile.clone()],
        300,
    )
    .await
    .unwrap();
    assert_eq!(picked, None, "the alias of a set-aside login is that login");
}

/// Only continuing after a reset is on: no account may be switched to.
fn continue_policy() -> ProviderRecoveryPolicyPutV1 {
    ProviderRecoveryPolicyPutV1 {
        enabled: false,
        accounts: Vec::new(),
        continue_after_reset: true,
        ..policy()
    }
}

fn reset_evidence(
    sequence: i64,
    client_message_id: &str,
    resets_at_ms: i64,
) -> dure_app::AgentTimelineMutationV1 {
    dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(format!("reset-{sequence}")).unwrap(),
            turn_id: None,
            client_message_id: Some(AgentClientMessageIdV1::new(client_message_id).unwrap()),
            provider_message_id: None,
            body: dure_app::AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.claude".into(),
                kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
                value: serde_json::json!({ "resetsAtMs": resets_at_ms }),
            },
            created_at_ms: 200 + sequence,
        },
    }
}

fn limit_failure(sequence: i64, client_message_id: &str) -> dure_app::AgentTimelineMutationV1 {
    dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(format!("failure-{sequence}")).unwrap(),
            turn_id: None,
            client_message_id: Some(AgentClientMessageIdV1::new(client_message_id).unwrap()),
            provider_message_id: None,
            body: dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some("usage_limit".into()),
            },
            created_at_ms: 200 + sequence,
        },
    }
}

#[tokio::test]
async fn a_reported_reset_resends_once_on_the_same_account_and_never_waits_twice() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("reset.sqlite");
    let input = start_turn().client_message_id;
    let store = initialized_with(
        &path,
        continue_policy(),
        vec![
            reset_evidence(1, input.as_str(), 10_000),
            limit_failure(2, input.as_str()),
        ],
    )
    .await;
    let record = prepare(&store).await;
    assert_eq!(record.target, None);
    assert_eq!(record.stopped, None);
    let resume_at_ms = record.resume_at_ms.unwrap();
    assert!((70_000..=190_000).contains(&resume_at_ms), "{resume_at_ms}");
    let observed = store
        .latest_agent_recovery(&record.source.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(observed.resume_at_ms, Some(resume_at_ms));
    // Before the reset nothing is sent and the wait keeps its intent,
    // across a restart too.
    assert!(
        store
            .prepare_agent_recovery_turn(&record.attempt_id, resume_at_ms - 1)
            .await
            .unwrap()
            .is_none()
    );
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(prepare(&store).await, record);
    let sent = store
        .prepare_agent_recovery_turn(&record.attempt_id, resume_at_ms)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent.intent.input, start_turn().input);
    assert_eq!(
        sent.intent.runtime,
        runtime(1),
        "the same account continues"
    );
    // Still limited after the reset: the resent turn fails again and
    // recovery stops for a person instead of waiting a second time.
    store
        .apply_agent_provider_event(&provider_event(
            2,
            vec![
                reset_evidence(3, sent.intent.client_message_id.as_str(), 400_000),
                limit_failure(4, sent.intent.client_message_id.as_str()),
            ],
        ))
        .await
        .unwrap();
    let again = store
        .prepare_agent_recovery(&record.source.agent_id, resume_at_ms + 1_000, None)
        .await
        .unwrap()
        .and_then(AgentRecoveryAttemptV1::into_conversation)
        .unwrap();
    assert_ne!(again.attempt_id, record.attempt_id);
    assert_eq!(again.resume_at_ms, None);
    assert_eq!(again.stopped, Some(AgentRecoveryStopV1::Exhausted));
}

/// The end of the turn `input` began, cut off at `cut_at_ms` by an error
/// with `status`.
fn cut_off(
    sequence: i64,
    input: &str,
    status: Option<u16>,
    cut_at_ms: i64,
) -> Vec<dure_app::AgentTimelineMutationV1> {
    let row = |id: &str, body| dure_app::AgentTimelineMutationV1::Append {
        item: dure_app::AgentTimelineItemDraftV1 {
            item_id: dure_app::AgentTimelineItemIdV1::new(format!("{id}-{sequence}")).unwrap(),
            turn_id: None,
            client_message_id: Some(AgentClientMessageIdV1::new(input).unwrap()),
            provider_message_id: None,
            body,
            created_at_ms: cut_at_ms,
        },
    };
    let cause = dure_app::AgentTurnFailureCauseV1 {
        error: Some("server_error".into()),
        status,
        required_runtime_version: None,
    };
    vec![
        row("cause", cause.into_body("provider.claude")),
        row(
            "failure",
            dure_app::AgentTimelineItemBodyV1::Lifecycle {
                state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some("provider_error".into()),
            },
        ),
    ]
}

/// A Chat whose turn a lost connection cut off goes on by itself (#4529), with
/// no recovery policy on: it is told to continue, in Dure's own words, and
/// waits longer after each try in a row. After the last one it stops.
#[tokio::test]
async fn a_chat_goes_on_after_a_passing_fault_until_its_tries_are_over() {
    let root = TempDir::new().unwrap();
    let off = ProviderRecoveryPolicyPutV1 {
        continue_after_reset: false,
        ..continue_policy()
    };
    let store = started(&root.path().join("fault.sqlite"), off).await;
    let agent = interaction_binding().agent_id;
    let mut input = start_turn().client_message_id.as_str().to_owned();
    let mut cut_at_ms = 1_000;
    for (sequence, wait_ms) in (1..).zip([15_000, 60_000, 300_000, 900_000, 1_800_000]) {
        store
            .apply_agent_provider_event(&provider_event(
                sequence,
                cut_off(sequence, &input, None, cut_at_ms),
            ))
            .await
            .unwrap();
        let attempt = store
            .prepare_agent_recovery(&agent, cut_at_ms, None)
            .await
            .unwrap()
            .unwrap();
        assert!(attempt.repairs_passing_fault());
        assert_eq!(attempt.stopped(), None);
        let due = attempt.resume_at_ms().unwrap();
        assert!(
            (wait_ms..=wait_ms + 10_000).contains(&(due - cut_at_ms)),
            "{sequence}: {due}"
        );
        let waits = store.agent_recovery_waits().await.unwrap();
        assert_eq!(
            waits[0].fault_cause,
            Some(dure_app::AgentPassingFaultCauseV1::ConnectionLost)
        );
        let id = attempt.attempt_id();
        let early = store.prepare_agent_recovery_turn(id, due - 1).await;
        assert!(early.unwrap().is_none());
        let sent = store
            .prepare_agent_recovery_turn(id, due)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sent.intent.input, dure_app::CONTINUE_AFTER_FAULT_V1);
        input = sent.intent.client_message_id.as_str().to_owned();
        cut_at_ms = due + 1_000;
    }
    store
        .apply_agent_provider_event(&provider_event(6, cut_off(6, &input, None, cut_at_ms)))
        .await
        .unwrap();
    let last = store
        .prepare_agent_recovery(&agent, cut_at_ms, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(last.stopped(), Some(&AgentRecoveryStopV1::Exhausted));
}

/// The failed turn's row a page shows, and until when it is no news.
async fn held_until_ms(store: &SqliteDomainStore) -> Option<i64> {
    let page = read_page(store, AgentTimelineReadDirectionV1::Tail, None, 1).await;
    page.latest_failure.unwrap().held_until_ms
}

/// A page says until when a cut-off turn is no error, however few rows it
/// reads: while recovery gets to take it up, then while its attempt repairs
/// it. Stopping ends that, and an error that lasts is one at once.
#[tokio::test]
async fn a_page_holds_a_passing_fault_while_recovery_repairs_it() {
    let root = TempDir::new().unwrap();
    let agent = interaction_binding().agent_id;
    let input = start_turn().client_message_id;
    let cut = async |name: &str, status| {
        let failure = cut_off(1, input.as_str(), status, 1_000);
        initialized_with(&root.path().join(name), continue_policy(), failure).await
    };
    assert_eq!(
        held_until_ms(&cut("lasts.sqlite", Some(400)).await).await,
        None
    );
    let store = cut("held.sqlite", None).await;
    assert_eq!(held_until_ms(&store).await, Some(46_000));
    let attempt = store
        .prepare_agent_recovery(&agent, 1_000, None)
        .await
        .unwrap()
        .unwrap();
    let due = attempt.resume_at_ms().unwrap();
    assert_eq!(held_until_ms(&store).await, Some(due + 60 * 60_000));
    let left = store.settle_passing_fault(&agent, attempt.attempt_id(), false, 2_000);
    assert!(left.await.unwrap());
    assert_eq!(held_until_ms(&store).await, None);
}

/// A wait after a passing fault is none for a reset: the limit the same work
/// meets next still has its one wait, and a fault after that wait doesn't
/// give it a second one.
#[tokio::test]
async fn a_chats_faults_neither_use_up_nor_renew_its_wait_for_a_reset() {
    let root = TempDir::new().unwrap();
    let agent = interaction_binding().agent_id;
    let input = start_turn().client_message_id;
    let store = initialized_with(
        &root.path().join("mixed.sqlite"),
        continue_policy(),
        cut_off(1, input.as_str(), None, 1_000),
    )
    .await;
    // Goes on after the attempt's wait, and is stopped again by `next`.
    let mut now_ms = 1_000;
    let mut sequence = 1;
    let mut stopped_again = async |limited: bool| {
        let attempt = store
            .prepare_agent_recovery(&agent, now_ms, None)
            .await
            .unwrap()
            .unwrap();
        now_ms = attempt.resume_at_ms().unwrap();
        let sent = store
            .prepare_agent_recovery_turn(attempt.attempt_id(), now_ms)
            .await
            .unwrap()
            .unwrap();
        let input = sent.intent.client_message_id;
        sequence += 1;
        now_ms += 1_000;
        let mut rows = cut_off(sequence, input.as_str(), None, now_ms);
        if limited {
            rows = vec![
                reset_evidence(sequence * 10, input.as_str(), now_ms + 60_000),
                limit_failure(sequence * 10, input.as_str()),
            ];
            for row in &mut rows {
                let dure_app::AgentTimelineMutationV1::Append { item } = row else {
                    unreachable!()
                };
                item.created_at_ms = now_ms;
            }
        }
        store
            .apply_agent_provider_event(&provider_event(sequence, rows))
            .await
            .unwrap();
        store
            .prepare_agent_recovery(&agent, now_ms, None)
            .await
            .unwrap()
            .unwrap()
    };
    let limit = stopped_again(true).await;
    assert_eq!(limit.stopped(), None);
    assert!(limit.resume_at_ms().is_some());
    let fault = stopped_again(false).await;
    assert!(fault.repairs_passing_fault());
    assert_eq!(fault.stopped(), None);
    let limit = stopped_again(true).await;
    assert_eq!(limit.stopped(), Some(&AgentRecoveryStopV1::Exhausted));
}

/// The person's choice for a waiting Chat: go on now, once, or leave it
/// stopped, which is listed until a newer attempt. An error that lasts, and
/// a fault of long ago, make no attempt.
#[tokio::test]
async fn a_chats_wait_after_a_fault_is_the_persons_to_settle() {
    let root = TempDir::new().unwrap();
    let agent = interaction_binding().agent_id;
    let input = start_turn().client_message_id;
    let cut = async |name: &str, status, observed_at_ms| {
        let store = initialized_with(
            &root.path().join(name),
            continue_policy(),
            cut_off(1, input.as_str(), status, 1_000),
        )
        .await;
        let attempt = store
            .prepare_agent_recovery(&agent, observed_at_ms, None)
            .await
            .unwrap();
        (store, attempt)
    };
    assert_eq!(cut("refused.sqlite", Some(400), 1_000).await.1, None);
    assert_eq!(cut("old.sqlite", None, 3_700_000).await.1, None);
    for go_on in [true, false] {
        let (store, attempt) = cut(&format!("settled-{go_on}.sqlite"), Some(503), 1_000).await;
        let attempt = attempt.unwrap();
        let id = attempt.attempt_id();
        assert!(
            store
                .settle_passing_fault(&agent, id, go_on, 2_000)
                .await
                .unwrap()
        );
        let sent = store.prepare_agent_recovery_turn(id, 2_000).await.unwrap();
        assert_eq!(sent.is_some(), go_on);
        assert!(
            !store
                .settle_passing_fault(&agent, id, false, 3_000)
                .await
                .unwrap()
        );
        let left = store.settled_passing_faults().await.unwrap();
        let left: Vec<_> = left
            .iter()
            .map(AgentRecoveryAttemptV1::attempt_id)
            .collect();
        assert_eq!(left, if go_on { vec![] } else { vec![id] });
    }
}

/// A Chat's pick of `effort`, committed in place on the runtime the
/// record's wait holds (#2718).
async fn pick_in_place(
    store: &SqliteDomainStore,
    record: &AgentRecoveryRecordV1,
    key: &str,
    effort: &str,
    at_ms: i64,
) {
    let (operation_id, idempotency_key) = agent_runtime_transition_identity(key).unwrap();
    let source = store
        .agent_runtime_selection(&record.source.agent_id)
        .await
        .unwrap()
        .unwrap();
    let binding = store
        .agent_interaction_for_agent(&record.source.agent_id)
        .await
        .unwrap()
        .unwrap();
    let pick = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id,
        idempotency_key,
        source,
        provider_conversation_ref: AgentProviderConversationPlanV1::from_option(
            binding.provider_conversation_ref.clone(),
        )
        .unwrap(),
        source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
        source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        target_execution_profile: record.source.execution_profile.clone(),
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5.4").unwrap()),
            effort: Some(dure_app::AgentSpawnEffortSelectionV1::parse(effort).unwrap()),
            permission_mode: None,
        }),
        workspace_move: None,
        requested_at_ms: at_ms,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    let committed = store
        .commit_agent_runtime_transition_in_place(&pick)
        .await
        .unwrap();
    assert!(committed.is_committed_in_place());
}

/// Picks a Chat took from its next turn while it waited for its reset leave
/// the wait to go on at the reset, on the runtime that took them (#2718),
/// and the stored attempt as it was. A restart on the same account among
/// them, as Auto asks for, still ends the wait, as any replacement did.
#[tokio::test]
async fn picks_taken_in_place_keep_the_wait_and_a_restart_among_them_still_ends_it() {
    for replaced in [false, true] {
        let root = TempDir::new().unwrap();
        let input = start_turn().client_message_id;
        let store = initialized_with(
            &root.path().join("pick.sqlite"),
            continue_policy(),
            vec![
                reset_evidence(1, input.as_str(), 10_000),
                limit_failure(2, input.as_str()),
            ],
        )
        .await;
        let record = prepare(&store).await;
        assert_eq!(
            (record.target.as_ref(), record.stopped.as_ref()),
            (None, None)
        );
        let resume_at_ms = record.resume_at_ms.unwrap();
        pick_in_place(&store, &record, "pick-high", "high", 301).await;
        pick_in_place(&store, &record, "pick-low", "low", 302).await;
        if replaced {
            // Auto can't be taken from the next turn: the runtime restarts,
            // on the same account, and then takes one more pick in place.
            let (operation_id, idempotency_key) =
                agent_runtime_transition_identity("a-person-picks-auto").unwrap();
            let source = store
                .agent_runtime_selection(&record.source.agent_id)
                .await
                .unwrap()
                .unwrap();
            let restart = AgentRuntimeTransitionIntentV1 {
                schema_version: 1,
                operation_id,
                idempotency_key,
                source,
                source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                    binding: record.source.clone(),
                },
                source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
                provider_conversation_ref: AgentProviderConversationPlanV1::from_option(
                    record.source.provider_conversation_ref.clone(),
                )
                .unwrap(),
                target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                target_execution_profile: record.source.execution_profile.clone(),
                target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                    model: None,
                    effort: None,
                    permission_mode: None,
                }),
                workspace_move: None,
                requested_at_ms: 310,
                pending_scheduled_prompts: None,
                continues_turn_stopped_by: None,
                target_provider_id: None,
            };
            store
                .admit_agent_runtime_transition(&restart)
                .await
                .unwrap();
            replace(&store, &record, restart).await;
            pick_in_place(&store, &record, "pick-after-restart", "high", 360).await;
        }

        let sent = store
            .prepare_agent_recovery_turn(&record.attempt_id, resume_at_ms)
            .await
            .unwrap();
        let stored = store
            .agent_recovery(&record.attempt_id)
            .await
            .unwrap()
            .and_then(AgentRecoveryAttemptV1::into_conversation)
            .unwrap();
        assert_eq!(stored.source_selection_revision, 1, "replaced: {replaced}");
        if replaced {
            assert_eq!(
                store
                    .agent_interaction_for_agent(&record.source.agent_id)
                    .await
                    .unwrap()
                    .unwrap()
                    .execution_profile,
                record.source.execution_profile,
                "the same account, so only the restart ends the wait"
            );
            assert!(sent.is_none());
            assert_eq!(stored.stopped, Some(AgentRecoveryStopV1::Superseded));
            continue;
        }
        let sent = sent.expect("the wait goes on at the reset");
        assert_eq!(sent.intent.input, start_turn().input);
        assert_eq!(
            sent.intent.runtime,
            runtime(1),
            "on the runtime that took the picks"
        );
        assert_eq!(stored.stopped, None);
    }
}

#[tokio::test]
async fn a_turn_claude_ran_on_its_own_that_the_limit_refused_is_told_to_continue() {
    // A prompt's turn fails at the limit and its attempt waits for the
    // reset. Before then, Claude's own turn, reading what its background
    // work returned, is refused too, with nothing of its own to send again
    // (#2790).
    let root = TempDir::new().unwrap();
    let path = root.path().join("own-turn.sqlite");
    let input = start_turn().client_message_id;
    let store = initialized_with(
        &path,
        continue_policy(),
        vec![
            reset_evidence(1, input.as_str(), 10_000),
            limit_failure(2, input.as_str()),
        ],
    )
    .await;
    let prompts = prepare(&store).await;
    let own = "provider-turn-result-1";
    store
        .apply_agent_provider_event(&provider_event(
            2,
            vec![reset_evidence(3, own, 20_000), limit_failure(4, own)],
        ))
        .await
        .unwrap();

    // The prompt's attempt is resumed, but its turn is not sent: its failure
    // is no longer where the conversation stopped, so the control plane
    // stops it as superseded.
    assert_eq!(prepare(&store).await, prompts);
    assert!(
        store
            .prepare_agent_recovery_turn(&prompts.attempt_id, prompts.resume_at_ms.unwrap())
            .await
            .unwrap()
            .is_none()
    );
    store
        .stop_agent_recovery(&prompts.attempt_id, &AgentRecoveryStopV1::Superseded)
        .await
        .unwrap();
    // The newer stop is where the conversation stopped: it continues from
    // there, after its own reset.
    let continued = prepare(&store).await;
    assert_ne!(continued.attempt_id, prompts.attempt_id);
    assert_eq!(
        continued.input,
        "Your previous turn stopped at a usage limit. Continue where you left off."
    );
    assert!(!continued.is_goal_continuation);
    assert_eq!(continued.target, None);
    assert_eq!(continued.stopped, None);
    let resume_at_ms = continued.resume_at_ms.unwrap();
    assert!((80_000..=200_000).contains(&resume_at_ms), "{resume_at_ms}");
    let sent = store
        .prepare_agent_recovery_turn(&continued.attempt_id, resume_at_ms)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent.intent.input, continued.input);
    assert_eq!(
        sent.intent.runtime,
        runtime(1),
        "the same account continues"
    );
}

#[tokio::test]
async fn a_limit_without_a_reported_reset_or_the_switch_off_stops_as_exhausted() {
    for (policy, with_reset) in [
        (continue_policy(), false),
        (
            ProviderRecoveryPolicyPutV1 {
                continue_after_reset: false,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
                enabled: true,
                accounts: Vec::new(),
                ..policy()
            },
            true,
        ),
    ] {
        let root = TempDir::new().unwrap();
        let input = start_turn().client_message_id;
        let mut failure = vec![limit_failure(2, input.as_str())];
        if with_reset {
            failure.insert(0, reset_evidence(1, input.as_str(), 10_000));
        }
        let store = initialized_with(&root.path().join("exhausted.sqlite"), policy, failure).await;
        let record = prepare(&store).await;
        assert_eq!(record.resume_at_ms, None);
        assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
    }
}

#[tokio::test]
async fn every_login_set_aside_before_any_apply_waits_for_the_reset_instead() {
    let root = TempDir::new().unwrap();
    let input = start_turn().client_message_id;
    let store = initialized_with(
        &root.path().join("set-aside-wait.sqlite"),
        ProviderRecoveryPolicyPutV1 {
            continue_after_reset: true,
            ..policy()
        },
        vec![
            reset_evidence(1, input.as_str(), 10_000),
            limit_failure(2, input.as_str()),
        ],
    )
    .await;
    let profiles = policy().accounts;
    let record = prepare(&store).await;
    assert_eq!(record.target.as_ref().unwrap().profile, profiles[1].profile);
    assert_eq!(record.resume_at_ms, None, "an account to switch to wins");
    // Signed out, or the source's own login: neither was ever applied.
    let waiting = store
        .reselect_agent_recovery_target(
            &record.attempt_id,
            &unusable([profiles[1].profile.clone(), profiles[2].profile.clone()]),
            &[],
            Some("agent_recovery_target_signed_out"),
            300,
            None,
        )
        .await
        .unwrap();
    assert_eq!(waiting.target(), None);
    assert_eq!(waiting.stopped(), None);
    let resume_at_ms = waiting.resume_at_ms().unwrap();
    assert!((70_000..=190_000).contains(&resume_at_ms), "{resume_at_ms}");
    assert_eq!(
        store
            .latest_agent_recovery(&record.source.agent_id)
            .await
            .unwrap()
            .unwrap()
            .resume_at_ms,
        Some(resume_at_ms)
    );
    assert_eq!(
        store.agent_recovery_waits().await.unwrap(),
        vec![dure_app::AgentRecoveryWaitV1 {
            agent_id: record.source.agent_id.clone(),
            attempt_id: record.attempt_id.clone(),
            resume_at_ms,
            repairs_passing_fault: false,
            fault_cause: None,
            native_failure: None,
        }]
    );
    // Once due, the same account resends the failed turn.
    let sent = store
        .prepare_agent_recovery_turn(&record.attempt_id, resume_at_ms)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sent.intent.input, start_turn().input);
    assert_eq!(sent.intent.runtime, runtime(1));
}

#[tokio::test]
async fn a_target_that_reached_the_runtime_journal_never_falls_back_to_waiting() {
    let root = TempDir::new().unwrap();
    let input = start_turn().client_message_id;
    let store = initialized_with(
        &root.path().join("applied-no-wait.sqlite"),
        ProviderRecoveryPolicyPutV1 {
            continue_after_reset: true,
            ..policy()
        },
        vec![
            reset_evidence(1, input.as_str(), 10_000),
            limit_failure(2, input.as_str()),
        ],
    )
    .await;
    let profiles = policy().accounts;
    let record = prepare(&store).await;
    // The first target's switch began: its source may have stopped.
    admit_switch(&store, &record, &record.attempt_id).await;
    let stopped = store
        .reselect_agent_recovery_target(
            &record.attempt_id,
            &unusable([profiles[1].profile.clone(), profiles[2].profile.clone()]),
            &[],
            Some("agent_runtime_repair_required"),
            300,
            None,
        )
        .await
        .unwrap();
    assert_eq!(stopped.target(), None);
    assert_eq!(stopped.resume_at_ms(), None);
    assert_eq!(
        stopped.stopped(),
        Some(&AgentRecoveryStopV1::Failed {
            code: "agent_runtime_repair_required".into()
        })
    );
}

/// Logins outside the source's organization are skipped like unusable ones
/// and stay recorded through later selections, so an attempt left without a
/// target says it was held at the organization boundary.
#[tokio::test]
async fn logins_refused_for_their_organization_hold_the_agent_on_its_account() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("other-organization.sqlite")).await;
    let profiles = policy().accounts;
    let record = prepare(&store).await;
    assert_eq!(record.target.as_ref().unwrap().profile, profiles[1].profile);
    let reselected = store
        .reselect_agent_recovery_target(
            &record.attempt_id,
            &AgentRecoverySetAsideV1 {
                unusable: Vec::new(),
                other_organization: vec![profiles[1].profile.clone()],
                ..AgentRecoverySetAsideV1::default()
            },
            &[],
            None,
            300,
            None,
        )
        .await
        .unwrap();
    assert_eq!(reselected.target().unwrap().profile, profiles[2].profile);
    assert_eq!(reselected.held(), None, "an account to move to wins");
    let held = store
        .reselect_agent_recovery_target(
            &record.attempt_id,
            &unusable([profiles[2].profile.clone()]),
            &[],
            None,
            300,
            None,
        )
        .await
        .unwrap();
    assert_eq!(held.target(), None);
    assert_eq!(held.stopped(), Some(&AgentRecoveryStopV1::Exhausted));
    assert_eq!(
        held.other_organization_targets(),
        [profiles[1].profile.clone()]
    );
    assert_eq!(
        held.held(),
        Some(dure_app::AgentRecoveryHoldV1::OtherOrganization)
    );
    assert_eq!(
        store.agent_recovery_held(&record.attempt_id).await.unwrap(),
        Some(dure_app::AgentRecoveryHoldV1::OtherOrganization)
    );
}

/// Recovery groups are a closed boundary: when a group refuses a target, or
/// when every mate in the source's group is off the recovery list,
/// `agent_recovery_held` reports `OutsideGroup` with no extra stored field,
/// and `agent_signed_out_switches` never promises a move across the group
/// boundary (#4643).
#[tokio::test]
async fn recovery_group_holds_report_outside_group_and_skip_signed_out_switches() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("outside-group.sqlite")).await;
    let provider_id = interaction_binding().provider_id;
    let profiles = policy().accounts;
    let make_selection = |execution_profile| AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: interaction_binding().agent_id,
        provider_id: provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 100,
    };
    let make_authority = |reference_id: &str| dure_app::AgentCheckpointBindingAuthorityV1 {
        schema_version: dure_app::AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: dure_app::SessionBindingRecordV1 {
            agent_id: interaction_binding().agent_id,
            runtime_kind_id: dure_app::RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "hmux-session-1".into(),
            provider_conversation_id: Some("conversation-1".into()),
            credential_reference_id: Some(reference_id.into()),
            binding_generation: 2,
            bound_at_ms: 4,
        },
        runtime_workspace_id: "workspace-1".into(),
        runner_principal: "runner-principal-1".into(),
        runner_instance: "runner-instance-1".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host-instance-1".into(),
        terminal_epoch: "epoch-1".into(),
        updated_at_ms: 100,
    };
    // Put profiles[0] (source) in a group with profiles[2], leaving
    // profiles[1] outside the group.
    let current = store
        .provider_recovery_policy(&provider_id)
        .await
        .unwrap()
        .unwrap();
    store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider_id.clone(),
                expected_revision: current.revision,
                idempotency_key: "group-source-and-mate".into(),
                enabled: true,
                accounts: vec![profiles[0].clone(), profiles[1].clone()],
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Org X".into(),
                    accounts: vec![
                        profiles[0].profile.reference_id.clone(),
                        profiles[2].profile.reference_id.clone(),
                    ],
                }],
                go_on_with: None,
                terminals_go_on_with: None,
            },
            250,
        )
        .await
        .unwrap();
    // Prepare on profiles[0]; the only other listed account is profiles[1],
    // which is outside the group.
    let record = prepare(&store).await;
    let held = store
        .reselect_agent_recovery_target(
            &record.attempt_id,
            &AgentRecoverySetAsideV1 {
                unusable: Vec::new(),
                other_organization: vec![profiles[1].profile.clone()],
                ..AgentRecoverySetAsideV1::default()
            },
            &[],
            None,
            300,
            None,
        )
        .await
        .unwrap();
    assert_eq!(held.target(), None);
    assert_eq!(
        store.agent_recovery_held(&record.attempt_id).await.unwrap(),
        Some(dure_app::AgentRecoveryHoldV1::OutsideGroup)
    );
    // Even with no outside account on the list, an agent in a group whose
    // mates are all off the recovery list reports `OutsideGroup` and is not
    // promised a signed-out switch.
    let native_store_path = root.path().join("outside-group-native.sqlite");
    let native_store = provision(&native_store_path).await;
    let native_selection = make_selection(profiles[0].execution_profile());
    native_store
        .initialize_agent_runtime_selection(&native_selection)
        .await
        .unwrap();
    native_store
        .upsert_agent_checkpoint_binding_authority(&make_authority(
            &profiles[0].profile.reference_id,
        ))
        .await
        .unwrap();
    let grouped_policy = ProviderRecoveryPolicyPutV1 {
        schema_version: 1,
        provider_id: provider_id.clone(),
        expected_revision: 0,
        idempotency_key: "native-group-boundary".into(),
        enabled: true,
        accounts: vec![profiles[0].clone(), profiles[1].clone()],
        continue_after_reset: false,
        groups: vec![dure_app::ProviderRecoveryGroupV1 {
            name: "Org X".into(),
            accounts: vec![
                profiles[0].profile.reference_id.clone(),
                profiles[2].profile.reference_id.clone(),
            ],
        }],
        go_on_with: None,
        terminals_go_on_with: None,
    };
    native_store
        .put_provider_recovery_policy(&grouped_policy, 100)
        .await
        .unwrap();
    // Source is profiles[0] (in group with unlisted profiles[2]); listed
    // profiles[1] is outside the group -> no signed-out switch promised.
    assert!(
        native_store
            .agent_signed_out_switches(200)
            .await
            .unwrap()
            .is_empty(),
        "must not promise a signed-out switch across a group boundary"
    );
    // Symmetrically, an ungrouped source on profiles[1] must not be promised
    // a signed-out switch into grouped profiles[0].
    let reverse_path = root.path().join("outside-group-reverse.sqlite");
    let reverse_store = provision(&reverse_path).await;
    let reverse_selection = make_selection(profiles[1].execution_profile());
    reverse_store
        .initialize_agent_runtime_selection(&reverse_selection)
        .await
        .unwrap();
    reverse_store
        .upsert_agent_checkpoint_binding_authority(&make_authority(
            &profiles[1].profile.reference_id,
        ))
        .await
        .unwrap();
    reverse_store
        .put_provider_recovery_policy(&grouped_policy, 100)
        .await
        .unwrap();
    assert!(
        reverse_store
            .agent_signed_out_switches(200)
            .await
            .unwrap()
            .is_empty(),
        "must not promise a signed-out switch into another account's group"
    );
    // When only profiles[0] is on the list and its group mate profiles[2] is
    // off the list, a stopped native attempt reports `OutsideGroup`.
    let only_a_path = root.path().join("outside-group-only-a.sqlite");
    let only_a = provision(&only_a_path).await;
    only_a
        .initialize_agent_runtime_selection(&native_selection)
        .await
        .unwrap();
    only_a
        .upsert_agent_checkpoint_binding_authority(&make_authority(
            &profiles[0].profile.reference_id,
        ))
        .await
        .unwrap();
    only_a
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                accounts: vec![profiles[0].clone()],
                ..grouped_policy
            },
            100,
        )
        .await
        .unwrap();
    let native_failure = dure_app::AgentNativeTurnFailureV1 {
        terminal_epoch: "epoch-1".into(),
        attention_id: "signed-out-1".into(),
        reason: dure_app::AgentTurnFailureReasonV1::AuthenticationFailed,
        observed_at_ms: 200,
        turn_completed_count: None,
        limit_resets_at_ms: None,
        source_credential_generation: None,
        go_on_window: None,
    };
    let attempt = only_a
        .prepare_agent_recovery(
            &interaction_binding().agent_id,
            200,
            Some((&native_failure).into()),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(attempt.target(), None);
    assert_eq!(
        only_a
            .agent_recovery_held(attempt.attempt_id())
            .await
            .unwrap(),
        Some(dure_app::AgentRecoveryHoldV1::OutsideGroup)
    );
}

/// A pinned Agent's attempt never selects a target. A pin survives reopening
/// and keeps its first time; unpinning lets the next attempt move again.
#[tokio::test]
async fn a_pinned_agents_attempt_selects_no_account() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("pinned.sqlite");
    let store = initialized(&path).await;
    let agent_id = interaction_binding().agent_id;
    let pin = |pinned, chosen_at_ms| dure_app::AgentRecoveryPinV1 {
        pinned,
        chosen_at_ms,
    };
    assert_eq!(store.agent_recovery_pin(&agent_id).await.unwrap(), None);
    assert_eq!(store.agent_recovery_kept(&agent_id).await.unwrap(), None);
    assert_eq!(
        store
            .put_agent_recovery_pin(&agent_id, true, 200)
            .await
            .unwrap(),
        pin(true, 200)
    );
    assert_eq!(
        store
            .put_agent_recovery_pin(&agent_id, true, 250)
            .await
            .unwrap(),
        pin(true, 200),
        "pinning again keeps the first pin"
    );
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.agent_recovery_pin(&agent_id).await.unwrap(),
        Some(pin(true, 200))
    );
    assert_eq!(
        store.agent_recovery_kept(&agent_id).await.unwrap(),
        Some(dure_app::AgentRecoveryHoldV1::Pinned)
    );
    let record = prepare(&store).await;
    assert!(record.pinned);
    assert_eq!(record.target, None);
    assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
    assert_eq!(record.held(), Some(dure_app::AgentRecoveryHoldV1::Pinned));
    assert_eq!(
        store
            .put_agent_recovery_pin(&agent_id, false, 300)
            .await
            .unwrap(),
        pin(false, 300)
    );
    assert_eq!(store.agent_recovery_kept(&agent_id).await.unwrap(), None);
}

/// The policy without the source's own account: the Agent runs on a
/// registered account the recovery list leaves out.
fn policy_without_the_source() -> ProviderRecoveryPolicyPutV1 {
    let mut policy = policy();
    policy
        .accounts
        .retain(|account| account.profile.reference_id != "credential.account-a");
    policy
}

/// An Agent on a registered account the recovery list leaves out stays on
/// it, held for that reason, while the list has accounts to move to (#1490).
#[tokio::test]
async fn an_unlisted_source_is_not_moved() {
    let root = TempDir::new().unwrap();
    let store = initialized_with(
        &root.path().join("unlisted.sqlite"),
        policy_without_the_source(),
        vec![super::failure::failure_row(1, Some("usage_limit"))],
    )
    .await;
    let agent_id = interaction_binding().agent_id;
    assert_eq!(
        store.agent_recovery_kept(&agent_id).await.unwrap(),
        Some(dure_app::AgentRecoveryHoldV1::Unlisted)
    );
    assert_eq!(
        store.agent_recovery_kept_agents().await.unwrap(),
        vec![agent_id.clone()]
    );
    // An older client's list of pins keeps its meaning: nobody pinned it.
    assert!(store.agent_recovery_pinned().await.unwrap().is_empty());
    let record = prepare(&store).await;
    assert!(record.unlisted);
    assert!(!record.pinned);
    assert_eq!(record.target, None);
    assert_eq!(record.stopped, Some(AgentRecoveryStopV1::Exhausted));
    assert_eq!(record.held(), Some(dure_app::AgentRecoveryHoldV1::Unlisted));
    // It stopped for that reason, whatever the list says later.
    store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                expected_revision: 1,
                idempotency_key: "list-the-source".into(),
                ..policy()
            },
            400,
        )
        .await
        .unwrap();
    assert_eq!(
        store.agent_recovery_held(&record.attempt_id).await.unwrap(),
        Some(dure_app::AgentRecoveryHoldV1::Unlisted)
    );
}

/// An Agent on a listed account still moves to another listed account.
#[tokio::test]
async fn a_listed_source_still_moves_within_the_list() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("listed.sqlite")).await;
    let agent_id = interaction_binding().agent_id;
    assert_eq!(store.agent_recovery_kept(&agent_id).await.unwrap(), None);
    let record = prepare(&store).await;
    assert!(!record.unlisted);
    assert_eq!(
        record.target.as_ref().unwrap().profile,
        policy().accounts[1].profile
    );
    assert_eq!(record.held(), None);
}

/// A person who turned recovery on for an Agent on an account the list
/// leaves out lets it move to the listed accounts; their later pin keeps it
/// on its account again.
#[tokio::test]
async fn an_unlisted_source_with_recovery_turned_on_follows_that_choice() {
    let root = TempDir::new().unwrap();
    let store = initialized_with(
        &root.path().join("unlisted-on.sqlite"),
        policy_without_the_source(),
        vec![super::failure::failure_row(1, Some("usage_limit"))],
    )
    .await;
    let agent_id = interaction_binding().agent_id;
    store
        .put_agent_recovery_pin(&agent_id, false, 200)
        .await
        .unwrap();
    assert_eq!(store.agent_recovery_kept(&agent_id).await.unwrap(), None);
    assert!(store.agent_recovery_kept_agents().await.unwrap().is_empty());
    let record = prepare(&store).await;
    assert!(!record.unlisted);
    assert_eq!(
        record.target.as_ref().unwrap().profile,
        policy_without_the_source().accounts[0].profile
    );
    store
        .put_agent_recovery_pin(&agent_id, true, 250)
        .await
        .unwrap();
    assert_eq!(
        store.agent_recovery_kept(&agent_id).await.unwrap(),
        Some(dure_app::AgentRecoveryHoldV1::Pinned)
    );
}

/// With switching accounts off, nothing is held for its account.
#[tokio::test]
async fn an_unlisted_source_is_not_held_when_switching_is_off() {
    let root = TempDir::new().unwrap();
    let store = initialized_with(
        &root.path().join("unlisted-off.sqlite"),
        ProviderRecoveryPolicyPutV1 {
            enabled: false,
            continue_after_reset: true,
            ..policy_without_the_source()
        },
        vec![super::failure::failure_row(1, Some("usage_limit"))],
    )
    .await;
    let agent_id = interaction_binding().agent_id;
    assert_eq!(store.agent_recovery_kept(&agent_id).await.unwrap(), None);
    assert!(store.agent_recovery_kept_agents().await.unwrap().is_empty());
}

fn other_provider() -> dure_app::ProviderIdV1 {
    let own = interaction_binding().provider_id;
    let other = if own.as_str() == "claude" {
        "codex"
    } else {
        "claude"
    };
    dure_app::ProviderIdV1::new(other).unwrap()
}

/// `policy`, whose Chats may also go on with another provider's login.
fn going_on(policy: ProviderRecoveryPolicyPutV1) -> ProviderRecoveryPolicyPutV1 {
    ProviderRecoveryPolicyPutV1 {
        go_on_with: Some(vec![ProviderRecoveryAccountV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: other_provider(),
                reference_id: "credential.elsewhere".into(),
                credential_generation: "credential-generation-elsewhere".into(),
            },
            name: "Elsewhere".into(),
        }]),
        ..policy
    }
}

/// An agent goes on with another provider only once no account of its own is
/// left, and a target elsewhere that turns out unusable leaves it where it
/// would have been without one (#2857).
#[tokio::test]
async fn another_providers_login_comes_after_every_account_of_its_own() {
    let root = TempDir::new().unwrap();
    let store = initialized_with(
        &root.path().join("store.sqlite"),
        going_on(policy()),
        vec![super::failure::failure_row(1, Some("usage_limit"))],
    )
    .await;
    let record = prepare(&store).await;
    let own = record.target.clone().unwrap().profile;
    assert_eq!(own.provider_id, interaction_binding().provider_id);
    let others: Vec<_> = policy()
        .accounts
        .into_iter()
        .map(|account| account.profile)
        .filter(|profile| profile.reference_id != "credential.account-a")
        .collect();
    let reselect = async |unusable: Vec<ProviderCredentialProfileV1>| {
        store
            .reselect_agent_recovery_target(
                &record.attempt_id,
                &AgentRecoverySetAsideV1 {
                    unusable,
                    ..AgentRecoverySetAsideV1::default()
                },
                &[],
                None,
                301,
                None,
            )
            .await
            .unwrap()
            .into_conversation()
            .unwrap()
    };
    let moved = reselect(others).await;
    let elsewhere = moved.target.clone().unwrap().profile;
    assert_eq!(elsewhere.provider_id, other_provider());
    assert_eq!(moved.stopped, None);
    let none = reselect(vec![elsewhere]).await;
    assert_eq!(none.target, None);
    assert_eq!(none.stopped, Some(AgentRecoveryStopV1::Exhausted));
}

/// Settings keep the ticked accounts while switching between them is off, and
/// the check before a move picks none of them either.
#[tokio::test]
async fn with_switching_off_no_check_moves_an_agent_to_an_account_of_its_own() {
    let root = TempDir::new().unwrap();
    let store = initialized_with(
        &root.path().join("store.sqlite"),
        going_on(ProviderRecoveryPolicyPutV1 {
            enabled: false,
            ..policy()
        }),
        vec![super::failure::failure_row(1, Some("usage_limit"))],
    )
    .await;
    let record = store
        .prepare_agent_recovery(&interaction_binding().agent_id, 300, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.other_provider(), Some(&other_provider()));
    let checked = store
        .reselect_agent_recovery_target(
            record.attempt_id(),
            &AgentRecoverySetAsideV1::default(),
            &[],
            None,
            301,
            None,
        )
        .await
        .unwrap();
    assert_eq!(checked.other_provider(), Some(&other_provider()));
}

/// A login elsewhere that failed is recorded even if its provider was taken off
/// meanwhile, so the next account starts under an operation of its own.
#[tokio::test]
async fn a_failed_login_elsewhere_counts_after_its_provider_was_taken_off() {
    let root = TempDir::new().unwrap();
    let off = || ProviderRecoveryPolicyPutV1 {
        enabled: false,
        ..policy()
    };
    let store = initialized_with(
        &root.path().join("store.sqlite"),
        going_on(off()),
        vec![super::failure::failure_row(1, Some("usage_limit"))],
    )
    .await;
    let record = store
        .prepare_agent_recovery(&interaction_binding().agent_id, 300, None)
        .await
        .unwrap()
        .unwrap();
    let elsewhere = record.target().unwrap().profile.clone();
    let saved = store
        .provider_recovery_policy(record.provider_id())
        .await
        .unwrap()
        .unwrap();
    store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                expected_revision: saved.revision,
                idempotency_key: "no-longer-elsewhere".into(),
                go_on_with: Some(Vec::new()),
                ..off()
            },
            301,
        )
        .await
        .unwrap();
    let failed = store
        .reselect_agent_recovery_target(
            record.attempt_id(),
            &AgentRecoverySetAsideV1 {
                unusable: vec![elsewhere.clone()],
                ..AgentRecoverySetAsideV1::default()
            },
            &[],
            Some("agent_runtime_repair_required"),
            302,
            None,
        )
        .await
        .unwrap();
    assert_eq!(failed.unusable_targets(), [elsewhere]);
}

/// Switching between its own accounts can be off: the agent still goes on
/// elsewhere at a limit, never because its login signed out, and never for a
/// limit from before its person allowed it.
#[tokio::test]
async fn going_on_elsewhere_stands_alone_and_covers_limits_only() {
    let alone = || {
        going_on(ProviderRecoveryPolicyPutV1 {
            enabled: false,
            accounts: Vec::new(),
            ..policy()
        })
    };
    for (reason, moves) in [("usage_limit", true), ("authentication_failed", false)] {
        let root = TempDir::new().unwrap();
        let store = initialized_with(
            &root.path().join("store.sqlite"),
            alone(),
            vec![super::failure::failure_row(1, Some(reason))],
        )
        .await;
        let target = store
            .prepare_agent_recovery(&interaction_binding().agent_id, 300, None)
            .await
            .unwrap()
            .and_then(|attempt| attempt.other_provider().cloned());
        assert_eq!(target, moves.then(other_provider), "{reason}");
    }
}

/// Reading held reasons for 50 waiting Agents on one provider reads that
/// provider's recovery policy, registered accounts, and account names once
/// rather than once per waiting Agent (#4643).
#[tokio::test]
async fn fifty_waiting_agents_read_policy_and_accounts_once_per_provider() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("fifty-waits.sqlite")).await;
    let provider_id = interaction_binding().provider_id;
    let profiles = policy().accounts;
    store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider_id.clone(),
                expected_revision: 0,
                idempotency_key: "fifty-waits-policy".into(),
                enabled: true,
                accounts: vec![profiles[0].clone()],
                continue_after_reset: true,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Org X".into(),
                    accounts: vec![
                        profiles[0].profile.reference_id.clone(),
                        profiles[2].profile.reference_id.clone(),
                    ],
                }],
                go_on_with: None,
                terminals_go_on_with: None,
            },
            100,
        )
        .await
        .unwrap();
    for index in 0..50usize {
        let agent_id = AgentIdV1::new(format!("waiting-agent-{index:02}")).unwrap();
        store
            .upsert_agent(&dure_app::AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: dure_app::WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: provider_id.clone(),
                display_name: format!("Waiter {index}"),
                created_at_ms: 10 + index as i64,
                updated_at_ms: 10 + index as i64,
            })
            .await
            .unwrap();
        store
            .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                provider_id: provider_id.clone(),
                interaction_profile: AgentInteractionProfileV1::NativeCli,
                execution_profile: profiles[0].execution_profile(),
                permission_mode: ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 100,
            })
            .await
            .unwrap();
        let binding = dure_app::SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: dure_app::RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: format!("session-{index}"),
            provider_conversation_id: Some(format!("conversation-{index}")),
            credential_reference_id: Some(profiles[0].profile.reference_id.clone()),
            binding_generation: 1,
            bound_at_ms: 4,
        };
        store.upsert_session_binding(&binding).await.unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(
                &dure_app::AgentCheckpointBindingAuthorityV1 {
                    schema_version: dure_app::AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                    binding,
                    runtime_workspace_id: "workspace-1".into(),
                    runner_principal: "runner-principal-1".into(),
                    runner_instance: "runner-instance-1".into(),
                    channel_epoch: "1".into(),
                    host_instance_id: "host-instance-1".into(),
                    terminal_epoch: format!("epoch-{index}"),
                    updated_at_ms: 100,
                },
            )
            .await
            .unwrap();
        let failure = dure_app::AgentNativeTurnFailureV1 {
            terminal_epoch: format!("epoch-{index}"),
            attention_id: format!("limit-{index}"),
            reason: dure_app::AgentTurnFailureReasonV1::UsageLimit,
            observed_at_ms: 200,
            turn_completed_count: None,
            limit_resets_at_ms: Some(1_000_000),
            source_credential_generation: None,
            go_on_window: None,
        };
        let attempt = store
            .prepare_agent_recovery(&agent_id, 200, Some((&failure).into()))
            .await
            .unwrap()
            .unwrap();
        assert!(attempt.resume_at_ms().is_some());
    }

    let (holds, policy_reads, account_reads, name_reads) =
        store.wait_holds_with_read_counts().await.unwrap();
    assert_eq!(holds.len(), 50);
    assert!(holds.iter().all(|hold| {
        hold.reason == dure_app::AgentRecoveryHoldV1::OutsideGroup
            && hold.account.as_deref() == Some(profiles[0].name.as_str())
    }));
    assert_eq!(policy_reads, 1, "policy must be read once per provider");
    assert_eq!(
        account_reads, 1,
        "registered accounts must be read once per provider"
    );
    assert_eq!(
        name_reads, 1,
        "account names must be read once per provider"
    );
}

/// What a recovery gives its agent again is read when its turn is prepared
/// (#4399). A message its sender deleted while the recovery waited for the
/// reset is not given again (#5119): a turn that took nothing else is told
/// to continue.
#[tokio::test]
async fn a_recovery_gives_no_message_its_sender_deleted_while_it_waited() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("deleted-recovery.sqlite");
    let input = start_turn().client_message_id;
    let store = initialized_with(
        &path,
        continue_policy(),
        vec![
            reset_evidence(1, input.as_str(), 10_000),
            limit_failure(2, input.as_str()),
        ],
    )
    .await;
    let waits = prepare(&store).await;
    assert_eq!(waits.input, start_turn().input);

    let session = start_turn().interaction_session_id;
    let withdrawn = store.withdraw_held_agent_input(&session, &input, 250);
    withdrawn.await.unwrap();
    let said = store.say_agent_input_deleted(&session, &input, 250);
    assert!(said.await.unwrap());
    let sent = store
        .prepare_agent_recovery_turn(&waits.attempt_id, waits.resume_at_ms.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        sent.intent.input,
        "Your previous turn stopped at a usage limit. Continue where you left off."
    );
}

#[tokio::test]
async fn agents_with_recovery_skips_closed_parked_hibernated_and_native_chats() {
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("recovery-candidates.sqlite")).await;
    let agent_id = interaction_binding().agent_id;

    // Open structured chat with active recovery policy is included.
    assert!(
        store
            .agents_with_recovery()
            .await
            .unwrap()
            .contains(&agent_id)
    );

    // Hibernated (`source_stopped`) chat with no unfinished attempt is excluded.
    let plan = {
        let source = store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap();
        let (operation_id, idempotency_key) =
            agent_runtime_transition_identity("hibernate-chat").unwrap();
        AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id,
            idempotency_key,
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: interaction_binding(),
            },
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: AgentProviderConversationPlanV1::from_option(
                interaction_binding().provider_conversation_ref,
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: interaction_binding().execution_profile,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 200,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        }
    };
    store
        .admit_deferred_agent_runtime_transition(&plan)
        .await
        .unwrap();
    store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: plan.operation_id.clone(),
            expected_journal_revision: 1,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 210,
        })
        .await
        .unwrap();
    assert!(
        !store
            .agents_with_recovery()
            .await
            .unwrap()
            .contains(&agent_id),
        "a hibernated chat with no unfinished recovery attempt must not be scanned"
    );

    // Parked (`repair_required`) chat with no unfinished attempt is excluded.
    sqlx::query(
        "UPDATE agent_runtime_transitions SET state = 'repair_required' WHERE operation_id = ?1",
    )
    .bind(plan.operation_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(
        !store
            .agents_with_recovery()
            .await
            .unwrap()
            .contains(&agent_id),
        "a parked repair_required chat with no unfinished attempt must not be scanned"
    );

    // An unfinished recovery attempt still keeps the agent included even while
    // a transition is active.
    sqlx::query(
        "INSERT INTO agent_recoveries (attempt_id, agent_id, record_json) \
         VALUES ('unfinished-attempt', ?1, '{\"stopped\":null}')",
    )
    .bind(agent_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(
        store
            .agents_with_recovery()
            .await
            .unwrap()
            .contains(&agent_id),
        "an unfinished recovery attempt must always remain in agents_with_recovery"
    );
    sqlx::query("DELETE FROM agent_recoveries WHERE attempt_id = 'unfinished-attempt'")
        .execute(&store.pool)
        .await
        .unwrap();

    // Clear active transition and mark the chat effectively closed.
    sqlx::query("DELETE FROM agent_runtime_transitions WHERE operation_id = ?1")
        .bind(plan.operation_id.as_str())
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(
        store
            .agents_with_recovery()
            .await
            .unwrap()
            .contains(&agent_id)
    );
    sqlx::query(
        "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
         journal_revision, record_json, created_at_ms, updated_at_ms) \
         VALUES ('close-chat-1', 'close-chat-key-1', ?1, 'stopped', 2, \
                 '{\"intent\":{\"source\":{\"revision\":1}}}', 300, 310)",
    )
    .bind(agent_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(
        !store
            .agents_with_recovery()
            .await
            .unwrap()
            .contains(&agent_id),
        "an effectively closed chat must not be scanned by agents_with_recovery"
    );

    // Removing the close and switching the agent's selection to native_cli also
    // excludes its old structured session from the conversation recovery scan.
    sqlx::query("DELETE FROM agent_runtime_closes WHERE operation_id = 'close-chat-1'")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE agent_runtime_selections SET interaction_profile = 'native_cli' WHERE agent_id = ?1",
    )
    .bind(agent_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(
        !store
            .agents_with_recovery()
            .await
            .unwrap()
            .contains(&agent_id),
        "a native_cli agent's historical chat session must not be scanned for conversation recovery"
    );
}

#[tokio::test]
async fn recovery_carries_the_private_input_check_only_for_the_original_words() {
    use sha2::{Digest as _, Sha256};
    let root = TempDir::new().unwrap();
    let store = initialized(&root.path().join("recovery.sqlite")).await;
    let original = start_turn();
    let session = original.interaction_session_id.as_str();
    let digest = Sha256::digest(original.input.as_bytes()).to_vec();
    store
        .mark_cloud_input(
            session,
            original.client_message_id.as_str(),
            Some(&digest),
            0,
        )
        .await
        .unwrap();
    let record = prepare(&store).await;
    switch(&store, &record, &record.attempt_id).await;
    let retry = store
        .prepare_agent_recovery_turn(&record.attempt_id, 400)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retry.intent.input, original.input);
    assert_eq!(
        store
            .cloud_input_mark(session, retry.intent.client_message_id.as_str())
            .await
            .unwrap(),
        Some(digest)
    );
}
