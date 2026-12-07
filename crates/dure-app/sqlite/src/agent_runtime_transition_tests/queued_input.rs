//! A chat Agent's queue holds input only while a chat runtime can start it.
//! An Agent in a terminal, or on its way into one, has none (#1349).

use super::*;
use dure_app::{
    AgentClientMessageIdV1, AgentInputReceiptV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore,
    AgentStartTurnIntentV1, AgentTimelineItemBodyV1, AgentTimelineReadDirectionV1,
    AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTurnIdV1,
};

fn chat_selection() -> AgentRuntimeSelectionV1 {
    AgentRuntimeSelectionV1 {
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        ..native_selection()
    }
}

fn chat_binding() -> AgentInteractionBindingV1 {
    let AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } = structured_authority()
    else {
        unreachable!()
    };
    binding
}

/// An Agent on chat with its conversation.
async fn chat_agent(temp_dir: &TempDir) -> SqliteDomainStore {
    let store = initialized_store(&database_path(temp_dir)).await;
    store
        .initialize_agent_runtime_selection(&chat_selection())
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

fn to_terminal(operation: &str) -> AgentRuntimeTransitionIntentV1 {
    AgentRuntimeTransitionIntentV1 {
        source: chat_selection(),
        source_authority: structured_authority(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        requested_at_ms: 140,
        ..intent(operation, &format!("{operation}-key"))
    }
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
async fn commit_to_terminal(store: &SqliteDomainStore, plan: &AgentRuntimeTransitionIntentV1) {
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
    let current = store
        .agent_runtime_transition(&plan.operation_id)
        .await
        .unwrap()
        .unwrap();
    let started = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            current.journal_revision,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: Some(identity.launch_idempotency_key),
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli { authority }),
            },
            160,
        ))
        .await
        .unwrap();
    let committed = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            started.journal_revision,
            AgentRuntimeTransitionAdvanceV1::Committed,
            170,
        ))
        .await
        .unwrap();
    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
}

#[tokio::test]
async fn input_for_an_agent_switching_to_a_terminal_is_refused_and_earlier_input_is_canceled() {
    let temp_dir = TempDir::new().unwrap();
    let store = chat_agent(&temp_dir).await;
    let earlier = input("before-the-switch", 135);
    store.enqueue_agent_turn(&earlier).await.unwrap();

    let plan = to_terminal("switch-to-terminal");
    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    assert!(refused_as_unavailable(
        store
            .enqueue_agent_turn(&input("while-admitted", 145))
            .await
    ));
    store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            admitted.journal_revision,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            150,
        ))
        .await
        .unwrap();
    assert!(
        refused_as_unavailable(
            store
                .enqueue_agent_turn(&input("after-the-chat-stopped", 155))
                .await
        ),
        "the chat runtime stopped for a terminal, which never takes queued input"
    );
    // A replay of input the queue already holds still answers its receipt.
    assert_eq!(
        store.enqueue_agent_turn(&earlier).await.unwrap().state,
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
            .enqueue_agent_turn(&input("after-the-switch", 180))
            .await
    ));
}

#[tokio::test]
async fn a_switch_that_keeps_the_chat_keeps_its_queue() {
    let temp_dir = TempDir::new().unwrap();
    let store = chat_agent(&temp_dir).await;
    let earlier = input("before-the-switch", 135);
    store.enqueue_agent_turn(&earlier).await.unwrap();

    let plan = to_terminal("switch-refused");
    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    let retained = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            admitted.journal_revision,
            AgentRuntimeTransitionAdvanceV1::SourceRetained,
            150,
        ))
        .await
        .unwrap();
    assert_eq!(
        retained.state,
        AgentRuntimeTransitionStateV1::SourceRetained
    );

    let later = input("after-the-chat-stayed", 155);
    assert_eq!(
        store.enqueue_agent_turn(&later).await.unwrap().state,
        AgentQueuedTurnStateV1::Queued
    );
    assert_eq!(
        queued_state(&store, &earlier).await,
        AgentQueuedTurnStateV1::Queued
    );
}
