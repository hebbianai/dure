use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::{Duration, timeout};

use super::*;
use crate::agent_change_feed::AgentChangeEvent;
use crate::phone_hub::test_support::{Phone, operation, relay, wait_registered};

/// One request over the backend wire, as a client sends it.
async fn request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["agent_mute.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

async fn set(
    state: &ServiceState,
    agent: &str,
    muted: bool,
) -> Result<Value, BackendDispatchError> {
    let body = json!({ "schemaVersion": 1, "agentId": agent, "muted": muted });
    request(state, "agent_mute.set", body).await
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn named(agent: &str) -> AgentChangeEvent {
    AgentChangeEvent::Changed(vec![AgentIdV1::new(agent).unwrap()])
}

/// What one client sets, every other hears of and reads (#2247).
#[tokio::test]
async fn a_mute_is_kept_read_back_and_announced_only_when_it_changes() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b", "agent-c"] {
        known_agent(&state, agent, "project-one").await;
    }
    let mut changes = state.agent_mutes.feed();

    assert_eq!(
        set(&state, "agent-a", true).await.unwrap(),
        json!({
            "schemaVersion": 1,
            "mute": { "agentId": "agent-a", "muted": true },
            "changed": true,
        })
    );
    assert_eq!(changes.next().await.unwrap(), named("agent-a"));
    let repeated = set(&state, "agent-a", true).await.unwrap();
    assert_eq!(repeated["changed"], false);
    set(&state, "agent-b", true).await.unwrap();
    // The repeated one announced nothing: the next event is agent-b's.
    assert_eq!(changes.next().await.unwrap(), named("agent-b"));
    set(&state, "agent-b", false).await.unwrap();

    let body =
        json!({ "schemaVersion": 1, "agentIds": ["agent-b", "agent-a", "agent-c", "agent-a"] });
    assert_eq!(
        request(&state, "agent_mute.list", body).await.unwrap(),
        json!({
            "schemaVersion": 1,
            // One that was lifted is named too; one nobody set is not.
            "mutes": [
                { "agentId": "agent-a", "muted": true },
                { "agentId": "agent-b", "muted": false },
            ],
        })
    );
}

/// What a client kept from before counts where nobody has set it, and answers
/// with what holds here otherwise. Others hear only of the one that counted.
#[tokio::test]
async fn an_initial_mute_gives_way_to_one_set_here() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["agent-a", "agent-b"] {
        known_agent(&state, agent, "project-one").await;
    }
    set(&state, "agent-a", false).await.unwrap();
    let mut changes = state.agent_mutes.feed();
    for (agent, counts) in [("agent-a", false), ("agent-b", true)] {
        let body = json!({ "schemaVersion": 1, "agentId": agent, "muted": true, "initial": true });
        assert_eq!(
            request(&state, "agent_mute.set", body).await.unwrap(),
            json!({
                "schemaVersion": 1,
                "mute": { "agentId": agent, "muted": counts },
                "changed": counts,
            })
        );
    }
    assert_eq!(changes.next().await.unwrap(), named("agent-b"));
}

/// A phone or a window stops waiting while the store is busy, and the store
/// takes the write after that. The others hear of it all the same: asking again
/// finds nothing to change, so nobody else would tell them.
#[tokio::test]
async fn a_mute_whose_caller_left_is_still_announced() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let agent_id = known_agent(&state, "agent-a", "project-one").await;
    let mut changes = state.agent_mutes.feed();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let busy = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let mute = dure_app::AgentMuteV1 {
        agent_id: agent_id.clone(),
        muted: true,
    };
    timeout(
        Duration::from_millis(50),
        state.agent_mutes.set(mute.clone(), false),
    )
    .await
    .expect_err("the store is busy");
    busy.rollback().await.unwrap();

    let heard = timeout(Duration::from_secs(10), changes.next()).await;
    assert_eq!(heard.expect("announced").unwrap(), named("agent-a"));
    let held = state.store.agent_mutes_of(&[agent_id]).await.unwrap();
    assert_eq!(held, [mute]);
    assert_eq!(state.agent_mutes.held("agent-a"), Some(true), "the hub too");
}

/// The whole way over the backend's socket, as the app and the CLI take it.
#[tokio::test]
async fn a_subscriber_hears_of_a_mute_over_its_connection() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    let state = Arc::new(state);
    let request = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": BACKEND_REQUEST_KIND,
        "requestId": "mutes",
        "operation": "agent_mute.changes.subscribe",
        "expected": {
            "backendId": state.descriptor.backend_id,
            "generation": state.descriptor.generation,
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": ["agent_mute.v1", "backend.connection.persistent"]
        },
        "body": { "schemaVersion": 1 },
        "connection": { "mode": "persistent_v1" }
    });
    let (client, server) = crate::fixture_stream::pair().await;
    let served = tokio::spawn(handle_connection(Arc::clone(&state), server.into()));
    let mut client = BufReader::new(client);
    let source = format!("{request}\n");
    client.get_mut().write_all(source.as_bytes()).await.unwrap();
    let mut accepted = String::new();
    client.read_line(&mut accepted).await.unwrap();
    assert!(accepted.contains("\"mutes\""), "{accepted}");

    set(&state, "agent-a", true).await.unwrap();
    let mut event = String::new();
    timeout(Duration::from_secs(10), client.read_line(&mut event))
        .await
        .expect("it hears of the change")
        .unwrap();
    assert!(
        event.contains("agent_mute.changes") && event.contains("agent-a"),
        "{event}"
    );
    drop(client);
    served.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_unknown_agent_or_a_bad_request_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-a", "project-one").await;
    assert_eq!(
        refused(set(&state, "agent-unknown", true).await),
        "agent_mute_agent_not_found"
    );
    // One named twice counts once.
    let mut repeated = vec!["agent-a"; crate::agent_mute::MAX_AGENTS + 1];
    repeated.push("agent-unknown");
    let body = json!({ "schemaVersion": 1, "agentIds": repeated });
    let none = request(&state, "agent_mute.list", body).await.unwrap();
    assert_eq!(none["mutes"], json!([]));
    let too_many: Vec<String> = (0..=crate::agent_mute::MAX_AGENTS)
        .map(|index| format!("agent-{index}"))
        .collect();
    for (operation, body) in [
        (
            "agent_mute.set",
            json!({ "schemaVersion": 2, "agentId": "agent-a", "muted": true }),
        ),
        (
            "agent_mute.set",
            json!({ "schemaVersion": 1, "agentId": "agent-a" }),
        ),
        (
            "agent_mute.list",
            json!({ "schemaVersion": 1, "agentIds": [] }),
        ),
        (
            "agent_mute.list",
            json!({ "schemaVersion": 1, "agentIds": too_many }),
        ),
    ] {
        assert_eq!(
            refused(request(&state, operation, body.clone()).await),
            "agent_mute_request_invalid",
            "{operation} {body}"
        );
    }
}

/// A phone mutes this backend's own agent through a full Host's own hub, which
/// no app is the screen of. The row offers it and says what holds, every computer
/// hears of it, and the hub keeps that agent's alerts and messages quiet, until
/// somebody lifts it anywhere.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "a computer's own hub isn't turned on there yet (#1954)"
)]
async fn a_phone_mutes_an_agent_through_the_hub_with_no_app() {
    use crate::phone_hub::notices::{PhoneNotice, PhonePart, Sender};
    use dure_hub_protocol::agent_setting::{AgentSetting, HubAgentSettingResult};
    use dure_hub_protocol::catalog::SessionPresentation;
    use dure_hub_protocol::hello::HubRequest;
    use dure_phone_hub::layout::{SessionPlacement, SidebarLayout};

    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (chat, _provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    let agent_id = chat.binding.agent_id.clone();
    let agent = agent_id.as_str();
    // Muted before this hub began, so it has to ask the store.
    let muted = |muted| dure_app::AgentMuteV1 {
        agent_id: agent_id.clone(),
        muted,
    };
    state
        .store
        .set_agent_mute(&muted(true), false)
        .await
        .unwrap();
    let mut state = state;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    let hub = async |name: &str, mut body: Value| {
        body["schemaVersion"] = json!(1);
        operation(&state.phone_hub, name, body).await
    };
    let on = json!({ "relayEndpoint": relay(), "host": true });
    hub("phone_hub.enable", on).await;
    let rules = json!({ "managedAgentDone": true, "agentMessages": true });
    hub("phone_hub.alert_rules", rules).await;
    wait_registered(&state.phone_hub).await;
    let code = hub("phone_hub.draw_code", json!({ "label": "Phone" })).await;
    let phone = Phone::redeeming(&code, "Pixel").await.unwrap();
    let mut changes = state.agent_mutes.feed();
    let row = async || {
        let listed = phone.catalog().await.chat_sessions.remove(0);
        let presentation = listed
            .presentation
            .expect("the row says whether it is muted");
        assert_eq!(presentation.agent_settings, ["notifications_muted"]);
        presentation.notifications_muted
    };
    let notice = || {
        state.phone_hub.notice_to_phones(PhoneNotice {
            id: "notice-1",
            text: Some("Done"),
            summary_count: None,
            limit_count: None,
            limit_facts: None,
            server: None,
            key: Some(agent),
            sender: Some(&Sender {
                agent_id: agent_id.clone(),
                key: agent.to_owned(),
                name: "Builder".into(),
                project: None,
                provider: None,
                workspace_id: None,
            }),
            told_by_host: &[],
            unless_read: None,
            answer_finished_at_ms: None,
        })
    };
    // What a sidebar last said of it is nothing beside what the backend holds.
    let kept = state.phone_hub.kept_layout().await.unwrap();
    let sidebar_says = |muted| {
        let seat = SessionPlacement {
            desktop: "Workspace".into(),
            project: "dure".into(),
            title: "Builder".into(),
            order: 0,
            branch: None,
            presentation: Some(SessionPresentation {
                agent_id: Some(agent.to_owned()),
                notifications_muted: Some(muted),
                ..SessionPresentation::default()
            }),
        };
        kept.publish(SidebarLayout {
            placements: [(agent.to_owned(), seat)].into(),
            desktop_order: vec!["Workspace".into()],
            ..SidebarLayout::default()
        });
    };
    sidebar_says(false);
    assert_eq!(row().await, Some(true));
    assert!(state.phone_hub.keeps_quiet(agent, agent));
    assert_eq!(notice(), PhonePart::NotSent("muted"));
    sidebar_says(true);

    let set_on_the_phone = async |muted| -> HubAgentSettingResult {
        phone
            .ask(HubRequest::SetAgentSettingV1 {
                agent_id: agent.to_owned(),
                setting: AgentSetting::NotificationsMuted { muted },
            })
            .await
    };
    // Nothing is set for a phone that was removed as it asked.
    state.phone_hub.permit_nothing(true).await;
    let removed = set_on_the_phone(false).await;
    assert!(!removed.applied, "{removed:?}");
    state.phone_hub.permit_nothing(false).await;
    assert_eq!(row().await, Some(true));
    assert_eq!(
        state.store.agent_mutes().await.unwrap(),
        [muted(true)],
        "the store keeps what it held"
    );

    assert_eq!(
        set_on_the_phone(false).await,
        HubAgentSettingResult::applied()
    );
    assert_eq!(changes.next().await.unwrap(), named(agent));
    assert_eq!(row().await, Some(false));
    assert!(!state.phone_hub.keeps_quiet(agent, agent));
    assert_ne!(notice(), PhonePart::NotSent("muted"));

    // A computer mutes it again: the phone's row and the hub follow.
    set(&state, agent, true).await.unwrap();
    assert_eq!(row().await, Some(true));
    assert!(state.phone_hub.keeps_quiet(agent, agent));

    // An agent this backend doesn't run is the screen's, and none is attached.
    let elsewhere: HubAgentSettingResult = phone
        .ask(HubRequest::SetAgentSettingV1 {
            agent_id: "agent-elsewhere".into(),
            setting: AgentSetting::NotificationsMuted { muted: true },
        })
        .await;
    assert!(!elsewhere.applied, "{elsewhere:?}");
}

/// A phone turns pull request following on and off through a full Host's own
/// hub with no desktop app (#3272): only an agent with a non-default branch (or
/// already following) offers the switch, turning it on updates the store and
/// catalog, a removed phone or non-authority backend changes nothing, and an
/// agent this backend does not run is refused as unknown.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "a computer's own hub isn't turned on there yet (#1954)"
)]
async fn a_phone_switches_pull_request_following_through_the_hub_with_no_app() {
    use dure_hub_protocol::agent_setting::{
        AgentSetting, AgentSettingRefusal, HubAgentSettingResult,
    };
    use dure_hub_protocol::hello::HubRequest;

    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (branched, _provider_a) = super::child_result_delivery_tests::chat_agent(
        &state,
        "agent-branched",
        "Branched",
        "conv-branched",
        "interaction-branched",
    )
    .await;
    let (plain, _provider_b) = super::child_result_delivery_tests::chat_agent(
        &state,
        "agent-plain",
        "Plain",
        "conv-plain",
        "interaction-plain",
    )
    .await;
    let (default_branch, _provider_c) = super::child_result_delivery_tests::chat_agent(
        &state,
        "agent-main",
        "Main",
        "conv-main",
        "interaction-main",
    )
    .await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    for (op_id, key, agent_id, branch) in [
        (
            "run-branched",
            "key-branched",
            branched.binding.agent_id.as_str(),
            "agent/fix-3272",
        ),
        (
            "run-main",
            "key-main",
            default_branch.binding.agent_id.as_str(),
            "main",
        ),
    ] {
        sqlx::query(
            "INSERT INTO agent_spawn_receipts (operation_id, idempotency_key, plan_token, state, \
             last_sequence, receipt_json, created_at_ms, updated_at_ms) \
             VALUES (?1, ?2, 'plan', 'succeeded', 1, ?3, 1, 1)",
        )
        .bind(op_id)
        .bind(key)
        .bind(
            json!({
                "plan": {
                    "agentId": agent_id,
                    "request": { "worktree": { "kind": "dedicated", "branch": branch } }
                },
                "checkoutRegistration": { "instance": { "gitCommonDir": "/app/.git" } }
            })
            .to_string(),
        )
        .execute(&pool)
        .await
        .unwrap();
    }
    pool.close().await;
    state
        .store
        .follow_checks(&default_branch.binding.agent_id, true)
        .await
        .unwrap();
    state
        .pull_requests
        .observations()
        .learn_default_branch("/app/.git", "main");

    let mut state = state;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    let hub = async |name: &str, mut body: Value| {
        body["schemaVersion"] = json!(1);
        operation(&state.phone_hub, name, body).await
    };
    hub(
        "phone_hub.enable",
        json!({ "relayEndpoint": relay(), "host": true }),
    )
    .await;
    wait_registered(&state.phone_hub).await;
    let code = hub("phone_hub.draw_code", json!({ "label": "Phone" })).await;
    let phone = Phone::redeeming(&code, "Pixel").await.unwrap();

    let presentation_of = async |agent_id: &str| {
        phone
            .catalog()
            .await
            .chat_sessions
            .into_iter()
            .find(|chat| chat.agent_id == agent_id)
            .and_then(|chat| chat.presentation)
            .expect("presentation")
    };
    let set_on_phone = async |agent_id: &str, following: bool| -> HubAgentSettingResult {
        phone
            .ask(HubRequest::SetAgentSettingV1 {
                agent_id: agent_id.to_owned(),
                setting: AgentSetting::FollowPullRequest { following },
            })
            .await
    };

    let plain_row = presentation_of("agent-plain").await;
    assert!(
        !plain_row
            .agent_settings
            .iter()
            .any(|k| k == "follow_pull_request")
    );
    assert_eq!(plain_row.follow_pull_request, None);
    let refused_plain = set_on_phone("agent-plain", true).await;
    assert!(!refused_plain.applied);
    assert_eq!(refused_plain.code, Some(AgentSettingRefusal::NoBranch));

    // A default-branch agent that already follows stays switchable to turn off,
    // then disappears from the offered switches and refuses turning back on.
    let main_before = presentation_of("agent-main").await;
    assert_eq!(main_before.follow_pull_request, Some(true));
    assert!(
        main_before
            .agent_settings
            .iter()
            .any(|k| k == "follow_pull_request")
    );
    assert_eq!(
        set_on_phone("agent-main", false).await,
        HubAgentSettingResult::applied()
    );
    let main_after = presentation_of("agent-main").await;
    assert_eq!(main_after.follow_pull_request, None);
    assert!(
        !main_after
            .agent_settings
            .iter()
            .any(|k| k == "follow_pull_request")
    );
    let refused_main = set_on_phone("agent-main", true).await;
    assert!(!refused_main.applied);
    assert_eq!(refused_main.code, Some(AgentSettingRefusal::NoBranch));

    let before = presentation_of("agent-branched").await;
    assert!(
        before
            .agent_settings
            .iter()
            .any(|k| k == "follow_pull_request")
    );
    assert_eq!(before.follow_pull_request, None);

    // A removed phone changes nothing.
    state.phone_hub.permit_nothing(true).await;
    let removed = set_on_phone("agent-branched", true).await;
    assert!(!removed.applied, "{removed:?}");
    state.phone_hub.permit_nothing(false).await;
    assert!(
        !state
            .store
            .follows_checks(&branched.binding.agent_id)
            .await
            .unwrap()
    );

    assert_eq!(
        set_on_phone("agent-branched", true).await,
        HubAgentSettingResult::applied()
    );
    assert!(
        state
            .store
            .follows_checks(&branched.binding.agent_id)
            .await
            .unwrap()
    );
    let enabled = presentation_of("agent-branched").await;
    assert_eq!(enabled.follow_pull_request, Some(true));
    assert!(
        enabled
            .agent_settings
            .iter()
            .any(|k| k == "follow_pull_request")
    );

    assert_eq!(
        set_on_phone("agent-branched", false).await,
        HubAgentSettingResult::applied()
    );
    assert!(
        !state
            .store
            .follows_checks(&branched.binding.agent_id)
            .await
            .unwrap()
    );
    let disabled = presentation_of("agent-branched").await;
    assert_eq!(disabled.follow_pull_request, None);
    assert!(
        disabled
            .agent_settings
            .iter()
            .any(|k| k == "follow_pull_request")
    );

    // An agent this backend does not run is refused directly as unknown.
    let elsewhere = set_on_phone("agent-elsewhere", true).await;
    assert!(!elsewhere.applied);
    assert_eq!(elsewhere.code, Some(AgentSettingRefusal::AgentUnknown));

    // A backend without mutation authority refuses writes and leaves the store alone.
    let mut replaced = state.descriptor.clone();
    replaced.generation = "local-v1-99999999999999999999999999999999".into();
    write_descriptor(&state.canonical_descriptor_path, &replaced).unwrap();
    assert!(!state.is_mutation_authority());
    let without_authority = set_on_phone("agent-branched", true).await;
    assert!(!without_authority.applied);
    assert_eq!(
        without_authority.code,
        Some(AgentSettingRefusal::ApplyFailed)
    );
    assert!(
        !state
            .store
            .follows_checks(&branched.binding.agent_id)
            .await
            .unwrap()
    );
    assert_eq!(plain.binding.agent_id.as_str(), "agent-plain");
}

/// A hub doesn't begin while it can't read the mutes: it would alert about
/// every Agent the person muted. It says so to whoever asks, and begins by
/// itself once it can.
#[tokio::test]
async fn a_hub_that_cannot_read_the_mutes_says_so_until_it_can() {
    use dure_phone_hub::app_host::CannotHost;

    let (_root, state, _, _) = fixture(Vec::new()).await;
    let state = Arc::new(state);
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path());
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    let run = async |sql: &'static str| {
        sqlx::query(sql).execute(&pool).await.unwrap();
    };
    run("ALTER TABLE agent_mutes RENAME TO agent_mutes_away").await;
    let hosting = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            let backend = Arc::downgrade(&state);
            state.phone_hub.host_while(backend, || true).await;
        }
    });
    let asked = async || {
        let body = json!({ "schemaVersion": 1 });
        state.phone_hub.dispatch("phone_hub.status", &body).await
    };
    let until = async |what: &str, reached: fn(&Result<Value, BackendDispatchError>) -> bool| {
        for _ in 0..600 {
            if reached(&asked().await) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never: {what}");
    };
    until("it says why", |answer| {
        let details = answer
            .as_ref()
            .err()
            .and_then(|error| error.details.as_ref());
        matches!(
            details.and_then(CannotHost::from_details),
            Some(CannotHost::ReadMutes { reason }) if !reason.is_empty()
        )
    })
    .await;

    run("ALTER TABLE agent_mutes_away RENAME TO agent_mutes").await;
    until("it hosts", |answer| answer.is_ok()).await;
    state.phone_hub.close();
    hosting.await.unwrap();
}
