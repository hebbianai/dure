//! A Claude manager with the broker and SDK host at fixture boundaries.
use super::*;
use crate::SqliteDomainStore;
use crate::agent_conversation_api::AgentConversationRuntimeRegistry;
use crate::claude_sdk_host_supervisor::ClaudeSdkHostSupervisorConfiguration;

pub fn manager(
    root: &Path,
    runtime: &Path,
    store: Arc<SqliteDomainStore>,
    service: Arc<AgentConversationService<SqliteDomainStore>>,
    registry: Arc<AgentConversationRuntimeRegistry>,
    generation: &str,
) -> ClaudeStructuredRuntimeManager<SqliteDomainStore> {
    let discovery_root = root.join("discovery");
    let host_state_root = root.join("host-state");
    let host_runtime_root = root.join("host-runtime");
    let runtime_state_root = root.join("runtime-state");
    let credential_root = root.join("credentials");
    for directory in [
        &discovery_root,
        &host_state_root,
        &host_runtime_root,
        &runtime_state_root,
        &credential_root,
    ] {
        dure_private_files::create_private_folders(directory).unwrap();
    }
    let executable = crate::fixture_programs::never_started(root);
    let host = Arc::new(
        ClaudeConversationHost::new(
            ClaudeSdkHostSupervisorConfiguration::new(
                &executable,
                &executable,
                host_state_root,
                host_runtime_root,
                "host-managed-create-recovery-test",
                Vec::new(),
            )
            .unwrap(),
            "client-managed-create-recovery-test",
            Arc::clone(&service),
            registry,
        )
        .unwrap(),
    );
    ClaudeStructuredRuntimeManager::new(
        ClaudeStructuredRuntimeConfiguration {
            backend_generation: generation.into(),
            hmux_runtime: runtime.to_path_buf(),
            discovery_root,
            relay_executable: executable,
            address_root: runtime_state_root.clone(),
            state_root: runtime_state_root,
            environment: BTreeMap::from([
                (
                    crate::person_home::VARIABLE.into(),
                    root.display().to_string(),
                ),
                ("PATH".into(), root.display().to_string()),
            ]),
        },
        Arc::new(ProviderCredentialProfileRegistry::new(
            credential_root,
            Arc::clone(&store),
        )),
        service,
        host,
        store,
    )
}

#[cfg(all(unix, feature = "test-support"))]
impl ClaudeStructuredRuntimeManager<SqliteDomainStore> {
    pub async fn seed_stopped(&self, binding: &AgentInteractionBindingV1) {
        let context = self
            .runtime_context(&binding.interaction_session_id)
            .await
            .unwrap()
            .unwrap();
        let mut source = self
            .create_runtime(binding, &context.workspace_id, &context.cwd, None)
            .unwrap();
        source.journal.stopped();
        write_journal(&source.files.runtime_directory, &source.journal).unwrap();
    }

    pub async fn answer_prepared_launch(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> (
        hmux_host::local_discovery::LifetimeLock,
        hmux_client::ManagedCreateReceipt,
    ) {
        let context = self
            .runtime_context(&binding.interaction_session_id)
            .await
            .unwrap()
            .unwrap();
        let prepared = self
            .read_runtime(binding, &context.workspace_id, &context.cwd)
            .unwrap()
            .unwrap();
        assert_eq!(
            prepared.journal.state(),
            ClaudeRuntimeLaunchStateV1::Prepared
        );
        assert!(prepared.journal.failure().is_none());
        let files = prepared.files;
        let _listener = crate::private_driver_socket::bind_endpoint(&files.endpoint).unwrap();
        self.host
            .serve_query(binding, prepared.journal.query_identity())
            .await;
        crate::managed_create_recovery_test_support::publish_completed_successor(
            &self.configuration.discovery_root,
            &context.workspace_id,
            &files.relay_session_id,
            &files.create_idempotency_key,
            CLAUDE_PROVIDER_ID,
        )
    }
}
