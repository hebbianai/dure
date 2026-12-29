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
    tokio::task::spawn_blocking(move || {
        bridge.request(
            kind,
            body,
            None,
            Duration::from_secs(30),
            if kind == Ask::Start {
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
