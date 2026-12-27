use super::{
    adoption, probe_local_session, product_catalog, project_known_healthy_session, HmuxManager,
    LocalSessionObserver, ObserverAttachOptions, ProviderConversationIdentityDescriptor,
    SessionClass, SessionDescriptor, SessionLifecycle, SessionProbeStatus, SessionSelector,
    SessionSummary,
};
use hmux_client::{
    recovery_journal::managed_create_ledger, PermissionMode, ProviderConversationIdentitySeed,
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
use tauri::AppHandle;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedConversationIdentity {
    pub session_id: String,
    pub workspace_id: String,
    pub provider_id: String,
    pub conversation_id: String,
}

/// The session on this computer that holds a conversation's one writer
/// claim, whether or not this app lists its Agent. `running` is false while a
/// create holds its pre-start claim and has not completed yet.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationWriter {
    pub session_id: String,
    pub workspace_id: String,
    pub running: bool,
}

/// The session that holds this exact conversation in the ledger under
/// `discovery_root`, or `None` when nobody holds it. Distinguishes a claim
/// whose create has completed (`running: true`) from one still starting
/// (`running: false`). It asks no Host. Like every admission, it records the
/// exit of a holder that has ended.
fn conversation_writer_in(
    discovery_root: &Path,
    provider_id: &str,
    conversation_id: &str,
) -> Result<Option<ConversationWriter>, String> {
    let identity = ProviderConversationIdentitySeed::new(provider_id, conversation_id)
        .map_err(|error| error.to_string())?;
    let holder = managed_create_ledger::conversation_writer_holder(discovery_root, &identity, &[])?;
    let Some(holder) = holder else {
        return Ok(None);
    };
    let running = managed_create_ledger::completed_create_receipt(
        discovery_root,
        holder.workspace_id(),
        holder.session_id(),
    )?
    .is_some();
    Ok(Some(ConversationWriter {
        session_id: holder.session_id().to_string(),
        workspace_id: holder.workspace_id().to_string(),
        running,
    }))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExistingManagedWriterRequest {
    pub session_id: String,
    pub workspace_id: String,
    pub provider_id: String,
    pub conversation_id: String,
    pub cwd: String,
    pub permission_mode: PermissionMode,
    pub credential_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExistingManagedWriterInspection {
    pub session: SessionSummary,
    pub idempotency_key: String,
    pub conversation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
    pub permission_mode: PermissionMode,
}

impl HmuxManager {
    pub fn conversation_writer(
        &self,
        provider_id: &str,
        conversation_id: &str,
    ) -> Result<Option<ConversationWriter>, String> {
        super::validate_identifier("provider id", provider_id)?;
        super::validate_identifier("conversation id", conversation_id)?;
        let catalog = product_catalog().map_err(|error| error.to_string())?;
        conversation_writer_in(catalog.discovery_root(), provider_id, conversation_id)
    }

    pub fn inspect_existing_managed_writer<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        request: ExistingManagedWriterRequest,
    ) -> Result<ExistingManagedWriterInspection, String> {
        super::validate_identifier("session id", &request.session_id)?;
        super::validate_identifier("workspace id", &request.workspace_id)?;
        super::validate_identifier("provider id", &request.provider_id)?;
        super::validate_identifier("conversation id", &request.conversation_id)?;
        let expected_cwd = fs::canonicalize(&request.cwd).map_err(|_| {
            "existing_managed_writer_cwd_unavailable: provider cwd is missing".to_string()
        })?;
        let catalog = product_catalog().map_err(|error| error.to_string())?;
        let selector = SessionSelector::new(
            request.session_id.clone(),
            Some(request.workspace_id.clone()),
        );
        let descriptor = catalog.find(&selector).map_err(|error| error.to_string())?;
        if descriptor.session_class != SessionClass::Managed
            || descriptor.session_id != request.session_id
            || descriptor.workspace_id != request.workspace_id
            || descriptor.provider_id != request.provider_id
            || descriptor.lifecycle != SessionLifecycle::Ready
            || probe_local_session(&catalog, &selector) != SessionProbeStatus::Healthy
        {
            return Err(
                "existing_managed_writer_unavailable: exact managed Host is not healthy"
                    .to_string(),
            );
        }
        let receipt = managed_create_ledger::completed_create_receipt(
            catalog.discovery_root(),
            &request.workspace_id,
            &request.session_id,
        )?
        .ok_or_else(|| {
            "existing_managed_writer_unverified: create receipt is unavailable".to_string()
        })?;
        let fence = receipt.generation_fence().ok_or_else(|| {
            "existing_managed_writer_unverified: create generation fence is unavailable"
                .to_string()
        })?;
        if receipt.provider_id() != request.provider_id
            || receipt.permission_mode() != request.permission_mode
            || receipt.discovery_root() != catalog.discovery_root()
            || !fence.matches_generation(
                &descriptor.runner_principal,
                &descriptor.runner_instance,
                &descriptor.channel_epoch,
                &descriptor.host_instance_id,
                &descriptor.terminal_epoch,
            )
        {
            return Err(
                "existing_managed_writer_mismatch: create receipt changed generation".to_string(),
            );
        }
        let recipe = managed_create_ledger::managed_rehost_recipe(
            catalog.discovery_root(),
            &request.workspace_id,
            &request.session_id,
        )?;
        let credential_id = match recipe {
            Some(recipe) => {
                let credential_id = recipe.rehost().launch_reference().map(str::to_string);
                if recipe.provider_id() != request.provider_id
                    || recipe.permission_mode() != request.permission_mode
                    || recipe.provider_cwd() != expected_cwd
                    || credential_id != request.credential_id
                {
                    return Err(
                        "existing_managed_writer_mismatch: launch identity changed".to_string(),
                    );
                }
                credential_id
            }
            None if request.credential_id.is_none() => None,
            None => {
                return Err(
                    "existing_managed_writer_unverified: credential launch identity is unavailable"
                        .to_string(),
                );
            }
        };
        let identity = self.inspect_managed_conversation_identity(
            app,
            request.session_id.clone(),
            request.workspace_id.clone(),
            request.provider_id.clone(),
            request.cwd,
        )?;
        if identity.conversation_id != request.conversation_id {
            return Err(
                "existing_managed_writer_mismatch: conversation identity changed".to_string(),
            );
        }
        let current = catalog.find(&selector).map_err(|error| error.to_string())?;
        if !descriptor.same_generation(&current)
            || probe_local_session(&catalog, &selector) != SessionProbeStatus::Healthy
        {
            return Err(
                "existing_managed_writer_mismatch: managed Host generation changed".to_string(),
            );
        }
        Ok(ExistingManagedWriterInspection {
            session: project_known_healthy_session(current),
            idempotency_key: receipt.idempotency_key().to_string(),
            conversation_id: identity.conversation_id,
            credential_id,
            permission_mode: receipt.permission_mode(),
        })
    }

    pub fn inspect_managed_conversation_identity<R: tauri::Runtime>(
        &self,
        app: &AppHandle<R>,
        session_id: String,
        workspace_id: String,
        provider_id: String,
        cwd: String,
    ) -> Result<ManagedConversationIdentity, String> {
        super::validate_identifier("session id", &session_id)?;
        super::validate_identifier("workspace id", &workspace_id)?;
        super::validate_identifier("provider id", &provider_id)?;
        let catalog = product_catalog().map_err(|error| error.to_string())?;
        let selector = SessionSelector::new(session_id.clone(), Some(workspace_id.clone()));
        let descriptor = catalog.find(&selector).map_err(|error| error.to_string())?;
        if descriptor.session_class != SessionClass::Managed
            || descriptor.session_id != session_id
            || descriptor.workspace_id != workspace_id
            || descriptor.provider_id != provider_id
            || descriptor.lifecycle != SessionLifecycle::Ready
        {
            return Err(
                "conversation_identity_source_mismatch: managed session identity changed"
                    .to_string(),
            );
        }
        if probe_local_session(&catalog, &selector) != SessionProbeStatus::Healthy {
            return Err(
                "conversation_identity_source_unavailable: managed Host is not healthy".to_string(),
            );
        }
        if !matches!(provider_id.as_str(), "codex" | "claude") {
            return Err(
                "conversation_identity_adapter_unsupported: provider has no reviewed live identity adapter"
                    .to_string(),
            );
        }
        let observer = LocalSessionObserver::connect(
            &catalog,
            &selector,
            ObserverAttachOptions::default(),
        )
        .map_err(|error| {
            format!(
                "conversation_identity_source_unavailable: attach managed Host failed: {error}"
            )
        })?;
        let projected_conversation_id = {
            let attachment = observer.attachment();
            if !descriptor.same_generation(&attachment.session) {
                Err(
                    "conversation_identity_source_mismatch: managed Host generation changed"
                        .to_string(),
                )
            } else {
                attachment
                    .initial_snapshot
                    .provider_conversation_identity
                    .as_deref()
                    .map(|identity| {
                        validate_projected_conversation_identity(
                            &descriptor,
                            &provider_id,
                            identity,
                        )
                    })
                    .transpose()
            }
        };
        observer.detach().map_err(|error| {
            format!(
                "conversation_identity_source_unavailable: detach managed Host observer failed: {error}"
            )
        })?;
        let projected_conversation_id = projected_conversation_id?;
        let inspected_from_provider = projected_conversation_id.is_none();
        let conversation_id = match projected_conversation_id {
            Some(conversation_id) => conversation_id,
            None => adoption::inspect_managed_provider(
                descriptor.provider_process.process_id,
                &provider_id,
                Path::new(&cwd),
            )?,
        };
        let current = catalog.find(&selector).map_err(|error| error.to_string())?;
        if !descriptor.same_generation(&current) {
            return Err(
                "conversation_identity_source_mismatch: managed Host generation changed"
                    .to_string(),
            );
        }
        if inspected_from_provider {
            self.report_managed_provider_conversation_identity(
                app,
                &descriptor,
                &conversation_id,
            )?;
        }
        crate::session_credentials::observe_managed_conversation(&descriptor, &conversation_id)?;
        Ok(ManagedConversationIdentity {
            session_id,
            workspace_id,
            provider_id,
            conversation_id,
        })
    }
}

fn validate_projected_conversation_identity(
    descriptor: &SessionDescriptor,
    provider_id: &str,
    identity: &ProviderConversationIdentityDescriptor,
) -> Result<String, String> {
    if identity.session_id != descriptor.session_id
        || identity.workspace_id != descriptor.workspace_id
        || identity.runner_principal != descriptor.runner_principal
        || identity.runner_instance != descriptor.runner_instance
        || identity.channel_epoch != descriptor.channel_epoch
        || identity.host_instance_id != descriptor.host_instance_id
        || identity.terminal_epoch != descriptor.terminal_epoch
        || identity.provider_id != provider_id
        || identity.conversation_id.is_empty()
    {
        return Err(
            "conversation_identity_source_mismatch: Host projection does not match the current generation"
                .to_string(),
        );
    }
    Ok(identity.conversation_id.clone())
}

#[cfg(test)]
mod tests {
    use super::validate_projected_conversation_identity;
    #[cfg(unix)]
    use super::{conversation_writer_in, ConversationWriter};
    #[cfg(unix)]
    use hmux_client::recovery_journal::managed_create_ledger::{
        reserve_with_rehost_recipe_and_conversation, ManagedCreateLedgerState,
    };
    #[cfg(unix)]
    use hmux_client::{
        ManagedCreateGenerationFence, ManagedCreateOutcome, ManagedCreateReceipt, PermissionMode,
        ProviderConversationIdentitySeed,
    };
    use hmux_client::{
        EndpointDescriptor, EndpointKind, ProcessDescriptor, ProtocolVersion,
        ProviderConversationIdentityDescriptor, ProviderConversationIdentitySource, SessionClass,
        SessionDescriptor, SessionLifecycle, VersionRange,
    };

    #[cfg(unix)]
    #[test]
    fn names_the_running_session_that_holds_a_conversation() {
        use std::os::unix::fs::PermissionsExt as _;


        let root = tempfile::tempdir().unwrap();
        // No ledger was ever written here, and asking writes none.
        assert_eq!(
            conversation_writer_in(root.path(), "claude", "conversation-1"),
            Ok(None)
        );
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);

        let conversation =
            ProviderConversationIdentitySeed::new("claude", "conversation-1").unwrap();
        let ManagedCreateLedgerState::Prepared(mut reservation) =
            reserve_with_rehost_recipe_and_conversation(
                root.path(),
                "workspace-1",
                "session-resumed",
                "create-resumed",
                &"ab".repeat(32),
                None,
                Some(&conversation),
            )
            .unwrap()
        else {
            panic!("the conversation must be free to reserve")
        };
        // A resume that has not started yet holds its pre-start claim (not running).
        assert_eq!(
            conversation_writer_in(root.path(), "claude", "conversation-1"),
            Ok(Some(ConversationWriter {
                session_id: "session-resumed".into(),
                workspace_id: "workspace-1".into(),
                running: false,
            }))
        );

        // Hmux keeps its discovery folder private, and checks that it is.
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        reservation.checkpoint_pre_spawn_absence().unwrap();
        reservation
            .mark_spawn_reserved(ProcessDescriptor {
                process_id: 101,
                start_marker: "host-start".into(),
            })
            .unwrap();
        reservation.release_with_barrier_proof().unwrap();
        let receipt = ManagedCreateReceipt::new(
            "create-resumed",
            "session-resumed",
            "workspace-1",
            "claude",
            PermissionMode::Default,
            root.path(),
            ManagedCreateOutcome::Created,
        )
        .unwrap()
        .with_generation_fence(
            ManagedCreateGenerationFence::new("principal-1", "runner-1", 7, "host-1", "terminal-1")
                .unwrap(),
        )
        .unwrap();
        reservation
            .complete(serde_json::to_string(&receipt).unwrap())
            .unwrap();
        assert_eq!(
            conversation_writer_in(root.path(), "claude", "conversation-1"),
            Ok(Some(ConversationWriter {
                session_id: "session-resumed".into(),
                workspace_id: "workspace-1".into(),
                running: true,
            }))
        );
        // The claim is the provider's and the conversation's, not near it.
        for (provider, id) in [("claude", "conversation-2"), ("codex", "conversation-1")] {
            assert_eq!(conversation_writer_in(root.path(), provider, id), Ok(None));
        }
    }

    fn descriptor() -> SessionDescriptor {
        SessionDescriptor {
            schema_version: 1,
            session_id: "session-1".into(),
            session_name: None,
            workspace_id: "workspace-1".into(),
            session_class: SessionClass::Managed,
            lifecycle: SessionLifecycle::Ready,
            provider_id: "codex".into(),
            runtime_host: None,
            worktree_alias: None,
            branch: None,
            launch_program: Some("codex".into()),
            runner_principal: "principal-1".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: "7".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
            output_seq: "11".into(),
            host_build_version: "build-1".into(),
            supported_protocol: VersionRange {
                minimum: ProtocolVersion { major: 1, minor: 0 },
                maximum: ProtocolVersion { major: 1, minor: 0 },
            },
            capabilities: Vec::new(),
            retirement_policy: None,
            host_process: ProcessDescriptor {
                process_id: 10,
                start_marker: "host-start".into(),
            },
            provider_process: ProcessDescriptor {
                process_id: 11,
                start_marker: "provider-start".into(),
            },
            endpoint: EndpointDescriptor {
                kind: EndpointKind::UnixSocket,
                address: "/tmp/hmux-conversation-test.sock".into(),
            },
            created_unix_ms: "1".into(),
            lifecycle_changed_unix_ms: "2".into(),
            exit: None,
            failure: None,
        }
    }

    fn projection() -> ProviderConversationIdentityDescriptor {
        ProviderConversationIdentityDescriptor {
            session_id: "session-1".into(),
            workspace_id: "workspace-1".into(),
            runner_principal: "principal-1".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: "7".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
            revision: "3".into(),
            observed_through_output_seq: "11".into(),
            provider_id: "codex".into(),
            conversation_id: "019fa780-c26f-7a72-9544-cf09f3e89e35".into(),
            source: ProviderConversationIdentitySource::ProviderEvent,
        }
    }

    #[test]
    fn accepts_the_exact_host_projected_conversation_identity() {
        assert_eq!(
            validate_projected_conversation_identity(&descriptor(), "codex", &projection())
                .unwrap(),
            "019fa780-c26f-7a72-9544-cf09f3e89e35"
        );
    }

    #[test]
    fn rejects_a_projection_from_another_host_generation() {
        let mut mismatched = projection();
        mismatched.host_instance_id = "host-successor".into();
        assert!(
            validate_projected_conversation_identity(&descriptor(), "codex", &mismatched)
                .is_err()
        );
    }
}
