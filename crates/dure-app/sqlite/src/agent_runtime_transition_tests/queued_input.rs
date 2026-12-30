//! A conversation's queue holds input only while a chat runtime can start it.
//! An Agent in a terminal, or on its way into one, has none (#1349). One on
//! its way from a terminal to chat gets one when the switch commits (#1365).

use super::*;
use dure_app::{
    AgentClientMessageIdV1, AgentInputReceiptV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore,
    AgentRuntimeReplacementV1, AgentRuntimeTransitionRecordV1, AgentStartTurnIntentV1,
    AgentTimelineItemBodyV1, AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1,
    AgentTimelineReadV1, AgentTurnIdV1,
};

pub(super) fn chat_selection() -> AgentRuntimeSelectionV1 {
    AgentRuntimeSelectionV1 {
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        ..native_selection()
    }
}

pub(super) fn chat_binding() -> AgentInteractionBindingV1 {
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = structured_authority()
    else {
        unreachable!()
    };
    binding
}

/// An Agent on `selection` with a conversation: its current one on chat, the
/// one it had before in a terminal.
pub(super) async fn agent_with_conversation(
    temp_dir: &TempDir,
    selection: &AgentRuntimeSelectionV1,
) -> SqliteDomainStore {
    let store = initialized_store(&database_path(temp_dir)).await;
    store
        .initialize_agent_runtime_selection(selection)
        .await
        .unwrap();
    store
        .create_agent_interaction(&chat_binding())
        .await
        .unwrap();
    store
}

fn input(name: &str, at_ms: i64) -> AgentStartTurnIntentV1 {
    let binding = chat_binding();
    AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: binding.interaction_session_id,
        runtime: binding.runtime,
        turn_id: AgentTurnIdV1::new(format!("turn-{name}")).unwrap(),
        client_message_id: AgentClientMessageIdV1::new(format!("message-{name}")).unwrap(),
        input: format!("input {name}"),
        requested_at_ms: at_ms,
    }
}

pub(super) fn to_terminal(operation: &str) -> AgentRuntimeTransitionIntentV1 {
    AgentRuntimeTransitionIntentV1 {
        source: chat_selection(),
        source_authority: structured_authority(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        requested_at_ms: 140,
        ..intent(operation, &format!("{operation}-key"))
    }
}

pub(super) fn to_chat(operation: &str) -> AgentRuntimeTransitionIntentV1 {
    AgentRuntimeTransitionIntentV1 {
        requested_at_ms: 140,
        ..intent(operation, &format!("{operation}-key"))
    }
}

/// Takes the switch's next step from wherever its journal is.
pub(super) async fn step(
    store: &SqliteDomainStore,
    plan: &AgentRuntimeTransitionIntentV1,
    next: AgentRuntimeTransitionAdvanceV1,
    at_ms: i64,
) -> AgentRuntimeTransitionRecordV1 {
    let current = store
        .agent_runtime_transition(&plan.operation_id)
        .await
        .unwrap()
        .unwrap();
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            current.journal_revision,
            next,
            at_ms,
        ))
        .await
        .unwrap()
}

fn refused_as_unavailable(result: Result<impl std::fmt::Debug, DomainStoreErrorV1>) -> bool {
    matches!(result, Err(DomainStoreErrorV1::Unavailable { .. }))
}

async fn queued_state(
    store: &SqliteDomainStore,
    input: &AgentStartTurnIntentV1,
) -> AgentQueuedTurnStateV1 {
    match store
        .inspect_agent_input(&input.interaction_session_id, &input.client_message_id)
        .await
        .unwrap()
    {
        Some(AgentInputReceiptV1::Queued { receipt }) => receipt.state,
        other => panic!("expected queued input, found {other:?}"),
    }
}

/// Commits the switch: the terminal publishes its authority, then the
/// selection moves to it.
pub(super) async fn commit_to_terminal(
    store: &SqliteDomainStore,
    plan: &AgentRuntimeTransitionIntentV1,
) {
    let identity = dure_app::agent_runtime_native_launch_identity_v1(&plan.operation_id);
    let AgentRuntimeBindingAuthorityV1::NativeCli { mut authority } = native_authority() else {
        unreachable!()
    };
    authority.binding.session_id = identity.session_id;
    authority.binding.binding_generation = 2;
    authority.binding.bound_at_ms = 160;
    authority.terminal_epoch = "terminal-epoch-2".into();
    authority.updated_at_ms = 160;
    store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
    commit(
        store,
        plan,
        AgentRuntimeBindingAuthorityV1::NativeCli { authority },
        Some(identity.launch_idempotency_key),
    )
    .await;
}

/// Commits the switch: the conversation moves to a new chat runtime, then the
/// selection moves to it.
async fn commit_to_chat(
    store: &SqliteDomainStore,
    plan: &AgentRuntimeTransitionIntentV1,
) -> AgentProviderRuntimeFenceV1 {
    let source = chat_binding();
    let earlier = store
        .agent_interaction(&source.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    let binding = store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: 1,
            interaction_session_id: source.interaction_session_id,
            expected_binding_revision: source.binding_revision,
            source: source.runtime,
            source_execution_profile: source.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-generation-3".into(),
                provider_epoch: "provider-epoch-3".into(),
            },
            target_execution_profile: source.execution_profile,
            provider_conversation_ref: source.provider_conversation_ref.clone(),
            replaced_at_ms: 160,
            target_provider_id: Some(source.provider_id)
                .filter(|provider| *provider != earlier.provider_id),
        })
        .await
        .unwrap();
    assert_eq!(
        binding.timeline_epoch == earlier.timeline_epoch,
        earlier.provider_conversation_ref == source.provider_conversation_ref,
    );
    let runtime = binding.runtime.clone();
    commit(
        store,
        plan,
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
        None,
    )
    .await;
    runtime
}

async fn commit(
    store: &SqliteDomainStore,
    plan: &AgentRuntimeTransitionIntentV1,
    authority: AgentRuntimeBindingAuthorityV1,
    launch_idempotency_key: Option<String>,
) {
    step(
        store,
        plan,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            launch_idempotency_key,
            authority: Box::new(authority),
        },
        160,
    )
    .await;
    let committed = step(store, plan, AgentRuntimeTransitionAdvanceV1::Committed, 170).await;
    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
}

#[tokio::test]
async fn switching_to_a_terminal_retires_a_reserved_queue_attempt_as_uncertain() {
    let temp_dir = TempDir::new().unwrap();
    let store = agent_with_conversation(&temp_dir, &chat_selection()).await;
    let prompt = input("reserved", 135);
    let session = &prompt.interaction_session_id;
    store.enqueue_agent_turn(&prompt, None).await.unwrap();
    store
        .prepare_queued_agent_turn_with_admission(session, &prompt.runtime, 136, true, None)
        .await
        .unwrap()
        .expect("reserved for cloud admission");
    let plan = to_terminal("switch-to-terminal");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    step(
        &store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        150,
    )
    .await;
    commit_to_terminal(&store, &plan).await;

    assert!(!store.has_queued_agent_turns(session).await.unwrap());
    let kept = store
        .inspect_agent_input(session, &prompt.client_message_id)
        .await
        .unwrap();
    let Some(AgentInputReceiptV1::Turn { receipt }) = kept else {
        panic!("the canceled input should expose its reserved attempt");
    };
    assert_eq!(receipt.state, dure_app::AgentTurnEffectStateV1::Uncertain);
    assert!(
        store
            .interrupted_turn(&chat_binding())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn input_for_an_agent_switching_to_a_terminal_is_refused_and_earlier_input_is_canceled() {
    let temp_dir = TempDir::new().unwrap();
    let store = agent_with_conversation(&temp_dir, &chat_selection()).await;
    let earlier = input("before-the-switch", 135);
    store.enqueue_agent_turn(&earlier, None).await.unwrap();

    let plan = to_terminal("switch-to-terminal");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    assert!(refused_as_unavailable(
        store
            .enqueue_agent_turn(&input("while-admitted", 145), None)
            .await
    ));
    step(
        &store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        150,
    )
    .await;
    assert!(
        refused_as_unavailable(
            store
                .enqueue_agent_turn(&input("after-the-chat-stopped", 155), None)
                .await
        ),
        "the chat runtime stopped for a terminal, which never takes queued input"
    );
    // A replay of input the queue already holds still answers its receipt.
    assert_eq!(
        store
            .enqueue_agent_turn(&earlier, None)
            .await
            .unwrap()
            .state,
        AgentQueuedTurnStateV1::Queued
    );
    assert_eq!(
        store.agents_with_queued_turns().await.unwrap(),
        [chat_selection().agent_id]
    );

    commit_to_terminal(&store, &plan).await;

    assert_eq!(
        queued_state(&store, &earlier).await,
        AgentQueuedTurnStateV1::Canceled,
        "input queued before the switch is not left waiting for a chat runtime"
    );
    assert!(store.agents_with_queued_turns().await.unwrap().is_empty());
    let AgentTimelineReadV1::Page { page } = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: earlier.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 16,
        })
        .await
        .unwrap()
    else {
        panic!("the conversation reset")
    };
    assert!(page.queued_inputs.inputs.is_empty());
    let last = page.rows.last().unwrap();
    assert_eq!(
        last.item.client_message_id.as_ref(),
        Some(&earlier.client_message_id)
    );
    assert_eq!(
        last.item.body,
        AgentTimelineItemBodyV1::QueuedInput {
            state: AgentQueuedTurnStateV1::Canceled
        },
        "the conversation shows the input was not delivered"
    );

    // A sender that still holds the old conversation is refused too.
    assert!(refused_as_unavailable(
        store
            .enqueue_agent_turn(&input("after-the-switch", 180), None)
            .await
    ));
}

#[tokio::test]
async fn a_switch_that_keeps_the_chat_keeps_its_queue() {
    let temp_dir = TempDir::new().unwrap();
    let store = agent_with_conversation(&temp_dir, &chat_selection()).await;
    let earlier = input("before-the-switch", 135);
    store.enqueue_agent_turn(&earlier, None).await.unwrap();

    let plan = to_terminal("switch-refused");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    let retained = step(
        &store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::SourceRetained {
            reason: None,
            login: None,
        },
        150,
    )
    .await;
    assert_eq!(
        retained.state,
        AgentRuntimeTransitionStateV1::SourceRetained
    );

    let later = input("after-the-chat-stayed", 155);
    assert_eq!(
        store.enqueue_agent_turn(&later, None).await.unwrap().state,
        AgentQueuedTurnStateV1::Queued
    );
    assert_eq!(
        queued_state(&store, &earlier).await,
        AgentQueuedTurnStateV1::Queued
    );
}

#[tokio::test]
async fn input_for_an_agent_switching_to_chat_is_accepted_and_runs_after_the_commit() {
    accepts_input_while_switching_to_chat(None).await;
}

/// The Chat the Agent had before its terminal held another conversation, and
/// the terminal's opens a timeline of its own.
#[tokio::test]
async fn input_for_a_terminal_on_another_conversation_runs_in_its_chat() {
    accepts_input_while_switching_to_chat(Some(
        "UPDATE agent_interaction_sessions SET \
         provider_conversation_ref = 'conversation-before-clear'",
    ))
    .await;
    // It moved here from another provider in its terminal (#2857).
    accepts_input_while_switching_to_chat(Some(
        "UPDATE agent_interaction_sessions SET \
         provider_id = 'codex', provider_conversation_ref = 'codex-thread'",
    ))
    .await;
}

async fn accepts_input_while_switching_to_chat(earlier_chat: Option<&'static str>) {
    let temp_dir = TempDir::new().unwrap();
    let store = agent_with_conversation(&temp_dir, &native_selection()).await;
    if let Some(earlier_chat) = earlier_chat {
        sqlx::query(earlier_chat)
            .execute(&store.pool)
            .await
            .unwrap();
    }
    assert!(
        refused_as_unavailable(
            store
                .enqueue_agent_turn(&input("before-the-switch", 135), None)
                .await
        ),
        "the Agent is in a terminal and is not leaving it"
    );

    let plan = to_chat("switch-to-chat");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    let while_admitted = input("while-admitted", 145);
    assert_eq!(
        store
            .enqueue_agent_turn(&while_admitted, None)
            .await
            .unwrap()
            .state,
        AgentQueuedTurnStateV1::Queued
    );
    step(
        &store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        150,
    )
    .await;
    let after_the_terminal_stopped = input("after-the-terminal-stopped", 155);
    assert_eq!(
        store
            .enqueue_agent_turn(&after_the_terminal_stopped, None)
            .await
            .unwrap()
            .state,
        AgentQueuedTurnStateV1::Queued
    );

    let runtime = commit_to_chat(&store, &plan).await;

    let started = store
        .prepare_queued_agent_turn(&while_admitted.interaction_session_id, &runtime, 180)
        .await
        .unwrap()
        .expect("the chat runtime starts the first input it finds");
    assert_eq!(started.intent.input, while_admitted.input);
    assert_eq!(started.intent.runtime, runtime);
    assert_eq!(
        queued_state(&store, &while_admitted).await,
        AgentQueuedTurnStateV1::Dispatched
    );
    assert_eq!(
        queued_state(&store, &after_the_terminal_stopped).await,
        AgentQueuedTurnStateV1::Queued,
        "the next input waits for that turn"
    );
    // The first runs once.
    let again = store
        .prepare_queued_agent_turn(&while_admitted.interaction_session_id, &runtime, 181)
        .await
        .unwrap();
    assert!(again.is_none());
}

#[tokio::test]
async fn a_switch_that_keeps_the_terminal_cancels_the_input_it_accepted() {
    let temp_dir = TempDir::new().unwrap();
    let store = agent_with_conversation(&temp_dir, &native_selection()).await;
    let plan = to_chat("switch-refused");
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    let accepted = input("while-admitted", 145);
    store.enqueue_agent_turn(&accepted, None).await.unwrap();

    step(
        &store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::SourceRetained {
            reason: None,
            login: None,
        },
        150,
    )
    .await;

    assert_eq!(
        queued_state(&store, &accepted).await,
        AgentQueuedTurnStateV1::Canceled,
        "no chat runtime is coming for it"
    );
    assert!(store.agents_with_queued_turns().await.unwrap().is_empty());
    assert!(refused_as_unavailable(
        store
            .enqueue_agent_turn(&input("after-the-terminal-stayed", 155), None)
            .await
    ));
}

/// A switch the person asked for replaces the runtime too, and what becomes
/// of the turn it cut is the switch's to say: the message that began that
/// turn is not queued again, as it is after a provider that died on it
/// (#3633).
#[tokio::test]
async fn a_switch_does_not_queue_the_message_of_the_turn_it_cut_again() {
    use dure_app::{
        AgentCompleteTurnEffectV1, AgentProviderEventCommitV1, AgentProviderEventIdentityV1,
        AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
        AgentTimelineMutationV1, AgentTurnEffectStateV1,
    };

    let temp_dir = TempDir::new().unwrap();
    let store = agent_with_conversation(&temp_dir, &chat_selection()).await;
    let source = chat_binding();
    let message = input("in-the-turn", 135);
    store
        .record_agent_turn_intent(&message, None)
        .await
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: source.interaction_session_id.clone(),
            runtime: source.runtime.clone(),
            client_message_id: message.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Accepted,
            provider_receipt: None,
            updated_at_ms: 136,
        })
        .await
        .unwrap();
    store
        .apply_agent_provider_event(&AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: source.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: source.runtime.clone(),
                sequence: 1,
            },
            source_fingerprint: "provider-exit".into(),
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id: AgentTimelineItemIdV1::new("provider-exit").unwrap(),
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::SessionExited,
                        detail: Some(r#"{"code":null,"signal":"SIGTERM"}"#.into()),
                    },
                    created_at_ms: 137,
                },
            }],
            recorded_at_ms: 137,
        })
        .await
        .unwrap();

    let plan = AgentRuntimeTransitionIntentV1 {
        source: chat_selection(),
        source_authority: structured_authority(),
        target_execution_profile: AgentExecutionProfileV1::CredentialReference {
            reference_id: "home".into(),
            credential_generation: Some("generation-home".into()),
        },
        requested_at_ms: 140,
        ..intent("switch-login", "switch-login-key")
    };
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    step(
        &store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        150,
    )
    .await;
    store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: 1,
            interaction_session_id: source.interaction_session_id.clone(),
            expected_binding_revision: source.binding_revision,
            source: source.runtime.clone(),
            source_execution_profile: source.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-generation-3".into(),
                provider_epoch: "provider-epoch-3".into(),
            },
            target_execution_profile: plan.target_execution_profile.clone(),
            provider_conversation_ref: source.provider_conversation_ref.clone(),
            replaced_at_ms: 160,
            target_provider_id: None,
        })
        .await
        .unwrap();

    let AgentTimelineReadV1::Page { page } = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: source.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 16,
        })
        .await
        .unwrap()
    else {
        panic!("the conversation reset")
    };
    assert_eq!(
        page.rows.last().unwrap().item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("runtime_replaced".into()),
        },
        "the switch cut the turn"
    );
    assert!(page.queued_inputs.inputs.is_empty());
    assert_eq!(
        store
            .inspect_agent_input(
                &source.interaction_session_id,
                &AgentClientMessageIdV1::new("message-in-the-turn-queued").unwrap(),
            )
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn agents_with_queued_turns_skips_effectively_closed_chats_and_native_agents() {
    let root = TempDir::new().unwrap();
    let store = agent_with_conversation(&root, &chat_selection()).await;
    let agent_id = chat_selection().agent_id;
    store
        .enqueue_agent_turn(&input("queued-1", 120), None)
        .await
        .unwrap();
    assert_eq!(
        store.agents_with_queued_turns().await.unwrap(),
        std::slice::from_ref(&agent_id)
    );

    // Effectively closed chat must not be scanned for queued turns.
    sqlx::query(
        "INSERT INTO agent_runtime_closes (operation_id, idempotency_key, agent_id, state, \
         journal_revision, record_json, created_at_ms, updated_at_ms) \
         VALUES ('close-queued-1', 'close-queued-key-1', ?1, 'stopped', 2, \
                 '{\"intent\":{\"source\":{\"revision\":1}}}', 130, 140)",
    )
    .bind(agent_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(
        store.agents_with_queued_turns().await.unwrap().is_empty(),
        "an effectively closed chat must not wake queued-turn recovery"
    );

    // A reopened chat (higher selection revision) becomes eligible again.
    sqlx::query(
        "UPDATE agent_runtime_selections \
         SET revision = 2, selected_by_operation_id = 'reopen-1' \
         WHERE agent_id = ?1",
    )
    .bind(agent_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    assert_eq!(
        store.agents_with_queued_turns().await.unwrap(),
        std::slice::from_ref(&agent_id)
    );

    // A native_cli selection with leftover chat queue rows is also skipped.
    sqlx::query(
        "UPDATE agent_runtime_selections SET interaction_profile = 'native_cli' WHERE agent_id = ?1",
    )
    .bind(agent_id.as_str())
    .execute(&store.pool)
    .await
    .unwrap();
    assert!(store.agents_with_queued_turns().await.unwrap().is_empty());
}
