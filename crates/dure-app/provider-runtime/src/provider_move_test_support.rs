//! A Chat that a move to another provider stopped (#2857), for the tests of
//! the managers that start the other provider's or this one's again.

use std::path::PathBuf;
use std::sync::Arc;

use dure_app::*;
use dure_app_sqlite::SqliteDomainStore;

use crate::agent_conversation::AgentConversationService;

pub struct StoppedChat {
    pub root: tempfile::TempDir,
    pub workspace: PathBuf,
    pub store: Arc<SqliteDomainStore>,
    pub chat: AgentInteractionBindingV1,
    /// The move, whose source is stopped.
    pub transition: AgentRuntimeTransitionRecordV1,
}

/// A Chat of `source` that a move to `target` stopped.
pub async fn stopped_chat(source: &str, target: &str) -> StoppedChat {
    let root = crate::fixture_files::private_root();
    let workspace = root.path().join("workspace");
    dure_private_files::create_private_directory(&workspace).unwrap();
    let workspace = dunce::canonicalize(workspace).unwrap();
    let store = Arc::new(
        SqliteDomainStore::open(root.path().join("domain.sqlite3"))
            .await
            .unwrap(),
    );
    let project_id = ProjectIdV1::new("project-moved").unwrap();
    let workspace_id = WorkspaceIdV1::new("workspace-moved").unwrap();
    let agent_id = AgentIdV1::new("agent-moved").unwrap();
    let source_id = ProviderIdV1::new(source).unwrap();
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
            provider_id: source_id.clone(),
            display_name: "Moved".into(),
            created_at_ms: 3,
            updated_at_ms: 3,
        })
        .await
        .unwrap();
    let chat = AgentInteractionBindingV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: AgentInteractionSessionIdV1::new("interaction-moved").unwrap(),
        agent_id: agent_id.clone(),
        provider_id: source_id.clone(),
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
        provider_id: source_id,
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
    AgentConversationService::new(Arc::clone(&store))
        .create(&chat)
        .await
        .unwrap();
    let admitted = store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("move-to-claude").unwrap(),
            idempotency_key: "move-to-claude-key".into(),
            source: selection,
            source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: chat.clone(),
            },
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: AgentProviderConversationPlanV1::resume("codex-thread")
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
            target_provider_id: Some(ProviderIdV1::new(target).unwrap()),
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
    StoppedChat {
        root,
        workspace,
        store,
        chat,
        transition,
    }
}

/// The person's Resume of `transition`, after its start of `cut_off`.
pub fn resumed(
    transition: &AgentRuntimeTransitionRecordV1,
    cut_off: &AgentInteractionBindingV1,
) -> AgentRuntimeTransitionRecordV1 {
    let mut resumed = transition.clone();
    resumed.journal_revision += 2;
    let repair = format!("resume-{}", cut_off.binding_revision);
    resumed.last_repair_operation_id = Some(OperationIdV1::new(repair).unwrap());
    resumed.replacement_authority = Some(AgentRuntimeReplacementAuthorityV1(
        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: cut_off.clone(),
        },
    ));
    resumed.validate().unwrap();
    resumed
}

/// The move `transition` of the Chat `source` couldn't start its `target`, and
/// the person resumes the Agent: the Chat it left there, and the way back.
pub async fn goes_back(
    store: &SqliteDomainStore,
    source: &AgentInteractionBindingV1,
    transition: &AgentRuntimeTransitionRecordV1,
    target: &str,
) -> (AgentInteractionBindingV1, AgentRuntimeTransitionRecordV1) {
    let failed = store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: source.interaction_session_id.clone(),
            expected_binding_revision: source.binding_revision,
            source: source.runtime.clone(),
            source_execution_profile: source.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: "unsettled-target".into(),
                provider_epoch: "unsettled-server".into(),
            },
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: None,
            target_provider_id: Some(ProviderIdV1::new(target).unwrap()),
            replaced_at_ms: 7,
        })
        .await
        .unwrap();
    let parked = store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: transition.intent.operation_id.clone(),
            expected_journal_revision: transition.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                failure: AgentRuntimeTargetFailureV1 {
                    kind: AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    provider_code: "start_failed".into(),
                    check: None,
                },
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::Replace {
                    authority: Some(Box::new(AgentRuntimeReplacementAuthorityV1(
                        AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                            binding: failed.clone(),
                        },
                    ))),
                },
                replacement_workspace: None,
            },
            advanced_at_ms: 8,
        })
        .await
        .unwrap();
    let mut back = parked.intent.clone();
    back.operation_id = OperationIdV1::new("back").unwrap();
    back.idempotency_key = "back-key".into();
    back.target_provider_id = None;
    back.target_launch_selection = None;
    back.requested_at_ms = 9;
    store
        .supersede_agent_runtime_transition(&AgentRuntimeTransitionSupersedeRequestV1 {
            schema_version: 1,
            operation_id: parked.intent.operation_id.clone(),
            expected_journal_revision: parked.journal_revision,
            superseded_at_ms: 9,
            successor_intent: back.clone(),
        })
        .await
        .unwrap();
    let transition = store
        .agent_runtime_transition(&back.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(transition.left_with_another_provider(), Some(&failed));
    (failed, transition)
}
