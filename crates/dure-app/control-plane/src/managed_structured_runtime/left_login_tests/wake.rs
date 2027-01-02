//! Waking through a backend update, with the launch ledger and the journal
//! on disk and the provider and broker at their fixture boundaries.
use super::*;
use crate::agent_runtime_transition_apply::{TransitionDriveOutcome, drive_locked};
use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE as HELD;

pub(super) fn publish_target(
    root: &std::path::Path,
    workspace: &str,
    session: &str,
    launch: &str,
) -> (LifetimeLock, hmux_client::ManagedCreateReceipt) {
    crate::managed_create_recovery_test_support::publish_completed_successor_with_capabilities(
        root,
        workspace,
        session,
        launch,
        CODEX_PROVIDER_ID,
        &[
            hmux_host::local_protocol::MANAGED_PROVIDER_CONVERSATION_FENCED_STOP_CAPABILITY,
            hmux_client::PROVIDER_STATE_ENVIRONMENT_CAPABILITY,
        ],
    )
}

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

type Interrupted = (
    TempDir,
    Fixture,
    crate::ServiceState,
    AgentRuntimeTransitionRecordV1,
);

async fn interrupted(received: bool) -> Interrupted {
    interrupted_with_seed(received, Some("thread-left")).await
}

async fn interrupted_with_seed(received: bool, seed: Option<&str>) -> Interrupted {
    use crate::service_fixture::goal_runtime_fixture;

    let (root, mut old) = goal_runtime_fixture().await;
    let mut chat = driver_fixture(
        ManagedProviderKind::Codex,
        None,
        Some("completed"),
        Some(&mut old),
        seed,
    )
    .await;
    if received {
        let (mut launch, receipt) = chat.released.take().unwrap();
        launch.complete(receipt).unwrap();
    } else {
        frame(
            &chat.hmux_runtime.with_extension("create-reconcile"),
            &ManagedCreateReconcileBrokerResponse::Pending,
        );
    }
    let state = updated_backend(&old, &chat).await;
    let agent = &chat.selection.agent_id;
    let wake = state
        .store
        .active_agent_runtime_transition(agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(wake.journal_revision, 3);
    (root, chat, state, wake)
}

#[tokio::test]
async fn wake_accepts_the_first_conversation_allocated_after_a_fresh_launch() {
    let (_root, chat, state, wake) = interrupted_with_seed(true, None).await;
    let _guard = state
        .agent_operations
        .acquire(&chat.selection.agent_id)
        .await;
    assert!(matches!(
        drive_locked(&state, wake, None).await,
        Ok(TransitionDriveOutcome::Committed(_))
    ));
    assert_eq!(chat.asked("thread/resume"), 1);
    assert!(chat.hmux_calls().is_empty());
}

#[tokio::test]
async fn an_update_during_wake_adopts_the_running_chat_in_one_pass() {
    let (_root, chat, state, wake) = interrupted(true).await;
    let agent = &chat.selection.agent_id;
    let _guard = state.agent_operations.acquire(agent).await;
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
async fn an_adopted_chat_that_temporarily_refuses_attach_keeps_its_session() {
    let (_root, chat, state, wake) = interrupted(true).await;
    let _guard = state
        .agent_operations
        .acquire(&chat.selection.agent_id)
        .await;
    chat.refused.send_replace(Some("thread/resume"));
    assert_eq!(
        drive_locked(&state, wake.clone(), None).await.unwrap_err(),
        "managed_provider_attach_pending"
    );
    assert!(!chat.stopped());
    chat.refused.send_replace(None);
    let outcome = drive_locked(&state, wake, None).await;
    assert!(
        matches!(outcome, Ok(TransitionDriveOutcome::Committed(_))),
        "{outcome:?}"
    );
    assert!(chat.hmux_calls().is_empty(), "{}", chat.hmux_calls());
}

fn driver_session(chat: &Fixture) -> hmux_host::local_discovery::SessionDiscovery {
    use hmux_host::local_discovery::DiscoveryKey;
    let root = &chat.manager.configuration.discovery_root;
    let fence = chat.descriptor.fence().unwrap();
    DiscoveryRoot::open(root)
        .unwrap()
        .open_session(
            DiscoveryKey::new(
                &fence.workspace_id,
                &fence.session_id,
                &fence.runner_instance,
                fence.channel_epoch,
            )
            .unwrap(),
        )
        .unwrap()
}

#[tokio::test]
async fn an_unreadable_manifest_never_authorizes_retiring_a_running_chat() {
    let (_root, chat, state, wake) = interrupted(true).await;
    let _guard = state
        .agent_operations
        .acquire(&chat.selection.agent_id)
        .await;
    let manifest = driver_session(&chat).manifest_path();
    let hidden = manifest.with_extension("hidden");
    fs::rename(&manifest, &hidden).unwrap();
    assert_eq!(
        drive_locked(&state, wake.clone(), None).await.unwrap_err(),
        DISCOVERY_UNAVAILABLE
    );
    fs::rename(&hidden, &manifest).unwrap();
    let outcome = drive_locked(&state, wake, None).await;
    assert!(
        matches!(outcome, Ok(TransitionDriveOutcome::Committed(_))),
        "{outcome:?}"
    );
    assert!(chat.hmux_calls().is_empty());
}

#[tokio::test]
async fn a_late_launch_receipt_is_adopted_without_stopping_the_host() {
    let (_root, mut chat, state, wake) = interrupted(false).await;
    let _guard = state
        .agent_operations
        .acquire(&chat.selection.agent_id)
        .await;
    let _ = backend_log::take_recorded();
    for _ in 0..2 {
        assert_eq!(
            drive_locked(&state, wake.clone(), None).await.unwrap_err(),
            WAITING_FOR_RECEIPT
        );
    }
    assert_eq!(
        backend_log::take_recorded()
            .into_iter()
            .filter(|event| event.name() == "chat_wake_blocked"
                && event.field("cause") == Some(&json!(WAITING_FOR_RECEIPT)))
            .count(),
        1
    );
    let (mut launch, receipt) = chat.released.take().unwrap();
    launch.complete(receipt).unwrap();
    let outcome = drive_locked(&state, wake, None).await;
    assert!(
        matches!(outcome, Ok(TransitionDriveOutcome::Committed(_))),
        "{outcome:?}"
    );
    assert_eq!(chat.asked("thread/resume"), 1);
    assert_eq!(
        chat.hmux_calls().lines().collect::<Vec<_>>(),
        vec![MANAGED_CREATE_RECONCILE_BROKER_SUBCOMMAND; 2]
    );
}

#[tokio::test]
async fn a_completed_launch_that_exited_before_the_update_advances_once() {
    recover_exited_launch(ExitCase::Current, "provider_exit").await;
}

#[tokio::test]
async fn an_archived_exit_before_the_update_advances_once() {
    recover_exited_launch(ExitCase::Archived, "provider_exit").await;
}

#[tokio::test]
async fn an_exited_launch_with_incomplete_cleanup_can_still_wake() {
    recover_exited_launch(
        ExitCase::Current,
        "provider_exit; process_session_cleanup_incomplete",
    )
    .await;
}

#[tokio::test]
async fn wake_finishes_the_retirement_interrupted_before_archival() {
    recover_exited_launch(ExitCase::Interrupted, "provider_exit").await;
}

#[tokio::test]
async fn wake_finishes_interrupted_retirement_even_without_a_create_receipt() {
    recover_exited_launch(ExitCase::BeforeReceipt, "provider_exit").await;
}

enum ExitCase {
    BeforeReceipt,
    Current,
    Archived,
    Interrupted,
}

async fn recover_exited_launch(case: ExitCase, reason: &str) {
    use hmux_host::local_discovery::{DiscoveryManifest, ExitedManifest};
    use hmux_host::provider_epoch::{ExitTombstone, ProviderExitKind};
    let (_root, mut chat, state, wake) =
        interrupted(!matches!(case, ExitCase::BeforeReceipt)).await;
    let _guard = state
        .agent_operations
        .acquire(&chat.selection.agent_id)
        .await;
    let root = &state.hmux_identity.discovery_root;
    let fence = chat.descriptor.fence().unwrap();
    let session = driver_session(&chat);
    let DiscoveryManifest::Ready(ready) = session.read_manifest().unwrap() else {
        panic!("driver was running")
    };
    session
        .publish_exited(
            &chat.host,
            ExitedManifest {
                common: ready.common,
                tombstone: Box::new(ExitTombstone {
                    provider_conversation_identity: None,
                    fence,
                    provider_process: ready.provider_process,
                    exit: hmux_session_protocol::Exit {
                        final_output_seq: ready.ready_output_seq,
                        exit_code: Some(0),
                        platform_status: None,
                        reason: reason.into(),
                    },
                    exit_kind: ProviderExitKind::Normal,
                    created_unix_ms: 4,
                    failure: None,
                }),
                endpoint: ready.endpoint,
                capability_token: ready.capability_token,
                exited_unix_ms: 4,
            },
        )
        .unwrap();
    if matches!(case, ExitCase::Interrupted | ExitCase::BeforeReceipt) {
        use hmux_client::recovery_journal::managed_create_ledger::{
            ManagedCreateSuccessorChainResolution as Chain, resolve_successor_chain,
        };
        let files = runtime_files(&chat.manager.configuration, &chat.binding).unwrap();
        let launch = hmux_client::ManagedCreateReconcileRequest::new(
            files.idempotency_key,
            files.session_id,
            &chat.descriptor.workspace_id,
        )
        .unwrap();
        // While the Host still owns its lifetime lock, the first attempt
        // checkpoints the exact exit but cannot finalize retirement.
        let chain = resolve_successor_chain(root, &launch).unwrap();
        if matches!(case, ExitCase::BeforeReceipt) {
            use hmux_client::{
                ExitedSessionRetirementGeneration, ExitedSessionRetirementMode,
                ExitedSessionRetirementTarget, LocalSession,
            };
            let exited = LocalSession::from_manifest(session.read_manifest().unwrap()).unwrap();
            let generation =
                ExitedSessionRetirementGeneration::from_descriptor(exited.descriptor()).unwrap();
            let target = ExitedSessionRetirementTarget::new(
                launch.workspace_id(),
                launch.session_id(),
                None,
            )
            .with_generation(generation);
            LocalSessionCatalog::new(root)
                .retire_exited_sessions(vec![target], ExitedSessionRetirementMode::Apply)
                .unwrap();
        } else {
            assert!(chain.reconcile_completed_exit(root).unwrap());
        }
        assert!(matches!(
            resolve_successor_chain(root, &launch).unwrap(),
            Chain::Retiring { .. }
        ));
    }
    if !matches!(case, ExitCase::Current) {
        let generation = session.read_manifest().unwrap().generation();
        session
            .retire_exited_current(&chat.host, &generation)
            .unwrap();
        assert!(!session.manifest_path().exists());
    }
    let (host, receipt) = publish_target(
        root,
        &chat.descriptor.workspace_id,
        "codex-chat-successor",
        "codex-create-successor",
    );
    // The old Host has exited and released its lifetime lock.
    chat.host = host;
    frame(
        &chat.hmux_runtime.with_extension("advance"),
        &hmux_client::ManagedCreateAdvanceBrokerResponse::Advanced(Box::new(receipt)),
    );
    let outcome = drive_locked(&state, wake, None).await;
    assert!(
        matches!(outcome, Ok(TransitionDriveOutcome::Committed(_))),
        "{outcome:?}"
    );
    assert_eq!(
        chat.hmux_calls().trim(),
        MANAGED_CREATE_ADVANCE_BROKER_SUBCOMMAND
    );
    assert_eq!(chat.asked("thread/resume"), 1);
}

fn reserve_competing_writer(state: &crate::ServiceState) -> &'static str {
    use hmux_client::recovery_journal::managed_create_ledger::{
        ManagedCreateLedgerState, reserve_with_rehost_recipe_and_conversation,
    };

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
    session
}

#[tokio::test]
async fn a_fresh_launch_cannot_resume_a_thread_another_session_now_writes() {
    let (_root, chat, state, wake) = interrupted_with_seed(true, None).await;
    let _guard = state
        .agent_operations
        .acquire(&chat.selection.agent_id)
        .await;
    reserve_competing_writer(&state);
    assert_eq!(drive_locked(&state, wake, None).await.unwrap_err(), HELD);
    assert_eq!(chat.asked("thread/resume"), 0);
    assert!(chat.hmux_calls().is_empty());
}

fn release_competing_writer(state: &crate::ServiceState, session: &str) {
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
}

async fn held_wake() -> (
    TempDir,
    Fixture,
    crate::ServiceState,
    &'static str,
    crate::agent_runtime_transition_apply::deferred::WakeBodyV1,
) {
    use crate::agent_runtime_transition_apply::deferred::{WakeBodyV1, wake};

    let (root, old) = crate::service_fixture::goal_runtime_fixture().await;
    let chat = fixture(None, "completed").await;
    let state = updated_backend(&old, &chat).await;
    let agent = &chat.selection.agent_id;
    let asleep = crate::service_fixture::put_to_rest(&state, agent, "rest").await;
    let session = reserve_competing_writer(&state);
    frame(
        &chat.hmux_runtime.with_extension("advance"),
        &hmux_client::ManagedCreateAdvanceBrokerResponse::refused(HELD, "held"),
    );
    let body = WakeBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
        operation_id: asleep.intent.operation_id,
        expected_journal_revision: asleep.journal_revision,
        expected_provider_conversation_ref: Some("thread-left".into()),
        message: None,
    };
    let _ = backend_log::take_recorded();
    let first = Box::pin(wake(&state, "first", body.clone()))
        .await
        .unwrap_err();
    assert_eq!(first.code, HELD, "{first:?}");
    (root, chat, state, session, body)
}

async fn ready_to_resume(
    state: &crate::ServiceState,
    chat: &Fixture,
) -> (LifetimeLock, AgentInteractionBindingV1) {
    let agent = &chat.selection.agent_id;
    // Another update after the refusal changes the command. No Hmux
    // generation was created for this target before the refusal.
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .unwrap()
        .unwrap();
    let files = runtime_files(&chat.manager.configuration, &binding).unwrap();
    previous_launcher(&files);
    let workspace = state
        .store
        .agent(agent)
        .await
        .unwrap()
        .unwrap()
        .workspace_id;
    let (host, receipt) = publish_target(
        &state.hmux_identity.discovery_root,
        workspace.as_str(),
        &files.session_id,
        &files.idempotency_key,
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
    let descriptor = SessionDescriptor::from(
        DiscoveryRoot::open(&state.hmux_identity.discovery_root)
            .unwrap()
            .find_manifest_by_session(workspace.as_str(), &files.session_id)
            .unwrap(),
    );
    answer_stop(&chat.hmux_runtime, ManagedProviderKind::Codex, &descriptor);
    (host, binding)
}

async fn remove(
    state: &crate::ServiceState,
    chat: &Fixture,
) -> Result<Value, crate::BackendDispatchError> {
    Box::pin(crate::agent_runtime_remove_apply::apply(
        state,
        "remove-held",
        crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: chat.selection.agent_id.clone(),
        },
    ))
    .await
}

#[tokio::test]
async fn removing_a_held_chat_waits_for_the_wake_that_won_the_lock_and_stops_it() {
    let (_root, chat, state, session, _) = Box::pin(held_wake()).await;
    let agent = &chat.selection.agent_id;
    let guard = state.agent_operations.acquire(agent).await;
    release_competing_writer(&state, session);
    let (_host, _) = ready_to_resume(&state, &chat).await;
    let step = state
        .store
        .active_agent_runtime_transition(agent)
        .await
        .unwrap()
        .unwrap();
    let mut remove = Box::pin(remove(&state, &chat));
    assert!(futures_util::poll!(&mut remove).is_pending());
    assert!(matches!(
        Box::pin(drive_locked(&state, step, None)).await.unwrap(),
        TransitionDriveOutcome::Committed(_)
    ));
    assert!(!chat.stopped());
    drop(guard);
    remove.await.unwrap();
    assert!(chat.stopped());
    assert!(
        crate::agent_runtime_projection::read_locked(&state, agent)
            .await
            .unwrap()
            .is_removed()
    );
}

#[tokio::test]
async fn removal_settles_a_wake_with_a_lost_launch_reply_without_restarting_it() {
    let (_root, mut chat, state, _) = interrupted(false).await;
    let agent = &chat.selection.agent_id;
    assert!(remove(&state, &chat).await.is_err());
    assert!(
        !crate::agent_runtime_projection::read_locked(&state, agent)
            .await
            .unwrap()
            .is_removed()
    );
    let (mut launch, receipt) = chat.released.take().unwrap();
    launch.complete(receipt).unwrap();
    let reopened = updated_backend(&state, &chat).await;
    remove(&reopened, &chat).await.unwrap();
    assert!(chat.stopped());
    assert_eq!(chat.asked("thread/resume"), 0);
    assert!(
        crate::agent_runtime_projection::read_locked(&reopened, agent)
            .await
            .unwrap()
            .is_removed()
    );
}

#[tokio::test]
async fn removing_a_held_chat_retires_only_its_wake() {
    use crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1;
    use dure_app::AgentQueuedTurnStore;

    let (_root, chat, state, session, _) = Box::pin(held_wake()).await;
    let agent = &chat.selection.agent_id;
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .unwrap()
        .unwrap();
    let queue = &binding.interaction_session_id;
    state
        .store
        .enqueue_agent_turn(
            &dure_app::AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: queue.clone(),
                runtime: binding.runtime,
                turn_id: dure_app::AgentTurnIdV1::new("waiting").unwrap(),
                client_message_id: dure_app::AgentClientMessageIdV1::new("waiting").unwrap(),
                input: "Still unsent".into(),
                requested_at_ms: crate::now_ms().unwrap(),
            },
            None,
        )
        .await
        .unwrap();
    let queued = state.store.read_queued_agent_turns(queue, 0).await.unwrap();
    assert_eq!(queued.inputs.len(), 1);
    let before = chat.hmux_calls();
    let body = AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent.clone(),
    };
    let refused = Box::pin(crate::agent_runtime_close_apply::apply(
        &state,
        "stop",
        body.clone(),
    ))
    .await
    .unwrap_err();
    assert_eq!(refused.code, "agent_runtime_stop_conflict");
    let first = remove(&state, &chat).await.unwrap();
    assert_eq!(first, remove(&state, &chat).await.unwrap());
    assert_eq!(
        first,
        Box::pin(crate::agent_runtime_remove_apply::apply(
            &state, "again", body
        ))
        .await
        .unwrap()
    );
    assert!(
        crate::agent_runtime_projection::read_locked(&state, agent)
            .await
            .unwrap()
            .is_removed()
    );
    assert_eq!(chat.hmux_calls(), before);
    release_competing_writer(&state, session);

    let reopened = updated_backend(&state, &chat).await;
    assert!(
        !reopened
            .store
            .agent_runtime_incomplete_recovery_candidates()
            .await
            .unwrap()
            .contains(agent)
    );
    assert!(
        !reopened
            .store
            .agent_runtime_startup_recovery_candidates()
            .await
            .unwrap()
            .contains(agent)
    );
    assert!(
        !reopened
            .store
            .agents_with_queued_turns()
            .await
            .unwrap()
            .contains(agent)
    );
    assert_eq!(
        reopened
            .store
            .read_queued_agent_turns(queue, 0)
            .await
            .unwrap(),
        queued
    );
}

#[tokio::test]
async fn a_wake_held_by_another_session_names_it_once_and_leaves_it_alone() {
    use crate::agent_runtime_transition_apply::{
        AgentRuntimeInspectBodyV1, deferred::wake, inspect_projection,
    };
    let (_root, chat, state, session, mut body) = Box::pin(held_wake()).await;
    let agent = &chat.selection.agent_id;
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
    // A different reason deserves its own line. Seeing the same writer
    // again after that delay must not repeat the first line.
    {
        let _guard = state.agent_operations.acquire(agent).await;
        let answer = chat.hmux_runtime.with_extension("advance");
        frame(
            &answer,
            &hmux_client::ManagedCreateAdvanceBrokerResponse::Pending,
        );
        assert_eq!(
            drive_locked(&state, step.clone(), None).await.unwrap_err(),
            "managed_provider_recovery_pending"
        );
        frame(
            &answer,
            &hmux_client::ManagedCreateAdvanceBrokerResponse::refused(HELD, "held"),
        );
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
    assert!(observed.get("conversationHolder").is_none());
    // The writer may be visible before its Agent publishes the binding.
    let mut owner = state.store.agent(agent).await.unwrap().unwrap();
    owner.agent_id = dure_app::AgentIdV1::new("agent-holder").unwrap();
    owner.display_name = "Release notes".into();
    state.store.upsert_agent(&owner).await.unwrap();
    let generation = dure_app::WorkflowSessionGenerationV1 {
        session_id: session.into(),
        workspace_id: "another-workspace".into(),
        provider_id: owner.provider_id.clone(),
        runner_principal: "principal".into(),
        runner_instance: "instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host".into(),
        terminal_epoch: "terminal".into(),
    };
    let binding = crate::service_fixture::rehost::runtime_transition_target_authority(
        &owner.agent_id,
        &generation,
        1,
        "account",
        10,
    );
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&binding)
        .await
        .unwrap();
    let named = serde_json::to_value(inspect().await.unwrap()).unwrap();
    let expected = json!({"agentId": "agent-holder", "name": "Release notes"});
    assert_eq!(named["conversationHolder"], expected);
    let refusal = wake(&state, "new-wake", body).await.unwrap_err();
    assert_eq!(
        refusal.details.as_ref().unwrap()["conversationHolder"],
        expected
    );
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
    assert_eq!(logged.len(), 2);
    assert_eq!(
        logged[1].field("cause"),
        Some(&json!("managed_provider_recovery_pending"))
    );
    assert_eq!(logged[1].field("session"), Some(&Value::Null));
    assert_eq!(logged[0].field("session"), Some(&json!(session)));
    assert_eq!(logged[0].field("cause"), Some(&json!(HELD)));

    release_competing_writer(&state, session);
    let freed = serde_json::to_value(inspect().await.unwrap()).unwrap();
    assert!(freed.get("conversationHolderSessionId").is_none());

    let (_host, binding) = ready_to_resume(&state, &chat).await;
    let before = chat.hmux_calls().lines().count();
    let state = Arc::new(state);
    let recovery = tokio::spawn(Box::pin(crate::agent_runtime_recovery::run(Arc::clone(
        &state,
    ))));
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

fn previous_launcher(files: &managed_connection_driver::RuntimeFiles) {
    let mut prepared: Value =
        serde_json::from_slice(&fs::read(&files.managed_create_identity).unwrap()).unwrap();
    prepared["requestDigest"] = json!(digest("earlier launcher"));
    fs::write(
        &files.managed_create_identity,
        serde_json::to_vec(&prepared).unwrap(),
    )
    .unwrap();
}

#[tokio::test]
async fn a_changed_launch_reconciles_a_pre_spawn_reservation_before_any_replay() {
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
    // A launch interrupted after the pre-spawn checkpoint must reach
    // reconciliation even when the new command cannot be replayed.
    use hmux_client::recovery_journal::managed_create_ledger::{ManagedCreateLedgerState, reserve};
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .unwrap()
        .unwrap();
    let files = runtime_files(&chat.manager.configuration, &binding).unwrap();
    previous_launcher(&files);
    let ManagedCreateLedgerState::Prepared(mut attempt) = reserve(
        &state.hmux_identity.discovery_root,
        &chat.descriptor.workspace_id,
        &files.session_id,
        &files.idempotency_key,
        &"a".repeat(64),
    )
    .unwrap() else {
        panic!("expected the interrupted launch")
    };
    attempt.checkpoint_pre_spawn_absence().unwrap();
    drop(attempt);
    frame(
        &chat.hmux_runtime.with_extension("create-reconcile"),
        &ManagedCreateReconcileBrokerResponse::Pending,
    );
    let prior = fs::read(&files.managed_create_identity).unwrap();
    assert_eq!(first.code, "managed_provider_recovery_pending");
    assert_eq!(
        drive_locked(&state, step, None).await.unwrap_err(),
        WAITING_FOR_RECEIPT
    );
    assert_eq!(
        chat.hmux_calls().lines().last(),
        Some(MANAGED_CREATE_RECONCILE_BROKER_SUBCOMMAND)
    );
    assert_eq!(fs::read(&files.managed_create_identity).unwrap(), prior);
    let logged: Vec<_> = backend_log::take_recorded()
        .into_iter()
        .filter(|event| event.name() == "chat_wake_blocked")
        .collect();
    assert_eq!(logged.len(), 2);
    assert_eq!(logged[1].field("cause"), Some(&json!(WAITING_FOR_RECEIPT)));
    assert_eq!(logged[0].field("cause"), Some(&json!(first.code)));
    assert_eq!(logged[0].field("session"), Some(&Value::Null));
}

#[tokio::test]
async fn wake_rejects_another_agents_launch_or_another_conversation() {
    use hmux_client::{ManagedCreateRequest, PermissionMode, ProviderConversationIdentitySeed};

    let (_root, chat, state, _wake) = interrupted(true).await;
    let _guard = state
        .agent_operations
        .acquire(&chat.selection.agent_id)
        .await;
    let configuration = &chat.manager.configuration;
    let files = runtime_files(configuration, &chat.binding).unwrap();
    let workspace = &chat.descriptor.workspace_id;
    let prior = fs::read(&files.managed_create_identity).unwrap();
    for (key, session, thread) in [
        (
            files.idempotency_key.as_str(),
            files.session_id.as_str(),
            "other-thread",
        ),
        ("other-create", "other-session", "thread-left"),
    ] {
        let request = ManagedCreateRequest::new(
            key,
            session,
            workspace,
            CODEX_PROVIDER_ID,
            PermissionMode::Default,
            chat.base(),
            vec!["new-launcher".into()],
            24,
            80,
        )
        .unwrap()
        .with_conversation_identity(
            ProviderConversationIdentitySeed::new(CODEX_PROVIDER_ID, thread).unwrap(),
        )
        .unwrap();
        let result = managed_create_checkpoint::recover_wake(
            configuration,
            workspace,
            &files,
            &request,
            &digest("another launch"),
        )
        .await;
        assert!(result.is_err());
    }
    assert_eq!(fs::read(&files.managed_create_identity).unwrap(), prior);
    assert!(chat.hmux_calls().is_empty());
    assert_eq!(chat.asked("thread/resume"), 0);
}

#[tokio::test]
async fn a_wake_after_its_effective_successor_exits_advances_from_the_original_root() {
    use crate::managed_create_recovery_test_support::{
        publish_managed_create_successor_edge, successor_session_in_source_shard,
    };
    use hmux_client::recovery_journal::managed_create_ledger as ledger;
    use managed_create_checkpoint as checkpoint;

    let chat = fixture(None, "completed").await;
    let config = &chat.manager.configuration;
    let files = runtime_files(config, &chat.binding).unwrap();
    let root = &config.discovery_root;
    let workspace = &chat.descriptor.workspace_id;
    let target = successor_session_in_source_shard(
        workspace,
        &files.session_id,
        &files.idempotency_key,
        "ended-chat",
    );
    let key = "ended-create";
    let (_host, receipt) = publish_target(root, workspace, &target, key);
    publish_managed_create_successor_edge(
        root,
        &files.session_id,
        &files.idempotency_key,
        &receipt,
    );
    let digest = digest("original launcher");
    checkpoint::prepare_managed_create_checkpoint(
        &files,
        workspace,
        &files.session_id,
        &files.idempotency_key,
        &digest,
    )
    .unwrap();
    checkpoint::persist_effective_managed_create_identity(&files, workspace, &digest, &target, key)
        .unwrap();
    let fence = receipt.generation_fence().unwrap();
    let stop = ManagedStopRequest::new("retire-successor", &target, workspace)
        .unwrap()
        .with_expected_fence(
            fence.runner_principal(),
            fence.runner_instance(),
            fence.channel_epoch(),
            fence.host_instance_id(),
            fence.terminal_epoch(),
        )
        .unwrap();
    let stopped =
        ManagedStopReceipt::from_request(&stop, ManagedStopOutcome::Stopped, "ended").unwrap();
    ledger::checkpoint_retirement_exact(root, &stopped).unwrap();
    ledger::finalize_retirement_exact(root, &stopped).unwrap();

    chat.answer_creates(&hmux_client::ManagedCreateAdvanceBrokerResponse::Pending);
    let _ = managed_connection_driver::create_managed_connection_driver(
        config,
        &chat.binding,
        (workspace, &chat.base()),
        &files,
        Default::default(),
        &ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
        ManagedLaunchMode::TransitionEnsure { waking: true },
    )
    .await;
    assert_eq!(
        chat.hmux_calls().trim(),
        MANAGED_CREATE_ADVANCE_BROKER_SUBCOMMAND
    );
    assert_eq!(
        checkpoint::resolve_managed_create_checkpoint(&files, workspace).unwrap(),
        checkpoint::ManagedCreateCheckpointResolution::Prepared {
            session_id: files.session_id,
            idempotency_key: files.idempotency_key,
        }
    );
}
