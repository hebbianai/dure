//! The stranded-rehost sweep reads this store before it resumes anything
//! (#2958): a rehost that waits for an older Agent record of a conversation
//! another record holds now must never start it, even once nothing writes it.
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};

use hmux_client::recovery_journal::{
    PendingManagedRehostOperation, PreparedRecoveryIdentity, RecoveryReservationState,
    pending_managed_rehost_operations, reserve_prepared,
};
use hmux_client::{MANAGED_REHOST_RECOVERY_ACTION, MANAGED_REHOST_RECOVERY_ID_PREFIX};

use super::native_session_lookup_tests::seed_agent;
use super::*;
use crate::managed_rehost_recovery::{PendingRehostResumer, ResumeFailure, SweepReport, sweep};

const CONVERSATION: &str = "00000000-0000-4000-8000-000000002958";
const OLDER: (&str, &str) = ("session-older", "workspace-older");
const CURRENT: (&str, &str) = ("session-current", "workspace-current");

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

fn discovery_root() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    root
}

#[tokio::test]
async fn a_reservation_for_an_older_record_never_runs_once_the_writer_is_gone() {
    let (_root, state, launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    bind(&state, "agent-older", OLDER, 10).await;
    bind(&state, "agent-current", CURRENT, 20).await;
    let journal = discovery_root();
    strand(journal.path(), OLDER);
    strand(journal.path(), CURRENT);
    let resumer = Arc::new(WriterGone::default());
    let publisher: &ServiceState = &state;

    let report = sweep(
        journal.path().to_path_buf(),
        Arc::clone(&resumer) as Arc<dyn PendingRehostResumer>,
        state.store.as_ref(),
        publisher,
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
            // Published to the Agent bound to its source, the current one;
            // the scripted resumer wrote no receipt to publish.
            unpublished: 1,
            ended: 1,
            ..SweepReport::default()
        }
    );
    let left: Vec<_> = pending_managed_rehost_operations(journal.path())
        .unwrap()
        .into_iter()
        .map(|operation| operation.source_session_id)
        .collect();
    // The scripted resumer wrote no receipt, so the current one stays pending.
    assert_eq!(left, [CURRENT.0]);
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn a_conversation_went_on_only_in_a_newer_binding_of_another_session() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    bind(&state, "agent-older", OLDER, 10).await;
    bind(&state, "agent-current", CURRENT, 20).await;
    let went_on = async |provider: &str, conversation: &str, (session, workspace): (&str, &str)| {
        state
            .store
            .conversation_went_on_elsewhere(
                &ProviderIdV1::new(provider).unwrap(),
                conversation,
                &AgentSpawnParentV1 {
                    session_id: session.into(),
                    workspace_id: workspace.into(),
                },
            )
            .await
            .unwrap()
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
}
