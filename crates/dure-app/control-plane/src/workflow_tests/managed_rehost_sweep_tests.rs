//! The stranded-rehost sweep reads this store before it resumes anything
//! (#2958): a rehost that waits for an older Agent record of a conversation
//! another record holds now must never start it, even once nothing writes it.
use std::sync::atomic::{AtomicUsize, Ordering};

use hmux_client::recovery_journal::{
    PendingManagedRehostOperation, PreparedRecoveryIdentity, RecoveryCompletion,
    RecoveryOperationCheckpoint, RecoveryReservationState, pending_managed_rehost_operations,
    reserve_prepared,
};
use hmux_client::{
    MANAGED_REHOST_RECOVERY_ACTION, MANAGED_REHOST_RECOVERY_ID_PREFIX,
    ManagedCreateGenerationFence, ManagedCreateOutcome, ManagedCreateReceipt, ManagedRehostReceipt,
    ManagedRehostRequest, ManagedStopOutcome, ManagedStopReceipt, PermissionMode,
};

use sha2::{Digest, Sha256};

use super::native_session_lookup_tests::seed_agent;
use super::*;
use crate::managed_rehost_recovery::{
    CompletedRehosts, PendingRehostResumer, ResumeFailure, SweepReport, sweep,
};

const CONVERSATION: &str = "00000000-0000-4000-8000-000000002958";
const OLDER: (&str, &str) = ("session-older", "workspace-older");
const CURRENT: (&str, &str) = ("session-current", "workspace-current");
/// The session a rehost of `OLDER` created.
const MIDDLE: (&str, &str) = ("session-middle", "workspace-older");

/// A resumer for a machine where nothing writes the conversation any more:
/// every resumption would succeed.
#[derive(Default)]
struct WriterGone {
    resumed: std::sync::Mutex<Vec<String>>,
}

impl PendingRehostResumer for WriterGone {
    fn resume(&self, operation: &PendingManagedRehostOperation) -> Result<(), ResumeFailure> {
        self.resumed
            .lock()
            .unwrap()
            .push(operation.source_session_id.clone());
        Ok(())
    }
}

static OPERATIONS: AtomicUsize = AtomicUsize::new(0);

/// Binds a Claude Agent to `session` on the test conversation at `bound_at_ms`.
async fn bind(state: &ServiceState, agent: &str, (session, workspace): (&str, &str), at: i64) {
    let agent_id = seed_agent(state, agent).await;
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id,
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: session.into(),
                provider_conversation_id: Some(CONVERSATION.into()),
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: at,
            },
            runtime_workspace_id: workspace.into(),
            runner_principal: "runner".into(),
            runner_instance: "instance".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host".into(),
            terminal_epoch: format!("terminal-{agent}"),
            updated_at_ms: at,
        })
        .await
        .unwrap();
}

/// A rehost of `source` whose executor died after the source stopped: the
/// shape the app reserved for the older records on 2026-12-17.
fn strand(root: &Path, (session, workspace): (&str, &str)) {
    let number = OPERATIONS.fetch_add(1, Ordering::SeqCst);
    let operation = format!("recovery4_{number:016x}_{}", "0".repeat(64));
    let replacement = format!("managed_rehost_{number:032x}");
    let RecoveryReservationState::Pending(mut reservation) = reserve_prepared(
        root,
        PreparedRecoveryIdentity {
            recovery_id: format!("{MANAGED_REHOST_RECOVERY_ID_PREFIX}{operation}"),
            source_session_id: session.into(),
            source_workspace_id: workspace.into(),
            action: MANAGED_REHOST_RECOVERY_ACTION,
            legacy_request_fingerprint: None,
        },
        Some(
            json!({
                "request": { "operationId": operation, "confirmed": true },
                "replacement": {
                    "idempotencyKey": replacement,
                    "sessionId": replacement,
                    "workspaceId": workspace,
                    "conversationIdentity": { "providerId": "claude", "conversationId": CONVERSATION },
                },
                "conversationId": CONVERSATION,
            })
            .to_string(),
        ),
    )
    .unwrap() else {
        panic!("a fresh rehost fixture must be pending")
    };
    reservation
        .checkpoint_source_stop_receipt(json!({ "kind": "managed_stop_fixture" }).to_string())
        .unwrap();
}

/// A rehost of `source` into `target` in the same workspace that ran to its
/// receipts, while nobody published it. Returns its journal record's path.
fn complete(root: &Path, (session, workspace): (&str, &str), target: &str) -> PathBuf {
    let number = OPERATIONS.fetch_add(1, Ordering::SeqCst);
    let operation = format!("recovery4_{number:016x}_{}", "0".repeat(64));
    let request = ManagedRehostRequest::new(
        &operation,
        session,
        workspace,
        "runner",
        "instance",
        1,
        "host",
        "terminal-source",
        true,
    )
    .unwrap();
    let stop = ManagedStopReceipt::from_request(
        request.source(),
        ManagedStopOutcome::Stopped,
        "fixture source stopped",
    )
    .unwrap();
    let replacement = ManagedCreateReceipt::new(
        format!("create-{number}"),
        target,
        workspace,
        "claude",
        PermissionMode::Default,
        root,
        ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        ManagedCreateGenerationFence::new("runner", "instance", 2, "host", "terminal-target")
            .unwrap(),
    )
    .unwrap();
    let receipt =
        ManagedRehostReceipt::new(&request, stop, replacement, CONVERSATION, None, false).unwrap();
    let checkpoint = RecoveryOperationCheckpoint {
        canonical_payload: json!({
            "request": request,
            "conversationId": receipt.conversation_id(),
            "launchReference": receipt.launch_reference(),
        })
        .to_string(),
        source_stop_receipt: Some(serde_json::to_string(receipt.source_stop_receipt()).unwrap()),
        replacement_receipt: Some(serde_json::to_string(receipt.replacement_receipt()).unwrap()),
    };
    let RecoveryReservationState::Pending(mut reservation) = reserve_prepared(
        root,
        PreparedRecoveryIdentity {
            recovery_id: format!("{MANAGED_REHOST_RECOVERY_ID_PREFIX}{operation}"),
            source_session_id: session.into(),
            source_workspace_id: workspace.into(),
            action: MANAGED_REHOST_RECOVERY_ACTION,
            legacy_request_fingerprint: None,
        },
        Some(checkpoint.canonical_payload.clone()),
    )
    .unwrap() else {
        panic!("a fresh rehost fixture must be pending")
    };
    reservation
        .checkpoint_source_stop_receipt(checkpoint.source_stop_receipt.clone().unwrap())
        .unwrap();
    reservation
        .checkpoint_replacement_receipt(checkpoint.replacement_receipt.clone().unwrap())
        .unwrap();
    reservation
        .complete(RecoveryCompletion {
            target_session_id: target.into(),
            target_workspace_id: workspace.into(),
            target_build_id: "fixture-build".into(),
            action: MANAGED_REHOST_RECOVERY_ACTION.into(),
            outcome: "rehosted".into(),
            resume_checkpoint: None,
            operation_checkpoint: Some(checkpoint),
        })
        .unwrap();
    let recovery_id = format!("{MANAGED_REHOST_RECOVERY_ID_PREFIX}{operation}");
    root.join(".recovery").join(format!(
        "operation_{}.json",
        &format!("{:x}", Sha256::digest(recovery_id.as_bytes()))[..32]
    ))
}

#[tokio::test]
async fn a_reservation_for_an_older_record_never_runs_once_the_writer_is_gone() {
    let (_root, state, launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    bind(&state, "agent-older", OLDER, 10).await;
    bind(&state, "agent-current", CURRENT, 20).await;
    // The backend's own journal, which its publisher reads receipts from.
    let journal = state.hmux_identity.discovery_root.clone();
    strand(&journal, OLDER);
    strand(&journal, CURRENT);
    let resumer = Arc::new(WriterGone::default());
    let publisher: &ServiceState = &state;

    let report = sweep(
        journal.clone(),
        Arc::clone(&resumer) as Arc<dyn PendingRehostResumer>,
        state.store.as_ref(),
        publisher,
        &mut CompletedRehosts::default(),
        Duration::ZERO,
    )
    .await
    .unwrap();

    // The current Agent's own recovery still runs; the older record's never.
    assert_eq!(*resumer.resumed.lock().unwrap(), [CURRENT.0]);
    assert_eq!(
        report,
        SweepReport {
            resumed: 1,
            // Published to the Agent bound to its source, the current one,
            // whose receipt read refuses: the scripted resumer completed
            // nothing in the journal.
            unpublished: 1,
            ended: 1,
            ..SweepReport::default()
        }
    );
    let left: Vec<_> = pending_managed_rehost_operations(&journal)
        .unwrap()
        .into_iter()
        .map(|operation| operation.source_session_id)
        .collect();
    // The scripted resumer wrote no receipt, so the current one stays pending.
    assert_eq!(left, [CURRENT.0]);
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn a_source_counts_only_itself_when_hmux_cannot_say_where_sessions_came_from() {
    let (_root, state, launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    bind(&state, "agent-older", OLDER, 10).await;
    bind(&state, "agent-current", CURRENT, 20).await;
    let journal = state.hmux_identity.discovery_root.clone();
    strand(&journal, OLDER);
    strand(&journal, CURRENT);
    // A successor index Hmux can't read.
    std::fs::write(
        journal.join(".managed-rehost-successors-v1"),
        "not a directory",
    )
    .unwrap();
    let resumer = Arc::new(WriterGone::default());
    let publisher: &ServiceState = &state;

    let report = sweep(
        journal.clone(),
        Arc::clone(&resumer) as Arc<dyn PendingRehostResumer>,
        state.store.as_ref(),
        publisher,
        &mut CompletedRehosts::default(),
        Duration::ZERO,
    )
    .await
    .unwrap();

    // The store still answers for the source alone: the older record's
    // rehost never runs.
    assert_eq!(*resumer.resumed.lock().unwrap(), [CURRENT.0]);
    assert_eq!((report.resumed, report.ended), (1, 1));
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn a_rehost_of_a_session_an_unpublished_rehost_created_runs_for_the_agent_bound_before_it() {
    // Also once journal GC retired that completed rehost: the successor index
    // keeps its edge.
    for retired in [false, true] {
        let (_root, state, launcher, _prompt_deliverer) = fixture(Vec::new()).await;
        bind(&state, "agent-older", OLDER, 10).await;
        let journal = state.hmux_identity.discovery_root.clone();
        // The app ended after the older session's rehost completed and before
        // it published it; the rehost of the session that one created then
        // lost its client too.
        let record = complete(&journal, OLDER, MIDDLE.0);
        if retired {
            std::fs::remove_file(record).unwrap();
        }
        strand(&journal, MIDDLE);
        let resumer = Arc::new(WriterGone::default());
        let publisher: &ServiceState = &state;

        let report = sweep(
            journal.clone(),
            Arc::clone(&resumer) as Arc<dyn PendingRehostResumer>,
            state.store.as_ref(),
            publisher,
            &mut CompletedRehosts::default(),
            Duration::ZERO,
        )
        .await
        .unwrap();

        // Its conversation went on nowhere else: the Agent still bound to the
        // older session holds it through the session its rehost created.
        assert_eq!(
            *resumer.resumed.lock().unwrap(),
            [MIDDLE.0],
            "retired={retired}"
        );
        assert_eq!((report.resumed, report.ended), (1, 0), "retired={retired}");
        assert!(launcher.requests().is_empty());
    }
}

#[tokio::test]
async fn a_conversation_went_on_only_in_a_newer_binding_of_another_session() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    bind(&state, "agent-older", OLDER, 10).await;
    bind(&state, "agent-current", CURRENT, 20).await;
    let went_on_from = async |provider: &str, conversation: &str, lineage: &[(&str, &str)]| {
        let lineage: Vec<_> = lineage
            .iter()
            .map(|(session, workspace)| AgentSpawnParentV1 {
                session_id: (*session).into(),
                workspace_id: (*workspace).into(),
            })
            .collect();
        state
            .store
            .conversation_went_on_elsewhere(
                &ProviderIdV1::new(provider).unwrap(),
                conversation,
                &lineage,
            )
            .await
            .unwrap()
    };
    let went_on = async |provider: &str, conversation: &str, session: (&str, &str)| {
        went_on_from(provider, conversation, &[session]).await
    };

    assert!(went_on("claude", CONVERSATION, OLDER).await);
    assert!(!went_on("claude", CONVERSATION, CURRENT).await);
    // A session no Agent is bound to any more left the conversation behind.
    assert!(went_on("claude", CONVERSATION, ("session-left", "workspace-older")).await);
    // The same Session in another workspace is another Session.
    assert!(went_on("claude", CONVERSATION, (CURRENT.0, OLDER.1)).await);
    // A conversation is exactly one provider's and exactly that ID.
    assert!(!went_on("codex", CONVERSATION, OLDER).await);
    assert!(!went_on("claude", "00000000-0000-4000-8000-000000000000", OLDER).await);
    // A session a rehost of the current one created holds what the current
    // one holds, and the older binding is older than both.
    assert!(!went_on_from("claude", CONVERSATION, &[MIDDLE, CURRENT]).await);
    assert!(went_on_from("claude", CONVERSATION, &[MIDDLE, OLDER]).await);
}

#[tokio::test]
async fn runtime_inspection_reports_pending_hmux_rehost_as_applying() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    bind(&state, "agent-rehosting", OLDER, 10).await;
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: dure_app::AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-rehosting").unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let journal = state.hmux_identity.discovery_root.clone();

    let inspect_request = |operation: &str| {
        let mut wire = orchestration_backend_request(&state, operation, "", Value::Null);
        wire.operation = operation.into();
        wire.expected.required_capabilities = vec![operation.into()];
        wire.body = json!({ "schemaVersion": 1, "agentId": "agent-rehosting" });
        wire
    };

    // Before any pending Hmux rehost, inspection reports a plain stable runtime.
    let stable = dispatch(&state, &inspect_request("agent_runtime.inspect"))
        .await
        .unwrap();
    assert_eq!(stable["state"], "stable");
    assert!(stable.get("pendingNativeRehost").is_none());

    // Once Hmux holds a pending managed rehost for this native source, both
    // inspect and projection.inspect report it as applying (#349).
    strand(&journal, OLDER);
    let expected_operation = pending_managed_rehost_operations(&journal)
        .unwrap()
        .into_iter()
        .find(|op| op.source_session_id == OLDER.0)
        .unwrap()
        .operation_id;
    for operation in ["agent_runtime.inspect", "agent_runtime.projection.inspect"] {
        let observed = dispatch(&state, &inspect_request(operation)).await.unwrap();
        assert_eq!(observed["state"], "stable", "{operation}");
        assert_eq!(
            observed["pendingNativeRehost"],
            json!({
                "operationId": expected_operation,
                "state": "applying",
            }),
            "{operation}"
        );
    }
}
