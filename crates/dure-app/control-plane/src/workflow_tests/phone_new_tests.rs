//! The approved hub bridge checks against the real Run journal.
use super::*;
use crate::phone_hub::test_support;
use dure_hub_protocol::agent_spawn::{Ask, Failure};
use dure_phone_hub::agent_spawn::AgentSpawnBackend;
use dure_phone_hub::permission::{Asks, PhonePermission};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};

struct Started(FakeLauncher);
impl workflow_launch::CredentialAwareWorkflowSessionLauncher for Started {
    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        environment: hmux_client::ProviderStateEnvironment,
        predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        workflow_launch::CredentialAwareWorkflowSessionLauncher::launch_with_provider_state(
            &self.0,
            request,
            environment,
            predecessor,
        )
    }
    fn observe_launch_prompt(
        &self,
        _: WorkflowSessionGenerationV1,
        _: workflow_launch::LaunchPromptWatch,
    ) -> workflow_launch::LaunchPromptObservationFuture<'_> {
        Box::pin(async { Some(workflow_launch::LaunchPromptObservation::TakenUp) })
    }
}

async fn backend() -> (TempDir, Arc<ServiceState>, FakeLauncher) {
    let (root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    state.credential_aware_workflow_launcher = Arc::new(Started(launcher.clone()));
    make_fixture_mutation_authority(&mut state);
    state.phone_hub.host(Weak::new()).await.unwrap();
    (root, Arc::new(state), launcher)
}
pub(super) async fn ask(
    state: &Arc<ServiceState>,
    kind: Ask,
    body: Value,
    permission: PhonePermission,
) -> Result<Value, Failure> {
    let bridge = test_support::new_agents(state);
    ask_bridge(Arc::new(bridge), kind, body, permission).await
}

async fn ask_bridge(
    bridge: Arc<dyn AgentSpawnBackend>,
    kind: Ask,
    body: Value,
    permission: PhonePermission,
) -> Result<Value, Failure> {
    tokio::task::spawn_blocking(move || {
        bridge.request(
            kind,
            body,
            None,
            Duration::from_secs(30),
            if kind.is_write() {
                Asks::Writes(&permission)
            } else {
                Asks::Reads
            },
        )
    })
    .await
    .unwrap()
}
fn note() -> Value {
    json!({"schemaVersion":1,"idempotencyKey":"press-new-one","note":"Write release notes","providerId":"codex",
        "place":{"kind":"no_project"}})
}
fn status() -> Value {
    json!({"schemaVersion":1,"idempotencyKey":"press-new-one","includeStart":true})
}

#[tokio::test]
async fn new_is_offered_by_the_running_backend_that_declares_its_capability() {
    let (_root, state, _, _) = fixture(vec![]).await;
    assert!(
        control_plane_capabilities()
            .iter()
            .any(|cap| cap == "agent_spawn.start.v1")
    );
    let state = Arc::new(state);
    let bridge = test_support::new_agents(&state);
    assert!(bridge.offered());
    drop(state);
    assert!(!bridge.offered());
}

#[tokio::test]
async fn original_phone_offer_request_gets_only_the_selected_providers_modes() {
    let (_root, state, _) = backend().await;
    let answer = ask(
        &state,
        Ask::Offer,
        json!({"schemaVersion":1,"providerId":"goose"}),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    for id in ["charm", "kiro", "rovo-dev"] {
        assert!(
            !answer["providers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|provider| provider["providerId"] == id)
        );
    }
    assert_eq!(answer["permissions"], json!(["require_approvals"]));
    assert_eq!(answer["commandApproval"], "does_not_ask");
}

#[tokio::test]
async fn revocation_between_offer_and_start_prevents_all_effects() {
    let (_root, state, launcher) = backend().await;
    let paired = Arc::new(AtomicBool::new(true));
    let permission = PhonePermission::told_by({
        let paired = Arc::clone(&paired);
        move || paired.load(Ordering::SeqCst)
    });
    assert!(test_support::new_agents(&state).offered());
    ask(
        &state,
        Ask::Offer,
        json!({"schemaVersion":1}),
        permission.clone(),
    )
    .await
    .unwrap();
    paired.store(false, Ordering::SeqCst);
    let failure = ask(&state, Ask::Start, note(), permission)
        .await
        .unwrap_err();
    assert_eq!(failure.code, "phone_not_paired");
    assert!(launcher.requests().is_empty());
    assert!(!state.agent_directory_root.exists());
}

#[tokio::test]
async fn a_same_key_retry_returns_the_same_agent_and_conversation() {
    let (_root, state, launcher) = backend().await;
    let first = ask(&state, Ask::Start, note(), PhonePermission::always())
        .await
        .unwrap();
    assert_eq!(first["receipt"]["state"], "succeeded", "{first}");
    let again = ask(&state, Ask::Start, note(), PhonePermission::always())
        .await
        .unwrap();
    assert_eq!(
        first["receipt"]["plan"]["agentId"],
        again["receipt"]["plan"]["agentId"]
    );
    assert_eq!(first["conversation"], again["conversation"]);
    assert_eq!(launcher.requests().len(), 1);
}

#[tokio::test]
async fn a_phone_keeps_the_persons_note_and_reply_when_they_choose_reports_to() {
    let folder = tempfile::tempdir().unwrap();
    for place in [
        json!({"kind":"project","projectId":"phone-project"}),
        json!({"kind":"folder","path":folder.path()}),
        json!({"kind":"no_project"}),
    ] {
        let (_root, state, launcher) = backend().await;
        trust_in_codex(&state.home, folder.path());
        register_project(
            &state.projects_catalog_path,
            "phone-project".into(),
            "Phone project".into(),
            folder
                .path()
                .canonicalize()
                .unwrap()
                .to_str()
                .unwrap()
                .into(),
        )
        .unwrap();
        let mut body = note();
        body["place"] = place;
        body["parentClaim"] = json!({"agentId":"coordinator-1"});
        body["name"] = json!("Release notes");
        let sent = ask(&state, Ask::Start, body, PhonePermission::always())
            .await
            .unwrap();
        super::new_agent_tests::personal_replies::assert_personal_start(&state, &sent).await;
        let read = ask(&state, Ask::Status, status(), PhonePermission::always())
            .await
            .unwrap();
        assert_eq!(read["receipt"], sent["receipt"]);
        assert_eq!(read["conversation"], sent["conversation"]);
        assert_eq!(launcher.requests().len(), 1);
    }
}

#[tokio::test]
async fn status_before_and_after_first_note_commit_keeps_its_identity() {
    let (_root, state, _) = backend().await;
    let before = ask(&state, Ask::Status, status(), PhonePermission::always())
        .await
        .unwrap();
    assert!(before["receipt"].is_null());
    assert!(before["conversation"].is_null());
    let sent = ask(&state, Ask::Start, note(), PhonePermission::always())
        .await
        .unwrap();
    let after = ask(&state, Ask::Status, status(), PhonePermission::always())
        .await
        .unwrap();
    assert_eq!(
        after["receipt"]["plan"]["agentId"],
        sent["receipt"]["plan"]["agentId"]
    );
    assert_eq!(after["conversation"], sent["conversation"]);
    assert_eq!(after["place"], sent["place"]);
    assert!(after["conversation"]["seq"].as_u64().is_some());
}

#[tokio::test]
async fn phone_queue_lists_gets_without_restore_reorders_removes_and_undoes_idempotently() {
    let (root, mut state, launcher, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    state.credential_aware_workflow_launcher = Arc::new(Started(launcher.clone()));
    make_fixture_mutation_authority(&mut state);
    crate::agent_start_queue::tests::install_test_launch_preparer(root.path(), &mut state);
    state.phone_hub.host(Weak::new()).await.unwrap();
    let state = Arc::new(state);
    assert!(test_support::new_agents(&state).queue_offered());
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let caps = vec![dure_hub_protocol::agent_spawn::QUEUE_CAPABILITY.to_string()];

    // Start with a looser provider default (`bypass_approvals`) before enqueueing an
    // inherited-permission item, then tighten it before phone Remove + Undo.
    let codex = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .put_provider_launch_defaults(
            &dure_app::ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 0,
                idempotency_key: "phone-queue-defaults-wide".into(),
                defaults: [(
                    codex.clone(),
                    dure_app::ProviderLaunchDefaultV1::new(
                        dure_app::ProviderLaunchPermissionModeV1::BypassApprovals,
                    ),
                )]
                .into(),
            },
            100,
        )
        .await
        .unwrap();

    // Enqueue two desktop items, the first with inherited permissions so we can
    // prove phone Undo preserves `permissionInherited` and never widens it.
    let mut queued_ids = Vec::new();
    for (idx, title) in ["First task", "Second task"].iter().enumerate() {
        let body = json!({
            "schemaVersion": 1,
            "idempotencyKey": format!("desktop-queue-{idx}"),
            "permissionInherited": idx == 0,
            "start": {
                "schemaVersion": 1,
                "idempotencyKey": format!("desktop-queue-{idx}"),
                "note": format!("Do {title} carefully"),
                "name": title,
                "providerId": "codex",
                "place": { "kind": "no_project" },
            },
        });
        let enqueued = crate::agent_start_queue::invoke_operation(
            &state,
            &authority,
            dure_app::AGENT_START_QUEUE_ENQUEUE_OPERATION,
            &caps,
            &body,
        )
        .await
        .unwrap();
        queued_ids.push(enqueued["item"]["queueId"].as_str().unwrap().to_string());
    }

    let bridge: Arc<dyn AgentSpawnBackend> = Arc::new(test_support::new_agents(&state));

    // List returns both items in FIFO order.
    let listed = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueList,
        json!({ "schemaVersion": 1 }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["queueId"], queued_ids[0]);
    assert_eq!(items[1]["queueId"], queued_ids[1]);

    // Get returns full note and strips internal desktop `restore`.
    let detail = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueGet,
        json!({ "schemaVersion": 1, "queueId": queued_ids[0] }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(detail["item"]["note"], "Do First task carefully");
    assert!(detail["item"].get("restore").is_none());

    // Reorder moves second item to front.
    let moved = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueReorder,
        json!({ "schemaVersion": 1, "queueId": queued_ids[1], "move": "first" }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(moved["position"], 1);
    assert_eq!(moved["items"][0]["queueId"], queued_ids[1]);

    // Tighten provider default before removing the inherited-permission item (#1 is now #2).
    state
        .store
        .put_provider_launch_defaults(
            &dure_app::ProviderLaunchDefaultsPutRequestV1 {
                schema_version: 1,
                expected_revision: 1,
                idempotency_key: "phone-queue-defaults-tight".into(),
                defaults: [(
                    codex,
                    dure_app::ProviderLaunchDefaultV1::new(
                        dure_app::ProviderLaunchPermissionModeV1::RequireApprovals,
                    ),
                )]
                .into(),
            },
            200,
        )
        .await
        .unwrap();

    // Remove item 0 (currently position 2) -> strips `restore`, returns `undoToken`.
    let removed = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueRemove,
        json!({ "schemaVersion": 1, "queueId": queued_ids[0] }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert!(removed.get("restore").is_none());
    let undo_token = removed["undoToken"].as_str().unwrap().to_string();

    // A lost-answer retry of the same Remove within the 10-minute window returns
    // the exact same answer and Undo token instead of losing the task.
    let removed_again = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueRemove,
        json!({ "schemaVersion": 1, "queueId": queued_ids[0] }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(removed_again, removed);

    // Revoked phone cannot Undo.
    let revoked = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::told_by(|| false),
    )
    .await
    .unwrap_err();
    assert_eq!(revoked.code, "phone_not_paired");

    // Undo restores the item, preserves `permissionInherited`, and does not widen permissions.
    let undone = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    let restored_id = undone["item"]["queueId"].as_str().unwrap().to_string();
    assert_eq!(undone["item"]["permissionMode"], "require_approvals");
    let stored = state
        .store
        .queued_agent_start(&dure_app::QueueItemIdV1::new(&restored_id).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(stored.as_ready().unwrap().request.permission_inherited);

    // Lost-answer retry with the EXACT SAME idempotencyKey converges idempotently.
    let retried = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(retried["item"]["queueId"], restored_id);

    // Even after a backend restart (fresh bridge with empty in-memory undo table),
    // retrying the same Undo answers from the persisted queue item itself.
    let restarted_bridge: Arc<dyn AgentSpawnBackend> = Arc::new(test_support::new_agents(&state));
    let retried_after_restart = ask_bridge(
        Arc::clone(&restarted_bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(retried_after_restart["item"]["queueId"], restored_id);
    assert!(retried_after_restart["item"].get("restore").is_none());

    // A different idempotencyKey for the already-used undoToken is refused.
    let second_key = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-2", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap_err();
    assert_eq!(second_key.code, "agent_start_queue_not_found");

    // The un-tightened item (#2, originally captured under bypass_approvals) is
    // refused by Start now with `permission_removed`.
    let blocked = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueStartNow,
        json!({ "schemaVersion": 1, "queueId": queued_ids[1] }),
        PhonePermission::always(),
    )
    .await
    .unwrap_err();
    assert_eq!(blocked.code, "agent_start_queue_start_blocked");
    assert_eq!(
        blocked
            .details
            .as_ref()
            .and_then(|d| d.pointer("/waitReason/kind"))
            .and_then(Value::as_str),
        Some("permission_removed")
    );

    // Start now on the Undo'd item (tightened to require_approvals) launches
    // cleanly and returns a compact phone response without internal receipt blobs.
    let started = ask_bridge(
        Arc::clone(&bridge),
        Ask::QueueStartNow,
        json!({ "schemaVersion": 1, "queueId": restored_id }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(started["queueId"], restored_id);
    assert_eq!(started["alreadyStarted"], false);
    assert!(started["agentId"].as_str().is_some());
    assert!(started.get("started").is_none());
    assert_eq!(launcher.requests().len(), 1);

    // After the Undo'd item has already started AND the backend restarts, a late
    // Undo retry still converges as `alreadyStarted: true` instead of `not_found`.
    let late_retry = ask_bridge(
        restarted_bridge,
        Ask::QueueUndo,
        json!({ "schemaVersion": 1, "idempotencyKey": "undo-press-1", "undoToken": undo_token }),
        PhonePermission::always(),
    )
    .await
    .unwrap();
    assert_eq!(late_retry["alreadyStarted"], true);
    assert_eq!(late_retry["queueId"], restored_id);
    assert_eq!(late_retry["agentId"], started["agentId"]);
}
