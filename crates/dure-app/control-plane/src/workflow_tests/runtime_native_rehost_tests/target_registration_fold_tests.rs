//! A move stuck at `target_started` because its target registered its own
//! inbox before the commit (#3243) commits when recovery next drives it.

use super::*;
use agent_orchestration::contract::CreateRunRequest;

/// Interactions, Events and deliveries that `dispatch_id` holds.
async fn holdings(pool: &sqlx::SqlitePool, dispatch_id: &str) -> (i64, i64, i64) {
    sqlx::query_as(
        r#"
        SELECT
            (SELECT COUNT(*) FROM workflow_interactions WHERE dispatch_id = ?1),
            (SELECT COUNT(*) FROM workflow_interaction_events
             WHERE json_extract(event_json, '$.target.dispatchId') = ?1),
            (SELECT COUNT(*) FROM workflow_interaction_deliveries AS delivery
             JOIN workflow_interaction_events AS event
               ON event.authority_key = delivery.authority_key
              AND event.cursor = delivery.event_cursor
             WHERE json_extract(event.event_json, '$.target.dispatchId') = ?1)
        "#,
    )
    .bind(dispatch_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn recovery_commits_a_move_whose_target_registered_its_own_empty_inbox() {
    let agent_id = AgentIdV1::new("target-registration-fold-agent").unwrap();
    let (root, mut state, _launcher, _prompt_deliverer, _activity_observer) =
        fixture_with_source_launch_authority(
            vec![LaunchOutcome::Succeed],
            vec![DeliveryOutcome::Succeed],
            vec![ActivityOutcome::Observed("9")],
            HmuxPermissionMode::Default,
            "coordinator-terminal",
            SourceLaunchAuthorityFixture {
                agent_id: agent_id.clone(),
                agent_provider_id: ProviderIdV1::new("codex").unwrap(),
                ..SourceLaunchAuthorityFixture::default()
            },
        )
        .await;
    let source_authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let source = state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    // The Agent's own inbox, registered by the source before the move.
    let created = invoke_orchestration(
        &state,
        "target-registration-fold-agent-inbox",
        "run.create",
        existing_session_run_body(),
    )
    .await;
    let agent_target: InteractionTarget =
        serde_json::from_value(created["receipt"]["context"]["target"].clone()).unwrap();
    let (started, _target_authority, target_session) = start_native_runtime_transition(
        &state,
        &source,
        &source_authority,
        NativeTransitionFixture {
            operation: "target-registration-fold-1",
            target_workspace_id: "agent-workspace:target-registration-fold-agent",
            target_credential_reference_id: "account-b",
            binding_generation: 2,
            requested_at_ms: 20,
            resumed_conversation: None,
        },
    )
    .await;

    // The target's provider registers its own inbox 31 ms after
    // target_started, before any commit: a commit then refused both.
    let authority = state
        .store
        .orchestration_run_authority_for_exact_session(&target_session)
        .await
        .unwrap();
    let mut body = existing_session_run_body();
    body["authority"] = serde_json::to_value(&authority.authority).unwrap();
    body["session"] = serde_json::to_value(&target_session).unwrap();
    body["idempotencyKey"] = json!("target-registration-fold-target-inbox");
    body["createdAtMs"] = json!(started.updated_at_ms + 31);
    let request: CreateRunRequest = serde_json::from_value(body).unwrap();
    let registration_target = create_run_target(&request).unwrap();
    let context = orchestration_context_proposal(
        &registration_target,
        worker_session_identity(&request.session).unwrap(),
        &request.integration_receipt,
    )
    .unwrap();
    state
        .store
        .interaction_service()
        .create_run(request, context)
        .await
        .unwrap();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    let registration_holdings = holdings(&pool, registration_target.dispatch_id.as_str()).await;
    assert_eq!(registration_holdings, (0, 1, 2));

    // A backend that starts with the move at target_started commits it.
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let recovery = tokio::spawn(agent_runtime_recovery::run(Arc::clone(&state)));
    eventually(async || {
        state
            .store
            .agent_runtime_transition(&started.intent.operation_id)
            .await
            .unwrap()
            .is_some_and(|record| record.state == AgentRuntimeTransitionStateV1::Committed)
    })
    .await
    .expect("recovery commits a move whose target registered its own empty inbox");
    recovery.abort();
    let _ = recovery.await;

    assert_eq!(
        state
            .store
            .orchestration_target_for_exact_session(&target_session)
            .await
            .unwrap(),
        agent_target
    );
    let source_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &source_authority,
        &source.provider_id,
    );
    assert_eq!(
        state
            .store
            .orchestration_session_for_dispatch_target(
                &TaskIdV1::new(registration_target.task_id.as_str()).unwrap(),
                &DispatchIdV1::new(registration_target.dispatch_id.as_str()).unwrap(),
                1,
            )
            .await
            .unwrap(),
        source_session
    );
    assert_eq!(
        holdings(&pool, registration_target.dispatch_id.as_str()).await,
        registration_holdings,
        "nothing the commit or recovery did landed on the parked registration"
    );
    pool.close().await;
}
