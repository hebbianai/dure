use crate::recovery_journal::{
    managed_create_ledger::{self, ManagedCreateAdmissionError},
    request_fingerprint,
};
use hmux_runtime_contract::{
    ManagedCreateReceipt, ManagedCreateReconcileRequest, ManagedCreateRequest,
};

/// One deterministic independent root for target-first replacement and its
/// resource preparation. Execution and retries must use this same identity.
pub fn managed_replacement_root_request(
    source_request: &ManagedCreateRequest,
) -> Result<ManagedCreateRequest, ManagedCreateAdmissionError> {
    let conversation = source_request.conversation_identity();
    let identity_seed = [
        source_request.workspace_id(),
        source_request.session_id(),
        source_request.idempotency_key(),
        source_request.provider_id(),
        conversation.map_or("", |identity| identity.provider_id()),
        conversation.map_or("", |identity| identity.conversation_id()),
    ];
    let session_digest = request_fingerprint(&[
        "managed-replace-current-root-session-v1",
        identity_seed[0],
        identity_seed[1],
        identity_seed[2],
        identity_seed[3],
        identity_seed[4],
        identity_seed[5],
    ]);
    let idempotency_digest = request_fingerprint(&[
        "managed-replace-current-root-create-v1",
        identity_seed[0],
        identity_seed[1],
        identity_seed[2],
        identity_seed[3],
        identity_seed[4],
        identity_seed[5],
    ]);
    source_request
        .clone()
        .retarget_identity(
            format!("create_{}", &idempotency_digest[..32]),
            format!("session_{}", &session_digest[..32]),
        )
        .map_err(|error| error.to_string().into())
}

/// A replacement that names a conversation answers only with a generation of
/// its own root: the root, or a successor the ledger admitted from it. A
/// generation that resumes another conversation is never taken for it. A
/// request that names none resumes the launch its replacement saved.
pub(super) fn validate_replacement_receipt(
    request: &ManagedCreateRequest,
    receipt: &ManagedCreateReceipt,
) -> Result<(), String> {
    if request.conversation_identity().is_none() {
        return Ok(());
    }
    let root = managed_replacement_root_request(request).map_err(|error| error.to_string())?;
    let root = ManagedCreateReconcileRequest::new(
        root.idempotency_key(),
        root.session_id(),
        root.workspace_id(),
    )
    .map_err(|error| error.to_string())?;
    let answered = ManagedCreateReconcileRequest::new(
        receipt.idempotency_key(),
        receipt.session_id(),
        receipt.workspace_id(),
    )
    .map_err(|error| error.to_string())?;
    let origin = managed_create_ledger::resolve_create_origin(receipt.discovery_root(), &answered)
        .map_err(|error| error.to_string())?;
    if origin != root {
        return Err(
            "managed replacement answered with a generation of another conversation".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_root_identity_matches_the_existing_native_receipt() {
        let source = ManagedCreateRequest::new(
            "create-resume-permit",
            "session-resume-permit",
            "managed-checkout-workspace",
            "test-provider",
            hmux_runtime_contract::PermissionMode::Default,
            "/tmp",
            vec!["sleep".into(), "60".into()],
            24,
            80,
        )
        .unwrap();
        let target = managed_replacement_root_request(&source).unwrap();
        assert_eq!(
            target.session_id(),
            "session_ee8569a4b73f505b29efa265f5e558cc"
        );
        assert_eq!(
            target.idempotency_key(),
            "create_7311c6cd5337b57ed913e5312b03c6af"
        );
    }

    #[test]
    fn a_replacement_receipt_belongs_to_the_conversation_its_request_names() {
        let discovery = tempfile::tempdir().unwrap();
        let conversation = |id: &str| {
            hmux_runtime_contract::ProviderConversationIdentitySeed::new("test-provider", id)
                .unwrap()
        };
        let hintless = ManagedCreateRequest::new(
            "create-source",
            "session-source",
            "workspace-source",
            "test-provider",
            hmux_runtime_contract::PermissionMode::Default,
            "/tmp",
            vec!["sleep".into(), "60".into()],
            24,
            80,
        )
        .unwrap();
        let request = hintless
            .clone()
            .with_conversation_identity(conversation("requested"))
            .unwrap();
        let other = hintless
            .clone()
            .with_conversation_identity(conversation("other"))
            .unwrap();
        let receipt = |source: &ManagedCreateRequest| {
            let target = managed_replacement_root_request(source).unwrap();
            ManagedCreateReceipt::new(
                target.idempotency_key(),
                target.session_id(),
                target.workspace_id(),
                target.provider_id(),
                target.permission_mode(),
                discovery.path(),
                hmux_runtime_contract::ManagedCreateOutcome::Created,
            )
            .unwrap()
        };
        validate_replacement_receipt(&request, &receipt(&request)).unwrap();
        validate_replacement_receipt(&request, &receipt(&other))
            .expect_err("a target of another conversation must not answer this request");
        validate_replacement_receipt(&hintless, &receipt(&other))
            .expect("a request without a conversation resumes the saved launch");
    }
}
