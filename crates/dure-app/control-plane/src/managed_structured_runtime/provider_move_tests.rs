//! The way back of a Chat whose move to Claude could not finish (#2857).

use dure_app::ProviderPermissionModeV1;
use dure_provider_runtime::provider_move_test_support::{
    StoppedChat, goes_back, resumed, stopped_chat,
};

use super::*;
use crate::fixture_executable::write_fixture_executable;
use crate::structured_provider_runtime::{
    StructuredProviderOpenRequestV1, StructuredProviderRuntimeErrorKindV1,
};

/// The Agent goes back to the Codex conversation it had, in the same timeline.
#[tokio::test]
async fn a_codex_chat_comes_back_after_a_move_that_could_not_finish() {
    let fixture = stopped_chat("codex", "claude").await;
    let StoppedChat {
        root,
        store,
        chat: codex,
        transition,
        ..
    } = &fixture;
    let (failed, transition) = goes_back(store, codex, transition, "claude").await;
    let program = root.path().join("exits-at-launch");
    write_fixture_executable(&program, "#!/bin/sh\nexit 97\n");
    let conversations = Arc::new(AgentConversationService::new(Arc::clone(store)));
    let state_root = root.path().join("runtime-state");
    for folder in [&state_root, &root.path().join("discovery")] {
        dure_private_files::create_private_directory(folder).unwrap();
    }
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
