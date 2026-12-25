use super::*;
use hmux_client::recovery_journal::{
    PreparedRecoveryIdentity, RecoveryCompletion, RecoveryOperationCheckpoint,
    RecoveryReservationState, request_fingerprint, reserve_prepared,
};
use hmux_client::{
    MANAGED_REHOST_RECOVERY_ACTION, MANAGED_REHOST_RECOVERY_ID_PREFIX, ManagedRehostReceipt,
    ManagedRehostRequest,
};
use sha2::{Digest, Sha256};

pub(super) struct RecordedCompletion {
    path: PathBuf,
    original: Vec<u8>,
}

fn checkpoint(
    request: &ManagedRehostRequest,
    receipt: &ManagedRehostReceipt,
) -> RecoveryOperationCheckpoint {
    RecoveryOperationCheckpoint {
        canonical_payload: json!({
            "request": request,
            "conversationId": receipt.conversation_id(),
            "launchReference": receipt.launch_reference(),
        })
        .to_string(),
        source_stop_receipt: Some(serde_json::to_string(receipt.source_stop_receipt()).unwrap()),
        replacement_receipt: Some(serde_json::to_string(receipt.replacement_receipt()).unwrap()),
    }
}

pub(super) fn record_completion(
    discovery: &std::path::Path,
    request: &ManagedRehostRequest,
    receipt: &ManagedRehostReceipt,
) -> RecordedCompletion {
    let checkpoint = checkpoint(request, receipt);
    let recovery_id = format!(
        "{MANAGED_REHOST_RECOVERY_ID_PREFIX}{}",
        request.operation_id()
    );
    let path = discovery.join(".recovery").join(format!(
        "operation_{}.json",
        &format!("{:x}", Sha256::digest(recovery_id.as_bytes()))[..32]
    ));
    let RecoveryReservationState::Pending(mut reservation) = reserve_prepared(
        discovery,
        PreparedRecoveryIdentity {
            recovery_id,
            source_session_id: request.source().session_id().into(),
            source_workspace_id: request.source().workspace_id().into(),
            action: MANAGED_REHOST_RECOVERY_ACTION,
            legacy_request_fingerprint: None,
        },
        Some(checkpoint.canonical_payload.clone()),
    )
    .unwrap() else {
        panic!("fixture completion must be new")
    };
    reservation
        .checkpoint_source_stop_receipt(checkpoint.source_stop_receipt.clone().unwrap())
        .unwrap();
    reservation
        .checkpoint_replacement_receipt(checkpoint.replacement_receipt.clone().unwrap())
        .unwrap();
    reservation
        .complete(RecoveryCompletion {
            target_session_id: receipt.replacement_receipt().session_id().into(),
            target_workspace_id: receipt.replacement_receipt().workspace_id().into(),
            target_build_id: "fixture-build".into(),
            action: MANAGED_REHOST_RECOVERY_ACTION.into(),
            outcome: "rehosted".into(),
            resume_checkpoint: None,
            operation_checkpoint: Some(checkpoint),
        })
        .unwrap();
    RecordedCompletion {
        original: fs::read(&path).unwrap(),
        path,
    }
}

impl RecordedCompletion {
    // Fault injection changes only this fixture's exact receipt record. Native
    // production readers continue to own parsing and correlation checks.
    pub(super) fn replace(&self, request: &ManagedRehostRequest, receipt: &ManagedRehostReceipt) {
        let checkpoint = checkpoint(request, receipt);
        let mut record: Value = serde_json::from_slice(&self.original).unwrap();
        record["requestFingerprint"] = json!(request_fingerprint(&[&checkpoint.canonical_payload]));
        record["operation_checkpoint"] = serde_json::to_value(checkpoint).unwrap();
        fs::write(&self.path, serde_json::to_vec(&record).unwrap()).unwrap();
    }

    pub(super) fn restore(&self) {
        fs::write(&self.path, &self.original).unwrap();
    }
}

pub(super) struct ManagedReplacementEdge<'a> {
    pub(super) source_create_key: &'a str,
    pub(super) source: &'a WorkflowSessionGenerationV1,
    pub(super) target_create_key: &'a str,
    pub(super) target: &'a WorkflowSessionGenerationV1,
    pub(super) conversation_id: &'a str,
    pub(super) provider_cwd: &'a std::path::Path,
    pub(super) permission_mode: hmux_client::PermissionMode,
    pub(super) provider_state_environment: hmux_client::ProviderStateEnvironment,
}

/// A completed replacement of a source Hmux found already ended.
pub(super) fn record_managed_replacement_completion(
    discovery: &std::path::Path,
    edge: ManagedReplacementEdge<'_>,
) -> String {
    record_managed_replacement(
        discovery,
        edge,
        hmux_client::ManagedStopOutcome::AlreadyExited,
    )
}

/// A completed replacement whose stop of the source ended as `source_stop`.
pub(super) fn record_managed_replacement(
    discovery: &std::path::Path,
    edge: ManagedReplacementEdge<'_>,
    source_stop: hmux_client::ManagedStopOutcome,
) -> String {
    use hmux_client::recovery_journal::managed_replacement;
    use hmux_client::{
        ManagedCreateGenerationFence, ManagedCreateOutcome, ManagedCreateReceipt,
        ManagedCreateRequest, ManagedStopReceipt, ManagedStopRequest,
        ProviderConversationIdentitySeed,
    };

    let mut create_request = ManagedCreateRequest::new(
        edge.source_create_key,
        &edge.source.session_id,
        &edge.source.workspace_id,
        edge.source.provider_id.as_str(),
        edge.permission_mode,
        edge.provider_cwd,
        vec![
            edge.source.provider_id.as_str().into(),
            "--resume".into(),
            edge.conversation_id.into(),
        ],
        24,
        80,
    )
    .unwrap()
    .with_conversation_identity(
        ProviderConversationIdentitySeed::new(
            edge.source.provider_id.as_str(),
            edge.conversation_id,
        )
        .unwrap(),
    )
    .unwrap();
    if !edge.provider_state_environment.is_empty() {
        create_request = create_request
            .with_provider_state_environment(edge.provider_state_environment)
            .unwrap();
    }
    let stop_request = ManagedStopRequest::new(
        format!("managed_create_replacement_stop_{}", edge.source.session_id),
        &edge.source.session_id,
        &edge.source.workspace_id,
    )
    .unwrap()
    .with_expected_fence(
        &edge.source.runner_principal,
        &edge.source.runner_instance,
        edge.source.channel_epoch.parse().unwrap(),
        &edge.source.host_instance_id,
        &edge.source.terminal_epoch,
    )
    .unwrap();
    let prepared = managed_replacement::PreparedReplacement {
        request: create_request.clone(),
        stop: stop_request.clone(),
    };
    let identity = managed_replacement::identity(&create_request);
    let recovery_id = identity.recovery_id.clone();
    let payload = serde_json::to_string(&prepared).unwrap();
    let source_stop =
        ManagedStopReceipt::from_request(&stop_request, source_stop, "abandoned_ready_generation")
            .unwrap();
    let replacement = ManagedCreateReceipt::new(
        edge.target_create_key,
        &edge.target.session_id,
        &edge.target.workspace_id,
        edge.target.provider_id.as_str(),
        edge.permission_mode,
        discovery,
        ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        ManagedCreateGenerationFence::new(
            &edge.target.runner_principal,
            &edge.target.runner_instance,
            edge.target.channel_epoch.parse().unwrap(),
            &edge.target.host_instance_id,
            &edge.target.terminal_epoch,
        )
        .unwrap(),
    )
    .unwrap();
    let checkpoint = RecoveryOperationCheckpoint {
        canonical_payload: payload.clone(),
        source_stop_receipt: Some(serde_json::to_string(&source_stop).unwrap()),
        replacement_receipt: Some(serde_json::to_string(&replacement).unwrap()),
    };
    let RecoveryReservationState::Pending(mut reservation) =
        reserve_prepared(discovery, identity, Some(payload)).unwrap()
    else {
        panic!("replacement completion fixture must be new")
    };
    reservation
        .checkpoint_source_stop_receipt(checkpoint.source_stop_receipt.clone().unwrap())
        .unwrap();
    reservation
        .checkpoint_replacement_receipt(checkpoint.replacement_receipt.clone().unwrap())
        .unwrap();
    reservation
        .complete(RecoveryCompletion {
            target_session_id: edge.target.session_id.clone(),
            target_workspace_id: edge.target.workspace_id.clone(),
            target_build_id: "0.2.136".into(),
            action: managed_replacement::ACTION.into(),
            outcome: "replaced".into(),
            resume_checkpoint: None,
            operation_checkpoint: Some(checkpoint),
        })
        .unwrap();
    recovery_id
}
