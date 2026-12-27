//! Explicit goals go on only in Chat: switching to a terminal pauses an active
//! goal without recording a pauser, leaves already-paused or complete goals
//! untouched, lets the terminal agent finish or pause its existing goal while
//! refusing `active` or a first goal, and lets either the person or the agent
//! lift the pause once back in Chat.

use super::queued_input::{
    agent_with_conversation, chat_binding, chat_selection, commit_to_terminal, step, to_chat,
    to_terminal,
};
use super::*;
use dure_app::{
    AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL, AgentClientMessageIdV1, AgentGoalPutRequestV1,
    AgentGoalStatusV1, AgentGoalStore, AgentGoalTurnRequestV1, AgentGoalWriter,
    AgentStartTurnIntentV1, AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1,
    AgentTimelineReadV1, AgentTurnIdV1,
};

fn goal_put(
    expected_revision: u64,
    key: &str,
    status: AgentGoalStatusV1,
    detail: Option<&str>,
) -> AgentGoalPutRequestV1 {
    AgentGoalPutRequestV1 {
        schema_version: 1,
        agent_id: AgentIdV1::new("agent-1").unwrap(),
        expected_revision,
        idempotency_key: key.into(),
        objective: "Finish the report and verify it".into(),
        status,
        detail: detail.map(str::to_owned),
    }
}

async fn switch_chat_to_terminal(store: &SqliteDomainStore, operation: &str) {
    let plan = to_terminal(operation);
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    step(
        store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        150,
    )
    .await;
    commit_to_terminal(store, &plan).await;
}

async fn switch_terminal_to_chat(store: &SqliteDomainStore, operation: &str) {
    let current = store
        .agent_runtime_selection(&AgentIdV1::new("agent-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    let authority = store
        .agent_checkpoint_binding_authority(&current.agent_id)
        .await
        .unwrap()
        .unwrap();
    let plan = AgentRuntimeTransitionIntentV1 {
        source: current,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
        requested_at_ms: 180,
        ..to_chat(operation)
    };
    store.admit_agent_runtime_transition(&plan).await.unwrap();
    step(
        store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        190,
    )
    .await;
    let source = chat_binding();
    let binding = store
        .replace_agent_interaction_runtime(&dure_app::AgentRuntimeReplacementV1 {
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
            provider_conversation_ref: source.provider_conversation_ref,
            replaced_at_ms: 200,
            target_provider_id: None,
        })
        .await
        .unwrap();
    step(
        store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            launch_idempotency_key: None,
            authority: Box::new(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }),
        },
        200,
    )
    .await;
    let committed = step(
        store,
        &plan,
        AgentRuntimeTransitionAdvanceV1::Committed,
        210,
    )
    .await;
    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
}

#[tokio::test]
async fn switching_to_terminal_pauses_an_active_goal_and_switching_back_lets_agent_resume_it() {
    let temp_dir = TempDir::new().unwrap();
    let store = agent_with_conversation(&temp_dir, &chat_selection()).await;
    let agent_id = AgentIdV1::new("agent-1").unwrap();

    let created = store
        .put_agent_goal(
            &goal_put(0, "start", AgentGoalStatusV1::Active, None),
            AgentGoalWriter::Person,
            120,
        )
        .await
        .unwrap();
    assert_eq!(created.revision, 1);
    assert_eq!(created.status, AgentGoalStatusV1::Active);

    switch_chat_to_terminal(&store, "runtime-switch-terminal").await;

    let paused = store.agent_goal(&agent_id).await.unwrap().unwrap();
    assert_eq!(paused.revision, 2);
    assert_eq!(paused.status, AgentGoalStatusV1::Paused);
    assert_eq!(
        paused.detail.as_deref(),
        Some(AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL)
    );
    assert!(store.active_agent_goals().await.unwrap().is_empty());

    // Nobody owns this pause in `agent_goal_pausers`.
    let pauser: Option<String> =
        sqlx::query_scalar("SELECT paused_by FROM agent_goal_pausers WHERE agent_id = ?1")
            .bind(agent_id.as_str())
            .fetch_optional(&store.pool)
            .await
            .unwrap();
    assert_eq!(pauser, None);

    // Switching back to Chat keeps the goal paused; it does not resume on its own.
    switch_terminal_to_chat(&store, "runtime-switch-chat").await;
    let back_in_chat = store.agent_goal(&agent_id).await.unwrap().unwrap();
    assert_eq!(back_in_chat.revision, 2);
    assert_eq!(back_in_chat.status, AgentGoalStatusV1::Paused);

    // The agent's own update lifts the pause once back in Chat.
    let resumed = store
        .put_agent_goal(
            &goal_put(2, "agent-resume", AgentGoalStatusV1::Active, None),
            AgentGoalWriter::Agent,
            220,
        )
        .await
        .unwrap();
    assert_eq!(resumed.revision, 3);
    assert_eq!(resumed.status, AgentGoalStatusV1::Active);
    assert_eq!(resumed.detail, None);
}

#[tokio::test]
async fn switching_to_terminal_leaves_paused_and_complete_goals_untouched() {
    for (initial_status, detail, expected_pauser) in [
        (
            AgentGoalStatusV1::Paused,
            Some("waiting for review"),
            Some("person"),
        ),
        (AgentGoalStatusV1::Complete, Some("verified"), None),
    ] {
        let temp_dir = TempDir::new().unwrap();
        let store = agent_with_conversation(&temp_dir, &chat_selection()).await;
        let agent_id = AgentIdV1::new("agent-1").unwrap();

        let created = store
            .put_agent_goal(
                &goal_put(0, "initial", initial_status, detail),
                AgentGoalWriter::Person,
                120,
            )
            .await
            .unwrap();

        switch_chat_to_terminal(&store, "runtime-switch-terminal").await;

        let after = store.agent_goal(&agent_id).await.unwrap().unwrap();
        assert_eq!(after, created);
        let pauser: Option<String> =
            sqlx::query_scalar("SELECT paused_by FROM agent_goal_pausers WHERE agent_id = ?1")
                .bind(agent_id.as_str())
                .fetch_optional(&store.pool)
                .await
                .unwrap();
        assert_eq!(pauser.as_deref(), expected_pauser);
    }
}

#[tokio::test]
async fn terminal_agent_can_complete_or_pause_existing_goal_but_cannot_activate_or_start_first() {
    let temp_dir = TempDir::new().unwrap();
    let store = agent_with_conversation(&temp_dir, &native_selection()).await;
    let agent_id = AgentIdV1::new("agent-1").unwrap();

    // First goal is refused for every status while running in a terminal.
    for (key, status) in [
        ("first-active", AgentGoalStatusV1::Active),
        ("first-paused", AgentGoalStatusV1::Paused),
        ("first-complete", AgentGoalStatusV1::Complete),
    ] {
        let error = store
            .put_agent_goal(&goal_put(0, key, status, None), AgentGoalWriter::Agent, 120)
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                DomainStoreErrorV1::Unavailable {
                    entity: "agent_goal_interaction_profile",
                    ..
                }
            ),
            "expected terminal refusal for {key}, got {error:?}"
        );
    }
    assert_eq!(store.agent_goal(&agent_id).await.unwrap(), None);

    // An existing goal created in Chat can be marked paused or complete in a
    // terminal, while setting it active is refused.
    let switched_dir = TempDir::new().unwrap();
    let switched = agent_with_conversation(&switched_dir, &chat_selection()).await;
    switched
        .put_agent_goal(
            &goal_put(0, "start", AgentGoalStatusV1::Active, None),
            AgentGoalWriter::Person,
            120,
        )
        .await
        .unwrap();
    switch_chat_to_terminal(&switched, "runtime-switch-terminal").await;

    let active_refused = switched
        .put_agent_goal(
            &goal_put(2, "reactivate", AgentGoalStatusV1::Active, None),
            AgentGoalWriter::Agent,
            200,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        active_refused,
        DomainStoreErrorV1::Unavailable {
            entity: "agent_goal_interaction_profile",
            ..
        }
    ));

    let paused = switched
        .put_agent_goal(
            &goal_put(
                2,
                "update-pause",
                AgentGoalStatusV1::Paused,
                Some("waiting for check"),
            ),
            AgentGoalWriter::Agent,
            210,
        )
        .await
        .unwrap();
    assert_eq!(paused.revision, 3);
    assert_eq!(paused.status, AgentGoalStatusV1::Paused);
    assert_eq!(paused.detail.as_deref(), Some("waiting for check"));

    let completed = switched
        .put_agent_goal(
            &goal_put(3, "finish", AgentGoalStatusV1::Complete, Some("done")),
            AgentGoalWriter::Agent,
            220,
        )
        .await
        .unwrap();
    assert_eq!(completed.revision, 4);
    assert_eq!(completed.status, AgentGoalStatusV1::Complete);
    assert_eq!(completed.detail.as_deref(), Some("done"));
}

#[tokio::test]
async fn pre_fix_active_goal_on_terminal_selection_pauses_on_settle_and_prepare() {
    let temp_dir = TempDir::new().unwrap();
    let store = agent_with_conversation(&temp_dir, &chat_selection()).await;
    let agent_id = AgentIdV1::new("agent-1").unwrap();
    let created = store
        .put_agent_goal(
            &goal_put(0, "start", AgentGoalStatusV1::Active, None),
            AgentGoalWriter::Person,
            120,
        )
        .await
        .unwrap();

    // Simulate a pre-fix switch that moved the selection to native_cli without
    // pausing the active goal.
    let native = native_selection();
    sqlx::query(
        "UPDATE agent_runtime_selections SET interaction_profile = 'native_cli', selection_json = ?2 WHERE agent_id = ?1",
    )
    .bind(agent_id.as_str())
    .bind(serde_json::to_string(&native).unwrap())
    .execute(&store.pool)
    .await
    .unwrap();

    let binding = chat_binding();
    let AgentTimelineReadV1::Page { page } = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 1,
        })
        .await
        .unwrap()
    else {
        panic!("expected timeline page");
    };
    let prepared = store
        .prepare_agent_goal_turn(&AgentGoalTurnRequestV1 {
            agent_id: agent_id.clone(),
            goal_revision: created.revision,
            expected_cursor: page.final_cursor,
            intent: AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id,
                runtime: binding.runtime,
                turn_id: AgentTurnIdV1::new("goal-turn-1").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("goal-turn-1").unwrap(),
                input: "continue".into(),
                requested_at_ms: 200,
            },
        })
        .await
        .unwrap();
    assert_eq!(prepared, None);

    let settled = store.agent_goal(&agent_id).await.unwrap().unwrap();
    assert_eq!(settled.revision, 2);
    assert_eq!(settled.status, AgentGoalStatusV1::Paused);
    assert_eq!(
        settled.detail.as_deref(),
        Some(AGENT_GOAL_PAUSED_IN_TERMINAL_DETAIL)
    );
}
