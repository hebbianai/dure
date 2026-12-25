use super::*;

/// A switch the backend already admitted prepares its login when a request
/// drives it again. A login that fails a check from the closed list the
/// clients word names it as the check the switch waits on, `pendingCheck`,
/// beside the registry's code alone: released clients read `reasonCheck` and
/// the check's sentence as a refusal that changed nothing (#2662).
#[tokio::test]
async fn a_replayed_admitted_switch_names_the_check_it_waits_on() {
    let (root, mut state, launcher, _) = fixture(Vec::new()).await;
    let canonical_standalone = root.path().join(".codex/packages/standalone/current");
    fs::create_dir_all(&canonical_standalone).unwrap();
    fs::write(canonical_standalone.join("codex"), b"fixture codex").unwrap();
    let accounts = root.path().join("accounts");
    fs::create_dir(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    let profile_directory = accounts.join("codex-account-b");
    fs::create_dir(&profile_directory).unwrap();
    fs::set_permissions(&profile_directory, fs::Permissions::from_mode(0o700)).unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: "codex".into(),
                reference_id: "account-b".into(),
                profile_directory_name: "codex-account-b".into(),
            },
        )
        .await
        .unwrap();
    state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
            root.path().to_path_buf(),
            Arc::clone(&state.store),
            Arc::new(
                provider_credential_profile::NativeProviderCredentialProfileLaunchPreparer::new(
                    root.path().to_path_buf(),
                    Some(root.path().to_path_buf()),
                ),
            ),
        ),
    );

    let agent_id = AgentIdV1::new("admitted-switch-agent").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Admitted switch agent".into(),
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    let source_authority = AgentCheckpointBindingAuthorityV1 {
        schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: SessionBindingRecordV1 {
            agent_id: agent_id.clone(),
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            session_id: "native-account-a-session".into(),
            provider_conversation_id: Some("native-account-conversation".into()),
            credential_reference_id: Some("account-a".into()),
            binding_generation: 1,
            bound_at_ms: 10,
        },
        runtime_workspace_id: "workspace-1".into(),
        runner_principal: "account-a-runner".into(),
        runner_instance: "account-a-instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "account-a-host".into(),
        terminal_epoch: "account-a-terminal".into(),
        updated_at_ms: 10,
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&source_authority)
        .await
        .unwrap();
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id,
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-a".into(),
            credential_generation: Some("account-a-generation".into()),
        },
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source)
        .await
        .unwrap();

    // The switch was admitted with a login that could be prepared then, and
    // its drive stopped before the source did, so it is still admitted.
    let attempt_id = "admitted-switch-replayed";
    let (operation_id, idempotency_key) =
        agent_runtime_transition_apply::runtime_transition_identity(attempt_id).unwrap();
    let target = AgentExecutionProfileV1::CredentialReference {
        reference_id: registered.reference_id.clone(),
        credential_generation: Some(registered.credential_generation.clone()),
    };
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key,
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority,
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "native-account-conversation",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: target.clone(),
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    // Account B's folder now holds a skills folder of its own, where the
    // launch links the shared one.
    let own_skills = profile_directory.join("skills");
    fs::create_dir_all(own_skills.join("own")).unwrap();
    fs::write(own_skills.join("own/SKILL.md"), b"kept by hand").unwrap();
    let body = agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id,
        target_interaction_profile: AgentInteractionProfileV1::NativeCli,
        expected_source_revision: None,
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(target),
        target_launch_selection: None,
        target_provider_id: None,
    };
    let refused = agent_runtime_transition_apply::apply(&state, attempt_id, body)
        .await
        .unwrap_err();
    assert_eq!(
        refused.code,
        provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable.code()
    );
    assert_eq!(
        refused.details,
        Some(json!({ "pendingCheck": "credential_overlay_wrong_type" }))
    );
    assert_eq!(refused.message, refused.code);
    assert!(launcher.requests().is_empty());

    // The switch waits on its login, and recovery reads the registry's code.
    let admitted = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(admitted.state, AgentRuntimeTransitionStateV1::Admitted);
    match agent_runtime_transition_apply::drive_locked(&state, admitted, None).await {
        Ok(_) => panic!("the login still fails its check"),
        Err(error) => assert_eq!(
            error,
            provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable.code()
        ),
    }

    // Once the source has stopped, the same refusal parks the switch for
    // repair. Its journal keeps the check, and inspect names it beside the
    // code, so the repair can say what to fix (#2662).
    let admitted = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    let stopped = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 30,
        })
        .await
        .unwrap();
    agent_runtime_transition_apply::drive_locked(&state, stopped, None)
        .await
        .unwrap();
    let parked = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(parked.state, AgentRuntimeTransitionStateV1::RepairRequired);
    assert_eq!(
        parked.target_failure,
        Some(
            AgentRuntimeTargetFailureV1::new(
                AgentRuntimeTargetFailureKindV1::CredentialUnavailable,
                provider_credential_profile::ProviderCredentialProfileErrorV1::Unavailable.code(),
            )
            .unwrap()
            .with_check(Some("credential_overlay_wrong_type"))
        )
    );
    let observed = serde_json::to_value(
        agent_runtime_transition_apply::inspect_projection(
            &state,
            agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
                schema_version: 1,
                agent_id: parked.intent.source.agent_id.clone(),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        observed["targetFailure"],
        json!({
            "kind": "credential_unavailable",
            "providerCode": "provider_credential_profile_unavailable",
            "check": "credential_overlay_wrong_type",
        }),
        "{observed}"
    );
    assert!(launcher.requests().is_empty());
}
