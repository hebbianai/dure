use dure_app::{AgentRuntimeLaunchSelectionV1, AgentSpawnEffortSelectionV1};

use super::*;

pub(super) fn chat_selection() -> AgentRuntimeSelectionV1 {
    AgentRuntimeSelectionV1 {
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        ..native_selection()
    }
}

/// A Chat's pick of `model` at `effort`, from `source`.
pub(super) fn pick(
    operation: &str,
    source: AgentRuntimeSelectionV1,
    model: &str,
    effort: Option<&str>,
    at_ms: i64,
) -> AgentRuntimeTransitionIntentV1 {
    AgentRuntimeTransitionIntentV1 {
        source,
        source_authority: structured_authority(),
        target_launch_selection: Some(AgentRuntimeLaunchSelectionV1 {
            model: Some(AgentSpawnModelSelectionV1::parse(model).unwrap()),
            effort: effort.map(|effort| AgentSpawnEffortSelectionV1::parse(effort).unwrap()),
            permission_mode: None,
        }),
        requested_at_ms: at_ms,
        ..intent(operation, &format!("{operation}-key"))
    }
}

pub(super) async fn chat_store(temp_dir: &TempDir) -> SqliteDomainStore {
    let store = initialized_store(&database_path(temp_dir)).await;
    publish_runtime_authority(&store, &structured_authority()).await;
    store
        .initialize_agent_runtime_selection(&chat_selection())
        .await
        .unwrap();
    store
}

#[tokio::test]
async fn a_change_of_turn_settings_moves_the_selection_in_one_committed_step() {
    let temp_dir = TempDir::new().unwrap();
    let store = chat_store(&temp_dir).await;
    let change = pick("pick-1", chat_selection(), "gpt-5.4", None, 140);

    let committed = store
        .commit_agent_runtime_transition_in_place(&change)
        .await
        .unwrap();

    assert!(committed.is_committed_in_place());
    let target = change.target_selection_at(140).unwrap();
    assert_eq!(target.revision, 2);
    let agent_id = target.agent_id.clone();
    assert_eq!(
        store.agent_runtime_selection(&agent_id).await.unwrap(),
        Some(target.clone())
    );
    assert!(
        store
            .active_agent_runtime_transition(&agent_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .agent_runtime_transition_by_idempotency_key("pick-1-key")
            .await
            .unwrap(),
        Some(committed.clone())
    );
    assert_eq!(
        store
            .commit_agent_runtime_transition_in_place(&change)
            .await
            .unwrap(),
        committed,
        "the same request replays its record"
    );

    let later = pick("pick-2", target, "gpt-5.4", Some("high"), 150);
    store
        .commit_agent_runtime_transition_in_place(&later)
        .await
        .unwrap();
    assert_eq!(
        store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .map(|selection| selection.revision),
        Some(3)
    );
}

#[tokio::test]
async fn a_change_in_place_needs_the_current_selection_and_no_other_transition() {
    let temp_dir = TempDir::new().unwrap();
    let store = chat_store(&temp_dir).await;
    store
        .commit_agent_runtime_transition_in_place(&pick(
            "pick-1",
            chat_selection(),
            "gpt-5.4",
            None,
            140,
        ))
        .await
        .unwrap();

    let stale = pick("pick-2", chat_selection(), "gpt-5.5", None, 150);
    assert!(matches!(
        store.commit_agent_runtime_transition_in_place(&stale).await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));

    let temp_dir = TempDir::new().unwrap();
    let store = chat_store(&temp_dir).await;
    let to_terminal = AgentRuntimeTransitionIntentV1 {
        source: chat_selection(),
        source_authority: structured_authority(),
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        ..intent("switch-1", "switch-1-key")
    };
    store
        .admit_agent_runtime_transition(&to_terminal)
        .await
        .unwrap();
    assert!(matches!(
        store
            .commit_agent_runtime_transition_in_place(&pick(
                "pick-3",
                chat_selection(),
                "gpt-5.4",
                None,
                140
            ))
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
}

#[tokio::test]
async fn a_request_admitted_to_replace_its_runtime_does_not_replay_in_place() {
    let temp_dir = TempDir::new().unwrap();
    let store = chat_store(&temp_dir).await;
    let change = pick("pick-1", chat_selection(), "gpt-5.4", None, 140);
    store.admit_agent_runtime_transition(&change).await.unwrap();

    assert!(matches!(
        store
            .commit_agent_runtime_transition_in_place(&change)
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
}
