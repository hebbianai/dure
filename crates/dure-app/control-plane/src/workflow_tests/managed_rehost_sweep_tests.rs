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
fn strand(root: &Path, source: (&str, &str)) {
    reserve(root, source)
        .checkpoint_source_stop_receipt(json!({ "kind": "managed_stop_fixture" }).to_string())
        .unwrap();
}

pub(super) fn reserve(
    root: &Path,
    (session, workspace): (&str, &str),
) -> hmux_client::recovery_journal::RecoveryReservation {
    let number = OPERATIONS.fetch_add(1, Ordering::SeqCst);
    let operation = format!("recovery4_{number:016x}_{}", "0".repeat(64));
    let replacement = format!("managed_rehost_{number:032x}");
    let RecoveryReservationState::Pending(reservation) = reserve_prepared(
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
}

/// A rehost of `source` into `target` in the same workspace that ran to its
/// receipts, while nobody published it. Returns its journal record's path.
fn complete(root: &Path, source: (&str, &str), target: &str) -> PathBuf {
    start(root, source, target)()
}

pub(super) fn start<'a>(
    root: &'a Path,
    (session, workspace): (&'a str, &'a str),
    target: &'a str,
) -> impl FnOnce() -> PathBuf + 'a {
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
    move || {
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

async fn select_native(state: &ServiceState, agent: &str) -> AgentRuntimeSelectionV1 {
    let agent_id = AgentIdV1::new(agent).unwrap();
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::Default,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source)
        .await
        .unwrap();
    source
}

/// `dure stop <agent> --keep`, as the store records it once its session ended,
/// here without the stop settling the Agent's restarts first: an older backend
/// recorded it so, and so does a stop whose session ran until then.
async fn stop_and_keep(state: &ServiceState, agent: &str) -> AgentIdV1 {
    let source = select_native(state, agent).await;
    let agent_id = source.agent_id.clone();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let intent = AgentRuntimeCloseIntentV1 {
        schema_version: 1,
        operation_id: OperationIdV1::new(format!("stop-{agent}")).unwrap(),
        idempotency_key: format!("stop-{agent}"),
        source,
        source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
        stopped_transition: None,
        requested_at_ms: now_ms().unwrap(),
    };
    let close = state
        .store
        .admit_agent_runtime_close(&intent)
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id: close.intent.operation_id,
            expected_journal_revision: 1,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: close.updated_at_ms,
        })
        .await
        .unwrap();
    agent_id
}

async fn assert_ended(state: &ServiceState, agent_id: &AgentIdV1) {
    assert!(
        state
            .store
            .effective_agent_runtime_close(agent_id)
            .await
            .unwrap()
            .is_some(),
        "the Agent must stay ended"
    );
}

/// Only an explicit start brings an ended Agent back (#3249): a restart that
/// was left unfinished before its stop is not one.
#[tokio::test]
async fn a_rehost_left_unfinished_before_its_agent_was_stopped_never_starts_it() {
    // Also when the Agent is still bound to the session its source was
    // rehosted from.
    for unpublished in [false, true] {
        let (_root, state, launcher, _prompt_deliverer) = fixture(Vec::new()).await;
        bind(&state, "agent-older", OLDER, 10).await;
        let journal = state.hmux_identity.discovery_root.clone();
        let source = if unpublished {
            complete(&journal, OLDER, MIDDLE.0);
            MIDDLE
        } else {
            OLDER
        };
        strand(&journal, source);
        let agent_id = stop_and_keep(&state, "agent-older").await;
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

        assert!(
            resumer.resumed.lock().unwrap().is_empty(),
            "unpublished={unpublished}"
        );
        assert_eq!((report.resumed, report.published, report.ended), (0, 0, 1));
        // Its source reads as ended again, so the person can start the Agent.
        assert!(
            pending_managed_rehost_operations(&journal)
                .unwrap()
                .is_empty()
        );
        assert_ended(&state, &agent_id).await;
        assert!(launcher.requests().is_empty());
    }
}

/// `dure hmux rehost start` can start an ended Agent. One whose client died is
/// finished as any other: the person asked for it after the stop.
#[tokio::test]
async fn a_rehost_admitted_after_its_agent_was_stopped_still_runs() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    bind(&state, "agent-older", OLDER, 10).await;
    let journal = state.hmux_identity.discovery_root.clone();
    stop_and_keep(&state, "agent-older").await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    strand(&journal, OLDER);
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

    assert_eq!(*resumer.resumed.lock().unwrap(), [OLDER.0]);
    assert_eq!((report.resumed, report.ended), (1, 0));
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

async fn inspect_runtime(state: &ServiceState, operation: &str, agent: &str) -> Value {
    let mut request = orchestration_backend_request(state, operation, "", Value::Null);
    request.operation = operation.into();
    request.expected.required_capabilities = vec![operation.into()];
    request.body = json!({"schemaVersion": 1, "agentId": agent});
    Box::pin(dispatch(state, &request)).await.unwrap()
}

#[tokio::test]
async fn inspection_identifies_the_unfinished_restart_without_advancing_it() {
    let (_root, state, launcher, _) = fixture(Vec::new()).await;
    bind(&state, "agent-current", CURRENT, 10).await;
    select_native(&state, "agent-current").await;
    let root = &state.hmux_identity.discovery_root;
    strand(root, CURRENT);
    let before = pending_managed_rehost_operations(root).unwrap();
    for operation in ["agent_runtime.inspect", "agent_runtime.projection.inspect"] {
        let observed = inspect_runtime(&state, operation, "agent-current").await;
        assert_eq!(observed["state"], "stable");
        assert_eq!(
            observed["pendingNativeRehost"],
            json!({"state": "applying", "operationId": before[0].operation_id, "startedAtMs":before[0].created_unix_ms}),
            "{observed}"
        );
    }
    assert_eq!(pending_managed_rehost_operations(root).unwrap(), before);
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn inspection_never_follows_a_completed_restart_to_a_pending_successor() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    bind(&state, "agent-older", OLDER, 10).await;
    select_native(&state, "agent-older").await;
    let root = &state.hmux_identity.discovery_root;
    complete(root, OLDER, MIDDLE.0);
    strand(root, MIDDLE);
    strand(root, (OLDER.0, CURRENT.1));
    let observed = inspect_runtime(&state, "agent_runtime.inspect", "agent-older").await;
    assert_eq!(observed["state"], "stable");
    assert!(observed.get("pendingNativeRehost").is_none());
    // Only the exact workspace and session can own a finish command.
    let current = reserve(root, CURRENT);
    bind(&state, "agent-current", CURRENT, 20).await;
    select_native(&state, "agent-current").await;
    let read = || inspect_runtime(&state, "agent_runtime.inspect", "agent-current");
    assert_eq!(read().await["pendingNativeRehost"]["state"], "applying");
    drop(current);
}

#[tokio::test]
async fn a_refused_restart_is_no_longer_pending() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    bind(&state, "agent-current", CURRENT, 10).await;
    select_native(&state, "agent-current").await;
    let mut changes = state
        .agent_runtime_changes
        .feed_with_coalesce(Duration::ZERO);
    let mut reservation = reserve(&state.hmux_identity.discovery_root, CURRENT);
    let read = || inspect_runtime(&state, "agent_runtime.inspect", "agent-current");
    assert_eq!(read().await["pendingNativeRehost"]["state"], "applying");
    reservation
        .complete(RecoveryCompletion {
            target_session_id: CURRENT.0.into(),
            target_workspace_id: CURRENT.1.into(),
            target_build_id: "precondition".into(),
            action: MANAGED_REHOST_RECOVERY_ACTION.into(),
            outcome: "refused_precondition".into(),
            resume_checkpoint: None,
            operation_checkpoint: None,
        })
        .unwrap();
    // No binding changed. The desktop still needs to read again.
    sweep(
        state.hmux_identity.discovery_root.clone(),
        Arc::new(WriterGone::default()),
        state.store.as_ref(),
        &state,
        &mut CompletedRehosts::default(),
        Duration::ZERO,
    )
    .await
    .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), changes.next())
            .await
            .unwrap()
            .unwrap(),
        crate::agent_change_feed::AgentChangeEvent::Changed(vec![
            AgentIdV1::new("agent-current").unwrap()
        ])
    );
    assert!(read().await.get("pendingNativeRehost").is_none());
}

#[tokio::test]
async fn an_unreadable_journal_is_distinct_from_a_clear_source() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    bind(&state, "agent-current", CURRENT, 10).await;
    select_native(&state, "agent-current").await;
    let read = || inspect_runtime(&state, "agent_runtime.projection.inspect", "agent-current");
    assert!(read().await.get("pendingNativeRehost").is_none());
    std::fs::write(
        state.hmux_identity.discovery_root.join(".recovery"),
        "broken",
    )
    .unwrap();
    assert_eq!(
        read().await["pendingNativeRehost"],
        json!({"state":"unavailable"})
    );
}

#[tokio::test]
async fn inspection_does_not_repair_a_missing_admission_lock() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    bind(&state, "agent-current", CURRENT, 10).await;
    select_native(&state, "agent-current").await;
    let root = &state.hmux_identity.discovery_root;
    drop(reserve(root, CURRENT));
    let lock = root.join(".recovery/journal_admission.lock");
    std::fs::remove_file(&lock).unwrap();
    let observed = inspect_runtime(&state, "agent_runtime.inspect", "agent-current").await;
    assert!(!lock.exists());
    assert_eq!(
        observed["pendingNativeRehost"],
        json!({"state":"unavailable"})
    );
}

#[cfg(unix)]
#[tokio::test]
async fn inspection_allows_shared_readers_and_gives_a_writer_one_second() {
    use std::os::fd::AsRawFd;
    for mode in [libc::LOCK_EX, libc::LOCK_SH] {
        let (_root, state, _, _) = fixture(Vec::new()).await;
        bind(&state, "agent-current", CURRENT, 10).await;
        select_native(&state, "agent-current").await;
        let root = &state.hmux_identity.discovery_root;
        strand(root, CURRENT);
        let lock = std::fs::File::open(root.join(".recovery/journal_admission.lock")).unwrap();
        // SAFETY: the open file owns the descriptor until the lock is dropped.
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), mode) }, 0);
        let started = std::time::Instant::now();
        let read = tokio::time::timeout(
            Duration::from_millis(1500),
            inspect_runtime(&state, "agent_runtime.inspect", "agent-current"),
        )
        .await;
        drop(lock);
        let restart = &read.unwrap()["pendingNativeRehost"];
        if mode == libc::LOCK_SH {
            assert_eq!(restart["state"], "applying");
        } else {
            assert_eq!(restart, &json!({"state":"unavailable"}));
            assert!(started.elapsed() >= Duration::from_millis(950));
        }
    }
}

#[tokio::test]
async fn removal_forgets_a_wait_even_when_no_more_host_passes_list_the_agent() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    bind(&state, "agent-current", CURRENT, 10).await;
    let agent_id = stop_and_keep(&state, "agent-current").await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    state.rehost_watches.wait(&authority);
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
    };
    crate::agent_runtime_remove_apply::apply(&state, "remove-current", body)
        .await
        .unwrap();
    assert_eq!(
        state.rehost_watches.waiting(&agent_id, Some(&authority)),
        None
    );
}

struct Refusal(Option<PathBuf>);

impl PendingRehostResumer for Refusal {
    fn resume(&self, _: &PendingManagedRehostOperation) -> Result<(), ResumeFailure> {
        if let Some(record) = &self.0 {
            // The scan succeeded, but this operation can no longer be expired.
            std::fs::write(record, "broken").unwrap();
        }
        Err(ResumeFailure {
            code: "hmux_managed_rehost_unavailable".into(),
            message: "source gone".into(),
        })
    }
}

#[tokio::test]
async fn an_expiry_error_on_b_still_releases_a() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    bind(&state, "agent-a", CURRENT, 10).await;
    let agent = select_native(&state, "agent-a").await.agent_id;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    let root = &state.hmux_identity.discovery_root;
    let finish = start(root, CURRENT, "new-session");
    let observed = inspect_runtime(&state, "agent_runtime.inspect", "agent-a").await;
    assert_eq!(observed["pendingNativeRehost"]["state"], "applying");
    state.rehost_watches.wait(&authority);
    let completed = finish();
    // B restarts A's successor. The store sees the same lineage, so it
    // reaches the resumer before attempting expiry.
    drop(reserve(root, ("new-session", CURRENT.1)));
    let record = std::fs::read_dir(root.join(".recovery"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path != &completed
                && path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("operation_")
                && path.extension().is_some_and(|ext| ext == "json")
        })
        .unwrap();
    let result = sweep(
        root.clone(),
        Arc::new(Refusal(Some(record))),
        state.store.as_ref(),
        &state,
        &mut CompletedRehosts::default(),
        Duration::ZERO,
    )
    .await;
    assert!(
        result
            .unwrap_err()
            .contains("hmux_recovery_journal_invalid")
    );
    assert_eq!(
        state.rehost_watches.waiting(&agent, Some(&authority)),
        Some(false)
    );
}

#[tokio::test]
async fn a_damaged_scan_does_not_park_a_previous_wait() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    bind(&state, "agent-a", CURRENT, 10).await;
    let agent = select_native(&state, "agent-a").await.agent_id;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    let root = &state.hmux_identity.discovery_root;
    let finish = start(root, CURRENT, "new-session");
    let observed = inspect_runtime(&state, "agent_runtime.inspect", "agent-a").await;
    assert_eq!(observed["pendingNativeRehost"]["state"], "applying");
    state.rehost_watches.wait(&authority);
    std::fs::write(finish(), "broken").unwrap();
    let result = sweep(
        root.clone(),
        Arc::new(Refusal(None)),
        state.store.as_ref(),
        &state,
        &mut CompletedRehosts::default(),
        Duration::ZERO,
    )
    .await;
    assert!(result.is_err());
    assert_eq!(
        state.rehost_watches.waiting(&agent, Some(&authority)),
        Some(false)
    );
}

#[tokio::test]
async fn a_refusal_after_the_source_stopped_keeps_the_same_operation_for_finish() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    bind(&state, "agent-current", CURRENT, 10).await;
    select_native(&state, "agent-current").await;
    let root = &state.hmux_identity.discovery_root;
    strand(root, CURRENT);
    let held = pending_managed_rehost_operations(root).unwrap().remove(0);
    for _ in 0..2 {
        let report = sweep(
            root.clone(),
            Arc::new(Refusal(None)),
            state.store.as_ref(),
            &state,
            &mut CompletedRehosts::default(),
            Duration::ZERO,
        )
        .await
        .unwrap();
        assert_eq!(report.retained, 1);
        let read = inspect_runtime(&state, "agent_runtime.inspect", "agent-current").await;
        assert_eq!(
            read["pendingNativeRehost"],
            json!({"state":"applying", "operationId":held.operation_id, "startedAtMs":held.created_unix_ms})
        );
    }
    // A surviving reservation must not prevent admission of an explicit Stop.
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: AgentIdV1::new("agent-current").unwrap(),
    };
    let stop =
        crate::agent_runtime_close_apply::prepare_close_intent(&state, "stop-current", &body)
            .await
            .unwrap();
    assert_eq!(stop.source.agent_id, body.agent_id);
}
