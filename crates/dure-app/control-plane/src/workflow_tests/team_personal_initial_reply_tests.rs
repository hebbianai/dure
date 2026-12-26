//! The real Run journal and Work store, with a completed native turn fixture.
use super::*;
use crate::agent_final_response::turn::Completed;
use crate::phone_hub::personal_replies::answer;
use crate::workflow_tests::{
    runtime_native_rehost_tests::ready_hmux_session_json, team_personal_tests::watch,
};
use dure_team::conversation::DeliveryState;
use workflow_launch::LaunchPromptObservation;

struct TerminalStart {
    root: TempDir,
    state: Arc<ServiceState>,
    sent: Value,
    session: WorkflowSessionGenerationV1,
    cursor: Value,
}

async fn terminal_start(outcome: DeliveryOutcome) -> TerminalStart {
    start_with("claude", outcome, LaunchPromptObservation::TakenUp, 1).await
}

async fn start_with(
    provider: &str,
    outcome: DeliveryOutcome,
    observation: LaunchPromptObservation,
    count: usize,
) -> TerminalStart {
    let (root, mut state, launcher, deliverer) =
        backend_launching((0..count).map(|_| LaunchOutcome::Succeed).collect()).await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher(launcher, observation));
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        provider,
        root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    *deliverer.outcomes.lock().unwrap() = VecDeque::from(vec![outcome; count]);
    let cursor = watch(&state, None).await["cursor"].clone();
    let accounts = root.path().join("accounts");
    let directory = format!("{provider}-start");
    let profile = accounts.join(&directory);
    fs::create_dir_all(&profile).unwrap();
    for dir in [&accounts, &profile] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let registration = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: provider.into(),
                reference_id: "start-account".into(),
                profile_directory_name: directory,
            },
        )
        .await
        .unwrap();
    if provider == "codex" {
        trust_in_codex(root.path(), root.path());
        fs::copy(
            root.path().join(".codex/config.toml"),
            profile.join("config.toml"),
        )
        .unwrap();
    } else {
        trust_in_claude(&profile, root.path());
    }
    let mut request = note(
        "terminal-start",
        json!({"kind":"folder","path":root.path()}),
    );
    request["providerId"] = json!(provider);
    request["executionProfile"] = json!({
        "kind": "credential_reference",
        "reference_id": registration.reference_id,
        "credential_generation": registration.credential_generation
    });
    let sent = start(&state, request.clone()).await.unwrap();
    let receipt = recorded(&state, "terminal-start").await;
    let session = receipt
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => {
                Some(session.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing terminal session: {sent}"));
    for i in 1..count {
        request["idempotencyKey"] = json!(format!("terminal-start-{i}"));
        let next = start(&state, request.clone()).await.unwrap();
        assert_eq!(
            next["receipt"]["state"], "prompt_delivery_uncertain",
            "{next}"
        );
    }
    TerminalStart {
        root,
        state: Arc::new(state),
        sent,
        session,
        cursor,
    }
}

impl TerminalStart {
    async fn held() -> Self {
        terminal_start(DeliveryOutcome::Fail(
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
            true,
        ))
        .await
    }

    async fn page(&self) -> Vec<Value> {
        messages(
            &self.state,
            self.sent["conversation"]["conversation"].clone(),
        )
        .await
    }

    async fn delivery(&self) -> DeliveryState {
        let (opened, _) = crate::phone_hub::personal_ops::opened(&self.state, None)
            .await
            .unwrap();
        let conversation =
            serde_json::from_value(self.sent["conversation"]["conversation"].clone()).unwrap();
        opened
            .message_deliveries(conversation, vec![1])
            .await
            .unwrap()[0]
            .state
    }

    async fn posted(&self) -> Value {
        let feed = watch(&self.state, Some(&self.cursor)).await;
        feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["event"] == "posted")
            .unwrap()
            .clone()
    }

    fn history(&self, prompts: &[&str]) {
        let codex = self.session.provider_id.as_str() == "codex";
        let path = self.root.path().join("accounts").join(if codex {
            "codex-start/sessions/rollout-first-conversation.jsonl"
        } else {
            "claude-start/projects/project/first-conversation.jsonl"
        });
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut history = String::new();
        if codex {
            history.push_str(&format!(
                "{}\n",
                json!({"type":"session_meta","payload":{"id":"first-conversation"}})
            ));
        }
        for prompt in prompts {
            let record = if codex {
                json!({"type":"response_item","payload":{"type":"message","role":"user",
                    "content":[{"type":"input_text","text":prompt}]}})
            } else {
                json!({"type":"user","message":{"role":"user","content":prompt}})
            };
            history.push_str(&format!("{record}\n"));
        }
        fs::write(path, history).unwrap();
    }

    fn report(&self, activity: &str, attention: &str, turns: u64) {
        let mut shown = ready_hmux_session_json(&self.session, "first-conversation", None, Some(3));
        let runtime = &mut shown["agentRuntimeState"];
        runtime["activity"] = json!(activity);
        runtime["turn_completed_count"] = json!(turns.to_string());
        runtime["attention"] = json!(attention);
        if attention != "none" {
            runtime["attention_id"] = json!("first-question");
        }
        fs::write(
            self.state
                .hmux_identity
                .discovery_root
                .join("current-session.json"),
            shown.to_string(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn the_person_spent_the_held_attempt_by_typing_a_different_prompt() {
    let start = TerminalStart::held().await;
    start.report("waiting", "none", 1);
    start.history(&["My own words", "Write release notes"]);
    for message in [start.page().await.remove(0), start.posted().await] {
        assert_eq!(message["notDelivered"][0]["limit"], "delivery.waiting");
    }
    assert_eq!(start.delivery().await, DeliveryState::Held);
}

#[tokio::test]
async fn a_taken_note_survives_reopening_without_the_original_terminal() {
    let start = TerminalStart::held().await;
    start.report("waiting", "none", 1);
    start.history(&["Write release notes", "Another request"]);
    assert!(start.posted().await.get("notDelivered").is_none());
    assert_eq!(start.delivery().await, DeliveryState::Taken);
    start.state.phone_hub.shutdown().await;
    start.state.phone_hub.host(Weak::new()).await.unwrap();
    start.history(&[]);
    fs::remove_file(
        start
            .state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
    )
    .unwrap();
    let _blocked = crate::HMUX_TEST_QUERY_LOCK.lock().await;
    tokio::time::timeout(std::time::Duration::from_millis(500), async {
        assert!(start.page().await[0].get("notDelivered").is_none());
        assert!(start.posted().await.get("notDelivered").is_none());
        assert_eq!(start.delivery().await, DeliveryState::Taken);
    })
    .await
    .expect("a settled start never queries its Host again");
}

#[tokio::test]
async fn a_startup_question_only_settles_a_prompt_the_provider_submitted() {
    let login = LaunchPromptObservation::InputRequired(Some(hmux_client::AgentStartupGate::Login));
    let ready = LaunchPromptObservation::TakenUp;
    for (provider, observation, code, taken) in [
        (
            "codex",
            LaunchPromptObservation::InputRequired(None),
            "agent_spawn_prompt_behind_hook_review",
            true,
        ),
        ("codex", login, "agent_spawn_prompt_behind_login", true),
        (
            "claude",
            ready,
            "agent_spawn_prompt_behind_workspace_trust",
            true,
        ),
        ("claude", ready, "agent_spawn_prompt_behind_code_mode", true),
        ("claude", ready, "agent_spawn_prompt_behind_login", false),
    ] {
        let start = start_with(provider, DeliveryOutcome::Fail(code, true), observation, 1).await;
        let receipt = &start.sent["receipt"];
        assert_eq!(receipt["state"], "prompt_delivery_uncertain", "{receipt}");
        assert_eq!(receipt["recovery"]["error_code"], code);
        start.report("waiting", "none", 1);
        assert_eq!(
            start.page().await[0]["notDelivered"][0]["limit"],
            "delivery.waiting"
        );
        start.history(&["Write release notes"]);
        assert_eq!(
            start.page().await[0].get("notDelivered").is_none(),
            taken,
            "{provider} {code}"
        );
        assert_eq!(
            start.delivery().await,
            if taken {
                DeliveryState::Taken
            } else {
                DeliveryState::Held
            }
        );
    }
}

#[tokio::test]
async fn a_watch_has_one_budget_for_four_unresponsive_hosts() {
    use tokio::time::{Duration, timeout};
    let start = start_with(
        "claude",
        DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
        LaunchPromptObservation::TakenUp,
        4,
    )
    .await;
    let (opened, home) = crate::phone_hub::personal_ops::opened(&start.state, None)
        .await
        .unwrap();
    let cursor = serde_json::from_value(start.cursor.clone()).unwrap();
    let crate::team::Decided::Done(mut answer) = opened
        .watch(&home, Some(cursor), 50, Duration::ZERO, 0)
        .await
        .unwrap()
    else {
        panic!("watch refused")
    };
    // SQLite and the workspace use real I/O. Give the same watch annotation
    // a shorter budget here and block all Host queries until it returns.
    let _blocked = crate::HMUX_TEST_QUERY_LOCK.lock().await;
    timeout(
        Duration::from_millis(450),
        crate::phone_hub::personal_delivery::annotate(
            &start.state,
            &opened,
            &mut answer,
            Duration::from_millis(150),
        ),
    )
    .await
    .expect("four blocked Hosts must share one budget");
    let feed = &json!(answer)["with"];
    let posted: Vec<_> = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"] == "posted")
        .collect();
    assert_eq!(posted.len(), 4);
    for message in posted {
        assert_eq!(message["notDelivered"][0]["limit"], "delivery.waiting");
    }
}

#[tokio::test]
async fn an_unreadable_start_receipt_does_not_lose_the_page_or_watch() {
    let start = TerminalStart::held().await;
    start.report("waiting", "input_required", 0);
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(start.root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    assert_eq!(
        sqlx::query("UPDATE agent_spawn_receipts SET receipt_json = '{}'")
            .execute(&pool)
            .await
            .unwrap()
            .rows_affected(),
        1
    );
    for message in [start.page().await.remove(0), start.posted().await] {
        assert_eq!(message["body"], "Write release notes");
        assert!(message.get("notDelivered").is_none());
    }
}

#[tokio::test]
async fn a_held_note_waits_without_a_host() {
    let start = TerminalStart::held().await;
    assert_eq!(
        start.page().await[0]["notDelivered"][0]["limit"],
        "delivery.waiting"
    );
    assert_eq!(
        start.posted().await["notDelivered"][0]["limit"],
        "delivery.waiting"
    );
}

#[tokio::test]
async fn a_held_terminal_note_stops_waiting_when_the_agent_takes_it() {
    let start = TerminalStart::held().await;
    let sent = &start.sent;
    assert_eq!(sent["receipt"]["state"], "prompt_delivery_uncertain");
    assert_eq!(
        sent["receipt"]["recovery"]["error_code"],
        "agent_spawn_prompt_held"
    );
    start.report("waiting", "input_required", 0);
    assert_eq!(
        start.page().await[0]["notDelivered"][0]["limit"],
        "agent.question"
    );
    // Answering the program's question alone does not prove it took the note.
    start.report("waiting", "none", 0);
    assert_eq!(
        start.page().await[0]["notDelivered"][0]["limit"],
        "delivery.waiting"
    );
    start.report("working", "none", 0);
    assert_eq!(
        start.page().await[0]["notDelivered"][0]["limit"],
        "agent.step"
    );
    start.history(&["Write release notes"]);
    assert!(start.page().await[0].get("notDelivered").is_none());
    start.report("waiting", "none", 1);
    let kept = start.page().await;
    assert_eq!(kept[0]["body"], "Write release notes");
    assert!(kept[0].get("notDelivered").is_none(), "{kept:?}");

    let receipt = recorded(&start.state, "terminal-start").await;
    assert_eq!(json!(receipt), sent["receipt"]);
    let (opened, home) = crate::phone_hub::personal_ops::opened(&start.state, None)
        .await
        .unwrap();
    let mut turn = first_response(&receipt);
    turn.initial_prompt_digest = receipt.plan.request.prompt_digest.clone();
    assert!(
        answer(&start.state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    assert_eq!(
        start.page().await[1]["body"],
        "The release notes are ready."
    );
    let mut other = start.session.clone();
    other.terminal_epoch = "replacement".into();
    assert!(!crate::agent_spawn_apply::terminal_prompt_taken(
        &receipt,
        Some((&other, receipt.plan.request.prompt_digest.as_ref().unwrap()))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_terminal_note_agrees_on_the_page_in_the_feed_and_on_the_phone() {
    use dure_hub_protocol::personal::{PersonalOutcome, PersonalQuery, PersonalRange};
    use dure_phone_hub::personal::answer_query;

    let start = TerminalStart::held().await;
    let conversation = &start.sent["conversation"]["conversation"];
    for (attention, turns, limit) in [
        ("input_required", 0, json!("agent.question")),
        ("none", 1, Value::Null),
    ] {
        start.report("waiting", attention, turns);
        if turns > 0 {
            start.history(&["Write release notes"]);
        }
        let before = start.page().await;
        let feed = watch(&start.state, Some(&start.cursor)).await;
        let posted = feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["event"] == "posted")
            .unwrap();
        assert_eq!(posted["id"], before[0]["id"]);
        assert_eq!(before[0]["notDelivered"][0]["limit"], limit);
        assert_eq!(posted["notDelivered"], before[0]["notDelivered"]);
        assert_eq!(start.page().await, before);

        let phones = crate::phone_hub::test_support::personal_phones(&start.state).await;
        let query = PersonalQuery::Timeline {
            conversation: conversation.as_str().unwrap().to_owned(),
            range: PersonalRange::Latest,
            limit: 50,
        };
        let phone = tokio::task::spawn_blocking(move || answer_query(Ok(&phones), Ok(query)))
            .await
            .unwrap();
        let PersonalOutcome::Result(read) = phone.outcome else {
            panic!("no phone answer")
        };
        assert_eq!(read["answer"]["with"]["messages"], json!(before));
    }
}

#[tokio::test]
async fn a_terminal_turn_does_not_confirm_an_uncertain_prompt_write() {
    let start = terminal_start(DeliveryOutcome::Fail("write_uncertain", true)).await;
    let sent = &start.sent;
    assert_eq!(sent["receipt"]["state"], "prompt_delivery_uncertain");
    assert_eq!(sent["receipt"]["recovery"]["error_code"], "write_uncertain");
    start.history(&["Write release notes"]);
    start.report("waiting", "none", 1);
    let kept = start.page().await;
    assert_eq!(kept[0]["notDelivered"][0]["limit"], "delivery.waiting");
}

#[tokio::test]
async fn a_committed_terminal_prompt_clears_only_its_own_note() {
    use crate::workflow_tests::team_personal_tests::{command, post};
    let start = terminal_start(DeliveryOutcome::Succeed).await;
    assert_eq!(start.sent["receipt"]["state"], "succeeded");
    start.report("waiting", "none", 0);
    let conversation = &start.sent["conversation"]["conversation"];
    let later = post(
        &serde_json::from_value(conversation.clone()).unwrap(),
        "Write release notes",
        "start-lookalike",
    );
    command(&start.state, None, &later).await.unwrap();
    let kept = start.page().await;
    assert_eq!(kept.len(), 2);
    assert!(kept[0].get("notDelivered").is_none(), "{kept:?}");
    assert_eq!(kept[1]["notDelivered"][0]["limit"], "delivery.waiting");
}

#[tokio::test]
async fn taking_the_first_note_wakes_reply_discovery_after_launch() {
    use dure_team::id::{AgentRef, ClientId, HomeId};
    use futures_util::FutureExt as _;

    let root = tempfile::tempdir().unwrap();
    let lock = crate::phone_hub::test_support::host_lock(root.path());
    let workspace = crate::team::PersonalWorkspace::open(
        crate::team::TeamHome::personal_in(root.path()),
        &lock,
        crate::team::system_clock(),
        false,
        |_, _| crate::team::SecretState::Unknown,
        |_, _| {},
    );
    let opened = workspace.opened().await.unwrap();
    let home = HomeId::new("initial-note-home").unwrap();
    let agent = AgentRef::new("initial-note-agent").unwrap();
    let client = ClientId::new("start-initial-note").unwrap();
    let kept = opened
        .keep_start_note(
            &home,
            agent.clone(),
            "First note".into(),
            "Prepare the release".into(),
            Vec::new(),
            client.clone(),
        )
        .await
        .unwrap();
    assert!(matches!(kept, crate::team::Decided::Done(_)));
    let wake = workspace.route_wake();
    assert!(wake.notified().now_or_never().is_some());
    assert!(wake.notified().now_or_never().is_none());

    // Discovery may already have run while no runtime existed. Taking the
    // held input must wake discovery again, without another delivery.
    let before = opened.start_note(client.clone()).await.unwrap();
    opened
        .finish_start_note(&home, client.clone(), dure_team::host::Settlement::Taken)
        .await
        .unwrap();
    assert!(wake.notified().now_or_never().is_some());
    assert_eq!(opened.start_note(client).await.unwrap(), before);
    assert!(
        opened
            .pending(&home, None, 20, Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        crate::phone_hub::personal_replies::discover(&opened, &home)
            .await
            .unwrap(),
        std::collections::BTreeSet::from([agent])
    );
    assert!(wake.notified().now_or_never().is_none());
    workspace.close().await;
}

fn first_response(receipt: &dure_app::AgentSpawnJournalReceiptV1) -> Completed {
    Completed {
        key: "native:first-provider-prompt-id".into(),
        started_at_ms: Some(receipt.created_at_ms),
        finished_at_ms: Some(receipt.updated_at_ms + 1),
        inputs: Vec::new(),
        inputs_complete: true,
        response: Some("The release notes are ready.".into()),
        chat_turn_id: None,
        initial_prompt_digest: None,
    }
}

#[tokio::test]
async fn the_first_run_answer_returns_to_its_kept_note_without_redelivering_it() {
    let (_root, state, launcher, deliverer) = backend().await;
    let sent = start(&state, note("initial-reply", json!({"kind":"no_project"})))
        .await
        .unwrap();
    let receipt: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(sent["receipt"].clone()).unwrap();
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    let launches = launcher.requests().len();
    let deliveries = deliverer.requests().len();
    let mut turn = first_response(&receipt);
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap(),
        "a later turn cannot inherit the initial note"
    );
    turn.initial_prompt_digest = Some(dure_app::AgentSpawnPromptDigestV1::sha256("another prompt"));
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    turn.initial_prompt_digest = receipt.plan.request.prompt_digest.clone();
    assert!(
        answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    assert!(
        crate::phone_hub::personal_replies::answers_a_work_message(
            &state,
            &receipt.plan.agent_id,
            &turn,
        )
        .await
        .unwrap(),
        "answer alerts still recognize the Work input after it was answered"
    );
    drop(opened);
    state.phone_hub.shutdown().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    let kept = messages(&state, sent["conversation"]["conversation"].clone()).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1]["body"], "The release notes are ready.");
    assert_eq!(launcher.requests().len(), launches);
    assert_eq!(deliverer.requests().len(), deliveries);
}
