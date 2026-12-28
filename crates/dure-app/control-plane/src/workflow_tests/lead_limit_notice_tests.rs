use super::child_result_delivery_tests::{
    BusyLead, chat_agent, report_child, spawn_registered_child,
};
use super::*;
use crate::account_usage::lead_notices;
use dure_app::{
    AgentRecoveryStore as _, AgentTimelineLifecycleStateV1, ProviderRecoveryPolicyPutV1,
    ProviderRecoveryStore as _,
};

fn reading(state: &ServiceState, now: i64, used: f64, reset: i64, week: f64) {
    fs::write(
        state.home.join("codex-usage-snapshots.json"),
        json!({"schemaVersion": 1, "snapshots": [{
            "credentialId": null, "capturedAt": now, "attemptedAt": now, "error": null,
            "rateLimits": [{"limitId": "codex", "usedPercent": used, "resetsAt": reset,
                "usedPercentWeekly": week, "weeklyResetsAt": now + 604800}]
        }]})
        .to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn a_lead_hears_once_per_current_window_across_restarts() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let lead = BusyLead::start(&state, &["worker-one", "worker-two"]).await;
    let now = now_ms().unwrap() / 1000;
    let reset = now + 3600;
    for (used, at) in [(79.99, reset), (85.0, now)] {
        reading(&state, now, used, at, 30.0);
        lead_notices::check(&state, now * 1000).await;
        assert!(lead.provider.steered().is_empty());
    }
    reading(&state, now, 80.0, reset, 30.0);
    lead_notices::check(&state, now * 1000).await;
    let messages = lead.provider.steered();
    assert_eq!(messages.len(), 1, "{messages:?}");
    for fact in [
        "codex",
        "default",
        "5-hour",
        "80%",
        &utc_minute(reset * 1000),
        "worker-one",
        "worker-two",
        "Automatic recovery will not move",
    ] {
        assert!(messages[0].contains(fact), "{fact} missing in {messages:?}");
    }
    reading(&state, now, 92.0, reset, 30.0);
    lead_notices::check(&state, now * 1000).await;
    let (reopened, _) = reopen_fixture_service_state(&state, &state.descriptor.database_path).await;
    reopened
        .agent_conversation_runtimes
        .register(lead.lead.binding.clone(), lead.provider.clone())
        .unwrap();
    lead_notices::check(&reopened, now * 1000).await;
    assert_eq!(lead.provider.steered(), messages);

    reading(&reopened, now, 92.0, reset, 89.0);
    lead_notices::check(&reopened, now * 1000).await;
    let messages = lead.provider.steered();
    assert_eq!(messages.len(), 2);
    assert!(messages[1].contains("weekly") && messages[1].contains("89%"));
    reading(&reopened, reset, 81.0, reset + 3600, 25.0);
    lead_notices::check(&reopened, reset * 1000).await;
    let messages = lead.provider.steered();
    assert_eq!(messages.len(), 3);
    assert!(messages[2].contains("5-hour") && messages[2].contains("81%"));
}

#[tokio::test]
async fn small_reset_time_jitter_does_not_warn_twice_but_a_later_week_does() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let lead = BusyLead::start(&state, &["worker-one"]).await;
    let now = now_ms().unwrap() / 1000;
    let reset = now + 7 * 24 * 3600;
    let weekly_snapshot = |at: i64, weekly_reset: i64| {
        fs::write(
            state.home.join("codex-usage-snapshots.json"),
            json!({"schemaVersion": 1, "snapshots": [{
                "credentialId": null, "capturedAt": at, "attemptedAt": at, "error": null,
                "rateLimits": [{"limitId": "codex", "usedPercent": 20.0, "resetsAt": at + 3600,
                    "usedPercentWeekly": 85.0, "weeklyResetsAt": weekly_reset}]
            }]})
            .to_string(),
        )
        .unwrap();
    };
    for weekly_reset in [reset, reset + 1, reset] {
        weekly_snapshot(now, weekly_reset);
        lead_notices::check(&state, now * 1000).await;
    }
    assert_eq!(lead.provider.steered().len(), 1);

    let next_week = reset + 7 * 24 * 3600;
    weekly_snapshot(now, next_week);
    lead_notices::check(&state, now * 1000).await;
    assert_eq!(lead.provider.steered().len(), 2);
}

async fn backup(state: &ServiceState) -> dure_app::ProviderRecoveryAccountV1 {
    register_spare(state, "codex", "plus").await
}

async fn register_spare(
    state: &ServiceState,
    provider: &str,
    plan: &str,
) -> dure_app::ProviderRecoveryAccountV1 {
    let accounts = state.home.join("accounts");
    let folder = format!("{provider}-spare");
    let directory = accounts.join(&folder);
    fs::create_dir_all(&directory).unwrap();
    for path in [accounts, directory] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: provider.into(),
                reference_id: "spare".into(),
                profile_directory_name: folder.clone(),
            },
        )
        .await
        .unwrap();
    write_provider_login(&state.home, provider, None, "personal-source", plan);
    write_provider_login(&state.home, provider, Some(&folder), "personal-spare", plan);
    dure_app::ProviderRecoveryAccountV1 {
        profile,
        name: "Studio".into(),
    }
}

fn both_logins(state: &ServiceState, now: i64, spare: f64) {
    let snapshot = |id: Option<&str>, used: f64| {
        json!({
            "credentialId": id, "capturedAt": now, "attemptedAt": now, "error": null,
            "rateLimits": [{"limitId":"codex", "usedPercent": used, "resetsAt": now + 3600}]
        })
    };
    fs::write(
        state.home.join("codex-usage-snapshots.json"),
        json!({"schemaVersion":1, "snapshots":[snapshot(None, 85.0), snapshot(Some("spare"), spare)]}).to_string(),
    ).unwrap();
}

async fn enable(state: &ServiceState, account: dure_app::ProviderRecoveryAccountV1) {
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: account.profile.provider_id.clone(),
                expected_revision: 0,
                idempotency_key: "automatic".into(),
                enabled: true,
                accounts: vec![account],
                continue_after_reset: true,
                groups: vec![],
                go_on_with: None,
                terminals_go_on_with: None,
            },
            1,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn only_children_recovery_cannot_move_are_named() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let lead = BusyLead::start(&state, &["movable", "pinned"]).await;
    enable(&state, backup(&state).await).await;
    let now = now_ms().unwrap() / 1000;
    both_logins(&state, now, 42.0);
    lead_notices::check(&state, now * 1000).await;
    assert!(lead.provider.steered().is_empty());
    state
        .store
        .put_agent_recovery_pin(&lead.runs[1].plan.agent_id, true, now * 1000)
        .await
        .unwrap();
    lead_notices::check(&state, now * 1000).await;
    let messages = lead.provider.steered();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("pinned") && !messages[0].contains("movable"));
}

#[tokio::test]
async fn a_full_backup_protects_nobody_even_with_continuation_after_reset() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let lead = BusyLead::start(&state, &["worker"]).await;
    enable(&state, backup(&state).await).await;
    let now = now_ms().unwrap() / 1000;
    both_logins(&state, now, 100.0);
    lead_notices::check(&state, now * 1000).await;
    assert_eq!(lead.provider.steered().len(), 1);
}

#[tokio::test]
async fn each_live_lead_hears_only_its_own_live_children_on_the_login() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 5]).await;
    let first = BusyLead::start(&state, &["alpha-worker", "finished-worker"]).await;
    report_child(
        &state,
        &first.children[1],
        "exited",
        "waiting",
        ("none", None),
        "1",
    );
    let spare = backup(&state).await;
    let mut providers = Vec::new();
    for (lead, name) in [
        ("beta", "beta-worker"),
        ("other", "spare-worker"),
        ("ended", "orphan-worker"),
    ] {
        let (mut chat, provider) = chat_agent(
            &state,
            lead,
            lead,
            &format!("{lead}-thread"),
            &format!("{lead}-chat"),
        )
        .await;
        let mut fields =
            json!({"parentAgent":{"agentId":lead}, "agentName":name,"idempotencyKey":name});
        if lead == "other" {
            fields["executionProfile"] = json!(spare.execution_profile());
        }
        let run = spawn_registered_child(&state, fields).await;
        let child = state
            .store
            .agent_checkpoint_binding_authority(&run.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        report_child(&state, &child, "ready", "working", ("none", None), "0");
        let event = if lead == "ended" {
            chat.session_ended("exit", json!({"code":0, "signal":null}))
        } else {
            chat.lifecycle("working", AgentTimelineLifecycleStateV1::TurnStarted)
        };
        chat.commit(&state, vec![event]).await;
        providers.push(provider);
    }
    let now = now_ms().unwrap() / 1000;
    both_logins(&state, now, 20.0);
    lead_notices::check(&state, now * 1000).await;
    lead_notices::check(&state, now * 1000).await;
    for (provider, name, other) in [
        (&first.provider, "alpha-worker", "beta-worker"),
        (&providers[0], "beta-worker", "alpha-worker"),
    ] {
        let messages = provider.steered();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].contains(name));
        for absent in [other, "finished-worker", "spare-worker", "orphan-worker"] {
            assert!(!messages[0].contains(absent), "{messages:?}");
        }
    }
    for provider in &providers[1..] {
        assert!(provider.inputs().is_empty() && provider.steered().is_empty());
    }

    let receipts: BTreeMap<String, i64> =
        serde_json::from_slice(&fs::read(state.home.join("lead-limit-notices.json")).unwrap())
            .unwrap();
    assert_eq!(receipts.len(), 2, "no queued notice for the ended lead");

    enable(&state, spare).await;
    both_logins(&state, now, 91.0);
    lead_notices::check(&state, now * 1000).await;
    let named = providers[1].steered();
    assert_eq!(named.len(), 1);
    assert!(named[0].contains("Studio") && named[0].contains("spare-worker"));
    assert!(!named[0].contains("personal-spare") && !named[0].contains("alpha-worker"));
}

#[tokio::test]
async fn a_session_parent_gets_one_inbox_wake_and_a_private_receipt() {
    use super::child_result_delivery_tests::{
        EARLIER_SESSION, PARENT_WORKSPACE, coordinator_moved_session, spawn_child_linked_to,
    };

    let (_root, state, _, prompts) = fixture(vec![LaunchOutcome::Succeed]).await;
    coordinator_moved_session(&state).await;
    prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({"parent":{"sessionId":EARLIER_SESSION, "workspaceId":PARENT_WORKSPACE}}),
    )
    .await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "working", ("none", None), "0");
    let path = state.home.join("lead-limit-notices.json");
    fs::write(&path, "{damaged").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let now = now_ms().unwrap() / 1000;
    reading(&state, now, 90.0, now + 3600, 30.0);
    lead_notices::check(&state, now * 1000).await;
    lead_notices::check(&state, now * 1000).await;
    assert_eq!(prompts.requests().len(), 1);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let ids: BTreeMap<String, i64> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(ids.len(), 1);
    assert!(
        ids.keys()
            .all(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    );
}

#[tokio::test]
async fn a_claude_backup_without_a_stored_login_does_not_silence_the_warning() {
    use super::child_result_delivery_tests::{report_claude_child, spawn_child_linked_to};

    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (mut lead, provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude", "/bin/sh", false,
    ));
    let (run, _repository) = spawn_child_linked_to(
        &state,
        json!({"parentAgent":{"agentId":lead.binding.agent_id}, "providerId":"claude"}),
    )
    .await;
    let child = state
        .store
        .agent_checkpoint_binding_authority(&run.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_claude_child(&state, &child, "3", ("none", None), "0");
    lead.commit(
        &state,
        vec![lead.lifecycle("working", AgentTimelineLifecycleStateV1::TurnStarted)],
    )
    .await;
    enable(&state, register_spare(&state, "claude", "claude_max").await).await;
    let now = now_ms().unwrap() / 1000;
    let snapshot = |id: Option<&str>, used: f64| {
        json!({"credentialId":id, "capturedAt":now, "attemptedAt":now, "error":null,
            "windows":[{"id":"window","kind":"weekly","usedPercent":used,"resetsAt":now+3600}]})
    };
    fs::write(
        state.home.join("claude-usage-snapshots.json"),
        json!({"schemaVersion":1,"snapshots":[snapshot(None, 85.0),snapshot(Some("spare"), 20.0)]})
            .to_string(),
    )
    .unwrap();
    lead_notices::check(&state, now * 1000).await;
    let messages = provider.steered();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("claude") && messages[0].contains("85%"));
}

#[tokio::test]
async fn a_session_only_lead_hears_its_warning_once() {
    check_session_lead(false).await;
}

#[tokio::test]
async fn an_unmanaged_lead_hears_the_warning_in_its_recorded_session() {
    check_session_lead(true).await;
}

async fn check_session_lead(with_agent: bool) {
    use super::child_result_delivery_tests::{
        PARENT_SESSION, PARENT_WORKSPACE, spawn_child_linked_to,
    };

    let (_root, state, _, prompts) = fixture(vec![LaunchOutcome::Succeed]).await;
    prepare_exact_session_run(&state).await;
    let mut fields = json!({"parent":{"sessionId":PARENT_SESSION,"workspaceId":PARENT_WORKSPACE}});
    if with_agent {
        fields["parentAgent"] = json!({"agentId":"coordinator-1"});
    } else {
        // Two agents have run in the session, so it names no single lead.
        // Only the current generation can receive the inbox wake.
        let mut earlier = state
            .store
            .agent_checkpoint_binding_authority(&AgentIdV1::new("coordinator-1").unwrap())
            .await
            .unwrap()
            .unwrap();
        earlier.binding.agent_id = known_agent(&state, "previous-lead", "previous-project").await;
        earlier.terminal_epoch = "previous-terminal".into();
        state
            .store
            .upsert_agent_checkpoint_binding_authority(&earlier)
            .await
            .unwrap();
    }
    let (run, _repository) = spawn_child_linked_to(&state, fields).await;
    if !with_agent {
        assert!(run.plan.request.parent_agent.is_none());
        let session = run.plan.request.parent.as_ref().unwrap();
        assert_eq!(
            crate::agent_spawn_parents::session_lead(&state.store, session, &run.plan.agent_id)
                .await
                .unwrap(),
            None
        );
    }
    let child = state
        .store
        .agent_checkpoint_binding_authority(&run.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &child, "ready", "working", ("none", None), "0");
    let now = now_ms().unwrap() / 1000;
    reading(&state, now, 80.0, now + 3600, 0.0);
    lead_notices::check(&state, now * 1000).await;
    lead_notices::check(&state, now * 1000).await;
    let wakes = prompts.requests();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].session.session_id, PARENT_SESSION);
    assert!(wakes[0].handoff.starts_with("Dure inbox message: "));
}

#[tokio::test]
async fn a_resetless_five_hour_limit_can_warn_again_after_five_hours() {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let lead = BusyLead::start(&state, &["zulu", "alpha"]).await;
    let now = now_ms().unwrap() / 1000;
    let five_hours = 5 * 60 * 60;
    for (elapsed, expected) in [(0, 1), (five_hours - 1, 1), (five_hours, 2)] {
        let at = now + elapsed;
        fs::write(
            state.home.join("codex-usage-snapshots.json"),
            json!({"schemaVersion":1,"snapshots":[{
                "credentialId":null, "capturedAt":at, "attemptedAt":at, "error":null,
                "rateLimits":[{"limitId":"codex", "usedPercent":81.0, "resetsAt":null}]
            }]})
            .to_string(),
        )
        .unwrap();
        lead_notices::check(&state, at * 1000).await;
        let messages = lead.provider.steered();
        assert_eq!(messages.len(), expected, "after {elapsed}s");
        assert!(messages.last().unwrap().contains("\"alpha\", \"zulu\""));
    }
}

#[test]
fn the_notice_bounds_the_list_and_does_not_expose_login_identifiers() {
    use crate::child_result_delivery::ChildParent;
    use dure_app::{AgentExecutionProfileV1, ProviderIdV1};
    use dure_provider_profile::login_usage::UsageWindowV1;
    let lead = ChildParent::Agent {
        agent_id: dure_app::AgentIdV1::new("lead").unwrap(),
        session: None,
    };
    let mut notice = lead_notices::Notice {
        lead: lead.clone(),
        provider: ProviderIdV1::new("codex").unwrap(),
        login: AgentExecutionProfileV1::CredentialReference {
            reference_id: "internal-reference".into(),
            credential_generation: Some("internal-generation".into()),
        },
        kind: "weekly",
        scope: Some("Gemini Models".into()),
        window: UsageWindowV1 {
            used_percent: 81.5,
            captured_at_ms: 1,
            resets_at_ms: None,
        },
        children: (1..=10).map(|i| format!("worker-{i}")).collect(),
    };
    notice.include(&lead, "worker-2");
    assert_eq!(notice.children.len(), 10);
    let body = notice
        .message("notice", Some("internal-reference".into()))
        .markdown;
    assert!(body.contains("81.5%") && body.contains("weekly limit for Gemini Models"));
    assert!(body.contains("worker-8") && body.contains("and 2 more"));
    assert!(!body.contains("worker-9") && !body.contains("resets at"));
    assert!(!body.contains("internal-"));
}

#[test]
fn the_threshold_is_per_current_window_and_selected_model() {
    use crate::provider_login_observation::ProviderLoginObservationV1;
    use dure_provider_profile::login_usage::{
        GroupUsageWindowV1, ModelUsageWindowV1, UsageWindowV1,
    };
    let window = UsageWindowV1 {
        used_percent: 80.0,
        captured_at_ms: 1,
        resets_at_ms: Some(10),
    };
    let mut login = ProviderLoginObservationV1::default();
    login.usage.five_hour = Some(UsageWindowV1 {
        used_percent: 79.99,
        ..window
    });
    login.usage.weekly = Some(window);
    login.usage.group_windows.push(GroupUsageWindowV1 {
        group: "Gemini Models".into(),
        window: "weekly".into(),
        usage: window,
    });
    login.usage.model_weekly.push(ModelUsageWindowV1 {
        model: "Fable".into(),
        window,
    });
    let gemini = Some("gemini-4-neon");
    assert_eq!(
        lead_notices::warning_windows(&login, gemini, 2).collect::<Vec<_>>(),
        [
            ("weekly", None, window),
            ("weekly", Some(("group", "Gemini Models")), window)
        ]
    );
    assert_eq!(
        lead_notices::warning_windows(&login, Some("fable"), 2).last(),
        Some(("weekly", Some(("model", "Fable")), window))
    );
    assert_eq!(lead_notices::warning_windows(&login, None, 2).count(), 1);
    assert_eq!(lead_notices::warning_windows(&login, gemini, 10).count(), 0);
    login.usage.weekly = Some(UsageWindowV1 {
        resets_at_ms: None,
        ..window
    });
    assert_eq!(lead_notices::warning_windows(&login, None, 10).count(), 1);
    login.pay_by_use = true;
    assert_eq!(lead_notices::warning_windows(&login, gemini, 2).count(), 0);
    login.pay_by_use = false;
    login.usage.paid_usage = true;
    assert_eq!(lead_notices::warning_windows(&login, gemini, 2).count(), 0);
}
