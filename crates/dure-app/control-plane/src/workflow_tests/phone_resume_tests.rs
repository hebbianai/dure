use super::phone_hub_chat_tests::hosted;
use super::runtime_native_rehost_tests::ready_hmux_session_json;
use super::*;
use crate::phone_hub::test_support::Phone;
use dure_hub_protocol::catalog::HubCatalogEntry;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::session_resume::{ResumeOutcome, ResumeSession};
use dure_phone_hub::host::THIS_BOX_ID;
use dure_phone_hub::session_resume::SessionResumes as _;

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

fn ended_row() -> Value {
    super::project_move_tests::source_inspection(
        "codex",
        "exited",
        Some(json!({
            "box_id":THIS_BOX_ID,"box_label":"Here","capabilities":[],"last_conversation":true,
            "failure":{"terminal_epoch":target().terminal_epoch,"code":"provider_exited","occurred_unix_ms":"1000"}
        })),
    )
}

async fn offered(state: &Arc<ServiceState>, value: &Value) -> bool {
    let side = crate::phone_hub::test_support::chat_backend(Arc::downgrade(state));
    let mut row: HubCatalogEntry = serde_json::from_value(value.clone()).unwrap();
    tokio::task::spawn_blocking(move || {
        side.offer(&mut [&mut row]);
        row.resume_session
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_resume_requires_one_terminal_binding_with_a_known_conversation() {
    let (_root, _dest, state, _) = ended("codex", advanced()).await;
    let backend = Arc::new(state);
    let mut row = ended_row();
    assert!(offered(&backend, &row).await);
    let (_root, _dest, chat, _) = super::project_move_tests::setup_provider_running(
        vec![],
        "codex",
        AgentInteractionProfileV1::StructuredProtocol,
        None,
        CONVERSATION,
    )
    .await;
    assert!(!offered(&Arc::new(chat), &row).await);
    row["runner_instance"] = json!("other-instance");
    assert!(!offered(&backend, &row).await);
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
    assert!(!offered(&backend, &row).await);
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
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
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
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
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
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
    assert_eq!(ask(&phone).await, ResumeOutcome::Failed { reason: None });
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

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_resume_refuses_a_session_that_does_not_belong_to_the_agent() {
    let (_root, _dest, state, launcher) = ended("codex", advanced()).await;
    let (backend, phone) = hosted(state).await;
    let request = HubRequest::ResumeSessionV1 {
        target: ResumeSession {
            session_id: "unrelated-session".into(),
            ..target()
        },
    };
    assert_eq!(
        phone.ask::<ResumeOutcome>(request).await,
        ResumeOutcome::Refused
    );
    assert!(launcher.requests().is_empty());
    backend.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_resume_another_press_replaces_a_rejected_wake_once() {
    let (_root, _dest, state, launcher) =
        ended("codex", LaunchOutcome::Reject("start_failed")).await;
    launcher.outcomes.lock().unwrap().push_back(advanced());
    let (backend, phone) = hosted(state).await;
    assert_eq!(ask(&phone).await, ResumeOutcome::Failed { reason: None });
    let agent = AgentIdV1::new(AGENT).unwrap();
    let failed = backend
        .store
        .active_agent_runtime_transition(&agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        failed.state,
        dure_app::AgentRuntimeTransitionStateV1::RepairRequired
    );
    assert_eq!(
        ask(&phone).await,
        ResumeOutcome::Failed { reason: None },
        "replay the rejected press"
    );
    assert_eq!(launcher.requests().len(), 1);
    assert!(offered(&backend, &ended_row()).await);
    let mut stale = ended_row();
    stale["terminal_epoch"] = json!("other");
    assert!(!offered(&backend, &stale).await);
    let mismatched = HubRequest::ResumeSessionV1 {
        target: ResumeSession {
            terminal_epoch: "other".into(),
            action_id: "stale".into(),
            ..target()
        },
    };
    assert_eq!(
        phone.ask::<ResumeOutcome>(mismatched).await,
        ResumeOutcome::Refused
    );
    assert_eq!(launcher.requests().len(), 1);
    let retry = HubRequest::ResumeSessionV1 {
        target: ResumeSession {
            action_id: "next".into(),
            ..target()
        },
    };
    assert_eq!(
        phone.ask::<ResumeOutcome>(retry.clone()).await,
        ResumeOutcome::Resumed {
            session_id: NEW.into()
        }
    );
    assert_eq!(
        phone.ask::<ResumeOutcome>(retry).await,
        ResumeOutcome::AlreadyResumed {
            session_id: NEW.into()
        }
    );
    let launches = launcher.requests();
    assert_eq!(launches.len(), 2);
    assert_eq!(
        launches[1].provider_conversation_ref.as_deref(),
        Some(CONVERSATION)
    );
    assert_eq!(launches[0].working_directory, launches[1].working_directory);
    assert_eq!(
        launches[0].provider_arguments,
        launches[1].provider_arguments
    );
    assert!(!offered(&backend, &ended_row()).await);
    backend.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_resume_reports_a_start_under_recovery_as_retryable() {
    let (_root, _dest, state, launcher) =
        ended("codex", LaunchOutcome::Fail("retryable_launch_failed")).await;
    let (backend, phone) = hosted(state).await;
    assert_eq!(ask(&phone).await, ResumeOutcome::Failed { reason: None });
    let active = backend
        .store
        .active_agent_runtime_transition(&AgentIdV1::new(AGENT).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        active.state,
        dure_app::AgentRuntimeTransitionStateV1::SourceStopped
    );
    assert_eq!(ask(&phone).await, ResumeOutcome::Failed { reason: None });
    assert!(!offered(&backend, &ended_row()).await);
    assert_eq!(launcher.requests().len(), 1);
    backend.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_resume_refuses_a_recorded_close_even_if_the_host_reports_a_failure() {
    let (_root, _dest, state, launcher) = ended("codex", advanced()).await;
    let agent = AgentIdV1::new(AGENT).unwrap();
    super::agent_stake_tests::stop_and_keep(&state, &agent).await;
    assert!(matches!(
        crate::agent_runtime_projection::read_locked(&state, &agent)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Closed { .. }
    ));
    let (backend, phone) = hosted(state).await;
    assert!(!offered(&backend, &ended_row()).await);
    assert_eq!(ask(&phone).await, ResumeOutcome::Refused);
    assert!(launcher.requests().is_empty());
    backend.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_resume_keeps_the_account_change_waiting_for_rest() {
    use dure_app::{
        AgentRuntimeAtRestChangeV1, AgentRuntimeAtRestChoiceV1, AgentRuntimeAtRestPickV1,
        AgentRuntimeAtRestPutV1, AgentRuntimeAtRestRowV1, AgentRuntimeAtRestStore,
    };
    let (_root, _dest, state, _) = ended("codex", advanced()).await;
    let agent = AgentIdV1::new(AGENT).unwrap();
    let now = now_ms().unwrap();
    let pending = state
        .store
        .put_agent_runtime_at_rest_change(&AgentRuntimeAtRestPutV1 {
            change: AgentRuntimeAtRestChangeV1 {
                agent_id: agent.clone(),
                change_id: dure_app::agent_runtime_at_rest_change_id("waiting"),
                asked_revision: 1,
                choice: AgentRuntimeAtRestChoiceV1 {
                    account: Some(AgentRuntimeAtRestPickV1 { id: None }),
                    ..Default::default()
                },
                shares_conversations: false,
                goes_on_from: None,
                asked_at_ms: now,
                deadline_ms: now + 60000,
                cause: None,
                tries: 0,
            },
            replaces: None,
            fingerprint: "waiting".into(),
            reason_code: "agent_busy".into(),
        })
        .await
        .unwrap();
    let (backend, phone) = hosted(state).await;
    assert_eq!(
        ask(&phone).await,
        ResumeOutcome::Resumed {
            session_id: NEW.into()
        }
    );
    assert_eq!(
        backend
            .store
            .agent_runtime_at_rest_row(&agent)
            .await
            .unwrap(),
        Some(AgentRuntimeAtRestRowV1::Change(pending))
    );
    assert_eq!(
        backend
            .store
            .agent_checkpoint_binding_authority(&agent)
            .await
            .unwrap()
            .unwrap()
            .binding
            .credential_reference_id
            .as_deref(),
        Some("move-account")
    );
    backend.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_resume_one_owner_lookup_for_a_hundred_ended_sessions() {
    use crate::phone_hub::resumes::LOOKUPS;
    let (_root, _dest, state, _) = ended("codex", advanced()).await;
    let state = Arc::new(state);
    let side = crate::phone_hub::test_support::chat_backend(Arc::downgrade(&state));
    let mut rows: Vec<HubCatalogEntry> = (0..100)
        .map(|n| {
            let mut row = ended_row();
            if n != 0 {
                row["session_id"] = json!(format!("unbound-{n}"));
            }
            serde_json::from_value(row).unwrap()
        })
        .collect();
    tokio::task::spawn_blocking(move || {
        LOOKUPS.set(0);
        side.offer(&mut rows.iter_mut().collect::<Vec<_>>());
        assert_eq!(LOOKUPS.get(), 1);
        assert!(rows[0].resume_session);
        assert!(rows[1..].iter().all(|row| !row.resume_session));
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_resume_a_slow_lookup_leaves_the_flag_for_the_next_list() {
    use crate::phone_hub::resumes::{LOOKUP_DELAY, OFFER_BUDGET};
    use std::time::Duration;
    let (_root, _dest, state, _) = ended("codex", advanced()).await;
    let state = Arc::new(state);
    let side = crate::phone_hub::test_support::chat_backend(Arc::downgrade(&state));
    tokio::task::spawn_blocking(move || {
        let mut row: HubCatalogEntry = serde_json::from_value(ended_row()).unwrap();
        LOOKUP_DELAY.set(OFFER_BUDGET + Duration::from_millis(100));
        side.offer(&mut [&mut row]);
        LOOKUP_DELAY.set(Duration::ZERO);
        assert!(row.last_conversation);
        assert!(!row.resume_session);
        side.offer(&mut [&mut row]);
        assert!(row.resume_session);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_resume_test_budget_allows_a_lookup_longer_than_fifty_ms() {
    use crate::phone_hub::resumes::LOOKUP_DELAY;
    use std::time::Duration;
    let (_root, _dest, state, _) = ended("codex", advanced()).await;
    let state = Arc::new(state);
    let side = crate::phone_hub::test_support::chat_backend(Arc::downgrade(&state));
    tokio::task::spawn_blocking(move || {
        let mut row: HubCatalogEntry = serde_json::from_value(ended_row()).unwrap();
        LOOKUP_DELAY.set(Duration::from_millis(100));
        side.offer(&mut [&mut row]);
        LOOKUP_DELAY.set(Duration::ZERO);
        assert!(row.resume_session);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_resume_slow_store_gives_each_row_a_turn_on_successive_lists() {
    use crate::phone_hub::resumes::STALL_AFTER_FIRST;
    let (_root, _dest, state, _) = ended("codex", advanced()).await;
    let first = AgentIdV1::new(AGENT).unwrap();
    let store = &state.store;
    let mut agent = store.agent(&first).await.unwrap().unwrap();
    agent.agent_id = AgentIdV1::new("other-agent").unwrap();
    agent.display_name = "Other".into();
    store.upsert_agent(&agent).await.unwrap();
    let mut binding = store
        .agent_checkpoint_binding_authority(&first)
        .await
        .unwrap()
        .unwrap();
    binding.binding.agent_id = agent.agent_id.clone();
    binding.binding.session_id = "other-session".into();
    binding.binding.provider_conversation_id = Some("other-conversation".into());
    store
        .upsert_agent_checkpoint_binding_authority(&binding)
        .await
        .unwrap();
    let mut selection = store
        .agent_runtime_selection(&first)
        .await
        .unwrap()
        .unwrap();
    selection.agent_id = agent.agent_id;
    store
        .initialize_agent_runtime_selection(&selection)
        .await
        .unwrap();

    let state = Arc::new(state);
    let side = crate::phone_hub::test_support::chat_backend(Arc::downgrade(&state));
    tokio::task::spawn_blocking(move || {
        let read = || {
            let mut a: HubCatalogEntry = serde_json::from_value(ended_row()).unwrap();
            let mut b: HubCatalogEntry = serde_json::from_value(ended_row()).unwrap();
            b.session_id = "other-session".into();
            side.offer(&mut [&mut a, &mut b]);
            [a.resume_session, b.resume_session]
        };
        STALL_AFTER_FIRST.set(true);
        let lists = [read(), read()];
        STALL_AFTER_FIRST.set(false);
        assert_eq!(lists, [[true, false], [false, true]]);
        assert_eq!(read(), [true, true]);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_resume_sends_only_an_actionable_reason_for_a_failed_start() {
    for (launch, reason) in [
        (
            LaunchOutcome::Reject("managed_provider_credential_unavailable"),
            Some("account_unavailable"),
        ),
        (
            LaunchOutcome::Fail("provider_credential_profile_stale_generation"),
            Some("account_unavailable"),
        ),
        (
            LaunchOutcome::Reject("agent_runtime_workspace_unavailable"),
            Some("folder_gone"),
        ),
        (
            LaunchOutcome::Fail("agent_runtime_workspace_unavailable:/private/work"),
            Some("folder_gone"),
        ),
        (LaunchOutcome::Fail("unrelated:private-account"), None),
    ] {
        let (_root, _dest, state, _) = ended("codex", launch).await;
        let (backend, phone) = hosted(state).await;
        let answer: Value = phone
            .ask(HubRequest::ResumeSessionV1 { target: target() })
            .await;
        let mut expected = json!({"hub_session_resume_version":1,"outcome":"failed"});
        if let Some(reason) = reason {
            expected["reason"] = json!(reason);
        }
        assert_eq!(answer, expected);
        backend.phone_hub.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_resume_missing_profile_reports_an_unavailable_account_before_launch() {
    let (root, _dest, state, launcher) = ended("codex", advanced()).await;
    fs::rename(
        root.path().join("accounts/codex-move"),
        root.path().join("retired-profile"),
    )
    .unwrap();
    let (backend, phone) = hosted(state).await;
    let answer: Value = phone
        .ask(HubRequest::ResumeSessionV1 { target: target() })
        .await;
    assert_eq!(
        answer,
        json!({"hub_session_resume_version":1,"outcome":"failed","reason":"account_unavailable"})
    );
    assert!(launcher.requests().is_empty());
    backend.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn phone_resume_reports_the_second_rejection_on_a_new_press() {
    let (_root, _dest, state, launcher) = ended(
        "codex",
        LaunchOutcome::Reject("provider_credential_profile_unavailable"),
    )
    .await;
    launcher
        .outcomes
        .lock()
        .unwrap()
        .push_back(LaunchOutcome::Reject("agent_runtime_workspace_unavailable"));
    let (backend, phone) = hosted(state).await;
    for (press, reason) in [("first", "account_unavailable"), ("second", "folder_gone")] {
        let answer: Value = phone
            .ask(HubRequest::ResumeSessionV1 {
                target: ResumeSession {
                    action_id: press.into(),
                    ..target()
                },
            })
            .await;
        assert_eq!(
            answer,
            json!({"hub_session_resume_version":1,"outcome":"failed","reason":reason})
        );
    }
    assert_eq!(launcher.requests().len(), 2);
    backend.phone_hub.shutdown().await;
}
