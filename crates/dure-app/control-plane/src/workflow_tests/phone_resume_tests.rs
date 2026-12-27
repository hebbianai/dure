use super::phone_hub_chat_tests::hosted;
use super::runtime_native_rehost_tests::ready_hmux_session_json;
use super::*;
use crate::phone_hub::test_support::Phone;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::session_resume::{ResumeOutcome, ResumeSession};
use dure_phone_hub::host::THIS_BOX_ID;

const CONVERSATION: &str = "019f0000-0000-7000-8000-000000004267";
const AGENT: &str = "coordinator-1";
const NEW: &str = "replacement";

pub(super) fn target() -> ResumeSession {
    ResumeSession {
        agent_id: AGENT.into(),
        session_id: "coordinator-session".into(),
        workspace_id: "coordinator-workspace".into(),
        terminal_epoch: "coordinator-terminal".into(),
        box_id: THIS_BOX_ID.into(),
        action_id: "press".into(),
    }
}

async fn ask(phone: &Phone) -> ResumeOutcome {
    phone
        .ask(HubRequest::ResumeSessionV1 { target: target() })
        .await
}

fn session(provider: &str) -> WorkflowSessionGenerationV1 {
    WorkflowSessionGenerationV1 {
        session_id: NEW.into(),
        workspace_id: "workspace-1".into(),
        provider_id: ProviderIdV1::new(provider).unwrap(),
        runner_principal: "worker-runner".into(),
        runner_instance: "worker-instance".into(),
        channel_epoch: "2".into(),
        host_instance_id: "worker-host".into(),
        terminal_epoch: "worker-terminal".into(),
    }
}

pub(super) fn advanced() -> LaunchOutcome {
    LaunchOutcome::Advanced {
        session_id: NEW,
        launch_idempotency_key: "replacement-key",
    }
}

pub(super) async fn ended(
    provider: &'static str,
    launch: LaunchOutcome,
) -> (TempDir, TempDir, ServiceState, FakeLauncher) {
    let (root, destination, mut state, launcher) =
        super::project_move_tests::setup_provider_running(
            vec![launch],
            provider,
            AgentInteractionProfileV1::NativeCli,
            None,
            CONVERSATION,
        )
        .await;
    let dir = &state.hmux_identity.discovery_root;
    let mut source = super::project_move_tests::source_inspection(provider, "exited", None);
    source["failure"] = json!({"terminal_epoch":target().terminal_epoch,"code":"provider_exited","occurred_unix_ms":"1000"});
    fs::write(
        dir.join("session-coordinator-session.json"),
        source.to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("session-replacement.json"),
        ready_hmux_session_json(&session(provider), CONVERSATION, None, Some(2)).to_string(),
    )
    .unwrap();
    make_fixture_mutation_authority(&mut state);
    (root, destination, state, launcher)
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_resume_requires_one_terminal_binding_with_a_known_conversation() {
    use dure_hub_protocol::catalog::HubCatalogEntry;
    use dure_phone_hub::session_resume::SessionResumes as _;
    let (_root, _dest, state, _) = ended("codex", advanced()).await;
    let backend = Arc::new(state);
    let mut row = super::project_move_tests::source_inspection(
        "codex",
        "exited",
        Some(json!({
            "box_id":THIS_BOX_ID,"box_label":"Here","capabilities":[],"last_conversation":true,
            "failure":{"terminal_epoch":target().terminal_epoch,"code":"provider_exited","occurred_unix_ms":"1000"}
        })),
    );
    let offer = |state: &Arc<ServiceState>, value: &Value| {
        let side = crate::phone_hub::test_support::chat_backend(Arc::downgrade(state));
        let mut row: HubCatalogEntry = serde_json::from_value(value.clone()).unwrap();
        tokio::task::spawn_blocking(move || {
            side.offer(&mut [&mut row]);
            row.resume_session
        })
    };
    assert!(offer(&backend, &row).await.unwrap());
    let (_root, _dest, chat, _) = super::project_move_tests::setup_provider_running(
        vec![],
        "codex",
        AgentInteractionProfileV1::StructuredProtocol,
        None,
        CONVERSATION,
    )
    .await;
    assert!(!offer(&Arc::new(chat), &row).await.unwrap());
    row["runner_instance"] = json!("other-instance");
    assert!(!offer(&backend, &row).await.unwrap());
    row["runner_instance"] = json!("coordinator-instance");
    let agent = AgentIdV1::new(AGENT).unwrap();
    let mut authority = backend
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    authority.binding.provider_conversation_id = None;
    authority.binding.binding_generation += 1;
    backend
        .store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
    assert!(!offer(&backend, &row).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_resume_two_phones_and_a_lost_answer_start_one_exact_conversation() {
    for provider in ["claude", "codex"] {
        let (_root, _dest, state, launcher) = ended(provider, advanced()).await;
        let (backend, first) = hosted(state).await;
        let second = Phone::pair_named(&backend.phone_hub, "another").await;
        let (a, b) = tokio::join!(ask(&first), ask(&second));
        let now = ResumeOutcome::AlreadyResumed {
            session_id: NEW.into(),
        };
        let answers = [a, b];
        assert!(
            answers.contains(&ResumeOutcome::Resumed {
                session_id: NEW.into()
            }),
            "{answers:?}"
        );
        assert!(answers.contains(&now));
        assert_eq!(ask(&first).await, now);
        let requests = launcher.requests();
        assert_eq!(requests.len(), 1);
        let launch = &requests[0];
        assert_eq!(
            launch.provider_conversation_ref.as_deref(),
            Some(CONVERSATION)
        );
        assert_eq!(launch.workspace_id, "workspace-1");
        assert_eq!(launch.permission_mode, ProviderPermissionModeV1::Default);
        assert_eq!(launch.provider_id.as_str(), provider);
        let agent = AgentIdV1::new(AGENT).unwrap();
        let binding = backend
            .store
            .agent_checkpoint_binding_authority(&agent)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            binding.binding.credential_reference_id.as_deref(),
            Some("move-account")
        );
        backend.phone_hub.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_resume_rechecks_the_source_after_a_desktop_resume_has_the_lock() {
    let (_root, _dest, state, launcher) = ended("codex", advanced()).await;
    let (backend, phone) = hosted(state).await;
    // Desktop rehost keeps the source runtime workspace.
    let mut replacement = session("codex");
    replacement.workspace_id = target().workspace_id;
    fs::write(
        backend
            .hmux_identity
            .discovery_root
            .join("session-replacement.json"),
        ready_hmux_session_json(&replacement, CONVERSATION, None, Some(2)).to_string(),
    )
    .unwrap();
    let desktop = serde_json::from_value(json!({
        "schemaVersion":1, "agentId":AGENT, "operationId":"desktop-resume", "providerId":"codex",
        "targetCredential":{"kind":"credential_reference","referenceId":"move-account"},
        "providerConversationRef":CONVERSATION,"permissionMode":"default","launchIdempotencyKey":"replacement-key",
        "target":{"sessionId":NEW,"workspaceId":replacement.workspace_id,"runnerPrincipal":"worker-runner","runnerInstance":"worker-instance",
        "channelEpoch":"2","hostInstanceId":"worker-host","terminalEpoch":"worker-terminal"}
    })).unwrap();
    let (published, answer) = tokio::join!(biased; crate::agent_runtime_native_rehost::apply_resume(&backend,desktop),ask(&phone));
    published.unwrap();
    assert_eq!(
        answer,
        ResumeOutcome::AlreadyResumed {
            session_id: NEW.into()
        }
    );
    assert!(launcher.requests().is_empty());
    backend.phone_hub.shutdown().await;
}

#[tokio::test]
async fn phone_resume_rechecks_permission_after_waiting_for_the_agent() {
    use dure_phone_hub::permission::PhonePermission;
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_root, _dest, state, launcher) = ended("codex", advanced()).await;
    let lock = state
        .agent_operations
        .acquire(&AgentIdV1::new(AGENT).unwrap())
        .await;
    let paired = Arc::new(AtomicBool::new(true));
    let held = Arc::clone(&paired);
    let permission = PhonePermission::told_by(move || held.load(Ordering::SeqCst));
    let request = target();
    let (answer, ()) = tokio::join!(biased; crate::phone_hub::resumes::resume(&state,&request,"phone",&permission),
        async {paired.store(false,Ordering::SeqCst);drop(lock);});
    assert_eq!(answer.unwrap(), ResumeOutcome::Refused);
    assert!(launcher.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_resume_refuses_sign_in_and_stops_and_reports_removal_and_launch_failure() {
    let (_root, _dest, state, launcher) =
        ended("codex", LaunchOutcome::Reject("start_failed")).await;
    let (backend, phone) = hosted(state).await;
    let file = backend
        .hmux_identity
        .discovery_root
        .join("session-coordinator-session.json");
    let source: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for failure in [
        Value::Null,
        json!({"terminal_epoch":target().terminal_epoch,"code":"provider_exited_at_sign_in","occurred_unix_ms":"1000"}),
    ] {
        let mut stopped = source.clone();
        stopped["failure"] = failure;
        fs::write(&file, stopped.to_string()).unwrap();
        assert_eq!(ask(&phone).await, ResumeOutcome::Refused);
    }
    assert!(launcher.requests().is_empty());
    fs::write(&file, source.to_string()).unwrap();
    assert_eq!(ask(&phone).await, ResumeOutcome::Failed);
    assert_eq!(launcher.requests().len(), 1);
    backend.phone_hub.shutdown().await;

    let (_root, _dest, state, launcher) = ended("codex", advanced()).await;
    let (backend, phone) = hosted(state).await;
    let agent = AgentIdV1::new(AGENT).unwrap();
    super::agent_stake_tests::remove(&backend, &agent).await;
    super::agent_stake_tests::finish_stop(&backend, &agent).await;
    assert!(
        crate::agent_runtime_projection::read_locked(&backend, &agent)
            .await
            .unwrap()
            .is_removed()
    );
    assert_eq!(ask(&phone).await, ResumeOutcome::Removed);
    assert!(launcher.requests().is_empty());
    backend.phone_hub.shutdown().await;
}
