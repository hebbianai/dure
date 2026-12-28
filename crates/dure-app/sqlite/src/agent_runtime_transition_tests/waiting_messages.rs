//! Messages that wait behind a finished handover while the agent's runtime
//! changes (#4782).
use super::*;
use crate::{ContextAction, ContextStep};

async fn change_with(job: ContextAction) -> (TempDir, SqliteDomainStore, ContextAction) {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    store.keep_context_action(&job, None).await.unwrap();
    let mut plan = intent("transition-1", "switch-agent-1-to-chat");
    plan.requested_at_ms = 110;
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    let authority = structured_authority();
    for (revision, step) in [
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            launch_idempotency_key: None,
            authority: Box::new(authority.clone()),
        },
        AgentRuntimeTransitionAdvanceV1::Committed,
    ]
    .into_iter()
    .enumerate()
    {
        if revision == 1 {
            publish_runtime_authority(&store, &authority).await;
        }
        let revision = revision as i64;
        store
            .advance_agent_runtime_transition(&advance(
                &plan.operation_id,
                revision + 1,
                step,
                120 + revision,
            ))
            .await
            .unwrap();
    }
    let left = store.context_action(&job.agent).await.unwrap().unwrap();
    (temp_dir, store, left)
}

fn waiting(terminal: &str) -> ContextAction {
    ContextAction {
        asked_at_ms: 100,
        progress_at_ms: 100,
        attempts: 0,
        waiting: false,
        agent: native_selection().agent_id,
        revision: 1,
        conversation: "before-the-handover".into(),
        chat: None,
        terminal: Some(terminal.into()),
        key: "handover-1".into(),
        compact: false,
        earlier: Default::default(),
        messages: [("message-1".into(), "First".into())].into(),
        step: ContextStep::Draining,
    }
}

fn source() -> (String, String) {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = native_authority() else {
        unreachable!()
    };
    (
        authority.binding.session_id,
        intent("any", "any")
            .provider_conversation_ref
            .as_option()
            .unwrap()
            .to_owned(),
    )
}

#[tokio::test]
async fn waiting_messages_remember_the_conversation_of_the_terminal_they_lose() {
    let (terminal, conversation) = source();
    let (_root, store, left) = change_with(waiting(&terminal)).await;
    assert_eq!(left.meant_for(), Some(conversation.as_str()));
    assert_eq!(left.messages, waiting(&terminal).messages);
    // Whichever terminal the agent runs in, a newer message joins them.
    assert!(
        store
            .context_queues_input(&left.agent, "another-terminal")
            .await
            .unwrap()
    );
}

/// The handover's terminal is not the one that was replaced, so its
/// conversation says nothing of the messages. They stay unassigned, and the
/// control plane asks the person.
#[tokio::test]
async fn a_terminal_the_messages_never_waited_for_names_no_conversation() {
    let (_root, _store, left) = change_with(waiting("another-terminal")).await;
    assert_eq!(left.meant_for(), None);
}

/// Those kept during a handover that failed are for the conversation it
/// began in, whatever the lost terminal ran since.
#[tokio::test]
async fn messages_of_a_failed_handover_stay_with_its_conversation() {
    let (terminal, _) = source();
    let mut job = waiting(&terminal);
    job.step = ContextStep::Failed("changed".into());
    let (_root, _store, left) = change_with(job).await;
    assert_eq!(left.meant_for(), Some("before-the-handover"));
}

/// A restart or a repair replaces the terminal without a transition.
#[tokio::test]
async fn waiting_messages_remember_their_conversation_across_a_restart() {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    let selection = native_selection();
    store
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = native_authority() else {
        unreachable!()
    };
    let job = waiting(&authority.binding.session_id);
    store.keep_context_action(&job, None).await.unwrap();
    super::recorded_session_agents::rehost(&store, "restarted", &selection, &authority, 150).await;
    let left = store.context_action(&job.agent).await.unwrap().unwrap();
    assert!(authority.binding.provider_conversation_id.is_some());
    assert_eq!(
        left.meant_for(),
        authority.binding.provider_conversation_id.as_deref()
    );
    assert_eq!(left.messages, job.messages);
}
