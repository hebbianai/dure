//! Waking through a backend update, with the launch ledger and the journal
//! on disk and the provider and broker at their fixture boundaries.
use super::*;
use crate::agent_runtime_transition_apply::{TransitionDriveOutcome, drive_locked};
use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE as HELD;

async fn updated_backend(old: &crate::ServiceState, chat: &Fixture) -> crate::ServiceState {
    use crate::service_fixture::reopen_goal_runtime_fixture;

    let mut state = reopen_goal_runtime_fixture(old, &chat.base().join("domain.sqlite")).await;
    state.hmux_identity.discovery_root = chat.manager.configuration.discovery_root.clone();
    let mut config = chat.manager.configuration.clone();
    config
        .backend_generation
        .clone_from(&state.descriptor.generation);
    config.provider_launcher_executable = chat.base().join("new-launcher");
    write_fixture_executable(&config.provider_launcher_executable, "#!/bin/sh\nexit 97\n");
    state.credential_profiles = Arc::new(ProviderCredentialProfileRegistry::new(
        chat.base().join("home"),
        Arc::clone(&state.store),
    ));
    let manager = ManagedStructuredRuntimeManager::new(
        config,
        Arc::clone(&state.credential_profiles),
        Arc::clone(state.agent_conversations.service()),
        Arc::clone(&state.agent_conversation_runtimes),
        Arc::clone(&state.store),
    );
    let mut runtimes =
        crate::structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(chat.selection.provider_id.clone(), Arc::new(manager))
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);

    state
}

#[tokio::test]
async fn an_update_during_wake_adopts_the_running_chat_in_one_pass() {
    use crate::service_fixture::goal_runtime_fixture;

    let (_root, mut old) = goal_runtime_fixture().await;
    let chat = driver_fixture(
        ManagedProviderKind::Codex,
        None,
        Some("completed"),
        Some(&mut old),
    )
    .await;
    let state = updated_backend(&old, &chat).await;
    let agent = &chat.selection.agent_id;
    let _guard = state.agent_operations.acquire(agent).await;
    let wake = state
        .store
        .active_agent_runtime_transition(agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(wake.journal_revision, 3);
    let outcome = drive_locked(&state, wake, None).await;
    assert!(
        matches!(outcome, Ok(TransitionDriveOutcome::Committed(_))),
        "{outcome:?}"
    );
    let crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable { authority, .. } =
        crate::agent_runtime_projection::read_locked(&state, agent)
            .await
            .unwrap()
    else {
        panic!("wake did not commit")
    };
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = *authority else {
        panic!("expected Chat")
    };
    assert!(binding.same_runtime_authority(&chat.binding));
    assert_eq!(
        binding.provider_conversation_ref.as_deref(),
        Some("thread-left")
    );
    assert_eq!(chat.asked("thread/resume"), 1);
    assert!(!chat.stopped());
    assert!(
        !chat
            .hmux_calls()
            .contains(MANAGED_CREATE_ADVANCE_BROKER_SUBCOMMAND)
    );
    assert_eq!(
        LocalSessionCatalog::new(&chat.manager.configuration.discovery_root)
            .list()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_wake_held_by_another_session_names_it_once_and_leaves_it_alone() {
    use crate::agent_runtime_transition_apply::{
        AgentRuntimeInspectBodyV1,
        deferred::{WakeBodyV1, wake},
        inspect_projection,
    };
    use hmux_client::recovery_journal::managed_create_ledger::{
        ManagedCreateLedgerState, reserve_with_rehost_recipe_and_conversation,
    };

    let (_root, old) = crate::service_fixture::goal_runtime_fixture().await;
    let chat = fixture(None, "completed").await;
    let state = updated_backend(&old, &chat).await;
    let agent = &chat.selection.agent_id;
    let asleep = crate::service_fixture::put_to_rest(&state, agent, "rest").await;
    let session = "session-0123456789abcdef0123456789abcdef";
    let conversation =
        hmux_client::ProviderConversationIdentitySeed::new("codex", "thread-left").unwrap();
    let ManagedCreateLedgerState::Prepared(mut other) =
        reserve_with_rehost_recipe_and_conversation(
            &state.hmux_identity.discovery_root,
            "another-workspace",
            session,
            "other-start",
            &"a".repeat(64),
            None,
            Some(&conversation),
        )
        .unwrap()
    else {
        panic!("expected a writer")
    };
    other.checkpoint_pre_spawn_absence().unwrap();
    drop(other);
    frame(
        &chat.hmux_runtime.with_extension("advance"),
        &hmux_client::ManagedCreateAdvanceBrokerResponse::refused(HELD, "held"),
    );
    let mut body = WakeBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
        operation_id: asleep.intent.operation_id,
        expected_journal_revision: asleep.journal_revision,
        expected_provider_conversation_ref: Some("thread-left".into()),
        message: None,
    };
    let _ = backend_log::take_recorded();
    let first = wake(&state, "first", body.clone()).await.unwrap_err();
    assert_eq!(first.code, HELD, "{first:?}");
    let step = state
        .store
        .active_agent_runtime_transition(agent)
        .await
        .unwrap()
        .unwrap();
    body.expected_journal_revision = step.journal_revision;
    for _ in 0..2 {
        let _guard = state.agent_operations.acquire(agent).await;
        assert_eq!(
            drive_locked(&state, step.clone(), None).await.unwrap_err(),
            HELD
        );
    }
    let inspect = || {
        inspect_projection(
            &state,
            AgentRuntimeInspectBodyV1 {
                schema_version: 1,
                agent_id: agent.clone(),
            },
        )
    };
    let observed = serde_json::to_value(inspect().await.unwrap()).unwrap();
    assert_eq!(observed["conversationHolderSessionId"], session);
    let refusal = wake(&state, "new-wake", body).await.unwrap_err();
    assert_eq!(refusal.code, HELD);
    assert_eq!(
        refusal.details.unwrap()["conversationHolderSessionId"],
        session
    );
    assert!(!chat.stopped());
    let logged: Vec<_> = backend_log::take_recorded()
        .into_iter()
        .filter(|event| event.name() == "chat_wake_blocked")
        .collect();
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].field("session"), Some(&json!(session)));
    assert_eq!(logged[0].field("cause"), Some(&json!(HELD)));

    use hmux_client::recovery_journal::managed_create_ledger::{
        ManagedCreateReconcileLedgerState, reconcile_identity,
    };
    let launch = hmux_client::ManagedCreateReconcileRequest::new(
        "other-start",
        session,
        "another-workspace",
    )
    .unwrap();
    let ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(mut other) =
        reconcile_identity(&state.hmux_identity.discovery_root, &launch).unwrap()
    else {
        panic!("the other session was changed")
    };
    other.abandon_before_completion().unwrap();
    drop(other);
    let freed = serde_json::to_value(inspect().await.unwrap()).unwrap();
    assert!(freed.get("conversationHolderSessionId").is_none());

    // Another update after the refusal changes the command. No Hmux
    // generation was created for this target before the refusal.
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .unwrap()
        .unwrap();
    let files = runtime_files(&chat.manager.configuration, &binding).unwrap();
    let mut prepared: Value =
        serde_json::from_slice(&fs::read(&files.managed_create_identity).unwrap()).unwrap();
    prepared["requestDigest"] = json!(digest("earlier launcher"));
    fs::write(
        &files.managed_create_identity,
        serde_json::to_vec(&prepared).unwrap(),
    )
    .unwrap();
    let workspace = state
        .store
        .agent(agent)
        .await
        .unwrap()
        .unwrap()
        .workspace_id;
    let (_host, receipt) =
        crate::managed_create_recovery_test_support::publish_completed_successor_with_capabilities(
            &state.hmux_identity.discovery_root,
            workspace.as_str(),
            &files.session_id,
            &files.idempotency_key,
            CODEX_PROVIDER_ID,
            &[
                hmux_host::local_protocol::MANAGED_PROVIDER_CONVERSATION_FENCED_STOP_CAPABILITY,
                hmux_client::PROVIDER_STATE_ENVIRONMENT_CAPABILITY,
            ],
        );
    frame(
        &chat.hmux_runtime.with_extension("advance"),
        &hmux_client::ManagedCreateAdvanceBrokerResponse::Current(Box::new(receipt)),
    );
    app_server(
        &files.endpoint,
        &exact_directory(&chat.base().join("workspace-0")).unwrap(),
        &chat.base().join("home/accounts/codex-a"),
        None,
        "completed",
        None,
        Arc::clone(&chat.asked),
        Arc::clone(&chat.asked_notify),
        (chat.held.subscribe(), chat.refused.subscribe()),
    );
    let before = chat.hmux_calls().lines().count();
    let state = Arc::new(state);
    let recovery = tokio::spawn(crate::agent_runtime_recovery::run(Arc::clone(&state)));
    let stable = timeout(Duration::from_secs(5), async {
        loop {
            let _guard = state.agent_operations.acquire(agent).await;
            if let crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
                authority,
                ..
            } = crate::agent_runtime_projection::read_locked(&state, agent)
                .await
                .unwrap()
            {
                break *authority;
            }
            drop(_guard);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    recovery.abort();
    let Ok(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: resumed }) = stable else {
        panic!(
            "wake still pending: {:?} {:?}",
            chat.hmux_calls(),
            chat.asked_methods()
        )
    };
    assert!(resumed.same_runtime_authority(&binding));
    assert_eq!(
        resumed.provider_conversation_ref.as_deref(),
        Some("thread-left")
    );
    assert_eq!(
        chat.hmux_calls()
            .lines()
            .skip(before)
            .filter(|call| *call == MANAGED_CREATE_ADVANCE_BROKER_SUBCOMMAND)
            .count(),
        1
    );
    assert!(!chat.stopped());
}

#[tokio::test]
async fn a_stable_chat_refused_by_a_writer_still_waits_for_a_person() {
    let (_root, old) = crate::service_fixture::goal_runtime_fixture().await;
    let chat = fixture(None, "completed").await;
    let state = updated_backend(&old, &chat).await;
    chat.answer_creates(&hmux_client::ManagedCreateAdvanceBrokerResponse::refused(
        HELD, "held",
    ));
    let error = chat
        .manager
        .attach_existing_runtime(&chat.selection, &chat.binding)
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::ExplicitRecoveryRequired, "{error:?}");
    assert_eq!(error.code, CREATE_REJECTED);
    assert!(crate::agent_runtime_recovery::keep_refusal(&state, &chat.binding, &error).await);
}

#[tokio::test]
async fn a_replacement_refused_by_a_writer_still_requires_repair() {
    let (_root, old) = crate::service_fixture::goal_runtime_fixture().await;
    let chat = fixture(None, "completed").await;
    let state = updated_backend(&old, &chat).await;
    let agent = &chat.selection.agent_id;
    let _guard = state.agent_operations.acquire(agent).await;
    let stopped =
        crate::service_fixture::stop_for_replacement(&state, agent, "change", false).await;
    chat.answer_creates(&hmux_client::ManagedCreateAdvanceBrokerResponse::refused(
        HELD, "held",
    ));
    let outcome = drive_locked(&state, stopped, None).await;
    assert!(
        matches!(outcome, Ok(TransitionDriveOutcome::RepairRequired)),
        "{outcome:?}"
    );
    assert!(
        chat.hmux_calls()
            .contains(MANAGED_CREATE_ADVANCE_BROKER_SUBCOMMAND)
    );
}

#[tokio::test]
async fn a_pending_launch_logs_the_reason_once_without_inventing_a_holder() {
    use crate::agent_runtime_transition_apply::deferred::{WakeBodyV1, wake};
    let (_root, old) = crate::service_fixture::goal_runtime_fixture().await;
    let chat = fixture(None, "completed").await;
    let state = updated_backend(&old, &chat).await;
    let agent = &chat.selection.agent_id;
    let asleep = crate::service_fixture::put_to_rest(&state, agent, "rest").await;
    chat.answer_creates(&hmux_client::ManagedCreateAdvanceBrokerResponse::Pending);
    let _ = backend_log::take_recorded();
    let first = wake(
        &state,
        "first",
        WakeBodyV1 {
            schema_version: 1,
            agent_id: agent.clone(),
            operation_id: asleep.intent.operation_id,
            expected_journal_revision: asleep.journal_revision,
            expected_provider_conversation_ref: Some("thread-left".into()),
            message: None,
        },
    )
    .await
    .unwrap_err();
    let _guard = state.agent_operations.acquire(agent).await;
    let step = state
        .store
        .active_agent_runtime_transition(agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.code, "managed_provider_recovery_pending");
    assert_eq!(
        drive_locked(&state, step, None).await.unwrap_err(),
        first.code
    );
    let logged: Vec<_> = backend_log::take_recorded()
        .into_iter()
        .filter(|event| event.name() == "chat_wake_blocked")
        .collect();
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].field("cause"), Some(&json!(first.code)));
    assert_eq!(logged[0].field("session"), None);
}
