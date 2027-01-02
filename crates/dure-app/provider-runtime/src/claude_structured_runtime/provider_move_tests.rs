//! A Codex Chat goes on in Claude's Chat (#2857): the transition stopped the
//! Codex runtime, which has no journal here, and a new Claude conversation
//! takes the Agent's conversation over.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dure_app::{
    AgentIdV1, AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
    AgentRuntimeTransitionIntentV1,
};
use dure_app_sqlite::SqliteDomainStore;

use super::*;
use crate::agent_conversation_api::AgentConversationRuntimeRegistry;
use crate::claude_sdk_host_supervisor::ClaudeSdkHostSupervisorConfiguration;
use crate::fixture_store::sql;
use crate::provider_move_test_support::{self, StoppedChat, goes_back, resumed};

/// The programs a launch runs.
struct Programs {
    hmux_runtime: PathBuf,
    relay: PathBuf,
    node: PathBuf,
    entrypoint: PathBuf,
}

struct Fixture {
    /// Held, not read: the folder goes with it.
    _root: tempfile::TempDir,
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
    let StoppedChat {
        root,
        workspace,
        store,
        chat: codex,
        transition,
    } = provider_move_test_support::stopped_chat(source, target).await;
    let folder = |name: &str| {
        let folder = root.path().join(name);
        dure_private_files::create_private_directory(&folder).unwrap();
        folder
    };
    let discovery_root = folder("discovery");
    let host_state_root = folder("host-state");
    let runtime_state_root = folder("runtime-state");
    let host_runtime_root = root.path().join("host-runtime");
    let programs = programs(&host_runtime_root);
    if !host_runtime_root.exists() {
        dure_private_files::create_private_directory(&host_runtime_root).unwrap();
    }
    let conversation_service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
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
        _root: root,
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
    BTreeMap::from([
        (crate::person_home::VARIABLE.into(), root.clone()),
        ("PATH".into(), root),
    ])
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
            sql(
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
        sql(store, statement).await;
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
    sql(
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
    let mut fail_once = PathBuf::new();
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
            fail_once = root.join("fail-start-once");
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
    assert!(!fail_once.exists());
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
