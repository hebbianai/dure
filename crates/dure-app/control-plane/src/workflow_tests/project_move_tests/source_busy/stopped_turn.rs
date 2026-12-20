//! A person who moves an Agent its account's limit stopped to another
//! account gets it back at work there, unasked (#2790): the new session's
//! first prompt tells it to continue. Only such a move does, and never one
//! that automatic recovery makes, whose own prompt continues the turn.
use super::*;
use dure_app::{
    AgentNativeTurnFailureV1, AgentRecoveryStore as _, AgentTurnFailureReasonV1,
    ProviderCredentialProfileV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyPutV1,
    ProviderRecoveryStore as _,
};

/// What a Host reports once the provider's turn settled on `reason`.
fn settled_on(reason: &str) -> Value {
    json!({"attention": "error", "attention_id": "error-1", "turn_failure": reason})
}

/// The same account with another model.
fn model_change() -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        target_execution_profile: None,
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse("fixture-model").unwrap()),
            effort: None,
            permission_mode: None,
        }),
        ..switch_to(AgentInteractionProfileV1::NativeCli)
    }
}

/// Commits the change `attempt` admitted and returns what the new session was
/// sent and the change's answer, asked again.
async fn commit(
    state: &ServiceState,
    deliverer: &FakePromptDeliverer,
    attempt: &str,
    switch: agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1,
) -> (Vec<WorkflowPromptDeliveryRequestV1>, Value) {
    let started = start_a_terminal(state, &active_switch(state).await.unwrap()).await;
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(state, started)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
    ));
    let receipt = agent_runtime_transition_apply::apply(state, attempt, switch)
        .await
        .unwrap();
    (
        deliverer.requests(),
        serde_json::to_value(&receipt).unwrap(),
    )
}

#[tokio::test]
async fn a_move_to_another_account_tells_the_new_session_to_continue_the_turn_its_limit_stopped() {
    for (reason, failure) in [
        ("rate_limit", AgentTurnFailureReasonV1::RateLimit),
        ("usage_limit", AgentTurnFailureReasonV1::UsageLimit),
    ] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), "claude").await;
        // The Host holds the prompt until the provider can take it.
        let deliverer = FakePromptDeliverer::new([DeliveryOutcome::Fail(
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
            true,
        )]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_restart_inspection(&mut state, "claude", settled_on(reason), false, None);
        let switch = switch_to(AgentInteractionProfileV1::NativeCli);
        let _ = agent_runtime_transition_apply::apply(&state, "limit-move", switch.clone()).await;
        let admitted = active_switch(&state).await.unwrap();
        assert!(admitted.intent.moves_account(), "{reason}");
        assert_eq!(
            admitted.intent.continues_turn_stopped_by,
            Some(failure),
            "{reason}"
        );

        let (told, receipt) = commit(&state, &deliverer, "limit-move", switch).await;
        assert_eq!(receipt["continuesTurnStoppedBy"], reason, "{receipt}");
        assert_eq!(told.len(), 1, "{reason}: one prompt");
        assert_eq!(
            told[0].intent,
            dure_app::WorkflowPromptDeliveryIntentV1::FreshAgent
        );
        assert_eq!(
            told[0].handoff,
            format!(
                "Your previous turn stopped at a usage limit. Dure moved this conversation to \
                 another account, as requested; continue where you left off. {}",
                agent_recovery::NATIVE_MOVE_ENDED
            )
        );
    }
}

/// A move that would stop the same way, a failure another account does not
/// fix, and automatic recovery's own move continue nothing, and their new
/// session is sent nothing.
#[tokio::test]
async fn only_a_person_moving_a_turn_its_account_stopped_continues_it() {
    let recovery_move = "recovery-move";
    for (case, runtime, attempt) in [
        ("same account", settled_on("rate_limit"), "model-change"),
        ("provider error", settled_on("provider_error"), "error-move"),
        ("an idle source", json!({}), "idle-move"),
        (
            "recovery's own move",
            settled_on("rate_limit"),
            recovery_move,
        ),
    ] {
        let (_root, _destination, mut state, _launcher) =
            setup_provider(Vec::new(), "claude").await;
        let deliverer = FakePromptDeliverer::new([]);
        state.workflow_prompt_deliverer = Arc::new(deliverer.clone());
        write_restart_inspection(&mut state, "claude", runtime, false, None);
        let switch = if case == "same account" {
            model_change()
        } else {
            switch_to(AgentInteractionProfileV1::NativeCli)
        };
        let attempt = if attempt == recovery_move {
            recovery_attempt_id(&state).await
        } else {
            attempt.to_owned()
        };
        let _ = agent_runtime_transition_apply::apply(&state, &attempt, switch.clone()).await;
        let admitted = active_switch(&state).await.unwrap();
        assert_eq!(admitted.intent.continues_turn_stopped_by, None, "{case}");
        if case == "same account" {
            continue;
        }
        let (told, receipt) = commit(&state, &deliverer, &attempt, switch).await;
        assert_eq!(
            receipt.get("continuesTurnStoppedBy"),
            None,
            "{case}: {receipt}"
        );
        assert!(told.is_empty(), "{case}");
    }
}

/// The runtime attempt of the move recovery prepares for the source's limit,
/// with recovery on for its two accounts.
async fn recovery_attempt_id(state: &ServiceState) -> String {
    let agent_id = AgentIdV1::new("coordinator-1").unwrap();
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation: Some(credential_generation),
    } = selection.execution_profile
    else {
        panic!("the fixture runs on a registered account");
    };
    let provider_id = ProviderIdV1::new("claude").unwrap();
    let source = ProviderCredentialProfileV1 {
        schema_version: 1,
        provider_id: provider_id.clone(),
        reference_id,
        credential_generation,
    };
    let other = ProviderCredentialProfileV1 {
        reference_id: "other-account".into(),
        credential_generation: "other-generation".into(),
        ..source.clone()
    };
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id,
                expected_revision: 0,
                idempotency_key: "claude-policy".into(),
                enabled: true,
                accounts: [source, other]
                    .into_iter()
                    .map(|profile| ProviderRecoveryAccountV1 {
                        name: profile.reference_id.clone(),
                        profile,
                    })
                    .collect(),
                continue_after_reset: false,
                groups: Vec::new(),
            },
            100,
        )
        .await
        .unwrap();
    let observed_at_ms = now_ms().unwrap();
    state
        .store
        .prepare_agent_recovery(
            &agent_id,
            observed_at_ms,
            Some(&AgentNativeTurnFailureV1 {
                terminal_epoch: "coordinator-terminal".into(),
                attention_id: "error-1".into(),
                reason: AgentTurnFailureReasonV1::RateLimit,
                observed_at_ms,
                turn_completed_count: Some(1),
                limit_resets_at_ms: None,
                source_credential_generation: None,
            }),
        )
        .await
        .unwrap()
        .expect("recovery prepares a move")
        .runtime_attempt_id()
}
