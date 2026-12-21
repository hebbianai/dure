use super::*;
use crate::managed_rehost_recovery::{Publication, RehostPublisher};
use crate::workflow_tests::native_session_lookup_tests::seed_native_agent;
use hmux_client::recovery_journal::{
    CompletedManagedRehostOperation, PendingManagedRehostOperation,
};
use hmux_runtime_contract::ProviderConversationIdentitySeed;

/// Who publishes the completed rehost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Publisher {
    /// A client naming the source and target generations.
    Generations,
    /// A client naming the operation and its source.
    Operation,
    /// The stranded-rehost sweep, after it ran the operation itself (#2958).
    Sweep,
    /// The sweep, for a rehost that completed while nobody published it.
    Completed,
    /// The same, while another Agent's binding of its conversation is newer.
    CompletedWentOn,
    /// The same, while another Agent holds the session it runs in.
    CompletedHeld,
}

#[tokio::test]
async fn completed_native_rehost_publication_never_invokes_recovery() {
    publication_never_invokes_recovery(Publisher::Generations, None).await;
}

#[tokio::test]
async fn completed_native_rehost_publishes_by_operation_identity() {
    publication_never_invokes_recovery(Publisher::Operation, None).await;
}

#[tokio::test]
async fn operation_publication_resolves_the_recorded_credential_without_a_client_hint() {
    publication_never_invokes_recovery(Publisher::Operation, Some("codex-account-b")).await;
    publication_never_invokes_recovery(Publisher::Operation, Some("missing-profile")).await;
}

#[tokio::test]
async fn the_sweep_publishes_a_rehost_it_finished_to_the_agent_bound_to_its_source() {
    publication_never_invokes_recovery(Publisher::Sweep, None).await;
}

#[tokio::test]
async fn the_sweep_publishes_a_completed_rehost_nobody_published_unless_another_agent_went_on() {
    publication_never_invokes_recovery(Publisher::Completed, None).await;
    publication_never_invokes_recovery(Publisher::CompletedWentOn, None).await;
    publication_never_invokes_recovery(Publisher::CompletedHeld, None).await;
}

async fn publication_never_invokes_recovery(publisher: Publisher, launch_reference: Option<&str>) {
    let by_operation = publisher != Publisher::Generations;
    let agent_id = AgentIdV1::new("publication-observation-agent").unwrap();
    let (root, mut state, launcher, _, _) = fixture_with_source_launch_authority(
        Vec::new(),
        Vec::new(),
        Vec::new(),
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    if launch_reference == Some("codex-account-b") {
        let accounts = root.path().join("accounts");
        fs::create_dir(&accounts).unwrap();
        fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
        let directory = accounts.join("codex-account-b");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        state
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
    }
    state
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
    let request = hmux_client::ManagedRehostRequest::new(
        "publication-observation-operation",
        "coordinator-session",
        "coordinator-workspace",
        "coordinator-runner",
        "coordinator-instance",
        1,
        "coordinator-host",
        "coordinator-terminal",
        true,
    )
    .unwrap();
    let stop = hmux_client::ManagedStopReceipt::from_request(
        request.source(),
        hmux_client::ManagedStopOutcome::Stopped,
        "fixture source stopped",
    )
    .unwrap();
    let replacement = hmux_client::ManagedCreateReceipt::new(
        "publication-observation-create",
        "publication-observation-target",
        "coordinator-workspace",
        "codex",
        hmux_client::PermissionMode::Default,
        &state.hmux_identity.discovery_root,
        hmux_client::ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        hmux_client::ManagedCreateGenerationFence::new(
            "target-runner",
            "target-instance",
            2,
            "target-host",
            "target-terminal",
        )
        .unwrap(),
    )
    .unwrap();
    let receipt = hmux_client::ManagedRehostReceipt::new(
        &request,
        stop,
        replacement,
        "conversation-1",
        launch_reference.map(str::to_owned),
        false,
    )
    .unwrap();
    record_completion(&state.hmux_identity.discovery_root, &request, &receipt);
    let resolution = hmux_client::ManagedRehostResolution::from_receipts(
        request.operation_id(),
        receipt.source_stop_receipt(),
        receipt.replacement_receipt(),
    )
    .unwrap();
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("rehost-resolution.json"),
        serde_json::to_vec(&resolution).unwrap(),
    )
    .unwrap();
    let target: WorkflowSessionGenerationV1 = serde_json::from_value(json!({
        "sessionId": "publication-observation-target", "workspaceId": "coordinator-workspace",
        "providerId": "codex", "runnerPrincipal": "target-runner", "runnerInstance": "target-instance",
        "channelEpoch": "2", "hostInstanceId": "target-host", "terminalEpoch": "target-terminal",
    })).unwrap();
    write_ready_hmux_session(&state, &target, "conversation-1");
    let called = root.path().join("recovery-invoked");
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    write_fixture_executable(
        &runtime,
        format!(
            "#!/bin/sh\nprintf invoked > '{}'\nexit 91\n",
            called.display()
        ),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    let body = json!({
        "schemaVersion": 1, "agentId": agent_id, "operationId": request.operation_id(),
        "providerId": "codex", "targetCredential": { "kind": "provider_default" },
        "source": resolution.source_generation(), "target": resolution.current_generation(),
    });
    let body = if by_operation {
        json!({
            "schemaVersion": 1, "agentId": agent_id, "operationId": request.operation_id(),
            "sourceSessionId": request.source().session_id(),
            "sourceWorkspaceId": request.source().workspace_id(),
        })
    } else {
        body
    };
    if publisher == Publisher::Operation {
        for (field, value) in [
            ("operationId", json!("missing-operation")),
            ("sourceSessionId", json!("wrong-source")),
            ("sourceWorkspaceId", json!("wrong-workspace")),
            ("targetCredential", json!({ "kind": "provider_default" })),
        ] {
            let mut wrong = body.clone();
            wrong[field] = value;
            assert!(
                dispatch(&state, &native_rehost_request(&state, wrong))
                    .await
                    .is_err()
            );
        }
        assert_eq!(
            state
                .store
                .agent_runtime_selection(&agent_id)
                .await
                .unwrap()
                .unwrap()
                .revision,
            1
        );
        assert!(!called.exists());
    }
    if publisher == Publisher::Sweep {
        let operation = |source_session_id: &str| PendingManagedRehostOperation {
            operation_id: request.operation_id().into(),
            source_session_id: source_session_id.into(),
            source_workspace_id: request.source().workspace_id().into(),
            created_unix_ms: 0,
            progress_checkpointed: true,
            conversation: None,
        };
        let unbound = operation("unbound-session");
        assert_eq!(
            RehostPublisher::publish(&state, &unbound).await,
            Ok(Publication::NoAgent)
        );
        let bound = operation(request.source().session_id());
        // Only the mutation authority writes the store.
        assert_eq!(
            RehostPublisher::publish(&state, &bound).await,
            Err("runtime_idle_authority_unavailable".to_owned())
        );
        make_fixture_mutation_authority(&mut state);
        assert_eq!(
            RehostPublisher::publish(&state, &bound).await,
            Ok(Publication::Published)
        );
        assert_eq!(
            state
                .store
                .agent_runtime_selection(&agent_id)
                .await
                .unwrap()
                .unwrap()
                .revision,
            2
        );
    }
    if let Publisher::Completed | Publisher::CompletedWentOn | Publisher::CompletedHeld = publisher
    {
        let completed = |source_session_id: &str| CompletedManagedRehostOperation {
            operation_id: request.operation_id().into(),
            source_session_id: source_session_id.into(),
            source_workspace_id: request.source().workspace_id().into(),
            created_unix_ms: 0,
            completed_unix_ms: Some(0),
            conversation: Some(
                ProviderConversationIdentitySeed::new("claude", "conversation-1").unwrap(),
            ),
        };
        make_fixture_mutation_authority(&mut state);
        let workspace = request.source().workspace_id();
        let refusal = match publisher {
            Publisher::CompletedWentOn => {
                let conversation = Some("conversation-1");
                seed_native_agent(&state, "later", "later-session", workspace, conversation).await;
                Some("its conversation went on in another session")
            }
            Publisher::CompletedHeld => {
                seed_native_agent(&state, "holder", &target.session_id, workspace, None).await;
                Some("another Agent holds the session it runs in")
            }
            _ => None,
        };
        assert_eq!(
            RehostPublisher::publish_successor(&state, &completed("unbound-session")).await,
            Ok(Publication::NoAgent)
        );
        let bound = completed(request.source().session_id());
        let published = RehostPublisher::publish_successor(&state, &bound).await;
        let revision = state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .revision;
        assert!(!called.exists());
        if let Some(refusal) = refusal {
            assert_eq!(published, Ok(Publication::Declined(refusal.to_owned())));
            assert_eq!(revision, 1);
            return;
        }
        assert_eq!(published, Ok(Publication::Published));
        assert_eq!(revision, 2);
    }
    // After the sweep, this is a replay of its publication.
    let result = dispatch(&state, &native_rehost_request(&state, body.clone())).await;
    assert!(
        !called.exists(),
        "publishing a completed binding invoked runtime recovery: {result:?}"
    );
    if launch_reference == Some("missing-profile") {
        let error = result.unwrap_err();
        assert_eq!(error.code, "agent_runtime_native_rehost_conflict");
        assert_eq!(
            state
                .store
                .agent_runtime_selection(&agent_id)
                .await
                .unwrap()
                .unwrap()
                .revision,
            1
        );
        assert!(launcher.requests().is_empty());
        return;
    }
    let first = result.unwrap();
    assert_eq!(first["receipt"]["selectionRevision"], 2);
    if launch_reference.is_some() {
        assert_eq!(
            first["receipt"]["executionProfile"]["reference_id"],
            "account-b"
        );
    }
    assert_eq!(
        first["receipt"]["authority"]["authority"]["binding"]["sessionId"],
        target.session_id
    );
    let replay = dispatch(&state, &native_rehost_request(&state, body))
        .await
        .unwrap();
    assert_eq!(first, replay);
    assert!(!called.exists());
    assert!(launcher.requests().is_empty());
}
