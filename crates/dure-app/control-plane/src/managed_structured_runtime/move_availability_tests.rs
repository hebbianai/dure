use super::*;
use std::os::unix::fs::PermissionsExt;

/// A Chat agent of a provider whose moves Dure doesn't make yet is refused
/// with the move's own code, which clients word, not a bare invalid request
/// (#2662).
#[tokio::test]
async fn a_chat_runtime_without_moves_says_so_in_the_moves_own_code() {
    for provider in [
        ManagedProviderKind::OpenCode,
        ManagedProviderKind::Pi,
        ManagedProviderKind::Antigravity,
    ] {
        let root = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let store = Arc::new(
            SqliteDomainStore::open(root.path().join("domain.sqlite"))
                .await
                .unwrap(),
        );
        let manager = ManagedStructuredRuntimeManager::new(
            ManagedStructuredRuntimeConfiguration::new(
                "generation-fixture",
                ManagedProviderExecutable::missing(provider),
                "/bin/sh",
                "/bin/sh",
                root.path(),
                root.path(),
                root.path(),
            )
            .unwrap(),
            Arc::new(ProviderCredentialProfileRegistry::new(
                root.path().to_path_buf(),
                store.clone(),
            )),
            Arc::new(AgentConversationService::new(store.clone())),
            Arc::new(AgentConversationRuntimeRegistry::default()),
            store,
        );
        let refused = StructuredProviderRuntime::workspace_move_availability(&manager)
            .expect_err("only Codex Chat moves");
        assert_eq!(
            refused.code,
            "agent_project_move_structured_unsupported",
            "{}",
            provider.id()
        );
        assert_eq!(refused.kind, ErrorKind::RequestInvalid, "{}", provider.id());
        // Nothing started at the target: a refusal after the source stopped
        // parks for repair instead of being retried.
        assert_eq!(
            refused.target_quiescence,
            crate::structured_provider_runtime::StructuredProviderTargetQuiescenceV1::NoTarget,
            "{}",
            provider.id()
        );
    }
}
