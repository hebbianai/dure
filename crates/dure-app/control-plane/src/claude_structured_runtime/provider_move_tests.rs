//! A Codex Chat goes on in Claude's Chat (#2857): the transition stopped the
//! Codex runtime, which has no journal here, and a new Claude conversation
//! takes the Agent's conversation over.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dure_app::{
    AgentIdV1, AgentRecordV1, AgentRuntimeLaunchSelectionV1, AgentRuntimeReplacementAuthorityV1,
    AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
    AgentRuntimeTransitionIntentV1, AgentTimelineEpochV1, ProjectIdV1, ProjectRecordV1,
    WorkspaceIdV1, WorkspaceRecordV1,
};
use dure_app_sqlite::SqliteDomainStore;

use super::*;
use crate::agent_conversation_api::AgentConversationRuntimeRegistry;
use crate::claude_sdk_host_supervisor::ClaudeSdkHostSupervisorConfiguration;

/// The programs a launch runs.
struct Programs {
    hmux_runtime: PathBuf,
    relay: PathBuf,
    node: PathBuf,
    entrypoint: PathBuf,
}

struct Fixture {
    root: tempfile::TempDir,
    workspace: PathBuf,
    store: Arc<SqliteDomainStore>,
    manager: ClaudeStructuredRuntimeManager<SqliteDomainStore>,
    codex: AgentInteractionBindingV1,
    /// The move, whose source is stopped.
    transition: AgentRuntimeTransitionRecordV1,
}

async fn stopped_codex_chat(
    programs: impl FnOnce(&Path) -> Programs,
    environment: impl FnOnce(&Path) -> BTreeMap<String, String>,
) -> Fixture {
    let root = crate::fixture_files::private_root();
    let folder = |name: &str| {
        let folder = root.path().join(name);
        dure_private_files::create_private_directory(&folder).unwrap();
        folder
    };
    let workspace = dunce::canonicalize(folder("workspace")).unwrap();
    let discovery_root = folder("discovery");
    let host_state_root = folder("host-state");
    let runtime_state_root = folder("runtime-state");
    let host_runtime_root = root.path().join("host-runtime");
    let programs = programs(&host_runtime_root);
    if !host_runtime_root.exists() {
        dure_private_files::create_private_directory(&host_runtime_root).unwrap();
    }
    let store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite3"))
            .await
            .unwrap(),
    );
    let project_id = ProjectIdV1::new("project-moved").unwrap();
    let workspace_id = WorkspaceIdV1::new("workspace-moved").unwrap();
    let agent_id = AgentIdV1::new("agent-moved").unwrap();
    let codex_id = ProviderIdV1::new("codex").unwrap();
    let root_path = workspace.to_string_lossy().into_owned();
    store
        .upsert_project(&ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: root_path.clone(),
            display_name: "Moved".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path,
            base_commit_sha: None,
            created_at_ms: 2,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
    store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id,
            provider_id: codex_id.clone(),
            display_name: "Moved".into(),
            created_at_ms: 3,
            updated_at_ms: 3,
        })
        .await
        .unwrap();
    let codex = AgentInteractionBindingV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-moved").unwrap(),
        agent_id: agent_id.clone(),
        provider_id: codex_id.clone(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: Some("codex-thread".into()),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "codex-runtime".into(),
            provider_epoch: "codex-server".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("timeline-moved").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 4,
        updated_at_ms: 4,
    };
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id,
        provider_id: codex_id,
        interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 4,
    };
    store
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();
    let conversation_service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
    conversation_service.create(&codex).await.unwrap();
    let admitted = store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("move-to-claude").unwrap(),
            idempotency_key: "move-to-claude-key".into(),
            source: selection,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: codex.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "codex-thread",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: Some(AgentRuntimeLaunchSelectionV1 {
                model: None,
                effort: None,
                permission_mode: Some(ProviderPermissionModeV1::Default),
            }),
            workspace_move: None,
            requested_at_ms: 5,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: Some(ProviderIdV1::new(CLAUDE_PROVIDER_ID).unwrap()),
        })
        .await
        .unwrap();
    let transition = store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 6,
        })
        .await
        .unwrap();
    let host = ClaudeConversationHost::new(
        ClaudeSdkHostSupervisorConfiguration::new(
            &programs.node,
            &programs.entrypoint,
            &host_state_root,
            &host_runtime_root,
            "host-moved",
            Vec::new(),
        )
        .unwrap(),
        "client-moved",
        Arc::clone(&conversation_service),
        Arc::new(AgentConversationRuntimeRegistry::default()),
    )
    .unwrap();
    let manager = ClaudeStructuredRuntimeManager::new(
        ClaudeStructuredRuntimeConfiguration {
            backend_generation: "backend-moved".into(),
            hmux_runtime: programs.hmux_runtime,
            discovery_root,
            relay_executable: programs.relay,
            address_root: runtime_state_root.clone(),
            state_root: runtime_state_root,
            environment: environment(root.path()),
        },
        Arc::new(ProviderCredentialProfileRegistry::new(
            root.path().to_path_buf(),
            Arc::clone(&store),
        )),
        conversation_service,
        Arc::new(host),
        Arc::clone(&store),
    );
    Fixture {
        root,
        workspace,
        store,
        manager,
        codex,
        transition,
    }
}

fn request(agent_id: &AgentIdV1) -> ClaudeStructuredOpenRequestV1 {
    ClaudeStructuredOpenRequestV1 {
        agent_id: agent_id.clone(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: None,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
    }
}

/// `moved` goes on in the conversation `codex` had, as Claude's.
fn assert_goes_on(moved: &AgentInteractionBindingV1, codex: &AgentInteractionBindingV1) {
    assert_eq!(moved.provider_id.as_str(), CLAUDE_PROVIDER_ID);
    assert_eq!(moved.interaction_session_id, codex.interaction_session_id);
    assert_eq!(moved.timeline_epoch, codex.timeline_epoch);
    assert_ne!(moved.runtime, codex.runtime);
}

#[tokio::test]
async fn a_codex_chat_is_taken_over_once_by_a_new_claude_conversation() {
    let fixture = stopped_codex_chat(
        |folder| {
            let program = crate::fixture_programs::never_started(folder.parent().unwrap());
            Programs {
                hmux_runtime: program.clone(),
                relay: program.clone(),
                node: program.clone(),
                entrypoint: program,
            }
        },
        |_| BTreeMap::new(),
    )
    .await;
    let Fixture {
        manager,
        codex,
        transition,
        ..
    } = &fixture;
    let request = request(&codex.agent_id);

    // The request must be the move's: not one that takes Codex's thread for a
    // conversation of Claude's, nor a move to another provider.
    let thread = ClaudeStructuredOpenRequestV1 {
        provider_conversation_ref: codex.provider_conversation_ref.clone(),
        ..request.clone()
    };
    assert!(replacement_dispatch(transition, &thread).is_err());
    let mut elsewhere = transition.clone();
    elsewhere.intent.target_provider_id = Some(ProviderIdV1::new("gemini").unwrap());
    assert!(replacement_dispatch(&elsewhere, &request).is_err());
    assert!(replacement_dispatch(transition, &request).is_ok());

    let moved = manager
        .prepare_structured_replacement(&request, transition, None)
        .await
        .unwrap();
    assert_goes_on(&moved, codex);
    assert_eq!(moved.provider_conversation_ref, None);
    assert_eq!(moved.binding_revision, codex.binding_revision + 1);
    // The Agent's own row names Codex until the move commits, and the launch
    // still finds its folder.
    let agent = fixture.store.agent(&codex.agent_id).await.unwrap().unwrap();
    assert_eq!(agent.provider_id.as_str(), "codex");
    let context = manager
        .runtime_context(&codex.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(context.cwd, fixture.workspace);
    // A new runtime of its own, which takes over no Query.
    let runtime = manager
        .read_runtime(&moved, &context.workspace_id, &context.cwd)
        .unwrap()
        .unwrap();
    assert_eq!(
        runtime.journal.state(),
        ClaudeRuntimeLaunchStateV1::Prepared
    );
    assert_eq!(runtime.journal.provider_predecessor(), None);
    assert_eq!(runtime.journal.replaces(), None);

    // Applied again, as after a backend restart, it finds its own target.
    assert_eq!(
        manager
            .prepare_structured_replacement(&request, transition, None)
            .await
            .unwrap(),
        moved
    );
}

/// The whole launch on a real Hmux with the real relay and SDK host: a first
/// start that fails leaves Claude's binding to retry from, and the retry
/// goes on in the same conversation.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires built Hmux, relay, pinned Node, and Claude driver dependencies"]
async fn a_codex_chat_goes_on_in_claudes_chat_after_a_failed_start() {
    let program =
        |name: &str| dunce::canonicalize(PathBuf::from(std::env::var_os(name).unwrap())).unwrap();
    let fixture = stopped_codex_chat(
        |folder| {
            let (node, entrypoint) = super::recovery_tests::install_sdk_host(folder);
            Programs {
                hmux_runtime: program("DURE_HMUX_RUNTIME_BIN"),
                relay: program("DURE_CLAUDE_PROCESS_RELAY_BIN"),
                node,
                entrypoint,
            }
        },
        |root| {
            let fail_once = root.join("fail-start-once");
            std::fs::write(&fail_once, b"armed\n").unwrap();
            BTreeMap::from([
                ("HOME".into(), root.to_string_lossy().into_owned()),
                ("PATH".into(), std::env::var("PATH").unwrap_or_default()),
                (
                    "HEBBIAN_TEST_CLAUDE_FAIL_START_ONCE_FILE".into(),
                    fail_once.to_string_lossy().into_owned(),
                ),
            ])
        },
    )
    .await;
    let Fixture {
        manager,
        codex,
        transition,
        ..
    } = &fixture;
    let request = request(&codex.agent_id);

    let failure = manager
        .open_replacement(
            request.clone(),
            transition,
            ProviderStateEnvironment::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        failure.error,
        ClaudeStructuredRuntimeErrorV1::HostAttachFailed
    );
    assert!(!fixture.root.path().join("fail-start-once").exists());
    let StructuredProviderTargetQuiescenceV1::ExactFailedBinding(failed) =
        failure.target_quiescence
    else {
        panic!("the failed target is not known to be gone");
    };
    assert_goes_on(&failed, codex);

    // Parked for repair, and then taken up again.
    let mut retry = transition.clone();
    retry.journal_revision += 2;
    retry.last_repair_operation_id = Some(OperationIdV1::new("move-to-claude-again").unwrap());
    retry.replacement_authority = Some(AgentRuntimeReplacementAuthorityV1(
        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: (*failed).clone(),
        },
    ));
    retry.validate().unwrap();
    let opened = manager
        .open_replacement(request, &retry, ProviderStateEnvironment::default())
        .await
        .map_err(|failure| (failure.error, failure.detail))
        .unwrap();
    assert_goes_on(&opened.binding, codex);
    assert_ne!(opened.binding.runtime, failed.runtime);
    assert!(manager.live_generation(&opened.binding).await.is_some());

    assert!(
        manager
            .stop(
                &codex.interaction_session_id,
                &opened.binding.runtime.runtime_generation,
            )
            .await
            .unwrap()
    );
}
