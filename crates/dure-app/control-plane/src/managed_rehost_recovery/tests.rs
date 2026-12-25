use super::*;
use hmux_client::recovery_journal::{
    ManagedRehostResolutionLookup, PreparedRecoveryIdentity, RecoveryCompletion,
    RecoveryOperationCheckpoint, RecoveryReservation, RecoveryReservationState,
    managed_create_ledger, pending_managed_rehost_operations, request_fingerprint,
    reserve_prepared, resolve_managed_rehost_current,
};
use hmux_client::{
    MANAGED_REHOST_RECOVERY_ACTION, MANAGED_REHOST_RECOVERY_ID_PREFIX,
    ManagedCreateGenerationFence, ManagedCreateOutcome, ManagedCreateReceipt, ManagedRehostReceipt,
    ManagedRehostRequest, ManagedStopOutcome, ManagedStopReceipt, PermissionMode,
};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};

const OPERATION_ID: &str =
    "recovery4_0123456789abcdef_0000000000000000000000000000000000000000000000000000000000000000";
const SOURCE_SESSION: &str = "runtime-native-fixture-source";
const WORKSPACE: &str = "workspace-fixture";
const REPLACEMENT: &str = "managed_rehost_00000000000000000000000000000000";

struct ScriptedResumer {
    outcome: Result<(), ResumeFailure>,
    calls: AtomicUsize,
}

impl ScriptedResumer {
    fn new(outcome: Result<(), ResumeFailure>) -> Arc<Self> {
        Arc::new(Self {
            outcome,
            calls: AtomicUsize::new(0),
        })
    }

    fn refusing(code: &str) -> Arc<Self> {
        Self::new(Err(ResumeFailure {
            code: code.into(),
            message: format!("{code}: fixture refusal"),
        }))
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl PendingRehostResumer for ScriptedResumer {
    fn resume(&self, operation: &PendingManagedRehostOperation) -> Result<(), ResumeFailure> {
        assert_eq!(operation.operation_id, OPERATION_ID);
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.outcome.clone()
    }
}

/// The store's answers for every operation: whether its conversation went on,
/// and whether its Agent was stopped since.
struct ScriptedRecords {
    went_on: Result<bool, String>,
    agent_stopped: Result<bool, String>,
    calls: AtomicUsize,
}

impl ScriptedRecords {
    fn answering(went_on: bool) -> Self {
        Self::new(Ok(went_on))
    }

    fn new(went_on: Result<bool, String>) -> Self {
        Self {
            went_on,
            agent_stopped: Ok(false),
            calls: AtomicUsize::new(0),
        }
    }
}

impl RehostRecords for ScriptedRecords {
    fn went_on<'a>(&'a self, rehost: RehostSource<'a>) -> BoxFuture<'a, Result<bool, String>> {
        assert_eq!(rehost.session_id, SOURCE_SESSION);
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(self.went_on.clone()))
    }

    fn agent_stopped<'a>(
        &'a self,
        rehost: RehostSource<'a>,
    ) -> BoxFuture<'a, Result<bool, String>> {
        assert_eq!(rehost.session_id, SOURCE_SESSION);
        Box::pin(std::future::ready(self.agent_stopped.clone()))
    }
}

/// Its answer for every operation it is asked to publish: one the sweep ran,
/// and one that completed while nobody published it.
struct ScriptedPublisher {
    answer: Result<Publication, String>,
    calls: AtomicUsize,
    successor_calls: AtomicUsize,
}

impl ScriptedPublisher {
    fn answering(answer: Result<Publication, String>) -> Self {
        Self {
            answer,
            calls: AtomicUsize::new(0),
            successor_calls: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn successor_calls(&self) -> usize {
        self.successor_calls.load(Ordering::SeqCst)
    }
}

impl RehostPublisher for ScriptedPublisher {
    fn publish<'a>(
        &'a self,
        operation: &'a PendingManagedRehostOperation,
    ) -> BoxFuture<'a, Result<Publication, String>> {
        assert_eq!(operation.operation_id, OPERATION_ID);
        assert_eq!(operation.source_session_id, SOURCE_SESSION);
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(self.answer.clone()))
    }

    fn publish_successor<'a>(
        &'a self,
        operation: &'a CompletedManagedRehostOperation,
    ) -> BoxFuture<'a, Result<Publication, String>> {
        assert_eq!(operation.operation_id, OPERATION_ID);
        assert_eq!(operation.source_session_id, SOURCE_SESSION);
        self.successor_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(self.answer.clone()))
    }
}

fn discovery_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    root
}

/// Reserve the operation the way `hmux managed-rehost` does, then let the
/// executing process die before (or just after) its first checkpoint.
fn strand(root: &Path, stop_receipt_checkpointed: bool) {
    drop(reserve(root, stop_receipt_checkpointed));
}

/// Run the operation to its receipts, as `hmux managed-rehost` does, and let
/// its client end before it publishes it.
fn complete(root: &Path) {
    let request = ManagedRehostRequest::new(
        OPERATION_ID,
        SOURCE_SESSION,
        WORKSPACE,
        "fixture-runner",
        "fixture-instance",
        1,
        "fixture-host",
        "fixture-terminal",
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
        "fixture-create",
        REPLACEMENT,
        WORKSPACE,
        "codex",
        PermissionMode::Default,
        root,
        ManagedCreateOutcome::Created,
    )
    .unwrap()
    .with_generation_fence(
        ManagedCreateGenerationFence::new(
            "fixture-runner",
            "fixture-instance",
            2,
            "fixture-host",
            "fixture-terminal-2",
        )
        .unwrap(),
    )
    .unwrap();
    let receipt =
        ManagedRehostReceipt::new(&request, stop, replacement, "conversation-1", None, false)
            .unwrap();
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
            recovery_id: format!("{MANAGED_REHOST_RECOVERY_ID_PREFIX}{OPERATION_ID}"),
            source_session_id: SOURCE_SESSION.into(),
            source_workspace_id: WORKSPACE.into(),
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
            target_session_id: REPLACEMENT.into(),
            target_workspace_id: WORKSPACE.into(),
            target_build_id: "fixture-build".into(),
            action: MANAGED_REHOST_RECOVERY_ACTION.into(),
            outcome: "rehosted".into(),
            resume_checkpoint: None,
            operation_checkpoint: Some(checkpoint),
        })
        .unwrap();
}

fn reserve(root: &Path, stop_receipt_checkpointed: bool) -> RecoveryReservation {
    let RecoveryReservationState::Pending(mut reservation) = reserve_prepared(
        root,
        PreparedRecoveryIdentity {
            recovery_id: format!("{MANAGED_REHOST_RECOVERY_ID_PREFIX}{OPERATION_ID}"),
            source_session_id: SOURCE_SESSION.into(),
            source_workspace_id: WORKSPACE.into(),
            action: MANAGED_REHOST_RECOVERY_ACTION,
            legacy_request_fingerprint: None,
        },
        Some(
            json!({
                "request": {
                    "schema": "managed-session-replacement-v5",
                    "operationId": OPERATION_ID,
                    "confirmed": true,
                },
                "replacement": {
                    "idempotencyKey": REPLACEMENT,
                    "sessionId": REPLACEMENT,
                    "workspaceId": WORKSPACE,
                },
                "conversationId": "00000000-0000-4000-8000-000000000000",
                "launchReference": "fixture-launch",
            })
            .to_string(),
        ),
    )
    .unwrap() else {
        panic!("a fresh rehost fixture must be pending")
    };
    if stop_receipt_checkpointed {
        reservation
            .checkpoint_source_stop_receipt(json!({ "kind": "managed_stop_fixture" }).to_string())
            .unwrap();
    }
    reservation
}

fn resolution(root: &Path) -> ManagedRehostResolutionLookup {
    resolve_managed_rehost_current(root, WORKSPACE, SOURCE_SESSION).unwrap()
}

fn pending(root: &Path) -> usize {
    pending_managed_rehost_operations(root).unwrap().len()
}

async fn sweep_now(root: &Path, resumer: Arc<ScriptedResumer>) -> SweepReport {
    sweep_with(root, resumer, &ScriptedRecords::answering(false)).await
}

async fn sweep_with(
    root: &Path,
    resumer: Arc<ScriptedResumer>,
    records: &ScriptedRecords,
) -> SweepReport {
    let nobody = ScriptedPublisher::answering(Ok(Publication::NoAgent));
    sweep_publishing(root, resumer, records, &nobody).await
}

async fn sweep_publishing(
    root: &Path,
    resumer: Arc<ScriptedResumer>,
    records: &ScriptedRecords,
    publisher: &ScriptedPublisher,
) -> SweepReport {
    sweep(
        root.to_path_buf(),
        resumer,
        records,
        publisher,
        &mut CompletedRehosts::default(),
        Duration::ZERO,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_refused_resume_expires_an_operation_that_never_started() {
    let root = discovery_root();
    strand(root.path(), false);
    assert!(matches!(
        resolution(root.path()),
        ManagedRehostResolutionLookup::RetryRequired { .. }
    ));
    let resumer = ScriptedResumer::refusing("hmux_managed_rehost_unavailable");
    let _ = crate::backend_log::take_recorded();

    let report = sweep_now(root.path(), Arc::clone(&resumer)).await;

    assert_eq!(resumer.calls(), 1, "resumption is always attempted first");
    assert_eq!(
        report,
        SweepReport {
            expired: 1,
            ..SweepReport::default()
        }
    );
    let events = crate::backend_log::take_recorded();
    assert!(
        events.iter().any(|event| event.name() == "move_given_up"
            && event.field("why") == Some(&serde_json::json!("refused"))),
        "expected move_given_up(refused) event"
    );
    assert!(matches!(
        resolution(root.path()),
        ManagedRehostResolutionLookup::NotFound
    ));
    assert_eq!(pending(root.path()), 0);
    assert_eq!(
        sweep_now(root.path(), Arc::clone(&resumer)).await,
        SweepReport::default()
    );
    assert_eq!(resumer.calls(), 1);
}

#[tokio::test]
async fn attempt_scoped_failures_keep_the_operation_for_the_next_sweep() {
    for code in [
        "hmux_recovery_busy",
        "hmux_managed_runtime_failed",
        "hmux_managed_rehost_protocol",
        "hmux_managed_rehost_outcome_unknown",
    ] {
        let root = discovery_root();
        strand(root.path(), false);

        let report = sweep_now(root.path(), ScriptedResumer::refusing(code)).await;

        assert_eq!(
            report,
            SweepReport {
                retained: 1,
                ..SweepReport::default()
            },
            "{code}"
        );
        assert_eq!(pending(root.path()), 1, "{code}");
        assert!(
            matches!(
                resolution(root.path()),
                ManagedRehostResolutionLookup::RetryRequired { .. }
            ),
            "{code}"
        );
    }
}

#[tokio::test]
async fn recorded_progress_is_never_expired() {
    let root = discovery_root();
    strand(root.path(), true);

    let report = sweep_now(
        root.path(),
        ScriptedResumer::refusing("hmux_managed_rehost_source_changed"),
    )
    .await;

    assert_eq!(
        report,
        SweepReport {
            retained: 1,
            ..SweepReport::default()
        }
    );
    assert_eq!(pending(root.path()), 1);
}

#[tokio::test]
async fn a_conversation_writer_ends_an_operation_whose_source_already_stopped() {
    let root = discovery_root();
    strand(root.path(), true);
    let resumer = ScriptedResumer::refusing(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE);

    let report = sweep_now(root.path(), Arc::clone(&resumer)).await;

    assert_eq!(resumer.calls(), 1);
    assert_eq!(
        report,
        SweepReport {
            ended: 1,
            ..SweepReport::default()
        }
    );
    assert_eq!(pending(root.path()), 0);
    assert!(matches!(
        resolution(root.path()),
        ManagedRehostResolutionLookup::NotFound
    ));
}

#[tokio::test]
async fn an_operation_whose_conversation_went_on_never_runs_once_the_writer_is_gone() {
    let root = discovery_root();
    strand(root.path(), true);
    // Nothing writes the conversation any more: resuming would succeed.
    let resumer = ScriptedResumer::new(Ok(()));
    let records = ScriptedRecords::answering(true);

    let report = sweep_with(root.path(), Arc::clone(&resumer), &records).await;

    assert_eq!(resumer.calls(), 0, "it must not start the conversation");
    assert_eq!(
        report,
        SweepReport {
            ended: 1,
            ..SweepReport::default()
        }
    );
    assert_eq!(pending(root.path()), 0);
    assert_eq!(
        sweep_with(root.path(), Arc::clone(&resumer), &records).await,
        SweepReport::default()
    );
    assert_eq!(resumer.calls(), 0);
}

#[tokio::test]
async fn an_operation_whose_replacement_reached_the_ledger_is_resumed_although_its_conversation_went_on()
 {
    let root = discovery_root();
    strand(root.path(), true);
    // Continuation reserved the replacement, which claims the conversation,
    // and died in its launch. Only finishing the operation releases it.
    let managed_create_ledger::ManagedCreateLedgerState::Prepared(_) =
        managed_create_ledger::reserve(
            root.path(),
            WORKSPACE,
            REPLACEMENT,
            REPLACEMENT,
            &request_fingerprint(&[REPLACEMENT]),
        )
        .unwrap()
    else {
        panic!("the fixture replacement must be prepared")
    };
    let resumer = ScriptedResumer::new(Ok(()));
    let publisher = ScriptedPublisher::answering(Ok(Publication::Published));

    let report = sweep_publishing(
        root.path(),
        Arc::clone(&resumer),
        &ScriptedRecords::answering(true),
        &publisher,
    )
    .await;

    assert_eq!(resumer.calls(), 1);
    // It ran only to release its replacement: the conversation runs in the
    // newer session, so no Agent is moved into this one.
    assert_eq!(publisher.calls(), 0);
    assert_eq!(
        report,
        SweepReport {
            resumed: 1,
            ..SweepReport::default()
        }
    );
}

/// The operation stays as it is when finishing it is the only way to release
/// what it holds, and when the store can't say whether its Agent was stopped.
#[tokio::test]
async fn an_operation_that_may_start_a_stopped_agent_waits_and_never_runs() {
    for (agent_stopped, reached_ledger) in [
        (Ok(true), true),
        (Err("fixture store is unreadable".into()), false),
    ] {
        let root = discovery_root();
        strand(root.path(), true);
        if reached_ledger {
            managed_create_ledger::reserve(
                root.path(),
                WORKSPACE,
                REPLACEMENT,
                REPLACEMENT,
                &request_fingerprint(&[REPLACEMENT]),
            )
            .unwrap();
        }
        let resumer = ScriptedResumer::new(Ok(()));
        let records = ScriptedRecords {
            agent_stopped,
            ..ScriptedRecords::answering(false)
        };

        let report = sweep_with(root.path(), Arc::clone(&resumer), &records).await;

        assert_eq!(resumer.calls(), 0);
        assert_eq!(
            report,
            SweepReport {
                retained: 1,
                ..SweepReport::default()
            }
        );
        assert_eq!(pending(root.path()), 1);
    }
}

#[tokio::test]
async fn a_store_that_cannot_answer_leaves_the_operation_to_the_runtime() {
    let root = discovery_root();
    strand(root.path(), true);
    let resumer = ScriptedResumer::refusing(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE);

    let report = sweep_with(
        root.path(),
        Arc::clone(&resumer),
        &ScriptedRecords::new(Err("fixture store is unreadable".into())),
    )
    .await;

    assert_eq!(resumer.calls(), 1);
    assert_eq!(
        report,
        SweepReport {
            ended: 1,
            ..SweepReport::default()
        }
    );
}

#[tokio::test]
async fn young_reservations_stay_with_the_client_that_admitted_them() {
    let root = discovery_root();
    strand(root.path(), false);
    let resumer = ScriptedResumer::refusing("hmux_managed_rehost_source_changed");
    let records = ScriptedRecords::answering(true);
    let publisher = ScriptedPublisher::answering(Ok(Publication::Published));

    let report = sweep(
        root.path().to_path_buf(),
        Arc::clone(&resumer) as Arc<dyn PendingRehostResumer>,
        &records,
        &publisher,
        &mut CompletedRehosts::default(),
        Duration::from_secs(60 * 60),
    )
    .await
    .unwrap();

    assert_eq!(resumer.calls(), 0);
    assert_eq!(records.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        report,
        SweepReport {
            deferred: 1,
            ..SweepReport::default()
        }
    );
    assert_eq!(pending(root.path()), 1);
}

#[tokio::test]
async fn a_resumed_or_vanished_operation_is_finished_without_expiry() {
    for outcome in [
        Ok(()),
        Err(ResumeFailure {
            code: "hmux_managed_rehost_intent_not_found".into(),
            message: "fixture".into(),
        }),
    ] {
        let root = discovery_root();
        strand(root.path(), false);

        let report = sweep_now(root.path(), ScriptedResumer::new(outcome)).await;

        assert_eq!(
            report,
            SweepReport {
                resumed: 1,
                ..SweepReport::default()
            }
        );
        // The scripted resumer wrote no receipt; the sweep itself never
        // removes a record that it did not prove refused.
        assert_eq!(pending(root.path()), 1);
    }
}

#[tokio::test]
async fn an_operation_the_sweep_ran_to_its_receipt_is_published_to_its_agent() {
    let vanished = ResumeFailure {
        code: "hmux_managed_rehost_intent_not_found".into(),
        message: "fixture".into(),
    };
    // One that vanished was finished, and published, by whoever ran it.
    for (outcome, published) in [(Ok(()), 1), (Err(vanished), 0)] {
        let root = discovery_root();
        strand(root.path(), true);
        let publisher = ScriptedPublisher::answering(Ok(Publication::Published));

        let report = sweep_publishing(
            root.path(),
            ScriptedResumer::new(outcome),
            &ScriptedRecords::answering(false),
            &publisher,
        )
        .await;

        assert_eq!(publisher.calls(), published);
        assert_eq!(
            report,
            SweepReport {
                resumed: 1,
                published,
                ..SweepReport::default()
            }
        );
    }
}

#[tokio::test]
async fn a_publication_that_fails_or_finds_no_agent_leaves_the_rest_of_the_sweep_as_it_was() {
    for (answer, unpublished) in [
        (
            Err("agent_runtime_native_rehost_explicit_recovery_required: fixture".to_string()),
            1,
        ),
        (Ok(Publication::NoAgent), 0),
    ] {
        let root = discovery_root();
        strand(root.path(), true);
        let publisher = ScriptedPublisher::answering(answer);

        let report = sweep_publishing(
            root.path(),
            ScriptedResumer::new(Ok(())),
            &ScriptedRecords::answering(false),
            &publisher,
        )
        .await;

        assert_eq!(publisher.calls(), 1);
        assert_eq!(
            report,
            SweepReport {
                resumed: 1,
                unpublished,
                ..SweepReport::default()
            }
        );
    }
}

#[tokio::test]
async fn an_operation_that_was_not_run_to_its_receipt_is_never_published() {
    // Refused, kept for the next sweep, and ended because its conversation
    // went on in another session.
    for (outcome, went_on) in [
        (Err("hmux_managed_rehost_unavailable"), false),
        (Err("hmux_recovery_busy"), false),
        (Ok(()), true),
    ] {
        let root = discovery_root();
        strand(root.path(), false);
        let resumer = match outcome {
            Ok(()) => ScriptedResumer::new(Ok(())),
            Err(code) => ScriptedResumer::refusing(code),
        };
        let publisher = ScriptedPublisher::answering(Ok(Publication::Published));

        let report = sweep_publishing(
            root.path(),
            resumer,
            &ScriptedRecords::answering(went_on),
            &publisher,
        )
        .await;

        assert_eq!(publisher.calls(), 0, "{outcome:?} went_on={went_on}");
        assert_eq!(report.published, 0);
    }
}

/// Sweeps a journal whose one rehost completed while nobody published it.
async fn sweep_completed(
    root: &Path,
    publisher: &ScriptedPublisher,
    completed: &mut CompletedRehosts,
    minimum_age: Duration,
) -> SweepReport {
    let resumer = ScriptedResumer::refusing("hmux_managed_rehost_source_changed");
    let report = sweep(
        root.to_path_buf(),
        Arc::clone(&resumer) as Arc<dyn PendingRehostResumer>,
        &ScriptedRecords::answering(false),
        publisher,
        completed,
        minimum_age,
    )
    .await
    .unwrap();
    // Nothing is pending, so nothing runs.
    assert_eq!(resumer.calls(), 0);
    report
}

#[tokio::test]
async fn a_rehost_that_completed_while_nobody_published_it_is_published_once() {
    let root = discovery_root();
    complete(root.path());
    let publisher = ScriptedPublisher::answering(Ok(Publication::Published));
    let mut completed = CompletedRehosts::default();

    // Its client publishes it right after its receipt.
    let young = sweep_completed(
        root.path(),
        &publisher,
        &mut completed,
        Duration::from_secs(60 * 60),
    )
    .await;
    assert_eq!(young, SweepReport::default());
    assert_eq!(publisher.successor_calls(), 0);

    let report = sweep_completed(root.path(), &publisher, &mut completed, Duration::ZERO).await;
    assert_eq!(
        report,
        SweepReport {
            published: 1,
            ..SweepReport::default()
        }
    );
    assert_eq!(publisher.successor_calls(), 1);

    // Once per backend lifetime.
    let again = sweep_completed(root.path(), &publisher, &mut completed, Duration::ZERO).await;
    assert_eq!(again, SweepReport::default());
    assert_eq!(publisher.successor_calls(), 1);
    assert_eq!(publisher.calls(), 0);
}

#[tokio::test]
async fn a_completed_rehost_is_offered_again_only_until_it_has_a_final_answer() {
    let unanswered = Err("agent_runtime_native_rehost_unavailable: fixture".to_string());
    // Per sweep, four in a row: how many offered it and how many said it
    // stays unpublished.
    for (answer, offers, unpublished) in [
        (Ok(Publication::Later), [1, 1, 1, 1], [0, 0, 0, 0]),
        (Ok(Publication::NoAgent), [1, 0, 0, 0], [0, 0, 0, 0]),
        (
            Ok(Publication::Declined("another Agent holds it".into())),
            [1, 0, 0, 0],
            [1, 0, 0, 0],
        ),
        // Nobody answered: it is asked at the next sweeps, and said once,
        // when the sweep stops asking.
        (unanswered, [1, 1, 1, 0], [0, 0, 1, 0]),
    ] {
        let root = discovery_root();
        complete(root.path());
        let publisher = ScriptedPublisher::answering(answer.clone());
        let mut completed = CompletedRehosts::default();

        for (sweep, (offers, unpublished)) in offers.into_iter().zip(unpublished).enumerate() {
            let before = publisher.successor_calls();
            let report =
                sweep_completed(root.path(), &publisher, &mut completed, Duration::ZERO).await;
            assert_eq!(
                publisher.successor_calls() - before,
                offers,
                "{answer:?} sweep {sweep}"
            );
            assert_eq!(
                report,
                SweepReport {
                    unpublished,
                    ..SweepReport::default()
                },
                "{answer:?} sweep {sweep}"
            );
        }
    }
}

#[tokio::test]
async fn an_empty_or_missing_journal_is_a_quiet_sweep() {
    let root = discovery_root();
    let resumer = ScriptedResumer::refusing("hmux_managed_rehost_source_changed");

    assert_eq!(
        sweep_now(root.path(), Arc::clone(&resumer)).await,
        SweepReport::default()
    );
    assert_eq!(resumer.calls(), 0);
}

#[test]
fn a_pending_operation_counts_the_sessions_its_source_was_rehosted_from() {
    let completed = |(source, source_workspace): (&str, &str), target: &str| ManagedRehostEdge {
        source_session_id: source.into(),
        source_workspace_id: source_workspace.into(),
        target_session_id: target.into(),
        target_workspace_id: WORKSPACE.into(),
    };
    let pending = |source: &str| PendingManagedRehostOperation {
        operation_id: OPERATION_ID.into(),
        source_session_id: source.into(),
        source_workspace_id: WORKSPACE.into(),
        created_unix_ms: 0,
        progress_checkpointed: true,
        conversation: None,
    };
    let session = |session_id: &str| AgentSpawnParentV1 {
        session_id: session_id.into(),
        workspace_id: WORKSPACE.into(),
    };
    let none: [AgentSpawnParentV1; 0] = [];

    let journal = [
        completed(("s0", WORKSPACE), "s1"),
        completed(("s1", WORKSPACE), "s2"),
        completed(("unrelated", WORKSPACE), "elsewhere"),
    ];
    let created_by = replacements(&journal);
    assert_eq!(
        predecessors(&created_by, &pending("s2")),
        [session("s1"), session("s0")]
    );
    assert_eq!(predecessors(&created_by, &pending("s0")), none);

    // A predecessor keeps its own workspace.
    let moved = [completed(("s0", "workspace-before"), "s1")];
    assert_eq!(
        predecessors(&replacements(&moved), &pending("s1")),
        [AgentSpawnParentV1 {
            session_id: "s0".into(),
            workspace_id: "workspace-before".into(),
        }]
    );

    // A journal that names a cycle still ends.
    let cycle = [
        completed(("a", WORKSPACE), "b"),
        completed(("b", WORKSPACE), "c"),
        completed(("c", WORKSPACE), "b"),
    ];
    assert_eq!(predecessors(&replacements(&cycle), &pending("a")), none);
    assert_eq!(
        predecessors(&replacements(&cycle), &pending("b")),
        [session("c")]
    );
}

#[test]
fn disposition_forfeits_only_refusals_of_the_journaled_intent() {
    assert_eq!(disposition(&Ok(())), Disposition::Finished);
    let failure = |code: &str| {
        Err(ResumeFailure {
            code: code.into(),
            message: String::new(),
        })
    };
    assert_eq!(
        disposition(&failure("hmux_managed_rehost_intent_not_found")),
        Disposition::Finished
    );
    for code in [
        "hmux_recovery_busy",
        "hmux_managed_runtime_failed",
        "hmux_managed_rehost_protocol",
        "hmux_managed_rehost_outcome_unknown",
        "hmux_recovery_journal_invalid",
    ] {
        assert_eq!(disposition(&failure(code)), Disposition::Retry, "{code}");
    }
    for code in [
        "hmux_managed_rehost_unavailable",
        "hmux_managed_rehost_source_changed",
        "hmux_managed_rehost_identity_mismatch",
        "hmux_managed_rehost_conversation_required",
        "hmux_managed_rehost_recipe_missing",
        "hmux_managed_rehost_request_invalid",
        "hmux_managed_rehost_refused",
    ] {
        assert_eq!(
            disposition(&failure(code)),
            Disposition::Retire(ManagedRehostExpiryCause::Refused),
            "{code}"
        );
    }
    assert_eq!(
        disposition(&failure(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)),
        Disposition::Retire(ManagedRehostExpiryCause::ConversationWentOn)
    );
}
