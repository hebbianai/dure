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
use crate::managed_structured_runtime::{
    ManagedProviderExecutable, ManagedProviderKind, ManagedStructuredRuntimeConfiguration,
    ManagedStructuredRuntimeManager,
};
use crate::structured_provider_runtime::{
    StructuredProviderOpenRequestV1, StructuredProviderRuntimeErrorKindV1,
};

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
    stopped_chat(("codex", CLAUDE_PROVIDER_ID), programs, environment).await
}

/// A Chat of `source` that a move to `target` stopped.
async fn stopped_chat(
    (source, target): (&str, &str),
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
    let codex_id = ProviderIdV1::new(source).unwrap();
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

/// The person's Resume of `transition`, after its start of `cut_off`.
fn resumed(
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

/// Programs that end as soon as they start.
fn exit_at_launch(folder: &Path) -> Programs {
    let program = folder.parent().unwrap().join("exits-at-launch");
    crate::fixture_executable::write_fixture_executable(&program, "#!/bin/sh\nexit 97\n");
    Programs {
        hmux_runtime: program.clone(),
        relay: program.clone(),
        node: program.clone(),
        entrypoint: program,
    }
}

fn in_its_own_home(root: &Path) -> BTreeMap<String, String> {
    let root = root.to_string_lossy().into_owned();
    BTreeMap::from([("HOME".into(), root.clone()), ("PATH".into(), root)])
}

/// Programs no test here starts.
fn unused_programs(folder: &Path) -> Programs {
    let program = crate::fixture_programs::never_started(folder.parent().unwrap());
    Programs {
        hmux_runtime: program.clone(),
        relay: program.clone(),
        node: program.clone(),
        entrypoint: program,
    }
}

/// The move `transition` of the Chat `source` couldn't start its `target`, and
/// the person resumes the Agent: the Chat it left there, and the way back.
async fn goes_back(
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
                failure: dure_app::AgentRuntimeTargetFailureV1 {
                    kind: dure_app::AgentRuntimeTargetFailureKindV1::LaunchFailed,
                    provider_code: "start_failed".into(),
                    check: None,
                },
                replacement_authority:
                    dure_app::AgentRuntimeReplacementAuthorityUpdateV1::Replace {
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
        .supersede_agent_runtime_transition(&dure_app::AgentRuntimeTransitionSupersedeRequestV1 {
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

/// A move from Claude to Codex whose first start failed: the Agent goes back
/// to the Claude conversation it had, in the same timeline, on a new runtime.
#[tokio::test]
async fn a_claude_chat_comes_back_after_a_move_that_could_not_finish() {
    let fixture = stopped_chat((CLAUDE_PROVIDER_ID, "codex"), unused_programs, |_| {
        BTreeMap::new()
    })
    .await;
    let Fixture {
        store,
        manager,
        codex: claude,
        transition,
        ..
    } = &fixture;
    let (failed, transition) = goes_back(store, claude, transition, "codex").await;

    let request = ClaudeStructuredOpenRequestV1 {
        provider_conversation_ref: claude.provider_conversation_ref.clone(),
        ..request(&claude.agent_id)
    };
    assert!(replacement_dispatch(&transition, &request).is_ok());
    let returned = manager
        .prepare_structured_replacement(&request, &transition, None)
        .await
        .unwrap();
    assert_eq!(returned.provider_id.as_str(), CLAUDE_PROVIDER_ID);
    assert_eq!(
        returned.provider_conversation_ref,
        claude.provider_conversation_ref
    );
    assert_eq!(returned.timeline_epoch, claude.timeline_epoch);
    assert_eq!(returned.binding_revision, failed.binding_revision + 1);
    assert_ne!(returned.runtime, claude.runtime);
    // Applied again, as after a backend restart, it finds its own target.
    assert_eq!(
        manager
            .prepare_structured_replacement(&request, &transition, None)
            .await
            .unwrap(),
        returned
    );
}

/// The other direction, on the manager that runs Codex.
#[tokio::test]
async fn a_codex_chat_comes_back_after_a_move_that_could_not_finish() {
    let fixture = stopped_codex_chat(unused_programs, |_| BTreeMap::new()).await;
    let Fixture {
        root,
        store,
        codex,
        transition,
        ..
    } = &fixture;
    let (failed, transition) = goes_back(store, codex, transition, CLAUDE_PROVIDER_ID).await;
    let program = root.path().join("exits-at-launch");
    crate::fixture_executable::write_fixture_executable(&program, "#!/bin/sh\nexit 97\n");
    let conversations = Arc::new(AgentConversationService::new(Arc::clone(store)));
    let state_root = root.path().join("runtime-state");
    let manager = ManagedStructuredRuntimeManager::new(
        ManagedStructuredRuntimeConfiguration::new(
            "backend-moved",
            ManagedProviderExecutable::new(ManagedProviderKind::Codex, program.clone()),
            program.clone(),
            program,
            root.path().join("discovery"),
            state_root.clone(),
            state_root,
        )
        .unwrap(),
        Arc::new(ProviderCredentialProfileRegistry::new(
            root.path().to_path_buf(),
            Arc::clone(store),
        )),
        Arc::clone(&conversations),
        Arc::new(AgentConversationRuntimeRegistry::default()),
        Arc::clone(store),
    );
    let request = StructuredProviderOpenRequestV1 {
        agent_id: codex.agent_id.clone(),
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: codex.provider_conversation_ref.clone(),
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
    };
    // The program exits at launch; the binding is replaced first. Applied
    // again, as after a backend restart, it finds its own target.
    let mut returned = None;
    for _ in 0..2 {
        let error = manager
            .open_replacement_runtime(
                request.clone(),
                &transition,
                ProviderStateEnvironment::default(),
            )
            .await
            .unwrap_err();
        assert_ne!(
            error.kind,
            StructuredProviderRuntimeErrorKindV1::RuntimeConflict,
            "{error:?}"
        );
        let binding = conversations
            .binding(&codex.interaction_session_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(binding.provider_id, codex.provider_id);
        assert_eq!(
            binding.provider_conversation_ref,
            codex.provider_conversation_ref
        );
        assert_eq!(binding.timeline_epoch, codex.timeline_epoch);
        assert_eq!(binding.binding_revision, failed.binding_revision + 1);
        let earlier = returned.replace(binding.clone());
        assert!(earlier.is_none_or(|earlier| earlier == binding));
    }
    // Resumed once more, it replaces the start of its own that was cut off.
    let cut_off = returned.unwrap();
    let again = resumed(&transition, &cut_off);
    manager
        .open_replacement_runtime(request, &again, ProviderStateEnvironment::default())
        .await
        .unwrap_err();
    let binding = conversations
        .binding(&codex.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(binding.binding_revision, cut_off.binding_revision + 1);
    assert_ne!(binding.runtime, cut_off.runtime);
    assert_eq!(binding.timeline_epoch, codex.timeline_epoch);
}

/// An Agent that moved from Codex to Claude in its terminal opens as a Chat:
/// Codex's Chat it had before ended then, and Claude's takes its place with a
/// timeline of its own for the terminal's conversation.
#[tokio::test]
async fn a_terminal_that_came_from_codex_opens_as_claudes_chat() {
    let fixture = stopped_codex_chat(exit_at_launch, in_its_own_home).await;
    let Fixture {
        manager,
        store,
        codex,
        ..
    } = &fixture;
    let transition = terminal_opens_as_a_chat(store, codex).await;
    let request = ClaudeStructuredOpenRequestV1 {
        provider_conversation_ref: Some(TERMINAL_CONVERSATION.into()),
        ..request(&codex.agent_id)
    };
    let failure = manager
        .open_replacement(
            request.clone(),
            &transition,
            ProviderStateEnvironment::default(),
        )
        .await
        .unwrap_err();
    let current = async || {
        let chat = store.agent_interaction(&codex.interaction_session_id);
        chat.await.unwrap().unwrap()
    };
    let opened = current().await;
    assert_eq!(
        opened.provider_id.as_str(),
        CLAUDE_PROVIDER_ID,
        "{:?}",
        failure.error
    );
    assert_eq!(
        opened.provider_conversation_ref.as_deref(),
        Some(TERMINAL_CONVERSATION)
    );
    assert_eq!(opened.binding_revision, codex.binding_revision + 1);
    assert_ne!(opened.timeline_epoch, codex.timeline_epoch);

    // The backend ended before it recorded that start: the next one replaces it.
    manager
        .open_replacement(
            request.clone(),
            &transition,
            ProviderStateEnvironment::default(),
        )
        .await
        .unwrap_err();
    let cut_off = opened;
    let opened = current().await;
    assert_eq!(opened.binding_revision, cut_off.binding_revision + 1);
    assert_eq!(opened.timeline_epoch, cut_off.timeline_epoch);

    // Resumed after it was recorded, it replaces it too.
    let again = resumed(&transition, &opened);
    manager
        .open_replacement(request, &again, ProviderStateEnvironment::default())
        .await
        .unwrap_err();
    let again = current().await;
    assert_eq!(again.binding_revision, opened.binding_revision + 1);
    assert_eq!(again.timeline_epoch, opened.timeline_epoch);
}

/// A Claude Agent went to its terminal and cleared the conversation there. Its
/// Chat opens on the terminal's, not on the one its earlier Chat holds, whether
/// that one has a name or not.
#[tokio::test]
async fn a_terminal_after_clear_opens_on_its_own_conversation() {
    for named in [true, false] {
        let agents = (CLAUDE_PROVIDER_ID, "codex");
        let fixture = stopped_chat(agents, exit_at_launch, in_its_own_home).await;
        let Fixture { manager, store, .. } = &fixture;
        let session = &fixture.codex.interaction_session_id;
        if !named {
            crate::service_fixture::sql(
                store,
                "UPDATE agent_interaction_sessions SET provider_conversation_ref = NULL",
            )
            .await;
        }
        let earlier = store.agent_interaction(session).await.unwrap().unwrap();
        assert_eq!(earlier.provider_conversation_ref.is_some(), named);
        let place = manager.runtime_context(session).await.unwrap().unwrap();
        manager
            .create_runtime(&earlier, &place.workspace_id, &place.cwd, None)
            .unwrap();
        let transition = terminal_opens_as_a_chat(store, &earlier).await;
        let request = ClaudeStructuredOpenRequestV1 {
            provider_conversation_ref: Some(TERMINAL_CONVERSATION.into()),
            ..request(&earlier.agent_id)
        };
        // Its program exits at launch; the Chat is replaced first.
        let failure = manager
            .open_replacement(request, &transition, ProviderStateEnvironment::default())
            .await
            .unwrap_err();
        let opened = store.agent_interaction(session).await.unwrap().unwrap();
        assert_eq!(
            opened.provider_conversation_ref.as_deref(),
            Some(TERMINAL_CONVERSATION),
            "{named}: {:?}",
            failure.error
        );
        assert_eq!(opened.binding_revision, earlier.binding_revision + 1);
        assert_ne!(opened.timeline_epoch, earlier.timeline_epoch);
    }
}

const TERMINAL_CONVERSATION: &str = "99999999-8888-4777-8666-555555555555";

/// The change of a Claude terminal to a Chat, whose terminal is stopped. The
/// Agent came there from Codex, whose Chat `earlier` is still on record.
async fn terminal_opens_as_a_chat(
    store: &SqliteDomainStore,
    earlier: &AgentInteractionBindingV1,
) -> AgentRuntimeTransitionRecordV1 {
    for statement in [
        "DELETE FROM agent_runtime_transitions",
        "DELETE FROM agent_runtime_selections",
        "UPDATE agents SET provider_id = 'claude'",
    ] {
        crate::service_fixture::sql(store, statement).await;
    }
    let agent = store.agent(&earlier.agent_id).await.unwrap().unwrap();
    let native = SessionBindingRecordV1 {
        agent_id: agent.agent_id.clone(),
        runtime_kind_id: dure_app::RuntimeKindIdV1::new("runtime.hmux").unwrap(),
        session_id: "claude-terminal".into(),
        provider_conversation_id: Some(TERMINAL_CONVERSATION.into()),
        credential_reference_id: None,
        binding_generation: 1,
        bound_at_ms: 5,
    };
    store.upsert_session_binding(&native).await.unwrap();
    let authority = dure_app::AgentCheckpointBindingAuthorityV1 {
        schema_version: dure_app::AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
        binding: native,
        runtime_workspace_id: agent.workspace_id.as_str().into(),
        runner_principal: "runner".into(),
        runner_instance: "runner-instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host".into(),
        terminal_epoch: "terminal".into(),
        updated_at_ms: 5,
    };
    store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
    let selection = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent.agent_id.clone(),
        provider_id: agent.provider_id.clone(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 5,
    };
    store
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();
    let admitted = store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("open-as-chat").unwrap(),
            idempotency_key: "open-as-chat-key".into(),
            source: selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                TERMINAL_CONVERSATION,
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: 6,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: 7,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn a_codex_chat_is_taken_over_once_by_a_new_claude_conversation() {
    let fixture = stopped_codex_chat(unused_programs, |_| BTreeMap::new()).await;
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
    // Resumed, it replaces the start that was cut off.
    let again = manager
        .prepare_structured_replacement(&request, &resumed(transition, &moved), None)
        .await
        .unwrap();
    assert_goes_on(&again, codex);
    assert_eq!(again.binding_revision, moved.binding_revision + 1);
    assert_ne!(again.runtime, moved.runtime);

    // Claude names the conversation after the start was recorded. The next
    // start goes on in it, also when it is applied again.
    let retry = resumed(transition, &again);
    crate::service_fixture::sql(
        &fixture.store,
        "UPDATE agent_interaction_sessions SET provider_conversation_ref = 'named-later', \
         binding_revision = binding_revision + 1, updated_at_ms = updated_at_ms + 1",
    )
    .await;
    let named = manager
        .prepare_structured_replacement(&request, &retry, None)
        .await
        .unwrap();
    assert_goes_on(&named, codex);
    assert_ne!(named.runtime, again.runtime);
    assert_eq!(
        named.provider_conversation_ref.as_deref(),
        Some("named-later")
    );
    assert_eq!(
        manager
            .prepare_structured_replacement(&request, &retry, None)
            .await
            .unwrap(),
        named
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
    let retry = resumed(transition, &failed);
    let unsettled = manager
        .open_replacement(request.clone(), &retry, ProviderStateEnvironment::default())
        .await
        .map_err(|failure| (failure.error, failure.detail))
        .unwrap()
        .binding;
    assert_goes_on(&unsettled, codex);
    assert_ne!(unsettled.runtime, failed.runtime);
    assert!(manager.live_generation(&unsettled).await.is_some());

    // Nobody recorded that this start succeeded, as when the backend ended
    // right then. Claude named its conversation since. A resume stops its
    // program before it starts another, in that conversation.
    let retry = resumed(&retry, &unsettled);
    let conversation = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let agent = AgentTimelineStore::agent_interaction_for_agent(
                fixture.store.as_ref(),
                &codex.agent_id,
            );
            let current = agent.await.unwrap().unwrap();
            if let Some(conversation) = current.provider_conversation_ref {
                break conversation;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let opened = manager
        .open_replacement(request, &retry, ProviderStateEnvironment::default())
        .await
        .map_err(|failure| (failure.error, failure.detail))
        .unwrap();
    assert_goes_on(&opened.binding, codex);
    assert_eq!(opened.binding.provider_conversation_ref, Some(conversation));
    assert_ne!(opened.binding.runtime, unsettled.runtime);
    assert!(manager.live_generation(&unsettled).await.is_none());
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
